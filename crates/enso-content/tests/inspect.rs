//! `inspect_material`: a material described for its inspector
//! (`enso-content-builder --inspect`).

use std::path::{Path, PathBuf};

use enso_content::{BuildOptions, Importers, build, inspect_material};
use enso_protocol::material::{InspectedComment, InspectedOutput, InspectedValue, PortSource};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("enso-content-inspect-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

const GLOW: &str = "[inputs]\nx = { type = \"vec3\" }\n[outputs]\ny = \"vec3\"\n[output]\ny = { op = \"mul\", a = \"x\", b = 2.0 }\n\
     [layout]\nx = [5.0, 6.0]\n";

/// `pre` runs per vertex (it feeds an `interpolate`), the rest per pixel.
const LIT: &str = "domain = \"mesh\"\n\
    [parameters]\n\
    tint = { type = \"vec3\", default = [1.0, 0.5, 0.0] }\n\
    [nodes]\n\
    pre = { op = \"functions/glow\", x = \"tint\" }\n\
    lifted = { op = \"interpolate\", value = \"pre.y\" }\n\
    base = { op = \"mul\", a = \"lifted\", b = \"tint\" }\n\
    [output]\n\
    color = \"base\"\n\
    [layout]\n\
    base = [300.0, 40.0]\n\
    \"base.b\" = [100.0, 90.0]\n\
    [comments]\n\
    tinted = { text = \"Tinted twice\", node = \"base\" }\n";

#[test]
fn a_material_is_described_with_its_functions_stages_and_bindings() {
    let root = scratch("lit");
    let content = root.join("content");
    let out = root.join("out");
    write(&content.join("functions/glow.function.toml"), GLOW);
    write(&content.join("materials/lit.material.toml"), LIT);
    write(&content.join("materials/twin.material.toml"), &LIT.replace("[1.0, 0.5, 0.0]", "[0.0, 0.0, 1.0]"));
    let report = build(&content, &out, &Importers::builtin(), &BuildOptions::default()).unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);

    let inspection = inspect_material(&content, &out, "materials/lit.material.toml");
    assert!(inspection.errors.is_empty(), "{:?}", inspection.errors);
    assert_eq!((inspection.domain.as_str(), inspection.blend.as_str()), ("mesh", "opaque"));
    assert_eq!(inspection.parameters[0].name, "tint");
    assert_eq!(inspection.parameters[0].default, "[1.0, 0.5, 0.0]");

    let graph = inspection.graph.as_ref().expect("the authored graph");
    let stages = |id: &str| graph.node(id).unwrap().stages.clone();
    assert_eq!(stages("pre"), ["vertex"]);
    assert_eq!(stages("lifted"), ["fragment"]);
    assert_eq!(stages("base"), ["fragment"]);
    let base = graph.node("base").unwrap();
    assert_eq!(base.position, Some([300.0, 40.0]));
    // Every entry, for the boxes that aren't nodes (a parameter's, a constant's).
    assert_eq!(graph.layout, [("base".to_owned(), [300.0, 40.0]), ("base.b".to_owned(), [100.0, 90.0])]);
    assert_eq!(
        graph.comments,
        [InspectedComment { id: "tinted".into(), text: "Tinted twice".into(), node: Some("base".into()) }]
    );
    assert_eq!(base.outputs, [InspectedOutput { name: "out".into(), ty: "vec3".into() }]);
    let a = base.inputs.iter().find(|p| p.name == "a").unwrap();
    assert_eq!((a.source.as_str(), a.node(), a.ty.as_str()), ("lifted", Some("lifted"), "vec3"));
    let b = base.inputs.iter().find(|p| p.name == "b").unwrap();
    assert_eq!(b.from, Some(PortSource::Parameter { name: "tint".into(), path: vec![] }), "a parameter, not a node");
    assert_eq!(graph.outputs[0].node(), Some("base"));
    assert_eq!(graph.outputs[0].ty, "vec3");
    // A function call: each output, and the output a reference picks.
    let pre = graph.node("pre").unwrap();
    assert_eq!(pre.outputs, [InspectedOutput { name: "y".into(), ty: "vec3".into() }]);
    let value = &graph.node("lifted").unwrap().inputs[0];
    assert_eq!(value.from, Some(PortSource::Node { node: "pre".into(), output: "y".into(), path: vec![] }));
    // A constant, with its value.
    write(
        &content.join("materials/swatch.material.toml"),
        "domain = \"mesh\"\n[output]\ncolor = { op = \"mul\", a = [1.0, 0.5, 0.0], b = \"uv.x\" }\n",
    );
    let swatch = inspect_material(&content, &out, "materials/swatch.material.toml");
    let mul = &swatch.graph.as_ref().unwrap().nodes[0];
    assert_eq!(
        mul.inputs[0].from,
        Some(PortSource::Constant { value: InspectedValue { ty: "vec3".into(), values: vec![1.0, 0.5, 0.0] } })
    );
    assert_eq!(
        mul.inputs[1].from,
        Some(PortSource::Stage { name: "uv".into(), path: vec!["x".into()], ty: "vec2".into() })
    );
    assert_eq!(mul.inputs[1].ty, "f32", "a swizzle's type");

    assert_eq!(inspection.functions.len(), 1);
    let glow = &inspection.functions[0];
    assert_eq!(glow.path, "functions/glow");
    assert_eq!(glow.inputs, [("x".to_owned(), "vec3".to_owned())]);
    assert!(glow.graph.as_ref().is_some_and(|g| g.nodes.len() == 1), "{glow:?}");
    // Its file's `[layout]`, to draw it as saved there.
    assert_eq!(glow.graph.as_ref().unwrap().layout, [("x".to_owned(), [5.0, 6.0])]);

    let compiled = inspection.compiled.as_ref().expect("it compiles");
    assert_eq!(compiled.shared_with, ["materials/twin.material.toml"]);
    let stage_names: Vec<&str> = compiled.stages.iter().map(|(s, _)| s.as_str()).collect();
    assert_eq!(stage_names, ["vertex", "fragment"]);
    assert!(compiled.slots.iter().any(|s| s.parameter.as_deref() == Some("tint") && s.ty == "vec3"));
    assert!(compiled.wgsl.contains("fn fs_main"), "{}", compiled.wgsl);
    // A compiled stage's wires: each output names the value it reads.
    let (_, fragment) = &compiled.stages[1];
    let color = &fragment.outputs[0];
    let linked = color.node().expect("color is computed");
    assert!(fragment.node(linked).is_some(), "{fragment:?}");
    // Compiled inputs are named as the op names them, and typed.
    let mul = fragment.nodes.iter().find(|n| n.op == "mul").expect("a mul");
    assert_eq!(mul.inputs.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["a", "b"]);
    assert!(mul.inputs.iter().all(|p| !p.ty.is_empty()), "{mul:?}");
}

#[test]
fn a_broken_material_still_shows_what_it_can() {
    let root = scratch("broken");
    let content = root.join("content");
    let out = root.join("out");
    write(
        &content.join("broken.material.toml"),
        "domain = \"mesh\"\n[nodes]\nbase = { op = \"mul\", a = \"nowhere\", b = 2.0 }\n[output]\ncolor = \"base\"\n",
    );
    let inspection = inspect_material(&content, &out, "broken.material.toml");
    assert!(inspection.graph.is_some(), "the graph is drawn even so");
    assert!(inspection.compiled.is_none());
    assert!(inspection.errors.iter().any(|e| e.node.as_deref() == Some("base")), "{:?}", inspection.errors);

    let missing = inspect_material(&content, &out, "nothing.material.toml");
    assert!(missing.graph.is_none());
    assert_eq!(missing.errors.len(), 1);
    assert!(missing.errors[0].message.contains("can't read"), "{:?}", missing.errors);

    write(&content.join("unparsed.material.toml"), "domain = \"mesh\"\n[output]\ncolor = 3\n[nope]\n");
    let unparsed = inspect_material(&content, &out, "unparsed.material.toml");
    assert!(unparsed.graph.is_none() && !unparsed.errors.is_empty(), "{unparsed:?}");
}

#[test]
fn a_function_is_described_with_its_signature_and_the_functions_it_calls() {
    let root = scratch("function");
    let content = root.join("content");
    let out = root.join("out");
    write(
        &content.join("functions/shade.function.toml"),
        "[inputs]\nx = { type = \"vec3\" }\nk = { type = \"f32\", default = 2.0 }\n[outputs]\ny = \"vec3\"\n\
         [nodes]\ng = { op = \"functions/glow\", x = \"x\" }\n[output]\ny = { op = \"mul\", a = \"g.y\", b = \"k\" }\n\
         [layout]\ng = [10.0, 20.0]\n",
    );
    write(&content.join("functions/glow.function.toml"), GLOW);

    let inspection = enso_content::inspect(&content, &out, "functions/shade.function.toml");
    assert!(inspection.errors.is_empty(), "{:?}", inspection.errors);
    let function = inspection.function.as_ref().expect("a function");
    assert_eq!(function.path, "functions/shade");
    assert_eq!(function.outputs, [("y".to_owned(), "vec3".to_owned())]);
    let k = inspection.parameters.iter().find(|p| p.name == "k").unwrap();
    assert_eq!((k.default.as_str(), k.per.as_str()), ("2.0", "input"));
    assert!(inspection.compiled.is_none() && inspection.domain.is_empty());
    let graph = inspection.graph.as_ref().unwrap();
    assert!(graph.node("g").is_some());
    assert_eq!(graph.layout, [("g".to_owned(), [10.0, 20.0])], "a function's `[layout]` too");
    assert_eq!(graph.node("g").unwrap().inputs[0].from, Some(PortSource::Parameter { name: "x".into(), path: vec![] }));
    assert_eq!(inspection.functions.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["functions/glow"]);

    // Broken: still described, the error named.
    write(
        &content.join("functions/bad.function.toml"),
        "[inputs]\nx = { type = \"vec3\" }\n[outputs]\ny = \"vec3\"\n[output]\ny = \"nowhere\"\n",
    );
    let bad = enso_content::inspect(&content, &out, "functions/bad.function.toml");
    assert!(bad.function.is_some() && bad.graph.is_some());
    assert!(!bad.errors.is_empty());
    // A material still goes to the material inspection.
    write(&content.join("m.material.toml"), LIT);
    assert!(enso_content::inspect(&content, &out, "m.material.toml").function.is_none());
}

/// A `for_each` whose body's result is a node named `next`: its block's
/// path must name it, not the loop's tail.
const SUMMED: &str = "domain = \"mesh\"\n\
    [parameters]\n\
    tint = { type = \"vec3\", default = [1.0, 1.0, 1.0] }\n\
    [nodes.light]\n\
    op = \"for_each\"\n\
    over = \"lights\"\n\
    init = [0.0, 0.0, 0.0]\n\
    [nodes.light.body]\n\
    next = { op = \"add\", a = \"acc\", b = \"item.color\" }\n\
    [nodes.light.output]\n\
    acc = \"next\"\n\
    [nodes]\n\
    base = { op = \"mul\", a = \"light\", b = \"tint\" }\n\
    [output]\n\
    color = \"base\"\n";

#[test]
fn each_node_names_its_block_in_the_compile_workstream() {
    let root = scratch("blocks");
    let content = root.join("content");
    let out = root.join("out");
    write(&content.join("materials/summed.material.toml"), SUMMED);
    let inspection = inspect_material(&content, &out, "materials/summed.material.toml");
    assert!(inspection.errors.is_empty(), "{:?}", inspection.errors);

    let blocks = inspection.blocks.as_ref().expect("the compile workstream");
    assert_eq!(blocks.workstreams.len(), 1);
    let ws = &blocks.workstreams[0];
    assert_eq!(ws.label, "summed", "labelled by the file's name");
    let path_of = |id: &str| ws.blocks.iter().find(|b| b.id == id).map(|b| b.path.as_str());
    let has = |path: &str| ws.blocks.iter().any(|b| b.path == path);
    for path in ["tint", "lights", "light/for each", "light/next run", "output", "compile"] {
        assert!(has(path), "a block at {path}");
    }

    let graph = inspection.graph.as_ref().unwrap();
    assert_eq!(path_of(&graph.node("base").unwrap().block), Some("base"));
    let light = graph.node("light").unwrap();
    assert_eq!(path_of(&light.block), Some("light"), "the for_each: its body's composite");
    let body = light.body.as_ref().unwrap();
    assert_eq!(path_of(&body.node("next").unwrap().block), Some("light/next"), "the node, not the tail");
    // Only one block has each node's path.
    assert_eq!(ws.blocks.iter().filter(|b| b.path == "light/next").count(), 1);
}

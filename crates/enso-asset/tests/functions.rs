//! Material functions: the library and expansion (docs/design/materials.md,
//! step 2).

use std::collections::BTreeMap;

use enso_asset::graph::{
    ENGINE_FUNCTIONS, EngineOnly, FunctionGraph, GraphError, Input, InputDefault, Library, MaterialGraph, NoFunctions,
    Ref, Type, check_function, check_material, expand_material,
};

fn show(errors: &[GraphError]) -> String {
    errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n")
}

fn library(files: &[(&str, &str)]) -> Library<BTreeMap<String, String>> {
    Library::new(files.iter().map(|(p, t)| (p.to_string(), t.to_string())).collect())
}

/// `text` read, checked, expanded, and the expansion checked again with
/// no functions at all.
fn expanded(text: &str, library: &Library<BTreeMap<String, String>>) -> MaterialGraph {
    let material = MaterialGraph::parse(text).unwrap_or_else(|e| panic!("{}", show(&e)));
    check_material(&material, library).unwrap_or_else(|e| panic!("{}", show(&e)));
    let expanded = expand_material(&material, library).unwrap_or_else(|e| panic!("{}", show(&e)));
    for node in &expanded.graph.nodes {
        assert!(!node.calls_function(), "{} still calls {}", node.id, node.op);
    }
    check_material(&expanded, &NoFunctions).unwrap_or_else(|e| panic!("the expansion: {}", show(&e)));
    expanded
}

fn ids(material: &MaterialGraph) -> Vec<&str> {
    material.graph.nodes.iter().map(|n| n.id.as_str()).collect()
}

#[test]
fn the_engines_functions_read_and_check() {
    let library = Library::new(EngineOnly);
    for (path, text) in ENGINE_FUNCTIONS {
        let function = FunctionGraph::parse(text).unwrap_or_else(|e| panic!("{path}: {}", show(&e)));
        check_function(&function, &library).unwrap_or_else(|e| panic!("{path}: {}", show(&e)));
    }
    assert!(library.dependencies().is_empty(), "the engine's aren't files");
}

#[test]
fn a_call_is_replaced_by_the_functions_nodes() {
    let library = Library::new(EngineOnly);
    let material = MaterialGraph::parse(
        r#"
domain = "mesh"
[parameters]
tint = { type = "vec3", default = [1.0, 0.5, 0.25] }
[nodes]
lit = { op = "engine:functions/lambert", base_color = "tint", normal = "world_normal" }
[output]
color = "lit.color.rgb"
"#,
    )
    .unwrap();
    check_material(&material, &library).unwrap_or_else(|e| panic!("{}", show(&e)));
    let expanded = expand_material(&material, &library).unwrap();
    assert_eq!(
        ids(&expanded),
        [
            "lit/base_color",
            "lit/normal",
            "lit/position.default",
            "lit/position",
            "lit/light",
            "lit/output.color",
            "lit/lights",
            "lit.color"
        ],
        "inputs (position: its default), the function's nodes, the stage inputs it reads, its output"
    );
    let input = |id: &str| expanded.graph.node(id).unwrap().input("x").cloned();
    assert_eq!(input("lit/base_color"), Some(Input::Ref(Ref::to("tint"))), "what the call gave");
    assert_eq!(input("lit/position"), Some(Input::Ref(Ref::to("lit/position.default"))), "a stage input default");
    assert_eq!(expanded.graph.node("lit/position.default").unwrap().op, "world_position");
    assert_eq!(
        expanded.graph.output,
        [("color".to_owned(), Input::Ref(Ref { base: "lit.color".into(), path: vec!["rgb".into()] }))],
        "`lit.color.rgb`: the output node, then the swizzle"
    );
    let body = expanded.graph.node("lit/light").unwrap().body.as_ref().unwrap();
    assert!(body.node("lit/next").is_some(), "a body's nodes get the prefix too");
    let typed = check_material(&expanded, &NoFunctions).unwrap();
    assert_eq!(typed.ty("lit.color"), Some(Type::Vec3));
    assert_eq!(typed.ty("lit/light/lit/n_dot_l"), Some(Type::F32));
}

/// A call inside a function's body makes nodes named after it (`f/f0`);
/// the function's own nodes, prefixed by the call into it (`f/` + `f0`),
/// mustn't be captured by them.
#[test]
fn a_calls_prefix_cant_collide_with_a_bodys_names() {
    let library = library(&[(
        "functions/outer",
        r#"
[outputs]
v = "vec3"
[nodes]
f0 = { op = "value", x = [0.25, 0.25, 0.25] }
[nodes.loop]
op   = "for_each"
over = "lights"
init = [0.0, 0.0, 0.0]
[nodes.loop.body]
f    = { op = "engine:functions/fresnel_schlick", f0 = "f0", cos_theta = 1.0 }
next = { op = "add", a = "acc", b = "f" }
[nodes.loop.output]
acc = "next"
[output]
v = "loop"
"#,
    )]);
    // The material's call is named `f`, as the body's is.
    let material =
        expanded("domain = \"mesh\"\n[nodes]\nf = { op = \"functions/outer\" }\n[output]\ncolor = \"f\"\n", &library);
    let body = material.graph.node("f/loop").unwrap().body.as_ref().unwrap();
    let input = body.node("f/f/f0").expect("the body's call's input, prefixed").input("x");
    assert_eq!(input, Some(&Input::Ref(Ref::to("f/f0"))), "the function's own `f0`, outside the body");
}

#[test]
fn a_functions_stage_inputs_cant_be_captured_by_the_callers_nodes() {
    let library =
        library(&[("functions/pulse", "[outputs]\nv = \"f32\"\n[output]\nv = { op = \"sin\", x = \"time\" }\n")]);
    let material = expanded(
        r#"
domain = "sky"
[nodes]
time  = { op = "value", x = 5.0 }
pulse = { op = "functions/pulse" }
[output]
color = { op = "mul", a = [1.0, 1.0, 1.0], b = { op = "add", a = "pulse", b = "time" } }
"#,
        &library,
    );
    let stage = material.graph.node("pulse/time").expect("the function's `time`: a node of its own");
    assert_eq!(stage.op, "time", "the stage input, not the material's node");
    let sin = material.graph.node("pulse/output.v").unwrap();
    assert_eq!(sin.input("x"), Some(&Input::Ref(Ref::to("pulse/time"))));
    assert_eq!(library.dependencies(), ["functions/pulse"]);
}

#[test]
fn functions_call_functions_and_calls_in_bodies_expand() {
    let library = library(&[
        (
            "functions/shade",
            "[inputs]\nc = \"vec3\"\n[outputs]\ncolor = \"vec3\"\n[nodes]\nl = { op = \"engine:functions/lambert\", base_color = \"c\", normal = \"world_normal\" }\n[output]\ncolor = \"l\"\n",
        ),
        (
            "functions/split",
            "[inputs]\nlight = \"light\"\n[outputs]\nwarm = \"vec3\"\ncold = \"vec3\"\n[output]\nwarm = \"light.color\"\ncold = { op = \"mul\", a = \"light.color\", b = 0.5 }\n",
        ),
    ]);
    let material = expanded(
        r#"
domain = "mesh"
[nodes]
outer = { op = "functions/shade", c = [1.0, 1.0, 1.0] }

[nodes.sum]
op   = "for_each"
over = "lights"
init = [0.0, 0.0, 0.0]
[nodes.sum.body]
parts = { op = "functions/split", light = "item" }
next  = { op = "add", a = "acc", b = { op = "add", a = "parts.cold", b = "outer" } }
[nodes.sum.output]
acc = "next"

[output]
color = "sum"
"#,
        &library,
    );
    assert!(material.graph.node("outer/l/light").is_some(), "a call inside a function: two prefixes");
    assert!(material.graph.node("outer.color").is_some());
    let body = material.graph.node("sum").unwrap().body.as_ref().unwrap();
    let body_ids: Vec<_> = body.nodes.iter().map(|n| n.id.as_str()).collect();
    assert!(body_ids.contains(&"parts/light") && body_ids.contains(&"parts.cold"), "{body_ids:?}");
    let next_b = body.node("next.b").unwrap();
    assert_eq!(next_b.input("a"), Some(&Input::Ref(Ref::to("parts.cold"))), "the call's output, by name");
    assert_eq!(next_b.input("b"), Some(&Input::Ref(Ref::to("outer.color"))), "the outer call, from the body");
    let typed = check_material(&material, &NoFunctions).unwrap();
    assert_eq!(typed.ty("sum/parts.cold"), Some(Type::Vec3));
    assert_eq!(library.dependencies(), ["functions/shade", "functions/split"]);
}

#[test]
fn a_function_that_calls_itself_is_refused() {
    let library = library(&[
        ("functions/a", "[outputs]\nv = \"f32\"\n[nodes]\nb = { op = \"functions/b\" }\n[output]\nv = \"b\"\n"),
        ("functions/b", "[outputs]\nv = \"f32\"\n[nodes]\na = { op = \"functions/a\" }\n[output]\nv = \"a\"\n"),
    ]);
    let material =
        MaterialGraph::parse("domain = \"sky\"\n[nodes]\nx = { op = \"functions/a\" }\n[output]\ncolor = \"x\"\n")
            .unwrap();
    let errors: Vec<String> =
        check_material(&material, &library).unwrap_err().iter().map(ToString::to_string).collect();
    assert_eq!(
        errors,
        [
            "node `x`: `functions/a`: broken: node `b`: `functions/b`: broken: node `a`: `functions/a`: calls itself (functions/a → functions/b → functions/a)"
        ]
    );
}

#[test]
fn broken_and_missing_functions_are_named() {
    let library = library(&[("functions/bad", "[outputs]\nv = \"f32\"\n[output]\nv = { op = \"nope\" }\n")]);
    let errors = |op: &str| {
        let material = MaterialGraph::parse(&format!(
            "domain = \"sky\"\n[nodes]\nx = {{ op = \"{op}\" }}\n[output]\ncolor = \"x\"\n"
        ))
        .unwrap();
        check_material(&material, &library).unwrap_err().iter().map(ToString::to_string).collect::<Vec<_>>()
    };
    assert_eq!(
        errors("functions/bad"),
        [
            "node `x`: `functions/bad`: broken: node `output.v`: no op `nope` (a built-in op, or a function's path: `functions/nope`)"
        ]
    );
    assert_eq!(errors("functions/gone"), ["node `x`: `functions/gone`: no function at `functions/gone`"]);
    assert_eq!(
        errors("functions/../secret"),
        ["node `x`: `functions/../secret`: `functions/../secret` isn't a path in the content folder"]
    );
    assert!(errors("engine:functions/fancy")[0].starts_with("node `x`: `engine:functions/fancy`: the engine has no such function (it has engine:functions/unlit, engine:functions/lambert"));
}

#[test]
fn an_inputs_default_can_be_a_stage_input_of_its_type() {
    let read = |inputs: &str| {
        FunctionGraph::parse(&format!("[inputs]\n{inputs}\n[outputs]\nv = \"vec3\"\n[output]\nv = \"p\"\n"))
            .map(|f| f.inputs[0].default.clone())
            .map_err(|e| show(&e))
    };
    assert_eq!(
        read("p = { type = \"vec3\", default = \"world_position\" }"),
        Ok(Some(InputDefault::Stage("world_position".into())))
    );
    for bad in ["\"uv\"", "\"nonsense\""] {
        let err = read(&format!("p = {{ type = \"vec3\", default = {bad} }}")).unwrap_err();
        assert!(err.contains("`default` isn't a vec3"), "{bad}: {err}");
    }
}

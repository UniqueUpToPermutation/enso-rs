//! The material compiler's WGSL (docs/design/materials.md, step 3),
//! composed with each domain's real prelude and validated by naga: one
//! material per domain that uses every built-in op, every kind of slot, a
//! `for_each` over the lights, a `branch`, `interpolate`, and the domain's
//! own stage inputs.
//!
//! The renderer declares the lights in step 4; until then the contract
//! (`EnsoLight`, `enso_light_count`, `enso_light`) is stubbed here.

use enso_visual::{
    compose_shader,
    enso_asset::{
        ShaderKind,
        graph::{EngineOnly, Library, MaterialGraph, compile_material},
    },
    wgpu::naga,
};

const LIGHTS_STUB: &str = "
struct EnsoLight { position: vec3<f32>, kind: u32, color: vec3<f32>, intensity: f32, direction: vec3<f32>, range: f32 };
fn enso_light_count() -> u32 { return 0u; }
fn enso_light(i: u32) -> EnsoLight { var light: EnsoLight; return light; }
";

const UNARY: &[&str] = &[
    "neg", "abs", "sign", "floor", "ceil", "round", "fract", "sqrt", "exp", "exp2", "log", "log2", "sin", "cos", "tan",
    "saturate",
];

/// A material of `domain` that uses everything the domain has.
fn everything(domain: ShaderKind) -> String {
    let mut nodes = Vec::<String>::new();
    let mut terms = Vec::<String>::new(); // f32 nodes, summed into the colour
    let mut term = |name: &str, node: String, nodes: &mut Vec<String>| {
        nodes.push(format!("{name} = {node}"));
        terms.push(name.to_owned());
    };
    for op in UNARY {
        term(&format!("u_{op}"), format!("{{ op = \"{op}\", x = \"rough\" }}"), &mut nodes);
    }
    for op in ["add", "sub", "mul", "div", "min", "max", "pow"] {
        // vec3 results, reduced to f32s
        nodes.push(format!("b_{op} = {{ op = \"{op}\", a = \"tint\", b = 0.5 }}"));
        term(&format!("r_{op}"), format!("{{ op = \"length\", x = \"b_{op}\" }}"), &mut nodes);
    }
    for (name, node) in [
        ("atan", "{ op = \"atan2\", y = \"rough\", x = 2.0 }"),
        ("step", "{ op = \"step\", edge = 0.5, x = \"rough\" }"),
        ("smooth", "{ op = \"smoothstep\", low = 0.0, high = 1.0, x = \"rough\" }"),
        ("clamp", "{ op = \"clamp\", x = \"rough\", low = 0.2, high = 0.8 }"),
        ("mix", "{ op = \"mix\", a = \"tint\", b = [0.0, 1.0, 0.0], t = \"rough\" }"),
        ("normalize", "{ op = \"normalize\", x = \"tint\" }"),
        ("reflect", "{ op = \"reflect\", incident = \"tint\", normal = [0.0, 1.0, 0.0] }"),
        ("cross", "{ op = \"cross\", a = \"tint\", b = [0.0, 0.0, 1.0] }"),
        ("v2", "{ op = \"vec2\", x = \"rough\", y = 1.0 }"),
        ("v4", "{ op = \"vec4\", x = \"rough\", y = 1.0, z = 0.0, w = -1.0 }"),
        ("app", "{ op = \"append\", a = \"tint\", b = \"rough\" }"),
        ("swz", "{ op = \"value\", x = \"tint.zyx\" }"),
        ("one", "{ op = \"value\", x = \"rough.xxxx\" }"),
    ] {
        nodes.push(format!("{name} = {node}"));
        term(&format!("len_{name}"), format!("{{ op = \"length\", x = \"{name}\" }}"), &mut nodes);
    }
    term("dot", "{ op = \"dot\", a = \"tint\", b = [1.0, 1.0, 1.0] }".into(), &mut nodes);
    term("dist", "{ op = \"distance\", a = \"tint\", b = [1.0, 1.0, 1.0] }".into(), &mut nodes);
    // Comparisons and logic, into bools, chosen between.
    for op in ["lt", "le", "gt", "ge", "eq", "ne"] {
        nodes.push(format!("c_{op} = {{ op = \"{op}\", a = \"rough\", b = 0.5 }}"));
    }
    nodes.push("logic = { op = \"or\", a = { op = \"and\", a = \"c_lt\", b = \"c_le\" }, b = { op = \"not\", x = { op = \"and\", a = \"c_gt\", b = { op = \"or\", a = \"c_ge\", b = { op = \"and\", a = \"c_eq\", b = \"c_ne\" } } } } }".into());
    term("sel", "{ op = \"select\", if = \"logic\", then = 1.0, else = -2.0 }".into(), &mut nodes);
    term(
        "br",
        "{ op = \"branch\", if = { op = \"and\", a = \"fancy\", b = \"logic\" }, then = { op = \"pow\", a = \"rough\", b = 2.2 }, else = \"rough\" }".into(),
        &mut nodes,
    );
    term(
        "texel",
        "{ op = \"length\", x = { op = \"sample\", texture = \"albedo\", uv = \"where\" } }".into(),
        &mut nodes,
    );
    term("inst", "{ op = \"mul\", a = \"pulse\", b = \"time\" }".into(), &mut nodes);
    term("dt", "{ op = \"value\", x = \"delta_time\" }".into(), &mut nodes);
    term("cam", "{ op = \"length\", x = \"camera_position\" }".into(), &mut nodes);

    // The domain's own stage inputs.
    let (where_uv, position, extra): (&str, &str, &[&str]) = match domain {
        ShaderKind::Mesh | ShaderKind::Skinned => {
            ("uv", "world_position", &["position", "normal", "world_normal", "view_dir", "vertex_color", "screen_uv"])
        }
        ShaderKind::Sprite => ("uv", "world_position", &["world_normal", "view_dir", "vertex_color", "screen_uv"]),
        ShaderKind::Text => (
            "uv",
            "world_position",
            &["world_normal", "view_dir", "vertex_color", "screen_uv", "text_coverage", "text_distance", "glyph_index"],
        ),
        ShaderKind::Sky => ("screen_uv", "camera_position", &["sky_dir"]),
    };
    nodes.push(format!("where = {{ op = \"value\", x = \"{where_uv}\" }}"));
    for input in extra {
        term(&format!("in_{input}"), format!("{{ op = \"length\", x = \"{input}\" }}"), &mut nodes);
    }
    if domain != ShaderKind::Sky {
        term(
            "smooth_v",
            "{ op = \"interpolate\", value = { op = \"length\", x = { op = \"mul\", a = \"world_position\", b = \"rough\" } } }".into(),
            &mut nodes,
        );
    }

    let mut sum = terms[0].clone();
    for t in &terms[1..] {
        sum = format!(
            "{{ op = \"add\", a = {}, b = \"{t}\" }}",
            if sum.starts_with('{') { sum } else { format!("\"{sum}\"") }
        );
    }
    let mut text = format!(
        r#"
domain = "{domain}"
[parameters]
tint   = {{ type = "vec3", default = [1.0, 0.5, 0.25] }}
rough  = {{ type = "f32", default = 0.5 }}
fancy  = {{ type = "bool", default = true }}
albedo = {{ type = "texture" }}
pulse  = {{ type = "f32", default = 1.0{per} }}

[nodes]
{nodes}
total = {sum}
lit   = {{ op = "engine:functions/lambert", base_color = "tint", normal = [0.0, 1.0, 0.0], position = "{position}" }}

[nodes.glow]
op   = "for_each"
over = "lights"
init = 0.0
[nodes.glow.body]
d    = {{ op = "light_direction", light = "item", position = "{position}" }}
fade = {{ op = "light_attenuation", light = "item", position = "{position}" }}
next = {{ op = "add", a = "acc", b = {{ op = "mul", a = {{ op = "dot", a = "d", b = "item.color" }}, b = {{ op = "mul", a = "fade", b = "item.intensity" }} }} }}
[nodes.glow.output]
acc = "next"

[output]
color   = {{ op = "add", a = {{ op = "mul", a = "lit", b = "total" }}, b = "glow" }}
"#,
        per = if domain == ShaderKind::Sky { "" } else { ", per = \"instance\"" },
        nodes = nodes.join("\n"),
    );
    if domain != ShaderKind::Sky {
        text.push_str("opacity = { op = \"saturate\", x = \"rough\" }\n");
    }
    if matches!(domain, ShaderKind::Mesh | ShaderKind::Skinned) {
        // Sampled per vertex (the top mip), an instance value per vertex.
        text = text
            .replace("[nodes.glow]", "tap = { op = \"sample\", texture = \"albedo\", uv = \"uv\" }\n\n[nodes.glow]");
        text.push_str(
            "offset  = { op = \"mul\", a = \"normal\", b = { op = \"mul\", a = \"pulse\", b = \"tap.x\" } }\n",
        );
    }
    text
}

fn validate(domain: ShaderKind, label: &str, text: &str) -> String {
    let material = MaterialGraph::parse(text).unwrap_or_else(|e| panic!("{label}: {e:?}\n{text}"));
    let compiled = compile_material(&material, &Library::new(EngineOnly)).unwrap_or_else(|errors| {
        let list: Vec<String> = errors.iter().map(ToString::to_string).collect();
        panic!("{label}: {}\n{text}", list.join("\n"))
    });
    let source = format!("{LIGHTS_STUB}{}", compiled.wgsl);
    let composed = compose_shader(domain, &source);
    let module = naga::front::wgsl::parse_str(&composed)
        .unwrap_or_else(|e| panic!("{label}: {}\n{}", e.emit_to_string(&composed), compiled.wgsl));
    naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
        .validate(&module)
        .unwrap_or_else(|e| panic!("{label}: {}\n{}", e.emit_to_string(&composed), compiled.wgsl));
    let entries: Vec<&str> = module.entry_points.iter().map(|e| e.name.as_str()).collect();
    assert!(entries.contains(&"fs_main"), "{label}: {entries:?}");
    assert_eq!(entries.contains(&"vs_main"), domain != ShaderKind::Sky, "{label}: {entries:?}");
    compiled.wgsl
}

#[test]
fn every_domains_generated_shader_validates() {
    for domain in ShaderKind::ALL {
        validate(domain, &format!("{domain}: everything"), &everything(domain));
    }
}

#[test]
fn the_smallest_materials_validate() {
    for domain in ShaderKind::ALL {
        validate(
            domain,
            &format!("{domain}: a constant"),
            &format!("domain = \"{domain}\"\n[output]\ncolor = [1.0, 0.0, 1.0]\n"),
        );
    }
}

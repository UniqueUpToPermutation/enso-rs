//! A node's value, seen (graph::view_node): a material changed to draw one
//! of its nodes as its colour, for the inspector's preview.

use enso_asset::{
    BlendMode,
    graph::{EngineOnly, Library, MaterialGraph, Point, Value, compile_material, evaluate, view_node},
};

const MATERIAL: &str = r#"
domain = "mesh"
blend = "alpha"

[nodes]
h     = { op = "mul", a = "uv.x", b = 2.0 }
both  = { op = "vec2", x = "h", y = 0.25 }
board = { op = "engine:functions/checker", cells = [2.0, 2.0] }
lit   = { op = "vec3", x = "h", y = 0.0, z = 1.0 }

[output]
color   = "lit"
opacity = 0.5
"#;

/// The colour `node` (its `output`) is drawn with at `uv`.
fn seen(node: &str, output: Option<&str>, uv: [f32; 2]) -> Vec<f32> {
    let material = MaterialGraph::parse(MATERIAL).unwrap();
    let functions = Library::new(EngineOnly);
    let view = view_node(&material, &functions, node, output).unwrap();
    assert_eq!(view.blend, BlendMode::Opaque, "not seen through");
    assert!(!view.graph.output.iter().any(|(n, _)| n == "opacity"));
    let compiled = compile_material(&view, &functions).unwrap();
    let values = evaluate(&compiled, &Point::default().with("uv", Value::vec2(uv.into())));
    values["color"].floats().to_vec()
}

#[test]
fn a_node_is_drawn_as_the_colour() {
    // A number: grey.
    assert_eq!(seen("h", None, [0.25, 0.5]), [0.5, 0.5, 0.5]);
    // A vec2: red and green.
    assert_eq!(seen("both", None, [0.25, 0.5]), [0.5, 0.25, 0.0]);
    // A vec3: itself; a function's output by name.
    assert_eq!(seen("lit", None, [0.25, 0.5]), [0.5, 0.0, 1.0]);
    assert_eq!(seen("board", Some("value"), [0.75, 0.25]), [1.0, 1.0, 1.0]);
}

#[test]
fn what_cant_be_seen_is_said() {
    let material = MaterialGraph::parse(MATERIAL).unwrap();
    let functions = Library::new(EngineOnly);
    let err = |node, output| view_node(&material, &functions, node, output).unwrap_err();
    assert!(err("nope", None).contains("no node `nope`"));
    assert!(err("board", Some("colour")).contains("no output `colour`"));
}

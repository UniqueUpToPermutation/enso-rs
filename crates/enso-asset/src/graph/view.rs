//! **A node's value, seen:** a material graph changed so that it draws one
//! of its nodes (the inspector's preview of a node, owner 2026-12-07: "I
//! would like to be able to view a node in a material and see what it
//! looks like"). Its `color` becomes the node's output, as a colour: a
//! number grey, a vec2 red and green, a vec3 as it is, a vec4's rgb. What
//! gives it its shape stays (`offset`, `normal`, `discard`; a sprite's and
//! text's `opacity`, which is the shape they cut out); a mesh's opacity
//! goes, so the value isn't seen through.

use super::{Constant, Domain, FunctionGraphs, Input, MaterialGraph, Node, Ref, Stage, Type, check_material, ops, output_stage};
use crate::{BlendMode, ShaderKind};

/// The id of the node making a number or a vec2 a colour (a name no file
/// is likely to use).
const VIEW: &str = "enso_view_node";

/// `material` drawing node `node`'s output `output` (`None`: its first) as
/// its colour. An `Err` says what's wrong: the graph doesn't check, no
/// such node, or an output that isn't a colour or a number.
pub fn view_node(
    material: &MaterialGraph,
    functions: &dyn FunctionGraphs,
    node: &str,
    output: Option<&str>,
) -> Result<MaterialGraph, String> {
    let typed = check_material(material, functions)
        .map_err(|errors| errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"))?;
    let found = material.graph.node(node).ok_or_else(|| format!("no node `{node}` in the graph"))?;
    let outputs = typed.outputs(node).ok_or_else(|| format!("`{node}` has no value of its own"))?;
    let (name, ty) = match output {
        Some(name) => outputs.iter().find(|(n, _)| n == name).ok_or_else(|| format!("`{node}` has no output `{name}`"))?,
        None => outputs.first().ok_or_else(|| format!("`{node}` has no outputs"))?,
    };
    // A built-in op's one output is the node itself; a function's by name.
    let base = if ops::builtin(&found.op).is_some() { Vec::new() } else { vec![name.clone()] };
    let at = |part: Option<&str>| {
        let mut path = base.clone();
        path.extend(part.map(str::to_owned));
        Input::Ref(Ref { base: node.to_owned(), path })
    };
    let zero = || Input::Constant(Constant::F32(0.0));
    let made = match ty {
        Type::Vec3 => None,
        Type::Vec4 => None,
        Type::F32 => Some(vec3(at(None), at(None), at(None))),
        Type::Vec2 => Some(vec3(at(Some("x")), at(Some("y")), zero())),
        other => return Err(format!("`{node}`'s `{name}` is a {other}: not something to see")),
    };
    let color = match (&made, ty) {
        (Some(_), _) => Input::Ref(Ref { base: VIEW.to_owned(), path: Vec::new() }),
        (None, Type::Vec4) => at(Some("rgb")),
        (None, _) => at(None),
    };

    let mut view = material.clone();
    let keeps_opacity = matches!(material.domain, Domain::Shader(ShaderKind::Sprite | ShaderKind::Text));
    view.graph.output.retain(|(out, _)| {
        out == "discard" || output_stage(out) == Stage::Vertex || (out == "opacity" && keeps_opacity)
    });
    view.graph.output.push(("color".into(), color));
    view.graph.nodes.extend(made);
    if !keeps_opacity {
        view.blend = BlendMode::Opaque;
    }
    Ok(view)
}

/// A `vec3` node of three inputs.
fn vec3(x: Input, y: Input, z: Input) -> Node {
    Node {
        id: VIEW.to_owned(),
        op: "vec3".to_owned(),
        inputs: vec![("x".into(), x), ("y".into(), y), ("z".into(), z)],
        body: None,
        inline: false,
        from_function: false,
        left_to_default: false,
        resolution: None,
    }
}

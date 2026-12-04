//! A material or a material function, described for its inspector
//! (docs/design/materials.md §9).
//!
//! `enso-content-builder --inspect <file>` prints a [`MaterialInspection`]
//! as JSON (for a `.function.toml`, one with [`MaterialInspection::function`]
//! set). The VS Code extension hands it to the
//! material inspector (`enso-webview`'s `material` app), which draws the
//! graph, the bindings, the shader and the errors. Plain data, so it builds
//! for WebAssembly. Values are text, as the files write them: the inspector
//! only shows them.

use serde::{Deserialize, Serialize};

/// Everything the inspector shows about one material, or one function.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MaterialInspection {
    /// The file, relative to the content folder
    /// (`materials/brick.material.toml`, `functions/rim.function.toml`).
    pub path: String,
    /// Set when the file is a function: its path (`functions/rim`), inputs
    /// and outputs (and `error` if it doesn't check). Then `graph` is the
    /// function's, `parameters` its inputs (with their defaults), and
    /// `domain`, `blend` and `compiled` are empty: a function compiles only
    /// inside a material.
    pub function: Option<InspectedFunction>,
    /// `"mesh"`, `"sprite"`, ...; empty when the file didn't parse.
    pub domain: String,
    /// `"opaque"`, `"alpha"` or `"additive"`.
    pub blend: String,
    pub double_sided: bool,
    pub parameters: Vec<InspectedParameter>,
    /// The graph as written; `None` when the file didn't parse.
    pub graph: Option<InspectedGraph>,
    /// The functions it calls, directly or not, each once, by path.
    pub functions: Vec<InspectedFunction>,
    /// `None` when it didn't compile (then `errors` says why).
    pub compiled: Option<CompiledInspection>,
    /// Every problem found, each naming the node and input it's about
    /// when it's about one.
    pub errors: Vec<InspectionError>,
}

/// One of a material's parameters.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InspectedParameter {
    pub name: String,
    /// `"f32"`, `"vec3"`, `"texture"`, ...
    pub ty: String,
    /// Its default: a value (`[1.0, 0.5, 0.2]`) or a texture's path
    /// (empty: white).
    pub default: String,
    /// `"material"` or `"instance"`.
    pub per: String,
}

/// A graph: nodes, and the outputs wired to them.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InspectedGraph {
    pub nodes: Vec<InspectedNode>,
    /// The graph's outputs (a material's `color`, a function's outputs, a
    /// body's `acc`, a compiled stage's outputs).
    pub outputs: Vec<InspectedPort>,
}

impl InspectedGraph {
    pub fn node(&self, id: &str) -> Option<&InspectedNode> {
        self.nodes.iter().find(|n| n.id == id)
    }
}

/// A node: its op, its inputs and where it runs.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InspectedNode {
    /// Its id in the file (`base`, `n_dot_l.x` for one written inline), or
    /// in a compiled stage its value (`v3`).
    pub id: String,
    /// A built-in op (`"mul"`) or a function's path (`"functions/rim"`).
    pub op: String,
    /// What it computes, when the compiler knows (`"vec3"`).
    pub ty: String,
    pub inputs: Vec<InspectedPort>,
    /// The stages it runs in (`"vertex"`, `"fragment"`, or both), as far as
    /// the material's graph says; empty inside a function, whose stages
    /// are its caller's.
    pub stages: Vec<String>,
    /// A `for_each`'s body, or a compiled `branch`'s two sides.
    pub body: Option<Box<InspectedGraph>>,
    /// Where the file's `[layout]` puts it.
    pub position: Option<[f32; 2]>,
}

/// An input or output and where its value comes from.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InspectedPort {
    pub name: String,
    /// As the file writes it: a reference (`texel.rgb`, `tint`, `uv`) or a
    /// constant (`0.5`).
    pub source: String,
    /// The node of the same graph (or, in a body, the graph around it) it
    /// comes from, if any: a wire.
    pub link: Option<String>,
}

/// A function a material calls.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InspectedFunction {
    /// `"functions/rim"`, `"engine:functions/lambert"`.
    pub path: String,
    /// Its inputs: name and type (`"vec3"`).
    pub inputs: Vec<(String, String)>,
    pub outputs: Vec<(String, String)>,
    /// `None` when it couldn't be read or checked (`error` says why).
    pub graph: Option<InspectedGraph>,
    pub error: Option<String>,
}

/// What the material compiled to.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CompiledInspection {
    /// The shader's key in the registry (`@shaders/<key>`).
    pub key: String,
    /// The canonical text, which the key is a hash of.
    pub text: String,
    /// The generated shader.
    pub wgsl: String,
    /// A graph per stage (`"vertex"`, `"fragment"`): canonical values.
    pub stages: Vec<(String, InspectedGraph)>,
    /// Value slots: `struct Material`'s (`s0`..) then `struct Instance`'s
    /// (`i0`..).
    pub slots: Vec<InspectedSlot>,
    /// Texture slots, `texture0`.. in order.
    pub textures: Vec<InspectedTexture>,
    /// The other materials of the content folder whose shader is this one
    /// (paths), as of the last build.
    pub shared_with: Vec<String>,
}

/// A value slot.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InspectedSlot {
    /// `s0`, `i0`, ...
    pub field: String,
    pub ty: String,
    /// The parameter it holds; `None` for a constant.
    pub parameter: Option<String>,
    /// This material's value.
    pub value: String,
}

/// A texture slot.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InspectedTexture {
    /// `texture0`, ...
    pub field: String,
    pub parameter: String,
    /// Its default texture's path (`None`: white).
    pub default: Option<String>,
}

/// A problem, with the node and input it's about (`node` is `"output"` for
/// the graph's outputs).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InspectionError {
    pub node: Option<String>,
    pub input: Option<String>,
    pub message: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_inspection_survives_json_and_missing_fields_default() {
        let inspection = MaterialInspection {
            path: "materials/a.material.toml".into(),
            domain: "mesh".into(),
            graph: Some(InspectedGraph {
                nodes: vec![InspectedNode {
                    id: "base".into(),
                    op: "mul".into(),
                    inputs: vec![InspectedPort { name: "a".into(), source: "tint".into(), link: None }],
                    stages: vec!["fragment".into()],
                    ..Default::default()
                }],
                outputs: vec![InspectedPort { name: "color".into(), source: "base".into(), link: Some("base".into()) }],
            }),
            errors: vec![InspectionError { node: Some("base".into()), input: None, message: "bad".into() }],
            ..Default::default()
        };
        let json = serde_json::to_string(&inspection).unwrap();
        assert_eq!(serde_json::from_str::<MaterialInspection>(&json).unwrap(), inspection);
        let sparse: MaterialInspection = serde_json::from_str(r#"{"path":"x","future":1}"#).unwrap();
        assert_eq!(sparse.path, "x");
        assert!(sparse.graph.is_none());
    }
}

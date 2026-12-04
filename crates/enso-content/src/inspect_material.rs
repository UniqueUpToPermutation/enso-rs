//! A material or a function described for its inspector
//! (docs/design/materials.md §9): [`inspect_material`] reads a material file
//! and its functions, compiles it, and describes all of it as a
//! [`MaterialInspection`]; [`inspect_function`] does the same for a
//! function file, short of compiling (a function compiles only inside a
//! material). [`inspect`] picks by the file's name
//! (`enso-content-builder --inspect` prints it as JSON).
//!
//! It never fails: whatever can't be read or compiled becomes an error in
//! the inspection, next to whatever could be. The inspector is most useful
//! exactly when a material is broken.

use std::{collections::BTreeSet, path::Path};

use enso_asset::{
    graph::{
        self, CompiledMaterial, FunctionGraph, FunctionGraphs, FunctionSource, Graph, GraphError, Input, InputDefault,
        InstrKind, Library, MaterialGraph, Operand, ParamDefault, Per, Stage, StageGraph, Typed, check_function,
        check_material, operand_text, output_stage,
    },
    import::material::SHADERS,
};
use enso_protocol::material::{
    CompiledInspection, InspectedFunction, InspectedGraph, InspectedNode, InspectedParameter, InspectedPort,
    InspectedSlot, InspectedTexture, InspectionError, MaterialInspection,
};

use crate::manifest::Manifest;

/// Describe the material or function at `path` (relative to `content`,
/// `/` separated): a `.function.toml` is a function, anything else a
/// material. `out`: see [`inspect_material`].
pub fn inspect(content: &Path, out: &Path, path: &str) -> MaterialInspection {
    if path.to_ascii_lowercase().ends_with(graph::EXTENSION) {
        inspect_function(content, path)
    } else {
        inspect_material(content, out, path)
    }
}

/// Describe the function at `path` (`functions/rim.function.toml`,
/// relative to `content`): its signature, its graph (typed when it
/// checks), the functions it calls, and every error.
pub fn inspect_function(content: &Path, path: &str) -> MaterialInspection {
    let mut inspection = MaterialInspection { path: path.to_owned(), ..Default::default() };
    let call = path[..path.len() - graph::EXTENSION.len()].to_owned();
    let mut signature = InspectedFunction { path: call, ..Default::default() };
    let file = path.split('/').fold(content.to_path_buf(), |dir, part| dir.join(part));
    let text = match std::fs::read_to_string(&file) {
        Ok(text) => text,
        Err(err) => {
            inspection.errors.push(error(format!("can't read {}: {err}", file.display())));
            inspection.function = Some(signature);
            return inspection;
        }
    };
    let function = match FunctionGraph::parse(&text) {
        Ok(function) => function,
        Err(errors) => {
            inspection.errors.extend(errors.iter().map(inspection_error));
            inspection.function = Some(signature);
            return inspection;
        }
    };
    signature.inputs = function.inputs.iter().map(|i| (i.name.clone(), i.ty.name().to_owned())).collect();
    signature.outputs = function.outputs.iter().map(|(n, t)| (n.clone(), t.name().to_owned())).collect();
    inspection.parameters = function
        .inputs
        .iter()
        .map(|i| InspectedParameter {
            name: i.name.clone(),
            ty: i.ty.name().to_owned(),
            default: match &i.default {
                Some(InputDefault::Value(value)) => value.to_string(),
                Some(InputDefault::Stage(name)) => name.clone(),
                None => String::new(),
            },
            per: "input".to_owned(),
        })
        .collect();
    let library = Library::new(graph::Folder(content.to_path_buf()));
    let typed = match check_function(&function, &library) {
        Ok(typed) => typed,
        Err(errors) => {
            inspection.errors.extend(errors.iter().map(inspection_error));
            Typed::default()
        }
    };
    inspection.graph = Some(described(&function.graph, &typed, ""));
    inspection.functions = functions(&function.graph, &library);
    inspection.function = Some(signature);
    inspection
}

/// Describe the material at `path` (relative to `content`, `/`
/// separated). `out` is the build's output folder: its manifest says which
/// other materials share the shader, as of the last build.
pub fn inspect_material(content: &Path, out: &Path, path: &str) -> MaterialInspection {
    let mut inspection = MaterialInspection { path: path.to_owned(), ..Default::default() };
    let file = path.split('/').fold(content.to_path_buf(), |dir, part| dir.join(part));
    let text = match std::fs::read_to_string(&file) {
        Ok(text) => text,
        Err(err) => {
            inspection.errors.push(error(format!("can't read {}: {err}", file.display())));
            return inspection;
        }
    };
    let material = match MaterialGraph::parse(&text) {
        Ok(material) => material,
        Err(errors) => {
            inspection.errors.extend(errors.iter().map(inspection_error));
            return inspection;
        }
    };
    inspection.domain = material.domain.name().to_owned();
    inspection.blend = blend_name(&material);
    inspection.double_sided = material.double_sided;
    inspection.parameters = material.parameters.iter().map(parameter).collect();

    let library = Library::new(graph::Folder(content.to_path_buf()));
    // Types, when it checks (the authored graph is drawn either way).
    let typed = check_material(&material, &library).ok().unwrap_or_default();
    let mut authored = described(&material.graph, &typed, "");
    let placed = placement(&material);
    for node in &mut authored.nodes {
        node.stages = placed.iter().filter(|(id, _)| *id == node.id).map(|(_, s)| s.name().to_owned()).collect();
        node.position = material.layout.iter().find(|(id, _)| *id == node.id).map(|(_, at)| *at);
    }
    inspection.graph = Some(authored);
    inspection.functions = functions(&material.graph, &library);

    match graph::compile_material(&material, &library) {
        Ok(compiled) => inspection.compiled = Some(compiled_inspection(&compiled, out, path)),
        Err(errors) => inspection.errors.extend(errors.iter().map(inspection_error)),
    }
    inspection
}

fn error(message: String) -> InspectionError {
    InspectionError { node: None, input: None, message }
}

fn inspection_error(err: &GraphError) -> InspectionError {
    InspectionError { node: err.node.clone(), input: err.input.clone(), message: err.message.clone() }
}

fn blend_name(material: &MaterialGraph) -> String {
    match material.blend {
        enso_asset::BlendMode::Opaque => "opaque",
        enso_asset::BlendMode::Alpha => "alpha",
        enso_asset::BlendMode::Additive => "additive",
    }
    .to_owned()
}

fn parameter(p: &graph::Parameter) -> InspectedParameter {
    InspectedParameter {
        name: p.name.clone(),
        ty: p.ty.name().to_owned(),
        default: match &p.default {
            ParamDefault::Value(value) => value.to_string(),
            ParamDefault::Texture(path) => path.clone().unwrap_or_default(),
        },
        per: match p.per {
            Per::Material => "material",
            Per::Instance => "instance",
        }
        .to_owned(),
    }
}

/// An authored graph, described. `prefix` scopes body nodes for their
/// types (`direct/`).
fn described(graph: &Graph, typed: &Typed, prefix: &str) -> InspectedGraph {
    described_in(graph, typed, prefix, &[])
}

/// `outer`: the ids of the graphs around a body, which its references may
/// name.
fn described_in(graph: &Graph, typed: &Typed, prefix: &str, outer: &[&Graph]) -> InspectedGraph {
    let mut scopes: Vec<&Graph> = vec![graph];
    scopes.extend_from_slice(outer);
    let port = |name: &str, input: &Input| {
        let (source, link) = match input {
            Input::Constant(value) => (value.to_string(), None),
            Input::Ref(r) => (r.to_string(), scopes.iter().any(|g| g.node(&r.base).is_some()).then(|| r.base.clone())),
        };
        InspectedPort { name: name.to_owned(), source, link }
    };
    let nodes = graph
        .nodes
        .iter()
        .map(|node| {
            let id = format!("{prefix}{}", node.id);
            InspectedNode {
                ty: typed.ty(&id).map(|t| t.name().to_owned()).unwrap_or_default(),
                inputs: node.inputs.iter().map(|(name, input)| port(name, input)).collect(),
                body: node.body.as_ref().map(|body| Box::new(described_in(body, typed, &format!("{id}/"), &scopes))),
                id: node.id.clone(),
                op: node.op.clone(),
                stages: Vec::new(),
                position: None,
            }
        })
        .collect();
    InspectedGraph { nodes, outputs: graph.output.iter().map(|(name, input)| port(name, input)).collect() }
}

/// The stages each top-level node of the material runs in, as written: a
/// node feeds a vertex output (`offset`, `normal`) or an `interpolate`
/// runs per vertex; one feeding anything else runs per pixel. A node can
/// do both (the compiler then computes it in each). `(id, stage)` pairs.
fn placement(material: &MaterialGraph) -> Vec<(String, Stage)> {
    fn mark(graph: &Graph, input: &Input, stage: Stage, placed: &mut Vec<(String, Stage)>) {
        let Input::Ref(r) = input else { return };
        let Some(node) = graph.node(&r.base) else { return };
        if placed.iter().any(|(id, s)| *id == node.id && *s == stage) {
            return;
        }
        placed.push((node.id.clone(), stage));
        let inner = if node.op == "interpolate" { Stage::Vertex } else { stage };
        for (_, input) in &node.inputs {
            mark(graph, input, inner, placed);
        }
        // A body's references to the graph around it.
        if let Some(body) = &node.body {
            for input in body.nodes.iter().flat_map(|n| n.inputs.iter().map(|(_, i)| i)) {
                mark(graph, input, inner, placed);
            }
        }
    }
    let has_vertex = graph::has_vertex_stage(material.domain);
    let mut placed = Vec::new();
    for (name, input) in &material.graph.output {
        let stage = if has_vertex { output_stage(name) } else { Stage::Fragment };
        mark(&material.graph, input, stage, &mut placed);
    }
    placed
}

/// Every function `graph` calls, directly or not, each once, in the order
/// first met.
fn functions<S: FunctionSource>(graph: &Graph, library: &Library<S>) -> Vec<InspectedFunction> {
    fn calls(graph: &Graph, into: &mut Vec<String>) {
        for node in &graph.nodes {
            if node.calls_function() && !into.contains(&node.op) {
                into.push(node.op.clone());
            }
            if let Some(body) = &node.body {
                calls(body, into);
            }
        }
    }
    let mut paths = Vec::new();
    calls(graph, &mut paths);
    let mut seen = BTreeSet::new();
    let mut found = Vec::new();
    let mut next = 0;
    while next < paths.len() {
        let path = paths[next].clone();
        next += 1;
        if !seen.insert(path.clone()) {
            continue;
        }
        let mut function = InspectedFunction { path: path.clone(), ..Default::default() };
        match library.function(&path) {
            Ok(graph_) => {
                function.inputs = graph_.inputs.iter().map(|i| (i.name.clone(), i.ty.name().to_owned())).collect();
                function.outputs = graph_.outputs.iter().map(|(n, t)| (n.clone(), t.name().to_owned())).collect();
                let typed = check_function(&graph_, library).ok().unwrap_or_default();
                function.graph = Some(described(&graph_.graph, &typed, ""));
                calls(&graph_.graph, &mut paths);
            }
            Err(err) => function.error = Some(err),
        }
        found.push(function);
    }
    found
}

fn compiled_inspection(compiled: &CompiledMaterial, out: &Path, path: &str) -> CompiledInspection {
    let shader = format!("{SHADERS}/{}.shader", compiled.key);
    let manifest = Manifest::load(out);
    let shared_with = manifest
        .shared
        .iter()
        .filter(|(source, shared)| *source != path && shared.contains(&shader))
        .map(|(source, _)| source.clone())
        .collect();
    let slot = |s: &graph::Slot| InspectedSlot {
        field: s.field.clone(),
        ty: s.ty.name().to_owned(),
        parameter: s.parameter.clone(),
        value: s.value.to_string(),
    };
    CompiledInspection {
        key: compiled.key.clone(),
        text: compiled.text.clone(),
        wgsl: compiled.wgsl.clone(),
        stages: compiled.stages().map(|(stage, g)| (stage.name().to_owned(), stage_graph(g))).collect(),
        slots: compiled.uniforms.iter().chain(&compiled.instance).map(slot).collect(),
        textures: compiled
            .textures
            .iter()
            .enumerate()
            .map(|(n, t)| InspectedTexture {
                field: format!("texture{n}"),
                parameter: t.parameter.clone(),
                default: t.default.clone(),
            })
            .collect(),
        shared_with,
    }
}

/// A compiled stage as a graph: an instruction is a node (`v3`), its
/// arguments its inputs (`a0`, ..).
fn stage_graph(stage: &StageGraph) -> InspectedGraph {
    let mut graph = block(&stage.block);
    graph.outputs = stage.outputs.iter().map(|(name, operand)| port(name, operand)).collect();
    graph
}

fn port(name: &str, operand: &Operand) -> InspectedPort {
    let link = match operand.base {
        graph::Base::Value(n) => Some(format!("v{n}")),
        _ => None,
    };
    InspectedPort { name: name.to_owned(), source: operand_text(operand), link }
}

fn block(instrs: &[graph::Instr]) -> InspectedGraph {
    let nodes = instrs
        .iter()
        .map(|instr| {
            let (op, inputs, body) = match &instr.kind {
                InstrKind::Op { op, args } => {
                    (op.clone(), args.iter().enumerate().map(|(k, a)| port(&format!("a{k}"), a)).collect(), None)
                }
                InstrKind::ForEach { init, body, next } => {
                    let mut inner = block(body);
                    inner.outputs = vec![port("acc", next)];
                    (
                        "for_each".to_owned(),
                        vec![port("lights", &stage_operand("lights")), port("init", init)],
                        Some(inner),
                    )
                }
                InstrKind::Branch { condition, then, then_value, otherwise, else_value } => {
                    let mut inner = block(then);
                    inner.nodes.extend(block(otherwise).nodes);
                    inner.outputs = vec![port("then", then_value), port("else", else_value)];
                    ("branch".to_owned(), vec![port("condition", condition)], Some(inner))
                }
            };
            InspectedNode {
                id: format!("v{}", instr.id),
                op,
                ty: instr.ty.name().to_owned(),
                inputs,
                stages: Vec::new(),
                body: body.map(Box::new),
                position: None,
            }
        })
        .collect();
    InspectedGraph { nodes, outputs: Vec::new() }
}

fn stage_operand(name: &str) -> Operand {
    Operand { base: graph::Base::Stage(name.to_owned()), path: Vec::new() }
}

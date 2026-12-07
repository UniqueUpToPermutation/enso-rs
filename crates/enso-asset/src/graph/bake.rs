//! Baking a texture graph (domain `texture`, docs/design/asset-graphs.md),
//! **a texture at a time**: every node is a block that makes a texture
//! (one per output) from the textures its inputs name, at its own
//! `resolution`, and the graph's `[output]` is encoded as 8-bit RGBA.
//!
//! - **Per-texel ops** (`add`, `mix`, `smoothstep`, ...) run once per
//!   texel of their node's texture, as a shader would (the evaluator's
//!   [`apply_op`]); an input of another size is read smoothly where the
//!   texel is (bilinear, wrapping), a number or a parameter is the same
//!   everywhere, `uv`/`pixel`/`texture_size` are the texel's own.
//! - **A function** (`engine:functions/fbm`) runs once per texel too (its
//!   inputs that texel's values): compiled once, as a material with free
//!   outputs, and evaluated.
//! - **Whole-texture ops** read their input's whole texture: `lookup`
//!   (read it anywhere: move, tile, turn, warp), `blur`, `autolevels`,
//!   `height_normal`; and `sample` reads a texture parameter's picture.
//!
//! The blocks run in a phased workstream's Parallel phase, side by side
//! where the links allow (their rows in parallel too). On the CPU, not the
//! GPU, so the same graph gives the same bytes on every machine: what lets
//! content keep one file per distinct texture. What identifies the texture
//! ([`BakePlan::key`]) is the plan's canonical text: each node's op, its
//! inputs, its size, numbered from the output (names don't count).
//!
//! The colour a graph computes is **linear**, as a material's is: an sRGB
//! texture stores it encoded, so a shader sampling it gets the value back.
//! A data texture (`srgb = false`) stores it as it is.

use std::{collections::HashMap, fmt::Write as _, sync::Arc};

use enso_block::{Block, Child, Io, Key, LinkError, Linker, Nothing, Phase, Phased, Ports, Registrar, Spec, Workstream};
use glam::{Vec2, Vec3, Vec4};
use rayon::prelude::*;

use super::{
    CompiledMaterial, Constant, FunctionGraphs, Graph, GraphError, Input, MaterialGraph, ParamDefault, Parameter,
    Point, Ref, TextureSettings, Type, Typed, Value, apply_op, check_material, compile_material, evaluate,
    eval::swizzle, fnv1a, ops, wgsl::TEXTURE_INPUTS,
};

/// Bump when baking gives other bytes for the same plan (it's part of the
/// key, so old files aren't taken for new ones).
const BAKE_VERSION: u32 = 2;

// ---- textures ---------------------------------------------------------------------

/// A texture a node made: a `ty` per texel (`channels` floats; a bool is
/// 0 or 1), rows top-down.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub ty: Type,
    pub width: u32,
    pub height: u32,
    pub data: Arc<[f32]>,
}

impl Field {
    /// Floats per texel.
    pub fn channels(&self) -> usize {
        self.ty.width().unwrap_or(1)
    }

    /// `ty` texels `size` big, each `f(x, y)`; rows in parallel.
    fn from_fn(ty: Type, size: (u32, u32), f: impl Fn(u32, u32) -> Value + Sync) -> Field {
        let mut fields = fill(&[ty], size, |x, y, out| out[0] = f(x, y));
        fields.pop().expect("one")
    }

    /// The texel at (`x`, `y`), wrapping.
    fn texel(&self, x: i64, y: i64) -> Vec4 {
        let (w, h) = (self.width as i64, self.height as i64);
        let (x, y) = (x.rem_euclid(w) as usize, y.rem_euclid(h) as usize);
        let n = self.channels();
        let at = (y * self.width as usize + x) * n;
        let mut v = Vec4::ZERO;
        for k in 0..n {
            v[k] = self.data[at + k];
        }
        v
    }

    fn value(&self, v: Vec4) -> Value {
        match self.ty {
            Type::Bool => Value::Bool(v.x > 0.5),
            ty => Value::Float { v, width: ty.width().unwrap_or(1) },
        }
    }

    /// Texel (`x`, `y`) (inside it).
    pub fn at(&self, x: u32, y: u32) -> Value {
        self.value(self.texel(x as i64, y as i64))
    }

    /// Its value at `uv` (0..1 across it; wrapping), smoothly between the
    /// texels' centres.
    pub fn sample(&self, uv: Vec2) -> Value {
        let (fx, fy) = (uv.x * self.width as f32 - 0.5, uv.y * self.height as f32 - 0.5);
        let (x0, y0) = (fx.floor(), fy.floor());
        let (tx, ty) = (fx - x0, fy - y0);
        let (x0, y0) = (x0 as i64, y0 as i64);
        let top = self.texel(x0, y0).lerp(self.texel(x0 + 1, y0), tx);
        let bottom = self.texel(x0, y0 + 1).lerp(self.texel(x0 + 1, y0 + 1), tx);
        self.value(top.lerp(bottom, ty))
    }

    fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }
}

/// Fields of `tys`, `size` big, each texel's values from `f(x, y, out)`;
/// rows in parallel.
fn fill(tys: &[Type], (w, h): (u32, u32), f: impl Fn(u32, u32, &mut [Value]) + Sync) -> Vec<Field> {
    let widths: Vec<usize> = tys.iter().map(|t| t.width().unwrap_or(1)).collect();
    let rows: Vec<Vec<Vec<f32>>> = (0..h)
        .into_par_iter()
        .map(|y| {
            let mut out: Vec<Vec<f32>> = widths.iter().map(|n| Vec::with_capacity(w as usize * n)).collect();
            let mut values = vec![Value::f32(0.0); tys.len()];
            for x in 0..w {
                f(x, y, &mut values);
                for ((buffer, value), &n) in out.iter_mut().zip(&values).zip(&widths) {
                    let v = match value {
                        Value::Float { v, .. } => *v,
                        Value::Bool(b) => Vec4::splat(f32::from(u8::from(*b))),
                        Value::Light(_) => Vec4::ZERO,
                    };
                    buffer.extend_from_slice(&v.to_array()[..n]);
                }
            }
            out
        })
        .collect();
    tys.iter()
        .enumerate()
        .map(|(k, &ty)| {
            let data: Vec<f32> = rows.iter().flat_map(|row| row[k].iter().copied()).collect();
            Field { ty, width: w, height: h, data: data.into() }
        })
        .collect()
}

/// A node's textures, one per output.
#[derive(Debug, Clone, Default)]
pub struct Fields(pub Vec<Field>);

// ---- the plan -----------------------------------------------------------------------

/// Where a node input's value comes from.
#[derive(Debug, Clone)]
enum Source {
    /// A number written in the graph, or a parameter's value.
    Value(Value),
    /// `uv`, `pixel` or `texture_size`: the reading texel's (then a swizzle).
    Stage(String, Option<String>),
    /// Planned node `node`'s output `output` (then a swizzle).
    Node { node: usize, output: usize, swizzle: Option<String> },
    /// A texture parameter's picture.
    Picture(Arc<Field>),
}

/// What a node does.
#[derive(Clone)]
enum Kind {
    Op(&'static ops::Op),
    /// `sample`: a picture read at uv.
    Sample,
    /// A function, run per texel: compiled, the slot of each input it's
    /// given (by input index; `None`: unused), its outputs' names there.
    Call { compiled: Arc<CompiledMaterial>, slots: Vec<Option<u32>>, outputs: Vec<String> },
    Lookup,
    Blur,
    Autolevels,
    HeightNormal,
    /// The graph's `[output]`: `color` (and `opacity`) at the graph's size.
    Output,
}

/// A node to bake.
#[derive(Clone)]
struct Planned {
    /// Its id in the file (`output` for the outputs): its block's key.
    id: String,
    /// The op as written (`mul`, `engine:functions/fbm`).
    op: String,
    kind: Kind,
    /// Its inputs: name, type, source.
    inputs: Vec<(String, Type, Source)>,
    /// Its outputs: name, type.
    outputs: Vec<(String, Type)>,
    size: (u32, u32),
}

/// A texture graph checked and planned: what each node makes and from
/// what, in an order where every node comes after what it reads. Built
/// into blocks by [`workstream`](Self::workstream), or baked by
/// [`bake`](Self::bake).
pub struct BakePlan {
    nodes: Vec<Planned>,
    settings: TextureSettings,
    text: String,
}

impl BakePlan {
    /// The canonical text: what the texture is (names don't count).
    pub fn text(&self) -> &str {
        &self.text
    }

    /// What identifies the baked texture: a hash of the canonical text
    /// (16 hex digits).
    pub fn key(&self) -> String {
        format!("{:016x}", fnv1a(self.text.as_bytes()))
    }

    pub fn settings(&self) -> TextureSettings {
        self.settings
    }

    /// Its blocks, built (not yet stepped): `Nothing` → the nodes (the
    /// Parallel phase, their encoder last) → `Nothing`.
    pub fn workstream(&self) -> Result<Workstream, String> {
        let root = Phased::new(Nothing, BakeGraph::new(self), Nothing)
            .named(Phase::Begin, "start")
            .named(Phase::Parallel, "bake")
            .named(Phase::End, "done");
        Workstream::build(root).map_err(|err| err.to_string())
    }

    /// Bake it: the texels, 8-bit RGBA, rows top-down (`uv` (0, 0) the
    /// top-left corner).
    pub fn bake(&self) -> Result<Vec<u8>, String> {
        let mut ws = self.workstream()?;
        ws.step();
        let graph = ws.parallel::<BakeGraph>().ok_or("the bake's blocks")?;
        let encode = graph.encode.ok_or("the encoder")?;
        ws.get(encode).and_then(|e| e.texels.clone()).ok_or_else(|| "the encoder made nothing".to_owned())
    }
}

/// Check `graph` (a texture graph) and plan its bake: `functions` for the
/// functions it calls, `values` for its parameters (in place of their
/// defaults), `pictures` to read a texture parameter's picture (by its
/// path in the content folder).
pub fn plan_bake(
    graph: &MaterialGraph,
    functions: &dyn FunctionGraphs,
    values: &[(String, Constant)],
    pictures: &dyn Fn(&str) -> Result<Field, String>,
) -> Result<BakePlan, Vec<GraphError>> {
    let typed = check_material(graph, functions)?;
    let mut planner = Planner { graph, functions, values, pictures, typed, nodes: Vec::new(), done: HashMap::new(), errors: Vec::new() };
    planner.refuse_what_a_texture_lacks(&graph.graph);
    if !planner.errors.is_empty() {
        return Err(planner.errors);
    }
    planner.output();
    if !planner.errors.is_empty() {
        return Err(planner.errors);
    }
    let text = canonical(&planner.nodes, &graph.texture);
    Ok(BakePlan { nodes: planner.nodes, settings: graph.texture, text })
}

struct Planner<'g> {
    graph: &'g MaterialGraph,
    functions: &'g dyn FunctionGraphs,
    values: &'g [(String, Constant)],
    pictures: &'g dyn Fn(&str) -> Result<Field, String>,
    typed: Typed,
    nodes: Vec<Planned>,
    /// Node id → its index in `nodes`, once planned.
    done: HashMap<String, usize>,
    errors: Vec<GraphError>,
}

impl Planner<'_> {
    fn graph_size(&self) -> (u32, u32) {
        (self.graph.texture.width, self.graph.texture.height)
    }

    /// What a texel doesn't have: stage inputs other than `uv`, `pixel`,
    /// `texture_size`, and lights (`for_each`).
    fn refuse_what_a_texture_lacks(&mut self, graph: &Graph) {
        let lacks = |name: &str| ops::stage_input(name).is_some() && !TEXTURE_INPUTS.contains(&name);
        let message =
            |name: &str| format!("`{name}` isn't available in a texture graph (it has `uv`, `pixel`, `texture_size`)");
        for node in &graph.nodes {
            if node.op == "for_each" {
                self.errors.push(GraphError::node(&node.id, "a texture graph has no lights to run a `for_each` over"));
            }
            if node.inputs.is_empty() && lacks(&node.op) {
                self.errors.push(GraphError::node(&node.id, message(&node.op)));
            }
            for (name, input) in &node.inputs {
                if let Input::Ref(r) = input
                    && self.is_stage(&r.base)
                    && lacks(&r.base)
                {
                    self.errors.push(GraphError::at(&node.id, name, message(&r.base)));
                }
            }
        }
        for (name, input) in &graph.output {
            if let Input::Ref(r) = input
                && self.is_stage(&r.base)
                && lacks(&r.base)
            {
                self.errors.push(GraphError::at("output", name, message(&r.base)));
            }
        }
    }

    /// A reference's base is a stage input: not a node or a parameter.
    fn is_stage(&self, base: &str) -> bool {
        self.graph.graph.node(base).is_none() && self.parameter(base).is_none()
    }

    fn parameter(&self, name: &str) -> Option<&Parameter> {
        self.graph.parameters.iter().find(|p| p.name == name)
    }

    /// The graph's outputs, and every node they read.
    fn output(&mut self) {
        let mut inputs = Vec::new();
        for name in ["color", "opacity"] {
            let Some((_, input)) = self.graph.graph.output.iter().find(|(n, _)| n == name) else { continue };
            let ty = self.input_type("output", name);
            if let Some(source) = self.source(input, "output", name) {
                inputs.push((name.to_owned(), ty, source));
            }
        }
        let outputs = inputs.iter().map(|(n, t, _)| (n.clone(), *t)).collect();
        let size = self.graph_size();
        self.nodes.push(Planned { id: "output".into(), op: "output".into(), kind: Kind::Output, inputs, outputs, size });
    }

    fn input_type(&self, node: &str, input: &str) -> Type {
        self.typed.inputs.get(&(node.to_owned(), input.to_owned())).copied().unwrap_or(Type::F32)
    }

    /// Where input `input` of `node` gets its value; the node it reads
    /// planned first.
    fn source(&mut self, value: &Input, node: &str, input: &str) -> Option<Source> {
        let reference = match value {
            Input::Constant(c) => return Some(Source::Value(Value::constant(c))),
            Input::Ref(r) => r,
        };
        let path = |r: &Ref| (!r.path.is_empty()).then(|| r.path.join("."));
        if self.graph.graph.node(&reference.base).is_some() {
            let index = self.node(&reference.base)?;
            let planned = &self.nodes[index];
            // `node.output` (then a swizzle), or the only output swizzled.
            let named = reference.path.first().and_then(|p| planned.outputs.iter().position(|(n, _)| n == p));
            let (output, rest) = match named {
                Some(k) => (k, reference.path[1..].join(".")),
                None => (0, reference.path.join(".")),
            };
            return Some(Source::Node { node: index, output, swizzle: (!rest.is_empty()).then_some(rest) });
        }
        if let Some(parameter) = self.parameter(&reference.base).cloned() {
            return match &parameter.default {
                ParamDefault::Texture(Some(path)) => match (self.pictures)(path) {
                    Ok(field) => Some(Source::Picture(Arc::new(field))),
                    Err(message) => {
                        self.errors.push(GraphError::at(node, input, format!("texture `{path}`: {message}")));
                        None
                    }
                },
                ParamDefault::Texture(None) => {
                    self.errors.push(GraphError::at(node, input, format!("texture `{}` has no picture", parameter.name)));
                    None
                }
                ParamDefault::Value(default) => {
                    let given = self.values.iter().find(|(n, _)| *n == parameter.name).map(|(_, c)| c);
                    let value = Value::constant(given.filter(|c| c.ty() == default.ty()).unwrap_or(default));
                    Some(Source::Value(match path(reference) {
                        Some(part) => swizzle(value, &part),
                        None => value,
                    }))
                }
            };
        }
        Some(Source::Stage(reference.base.clone(), path(reference)))
    }

    /// Plan node `id` (once), and what it reads first.
    fn node(&mut self, id: &str) -> Option<usize> {
        if let Some(&index) = self.done.get(id) {
            return Some(index);
        }
        let node = self.graph.graph.node(id).expect("a node of the graph").clone();
        let outputs = self.typed.outputs(id).map(<[_]>::to_vec).unwrap_or_default();
        let builtin = ops::builtin(&node.op);
        // Inputs in a fixed order: the op's, or (a function's) by name.
        let names: Vec<String> = match builtin {
            Some(op) => op.inputs.iter().map(|n| (*n).to_owned()).collect(),
            None => node.inputs.iter().map(|(n, _)| n.clone()).collect(),
        };
        let mut inputs = Vec::new();
        for name in &names {
            let Some(value) = node.input(name) else { continue };
            let ty = self.input_type(id, name);
            inputs.push((name.clone(), ty, self.source(value, id, name)?));
        }
        let kind = match builtin {
            Some(op) => match op.name {
                "lookup" => Kind::Lookup,
                "blur" => Kind::Blur,
                "autolevels" => Kind::Autolevels,
                "height_normal" => Kind::HeightNormal,
                "sample" => Kind::Sample,
                _ => Kind::Op(op),
            },
            None => self.call(&node.op, id, &inputs, &outputs)?,
        };
        // Its size: its own, or its first texture input's.
        let first = inputs.iter().find_map(|(_, _, s)| match s {
            Source::Node { node, .. } => Some(self.nodes[*node].size),
            Source::Picture(field) => Some(field.size()),
            _ => None,
        });
        let size = node.resolution.unwrap_or_default().size(first, self.graph_size());
        let index = self.nodes.len();
        self.nodes.push(Planned { id: id.to_owned(), op: node.op.clone(), kind, inputs, outputs, size });
        self.done.insert(id.to_owned(), index);
        Some(index)
    }

    /// Function `path`, called by node `id` with `inputs`, compiled to run
    /// once per texel: a texture graph of one call whose parameters are
    /// the inputs it's given, its outputs the function's.
    fn call(&mut self, path: &str, id: &str, inputs: &[(String, Type, Source)], outputs: &[(String, Type)]) -> Option<Kind> {
        let mut parameters = Vec::new();
        let mut call = super::Node {
            id: "call".into(),
            op: path.to_owned(),
            inputs: Vec::new(),
            body: None,
            inline: false,
            from_function: false,
            left_to_default: false,
            resolution: None,
        };
        for (name, ty, _) in inputs {
            let Some(zero) = zero(*ty) else {
                let message = format!("a {ty} can't go into a function in a texture graph (it runs once per texel)");
                self.errors.push(GraphError::at(id, name, message));
                return None;
            };
            let parameter = format!("in_{name}");
            parameters.push(Parameter {
                name: parameter.clone(),
                ty: *ty,
                default: ParamDefault::Value(zero),
                range: None,
                per: Default::default(),
            });
            call.inputs.push((name.clone(), Input::Ref(Ref::to(parameter))));
        }
        let names: Vec<String> = (0..outputs.len()).map(|k| format!("out{k}")).collect();
        let output = outputs
            .iter()
            .zip(&names)
            .map(|((name, _), out)| (out.clone(), Input::Ref(Ref { base: "call".into(), path: vec![name.clone()] })))
            .collect();
        let wrapper = MaterialGraph {
            domain: super::Domain::Texture,
            blend: Default::default(),
            double_sided: false,
            texture: self.graph.texture,
            parameters,
            graph: Graph { nodes: vec![call], output },
            layout: Vec::new(),
            comments: Vec::new(),
            free_outputs: true,
        };
        match compile_material(&wrapper, self.functions) {
            Ok(compiled) => {
                let slots = inputs
                    .iter()
                    .map(|(name, _, _)| {
                        let parameter = format!("in_{name}");
                        compiled.uniforms.iter().position(|s| s.parameter.as_deref() == Some(&parameter)).map(|k| k as u32)
                    })
                    .collect();
                Some(Kind::Call { compiled: Arc::new(compiled), slots, outputs: names })
            }
            Err(errors) => {
                for error in errors {
                    self.errors.push(GraphError::node(id, format!("`{path}`: {}", error.message)));
                }
                None
            }
        }
    }
}

/// Zero of `ty`, for a parameter's default (`None`: not a value).
fn zero(ty: Type) -> Option<Constant> {
    Some(match ty {
        Type::F32 => Constant::F32(0.0),
        Type::Vec2 => Constant::Vec2(Vec2::ZERO),
        Type::Vec3 => Constant::Vec3(Vec3::ZERO),
        Type::Vec4 => Constant::Vec4(Vec4::ZERO),
        Type::Bool => Constant::Bool(false),
        _ => return None,
    })
}

/// The plan as text: what the texture is. Nodes are numbered in plan
/// order (from the output, inputs in a fixed order), so names don't count.
fn canonical(nodes: &[Planned], settings: &TextureSettings) -> String {
    let mut text = String::new();
    let TextureSettings { width, height, srgb, mips } = settings;
    let _ = writeln!(text, "bake {BAKE_VERSION} size {width} {height} srgb {srgb} mips {mips}");
    for (k, node) in nodes.iter().enumerate() {
        let op = match &node.kind {
            // A function by what it computes (its compiled text).
            Kind::Call { compiled, .. } => format!("call {}", compiled.key),
            _ => node.op.clone(),
        };
        let (w, h) = node.size;
        let _ = write!(text, "#{k} = {op} {w}x{h} (");
        for (name, ty, source) in &node.inputs {
            let _ = write!(text, " {name}:{ty}=");
            let _ = match source {
                Source::Value(v) => write!(text, "{:?}", v_floats(v)),
                Source::Stage(name, part) => write!(text, "{name}{}", part.as_ref().map(|p| format!(".{p}")).unwrap_or_default()),
                Source::Node { node, output, swizzle } => {
                    write!(text, "#{node}.{output}{}", swizzle.as_ref().map(|p| format!(".{p}")).unwrap_or_default())
                }
                Source::Picture(field) => {
                    let bytes: Vec<u8> = field.data.iter().flat_map(|f| f.to_le_bytes()).collect();
                    write!(text, "picture {}x{} {:016x}", field.width, field.height, fnv1a(&bytes))
                }
            };
        }
        let _ = writeln!(text, " )");
    }
    text
}

fn v_floats(v: &Value) -> Vec<f32> {
    match v {
        Value::Bool(b) => vec![f32::from(u8::from(*b))],
        other => other.floats().to_vec(),
    }
}

// ---- the blocks -----------------------------------------------------------------------

/// The bake's Parallel phase: a block per node, linked by what each reads,
/// then the encoder.
pub struct BakeGraph {
    planned: Vec<Planned>,
    settings: TextureSettings,
    nodes: Vec<Child<BakeNode>>,
    /// The block turning the output into 8-bit RGBA.
    pub encode: Option<Child<Encode>>,
}

impl BakeGraph {
    fn new(plan: &BakePlan) -> Self {
        Self { planned: plan.nodes.clone(), settings: plan.settings, nodes: Vec::new(), encode: None }
    }
}

impl Ports for BakeGraph {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}

    fn doc(&self) -> &'static str {
        "The texture graph's nodes, each a block making a texture from the textures it reads (side by side where \
         the links allow), and the encoder making the output 8-bit RGBA."
    }
}

impl Block for BakeGraph {
    fn register(&mut self, r: &mut Registrar<'_>) {
        for planned in std::mem::take(&mut self.planned) {
            let (key, label) = (planned.id.clone(), planned.id.clone());
            self.nodes.push(r.child(Spec::new(Key::named(&key), label), BakeNode::new(planned)));
        }
        self.encode = Some(r.child(Spec::new(Key::named("#encode"), "encode"), Encode::new(self.settings)));
    }

    fn link(&mut self, l: &mut Linker<'_>) -> Result<(), LinkError> {
        for &to in &self.nodes {
            let reads: Vec<(usize, enso_block::In<Fields>)> = l[to].reads.clone();
            for (from, input) in reads {
                let output = l[self.nodes[from]].out;
                l.connect(output, input)?;
            }
        }
        if let (Some(encode), Some(&output)) = (self.encode, self.nodes.last()) {
            let (from, to) = (l[output].out, l[encode].output);
            l.connect(from, to)?;
        }
        Ok(())
    }
}

/// A texture graph's node: makes its textures (one per output) from those
/// it reads, at its size.
pub struct BakeNode {
    planned: Planned,
    /// An input per node it reads: (that node's index, the input).
    reads: Vec<(usize, enso_block::In<Fields>)>,
    out: enso_block::Out<Fields>,
}

impl BakeNode {
    fn new(planned: Planned) -> Self {
        Self { planned, reads: Vec::new(), out: Default::default() }
    }

    /// The fields its inputs read, by input index.
    fn read(&self, io: &Io) -> Vec<Option<Field>> {
        let fields: HashMap<usize, Fields> =
            self.reads.iter().map(|(node, port)| (*node, io.read(*port).clone())).collect();
        self.planned
            .inputs
            .iter()
            .map(|(_, _, source)| match source {
                Source::Node { node, output, .. } => fields.get(node).and_then(|f| f.0.get(*output).cloned()),
                Source::Picture(field) => Some((**field).clone()),
                _ => None,
            })
            .collect()
    }
}

impl Ports for BakeNode {
    fn register_ports(&mut self, r: &mut Registrar<'_>) {
        let mut seen = Vec::new();
        for (name, _, source) in &self.planned.inputs {
            if let Source::Node { node, .. } = source
                && !seen.contains(node)
            {
                seen.push(*node);
                self.reads.push((*node, r.input(Spec::from(name.as_str()), Fields::default())));
            }
        }
        self.out = r.output("textures", Fields::default());
    }

    fn doc(&self) -> &'static str {
        match &self.planned.kind {
            Kind::Op(op) => op.doc,
            Kind::Sample => "A texture parameter's picture, read at uv for each texel.",
            Kind::Call { .. } => "A function, run once per texel (its inputs that texel's values): a texture per output.",
            Kind::Lookup | Kind::Blur | Kind::Autolevels | Kind::HeightNormal => {
                ops::builtin(&self.planned.op).map_or("", |op| op.doc)
            }
            Kind::Output => "The graph's outputs, `color` (and `opacity`), at the graph's size.",
        }
    }
}

impl Block for BakeNode {
    fn process(&mut self, io: &Io) {
        let fields = self.read(io);
        let made = Inputs { planned: &self.planned, fields: &fields }.make();
        *io.write(self.out) = Fields(made);
    }
}

/// A node's inputs while it bakes.
struct Inputs<'a> {
    planned: &'a Planned,
    /// The texture each input reads (a node's or a picture), by index.
    fields: &'a [Option<Field>],
}

impl Inputs<'_> {
    fn size(&self) -> (u32, u32) {
        self.planned.size
    }

    fn uv(&self, x: u32, y: u32) -> Vec2 {
        let (w, h) = self.size();
        Vec2::new((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32)
    }

    fn stage(&self, name: &str, uv: Vec2) -> Value {
        let size = Vec2::new(self.size().0 as f32, self.size().1 as f32);
        match name {
            "pixel" => Value::vec2(uv * size),
            "texture_size" => Value::vec2(size),
            _ => Value::vec2(uv),
        }
    }

    /// Input `i` at texel (`x`, `y`).
    fn at(&self, i: usize, x: u32, y: u32) -> Value {
        match (&self.planned.inputs[i].2, &self.fields[i]) {
            (Source::Node { swizzle: part, .. }, Some(field)) => {
                let value = if field.size() == self.size() { field.at(x, y) } else { field.sample(self.uv(x, y)) };
                part.as_ref().map_or(value, |p| swizzle(value, p))
            }
            _ => self.at_uv(i, self.uv(x, y)),
        }
    }

    /// Input `i` at `uv` (anywhere: `lookup`).
    fn at_uv(&self, i: usize, uv: Vec2) -> Value {
        let (_, _, source) = &self.planned.inputs[i];
        match (source, &self.fields[i]) {
            (Source::Value(v), _) => *v,
            (Source::Stage(name, part), _) => {
                let value = self.stage(name, uv);
                part.as_ref().map_or(value, |p| swizzle(value, p))
            }
            (Source::Node { swizzle: part, .. }, Some(field)) => {
                let value = field.sample(uv);
                part.as_ref().map_or(value, |p| swizzle(value, p))
            }
            (Source::Picture(field), _) => field.sample(uv),
            (Source::Node { .. }, None) => Value::f32(0.0),
        }
    }

    /// Input `i` as a whole texture, at this node's size.
    fn field(&self, i: usize) -> Field {
        let (_, ty, source) = &self.planned.inputs[i];
        if let (Source::Node { swizzle: None, .. }, Some(field)) = (source, &self.fields[i])
            && field.size() == self.size()
        {
            return field.clone();
        }
        Field::from_fn(*ty, self.size(), |x, y| self.at(i, x, y))
    }

    fn index(&self, name: &str) -> usize {
        self.planned.inputs.iter().position(|(n, _, _)| n == name).expect("checked: every input is given")
    }

    fn out_type(&self, k: usize) -> Type {
        self.planned.outputs.get(k).map_or(Type::F32, |(_, t)| *t)
    }

    /// The node's textures.
    fn make(&self) -> Vec<Field> {
        let size = self.size();
        match &self.planned.kind {
            Kind::Op(op) => {
                let ty = self.out_type(0);
                let n = self.planned.inputs.len();
                vec![Field::from_fn(ty, size, |x, y| {
                    let args: Vec<Value> = (0..n).map(|i| self.at(i, x, y)).collect();
                    apply_op(op.name, &args, ty)
                })]
            }
            Kind::Sample => {
                let (texture, uv) = (self.index("texture"), self.index("uv"));
                vec![Field::from_fn(Type::Vec4, size, |x, y| {
                    let at = self.at(uv, x, y).widen(2);
                    let value = self.at_uv(texture, Vec2::new(at.x, at.y));
                    Value::vec4(value.widen(4))
                })]
            }
            Kind::Call { compiled, slots, outputs } => {
                let tys: Vec<Type> = (0..outputs.len()).map(|k| self.out_type(k)).collect();
                let slot_count = compiled.uniforms.len();
                let texture_size = self.stage("texture_size", Vec2::ZERO);
                fill(&tys, size, |x, y, out| {
                    let uv = self.uv(x, y);
                    let mut point = Point::default()
                        .with("uv", Value::vec2(uv))
                        .with("pixel", self.stage("pixel", uv))
                        .with("texture_size", texture_size);
                    point.uniforms = vec![None; slot_count];
                    for (i, slot) in slots.iter().enumerate() {
                        if let Some(slot) = slot {
                            point.uniforms[*slot as usize] = Some(self.at(i, x, y));
                        }
                    }
                    let values = evaluate(compiled, &point);
                    for (k, name) in outputs.iter().enumerate() {
                        out[k] = values.get(name).copied().unwrap_or(Value::f32(0.0));
                    }
                })
            }
            Kind::Lookup => {
                let (x_in, uv_in) = (self.index("x"), self.index("uv"));
                vec![Field::from_fn(self.out_type(0), size, |x, y| {
                    let at = self.at(uv_in, x, y).widen(2);
                    self.at_uv(x_in, Vec2::new(at.x, at.y))
                })]
            }
            Kind::Blur => {
                let radius = self.at(self.index("radius"), 0, 0).as_f32().max(0.0);
                vec![blur(&self.field(self.index("x")), radius)]
            }
            Kind::Autolevels => vec![autolevels(&self.field(self.index("x")))],
            Kind::HeightNormal => {
                let strength = self.at(self.index("strength"), 0, 0).as_f32();
                vec![height_normal(&self.field(self.index("height")), strength)]
            }
            Kind::Output => (0..self.planned.inputs.len()).map(|i| self.field(i)).collect(),
        }
    }
}

/// `field` blurred (a Gaussian, wrapping): `radius` a part of its size,
/// two standard deviations.
fn blur(field: &Field, radius: f32) -> Field {
    let pass = |field: &Field, horizontal: bool| {
        let across = if horizontal { field.width } else { field.height };
        let sigma = (radius * across as f32 / 2.0).max(1e-3);
        let reach = (sigma * 3.0).ceil() as i64;
        let weights: Vec<f32> = (-reach..=reach).map(|d| (-(d * d) as f32 / (2.0 * sigma * sigma)).exp()).collect();
        let total: f32 = weights.iter().sum();
        Field::from_fn(field.ty, field.size(), |x, y| {
            let mut sum = Vec4::ZERO;
            for (k, weight) in weights.iter().enumerate() {
                let d = k as i64 - reach;
                let (sx, sy) = if horizontal { (x as i64 + d, y as i64) } else { (x as i64, y as i64 + d) };
                sum += field.texel(sx, sy) * *weight;
            }
            field.value(sum / total)
        })
    };
    if radius <= 0.0 {
        return field.clone();
    }
    pass(&pass(field, true), false)
}

/// `field` stretched so each channel's lowest value is 0 and its highest 1.
fn autolevels(field: &Field) -> Field {
    let n = field.channels();
    let (mut low, mut high) = (vec![f32::MAX; n], vec![f32::MIN; n]);
    for texel in field.data.chunks(n) {
        for k in 0..n {
            low[k] = low[k].min(texel[k]);
            high[k] = high[k].max(texel[k]);
        }
    }
    let data: Vec<f32> = field
        .data
        .chunks(n)
        .flat_map(|texel| {
            (0..n).map(|k| if high[k] > low[k] { (texel[k] - low[k]) / (high[k] - low[k]) } else { 0.0 }).collect::<Vec<_>>()
        })
        .collect();
    Field { data: data.into(), ..field.clone() }
}

/// The normal map of height map `field`, as a normal map stores it: 0..1,
/// green up (the image's top). `strength` scales the slopes (per uv).
fn height_normal(field: &Field, strength: f32) -> Field {
    let (w, h) = (field.width as f32, field.height as f32);
    Field::from_fn(Type::Vec3, field.size(), |x, y| {
        let (x, y) = (x as i64, y as i64);
        let height = |dx: i64, dy: i64| field.texel(x + dx, y + dy).x;
        let du = (height(1, 0) - height(-1, 0)) * w / 2.0;
        let dv = (height(0, 1) - height(0, -1)) * h / 2.0;
        // v grows down the image; up is -v.
        let normal = Vec3::new(-du * strength, dv * strength, 1.0).normalize();
        Value::vec3(normal * 0.5 + 0.5)
    })
}

/// Makes the graph's output 8-bit RGBA: `color` (vec3, or vec4 with its
/// alpha), `opacity` the alpha if given; sRGB-encoded if the texture is.
pub struct Encode {
    settings: TextureSettings,
    output: enso_block::In<Fields>,
    /// What it made, read after the step.
    pub texels: Option<Vec<u8>>,
}

impl Encode {
    fn new(settings: TextureSettings) -> Self {
        Self { settings, output: Default::default(), texels: None }
    }
}

impl Ports for Encode {
    fn register_ports(&mut self, r: &mut Registrar<'_>) {
        self.output = r.input("output", Fields::default());
    }

    fn doc(&self) -> &'static str {
        "The graph's output as 8-bit RGBA: its colour, sRGB-encoded for a colour texture, and its opacity as alpha."
    }
}

impl Block for Encode {
    fn process(&mut self, io: &Io) {
        let fields = io.read(self.output).clone();
        let Some(color) = fields.0.first() else { return };
        let opacity = fields.0.get(1);
        let srgb = self.settings.srgb;
        let channel = |v: f32| if srgb { linear_to_srgb(v) } else { v };
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        let mut texels = Vec::with_capacity(color.width as usize * color.height as usize * 4);
        for y in 0..color.height {
            for x in 0..color.width {
                let c = color.texel(x as i64, y as i64);
                let rgb = if color.channels() == 1 { Vec3::splat(c.x) } else { c.truncate() };
                let alpha = match opacity {
                    Some(o) => o.texel(x as i64, y as i64).x,
                    None if color.channels() == 4 => c.w,
                    None => 1.0,
                };
                texels.extend([byte(channel(rgb.x)), byte(channel(rgb.y)), byte(channel(rgb.z)), byte(alpha)]);
            }
        }
        self.texels = Some(texels);
    }
}

/// The sRGB encoding of a linear value, as the GPU decodes it back.
fn linear_to_srgb(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// The linear value of an sRGB-encoded one (a picture's colour, read).
pub(crate) fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srgb_encoding_matches_the_standard() {
        assert_eq!(linear_to_srgb(0.0), 0.0);
        assert!((linear_to_srgb(1.0) - 1.0).abs() < 1e-6);
        // Linear 0.214 is sRGB ~0.5 (mid grey).
        assert!((linear_to_srgb(0.214) - 0.5).abs() < 0.01);
        assert!((srgb_to_linear(linear_to_srgb(0.3)) - 0.3).abs() < 1e-5);
    }

    #[test]
    fn a_field_samples_smoothly_and_wraps() {
        let field = Field { ty: Type::F32, width: 2, height: 1, data: vec![0.0, 1.0].into() };
        assert_eq!(field.sample(Vec2::new(0.25, 0.5)).as_f32(), 0.0, "the first texel's centre");
        assert_eq!(field.sample(Vec2::new(0.5, 0.5)).as_f32(), 0.5, "between");
        assert_eq!(field.sample(Vec2::new(1.0, 0.5)).as_f32(), 0.5, "wrapping back to the first");
    }
}

//! The material compiler (docs/design/materials.md §4): a checked material
//! expanded, placed in stages, lowered to instructions in a canonical
//! order, its parameters and constants made slots; the canonical text and
//! its key; the WGSL ([`super::wgsl`]).
//!
//! **Canonical:** each stage is lowered by walking back from its outputs
//! in a fixed order (the domain's outputs, then each op's inputs in their
//! declared order), numbering instructions and slots as they're met.
//! Nothing in that order depends on node ids, parameter names or values,
//! or where things are in the file, so two materials that compute the
//! same thing lower to the same text. Equal operations in one block are
//! merged.
//!
//! **Stages:** the fragment stage is lowered first; an `interpolate` there
//! becomes a varying, whose value the vertex stage computes (after the
//! domain's vertex outputs). A node both stages need is computed in both.
//!
//! **Blocks:** a node goes in the innermost `branch` side or `for_each`
//! body that holds every use of it (so what a branch skips isn't
//! computed), but never into a body it isn't in (what a body reads from
//! outside is computed once, before the loop), and a `sample` never into a
//! branch (sampling needs every pixel of a quad to take the same path).

use std::{
    collections::{BTreeMap, HashMap},
    fmt::Write as _,
};

use super::{
    Constant, FunctionGraphs, Graph, GraphError, Input, MaterialGraph, NoFunctions, Node, ParamDefault, Per, Ref, Type,
    Typed, check_material, expand_material, ops, wgsl,
};
use crate::ShaderKind;

/// A shader stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Stage {
    Vertex,
    Fragment,
}

impl Stage {
    pub fn name(self) -> &'static str {
        match self {
            Self::Vertex => "vertex",
            Self::Fragment => "fragment",
        }
    }
}

/// A material, compiled.
#[derive(Debug, Clone, PartialEq)]
pub struct CompiledMaterial {
    pub domain: ShaderKind,
    /// `None` for a domain without a vertex stage of its own (the sky), or
    /// when nothing runs per vertex (no vertex outputs, no varyings).
    pub vertex: Option<StageGraph>,
    pub fragment: StageGraph,
    /// What the vertex stage hands the fragment stage (`interpolate`s), by
    /// index.
    pub varyings: Vec<Type>,
    /// Fields of `struct Material` (`s0`, `s1`, ..), by index.
    pub uniforms: Vec<Slot>,
    /// Fields of `struct Instance` (`i0`, ..).
    pub instance: Vec<Slot>,
    /// `texture0`.. in order.
    pub textures: Vec<TextureSlot>,
    /// The canonical text: what identifies the shader.
    pub text: String,
    /// A hash of `text` (16 hex digits).
    pub key: String,
    /// The shader: WGSL against the domain's prelude.
    pub wgsl: String,
}

impl CompiledMaterial {
    /// Its stage graphs.
    pub fn stages(&self) -> impl Iterator<Item = (Stage, &StageGraph)> {
        self.vertex.iter().map(|g| (Stage::Vertex, g)).chain([(Stage::Fragment, &self.fragment)])
    }
}

/// A value slot: a field of `struct Material` or `struct Instance`, with
/// this material's value for it. A `bool` is an `f32` field (0 or 1).
#[derive(Debug, Clone, PartialEq)]
pub struct Slot {
    /// `s0`, `i0`, ...
    pub field: String,
    pub ty: Type,
    pub value: Constant,
    /// The parameter it holds; `None` for an input left to its default.
    pub parameter: Option<String>,
    /// For an input a call left to its default (M18): the call and the
    /// input (`lit/power`).
    pub default_of: Option<String>,
}

/// A texture slot: `texture<index>`.
#[derive(Debug, Clone, PartialEq)]
pub struct TextureSlot {
    pub parameter: String,
    /// Its default texture's path (`None`: white).
    pub default: Option<String>,
}

/// A stage, lowered: its instructions (the top block) and its outputs.
#[derive(Debug, Clone, PartialEq)]
pub struct StageGraph {
    pub block: Vec<Instr>,
    /// The domain's outputs of this stage; the vertex stage's varyings are
    /// `varying0`, ...
    pub outputs: Vec<(String, Operand)>,
}

/// One instruction: `v<id>: <ty> = ...`.
#[derive(Debug, Clone, PartialEq)]
pub struct Instr {
    pub id: u32,
    pub ty: Type,
    pub kind: InstrKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum InstrKind {
    /// A built-in op.
    Op { op: String, args: Vec<Operand> },
    /// Fold `body` over the lights: `acc` starts as `init`, becomes `next`.
    ForEach { init: Operand, body: Vec<Instr>, next: Operand },
    /// `then` or `otherwise`, only the one taken computed.
    Branch { condition: Operand, then: Vec<Instr>, then_value: Operand, otherwise: Vec<Instr>, else_value: Operand },
}

/// An instruction's argument: a base, then a path (a light's field, a
/// swizzle).
#[derive(Debug, Clone, PartialEq)]
pub struct Operand {
    pub base: Base,
    pub path: Vec<String>,
}

impl Operand {
    fn of(base: Base) -> Self {
        Self { base, path: Vec::new() }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Base {
    /// An instruction's result.
    Value(u32),
    /// A field of `struct Material`.
    Uniform(u32),
    /// A field of `struct Instance`.
    Instance(u32),
    /// `texture<n>`.
    Texture(u32),
    /// A stage input (`uv`, `time`, `lights`).
    Stage(String),
    /// A varying, in the fragment stage.
    Varying(u32),
    /// The light of the `for_each` with this id.
    Item(u32),
    /// The value so far of the `for_each` with this id.
    Acc(u32),
    /// A function's constant, written into the code.
    Literal(Constant),
}

/// Compile `material` (checked and expanded here, with `functions`).
pub fn compile_material(
    material: &MaterialGraph,
    functions: &dyn FunctionGraphs,
) -> Result<CompiledMaterial, Vec<GraphError>> {
    check_material(material, functions)?;
    let expanded = expand_material(material, functions)?;
    let typed = check_material(&expanded, &NoFunctions)?;
    let mut lowering = Lowering::new(&expanded, &typed);
    let fragment = lowering.stage(Stage::Fragment);
    let has_vertex = wgsl::has_vertex_stage(expanded.domain);
    let vertex_outputs = expanded.graph.output.iter().any(|(n, _)| wgsl::output_stage(n) == Stage::Vertex);
    let vertex =
        (has_vertex && (vertex_outputs || !lowering.varyings.is_empty())).then(|| lowering.stage(Stage::Vertex));
    if lowering.textures.len() > wgsl::MAX_TEXTURES {
        lowering.errors.push(GraphError::file(format!(
            "{} textures: a material has at most {}",
            lowering.textures.len(),
            wgsl::MAX_TEXTURES
        )));
    }
    if expanded.domain == ShaderKind::Sky {
        for slot in &lowering.instance {
            let name = slot.parameter.as_deref().unwrap_or_default();
            lowering
                .errors
                .push(GraphError::file(format!("parameter `{name}` is per instance, but the sky has no instances")));
        }
    }
    if !lowering.errors.is_empty() {
        return Err(lowering.errors);
    }
    let mut compiled = CompiledMaterial {
        domain: expanded.domain,
        vertex,
        fragment,
        varyings: lowering.varyings.iter().map(|(_, ty)| *ty).collect(),
        uniforms: lowering.uniforms,
        instance: lowering.instance,
        textures: lowering.textures,
        text: String::new(),
        key: String::new(),
        wgsl: String::new(),
    };
    compiled.text = canonical_text(&compiled);
    compiled.key = format!("{:016x}", fnv1a(compiled.text.as_bytes()));
    compiled.wgsl = wgsl::generate(&compiled);
    Ok(compiled)
}

// ---- lowering --------------------------------------------------------------------------

/// A node of the expanded graph, by scoped key (`direct/next`).
struct NodeInfo<'m> {
    node: &'m Node,
    /// The `for_each` nodes it's inside, outermost first.
    scope: Vec<String>,
}

/// What a reference names.
enum Target {
    Node(String),
    Item(String),
    Acc(String),
    Parameter(String),
    Stage(String),
}

/// Where a node goes: inside which `for_each` bodies and `branch` sides.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Ctx {
    Body(String),
    Then(String),
    Else(String),
}

/// How a node uses one of its dependencies.
#[derive(Clone, Copy)]
enum Role {
    Plain,
    Then,
    Else,
    Body,
}

/// What both stages share: the nodes, and the slots (a parameter or
/// constant is one slot whichever stage reads it).
struct Lowering<'m> {
    material: &'m MaterialGraph,
    typed: &'m Typed,
    nodes: HashMap<String, NodeInfo<'m>>,
    uniforms: Vec<Slot>,
    instance: Vec<Slot>,
    textures: Vec<TextureSlot>,
    parameters: HashMap<String, Base>,
    constants: HashMap<(String, String), u32>,
    /// `interpolate` nodes, by varying index, with their type.
    varyings: Vec<(String, Type)>,
    errors: Vec<GraphError>,
}

impl<'m> Lowering<'m> {
    fn new(material: &'m MaterialGraph, typed: &'m Typed) -> Self {
        let mut nodes = HashMap::new();
        collect(&material.graph, "", &[], &mut nodes);
        Self {
            material,
            typed,
            nodes,
            uniforms: Vec::new(),
            instance: Vec::new(),
            textures: Vec::new(),
            parameters: HashMap::new(),
            constants: HashMap::new(),
            varyings: Vec::new(),
            errors: Vec::new(),
        }
    }

    fn stage(&mut self, stage: Stage) -> StageGraph {
        let mut roots: Vec<(String, Root)> = self
            .material
            .graph
            .output
            .iter()
            .filter(|(name, _)| wgsl::output_stage(name) == stage)
            .map(|(name, input)| (name.clone(), Root::Output(input.clone())))
            .collect();
        // The domain's order, not the file's.
        roots.sort_by_key(|(name, _)| wgsl::output_order(name));
        if stage == Stage::Vertex {
            for (k, (key, _)) in self.varyings.iter().enumerate() {
                roots.push((format!("varying{k}"), Root::Interpolated(key.clone())));
            }
        }
        let mut lower = StageLowering::new(self, stage);
        lower.place(&roots);
        let outputs = roots.iter().map(|(name, root)| (name.clone(), lower.root(root))).collect();
        let block = lower.pending.remove(&Vec::new()).unwrap_or_default();
        StageGraph { block, outputs }
    }

    /// What `r`, read in `scope`, names.
    fn resolve(&self, scope: &[String], r: &Ref) -> Target {
        for depth in (0..=scope.len()).rev() {
            if depth > 0 {
                let body = &scope[depth - 1];
                match r.base.as_str() {
                    "item" => return Target::Item(body.clone()),
                    "acc" => return Target::Acc(body.clone()),
                    _ => {}
                }
            }
            let key = match depth {
                0 => r.base.clone(),
                _ => format!("{}/{}", scope[depth - 1], r.base),
            };
            if self.nodes.get(&key).is_some_and(|n| n.scope.len() == depth) {
                return Target::Node(key);
            }
        }
        if self.material.parameters.iter().any(|p| p.name == r.base) {
            Target::Parameter(r.base.clone())
        } else {
            Target::Stage(r.base.clone())
        }
    }

    /// The slot holding parameter `name`.
    fn parameter(&mut self, name: &str) -> Base {
        if let Some(base) = self.parameters.get(name) {
            return base.clone();
        }
        let parameter = self.material.parameters.iter().find(|p| p.name == name).expect("checked");
        let base = match (&parameter.default, parameter.per) {
            (ParamDefault::Texture(default), _) => {
                self.textures.push(TextureSlot { parameter: name.to_owned(), default: default.clone() });
                Base::Texture(self.textures.len() as u32 - 1)
            }
            (ParamDefault::Value(value), Per::Instance) => {
                let n = self.instance.len() as u32;
                self.instance.push(Slot {
                    field: format!("i{n}"),
                    ty: parameter.ty,
                    value: *value,
                    parameter: Some(name.to_owned()),
                    default_of: None,
                });
                Base::Instance(n)
            }
            (ParamDefault::Value(value), Per::Material) => {
                let n = self.uniforms.len() as u32;
                self.uniforms.push(Slot {
                    field: format!("s{n}"),
                    ty: parameter.ty,
                    value: *value,
                    parameter: Some(name.to_owned()),
                    default_of: None,
                });
                Base::Uniform(n)
            }
        };
        self.parameters.insert(name.to_owned(), base.clone());
        base
    }

    /// The slot holding the default that `key` (a call's input left out,
    /// `lit/power`: M18) stands for.
    fn constant(&mut self, key: &str, input: &str, value: Constant) -> Base {
        let n = *self.constants.entry((key.to_owned(), input.to_owned())).or_insert_with(|| {
            let n = self.uniforms.len() as u32;
            self.uniforms.push(Slot {
                field: format!("s{n}"),
                ty: value.ty(),
                value,
                parameter: None,
                default_of: Some(key.to_owned()),
            });
            n
        });
        Base::Uniform(n)
    }
}

fn collect<'m>(graph: &'m Graph, prefix: &str, scope: &[String], out: &mut HashMap<String, NodeInfo<'m>>) {
    for node in &graph.nodes {
        let key = format!("{prefix}{}", node.id);
        if let Some(body) = &node.body {
            let inner: Vec<String> = scope.iter().cloned().chain([key.clone()]).collect();
            collect(body, &format!("{key}/"), &inner, out);
        }
        out.insert(key, NodeInfo { node, scope: scope.to_vec() });
    }
}

/// A stage output's source.
#[derive(Clone)]
enum Root {
    /// An output of the material, in the top scope.
    Output(Input),
    /// The value of an `interpolate` node (a varying).
    Interpolated(String),
}

struct StageLowering<'l, 'm> {
    l: &'l mut Lowering<'m>,
    stage: Stage,
    /// Each node's block.
    ctx: HashMap<String, Vec<Ctx>>,
    memo: HashMap<String, Operand>,
    /// Blocks being filled, by context.
    pending: BTreeMap<Vec<Ctx>, Vec<Instr>>,
    /// Equal operations in one block: their result.
    merged: HashMap<(Vec<Ctx>, String), u32>,
    for_each_ids: HashMap<String, u32>,
    next_id: u32,
}

impl<'l, 'm> StageLowering<'l, 'm> {
    fn new(l: &'l mut Lowering<'m>, stage: Stage) -> Self {
        Self {
            l,
            stage,
            ctx: HashMap::new(),
            memo: HashMap::new(),
            pending: BTreeMap::new(),
            merged: HashMap::new(),
            for_each_ids: HashMap::new(),
            next_id: 0,
        }
    }

    fn info(&self, key: &str) -> &NodeInfo<'m> {
        &self.l.nodes[key]
    }

    /// Whether node `key` is an `interpolate` this stage reads as a varying.
    fn is_varying(&self, key: &str) -> bool {
        self.stage == Stage::Fragment
            && self.info(key).node.op == "interpolate"
            && wgsl::has_vertex_stage(self.l.material.domain)
    }

    /// The nodes `key` depends on, how, in canonical order.
    fn deps(&self, key: &str) -> Vec<(Role, String)> {
        let info = self.info(key);
        let node = info.node;
        let mut out = Vec::new();
        let mut add = |role: Role, scope: &[String], input: Option<&Input>| {
            if let Some(Input::Ref(r)) = input
                && let Target::Node(k) = self.l.resolve(scope, r)
            {
                out.push((role, k));
            }
        };
        match node.op.as_str() {
            _ if self.is_varying(key) => {}
            "for_each" => {
                add(Role::Plain, &info.scope, node.input("over"));
                add(Role::Plain, &info.scope, node.input("init"));
                let inner: Vec<String> = info.scope.iter().cloned().chain([key.to_owned()]).collect();
                let next = node.body.as_ref().and_then(|b| b.output.iter().find(|(n, _)| n == "acc")).map(|(_, i)| i);
                add(Role::Body, &inner, next);
            }
            "branch" => {
                add(Role::Plain, &info.scope, node.input("if"));
                add(Role::Then, &info.scope, node.input("then"));
                add(Role::Else, &info.scope, node.input("else"));
            }
            op => {
                for name in ops::builtin(op).map(|o| o.inputs).unwrap_or_default() {
                    add(Role::Plain, &info.scope, node.input(name));
                }
            }
        }
        out
    }

    /// Every node's block: the innermost one holding all its uses.
    fn place(&mut self, roots: &[(String, Root)]) {
        // Post-order from the roots: every node after what it depends on.
        let mut order = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut root_nodes = Vec::new();
        for (_, root) in roots {
            let target = match root {
                Root::Output(Input::Ref(r)) => match self.l.resolve(&[], r) {
                    Target::Node(k) => Some(k),
                    _ => None,
                },
                Root::Interpolated(key) => match self.info(key).node.input("value") {
                    Some(Input::Ref(r)) => match self.l.resolve(&[], r) {
                        Target::Node(k) => Some(k),
                        _ => None,
                    },
                    _ => None,
                },
                Root::Output(Input::Constant(_)) => None,
            };
            if let Some(k) = target {
                self.visit(&k, &mut seen, &mut order);
                root_nodes.push(k);
            }
        }
        let mut ctx: HashMap<String, Vec<Ctx>> = root_nodes.into_iter().map(|k| (k, Vec::new())).collect();
        for key in order.iter().rev() {
            let mut own = ctx.remove(key).unwrap_or_default();
            let info = self.info(key);
            // Not into a body it isn't in; a sample not into a branch.
            let cut = own.iter().position(|c| match c {
                Ctx::Body(f) => !info.scope.contains(f),
                Ctx::Then(_) | Ctx::Else(_) => info.node.op == "sample",
            });
            if let Some(cut) = cut {
                own.truncate(cut);
            }
            for (role, dep) in self.deps(key) {
                let mut via = own.clone();
                match role {
                    Role::Plain => {}
                    Role::Then => via.push(Ctx::Then(key.clone())),
                    Role::Else => via.push(Ctx::Else(key.clone())),
                    Role::Body => via.push(Ctx::Body(key.clone())),
                }
                let merged = match ctx.remove(&dep) {
                    Some(other) => common_prefix(&other, &via),
                    None => via,
                };
                ctx.insert(dep, merged);
            }
            self.ctx.insert(key.clone(), own);
        }
    }

    fn visit(&self, key: &str, seen: &mut std::collections::HashSet<String>, order: &mut Vec<String>) {
        if !seen.insert(key.to_owned()) {
            return;
        }
        for (_, dep) in self.deps(key) {
            self.visit(&dep, seen, order);
        }
        order.push(key.to_owned());
    }

    fn root(&mut self, root: &Root) -> Operand {
        match root {
            Root::Output(input) => self.input_value(input, "", &[], "output"),
            Root::Interpolated(key) => {
                let input = self.info(key).node.input("value").cloned().expect("checked");
                self.input_value(&input, key, &[], "value")
            }
        }
    }

    /// An input of node `key` (in `scope`).
    fn input(&mut self, key: &str, name: &str) -> Operand {
        let info = self.info(key);
        let scope = info.scope.clone();
        let input = info.node.input(name).cloned().expect("checked");
        self.input_value(&input, key, &scope, name)
    }

    fn input_value(&mut self, input: &Input, key: &str, scope: &[String], name: &str) -> Operand {
        match input {
            // A number is written into the code (M9), but an input a
            // material's call left to its default is a slot (M18).
            Input::Constant(c) => {
                let left_to_default = self.l.nodes.get(key).is_some_and(|i| i.node.left_to_default);
                if left_to_default {
                    Operand::of(self.l.constant(key, name, *c))
                } else {
                    Operand::of(Base::Literal(*c))
                }
            }
            Input::Ref(r) => {
                let mut path = r.path.clone();
                let mut operand = match self.l.resolve(scope, r) {
                    Target::Node(k) => {
                        if path.first().is_some_and(|p| p == super::OUT) {
                            path.remove(0);
                        }
                        self.node(&k)
                    }
                    Target::Item(f) => Operand::of(Base::Item(self.for_each_ids[&f])),
                    Target::Acc(f) => Operand::of(Base::Acc(self.for_each_ids[&f])),
                    Target::Parameter(p) => Operand::of(self.l.parameter(&p)),
                    Target::Stage(s) => self.stage_input(&s, key),
                };
                operand.path.extend(path);
                operand
            }
        }
    }

    fn stage_input(&mut self, name: &str, user: &str) -> Operand {
        if name != "lights" && !wgsl::stage_input_available(self.l.material.domain, self.stage, name) {
            let user = if user.is_empty() { "output" } else { user };
            self.l.errors.push(GraphError::node(
                user,
                format!(
                    "`{name}` isn't available in a {} material's {} stage",
                    self.l.material.domain.name(),
                    self.stage.name()
                ),
            ));
        }
        Operand::of(Base::Stage(name.to_owned()))
    }

    /// Node `key`'s value, lowering it the first time.
    fn node(&mut self, key: &str) -> Operand {
        if let Some(done) = self.memo.get(key) {
            return done.clone();
        }
        let info = self.info(key);
        let node = info.node;
        let scope: Vec<String> = info.scope.to_vec();
        let in_body = !scope.is_empty();
        let ty = self.l.typed.ty(key).unwrap_or(Type::F32);
        let ctx = self.ctx.get(key).cloned().unwrap_or_default();
        let operand = match node.op.as_str() {
            "value" => self.input(key, "x"),
            op if node.inputs.is_empty() && ops::stage_input(op).is_some() => self.stage_input(op, key),
            "interpolate" if self.is_varying(key) => {
                if in_body {
                    self.l.errors.push(GraphError::node(key, "`interpolate` can't be inside a for_each body"));
                }
                let k = match self.l.varyings.iter().position(|(k, _)| k == key) {
                    Some(k) => k,
                    None => {
                        self.l.varyings.push((key.to_owned(), ty));
                        self.l.varyings.len() - 1
                    }
                };
                Operand::of(Base::Varying(k as u32))
            }
            "interpolate" => self.input(key, "value"),
            "for_each" => {
                let id = self.take_id();
                self.for_each_ids.insert(key.to_owned(), id);
                let init = self.input(key, "init");
                let inner: Vec<String> = scope.iter().cloned().chain([key.to_owned()]).collect();
                let next =
                    node.body.as_ref().and_then(|b| b.output.iter().find(|(n, _)| n == "acc")).map(|(_, i)| i.clone());
                let next = self.input_value(&next.expect("checked"), key, &inner, "acc");
                let body = self.block(&ctx, Ctx::Body(key.to_owned()));
                self.push(&ctx, Instr { id, ty, kind: InstrKind::ForEach { init, body, next } });
                Operand::of(Base::Value(id))
            }
            "branch" => {
                let id = self.take_id();
                let condition = self.input(key, "if");
                let then_value = self.input(key, "then");
                let then = self.block(&ctx, Ctx::Then(key.to_owned()));
                let else_value = self.input(key, "else");
                let otherwise = self.block(&ctx, Ctx::Else(key.to_owned()));
                self.push(
                    &ctx,
                    Instr { id, ty, kind: InstrKind::Branch { condition, then, then_value, otherwise, else_value } },
                );
                Operand::of(Base::Value(id))
            }
            op => {
                let inputs = ops::builtin(op).map(|o| o.inputs).unwrap_or_default();
                let args: Vec<Operand> = inputs.iter().map(|name| self.input(key, name)).collect();
                let signature =
                    (ctx.clone(), format!("{op}({})", args.iter().map(operand_text).collect::<Vec<_>>().join(", ")));
                match self.merged.get(&signature) {
                    Some(&id) => Operand::of(Base::Value(id)),
                    None => {
                        let id = self.take_id();
                        self.merged.insert(signature, id);
                        self.push(&ctx, Instr { id, ty, kind: InstrKind::Op { op: op.to_owned(), args } });
                        Operand::of(Base::Value(id))
                    }
                }
            }
        };
        self.memo.insert(key.to_owned(), operand.clone());
        operand
    }

    fn take_id(&mut self) -> u32 {
        self.next_id += 1;
        self.next_id - 1
    }

    fn push(&mut self, ctx: &[Ctx], instr: Instr) {
        self.pending.entry(ctx.to_vec()).or_default().push(instr);
    }

    /// The block `inner` inside `ctx`, taken (complete: every node in it
    /// is a dependency of what's just been lowered).
    fn block(&mut self, ctx: &[Ctx], inner: Ctx) -> Vec<Instr> {
        let key: Vec<Ctx> = ctx.iter().cloned().chain([inner]).collect();
        // Blocks nested in it were taken by their own branch or for_each.
        self.pending.remove(&key).unwrap_or_default()
    }
}

fn common_prefix(a: &[Ctx], b: &[Ctx]) -> Vec<Ctx> {
    a.iter().zip(b).take_while(|(x, y)| x == y).map(|(x, _)| x.clone()).collect()
}

// ---- the canonical text ----------------------------------------------------------------

/// What identifies a compiled material's shader: its domain, its slots'
/// types, its varyings, and its stages' instructions. Not names, values,
/// blend or double-sidedness.
pub fn canonical_text(compiled: &CompiledMaterial) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "domain {}", compiled.domain.name());
    for slot in &compiled.uniforms {
        let _ = writeln!(out, "uniform {}: {}", slot.field, slot.ty);
    }
    for slot in &compiled.instance {
        let _ = writeln!(out, "instance {}: {}", slot.field, slot.ty);
    }
    for (n, _) in compiled.textures.iter().enumerate() {
        let _ = writeln!(out, "texture t{n}");
    }
    for (k, ty) in compiled.varyings.iter().enumerate() {
        let _ = writeln!(out, "varying var{k}: {ty}");
    }
    for (stage, graph) in compiled.stages() {
        let _ = writeln!(out, "{}", stage.name());
        block_text(&mut out, &graph.block, 1);
        for (name, operand) in &graph.outputs {
            let _ = writeln!(out, "  out {name} = {}", operand_text(operand));
        }
    }
    out
}

fn block_text(out: &mut String, block: &[Instr], depth: usize) {
    let pad = "  ".repeat(depth);
    for instr in block {
        let head = format!("{pad}v{}: {} = ", instr.id, instr.ty);
        match &instr.kind {
            InstrKind::Op { op, args } => {
                let args: Vec<String> = args.iter().map(operand_text).collect();
                let _ = writeln!(out, "{head}{op}({})", args.join(", "));
            }
            InstrKind::ForEach { init, body, next } => {
                let _ = writeln!(out, "{head}for_each(lights, {}) {{", operand_text(init));
                block_text(out, body, depth + 1);
                let _ = writeln!(out, "{pad}}} -> {}", operand_text(next));
            }
            InstrKind::Branch { condition, then, then_value, otherwise, else_value } => {
                let _ = writeln!(out, "{head}branch({}) {{", operand_text(condition));
                block_text(out, then, depth + 1);
                let _ = writeln!(out, "{pad}}} -> {} else {{", operand_text(then_value));
                block_text(out, otherwise, depth + 1);
                let _ = writeln!(out, "{pad}}} -> {}", operand_text(else_value));
            }
        }
    }
}

/// An operand as the canonical text writes it (`v3.xyz`, `s0`, `in.uv`).
pub fn operand_text(operand: &Operand) -> String {
    let mut out = match &operand.base {
        Base::Value(n) => format!("v{n}"),
        Base::Uniform(n) => format!("s{n}"),
        Base::Instance(n) => format!("i{n}"),
        Base::Texture(n) => format!("t{n}"),
        Base::Stage(name) => format!("in.{name}"),
        Base::Varying(k) => format!("var{k}"),
        Base::Item(f) => format!("item{f}"),
        Base::Acc(f) => format!("acc{f}"),
        Base::Literal(c) => c.to_string(),
    };
    for part in &operand.path {
        out.push('.');
        out.push_str(part);
    }
    out
}

/// FNV-1a, 64 bits: a stable hash (the registry compares the full text on
/// a match, so collisions can't merge shaders).
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &b| (hash ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3))
}

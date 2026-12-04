//! Checking a graph: every reference resolved, every node typed, every
//! error found (each naming its node and input), cycles refused.

use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
};

use super::{FunctionGraph, Graph, GraphError, Input, MaterialGraph, Node, Ref, Type, ops};
use crate::ShaderKind;

/// What a function looks like from outside: its inputs (with whether each
/// has a default) and outputs.
#[derive(Debug, Clone, PartialEq)]
pub struct Signature {
    pub inputs: Vec<(String, Type, bool)>,
    pub outputs: Vec<(String, Type)>,
}

impl FunctionGraph {
    pub fn signature(&self) -> Signature {
        Signature {
            inputs: self.inputs.iter().map(|i| (i.name.clone(), i.ty, i.default.is_some())).collect(),
            outputs: self.outputs.clone(),
        }
    }
}

/// Where checking finds the functions a graph calls, by path. Loading
/// them (and `engine:` paths) is the caller's.
pub trait Functions {
    fn signature(&self, path: &str) -> Result<Signature, String>;
}

/// No functions: a graph that calls one fails.
pub struct NoFunctions;

impl Functions for NoFunctions {
    fn signature(&self, _path: &str) -> Result<Signature, String> {
        Err("no functions are available here".to_owned())
    }
}

impl<F: Fn(&str) -> Result<Signature, String>> Functions for F {
    fn signature(&self, path: &str) -> Result<Signature, String> {
        self(path)
    }
}

/// A checked graph: each node's outputs and their types, by id. A body's
/// nodes are `<for_each id>/<id>` (`direct/next`). A built-in op has one
/// output, `out`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Typed {
    nodes: BTreeMap<String, Vec<(String, Type)>>,
    /// The type each input got from its source, by (scoped node id, input
    /// name); the graph's outputs are node `output`'s, a body's `acc` is
    /// its `for_each`'s. For the inspector.
    inputs: BTreeMap<(String, String), Type>,
}

impl Typed {
    /// The outputs of the node `id` (scoped: `direct/next`).
    pub fn outputs(&self, id: &str) -> Option<&[(String, Type)]> {
        self.nodes.get(id).map(Vec::as_slice)
    }

    /// The type of a node with one output.
    pub fn ty(&self, id: &str) -> Option<Type> {
        match self.outputs(id)? {
            [(_, ty)] => Some(*ty),
            _ => None,
        }
    }

    /// The type input `name` of node `id` (scoped) got, if it resolved.
    pub fn input(&self, id: &str, name: &str) -> Option<Type> {
        self.inputs.get(&(id.to_owned(), name.to_owned())).copied()
    }

    /// Every typed node, by scoped id.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &[(String, Type)])> {
        self.nodes.iter().map(|(id, outs)| (id.as_str(), outs.as_slice()))
    }
}

/// The name a built-in op's one output has.
pub const OUT: &str = "out";

/// A domain's outputs: each with the types it takes. `color` is required.
pub fn domain_outputs(domain: ShaderKind) -> &'static [(&'static str, &'static [Type])] {
    const COLOR: (&str, &[Type]) = ("color", &[Type::Vec3, Type::Vec4]);
    const OPACITY: (&str, &[Type]) = ("opacity", &[Type::F32]);
    const DISCARD: (&str, &[Type]) = ("discard", &[Type::Bool]);
    const OFFSET: (&str, &[Type]) = ("offset", &[Type::Vec3]);
    match domain {
        ShaderKind::Mesh | ShaderKind::Skinned => &[COLOR, OPACITY, DISCARD, OFFSET, ("normal", &[Type::Vec3])],
        ShaderKind::Sprite => &[COLOR, OPACITY, DISCARD],
        // A glyph's offset is in the text's plane: x and y.
        ShaderKind::Text => &[COLOR, OPACITY, DISCARD, OFFSET],
        ShaderKind::Sky => &[COLOR],
    }
}

/// Check a material's graph against its domain and parameters, with
/// `functions` for the functions it calls.
pub fn check_material(material: &MaterialGraph, functions: &dyn Functions) -> Result<Typed, Vec<GraphError>> {
    let (typed, errors) = check_material_partly(material, functions);
    if errors.is_empty() { Ok(typed) } else { Err(errors) }
}

/// As [`check_material`], but the types found are kept even when there
/// are errors (the inspector draws a broken graph with what's known).
pub fn check_material_partly(material: &MaterialGraph, functions: &dyn Functions) -> (Typed, Vec<GraphError>) {
    let names = material.parameters.iter().map(|p| (p.name.clone(), p.ty)).collect();
    let mut checker = Checker::new(functions, names, "parameter");
    let scope = Scope::root(&material.graph);
    checker.check_graph(&scope);

    let allowed = domain_outputs(material.domain);
    let list = allowed.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", ");
    let mut color = None;
    for (name, input) in &material.graph.output {
        let Some((_, types)) = allowed.iter().find(|(n, _)| n == name) else {
            checker.errors.push(GraphError::at(
                "output",
                name,
                format!("a {} material's outputs are {list}", material.domain.name()),
            ));
            continue;
        };
        let Some(ty) = checker.input_type(&scope, input, "output", name) else { continue };
        if !types.iter().any(|t| ty.fits(*t)) {
            let want = types.iter().map(|t| t.name()).collect::<Vec<_>>().join(" or ");
            checker.errors.push(GraphError::at("output", name, format!("a {want}, not {ty}")));
        }
        if name == "color" {
            color = Some(ty);
        }
    }
    match color {
        None if !material.graph.output.iter().any(|(n, _)| n == "color") => {
            checker.errors.push(GraphError::at("output", "color", "no `color`: what the material draws"))
        }
        Some(Type::Vec4) if material.graph.output.iter().any(|(n, _)| n == "opacity") => {
            checker.errors.push(GraphError::at(
                "output",
                "opacity",
                "`color` is a vec4, whose alpha is the opacity: leave `opacity` out, or make `color` a vec3",
            ))
        }
        _ => {}
    }
    (checker.typed, checker.errors)
}

/// Check a function's graph against its inputs and outputs.
pub fn check_function(function: &FunctionGraph, functions: &dyn Functions) -> Result<Typed, Vec<GraphError>> {
    let (typed, errors) = check_function_partly(function, functions);
    if errors.is_empty() { Ok(typed) } else { Err(errors) }
}

/// As [`check_function`], keeping the types found when there are errors.
pub fn check_function_partly(function: &FunctionGraph, functions: &dyn Functions) -> (Typed, Vec<GraphError>) {
    let names = function.inputs.iter().map(|i| (i.name.clone(), i.ty)).collect();
    let mut checker = Checker::new(functions, names, "input");
    let scope = Scope::root(&function.graph);
    checker.check_graph(&scope);
    for (name, input) in &function.graph.output {
        let Some(want) = function.outputs.iter().find(|(n, _)| n == name).map(|(_, t)| *t) else { continue };
        if let Some(ty) = checker.input_type(&scope, input, "output", name)
            && !ty.fits(want)
        {
            checker.errors.push(GraphError::at("output", name, format!("a {want}, not {ty}")));
        }
    }
    (checker.typed, checker.errors)
}

// ---- the checker ---------------------------------------------------------------------

/// A graph being checked: its nodes, the names in scope that aren't nodes
/// (`item`, `acc` in a body), and the scope around it.
struct Scope<'s> {
    graph: &'s Graph,
    /// Put before its nodes' ids in errors and in [`Typed`] (`direct/`).
    prefix: String,
    locals: Vec<(&'static str, Type)>,
    parent: Option<&'s Scope<'s>>,
    state: RefCell<HashMap<String, State>>,
}

impl<'s> Scope<'s> {
    fn root(graph: &'s Graph) -> Self {
        Self { graph, prefix: String::new(), locals: Vec::new(), parent: None, state: RefCell::default() }
    }
}

#[derive(Clone)]
enum State {
    Visiting,
    /// Its outputs; `None` if it failed (already reported).
    Done(Option<Vec<(String, Type)>>),
}

/// What a name is.
enum Found {
    Value(Type),
    Node(Option<Vec<(String, Type)>>),
    Missing,
}

struct Checker<'a> {
    functions: &'a dyn Functions,
    /// Parameters (a material's) or inputs (a function's).
    names: Vec<(String, Type)>,
    /// What `names` are called, for errors.
    names_are: &'static str,
    signatures: HashMap<String, Result<Signature, String>>,
    typed: Typed,
    errors: Vec<GraphError>,
}

impl<'a> Checker<'a> {
    fn new(functions: &'a dyn Functions, names: Vec<(String, Type)>, names_are: &'static str) -> Self {
        Self { functions, names, names_are, signatures: HashMap::new(), typed: Typed::default(), errors: Vec::new() }
    }

    /// Every node of `scope`'s graph (bodies included), whether or not an
    /// output reaches it: a broken node is reported either way.
    fn check_graph(&mut self, scope: &Scope<'_>) {
        for node in &scope.graph.nodes {
            if !node.inline && self.names.iter().any(|(n, _)| *n == node.id) {
                let id = format!("{}{}", scope.prefix, node.id);
                self.errors
                    .push(GraphError::node(&id, format!("`{}` is also a {}: rename one", node.id, self.names_are)));
            }
            if scope.locals.iter().any(|(n, _)| *n == node.id) {
                let id = format!("{}{}", scope.prefix, node.id);
                self.errors
                    .push(GraphError::node(&id, format!("`{}` is the body's own name: rename the node", node.id)));
            }
            self.node_outputs(scope, &node.id);
        }
    }

    /// The outputs of node `id` of `scope`'s graph, typing it the first time.
    fn node_outputs(&mut self, scope: &Scope<'_>, id: &str) -> Option<Vec<(String, Type)>> {
        let key = format!("{}{}", scope.prefix, id);
        let state = scope.state.borrow().get(id).cloned();
        match state {
            Some(State::Visiting) => {
                self.errors.push(GraphError::node(&key, "is part of a cycle: it depends on itself"));
                return None;
            }
            Some(State::Done(outputs)) => return outputs,
            None => {}
        }
        scope.state.borrow_mut().insert(id.to_owned(), State::Visiting);
        let node = scope.graph.node(id).expect("a node of this graph");
        let outputs = self.type_node(scope, node, &key);
        if let Some(outputs) = &outputs {
            self.typed.nodes.insert(key, outputs.clone());
        }
        scope.state.borrow_mut().insert(id.to_owned(), State::Done(outputs.clone()));
        outputs
    }

    fn type_node(&mut self, scope: &Scope<'_>, node: &Node, key: &str) -> Option<Vec<(String, Type)>> {
        let mut inputs: Vec<(&str, Type)> = Vec::new();
        let mut complete = true;
        for (name, input) in &node.inputs {
            match self.input_type(scope, input, key, name) {
                Some(ty) => inputs.push((name, ty)),
                None => complete = false,
            }
        }
        let given = |name: &str| inputs.iter().find(|(n, _)| *n == name).map(|(_, t)| *t);

        if node.op == "for_each" {
            return self.type_for_each(scope, node, key, given("over"), given("init"), complete);
        }
        if node.body.is_some() {
            self.errors.push(GraphError::at(key, "body", "only a `for_each` has a body"));
        }

        if node.calls_function() {
            let signature =
                self.signatures.entry(node.op.clone()).or_insert_with(|| self.functions.signature(&node.op)).clone();
            let signature = match signature {
                Ok(s) => s,
                Err(message) => {
                    self.errors.push(GraphError::node(key, format!("`{}`: {message}", node.op)));
                    return None;
                }
            };
            let takes = signature.inputs.iter().map(|(n, ..)| n.as_str()).collect::<Vec<_>>().join(", ");
            for (name, _) in &node.inputs {
                if !signature.inputs.iter().any(|(n, ..)| n == name) {
                    self.errors.push(GraphError::at(
                        key,
                        name,
                        format!("`{}` has no input `{name}` (it takes {takes})", node.op),
                    ));
                    complete = false;
                }
            }
            for (name, want, has_default) in &signature.inputs {
                match given(name) {
                    Some(ty) if !ty.fits(*want) => {
                        self.errors.push(GraphError::at(key, name, format!("a {want}, not {ty}")));
                        complete = false;
                    }
                    None if !has_default && node.input(name).is_none() => {
                        self.errors.push(GraphError::at(key, name, format!("missing: a {want}")));
                        complete = false;
                    }
                    _ => {}
                }
            }
            return complete.then_some(signature.outputs);
        }

        let Some(op) = ops::builtin(&node.op) else {
            self.errors.push(GraphError::node(
                key,
                format!("no op `{}` (a built-in op, or a function's path: `functions/{}`)", node.op, node.op),
            ));
            return None;
        };
        for (name, _) in &node.inputs {
            if !op.inputs.contains(&name.as_str()) {
                let takes = if op.inputs.is_empty() { "nothing".to_owned() } else { op.inputs.join(", ") };
                self.errors.push(GraphError::at(
                    key,
                    name,
                    format!("`{}` has no input `{name}` (it takes {takes})", op.name),
                ));
                complete = false;
            }
        }
        for name in op.inputs {
            if node.input(name).is_none() {
                self.errors.push(GraphError::at(
                    key,
                    name,
                    format!("missing (`{}` takes {})", op.name, op.inputs.join(", ")),
                ));
                complete = false;
            }
        }
        if !complete {
            return None;
        }
        let ordered: Vec<Type> = op.inputs.iter().map(|n| given(n).expect("checked")).collect();
        match op.type_of(&ordered) {
            Ok(ty) => Some(vec![(OUT.to_owned(), ty)]),
            Err((input, message)) => {
                self.errors.push(GraphError { node: Some(key.to_owned()), input: input.map(str::to_owned), message });
                None
            }
        }
    }

    fn type_for_each(
        &mut self,
        scope: &Scope<'_>,
        node: &Node,
        key: &str,
        over: Option<Type>,
        init: Option<Type>,
        complete: bool,
    ) -> Option<Vec<(String, Type)>> {
        for (name, _) in &node.inputs {
            if name != "over" && name != "init" {
                self.errors.push(GraphError::at(key, name, "`for_each` takes over and init, and a body"));
            }
        }
        let mut ok = complete;
        match over {
            Some(Type::Lights) => {}
            Some(other) => {
                self.errors.push(GraphError::at(key, "over", format!("a list (`lights`), not {other}")));
                ok = false;
            }
            None if node.input("over").is_none() => {
                self.errors.push(GraphError::at(key, "over", "missing: the list to run over (`lights`)"));
                ok = false;
            }
            None => {}
        }
        let acc = match init {
            Some(ty) if ty.is_numeric() || ty == Type::Bool => Some(ty),
            Some(other) => {
                self.errors.push(GraphError::at(key, "init", format!("a number, vector or bool, not {other}")));
                None
            }
            None => {
                if node.input("init").is_none() {
                    self.errors.push(GraphError::at(key, "init", "missing: the value before the first item"));
                }
                None
            }
        };
        let Some(body) = &node.body else {
            self.errors.push(GraphError::at(key, "body", "missing: the nodes run for each item"));
            return None;
        };
        let acc = acc?;
        let inner = Scope {
            graph: body,
            prefix: format!("{key}/"),
            locals: vec![("item", Type::Light), ("acc", acc)],
            parent: Some(scope),
            state: RefCell::default(),
        };
        self.check_graph(&inner);
        let mut wired = false;
        for (name, input) in &body.output {
            if name != "acc" {
                self.errors.push(GraphError::at(
                    key,
                    name,
                    "a body's only output is `acc`: the value the next item gets",
                ));
                continue;
            }
            wired = true;
            match self.input_type(&inner, input, key, "acc") {
                Some(ty) if !ty.fits(acc) => {
                    self.errors.push(GraphError::at(key, "acc", format!("a {acc} (as init), not {ty}")));
                    ok = false;
                }
                Some(_) => {}
                None => ok = false,
            }
        }
        if !wired {
            self.errors.push(GraphError::at(key, "acc", "the body's `[output]` needs `acc`"));
            ok = false;
        }
        ok.then(|| vec![(OUT.to_owned(), acc)])
    }

    /// The type of an input's value, or `None` (reported) if it has none.
    fn input_type(&mut self, scope: &Scope<'_>, input: &Input, node: &str, name: &str) -> Option<Type> {
        let ty = match input {
            Input::Constant(c) => Some(c.ty()),
            Input::Ref(r) => self.resolve(scope, r, node, name),
        };
        if let Some(ty) = ty {
            // Graph outputs are named `output` in every scope: scope them.
            let node = if node == "output" { format!("{}output", scope.prefix) } else { node.to_owned() };
            self.typed.inputs.insert((node, name.to_owned()), ty);
        }
        ty
    }

    fn resolve(&mut self, scope: &Scope<'_>, r: &Ref, node: &str, input: &str) -> Option<Type> {
        let fail = |this: &mut Self, message: String| {
            this.errors.push(GraphError::at(node, input, message));
            None
        };
        let mut path = r.path.iter().map(String::as_str).peekable();
        let mut ty = match self.find(scope, &r.base) {
            Found::Value(ty) => ty,
            Found::Node(None) => return None,
            Found::Node(Some(outputs)) => {
                let named = path.peek().and_then(|p| outputs.iter().find(|(n, _)| n == p));
                match (named, outputs.as_slice()) {
                    (Some((_, ty)), _) => {
                        path.next();
                        *ty
                    }
                    (None, [(_, ty)]) => *ty,
                    (None, _) => {
                        let names = outputs.iter().map(|(n, _)| format!("`{}.{n}`", r.base)).collect::<Vec<_>>();
                        return fail(
                            self,
                            format!("`{}` has several outputs: name one ({})", r.base, names.join(", ")),
                        );
                    }
                }
            }
            Found::Missing => {
                return fail(self, format!("`{}` isn't a node, {} or stage input here", r.base, self.names_are));
            }
        };
        let mut swizzled = false;
        for part in path {
            if swizzled {
                return fail(self, format!("`{r}`: nothing after a swizzle"));
            }
            ty = match ty {
                Type::Light => match ops::light_field(part) {
                    Some(field) => field,
                    None => {
                        return fail(
                            self,
                            format!("a light has color, intensity, position, direction, range, not `{part}`"),
                        );
                    }
                },
                _ => match swizzle(ty, part) {
                    Ok(t) => {
                        swizzled = true;
                        t
                    }
                    Err(message) => return fail(self, format!("`{r}`: {message}")),
                },
            };
        }
        Some(ty)
    }

    /// What `name` is in `scope`: a body's own names, then its nodes, then
    /// the scope around it; then parameters (or inputs); then stage inputs.
    fn find(&mut self, scope: &Scope<'_>, name: &str) -> Found {
        let mut at = Some(scope);
        while let Some(s) = at {
            if let Some((_, ty)) = s.locals.iter().find(|(n, _)| *n == name) {
                return Found::Value(*ty);
            }
            if s.graph.node(name).is_some() {
                return Found::Node(self.node_outputs(s, name));
            }
            at = s.parent;
        }
        if let Some((_, ty)) = self.names.iter().find(|(n, _)| n == name) {
            return Found::Value(*ty);
        }
        match ops::stage_input(name) {
            Some(ty) => Found::Value(ty),
            None => Found::Missing,
        }
    }
}

/// `ty` swizzled by `part` (`xyz`, `rgb`, `x`): one to four components it
/// has, all from `xyzw` or all from `rgba`.
fn swizzle(ty: Type, part: &str) -> Result<Type, String> {
    let Some(width) = ty.width() else {
        return Err(format!("a {ty} has no components or outputs (`{part}`)"));
    };
    let index = |c: char| "xyzw".find(c).or_else(|| "rgba".find(c));
    let xyzw = part.chars().all(|c| "xyzw".contains(c));
    let rgba = part.chars().all(|c| "rgba".contains(c));
    if part.is_empty() || part.len() > 4 || !(xyzw || rgba) {
        return Err(format!("`{part}` isn't an output or a swizzle (`xyz`, `rgb`, `x`)"));
    }
    if let Some(c) = part.chars().find(|&c| index(c).is_some_and(|i| i >= width)) {
        return Err(format!("a {ty} has no `{c}`"));
    }
    Ok(Type::float(part.len()).expect("1..=4"))
}

//! Expanding a graph: every function call replaced by the function's own
//! nodes (docs/design/materials.md §4.3), so what's left is built-in ops.
//!
//! A call `lit = { op = "functions/lambert", base_color = "base" }` becomes:
//!
//! - a `value` node per input of the function, `lit/base_color`, holding
//!   what the call gives it (or the input's default; a stage input
//!   default reads a node of its own, `lit/position.default`);
//! - the function's nodes, their ids prefixed: `lit/light`, `lit/output.color`,
//!   and its bodies' nodes too (`lit/next` in `lit/light`'s body; see
//!   [`Prefix`] for why);
//! - a node per stage input the function reads (`lit/world_normal` =
//!   `{ op = "world_normal" }`), so a node of the caller's that happens to
//!   share the name can't capture it;
//! - a `value` node per output, `lit.color`, which references to `lit`
//!   (or `lit.color`) now name.
//!
//! The graph should be checked first ([`check_material`](super::check_material)):
//! expansion doesn't check types, and skips what it can't resolve.

use std::collections::{BTreeMap, BTreeSet};

use super::{FunctionGraph, FunctionGraphs, Graph, GraphError, Input, InputDefault, MaterialGraph, Node, Ref, ops};

/// `material` with every function call expanded, through `functions`.
pub fn expand_material(
    material: &MaterialGraph,
    functions: &dyn FunctionGraphs,
) -> Result<MaterialGraph, Vec<GraphError>> {
    let mut errors = Vec::new();
    let graph = expand_graph(&material.graph, &[], functions, &mut errors);
    if errors.is_empty() { Ok(MaterialGraph { graph, ..material.clone() }) } else { Err(errors) }
}

/// `function`'s graph with the calls in it expanded.
pub fn expand_function(
    function: &FunctionGraph,
    functions: &dyn FunctionGraphs,
) -> Result<FunctionGraph, Vec<GraphError>> {
    let mut errors = Vec::new();
    let graph = expand_graph(&function.graph, &[], functions, &mut errors);
    if errors.is_empty() { Ok(FunctionGraph { graph, ..function.clone() }) } else { Err(errors) }
}

/// The names a scope has: its nodes (the calls among them with the
/// outputs of the function called), and, in a body, `item` and `acc`.
struct Names {
    nodes: BTreeSet<String>,
    calls: BTreeMap<String, Vec<String>>,
    body: bool,
}

/// `graph` (a scope inside `outer`, innermost last) with its calls, and
/// its bodies' calls, expanded.
fn expand_graph(
    graph: &Graph,
    outer: &[&Names],
    functions: &dyn FunctionGraphs,
    errors: &mut Vec<GraphError>,
) -> Graph {
    let mut loaded = BTreeMap::new();
    let mut names = Names { nodes: BTreeSet::new(), calls: BTreeMap::new(), body: !outer.is_empty() };
    for node in &graph.nodes {
        names.nodes.insert(node.id.clone());
        if node.calls_function() {
            match functions.function(&node.op) {
                Ok(function) => {
                    names.calls.insert(node.id.clone(), function.outputs.iter().map(|(n, _)| n.clone()).collect());
                    loaded.insert(node.id.clone(), function);
                }
                Err(message) => errors.push(GraphError::node(&node.id, format!("`{}`: {message}", node.op))),
            }
        }
    }
    let scopes: Vec<&Names> = outer.iter().copied().chain([&names]).collect();
    let rename = |input: &Input| rename_call_outputs(input, &scopes);

    let mut out = Graph::default();
    for node in &graph.nodes {
        let Some(function) = loaded.get(&node.id) else {
            if node.calls_function() {
                continue; // reported
            }
            let mut copy = node.clone();
            for (_, input) in &mut copy.inputs {
                *input = rename(input);
            }
            if let Some(body) = &node.body {
                let mut expanded = expand_graph(body, &scopes, functions, errors);
                expanded.output =
                    body.output.iter().map(|(n, i)| (n.clone(), rename_in_body(i, body, &scopes))).collect();
                copy.body = Some(expanded);
            }
            out.nodes.push(copy);
            continue;
        };
        // The function's own graph, its calls expanded first.
        let inner = expand_graph(&function.graph, &[], functions, errors);
        inline(node, function, &inner, &rename, &mut out.nodes);
    }
    out.output = graph.output.iter().map(|(n, i)| (n.clone(), rename(i))).collect();
    out
}

/// A body's output, renamed as its nodes' inputs are: its own names stay,
/// the rest is the scope around it.
fn rename_in_body(input: &Input, body: &Graph, outer: &[&Names]) -> Input {
    let own = Names { nodes: body.nodes.iter().map(|n| n.id.clone()).collect(), calls: BTreeMap::new(), body: true };
    let scopes: Vec<&Names> = outer.iter().copied().chain([&own]).collect();
    rename_call_outputs(input, &scopes)
}

/// A reference to a call (`lit`, `lit.color.rgb`) made a reference to its
/// output node (`lit.color`, with the rest of the path).
fn rename_call_outputs(input: &Input, scopes: &[&Names]) -> Input {
    let Input::Ref(r) = input else { return input.clone() };
    for names in scopes.iter().rev() {
        if names.body && (r.base == "item" || r.base == "acc") {
            return input.clone();
        }
        if names.nodes.contains(&r.base) {
            let Some(outputs) = names.calls.get(&r.base) else { return input.clone() };
            let (output, rest) = match r.path.first() {
                Some(first) if outputs.contains(first) => (first.clone(), r.path[1..].to_vec()),
                _ => match outputs.as_slice() {
                    [only] => (only.clone(), r.path.clone()),
                    _ => return input.clone(), // checking refuses it
                },
            };
            return Input::Ref(Ref { base: format!("{}.{output}", r.base), path: rest });
        }
    }
    input.clone()
}

/// Put `call`'s function (`inner`: its graph, expanded) in place of `call`.
fn inline(call: &Node, function: &FunctionGraph, inner: &Graph, rename: &dyn Fn(&Input) -> Input, out: &mut Vec<Node>) {
    let value = |id: String, x: Input, from_function: bool, left_to_default: bool| Node {
        id,
        op: "value".to_owned(),
        inputs: vec![("x".to_owned(), x)],
        body: None,
        inline: true,
        from_function,
        left_to_default,
    };
    let mut prefix = Prefix {
        prefix: format!("{}/", call.id),
        names: inner.nodes.iter().map(|n| n.id.clone()).chain(function.inputs.iter().map(|i| i.name.clone())).collect(),
        stage: BTreeSet::new(),
    };
    // Its inputs: what the call gives (the caller's), or the defaults (the
    // function's: a value, or a stage input read as the function's own).
    for input in &function.inputs {
        let id = format!("{}/{}", call.id, input.name);
        match (call.input(&input.name), &input.default) {
            (Some(given), _) => out.push(value(id, rename(given), call.from_function, false)),
            // A default stands for what the caller left out: a material's
            // call makes it a slot of the material's (M18); a call inside a
            // function keeps it that function's code.
            (None, Some(InputDefault::Value(default))) => {
                let slot = !call.from_function;
                out.push(value(id, Input::Constant(*default), call.from_function, slot));
            }
            (None, Some(InputDefault::Stage(stage))) => {
                // Its own node (`lit/position.default`), so an input named
                // as the stage input it defaults to (`uv = "uv"`) works.
                let stage_id = format!("{id}.default");
                out.push(Node {
                    id: stage_id.clone(),
                    op: stage.clone(),
                    inputs: Vec::new(),
                    body: None,
                    inline: true,
                    from_function: true,
                    left_to_default: false,
                });
                out.push(value(id, Input::Ref(Ref::to(stage_id)), true, false));
            }
            (None, None) => {} // checking refuses it
        }
    }
    for node in &inner.nodes {
        let mut copy = node.clone();
        copy.id = format!("{}{}", prefix.prefix, node.id);
        copy.inline = true;
        mark_from_function(&mut copy);
        prefix.node(&mut copy, &[]);
        out.push(copy);
    }
    let outputs: Vec<(String, Input)> = inner.output.iter().map(|(n, i)| (n.clone(), prefix.input(i, &[]))).collect();
    for name in &prefix.stage {
        let id = format!("{}{name}", prefix.prefix);
        out.push(Node {
            id,
            op: name.clone(),
            inputs: Vec::new(),
            body: None,
            inline: true,
            from_function: true,
            left_to_default: false,
        });
    }
    // Its outputs, where references to the call now point.
    for (name, input) in outputs {
        out.push(value(format!("{}.{name}", call.id), input, true, false));
    }
}

/// `node`, and the nodes of its body, as the function's.
fn mark_from_function(node: &mut Node) {
    node.from_function = true;
    for inner in node.body.iter_mut().flat_map(|b| b.nodes.iter_mut()) {
        mark_from_function(inner);
    }
}

/// Renaming an inlined function's references: its nodes and inputs get
/// the call's prefix, as do the stage inputs it reads (each gets a node,
/// see [`inline`]) and its bodies' nodes (`lit/light`'s `lit/next`); only
/// `item` and `acc` stay.
///
/// A body's nodes are prefixed too, though a body is a scope of its own,
/// so that a name the call's prefix makes (`f/f0`, the function's `f0`)
/// can't be one a body already has (`f/f0`, the input node of a call `f`
/// inside it, from expanding the function first). Every name of the
/// function gets the same prefix, so what shadows what is unchanged.
struct Prefix {
    prefix: String,
    /// The function's nodes and inputs.
    names: BTreeSet<String>,
    /// The stage inputs it reads.
    stage: BTreeSet<String>,
}

impl Prefix {
    /// `node`'s inputs, and its body's (`locals`: the bodies it's in).
    fn node(&mut self, node: &mut Node, locals: &[BTreeSet<String>]) {
        for (_, input) in &mut node.inputs {
            *input = self.input(input, locals);
        }
        let Some(body) = &mut node.body else { return };
        let own: BTreeSet<String> =
            body.nodes.iter().map(|n| n.id.clone()).chain(["item".into(), "acc".into()]).collect();
        let locals: Vec<BTreeSet<String>> = locals.iter().cloned().chain([own]).collect();
        for inner in &mut body.nodes {
            inner.id = format!("{}{}", self.prefix, inner.id);
            self.node(inner, &locals);
        }
        for (_, input) in &mut body.output {
            *input = self.input(input, &locals);
        }
    }

    fn input(&mut self, input: &Input, locals: &[BTreeSet<String>]) -> Input {
        let Input::Ref(r) = input else { return input.clone() };
        if r.base == "item" || r.base == "acc" {
            if locals.iter().any(|l| l.contains(&r.base)) {
                return input.clone();
            }
        } else if locals.iter().any(|l| l.contains(&r.base)) {
            return Input::Ref(Ref { base: format!("{}{}", self.prefix, r.base), path: r.path.clone() });
        }
        if !self.names.contains(&r.base) {
            if ops::stage_input(&r.base).is_none() {
                return input.clone(); // checking refuses it
            }
            self.stage.insert(r.base.clone());
        }
        Input::Ref(Ref { base: format!("{}{}", self.prefix, r.base), path: r.path.clone() })
    }
}

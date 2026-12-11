//! A behaviour as the scene file writes it, read and checked into a
//! [`Graph`] (docs/design/behaviours.md §1, §3).

use std::sync::Arc;

use crate::value::{BinOp, UnOp, Value};

/// The `Transform` fields `get` reads and `set` writes (step 1).
pub const TRANSFORM_FIELDS: [&str; 3] = ["translation", "rotation_degrees", "scale"];

/// Names a node or variable can't have: they mean something in a pin.
const RESERVED: [&str; 3] = ["self", "parent", "children"];

/// One behaviour (`[behaviours.<name>]`), checked: its nodes, wired.
#[derive(Debug, Clone, PartialEq)]
pub struct Graph {
    pub(crate) nodes: Vec<Node>,
    /// Each node's name: the file's, or `owner.pin` for one written inline.
    pub(crate) names: Vec<String>,
    /// Each variable's name and starting value.
    pub(crate) variables: Vec<(String, Value<()>)>,
    /// The event nodes, in name order.
    pub(crate) events: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Node {
    pub kind: Kind,
    /// The actions run next, in order (`then`).
    pub then: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Kind {
    Event(Event),
    Pure(Pure),
    Set { of: Expr, component: Arc<str>, field: Arc<str>, value: Expr },
    SetVar { var: usize, value: Expr },
    Play { animation: Arc<str>, stop: bool },
    Fire { machine: Arc<str>, trigger: Arc<str> },
    Send { signal: Arc<str>, to: Target, value: Option<Expr> },
    /// `then` if true, these otherwise (`else`).
    Branch { cond: Expr, otherwise: Vec<usize> },
    Sequence,
}

/// What starts a run.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Tick,
    Start,
    Signal(Arc<str>),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Target {
    Children,
    Entity(Expr),
}

/// Where a data pin's value comes from.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Expr {
    Const(Value<()>),
    Me,
    Var(usize),
    /// An event node's output.
    Pin(usize, EventPin),
    /// A pure node's value.
    Pure(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EventPin {
    Dt,
    Time,
    Step,
    Value,
    From,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Pure {
    Binary(BinOp, Expr, Expr),
    Unary(UnOp, Expr),
    Select(Expr, Expr, Expr),
    Vec3([Expr; 3]),
    Vec4([Expr; 4]),
    /// Component `0..4` of a vector.
    Part(usize, Expr),
    /// A `Transform` field of an entity.
    Get { of: Expr, field: TransformField },
    Parent(Expr),
    Named(Arc<str>),
    /// One of the behaviour's variables (a `get_var` node).
    Var(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TransformField {
    Translation,
    RotationDegrees,
    Scale,
}

impl TransformField {
    fn by_name(field: &str) -> Option<Self> {
        Some(match field {
            "translation" => Self::Translation,
            "rotation_degrees" => Self::RotationDegrees,
            "scale" => Self::Scale,
            _ => return None,
        })
    }
}

impl Graph {
    /// A behaviour from its table in the scene file (`[behaviours.<name>]`:
    /// `nodes`, `variables`; anything else, like a comment table, is left
    /// for the editor). An error says which node and pin.
    pub fn read(table: &toml::Table) -> Result<Graph, String> {
        if let Some((key, _)) = table.iter().find(|(k, v)| !matches!(k.as_str(), "nodes" | "variables") && !v.is_table()) {
            return Err(format!("`{key}`: a behaviour has [nodes] and [variables] tables"));
        }
        let empty = toml::Table::new();
        let section = |key: &str| match table.get(key) {
            None => Ok(&empty),
            Some(toml::Value::Table(t)) => Ok(t),
            Some(_) => Err(format!("`{key}` is a table")),
        };
        let (nodes, variables) = (section("nodes")?, section("variables")?);

        let mut reader = Reader { graph: Graph { nodes: Vec::new(), names: Vec::new(), variables: Vec::new(), events: Vec::new() }, tables: Vec::new() };
        for (name, value) in variables {
            check_name(name, "variable")?;
            let value = Value::from_toml(value)
                .ok_or_else(|| format!("variable `{name}`: a number, true/false, or 3 or 4 numbers"))?;
            reader.graph.variables.push((name.clone(), value));
        }
        // Every node gets its index first, so a pin may name a node written later.
        for (name, value) in nodes {
            check_name(name, "node")?;
            if reader.variable(name).is_some() {
                return Err(format!("node `{name}`: a variable has that name"));
            }
            let toml::Value::Table(table) = value else { return Err(format!("node `{name}`: write it as {{ op = ... }}")) };
            reader.graph.names.push(name.clone());
            reader.graph.nodes.push(Node { kind: Kind::Sequence, then: Vec::new() });
            reader.tables.push(table.clone());
        }
        for i in 0..reader.tables.len() {
            reader.node(i)?;
        }
        reader.graph.events = (0..reader.graph.nodes.len()).filter(|&i| matches!(reader.graph.nodes[i].kind, Kind::Event(_))).collect();
        let graph = reader.graph;
        graph.check_loops()?;
        Ok(graph)
    }

    /// Exec wires and data wires never loop, so every run ends.
    fn check_loops(&self) -> Result<(), String> {
        #[derive(Clone, Copy, PartialEq)]
        enum Mark {
            New,
            Open,
            Done,
        }
        fn visit(graph: &Graph, i: usize, marks: &mut [Mark], data: bool) -> Result<(), String> {
            match marks[i] {
                Mark::Done => return Ok(()),
                Mark::Open => {
                    let wire = if data { "its value depends on itself" } else { "its `then` comes back to it" };
                    return Err(format!("node `{}`: {wire}", graph.names[i]));
                }
                Mark::New => {}
            }
            marks[i] = Mark::Open;
            let next: Vec<usize> = if data { graph.nodes[i].inputs().into_iter().collect() } else { graph.nodes[i].next().collect() };
            for n in next {
                visit(graph, n, marks, data)?;
            }
            marks[i] = Mark::Done;
            Ok(())
        }
        for data in [false, true] {
            let mut marks = vec![Mark::New; self.nodes.len()];
            for i in 0..self.nodes.len() {
                visit(self, i, &mut marks, data)?;
            }
        }
        Ok(())
    }

    /// The signals it handles (its `on` nodes), each once, in name order.
    pub fn inputs(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for &i in &self.events {
            if let Kind::Event(Event::Signal(s)) = &self.nodes[i].kind
                && !out.contains(&&**s)
            {
                out.push(s);
            }
        }
        out
    }

    /// The signals it sends (its `send` nodes), each once.
    pub fn outputs(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for node in &self.nodes {
            if let Kind::Send { signal, .. } = &node.kind
                && !out.contains(&&**signal)
            {
                out.push(signal);
            }
        }
        out
    }

    /// Whether it has an event node for `event`.
    pub fn handles(&self, event: &Event) -> bool {
        self.events.iter().any(|&i| matches!(&self.nodes[i].kind, Kind::Event(e) if e == event))
    }

    /// Its variables' names and starting values, in name order (a variable's
    /// index is its place here).
    pub fn variables(&self) -> &[(String, Value<()>)] {
        &self.variables
    }

    /// The components its `set` nodes write, each once.
    pub fn components_set(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for node in &self.nodes {
            if let Kind::Set { component, .. } = &node.kind
                && !out.contains(&&**component)
            {
                out.push(component);
            }
        }
        out
    }

    /// The entity names its `entity` nodes look up, each once.
    pub fn names_used(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for node in &self.nodes {
            if let Kind::Pure(Pure::Named(name)) = &node.kind
                && !out.contains(&&**name)
            {
                out.push(name);
            }
        }
        out
    }

    /// The animations its `play`/`stop` nodes name, and the machines and
    /// triggers its `fire` nodes do.
    pub fn animations_used(&self) -> (Vec<&str>, Vec<(&str, &str)>) {
        let (mut animations, mut triggers) = (Vec::new(), Vec::new());
        for node in &self.nodes {
            match &node.kind {
                Kind::Play { animation, .. } if !animations.contains(&&**animation) => animations.push(&**animation),
                Kind::Fire { machine, trigger } => triggers.push((&**machine, &**trigger)),
                _ => {}
            }
        }
        (animations, triggers)
    }
}

impl Node {
    /// The nodes run after it: `then`, and a branch's `else`.
    fn next(&self) -> impl Iterator<Item = usize> + '_ {
        let otherwise = match &self.kind {
            Kind::Branch { otherwise, .. } => otherwise.as_slice(),
            _ => &[],
        };
        self.then.iter().chain(otherwise).copied()
    }

    /// The pure nodes its pins read.
    fn inputs(&self) -> Vec<usize> {
        let mut exprs: Vec<&Expr> = Vec::new();
        match &self.kind {
            Kind::Event(_) | Kind::Play { .. } | Kind::Fire { .. } | Kind::Sequence => {}
            Kind::Set { of, value, .. } => exprs.extend([of, value]),
            Kind::SetVar { value, .. } => exprs.push(value),
            Kind::Send { to, value, .. } => {
                if let Target::Entity(to) = to {
                    exprs.push(to);
                }
                exprs.extend(value);
            }
            Kind::Branch { cond, .. } => exprs.push(cond),
            Kind::Pure(pure) => match pure {
                Pure::Binary(_, a, b) => exprs.extend([a, b]),
                Pure::Unary(_, x) | Pure::Part(_, x) | Pure::Parent(x) | Pure::Get { of: x, .. } => exprs.push(x),
                Pure::Select(c, a, b) => exprs.extend([c, a, b]),
                Pure::Vec3(xs) => exprs.extend(xs),
                Pure::Vec4(xs) => exprs.extend(xs),
                Pure::Named(_) | Pure::Var(_) => {}
            },
        }
        exprs.into_iter().filter_map(|e| if let Expr::Pure(i) = e { Some(*i) } else { None }).collect()
    }
}

fn check_name(name: &str, what: &str) -> Result<(), String> {
    if name.is_empty() || name.contains('.') || RESERVED.contains(&name) {
        return Err(format!("{what} `{name}`: a name has no dots and isn't self, parent or children"));
    }
    Ok(())
}

struct Reader {
    graph: Graph,
    /// The file's table of each named node (inline ones come after).
    tables: Vec<toml::Table>,
}

impl Reader {
    fn variable(&self, name: &str) -> Option<usize> {
        self.graph.variables.iter().position(|(n, _)| n == name)
    }

    /// A variable a `get_var`/`set_var` node names: a node naming one
    /// defines it (owner: a variable block in the graph is the variable);
    /// one `[variables]` doesn't list starts with no value.
    fn named_variable(&mut self, name: &str, at: &str) -> Result<usize, String> {
        if let Some(i) = self.variable(name) {
            return Ok(i);
        }
        check_name(name, "variable").map_err(|e| format!("{at}: {e}"))?;
        if self.node_named(name).is_some() {
            return Err(format!("{at}: `{name}` is a node's name"));
        }
        self.graph.variables.push((name.to_owned(), Value::None));
        Ok(self.graph.variables.len() - 1)
    }

    fn node_named(&self, name: &str) -> Option<usize> {
        self.graph.names.iter().position(|n| n == name)
    }

    /// The named node `i`, read from its table.
    fn node(&mut self, i: usize) -> Result<(), String> {
        let table = self.tables[i].clone();
        let name = self.graph.names[i].clone();
        let (kind, then) = self.kind(&name, &table, false)?;
        self.graph.nodes[i] = Node { kind, then };
        Ok(())
    }

    /// A node's kind and `then`, from its table; `inline`: written inside a
    /// pin, so only a pure node.
    fn kind(&mut self, here: &str, table: &toml::Table, inline: bool) -> Result<(Kind, Vec<usize>), String> {
        let op = match table.get("op") {
            Some(toml::Value::String(op)) => op.clone(),
            _ => return Err(format!("node `{here}`: `op` names what it does")),
        };
        let at = |pin: &str| format!("node `{here}` ({op}) `{pin}`");
        let mut pins = Pins { here: here.to_owned(), op: op.clone(), table, used: vec!["op"] };
        let kind = if let Some(bin) = BinOp::by_name(&op) {
            Kind::Pure(Pure::Binary(bin, self.expr(&mut pins, "a")?, self.expr(&mut pins, "b")?))
        } else if let Some(un) = UnOp::by_name(&op) {
            Kind::Pure(Pure::Unary(un, self.expr(&mut pins, "x")?))
        } else {
            match op.as_str() {
                "select" => Kind::Pure(Pure::Select(self.expr(&mut pins, "if")?, self.expr(&mut pins, "a")?, self.expr(&mut pins, "b")?)),
                "vec3" => Kind::Pure(Pure::Vec3([self.expr(&mut pins, "x")?, self.expr(&mut pins, "y")?, self.expr(&mut pins, "z")?])),
                "vec4" => Kind::Pure(Pure::Vec4([
                    self.expr(&mut pins, "x")?,
                    self.expr(&mut pins, "y")?,
                    self.expr(&mut pins, "z")?,
                    self.expr(&mut pins, "w")?,
                ])),
                "x" | "y" | "z" | "w" => {
                    let part = ["x", "y", "z", "w"].iter().position(|p| *p == op).expect("matched");
                    Kind::Pure(Pure::Part(part, self.expr(&mut pins, "of")?))
                }
                "get" => {
                    let of = self.of(&mut pins)?;
                    let component = pins.text("component")?;
                    let field = pins.text("field")?;
                    let field = match (component.as_str(), TransformField::by_name(&field)) {
                        ("Transform", Some(field)) => field,
                        _ => return Err(format!("{}: `get` reads a Transform's translation, rotation_degrees or scale", at("field"))),
                    };
                    Kind::Pure(Pure::Get { of, field })
                }
                "parent" => Kind::Pure(Pure::Parent(self.of(&mut pins)?)),
                "entity" => Kind::Pure(Pure::Named(pins.text("name")?.into())),
                "get_var" => {
                    let var = self.named_variable(&pins.text("var")?, &at("var"))?;
                    Kind::Pure(Pure::Var(var))
                }
                _ if inline => return Err(format!("node `{here}`: `{op}` isn't a pure node (only those can be written inside a pin)")),
                "on_tick" => Kind::Event(Event::Tick),
                "on_start" => Kind::Event(Event::Start),
                "on" => Kind::Event(Event::Signal(pins.text("signal")?.into())),
                "set" => {
                    let of = self.of(&mut pins)?;
                    let component = pins.text("component")?;
                    let field = pins.text("field")?;
                    if component == "Transform" && !TRANSFORM_FIELDS.contains(&field.as_str()) {
                        return Err(format!("{}: a Transform's translation, rotation_degrees or scale", at("field")));
                    }
                    let value = self.expr(&mut pins, "value")?;
                    Kind::Set { of, component: component.into(), field: field.into(), value }
                }
                "set_var" => {
                    let var = self.named_variable(&pins.text("var")?, &at("var"))?;
                    Kind::SetVar { var, value: self.expr(&mut pins, "value")? }
                }
                "play" | "stop" => Kind::Play { animation: pins.text("animation")?.into(), stop: op == "stop" },
                "fire" => Kind::Fire { machine: pins.text("machine")?.into(), trigger: pins.text("trigger")?.into() },
                "send" => {
                    let signal = pins.text("signal")?;
                    let to = match table.get("to") {
                        Some(toml::Value::String(s)) if s == "children" => {
                            pins.used.push("to");
                            Target::Children
                        }
                        _ => Target::Entity(self.expr(&mut pins, "to")?),
                    };
                    let value = if table.contains_key("value") { Some(self.expr(&mut pins, "value")?) } else { None };
                    Kind::Send { signal: signal.into(), to, value }
                }
                "branch" => {
                    let cond = self.expr(&mut pins, "if")?;
                    let otherwise = self.then(&mut pins, "else")?;
                    Kind::Branch { cond, otherwise }
                }
                "sequence" => Kind::Sequence,
                _ => return Err(format!("node `{here}`: no node does `{op}`")),
            }
        };
        let then = match kind {
            Kind::Pure(_) => Vec::new(),
            _ => self.then(&mut pins, "then")?,
        };
        // `comment`: the author's note on the node, for the editor only.
        if let Some(key) = table.keys().find(|k| !pins.used.contains(&k.as_str()) && *k != "comment") {
            return Err(format!("node `{here}` ({op}): no pin `{key}`"));
        }
        Ok((kind, then))
    }

    /// `of`: an entity, `self` if not given.
    fn of(&mut self, pins: &mut Pins<'_>) -> Result<Expr, String> {
        if pins.table.contains_key("of") { self.expr(pins, "of") } else { Ok(Expr::Me) }
    }

    /// The actions a `then` (or `else`) names: one, or a list.
    fn then(&mut self, pins: &mut Pins<'_>, pin: &'static str) -> Result<Vec<usize>, String> {
        pins.used.push(pin);
        let names: Vec<&str> = match pins.table.get(pin) {
            None => return Ok(Vec::new()),
            Some(toml::Value::String(s)) => vec![s.as_str()],
            Some(toml::Value::Array(list)) => {
                list.iter().map(|v| v.as_str().ok_or_else(|| format!("{}: names of nodes", pins.at(pin)))).collect::<Result<_, _>>()?
            }
            Some(_) => return Err(format!("{}: a node's name, or a list of them", pins.at(pin))),
        };
        names
            .into_iter()
            .map(|name| {
                let i = self.node_named(name).ok_or_else(|| format!("{}: no node is named `{name}`", pins.at(pin)))?;
                // Only actions: a pure node runs when asked for, an event when its signal comes.
                match self.class(i) {
                    Class::Action => Ok(i),
                    _ => Err(format!("{}: `{name}` isn't an action", pins.at(pin))),
                }
            })
            .collect()
    }

    /// What node `i` is, from its `op` (it may not have been read yet). A
    /// node written inline is pure; one whose op is unknown fails when read.
    fn class(&self, i: usize) -> Class {
        let Some(table) = self.tables.get(i) else { return Class::Pure };
        let op = table.get("op").and_then(|op| op.as_str()).unwrap_or("");
        if BinOp::by_name(op).is_some() || UnOp::by_name(op).is_some() {
            return Class::Pure;
        }
        match op {
            "select" | "vec3" | "vec4" | "x" | "y" | "z" | "w" | "get" | "parent" | "entity" | "get_var" => Class::Pure,
            "on_tick" | "on_start" | "on" => Class::Event,
            _ => Class::Action,
        }
    }

    /// A data pin's source.
    fn expr(&mut self, pins: &mut Pins<'_>, pin: &'static str) -> Result<Expr, String> {
        pins.used.push(pin);
        let at = pins.at(pin);
        let value = pins.table.get(pin).ok_or_else(|| format!("{at}: not given"))?;
        match value {
            toml::Value::String(s) => self.reference(s, &at),
            toml::Value::Table(table) => {
                let name = format!("{}.{pin}", pins.here);
                let index = self.graph.nodes.len();
                self.graph.names.push(name.clone());
                self.graph.nodes.push(Node { kind: Kind::Sequence, then: Vec::new() });
                let (kind, _) = self.kind(&name, table, true)?;
                self.graph.nodes[index].kind = kind;
                Ok(Expr::Pure(index))
            }
            other => Value::from_toml(other).map(Expr::Const).ok_or_else(|| format!("{at}: a number, true/false, 3 or 4 numbers, or a node")),
        }
    }

    /// A pin naming something: `self`, `parent`, a variable, a pure node, or
    /// an event's output (`tick.time`).
    fn reference(&mut self, s: &str, at: &str) -> Result<Expr, String> {
        match s {
            "self" => return Ok(Expr::Me),
            "parent" => {
                let index = self.graph.nodes.len();
                self.graph.names.push(format!("{at}.parent"));
                self.graph.nodes.push(Node { kind: Kind::Pure(Pure::Parent(Expr::Me)), then: Vec::new() });
                return Ok(Expr::Pure(index));
            }
            "children" => return Err(format!("{at}: `children` is many entities: only `send` takes it")),
            _ => {}
        }
        if let Some((node, pin)) = s.split_once('.') {
            let i = self.node_named(node).ok_or_else(|| format!("{at}: no node is named `{node}`"))?;
            let event = self.tables.get(i).and_then(|t| t.get("op")).and_then(|op| op.as_str()).unwrap_or("");
            let pins: &[(&str, EventPin)] = match event {
                "on_tick" => &[("dt", EventPin::Dt), ("time", EventPin::Time), ("step", EventPin::Step)],
                "on" => &[("value", EventPin::Value), ("from", EventPin::From)],
                "on_start" => &[],
                _ => return Err(format!("{at}: `{node}` has one output: write `{node}`")),
            };
            let (_, pin) = pins.iter().find(|(n, _)| *n == pin).ok_or_else(|| {
                let names: Vec<&str> = pins.iter().map(|(n, _)| *n).collect();
                format!("{at}: `{node}` ({event}) has no output `{pin}` (it has: {})", if names.is_empty() { "none".into() } else { names.join(", ") })
            })?;
            return Ok(Expr::Pin(i, *pin));
        }
        if let Some(var) = self.variable(s) {
            return Ok(Expr::Var(var));
        }
        let i = self.node_named(s).ok_or_else(|| format!("{at}: no node or variable is named `{s}`"))?;
        match self.class(i) {
            Class::Pure => Ok(Expr::Pure(i)),
            Class::Event => Err(format!("{at}: name one of `{s}`'s outputs, as `{s}.<output>`")),
            Class::Action => Err(format!("{at}: `{s}` is an action: it has no value")),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Class {
    Event,
    Pure,
    Action,
}

/// A node's table being read: which keys were pins.
struct Pins<'a> {
    here: String,
    op: String,
    table: &'a toml::Table,
    used: Vec<&'static str>,
}

impl Pins<'_> {
    fn at(&self, pin: &str) -> String {
        format!("node `{}` ({}) `{pin}`", self.here, self.op)
    }

    /// A pin that's a name written in the file (a signal, a component).
    fn text(&mut self, pin: &'static str) -> Result<String, String> {
        self.used.push(pin);
        match self.table.get(pin) {
            Some(toml::Value::String(s)) if !s.is_empty() => Ok(s.clone()),
            _ => Err(format!("{}: a name, in quotes", self.at(pin))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<Graph, String> {
        Graph::read(&text.parse::<toml::Table>().unwrap())
    }

    #[test]
    fn reads_nodes_inline_nodes_and_variables() {
        let graph = read(
            r#"
            [variables]
            open = false
            [nodes]
            asked = { op = "on", signal = "open", then = "check" }
            check = { op = "branch", if = { op = "not", x = "open" }, then = ["swing", "mark", "reply"] }
            swing = { op = "fire", machine = "door", trigger = "open" }
            mark = { op = "set_var", var = "open", value = true }
            reply = { op = "send", signal = "opened", to = "asked.from" }
            "#,
        )
        .unwrap();
        assert_eq!(graph.inputs(), ["open"]);
        assert_eq!(graph.outputs(), ["opened"]);
        assert_eq!(graph.variables(), [("open".to_owned(), Value::Bool(false))]);
        assert!(graph.names.iter().any(|n| n == "check.if"), "the inline `not` is a node of its own");
        assert!(graph.handles(&Event::Signal("open".into())));
        assert!(!graph.handles(&Event::Tick));
    }

    /// A variable node is its variable: one `[variables]` doesn't list
    /// starts with no value.
    #[test]
    fn a_variable_node_defines_its_variable() {
        let graph = read("[nodes]\na = { op = \"get_var\", var = \"x\" }\nb = { op = \"on_tick\", then = \"c\" }\nc = { op = \"set_var\", var = \"x\", value = 1 }").unwrap();
        assert_eq!(graph.variables(), [("x".to_owned(), Value::None)]);
    }

    #[test]
    fn a_node_may_have_a_comment() {
        read("[nodes]\na = { op = \"on_tick\", comment = \"every step\" }").unwrap();
    }

    #[test]
    fn mistakes_say_where() {
        let err = |text: &str| read(text).unwrap_err();
        assert!(err("[nodes]\na = { op = \"spin\" }").contains("no node does `spin`"));
        assert!(err("[nodes]\na = { op = \"get_var\", var = \"a\" }").contains("`a` is a node's name"));
        assert!(err("[nodes]\na = { op = \"on_tick\", then = \"b\" }").contains("no node is named `b`"));
        assert!(err("[nodes]\na = { op = \"add\", a = 1, b = 2, c = 3 }").contains("no pin `c`"));
        assert!(err("[nodes]\na = { op = \"add\", a = 1 }").contains("`b`: not given"));
        assert!(err("[nodes]\nt = { op = \"on_tick\" }\na = { op = \"add\", a = \"t.speed\", b = 1 }").contains("no output `speed`"));
        assert!(err("[nodes]\nt = { op = \"on_tick\" }\na = { op = \"add\", a = \"t\", b = 1 }").contains("`t.<output>`"));
        assert!(err("[nodes]\nt = { op = \"on_tick\", then = \"a\" }\na = { op = \"add\", a = 1, b = 1 }").contains("isn't an action"));
        assert!(err("[nodes]\na = { op = \"add\", a = { op = \"play\", animation = \"x\" }, b = 1 }").contains("isn't a pure node"));
        assert!(err("[nodes]\na = { op = \"set\", component = \"Transform\", field = \"colour\", value = 1 }").contains("translation"));
        assert!(err("[nodes]\nself = { op = \"on_tick\" }").contains("isn't self"));
    }

    #[test]
    fn loops_are_refused() {
        let exec = read("[nodes]\na = { op = \"sequence\", then = \"b\" }\nb = { op = \"sequence\", then = \"a\" }").unwrap_err();
        assert!(exec.contains("comes back"), "{exec}");
        let data = read("[nodes]\na = { op = \"add\", a = \"b\", b = 1 }\nb = { op = \"add\", a = \"a\", b = 1 }").unwrap_err();
        assert!(data.contains("depends on itself"), "{data}");
        // A diamond isn't a loop.
        read("[nodes]\na = { op = \"sequence\", then = [\"b\", \"c\"] }\nb = { op = \"sequence\", then = \"c\" }\nc = { op = \"sequence\" }").unwrap();
    }
}

//! Every node a behaviour can have, described for editors: its pins, what
//! each takes, and a new node's table (docs/design/behaviours.md §3). The
//! reader ([`Graph::read`](crate::Graph::read)) is the authority; a test
//! keeps the two agreeing.

/// What a node is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    /// Starts a run: no exec input.
    Event,
    /// Runs in an exec wire.
    Action,
    /// Computes a value when asked.
    Pure,
}

/// What an input pin takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinKind {
    /// A value: a constant, a node's output, a variable, `self`, `parent`.
    Data,
    /// A name written in the file (a signal, a component, a field, an
    /// animation, a machine, a trigger, a variable, an entity).
    Text,
}

/// One input pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PinInfo {
    pub name: &'static str,
    pub kind: PinKind,
    /// It may be left out (`of`: `self`; `send`'s `value`: none).
    pub optional: bool,
}

/// One node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpInfo {
    pub op: &'static str,
    pub kind: NodeKind,
    /// Its input pins, in the order they're shown.
    pub inputs: &'static [PinInfo],
    /// Its exec outputs (`then`; a branch's `else`).
    pub exec_outputs: &'static [&'static str],
    /// Its data outputs (a pure node's `value`, an event's outputs).
    pub outputs: &'static [&'static str],
    /// What it does, for a menu's tip.
    pub doc: &'static str,
    /// Where a menu groups it.
    pub group: &'static str,
}

const fn data(name: &'static str) -> PinInfo {
    PinInfo { name, kind: PinKind::Data, optional: false }
}
const fn maybe(name: &'static str) -> PinInfo {
    PinInfo { name, kind: PinKind::Data, optional: true }
}
const fn text(name: &'static str) -> PinInfo {
    PinInfo { name, kind: PinKind::Text, optional: false }
}

const AB: &[PinInfo] = &[data("a"), data("b")];
const X: &[PinInfo] = &[data("x")];
const VALUE: &[&str] = &["value"];
const THEN: &[&str] = &["then"];

const fn pure(op: &'static str, inputs: &'static [PinInfo], group: &'static str, doc: &'static str) -> OpInfo {
    OpInfo { op, kind: NodeKind::Pure, inputs, exec_outputs: &[], outputs: VALUE, doc, group }
}
const fn action(op: &'static str, inputs: &'static [PinInfo], doc: &'static str) -> OpInfo {
    OpInfo { op, kind: NodeKind::Action, inputs, exec_outputs: THEN, outputs: &[], doc, group: "Actions" }
}

/// Every node, grouped as a menu shows them.
pub const OPS: &[OpInfo] = &[
    OpInfo { op: "on_tick", kind: NodeKind::Event, inputs: &[], exec_outputs: THEN, outputs: &["dt", "time", "step"], doc: "Every step: its length, the scene's time (seconds), its number.", group: "Events" },
    OpInfo { op: "on_start", kind: NodeKind::Event, inputs: &[], exec_outputs: THEN, outputs: &[], doc: "Once, the first step the entity has its behaviour.", group: "Events" },
    OpInfo { op: "on", kind: NodeKind::Event, inputs: &[text("signal")], exec_outputs: THEN, outputs: &["value", "from"], doc: "A signal another behaviour sent: its value, who sent it.", group: "Events" },
    action("set", &[maybe("of"), text("component"), text("field"), data("value")], "Set a component's field (of `of`, itself if not given), at the end of the step."),
    action("set_var", &[text("var"), data("value")], "Set one of the behaviour's variables, at the end of the step."),
    action("play", &[text("animation")], "Play one of the scene's animations."),
    action("stop", &[text("animation")], "Stop one of the scene's animations where it is."),
    action("fire", &[text("machine"), text("trigger")], "Fire a trigger in one of the scene's state machines."),
    action("send", &[text("signal"), data("to"), maybe("value")], "Send a signal to an entity (or `children`): it runs next wave."),
    OpInfo { op: "branch", kind: NodeKind::Action, inputs: &[data("if")], exec_outputs: &["then", "else"], outputs: &[], doc: "`then` if true, `else` otherwise.", group: "Flow" },
    OpInfo { op: "sequence", kind: NodeKind::Action, inputs: &[], exec_outputs: THEN, outputs: &[], doc: "Runs what it's wired to, in order.", group: "Flow" },
    pure("add", AB, "Maths", "a + b (a number with a vector: each part)."),
    pure("sub", AB, "Maths", "a − b."),
    pure("mul", AB, "Maths", "a × b."),
    pure("div", AB, "Maths", "a ÷ b."),
    pure("min", AB, "Maths", "The smaller."),
    pure("max", AB, "Maths", "The larger."),
    pure("mod", AB, "Maths", "a modulo b (never negative)."),
    pure("neg", X, "Maths", "−x."),
    pure("abs", X, "Maths", "|x|."),
    pure("sin", X, "Maths", "sin x (radians)."),
    pure("cos", X, "Maths", "cos x (radians)."),
    pure("floor", X, "Maths", "x rounded down."),
    pure("fract", X, "Maths", "x − floor x."),
    pure("lt", AB, "Logic", "a < b."),
    pure("le", AB, "Logic", "a ≤ b."),
    pure("gt", AB, "Logic", "a > b."),
    pure("ge", AB, "Logic", "a ≥ b."),
    pure("equals", AB, "Logic", "a equals b (numbers, vectors, entities, bools)."),
    pure("ne", AB, "Logic", "a differs from b."),
    pure("and", AB, "Logic", "Both true."),
    pure("or", AB, "Logic", "Either true."),
    pure("not", X, "Logic", "Not x."),
    pure("select", &[data("if"), data("a"), data("b")], "Logic", "a if true, b otherwise."),
    pure("vec3", &[data("x"), data("y"), data("z")], "Vectors", "A vector of three numbers."),
    pure("vec4", &[data("x"), data("y"), data("z"), data("w")], "Vectors", "A vector of four numbers (a colour)."),
    pure("x", &[data("of")], "Vectors", "A vector's x."),
    pure("y", &[data("of")], "Vectors", "A vector's y."),
    pure("z", &[data("of")], "Vectors", "A vector's z."),
    pure("w", &[data("of")], "Vectors", "A vector's w."),
    pure("get", &[maybe("of"), text("component"), text("field")], "Entities", "A Transform's translation, rotation_degrees or scale."),
    pure("parent", &[maybe("of")], "Entities", "An entity's parent."),
    pure("entity", &[text("name")], "Entities", "The entity of this scene with that name."),
    pure("get_var", &[text("var")], "Variables", "One of the behaviour's variables (set_var sets one)."),
];

/// The node `op` does, if any.
pub fn op(op: &str) -> Option<&'static OpInfo> {
    // Old names, still read.
    let op = match op {
        "eq" => "equals",
        op => op,
    };
    OPS.iter().find(|o| o.op == op)
}

impl OpInfo {
    /// A new node's table: its op and each pin it needs, with a value that
    /// reads (`0`, `true` for a branch, a name to change).
    pub fn new_table(&self) -> toml::Table {
        let mut table = toml::Table::new();
        table.insert("op".into(), toml::Value::String(self.op.into()));
        for pin in self.inputs.iter().filter(|p| !p.optional) {
            let value = match (pin.kind, self.op, pin.name) {
                (PinKind::Text, "set" | "get", "component") => "Transform".into(),
                (PinKind::Text, "set" | "get", "field") => "translation".into(),
                (PinKind::Text, _, name) => toml::Value::String(name.into()),
                (PinKind::Data, "send", "to") => "self".into(),
                (PinKind::Data, "branch" | "select", "if") => toml::Value::Boolean(true),
                (PinKind::Data, _, _) => toml::Value::Integer(0),
            };
            table.insert(pin.name.into(), value);
        }
        table
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Graph;

    #[test]
    fn every_op_reads_and_takes_only_its_pins() {
        for info in OPS {
            // A new node reads (a `set_var` needs its variable).
            let mut nodes = toml::Table::new();
            nodes.insert("n".into(), toml::Value::Table(info.new_table()));
            let mut table = toml::Table::new();
            table.insert("nodes".into(), toml::Value::Table(nodes.clone()));
            let mut variables = toml::Table::new();
            variables.insert("var".into(), toml::Value::Integer(0));
            table.insert("variables".into(), toml::Value::Table(variables));
            Graph::read(&table).unwrap_or_else(|err| panic!("{}: {err}", info.op));
            // Every input it lists is a pin the reader takes (given one).
            for pin in info.inputs {
                let mut node = info.new_table();
                node.entry(pin.name).or_insert(match pin.kind {
                    PinKind::Text => "x".into(),
                    PinKind::Data => toml::Value::Integer(1),
                });
                if info.op == "set" && pin.name == "of" {
                    node.insert("of".into(), "self".into());
                }
                let mut nodes = toml::Table::new();
                nodes.insert("n".into(), toml::Value::Table(node));
                table.insert("nodes".into(), toml::Value::Table(nodes));
                if let Err(err) = Graph::read(&table) {
                    assert!(!err.contains("no pin"), "{} `{}`: {err}", info.op, pin.name);
                }
            }
            // And the event outputs it lists are the reader's.
            for out in info.outputs.iter().filter(|_| info.kind == NodeKind::Event) {
                let mut nodes = toml::Table::new();
                nodes.insert("n".into(), toml::Value::Table(info.new_table()));
                let use_it: toml::Table = format!("op = \"add\"\na = \"n.{out}\"\nb = 1").parse().unwrap();
                nodes.insert("u".into(), toml::Value::Table(use_it));
                table.insert("nodes".into(), toml::Value::Table(nodes));
                Graph::read(&table).unwrap_or_else(|err| panic!("{}.{out}: {err}", info.op));
            }
        }
    }
}

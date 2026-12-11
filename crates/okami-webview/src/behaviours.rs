//! The **Behaviours** view (docs/design/behaviours.md §7 step 2): VS
//! Code's bottom panel, a tab beside the Timeline and State Machines. It
//! shows one of the active scene editor's behaviours
//! (`[behaviours.<name>]`) at a time on the graph canvas the other graph
//! views use ([`okami_ui::canvas::GraphCanvas`]), Blueprint-like:
//!
//! - **A node per node** of the file; one written inline in another's pin
//!   (`if = { op = "not", x = "open" }`) is a node of its own, to the left
//!   of its owner, wired to that pin (named `owner.pin`).
//! - **Exec pins** (triangles): an action's input, an event's or action's
//!   `then` (a branch's `else` too); a `then` naming several actions has
//!   several wires, numbered in the order they run.
//! - **Data pins** (circles): a value's inputs and outputs. An input not
//!   wired shows what it is: a constant, a variable, `self`, `parent`.
//!   Names (a signal, a component, an animation) are listed under the pins.
//!
//! Editing: drag nodes (their places, `[behaviours.<name>.places]`); drag
//! from a pin to another to wire them (an exec output to an action, a
//! value to a data input; a node written inline is given a name first);
//! the background's menu adds a node (by group), a node's menu deletes it
//! or unwires its `then`. The bar picks, adds, renames and deletes a
//! behaviour and edits its variables. The selected node's pins are edited
//! in the Properties view ([`crate::behaviour_form`]), whose changes come
//! back here as [`BehaviourEdit`]s (`apply`).
//!
//! Every change is made here, in the scene's text, with `toml_edit` (its
//! comments and layout kept), and sent whole with the text it was made
//! from: the extension writes it only if the document still has that text.
//!
//! ```text
//! extension ──scene { file, text } · clear · apply { edit }──▶ Behaviours
//!           ◀──text { base, text } · select { item? } · undo · redo──
//! ```

use std::collections::HashMap;

use egui::{Color32, Pos2, RichText, Sense, Stroke, Ui, pos2, vec2};
use okami_behaviour::{
    Graph,
    catalogue::{self, NodeKind, OpInfo, PinKind},
};
use okami_ui::{
    canvas::{
        CanvasNode, CanvasText, CanvasViewer, CanvasWire, GraphCanvas, NodeFrame, NodeHeader, NodeState, PinLook,
        PinRef, PinShape, ROW_HEIGHT, node_stroke,
    },
    icons,
};
use serde::{Deserialize, Serialize};

use crate::history::{self, HistoryRequest};

/// Exec wires and pins: plain, but clear of the background either way.
fn exec_color(visuals: &egui::Visuals) -> Color32 {
    if visuals.dark_mode { Color32::from_gray(200) } else { Color32::from_gray(125) }
}

/// Value wires and pins.
fn data_color(visuals: &egui::Visuals) -> Color32 {
    if visuals.dark_mode { Color32::from_rgb(150, 200, 230) } else { Color32::from_rgb(70, 145, 205) }
}

/// Columns and rows a node with no place is laid out by; the room an
/// inline node takes left of its owner, and under the one before.
const COLUMN: f32 = 260.0;
const ROW: f32 = 140.0;
const INLINE_WIDTH: f32 = 200.0;
const INLINE_ROW: f32 = 115.0;
/// How far below its owner's top an inline node starts: under the exec wire
/// coming into the owner (its first row), so the wire never runs across it.
const INLINE_DROP: f32 = 68.0;

/// What the extension posts.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BehavioursMessage {
    Scene { file: String, text: String },
    Clear,
    /// A change from the Properties view's form.
    Apply { edit: BehaviourEdit },
    /// Show this behaviour (the content browser asked).
    Show { name: String },
    #[serde(other)]
    Unknown,
}

/// What the view asks of the extension.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BehavioursRequest {
    /// Write `text` over the scene's, if it's still `base`.
    Text { base: String, text: String },
    /// The selected node, for the Properties view (none: nothing).
    Select { item: Option<Box<BehaviourItem>> },
}

/// A change the Properties view's form asks for. `node` is a node's path:
/// its name, or `owner.pin` for one written inline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BehaviourEdit {
    /// A pin's value: a name for a name pin; for a data pin, TOML (`2`,
    /// `[0, 1, 0]`, `true`) or a name (`self`, a variable, `tick.time`).
    /// Empty: an optional pin left out, another back to its default.
    SetPin { behaviour: String, node: String, pin: String, value: String },
    RenameNode { behaviour: String, node: String, to: String },
    DeleteNode { behaviour: String, node: String },
    /// A variable renamed: its nodes, its starting value, entities' values.
    RenameVariable { behaviour: String, from: String, to: String },
    /// A variable's starting value (TOML: `0`, `true`, `[0, 1, 0]`).
    SetVariable { behaviour: String, name: String, value: String },
    /// A node's comment; empty: none.
    SetComment { behaviour: String, node: String, text: String },
}

/// The variable a selected `get_var`/`set_var` node reads or sets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ItemVariable {
    pub name: String,
    /// Its starting value as the file has it; empty: none yet.
    pub value: String,
}

/// The selected node, as the Properties view's form shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BehaviourItem {
    pub behaviour: String,
    /// Its path (`check`, or `check.if` written inline).
    pub node: String,
    pub op: String,
    pub doc: String,
    /// Written inline in another node's pin (it can't be renamed).
    pub inline: bool,
    pub pins: Vec<ItemPin>,
    /// The behaviour's variables, the scene's entity names and animations,
    /// for the form's suggestions.
    pub variables: Vec<String>,
    pub entities: Vec<String>,
    pub animations: Vec<String>,
    /// The scene's state machines (for a `fire` node's `machine`).
    #[serde(default)]
    pub machines: Vec<String>,
    /// A variable's node: the variable (named and given its starting value
    /// in Properties; there's no other list of them).
    #[serde(default)]
    pub variable: Option<ItemVariable>,
    /// What the view titles it (its signal, animation, variable…).
    #[serde(default)]
    pub title: String,
    /// The author's note on it; empty: none.
    #[serde(default)]
    pub comment: String,
}

/// One pin of the selected node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ItemPin {
    pub name: String,
    /// A name pin (not a value).
    pub text: bool,
    pub optional: bool,
    /// As the file has it (TOML for a value; the name for a name pin);
    /// empty if left out.
    pub value: String,
    /// Fed by another node: its path and output (`tick.time`).
    pub wired: Option<String>,
}

/// One node as shown.
#[derive(Debug, Clone)]
struct Node {
    /// Its name, or `owner.pin` (written inline).
    path: String,
    op: String,
    info: Option<&'static OpInfo>,
    table: toml::Table,
}

impl Node {
    fn inline(&self) -> bool {
        self.path.contains('.')
    }

    fn kind(&self) -> NodeKind {
        self.info.map_or(NodeKind::Action, |i| i.kind)
    }

    /// Its exec input (actions have one).
    fn exec_in(&self) -> bool {
        self.kind() == NodeKind::Action
    }

    /// Its value inputs, as rows.
    fn data_inputs(&self) -> Vec<&'static str> {
        self.info.map_or(Vec::new(), |i| i.inputs.iter().filter(|p| p.kind == PinKind::Data).map(|p| p.name).collect())
    }

    /// Its title, what it does (the subtitle), and the name pins the title
    /// shows: a node has no name of its own to show; it's what it does to
    /// what (the signal, the animation, the variable).
    fn title(&self) -> (String, String, Vec<&'static str>) {
        let text = |pin: &str| self.table.get(pin).and_then(|v| v.as_str()).filter(|s| !s.is_empty()).unwrap_or("?").to_owned();
        let op = self.op.as_str();
        match op {
            _ if self.info.is_none() => (format!("{op} ?"), "no such node".into(), vec![]),
            "on" => (text("signal"), "received".into(), vec!["signal"]),
            "on_tick" => ("tick".into(), "every step".into(), vec![]),
            "on_start" => ("start".into(), "on its first step".into(), vec![]),
            "send" => (text("signal"), "send".into(), vec!["signal"]),
            "play" | "stop" => (text("animation"), op.into(), vec!["animation"]),
            "fire" => (text("trigger"), format!("fire · {}", text("machine")), vec!["trigger", "machine"]),
            "set" | "get" => (format!("{}.{}", text("component"), text("field")), op.into(), vec!["component", "field"]),
            "get_var" | "set_var" => (text("var"), (if op == "set_var" { "set" } else { "get" }).into(), vec!["var"]),
            "entity" => (text("name"), "entity".into(), vec!["name"]),
            _ => (op.into(), String::new(), vec![]),
        }
    }

    /// A variable's get or set node.
    fn is_variable(&self) -> bool {
        matches!(self.op.as_str(), "get_var" | "set_var")
    }

    /// The author's note on it (`comment = "..."`), if any.
    fn comment(&self) -> Option<&str> {
        self.table.get("comment").and_then(|c| c.as_str()).filter(|c| !c.trim().is_empty())
    }

    fn text_pins(&self) -> Vec<&'static str> {
        self.info.map_or(Vec::new(), |i| i.inputs.iter().filter(|p| p.kind == PinKind::Text).map(|p| p.name).collect())
    }

    fn exec_outputs(&self) -> &'static [&'static str] {
        self.info.map_or(&[], |i| i.exec_outputs)
    }

    fn data_outputs(&self) -> &'static [&'static str] {
        self.info.map_or(&[], |i| i.outputs)
    }

    fn inputs(&self) -> usize {
        usize::from(self.exec_in()) + self.data_inputs().len()
    }

    fn outputs(&self) -> usize {
        self.exec_outputs().len() + self.data_outputs().len()
    }

    /// The actions its exec output `pin` names.
    fn targets(&self, pin: &str) -> Vec<String> {
        match self.table.get(pin) {
            Some(toml::Value::String(s)) => vec![s.clone()],
            Some(toml::Value::Array(list)) => list.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect(),
            _ => Vec::new(),
        }
    }
}

/// A behaviour as the file has it.
#[derive(Debug, Clone, Default)]
struct Shown {
    nodes: Vec<Node>,
    places: HashMap<String, [f32; 2]>,
    variables: Vec<(String, String)>,
    /// Why it doesn't read (shown in the bar).
    error: Option<String>,
}

/// What the scene has besides its behaviours.
#[derive(Debug, Clone, Default)]
struct SceneNames {
    entities: Vec<String>,
    animations: Vec<String>,
    machines: Vec<String>,
}

pub struct BehavioursApp {
    file: Option<String>,
    text: String,
    /// The scene's behaviours, by name, as the file has them.
    behaviours: Vec<(String, toml::Table)>,
    scene: SceneNames,
    /// Why the scene's text doesn't read.
    error: Option<String>,
    /// The behaviour shown, by name.
    shown_name: Option<String>,
    shown: Shown,
    name_edit: String,
    canvas: GraphCanvas,
    places: Vec<Pos2>,
    settled: Vec<Pos2>,
    selected: Option<String>,
    last_select: Option<String>,
    fit_pending: bool,
    outgoing: Vec<String>,
}

impl Default for BehavioursApp {
    fn default() -> Self {
        Self::new()
    }
}

fn json(value: &impl Serialize) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

/// `base` the first name not in `taken`: `base`, `base_2`, ...
fn unique(taken: &[String], base: &str) -> String {
    (1..).map(|i| if i == 1 { base.to_owned() } else { format!("{base}_{i}") }).find(|n| !taken.contains(n)).expect("endless")
}

/// A value as a file writes it, on one line.
fn show(value: &toml::Value) -> String {
    match value {
        toml::Value::String(s) => s.clone(),
        toml::Value::Float(f) => {
            let s = format!("{f}");
            if s.contains('.') || s.contains('e') || s.contains("inf") || s.contains("NaN") { s } else { format!("{s}.0") }
        }
        toml::Value::Array(list) => format!("[{}]", list.iter().map(show).collect::<Vec<_>>().join(", ")),
        toml::Value::Table(_) => "{ … }".to_owned(),
        other => other.to_string(),
    }
}

impl BehavioursApp {
    pub fn new() -> Self {
        Self {
            file: None,
            text: String::new(),
            behaviours: Vec::new(),
            scene: SceneNames::default(),
            error: None,
            shown_name: None,
            shown: Shown::default(),
            name_edit: String::new(),
            canvas: GraphCanvas::new("okami-behaviours").with_wiring(),
            places: Vec::new(),
            settled: Vec::new(),
            selected: None,
            last_select: None,
            fit_pending: true,
            outgoing: Vec::new(),
        }
    }

    pub fn receive(&mut self, json: &str) {
        match serde_json::from_str::<BehavioursMessage>(json) {
            Ok(BehavioursMessage::Scene { file, text }) => {
                if self.file.as_deref() != Some(file.as_str()) {
                    self.fit_pending = true;
                    self.selected = None;
                    self.shown_name = None;
                }
                self.file = Some(file);
                self.read(text);
            }
            Ok(BehavioursMessage::Clear) => {
                *self = Self { outgoing: std::mem::take(&mut self.outgoing), ..Self::new() };
                self.send_select();
            }
            Ok(BehavioursMessage::Apply { edit }) => self.apply(edit),
            Ok(BehavioursMessage::Show { name }) => self.pick(name),
            _ => {}
        }
    }

    /// Show behaviour `name` (if the scene has it).
    fn pick(&mut self, name: String) {
        if self.shown_name.as_ref() == Some(&name) || !self.names().contains(&name) {
            return;
        }
        self.shown_name = Some(name.clone());
        self.name_edit = name.clone();
        self.selected = None;
        self.fit_pending = true;
        self.shown = self.build(&name);
        self.lay_out();
        self.send_select();
    }

    pub fn take_outgoing(&mut self) -> Vec<String> {
        std::mem::take(&mut self.outgoing)
    }

    /// The scene's behaviours from its text.
    fn read(&mut self, text: String) {
        self.text = text;
        let table: toml::Table = match self.text.parse() {
            Ok(table) => table,
            Err(e) => {
                self.error = Some(toml::de::Error::message(&e).to_owned());
                return;
            }
        };
        self.error = None;
        self.behaviours = match table.get("behaviours") {
            Some(toml::Value::Table(list)) => {
                list.iter().filter_map(|(name, v)| Some((name.clone(), v.as_table()?.clone()))).collect()
            }
            _ => Vec::new(),
        };
        let entity_names = table.get("entity").and_then(|e| e.as_array()).map_or(Vec::new(), |list| {
            list.iter().filter_map(|e| e.get("name")?.as_str().map(str::to_owned)).collect()
        });
        let animations = crate::timeline::read(&self.text).map(|r| r.clips.iter().map(|c| c.animation.name.clone()).collect());
        let machines = table.get("machine").and_then(|m| m.as_array()).map_or(Vec::new(), |list| {
            list.iter().filter_map(|m| m.get("name")?.as_str().map(str::to_owned)).collect()
        });
        self.scene = SceneNames { entities: entity_names, animations: animations.unwrap_or_default(), machines };
        let names = self.names();
        if self.shown_name.as_ref().is_none_or(|s| !names.contains(s)) {
            self.shown_name = names.first().cloned();
            self.fit_pending = true;
            self.selected = None;
        }
        self.name_edit = self.shown_name.clone().unwrap_or_default();
        self.shown = self.shown_name.as_ref().map(|n| self.build(n)).unwrap_or_default();
        if self.selected.as_ref().is_some_and(|s| !self.shown.nodes.iter().any(|n| &n.path == s)) {
            self.selected = None;
        }
        self.lay_out();
        self.last_select = None; // its pins may have changed
        self.send_select();
    }

    fn names(&self) -> Vec<String> {
        self.behaviours.iter().map(|(n, _)| n.clone()).collect()
    }

    /// Behaviour `name`'s nodes (inline ones too), places and variables.
    fn build(&self, name: &str) -> Shown {
        let Some((_, table)) = self.behaviours.iter().find(|(n, _)| n == name) else { return Shown::default() };
        let mut shown = Shown { error: Graph::read(table).err(), ..Shown::default() };
        if let Some(toml::Value::Table(variables)) = table.get("variables") {
            shown.variables = variables.iter().map(|(n, v)| (n.clone(), show(v))).collect();
        }
        // A variable node is its variable, listed in [variables] or not
        // (then with no starting value yet).
        if let Some(toml::Value::Table(nodes)) = table.get("nodes") {
            for name in named_variables(nodes) {
                if !shown.variables.iter().any(|(n, _)| *n == name) {
                    shown.variables.push((name, String::new()));
                }
            }
        }
        let variables: Vec<&str> = shown.variables.iter().map(|(n, _)| n.as_str()).collect();
        let mut nodes_out = Vec::new();
        if let Some(toml::Value::Table(nodes)) = table.get("nodes") {
            for (node, value) in nodes {
                if let toml::Value::Table(t) = value {
                    add_node(&mut nodes_out, node.clone(), t, &variables);
                }
            }
        }
        shown.nodes = nodes_out;
        if let Some(toml::Value::Table(places)) = table.get("places") {
            for (node, value) in places {
                let at: Option<Vec<f32>> = value.as_array().map(|a| {
                    a.iter().filter_map(|v| v.as_float().map(|f| f as f32).or(v.as_integer().map(|i| i as f32))).collect()
                });
                if let Some(&[x, y]) = at.as_deref() {
                    shown.places.insert(node.clone(), [x, y]);
                }
            }
        }
        shown
    }

    /// Each node's place: the file's, or laid out: a column per step of
    /// exec wires from the events (left), each column's nodes one under
    /// another; a node's inline ones in room left of it, below the exec wire
    /// coming in (`INLINE_DROP`), stacked, deeper ones further left.
    fn lay_out(&mut self) {
        let nodes = &self.shown.nodes;
        let index: HashMap<&str, usize> = nodes.iter().enumerate().map(|(i, n)| (n.path.as_str(), i)).collect();
        let mut column = vec![0usize; nodes.len()];
        // Exec depth (wires don't loop when the file reads; capped anyway).
        for _ in 0..nodes.len().min(32) {
            for (i, node) in nodes.iter().enumerate() {
                for pin in node.exec_outputs() {
                    for target in node.targets(pin) {
                        if let Some(&t) = index.get(target.as_str()) {
                            column[t] = column[t].max(column[i] + 1);
                        }
                    }
                }
            }
        }
        // Each named node's inline ones (in order) and how deep they go.
        let root = |path: &str| path.split('.').next().unwrap_or(path).to_owned();
        let mut inline: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, node) in nodes.iter().enumerate().filter(|(_, n)| n.inline()) {
            inline.entry(root(&node.path)).or_default().push(i);
        }
        let depth = |i: usize| nodes[i].path.matches('.').count();
        let inner = |i: usize| inline.get(&nodes[i].path).map_or(0, |list| list.iter().map(|&k| depth(k)).max().unwrap_or(0));
        // A named value node (no exec wires) sits as if written inside the
        // pin first reading it: left of that action, one deeper than the pin.
        let pure = |i: usize| !nodes[i].inline() && !nodes[i].exec_in() && nodes[i].exec_outputs().is_empty();
        let mut readers: Vec<Option<usize>> = vec![None; nodes.len()];
        for (c, node) in nodes.iter().enumerate() {
            for pin in node.data_inputs() {
                if let Some(toml::Value::String(s)) = node.table.get(pin)
                    && let Some(&p) = index.get(s.split('.').next().unwrap_or(s))
                    && pure(p)
                    && p != index[root(&node.path).as_str()]
                {
                    readers[p].get_or_insert(c);
                }
            }
        }
        // (anchor: the exec node it sits by, how deep left of it); a chain of
        // them resolved a link a pass.
        let mut anchor: Vec<Option<(usize, usize)>> = vec![None; nodes.len()];
        for _ in 0..nodes.len().min(16) {
            for p in 0..nodes.len() {
                let Some(c) = readers[p] else { continue };
                let r = index[root(&nodes[c].path).as_str()];
                anchor[p] = if pure(r) { anchor[r].map(|(a, d)| (a, d + depth(c) + 1)) } else { Some((r, depth(c) + 1)) };
            }
        }
        for (p, at) in anchor.iter().enumerate() {
            if let Some((a, _)) = *at {
                column[p] = column[a];
            }
        }
        let columns = column.iter().copied().max().map_or(0, |c| c + 1);
        let mut deepest = vec![0usize; columns];
        for i in (0..nodes.len()).filter(|&i| !nodes[i].inline()) {
            let d = anchor[i].map_or(0, |(_, d)| d) + inner(i);
            deepest[column[i]] = deepest[column[i]].max(d);
        }
        // Rows each exec node's value nodes take below it.
        let rows_of = |i: usize| inline.get(&nodes[i].path).map_or(0, Vec::len);
        let mut rows: Vec<usize> = (0..nodes.len()).map(rows_of).collect();
        for (p, at) in anchor.iter().enumerate() {
            if let Some((a, _)) = *at {
                rows[a] += 1 + rows_of(p);
            }
        }
        let mut x = Vec::with_capacity(columns);
        let mut at = 0.0;
        for d in &deepest {
            at += *d as f32 * INLINE_WIDTH;
            x.push(at);
            at += COLUMN;
        }
        let mut places: Vec<Option<Pos2>> = nodes.iter().map(|n| self.shown.places.get(&n.path).map(|&[x, y]| pos2(x, y))).collect();
        // In the order they run: each event, then what it runs, its first
        // wire's (`1`) before its second's, depth first, so a chain reads
        // along one row and a fan-out's rows go down in order.
        let mut order = Vec::new();
        let mut from: Vec<Option<usize>> = vec![None; nodes.len()];
        let mut seen = vec![false; nodes.len()];
        fn visit(
            i: usize,
            nodes: &[Node],
            index: &HashMap<&str, usize>,
            seen: &mut [bool],
            from: &mut [Option<usize>],
            order: &mut Vec<usize>,
        ) {
            if std::mem::replace(&mut seen[i], true) {
                return;
            }
            order.push(i);
            for pin in nodes[i].exec_outputs() {
                for target in nodes[i].targets(pin) {
                    if let Some(&t) = index.get(target.as_str())
                        && !seen[t]
                    {
                        from[t].get_or_insert(i);
                        visit(t, nodes, index, seen, from, order);
                    }
                }
            }
        }
        let heads: Vec<usize> = (0..nodes.len()).filter(|&i| !nodes[i].inline() && column[i] == 0).collect();
        for i in heads.into_iter().chain(0..nodes.len()) {
            if !nodes[i].inline() && anchor[i].is_none() {
                visit(i, nodes, &index, &mut seen, &mut from, &mut order);
            }
        }
        // Each in its column, no higher than what runs it (so a chain is
        // level), under what's already there.
        let mut cursor = vec![0.0f32; columns];
        for i in order {
            let c = column[i];
            let stacked = if rows[i] == 0 { 0.0 } else { INLINE_DROP + rows[i] as f32 * INLINE_ROW };
            if places[i].is_none() {
                let level = from[i].and_then(|f| places[f]).map_or(0.0, |p| p.y);
                places[i] = Some(pos2(x[c], cursor[c].max(level)));
            }
            if let Some(p) = places[i] {
                cursor[c] = cursor[c].max(p.y + ROW.max(stacked));
            }
        }
        // Named value nodes under their action's own inline ones, in order.
        let mut next: Vec<usize> = (0..nodes.len()).map(rows_of).collect();
        for p in 0..nodes.len() {
            let Some((a, d)) = anchor[p] else { continue };
            if places[p].is_none()
                && let Some(base) = places[a]
            {
                places[p] = Some(base + vec2(-(d as f32) * INLINE_WIDTH, INLINE_DROP + next[a] as f32 * INLINE_ROW));
            }
            next[a] += 1 + rows_of(p);
        }
        // Inline ones from their named node's place (an owner's own place may be the file's).
        for (owner, list) in &inline {
            let Some(base) = index.get(owner.as_str()).and_then(|&o| places[o]) else { continue };
            for (k, &i) in list.iter().enumerate() {
                if places[i].is_none() {
                    places[i] = Some(base + vec2(-(depth(i) as f32) * INLINE_WIDTH, INLINE_DROP + k as f32 * INLINE_ROW));
                }
            }
        }
        self.places = places.into_iter().map(|p| p.unwrap_or(Pos2::ZERO)).collect();
        self.settled = self.places.clone();
    }

    fn item(&self) -> Option<BehaviourItem> {
        let behaviour = self.shown_name.clone()?;
        let path = self.selected.as_ref()?;
        let node = self.shown.nodes.iter().find(|n| &n.path == path)?;
        let info = node.info?;
        let pins = info
            .inputs
            .iter()
            .map(|pin| {
                let value = node.table.get(pin.name);
                let wired = match value {
                    Some(toml::Value::Table(_)) => Some(format!("{}.{}", node.path, pin.name)),
                    Some(toml::Value::String(s)) if pin.kind == PinKind::Data && self.is_source(s) => Some(s.clone()),
                    // A variable read by name: from its get node.
                    Some(toml::Value::String(s)) if pin.kind == PinKind::Data && self.is_variable(s) => {
                        Some(format!("{}.{}", node.path, pin.name))
                    }
                    _ => None,
                };
                ItemPin {
                    name: pin.name.to_owned(),
                    text: pin.kind == PinKind::Text,
                    optional: pin.optional,
                    value: value.map(show).unwrap_or_default(),
                    wired,
                }
            })
            .collect();
        Some(BehaviourItem {
            behaviour,
            node: node.path.clone(),
            op: node.op.clone(),
            doc: info.doc.to_owned(),
            inline: node.inline(),
            pins,
            variables: self.shown.variables.iter().map(|(n, _)| n.clone()).collect(),
            entities: self.scene.entities.clone(),
            animations: self.scene.animations.clone(),
            machines: self.scene.machines.clone(),
            title: node.title().0,
            comment: node.comment().unwrap_or_default().to_owned(),
            variable: matches!(node.op.as_str(), "get_var" | "set_var")
                .then(|| node.table.get("var").and_then(|v| v.as_str()))
                .flatten()
                .map(|name| ItemVariable {
                    name: name.to_owned(),
                    value: self.shown.variables.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone()).unwrap_or_default(),
                }),
        })
    }

    /// Whether `s` names another node's output (a wire), not a variable or
    /// `self`.
    fn is_variable(&self, s: &str) -> bool {
        self.shown.variables.iter().any(|(n, _)| n == s)
    }

    fn is_source(&self, s: &str) -> bool {
        let node = s.split_once('.').map_or(s, |(n, _)| n);
        self.shown.nodes.iter().any(|n| !n.inline() && n.path == node)
    }

    fn send_select(&mut self) {
        let item = self.item();
        let key = item.as_ref().map(json);
        if key != self.last_select {
            self.last_select = key;
            self.outgoing.push(json(&BehavioursRequest::Select { item: item.map(Box::new) }));
        }
    }

    // ---- edits -------------------------------------------------------------------

    /// Make `change` in the text and ask the extension to write it.
    fn change(&mut self, change: impl FnOnce(&mut toml_edit::DocumentMut) -> Option<()>) {
        let Ok(mut doc) = self.text.parse::<toml_edit::DocumentMut>() else { return };
        if change(&mut doc).is_none() {
            return;
        }
        let text = doc.to_string();
        if text != self.text {
            self.outgoing.push(json(&BehavioursRequest::Text { base: self.text.clone(), text }));
        }
    }

    pub fn apply(&mut self, edit: BehaviourEdit) {
        match edit {
            BehaviourEdit::SetPin { behaviour, node, pin, value } => {
                let text_pin = self.shown.nodes.iter().find(|n| n.path == node).and_then(|n| n.info).and_then(|i| {
                    i.inputs.iter().find(|p| p.name == pin).map(|p| (p.kind == PinKind::Text, p.optional))
                });
                let Some((text_pin, optional)) = text_pin else { return };
                let value = value.trim().to_owned();
                self.change(|doc| {
                    let table = node_mut(doc, &behaviour, &node)?;
                    if value.is_empty() {
                        if optional {
                            table.remove(&pin);
                        } else {
                            table.insert(&pin, toml_edit::Item::Value(default_value(&pin)));
                        }
                        return Some(());
                    }
                    let parsed = if text_pin { toml_edit::Value::from(value.as_str()) } else { parse_value(&value) };
                    table.insert(&pin, toml_edit::Item::Value(parsed));
                    // A variable no node names any more goes.
                    prune_variables(doc, &behaviour);
                    Some(())
                });
            }
            BehaviourEdit::RenameNode { behaviour, node, to } => {
                let to = to.trim().to_owned();
                let taken: Vec<String> = self.shown.nodes.iter().map(|n| n.path.clone()).collect();
                let reserved = ["self", "parent", "children"].contains(&to.as_str());
                let variable = self.shown.variables.iter().any(|(n, _)| *n == to);
                if to.is_empty() || to.contains('.') || reserved || variable || taken.contains(&to) || node.contains('.') {
                    return;
                }
                if self.selected.as_deref() == Some(node.as_str()) {
                    self.selected = Some(to.clone());
                }
                self.change(|doc| rename_node(doc, &behaviour, &node, &to));
            }
            BehaviourEdit::DeleteNode { behaviour, node } => {
                self.selected = None;
                self.change(|doc| {
                    delete_node(doc, &behaviour, &node)?;
                    prune_variables(doc, &behaviour);
                    Some(())
                });
            }
            BehaviourEdit::RenameVariable { behaviour, from, to } => {
                let to = to.trim().to_owned();
                let reserved = ["self", "parent", "children"].contains(&to.as_str());
                let taken = self.shown.variables.iter().any(|(n, _)| *n == to) || self.shown.nodes.iter().any(|n| n.path == to);
                if to.is_empty() || to.contains('.') || reserved || taken {
                    return;
                }
                self.change(|doc| rename_variable(doc, &behaviour, &from, &to));
            }
            BehaviourEdit::SetComment { behaviour, node, text } => {
                let text = text.trim().to_owned();
                self.change(|doc| {
                    let table = node_mut(doc, &behaviour, &node)?;
                    if text.is_empty() {
                        table.remove("comment");
                    } else {
                        table.insert("comment", toml_edit::value(text.as_str()));
                    }
                    Some(())
                });
            }
            BehaviourEdit::SetVariable { behaviour, name, value } => {
                if Some(&behaviour) == self.shown_name.as_ref() {
                    self.set_variable(&name, Some(value.trim()));
                }
            }
        }
    }

    fn add_behaviour(&mut self) {
        let name = unique(&self.names(), "behaviour");
        self.shown_name = Some(name.clone());
        self.change(|doc| {
            let list = implicit(doc.as_table_mut(), "behaviours")?;
            let mut behaviour = toml_edit::Table::new();
            behaviour.insert("nodes", toml_edit::Item::Table(toml_edit::Table::new()));
            list.insert(&name, toml_edit::Item::Table(behaviour));
            Some(())
        });
    }

    fn rename_behaviour(&mut self, name: &str, to: &str) {
        self.shown_name = Some(to.to_owned());
        self.change(|doc| {
            let list = doc.get_mut("behaviours")?.as_table_like_mut()?;
            let item = list.remove(name)?;
            list.insert(to, item);
            for entity in entities_mut(doc) {
                each_run(entity, |run| {
                    if run.get("graph").and_then(|g| g.as_str()) == Some(name) {
                        run.insert("graph", toml_edit::value(to));
                    }
                    true
                });
            }
            Some(())
        });
    }

    /// The behaviour, and the `Behaviour` of every entity running it.
    fn delete_behaviour(&mut self, name: &str) {
        self.shown_name = None;
        self.change(|doc| {
            doc.get_mut("behaviours")?.as_table_like_mut()?.remove(name);
            for entity in entities_mut(doc) {
                each_run(entity, |run| run.get("graph").and_then(|g| g.as_str()) != Some(name));
            }
            Some(())
        });
    }

    fn add_node(&mut self, op: &'static OpInfo, at: Pos2) {
        self.add_node_with(op, at, None);
    }

    /// A `get_var` (`set: false`) or `set_var` node of variable `var`,
    /// named after it.
    fn add_variable_node(&mut self, var: &str, set: bool, at: Pos2) {
        let op = catalogue::op(if set { "set_var" } else { "get_var" });
        if let Some(op) = op {
            self.add_node_with(op, at, Some(var));
        }
    }

    /// A new variable (`var`, `var2`…, starting at 0) and a node reading it.
    fn new_variable(&mut self, at: Pos2) {
        let taken: Vec<String> = self.shown.variables.iter().map(|(n, _)| n.clone()).chain(self.shown.nodes.iter().map(|n| n.path.clone())).collect();
        let name = unique(&taken, "var");
        if let Some(op) = catalogue::op("get_var") {
            self.add_node_defining(op, at, Some(&name), true);
        }
    }

    fn add_node_with(&mut self, op: &'static OpInfo, at: Pos2, var: Option<&str>) {
        self.add_node_defining(op, at, var, false);
    }

    /// A node; with `define`, its variable `var` too (starting at 0), in
    /// the same change.
    fn add_node_defining(&mut self, op: &'static OpInfo, at: Pos2, var: Option<&str>, define: bool) {
        let Some(behaviour) = self.shown_name.clone() else { return };
        let taken: Vec<String> = self.shown.nodes.iter().map(|n| n.path.clone()).chain(self.shown.variables.iter().map(|(n, _)| n.clone())).collect();
        let name = match var {
            Some(var) => unique(&taken, &format!("{}_{var}", if op.op == "set_var" { "set" } else { "get" })),
            None => unique(&taken, op.op),
        };
        self.selected = Some(name.clone());
        self.change(|doc| {
            let b = doc.get_mut("behaviours")?.get_mut(&behaviour)?.as_table_like_mut()?;
            if b.get("nodes").is_none() {
                b.insert("nodes", toml_edit::Item::Table(toml_edit::Table::new()));
            }
            let mut table = toml_edit::InlineTable::new();
            table.insert("op", op.op.into());
            let new = op.new_table();
            for pin in op.inputs {
                if let Some(value) = new.get(pin.name) {
                    table.insert(pin.name, to_edit(value));
                }
            }
            if let Some(var) = var {
                table.insert("var", var.into());
                if define {
                    if b.get("variables").is_none() {
                        b.insert("variables", toml_edit::Item::Table(toml_edit::Table::new()));
                    }
                    b.get_mut("variables")?.as_table_like_mut()?.insert(var, toml_edit::value(0.0));
                }
            }
            b.get_mut("nodes")?.as_table_like_mut()?.insert(&name, toml_edit::Item::Value(table.into()));
            set_place(b, &name, at);
            Some(())
        });
    }

    fn set_variable(&mut self, name: &str, value: Option<&str>) {
        let Some(behaviour) = self.shown_name.clone() else { return };
        self.change(|doc| {
            let b = doc.get_mut("behaviours")?.get_mut(&behaviour)?.as_table_like_mut()?;
            match value {
                Some(value) => {
                    if b.get("variables").is_none() {
                        b.insert("variables", toml_edit::Item::Table(toml_edit::Table::new()));
                    }
                    let parsed = parse_value(value);
                    // A variable is a constant: a name isn't one.
                    if parsed.is_str() {
                        return None;
                    }
                    let kind = value_kind(&parsed);
                    b.get_mut("variables")?.as_table_like_mut()?.insert(name, toml_edit::Item::Value(parsed));
                    // Entities' own values of another kind would no longer load.
                    for entity in entities_mut(doc) {
                        each_run(entity, |run| {
                            if run.get("graph").and_then(|g| g.as_str()) == Some(behaviour.as_str())
                                && run.get(name).and_then(|v| v.as_value()).is_some_and(|v| value_kind(v) != kind)
                            {
                                run.remove(name);
                                run.fmt();
                            }
                            true
                        });
                    }
                }
                None => {
                    b.get_mut("variables")?.as_table_like_mut()?.remove(name);
                    // Entities' own values of it go too.
                    for entity in entities_mut(doc) {
                        each_run(entity, |run| {
                            if run.get("graph").and_then(|g| g.as_str()) == Some(behaviour.as_str()) {
                                run.remove(name);
                                run.fmt();
                            }
                            true
                        });
                    }
                }
            }
            Some(())
        });
    }

    /// A wire dragged from `from` (an output) to `to` (an input).
    fn wire(&mut self, from: PinRef, to: PinRef) {
        let Some(behaviour) = self.shown_name.clone() else { return };
        let (Some(source), Some(target)) = (self.shown.nodes.get(from.node).cloned(), self.shown.nodes.get(to.node).cloned()) else {
            return;
        };
        let exec_outs = source.exec_outputs();
        let target_exec = target.exec_in();
        if from.pin < exec_outs.len() {
            // Exec: onto an action's exec input.
            if !(target_exec && to.pin == 0) || target.inline() || target.path == source.path {
                return;
            }
            let pin = exec_outs[from.pin];
            self.change(|doc| {
                let table = node_mut(doc, &behaviour, &source.path)?;
                let mut targets = source.targets(pin);
                if targets.contains(&target.path) {
                    return None;
                }
                targets.push(target.path.clone());
                table.insert(pin, toml_edit::Item::Value(names_value(&targets)));
                Some(())
            });
            return;
        }
        // Data: onto a value input.
        let output = source.data_outputs()[from.pin - exec_outs.len()];
        let Some(input) = to.pin.checked_sub(usize::from(target_exec)).and_then(|k| target.data_inputs().get(k).copied()) else {
            return;
        };
        if target.path == source.path {
            return;
        }
        // A node written inline has no name to wire from: it's given one.
        let (name, hoist) = if source.inline() {
            let taken: Vec<String> = self.shown.nodes.iter().map(|n| n.path.clone()).collect();
            (unique(&taken, &source.path.replace('.', "_")), true)
        } else {
            (source.path.clone(), false)
        };
        let reference = match source.kind() {
            NodeKind::Event => format!("{name}.{output}"),
            _ => name.clone(),
        };
        let at = self.places.get(from.node).copied().unwrap_or_default();
        self.change(|doc| {
            if hoist {
                let (owner, pin) = source.path.rsplit_once('.')?;
                let owner = node_mut(doc, &behaviour, owner)?;
                let value = match owner.get(pin)?.as_value()?.clone() {
                    // A variable read by name: its get node, written out.
                    toml_edit::Value::String(var) => get_var(var.value()),
                    value => value,
                };
                owner.insert(pin, toml_edit::Item::Value(name.as_str().into()));
                let b = doc.get_mut("behaviours")?.get_mut(&behaviour)?.as_table_like_mut()?;
                b.get_mut("nodes")?.as_table_like_mut()?.insert(&name, toml_edit::Item::Value(value));
                set_place(b, &name, at);
            }
            node_mut(doc, &behaviour, &target.path)?.insert(input, toml_edit::Item::Value(reference.as_str().into()));
            Some(())
        });
    }

    /// Node `node`'s exec output `pin` wired to nothing.
    fn unwire(&mut self, node: &str, pin: &str) {
        let Some(behaviour) = self.shown_name.clone() else { return };
        self.change(|doc| {
            node_mut(doc, &behaviour, node)?.remove(pin);
            Some(())
        });
    }

    fn report_moves(&mut self, ui: &Ui) {
        if !ui.input(|i| i.pointer.any_down()) {
            self.save_moves();
        }
    }

    /// Writes the places of what was dragged since the last time, and of
    /// every node the file has no place for yet: those are laid out, and
    /// laying out again without the moved one would shift them.
    fn save_moves(&mut self) {
        let moved = |i: usize| self.settled.get(i).is_none_or(|was| was.distance(self.places[i]) > 0.5);
        if !(0..self.places.len().min(self.shown.nodes.len())).any(moved) {
            return;
        }
        let places: Vec<(String, Pos2)> = self
            .shown
            .nodes
            .iter()
            .enumerate()
            .filter(|&(i, n)| moved(i) || !self.shown.places.contains_key(&n.path))
            .map(|(i, n)| (n.path.clone(), self.places[i]))
            .collect();
        self.settled = self.places.clone();
        let moved = places;
        let Some(behaviour) = self.shown_name.clone() else { return };
        self.change(|doc| {
            let b = doc.get_mut("behaviours")?.get_mut(&behaviour)?.as_table_like_mut()?;
            for (node, at) in &moved {
                set_place(b, node, *at);
            }
            Some(())
        });
    }

    // ---- drawing -----------------------------------------------------------------

    pub fn ui(&mut self, ui: &mut Ui) {
        icons::install(ui.ctx());
        match history::shortcuts(ui.ctx()) {
            (true, _) => self.outgoing.push(json(&HistoryRequest::Undo)),
            (_, true) => self.outgoing.push(json(&HistoryRequest::Redo)),
            _ => {}
        }
        egui::CentralPanel::default().show(ui, |ui| {
            if self.file.is_none() {
                ui.weak("Open a scene (a .scene.toml) to edit its behaviours.");
                return;
            }
            self.bar(ui);
            let warning = |ui: &mut Ui, text: &str| ui.colored_label(Color32::from_rgb(230, 110, 90), format!("{} {text}", icons::WARNING));
            if let Some(error) = &self.error {
                warning(ui, error);
            } else if let Some(error) = &self.shown.error {
                warning(ui, error);
            }
            ui.separator();
            if self.shown_name.is_none() {
                ui.weak("This scene has no behaviours: ＋ adds one. An entity runs one with [entity.Behaviour] graph = \"<name>\".");
                return;
            }
            self.graph(ui);
        });
        self.send_select();
    }

    fn bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let names = self.names();
            let mut picked = None;
            egui::ComboBox::from_id_salt("okami-behaviour")
                .selected_text(self.shown_name.clone().unwrap_or_else(|| "No behaviour".into()))
                .show_ui(ui, |ui| {
                    for name in &names {
                        if ui.selectable_label(self.shown_name.as_ref() == Some(name), name).clicked() {
                            picked = Some(name.clone());
                        }
                    }
                });
            if let Some(name) = picked {
                self.pick(name);
            }
            if ui.button(icons::ADD.to_string()).on_hover_text("Add a behaviour").clicked() {
                self.add_behaviour();
            }
            let Some(shown) = self.shown_name.clone() else { return };
            let field = ui.add(egui::TextEdit::singleline(&mut self.name_edit).desired_width(120.0)).on_hover_text("Its name");
            if field.lost_focus() {
                let to = self.name_edit.trim().to_owned();
                if !to.is_empty() && to != shown && !names.contains(&to) {
                    self.rename_behaviour(&shown, &to);
                } else {
                    self.name_edit = shown.clone();
                }
            }
            let delete = ui.button(icons::TRASH.to_string()).on_hover_text("Delete this behaviour (entities running it stop)");
            if delete.clicked() {
                self.delete_behaviour(&shown);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("⛶").on_hover_text("Show the whole behaviour").clicked() {
                    self.fit_pending = true;
                }
                ui.weak("Right-click to add a node; drag from a pin to wire it");
            });
        });
    }

    fn graph(&mut self, ui: &mut Ui) {
        if self.places.len() != self.shown.nodes.len() {
            self.lay_out();
        }
        if self.fit_pending && !self.places.is_empty() {
            let mut bounds = egui::Rect::NOTHING;
            for p in &self.places {
                bounds = bounds.union(egui::Rect::from_min_size(*p, vec2(200.0, 110.0)));
            }
            self.canvas.set_view_rect(bounds.expand(40.0));
            self.fit_pending = false;
        }
        let nodes = &self.shown.nodes;
        let index: HashMap<&str, usize> = nodes.iter().enumerate().map(|(i, n)| (n.path.as_str(), i)).collect();
        let mut canvas_nodes: Vec<CanvasNode> = nodes
            .iter()
            .enumerate()
            .map(|(i, n)| CanvasNode {
                movable: true,
                selected: self.selected.as_deref() == Some(n.path.as_str()),
                min_size: vec2(140.0, 0.0),
                ..CanvasNode::new(egui::Id::unique(("okami-behaviour-node", &self.shown_name, &n.path)), self.places[i], n.inputs(), n.outputs())
            })
            .collect();
        let exec_color = exec_color(ui.visuals());
        let mut wires = Vec::new();
        // Where to number a `then`'s wires (more than one: the order they run).
        let mut numbers: Vec<(usize, usize, usize)> = Vec::new();
        for (i, node) in nodes.iter().enumerate() {
            for (k, pin) in node.exec_outputs().iter().enumerate() {
                let targets = node.targets(pin);
                for (order, target) in targets.iter().enumerate() {
                    if let Some(&t) = index.get(target.as_str())
                        && nodes[t].exec_in()
                    {
                        let mut wire = CanvasWire::pins((i, k), (t, 0));
                        wire.stroke = Some(Stroke::new(2.2, exec_color));
                        wires.push(wire);
                        if targets.len() > 1 {
                            numbers.push((t, order + 1, i));
                        }
                    }
                }
            }
            let first_data_row = usize::from(node.exec_in());
            for (k, pin) in node.data_inputs().iter().enumerate() {
                let inline = || index.get(format!("{}.{pin}", node.path).as_str()).map(|&s| (s, 0));
                let source = match node.table.get(*pin) {
                    Some(toml::Value::Table(_)) => inline(),
                    // A variable read by name: its get node (made for it).
                    Some(toml::Value::String(s)) if self.shown.variables.iter().any(|(n, _)| n == s) => inline(),
                    Some(toml::Value::String(s)) if self.is_source(s) => {
                        let (name, out) = s.split_once('.').map_or((s.as_str(), None), |(n, o)| (n, Some(o)));
                        index.get(name).and_then(|&s| {
                            let outs = nodes[s].data_outputs();
                            let at = match out {
                                Some(out) => outs.iter().position(|o| *o == out)?,
                                None => 0,
                            };
                            Some((s, nodes[s].exec_outputs().len() + at))
                        })
                    }
                    _ => None,
                };
                if let Some((s, out)) = source {
                    wires.push(CanvasWire::pins((s, out), (i, first_data_row + k)));
                }
            }
        }
        let variables: Vec<String> = self.shown.variables.iter().map(|(n, _)| n.clone()).collect();
        let mut viewer = Viewer { nodes, variables: &variables, numbers: &numbers, actions: Vec::new() };
        let response = self.canvas.show(ui, &mut canvas_nodes, &wires, &mut viewer);
        let actions = std::mem::take(&mut viewer.actions);
        for (place, node) in self.places.iter_mut().zip(&canvas_nodes) {
            *place = node.pos;
        }
        match response.clicked {
            Some((n, _)) => self.selected = self.shown.nodes.get(n).map(|n| n.path.clone()),
            None if response.background_clicked => self.selected = None,
            None => {}
        }
        if let Some((from, to)) = response.wired {
            self.wire(from, to);
        }
        for action in actions {
            match action {
                Action::Add(op, at) => self.add_node(op, at),
                Action::Variable(var, set, at) => self.add_variable_node(&var, set, at),
                Action::NewVariable(at) => self.new_variable(at),
                Action::Delete(node) => {
                    if let Some(behaviour) = self.shown_name.clone() {
                        self.apply(BehaviourEdit::DeleteNode { behaviour, node });
                    }
                }
                Action::Unwire(node, pin) => self.unwire(&node, pin),
            }
        }
        self.report_moves(ui);
    }
}

/// What the graph asked for.
enum Action {
    Add(&'static OpInfo, Pos2),
    /// A variable's get (`false`) or set (`true`) node.
    Variable(String, bool, Pos2),
    /// A new variable and a node reading it.
    NewVariable(Pos2),
    Delete(String),
    Unwire(String, &'static str),
}

struct Viewer<'a> {
    nodes: &'a [Node],
    /// The behaviour's variables' names.
    variables: &'a [String],
    /// (node, its place in a `then`, the node whose `then` it is).
    numbers: &'a [(usize, usize, usize)],
    actions: Vec<Action>,
}

/// An event's colour, an action's, a value's.
/// A node's colour (the strip over it): events red, actions blue, values
/// green; a variable's nodes, getting or setting, purple.
fn tint(node: &Node) -> Color32 {
    match node.kind() {
        _ if node.is_variable() => Color32::from_rgb(160, 100, 200),
        NodeKind::Event => Color32::from_rgb(200, 80, 80),
        NodeKind::Action => Color32::from_rgb(80, 130, 210),
        NodeKind::Pure => Color32::from_rgb(90, 170, 110),
    }
}

/// A node's icon: what it does (send, play, stop, change state…), else
/// its kind's.
fn icon(node: &Node) -> char {
    match node.op.as_str() {
        _ if node.is_variable() => icons::SYMBOL_VARIABLE,
        "send" => icons::SEND,
        "play" => icons::PLAY,
        "stop" => icons::STOP,
        "fire" => icons::ARROW_SWAP,
        "set" => icons::EDIT,
        _ => match node.kind() {
            NodeKind::Event => icons::PULSE,
            NodeKind::Action => icons::SYMBOL_METHOD,
            NodeKind::Pure => icons::SYMBOL_CONSTANT,
        },
    }
}

impl CanvasViewer for Viewer<'_> {
    fn frame(&mut self, node: usize, state: NodeState, visuals: &egui::Visuals) -> NodeFrame {
        let mut frame = NodeFrame::standard(visuals, node_stroke(visuals, state.selected, state.hovered));
        if self.nodes[node].inline() {
            // A shade off the usual box, opaque: wires pass behind nodes
            // (`faint_bg_color` is see-through).
            frame.fill = frame.fill.lerp_to_gamma(visuals.text_color(), 0.03);
        }
        frame
    }

    fn header(&mut self, node: usize, ui: &mut Ui, words: &CanvasText) {
        let n = &self.nodes[node];
        let (title, subtitle, _) = n.title();
        let header = NodeHeader { icon: icon(n), title: &title, subtitle: &subtitle };
        let (rect, _) = ui.allocate_exact_size(header.size(ui.painter()), Sense::hover());
        header.draw(words, rect.min, ui.visuals().text_color(), ui.visuals().weak_text_color());
    }

    fn input(&mut self, node: usize, input: usize, wired: bool, ui: &mut Ui, _words: &CanvasText) -> PinLook {
        let n = &self.nodes[node];
        let weak = ui.visuals().weak_text_color();
        if n.exec_in() && input == 0 {
            ui.allocate_exact_size(vec2(10.0, ROW_HEIGHT), Sense::hover());
            return PinLook::filled(PinShape::Triangle, exec_color(ui.visuals())).with_tip("Runs when an exec wire reaches it");
        }
        let pin = n.data_inputs()[input - usize::from(n.exec_in())];
        let shown = match n.table.get(pin) {
            _ if wired => String::new(),
            Some(toml::Value::Table(_)) => String::new(),
            Some(value) => format!(" = {}", show(value)),
            None => " (self)".to_owned(),
        };
        ui.label(RichText::new(format!("{pin}{shown}")).size(12.0));
        let color = data_color(ui.visuals());
        if wired { PinLook::filled(PinShape::Circle, color) } else { PinLook::hollow(PinShape::Circle, weak) }
    }

    fn output(&mut self, node: usize, output: usize, _wired: bool, ui: &mut Ui, _words: &CanvasText) -> PinLook {
        let n = &self.nodes[node];
        let exec = n.exec_outputs();
        if output < exec.len() {
            ui.label(RichText::new(exec[output]).size(12.0));
            return PinLook::filled(PinShape::Triangle, exec_color(ui.visuals())).with_tip("Drag to an action: it runs next");
        }
        ui.label(RichText::new(n.data_outputs()[output - exec.len()]).size(12.0));
        PinLook::filled(PinShape::Circle, data_color(ui.visuals())).with_tip("Drag to a value input")
    }

    fn body(&mut self, node: usize, ui: &mut Ui, _words: &CanvasText) {
        let n = &self.nodes[node];
        // Those its title shows aren't listed again.
        let (_, _, shown) = n.title();
        for pin in n.text_pins().into_iter().filter(|p| !shown.contains(p)) {
            let value = n.table.get(pin).map(show).unwrap_or_default();
            ui.label(RichText::new(format!("{pin}: {value}")).size(12.0).weak());
        }
    }

    fn decorate(&mut self, node: usize, rect: egui::Rect, ui: &mut Ui, words: &CanvasText) {
        // Its kind's colour, a strip across its top.
        let strip = egui::Rect::from_min_size(rect.min + vec2(1.0, 1.0), vec2(rect.width() - 2.0, 3.0));
        ui.painter().rect_filled(strip, egui::CornerRadius { nw: 4, ne: 4, sw: 0, se: 0 }, tint(&self.nodes[node]));
        // A `then`'s order, over its right corner (one label per owner).
        let orders: Vec<String> = self
            .numbers
            .iter()
            .filter(|(t, ..)| *t == node)
            .map(|&(_, order, owner)| if self.numbers.iter().filter(|(t, ..)| *t == node).count() > 1 { format!("{order} · {}", self.nodes[owner].title().0) } else { order.to_string() })
            .collect();
        let font = egui::FontId::proportional(11.0);
        if !orders.is_empty() {
            words.text(rect.right_top() + vec2(-4.0, -8.0), egui::Align2::RIGHT_BOTTOM, orders.join(", "), font.clone(), ui.visuals().weak_text_color());
        }
        // Its comment, over its left corner (in full in Properties).
        if let Some(comment) = self.nodes[node].comment() {
            let line = comment.lines().next().unwrap_or_default();
            let short: String = if line.chars().count() > 48 || comment.lines().count() > 1 {
                format!("{}…", line.chars().take(47).collect::<String>())
            } else {
                line.to_owned()
            };
            let color = ui.visuals().text_color();
            words.text(rect.left_top() + vec2(4.0, -8.0), egui::Align2::LEFT_BOTTOM, format!("{} {short}", icons::COMMENT), font, color);
        }
    }

    fn has_graph_menu(&mut self) -> bool {
        true
    }

    fn graph_menu(&mut self, at: Pos2, ui: &mut Ui) {
        let mut groups: Vec<&str> = Vec::new();
        for op in catalogue::OPS {
            if !groups.contains(&op.group) {
                groups.push(op.group);
            }
        }
        for group in groups {
            if group == "Variables" {
                // Each variable's get and set nodes.
                ui.menu_button(group, |ui| {
                    if ui.button(format!("{} New variable", icons::ADD)).on_hover_text("A node reading a new variable (name it and give it a starting value in Properties)").clicked() {
                        self.actions.push(Action::NewVariable(at));
                        ui.close();
                    }
                    for var in self.variables {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(var).monospace());
                            if ui.button("Get").on_hover_text(format!("A node reading {var}")).clicked() {
                                self.actions.push(Action::Variable(var.clone(), false, at));
                                ui.close();
                            }
                            if ui.button("Set").on_hover_text(format!("An action setting {var}")).clicked() {
                                self.actions.push(Action::Variable(var.clone(), true, at));
                                ui.close();
                            }
                        });
                    }
                });
                continue;
            }
            ui.menu_button(group, |ui| {
                for op in catalogue::OPS.iter().filter(|o| o.group == group && o.op != "set_var") {
                    if ui.button(op.op).on_hover_text(op.doc).clicked() {
                        self.actions.push(Action::Add(op, at));
                        ui.close();
                    }
                }
            });
        }
    }

    fn has_node_menu(&mut self, _node: usize) -> bool {
        true
    }

    fn node_menu(&mut self, node: usize, _at: Pos2, ui: &mut Ui) {
        let n = &self.nodes[node];
        for pin in n.exec_outputs() {
            if !n.targets(pin).is_empty() && ui.button(format!("Unwire `{pin}`")).clicked() {
                self.actions.push(Action::Unwire(n.path.clone(), pin));
                ui.close();
            }
        }
        if ui.button(format!("{} Delete", icons::TRASH)).clicked() {
            self.actions.push(Action::Delete(n.path.clone()));
            ui.close();
        }
    }
}

// ---- the text ----------------------------------------------------------------------

/// `path`'s node with its inline ones after it, into `out`.
/// A variable read by name (`b = "place"`) is shown as a get node there,
/// as if written `b = { op = "get_var", var = "place" }`.
fn add_node(out: &mut Vec<Node>, path: String, table: &toml::Table, variables: &[&str]) {
    let op = table.get("op").and_then(|o| o.as_str()).unwrap_or("?").to_owned();
    let info = catalogue::op(&op);
    out.push(Node { path: path.clone(), op, info, table: table.clone() });
    if let Some(info) = info {
        for pin in info.inputs.iter().filter(|p| p.kind == PinKind::Data) {
            match table.get(pin.name) {
                Some(toml::Value::Table(inner)) => add_node(out, format!("{path}.{}", pin.name), inner, variables),
                Some(toml::Value::String(s)) if variables.contains(&s.as_str()) => {
                    let mut get = toml::Table::new();
                    get.insert("op".into(), "get_var".into());
                    get.insert("var".into(), s.clone().into());
                    add_node(out, format!("{path}.{}", pin.name), &get, variables);
                }
                _ => {}
            }
        }
    }
}

/// The table at `key` of `parent`, made (implicit, so it has no header of
/// its own) if there's none.
fn implicit<'a>(parent: &'a mut toml_edit::Table, key: &str) -> Option<&'a mut toml_edit::Table> {
    if parent.get(key).is_none() {
        let mut table = toml_edit::Table::new();
        table.set_implicit(true);
        parent.insert(key, toml_edit::Item::Table(table));
    }
    parent.get_mut(key)?.as_table_mut()
}

/// Node `path` of behaviour `behaviour`: a named one, or one inline in
/// another's pin (`check.if`).
fn node_mut<'a>(doc: &'a mut toml_edit::DocumentMut, behaviour: &str, path: &str) -> Option<&'a mut dyn toml_edit::TableLike> {
    let mut parts = path.split('.');
    let first = parts.next()?;
    let mut table = doc.get_mut("behaviours")?.get_mut(behaviour)?.get_mut("nodes")?.get_mut(first)?.as_table_like_mut()?;
    for pin in parts {
        // A variable read by name is shown as a get node: written out as
        // one to be edited.
        if let Some(toml_edit::Value::String(var)) = table.get(pin).and_then(|i| i.as_value()) {
            let var = var.value().clone();
            table.insert(pin, toml_edit::Item::Value(get_var(&var)));
        }
        table = table.get_mut(pin)?.as_table_like_mut()?;
    }
    Some(table)
}

/// `{ op = "get_var", var = "<var>" }`.
fn get_var(var: &str) -> toml_edit::Value {
    let mut table = toml_edit::InlineTable::new();
    table.insert("op", "get_var".into());
    table.insert("var", var.into());
    table.into()
}

/// The scene's `[[entity]]` tables.
fn entities_mut(doc: &mut toml_edit::DocumentMut) -> Vec<&mut toml_edit::Table> {
    match doc.get_mut("entity").and_then(|e| e.as_array_of_tables_mut()) {
        Some(list) => list.iter_mut().collect(),
        None => Vec::new(),
    }
}

/// Each behaviour an entity runs (an item of its `[entity.Behaviour]`'s
/// `run` list, or the table itself for one written alone), given to `keep`
/// to change; one it returns false for goes (the table alone: the whole
/// `Behaviour`).
fn each_run(entity: &mut toml_edit::Table, mut keep: impl FnMut(&mut dyn toml_edit::TableLike) -> bool) {
    let Some(behaviour) = entity.get_mut("Behaviour").and_then(|b| b.as_table_like_mut()) else { return };
    if let Some(list) = behaviour.get_mut("run").and_then(|r| r.as_array_mut()) {
        let mut kept = Vec::new();
        for item in list.iter_mut() {
            kept.push(item.as_inline_table_mut().is_none_or(|t| keep(t)));
        }
        // The first item's spacing (on its own line, or right after `[`) stays the first's.
        let first = list.get(0).and_then(|v| v.decor().prefix().cloned());
        let mut at = 0;
        list.retain(|_| {
            at += 1;
            kept[at - 1]
        });
        if let (Some(prefix), Some(item)) = (first, list.get_mut(0)) {
            item.decor_mut().set_prefix(prefix);
        }
        return;
    }
    if behaviour.get("graph").is_some() && !keep(behaviour) {
        entity.remove("Behaviour");
    }
}

/// What kind of constant a variable's value is: an entity's own value must
/// be of its variable's.
fn value_kind(value: &toml_edit::Value) -> String {
    match value {
        toml_edit::Value::Integer(_) | toml_edit::Value::Float(_) => "number".into(),
        toml_edit::Value::Array(items) => format!("{} numbers", items.len()),
        other => other.type_name().into(),
    }
}

/// Node `node`'s place, in the behaviour's `places` table (made if there's none).
fn set_place(behaviour: &mut dyn toml_edit::TableLike, node: &str, at: Pos2) {
    if behaviour.get("places").is_none() {
        behaviour.insert("places", toml_edit::Item::Table(toml_edit::Table::new()));
    }
    if let Some(places) = behaviour.get_mut("places").and_then(|p| p.as_table_like_mut()) {
        let xy: toml_edit::Array = [at.x.round() as i64, at.y.round() as i64].into_iter().collect();
        places.insert(node, toml_edit::value(xy));
    }
}

/// A value typed in a form: TOML if it reads as a constant, otherwise a name.
fn parse_value(text: &str) -> toml_edit::Value {
    match format!("v = {text}").parse::<toml_edit::DocumentMut>() {
        Ok(doc) => match doc.get("v").and_then(|v| v.as_value()) {
            Some(value) => {
                let mut value = value.clone();
                value.decor_mut().clear();
                value
            }
            None => text.into(),
        },
        Err(_) => text.into(),
    }
}

/// A data pin's default (a node's input with nothing in it).
fn default_value(pin: &str) -> toml_edit::Value {
    match pin {
        "to" => "self".into(),
        "if" => true.into(),
        _ => 0.into(),
    }
}

/// A `then`'s value: one name, or a list.
fn names_value(names: &[String]) -> toml_edit::Value {
    match names {
        [one] => one.as_str().into(),
        many => many.iter().map(String::as_str).collect::<toml_edit::Array>().into(),
    }
}

fn to_edit(value: &toml::Value) -> toml_edit::Value {
    match value {
        toml::Value::String(s) => s.as_str().into(),
        toml::Value::Integer(i) => (*i).into(),
        toml::Value::Float(f) => (*f).into(),
        toml::Value::Boolean(b) => (*b).into(),
        toml::Value::Array(list) => list.iter().map(to_edit).collect::<toml_edit::Array>().into(),
        toml::Value::Table(t) => {
            let mut inline = toml_edit::InlineTable::new();
            for (k, v) in t {
                inline.insert(k, to_edit(v));
            }
            inline.into()
        }
        toml::Value::Datetime(d) => d.to_string().as_str().into(),
    }
}

/// Every reference to node `name` in the behaviour's nodes rewritten by
/// `map` (`None`: the reference goes: a `then` loses it, a pin gets its
/// default).
fn rewrite_references(nodes: &mut dyn toml_edit::TableLike, name: &str, map: &dyn Fn(&str) -> Option<String>) {
    fn visit(table: &mut dyn toml_edit::TableLike, name: &str, map: &dyn Fn(&str) -> Option<String>) {
        let keys: Vec<String> = table.iter().map(|(k, _)| k.to_owned()).collect();
        for key in keys {
            if key == "op" {
                continue;
            }
            let Some(item) = table.get_mut(&key) else { continue };
            if let Some(inner) = item.as_table_like_mut() {
                visit(inner, name, map);
                continue;
            }
            let Some(value) = item.as_value_mut() else { continue };
            let exec = key == "then" || key == "else";
            match value {
                toml_edit::Value::String(s) => {
                    let s = s.value().clone();
                    let refers = s == name || s.strip_prefix(name).is_some_and(|r| r.starts_with('.'));
                    if !refers {
                        continue;
                    }
                    match map(&s) {
                        Some(to) => *value = to.as_str().into(),
                        None if exec => {
                            table.remove(&key);
                        }
                        None => *value = default_value(&key),
                    }
                }
                toml_edit::Value::Array(list) if exec => {
                    let kept: Vec<String> =
                        list.iter().filter_map(|v| v.as_str()).filter_map(|s| if s == name { map(s) } else { Some(s.to_owned()) }).collect();
                    if kept.is_empty() {
                        table.remove(&key);
                    } else {
                        *value = names_value(&kept);
                    }
                }
                _ => {}
            }
        }
    }
    let keys: Vec<String> = nodes.iter().map(|(k, _)| k.to_owned()).collect();
    for key in keys {
        if let Some(node) = nodes.get_mut(&key).and_then(|n| n.as_table_like_mut()) {
            visit(node, name, map);
        }
    }
}

fn rename_node(doc: &mut toml_edit::DocumentMut, behaviour: &str, node: &str, to: &str) -> Option<()> {
    let b = doc.get_mut("behaviours")?.get_mut(behaviour)?.as_table_like_mut()?;
    let nodes = b.get_mut("nodes")?.as_table_like_mut()?;
    let item = nodes.remove(node)?;
    nodes.insert(to, item);
    rewrite_references(nodes, node, &|s| Some(format!("{to}{}", &s[node.len()..])));
    if let Some(places) = b.get_mut("places").and_then(|p| p.as_table_like_mut()) {
        let moved: Vec<(String, toml_edit::Item)> = places
            .iter()
            .filter(|(k, _)| *k == node || k.strip_prefix(node).is_some_and(|r| r.starts_with('.')))
            .map(|(k, v)| (k.to_owned(), v.clone()))
            .collect();
        for (k, v) in moved {
            places.remove(&k);
            places.insert(&format!("{to}{}", &k[node.len()..]), v);
        }
    }
    Some(())
}

/// The variables a behaviour's nodes name (`get_var`/`set_var`'s `var`),
/// inline ones too, in the order met.
fn named_variables(nodes: &toml::Table) -> Vec<String> {
    fn visit(value: &toml::Value, out: &mut Vec<String>) {
        match value {
            toml::Value::Table(t) => {
                if matches!(t.get("op").and_then(|o| o.as_str()), Some("get_var" | "set_var"))
                    && let Some(var) = t.get("var").and_then(|v| v.as_str())
                    && !out.iter().any(|o| o == var)
                {
                    out.push(var.to_owned());
                }
                t.values().for_each(|v| visit(v, out));
            }
            toml::Value::Array(list) => list.iter().for_each(|v| visit(v, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    nodes.values().for_each(|v| visit(v, &mut out));
    out
}

/// Every string in a behaviour's nodes (what might name a variable: a
/// node's `var`, or a value pin reading one by name).
fn strings_in(item: &toml_edit::Item, out: &mut Vec<String>) {
    fn value(v: &toml_edit::Value, out: &mut Vec<String>) {
        match v {
            toml_edit::Value::String(s) => out.push(s.value().clone()),
            toml_edit::Value::Array(list) => list.iter().for_each(|v| value(v, out)),
            toml_edit::Value::InlineTable(t) => t.iter().for_each(|(_, v)| value(v, out)),
            _ => {}
        }
    }
    match item {
        toml_edit::Item::Value(v) => value(v, out),
        toml_edit::Item::Table(t) => t.iter().for_each(|(_, i)| strings_in(i, out)),
        toml_edit::Item::ArrayOfTables(a) => a.iter().for_each(|t| t.iter().for_each(|(_, i)| strings_in(i, out))),
        toml_edit::Item::None => {}
    }
}

/// A variable is its nodes: one no node names any more leaves the file,
/// and entities' own values of it with it.
fn prune_variables(doc: &mut toml_edit::DocumentMut, behaviour: &str) -> Option<()> {
    let b = doc.get_mut("behaviours")?.get_mut(behaviour)?.as_table_like_mut()?;
    let mut named = Vec::new();
    if let Some(nodes) = b.get("nodes") {
        strings_in(nodes, &mut named);
    }
    let gone: Vec<String> = b
        .get("variables")
        .and_then(|v| v.as_table_like())
        .map(|v| v.iter().map(|(k, _)| k.to_owned()).filter(|k| !named.contains(k)).collect())
        .unwrap_or_default();
    if gone.is_empty() {
        return Some(());
    }
    if let Some(variables) = b.get_mut("variables").and_then(|v| v.as_table_like_mut()) {
        for name in &gone {
            variables.remove(name);
        }
    }
    for entity in entities_mut(doc) {
        each_run(entity, |run| {
            if run.get("graph").and_then(|g| g.as_str()) == Some(behaviour) {
                for name in &gone {
                    if run.remove(name).is_some() {
                        run.fmt();
                    }
                }
            }
            true
        });
    }
    Some(())
}

/// Variable `from` renamed `to`: its starting value, every node naming it
/// (a `var`, or a value pin reading it), entities' own values of it.
fn rename_variable(doc: &mut toml_edit::DocumentMut, behaviour: &str, from: &str, to: &str) -> Option<()> {
    /// In a node's table (and those inline in it): `var`, and value pins
    /// naming it (not names of other things: an animation called the same).
    fn node(table: &mut dyn toml_edit::TableLike, from: &str, to: &str) {
        let info = table.get("op").and_then(|o| o.as_str()).and_then(catalogue::op);
        let keys: Vec<String> = table.iter().map(|(k, _)| k.to_owned()).collect();
        for key in keys {
            let data = key == "var" || info.is_some_and(|i| i.inputs.iter().any(|p| p.name == key && p.kind == PinKind::Data));
            let Some(item) = table.get_mut(&key) else { continue };
            if let Some(inner) = item.as_table_like_mut() {
                node(inner, from, to);
            } else if data
                && let Some(value) = item.as_value_mut()
                && value.as_str() == Some(from)
            {
                *value = to.into();
            }
        }
    }
    let b = doc.get_mut("behaviours")?.get_mut(behaviour)?.as_table_like_mut()?;
    if let Some(variables) = b.get_mut("variables").and_then(|v| v.as_table_like_mut())
        && let Some(start) = variables.remove(from)
    {
        variables.insert(to, start);
    }
    if let Some(nodes) = b.get_mut("nodes").and_then(|n| n.as_table_like_mut()) {
        let names: Vec<String> = nodes.iter().map(|(k, _)| k.to_owned()).collect();
        for name in names {
            if let Some(table) = nodes.get_mut(&name).and_then(|t| t.as_table_like_mut()) {
                node(table, from, to);
            }
        }
    }
    for entity in entities_mut(doc) {
        each_run(entity, |run| {
            if run.get("graph").and_then(|g| g.as_str()) == Some(behaviour)
                && let Some(value) = run.remove(from)
            {
                run.insert(to, value);
                run.fmt();
            }
            true
        });
    }
    Some(())
}

fn delete_node(doc: &mut toml_edit::DocumentMut, behaviour: &str, node: &str) -> Option<()> {
    match node.rsplit_once('.') {
        // Inline: its owner's pin back to its default (or left out).
        Some((owner, pin)) => {
            let optional = matches!(pin, "of" | "value");
            let table = node_mut(doc, behaviour, owner)?;
            let op = table.get("op").and_then(|o| o.as_str()).unwrap_or("").to_owned();
            if optional && catalogue::op(&op).is_some_and(|i| i.inputs.iter().any(|p| p.name == pin && p.optional)) {
                table.remove(pin);
            } else {
                table.insert(pin, toml_edit::Item::Value(default_value(pin)));
            }
        }
        None => {
            let b = doc.get_mut("behaviours")?.get_mut(behaviour)?.as_table_like_mut()?;
            let nodes = b.get_mut("nodes")?.as_table_like_mut()?;
            nodes.remove(node)?;
            rewrite_references(nodes, node, &|_| None);
            if let Some(places) = b.get_mut("places").and_then(|p| p.as_table_like_mut()) {
                let gone: Vec<String> = places
                    .iter()
                    .map(|(k, _)| k.to_owned())
                    .filter(|k| k == node || k.strip_prefix(node).is_some_and(|r| r.starts_with('.')))
                    .collect();
                for k in gone {
                    places.remove(&k);
                }
            }
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCENE: &str = r#"# A door.
[[entity]]
name = "door"
[entity.Behaviour]
graph = "door"

[behaviours.door]
# Opens when asked.

[behaviours.door.variables]
open = false

[behaviours.door.nodes]
asked = { op = "on", signal = "open", then = "check" }
check = { op = "branch", if = { op = "not", x = "open" }, then = ["mark", "reply"] }
mark  = { op = "set_var", var = "open", value = true }
reply = { op = "send", signal = "opened", to = "asked.from" }
"#;

    fn app() -> BehavioursApp {
        let mut app = BehavioursApp::new();
        app.receive(&serde_json::json!({ "type": "scene", "file": "main.scene.toml", "text": SCENE }).to_string());
        app.take_outgoing();
        app
    }

    /// The text the app asked to write (the last).
    fn written(app: &mut BehavioursApp) -> String {
        let out = app.take_outgoing();
        let text = out.iter().rev().find_map(|m| {
            let v: serde_json::Value = serde_json::from_str(m).ok()?;
            (v["type"] == "text").then(|| v["text"].as_str().unwrap().to_owned())
        });
        let text = text.unwrap_or_else(|| panic!("a text request: {out:?}"));
        // As the extension does: the scene again, with it written.
        app.receive(&serde_json::json!({ "type": "scene", "file": "main.scene.toml", "text": text }).to_string());
        app.take_outgoing();
        text
    }

    fn node_index(app: &BehavioursApp, path: &str) -> usize {
        app.shown.nodes.iter().position(|n| n.path == path).unwrap()
    }

    #[test]
    fn reads_nodes_inline_ones_and_lays_them_out() {
        let app = app();
        let paths: Vec<&str> = app.shown.nodes.iter().map(|n| n.path.as_str()).collect();
        // `x = "open"` reads a variable: a get node of its own.
        assert_eq!(paths, ["asked", "check", "check.if", "check.if.x", "mark", "reply"]);
        assert!(app.shown.error.is_none(), "{:?}", app.shown.error);
        // Events left, each action a column right of what runs it; inline left of its owner.
        let x = |p: &str| app.places[node_index(&app, p)].x;
        assert!(x("asked") < x("check") && x("check") < x("mark") && x("mark") == x("reply"));
        assert!(x("check.if") < x("check"));
        assert!(x("check.if.x") < x("check.if"));
    }

    #[test]
    fn fan_outs_go_down_in_order_chains_are_level_and_values_sit_below() {
        let text = r#"
[behaviours.ball.nodes]
beat  = { op = "on", signal = "beat", then = ["start", "end"] }
mine  = { op = "equals", a = "beat.value", b = 3 }
end   = { op = "branch", if = "mine", then = "halt" }
start = { op = "branch", if = { op = "equals", a = "beat.value", b = 0 }, then = "play" }
play  = { op = "play", animation = "spin" }
halt  = { op = "stop", animation = "spin" }
"#;
        let mut app = BehavioursApp::new();
        app.receive(&serde_json::json!({ "type": "scene", "file": "main.scene.toml", "text": text }).to_string());
        let at = |p: &str| app.places[node_index(&app, p)];
        // The first wire's row above the second's, whatever the file's order.
        assert!(at("start").y < at("end").y);
        // A chain along one row.
        assert_eq!(at("play").y, at("start").y);
        assert_eq!(at("halt").y, at("end").y);
        // Value nodes left of their action, below the exec wire coming in.
        assert!(at("start.if").x < at("start").x && at("start.if").y >= at("start").y + INLINE_DROP);
        // A named one too, by the action reading it, not under the event.
        assert!(at("mine").x < at("end").x && at("mine").x > at("beat").x);
        assert!(at("mine").y >= at("end").y + INLINE_DROP);
    }

    /// Variables are their nodes: made with one, renamed everywhere, gone
    /// with the last; no list of them besides.
    #[test]
    fn a_variable_is_its_nodes() {
        let mut app = app();
        // New: a variable starting at 0 and a node reading it, one change.
        app.new_variable(pos2(0.0, 0.0));
        let text = written(&mut app);
        assert!(text.contains("var = 0.0"), "{text}");
        assert!(text.contains(r#"op = "get_var", var = "var""#), "{text}");
        app.receive(&serde_json::json!({ "type": "scene", "file": "main.scene.toml", "text": text }).to_string());
        let item = app.item().unwrap();
        assert_eq!(item.variable.as_ref().map(|v| (v.name.as_str(), v.value.as_str())), Some(("var", "0.0")));
        assert_eq!(item.title, "var");

        // Renamed: its starting value, every node of it, an entity's own value;
        // not an animation that happens to share the name.
        let text = text.replace("graph = \"door\"", "run = [{ graph = \"door\", open = true }]");
        let text = text.replace("reply = {", "spin = { op = \"play\", animation = \"open\" }\nreply = {");
        app.receive(&serde_json::json!({ "type": "scene", "file": "main.scene.toml", "text": text }).to_string());
        app.apply(BehaviourEdit::RenameVariable { behaviour: "door".into(), from: "open".into(), to: "shut".into() });
        let renamed = written(&mut app);
        assert!(renamed.contains("shut = false") && !renamed.contains("open = false"), "{renamed}");
        assert!(renamed.contains(r#"x = "shut""#) && renamed.contains(r#"var = "shut""#), "{renamed}");
        assert!(renamed.contains("shut = true"), "the entity's own value: {renamed}");
        assert!(renamed.contains(r#"animation = "open""#), "{renamed}");

        // The last node of `var` deleted: the variable goes with it.
        app.receive(&serde_json::json!({ "type": "scene", "file": "main.scene.toml", "text": renamed }).to_string());
        app.apply(BehaviourEdit::DeleteNode { behaviour: "door".into(), node: "get_var".into() });
        let pruned = written(&mut app);
        assert!(!pruned.contains("var = 0.0"), "{pruned}");
        assert!(pruned.contains("shut = false"), "one still named stays: {pruned}");
    }

    /// A variable no `[variables]` lists, only its nodes: listed, no value yet.
    #[test]
    fn a_variable_named_only_by_its_nodes_is_listed() {
        let text = "[behaviours.b.nodes]\nt = { op = \"on_tick\", then = \"s\" }\ns = { op = \"set_var\", var = \"n\", value = 1 }\n";
        let mut app = BehavioursApp::new();
        app.receive(&serde_json::json!({ "type": "scene", "file": "main.scene.toml", "text": text }).to_string());
        assert!(app.shown.error.is_none(), "{:?}", app.shown.error);
        assert_eq!(app.shown.variables, [("n".to_owned(), String::new())]);
    }

    /// Nodes are titled by what they do, not a name; a comment is theirs.
    #[test]
    fn nodes_are_titled_by_what_they_do_and_take_comments() {
        let mut app = app();
        let title = |app: &BehavioursApp, p: &str| app.shown.nodes[node_index(app, p)].title().0;
        assert_eq!(title(&app, "asked"), "open", "the signal it gets");
        assert_eq!(title(&app, "mark"), "open", "the variable it sets");
        assert_eq!(title(&app, "reply"), "opened", "the signal it sends");
        assert_eq!(title(&app, "check"), "branch");
        app.apply(BehaviourEdit::SetComment { behaviour: "door".into(), node: "check".into(), text: "only once".into() });
        let text = written(&mut app);
        assert!(text.contains(r#"comment = "only once""#), "{text}");
        app.receive(&serde_json::json!({ "type": "scene", "file": "main.scene.toml", "text": text }).to_string());
        assert!(app.shown.error.is_none(), "the reader allows it: {:?}", app.shown.error);
        assert_eq!(app.shown.nodes[node_index(&app, "check")].comment(), Some("only once"));
    }

    #[test]
    fn moving_one_node_leaves_the_others_where_they_were() {
        let mut app = app();
        let before = app.places.clone();
        // mark sits above reply in their column; dragged away, reply mustn't move up.
        let mark = node_index(&app, "mark");
        app.places[mark] += vec2(40.0, 300.0);
        app.save_moves();
        let text = written(&mut app);
        assert!(text.contains("[behaviours.door.places]"), "{text}");
        for (i, n) in app.shown.nodes.iter().enumerate() {
            let want = if i == mark { before[i] + vec2(40.0, 300.0) } else { before[i] };
            assert!(app.places[i].distance(want) < 1.0, "{} at {:?}, was {:?}", n.path, app.places[i], want);
        }
        // Nothing moved since: nothing written.
        app.save_moves();
        assert!(app.take_outgoing().is_empty());
    }

    #[test]
    fn wiring_adds_to_then_and_names_an_inline_node_first() {
        let mut app = app();
        // asked's `then` (output 0) → reply's exec input (input 0): appended.
        let pin = |node, pin, output| PinRef { node, pin, output };
        app.wire(pin(node_index(&app, "asked"), 0, true), pin(node_index(&app, "reply"), 0, false));
        let text = written(&mut app);
        assert!(text.contains(r#"asked = { op = "on", signal = "open", then = ["check", "reply"] }"#), "{text}");
        assert!(text.starts_with("# A door."), "comments kept");

        // The inline `not`'s value → reply's `value` (input 2: exec, `to`, `value`): hoisted.
        let not = node_index(&app, "check.if");
        let reply = node_index(&app, "reply");
        app.wire(pin(not, 0, true), pin(reply, 2, false));
        let text = written(&mut app);
        assert!(text.contains(r#"if = "check_if""#), "{text}");
        assert!(text.contains(r#"check_if = { op = "not", x = "open" }"#), "{text}");
        assert!(text.contains(r#"value = "check_if""#), "{text}");
        assert!(text.contains("[behaviours.door.places]"), "{text}");
        // It reads.
        let table: toml::Table = text.parse().unwrap();
        Graph::read(table["behaviours"]["door"].as_table().unwrap()).unwrap();
    }

    /// A variable read by name is a get node, wired in; written out as one
    /// when it's wired elsewhere or edited; get and set nodes are added
    /// for a variable.
    #[test]
    fn variables_are_nodes() {
        let mut app = app();
        let get = node_index(&app, "check.if.x");
        assert_eq!(app.shown.nodes[get].op, "get_var");
        let item = |app: &mut BehavioursApp, node: &str| {
            app.selected = Some(node.into());
            app.item().unwrap()
        };
        let not = item(&mut app, "check.if");
        assert_eq!(not.pins[0].wired.as_deref(), Some("check.if.x"), "the `not`'s x is wired from it");

        // Its var edited in Properties: the read written as a get node.
        app.apply(BehaviourEdit::SetPin { behaviour: "door".into(), node: "check.if.x".into(), pin: "var".into(), value: "open".into() });
        let text = written(&mut app);
        assert!(text.contains(r#"x = { op = "get_var", var = "open" }"#), "{text}");
        assert_eq!(app.shown.nodes[node_index(&app, "check.if.x")].op, "get_var");

        // Wired to reply's value: named, as a get node.
        let pin = |node, pin, output| PinRef { node, pin, output };
        let (get, reply) = (node_index(&app, "check.if.x"), node_index(&app, "reply"));
        app.wire(pin(get, 0, true), pin(reply, 2, false));
        let text = written(&mut app);
        assert!(text.contains(r#"check_if_x = { op = "get_var", var = "open" }"#), "{text}");
        assert!(text.contains(r#"value = "check_if_x""#), "{text}");

        // Get and set nodes added for it, named after it.
        app.add_variable_node("open", false, pos2(0.0, 0.0));
        let text = written(&mut app);
        assert!(text.contains(r#"get_open = { op = "get_var", var = "open" }"#), "{text}");
        app.add_variable_node("open", true, pos2(0.0, 0.0));
        let text = written(&mut app);
        assert!(text.contains(r#"set_open = { op = "set_var", var = "open", value = 0 }"#), "{text}");
        let table: toml::Table = text.parse().unwrap();
        Graph::read(table["behaviours"]["door"].as_table().unwrap()).unwrap();
    }

    #[test]
    fn adding_renaming_and_deleting_nodes() {
        let mut app = app();
        app.add_node(catalogue::op("play").unwrap(), pos2(10.0, 20.0));
        let text = written(&mut app);
        assert!(text.contains(r#"play = { op = "play", animation = "animation" }"#), "{text}");
        assert!(text.contains("play = [10, 20]"), "{text}");

        app.apply(BehaviourEdit::RenameNode { behaviour: "door".into(), node: "asked".into(), to: "knock".into() });
        let text = written(&mut app);
        assert!(text.contains(r#"knock = { op = "on""#) && text.contains(r#"to = "knock.from""#), "{text}");

        app.apply(BehaviourEdit::DeleteNode { behaviour: "door".into(), node: "mark".into() });
        let text = written(&mut app);
        assert!(!text.contains("mark ="), "{text}");
        assert!(text.contains(r#"then = "reply""#), "the `then` loses it: {text}");

        app.apply(BehaviourEdit::DeleteNode { behaviour: "door".into(), node: "check.if".into() });
        let text = written(&mut app);
        assert!(text.contains("if = true"), "an inline one: its pin back to a default: {text}");
    }

    #[test]
    fn pins_are_set_from_the_form() {
        let mut app = app();
        let set = |app: &mut BehavioursApp, node: &str, pin: &str, value: &str| {
            app.apply(BehaviourEdit::SetPin { behaviour: "door".into(), node: node.into(), pin: pin.into(), value: value.into() });
            written(app)
        };
        assert!(set(&mut app, "reply", "value", "[0, 1, 0]").contains("value = [0, 1, 0]"));
        assert!(set(&mut app, "reply", "to", "parent").contains(r#"to = "parent""#));
        assert!(set(&mut app, "reply", "signal", "done").contains(r#"signal = "done""#));
        // An optional pin emptied is left out.
        let text = set(&mut app, "reply", "value", "");
        assert!(!text.contains("reply = { op = \"send\", signal = \"opened\", to = \"asked.from\", value"), "{text}");
    }

    #[test]
    fn behaviours_are_added_renamed_and_deleted_with_their_entities() {
        let mut app = app();
        app.rename_behaviour("door", "gate");
        let text = written(&mut app);
        assert!(text.contains("[behaviours.gate.nodes]") && text.contains(r#"graph = "gate""#), "{text}");
        app.delete_behaviour("gate");
        let text = written(&mut app);
        assert!(!text.contains("behaviours.gate") && !text.contains("[entity.Behaviour]"), "{text}");
        app.add_behaviour();
        let text = written(&mut app);
        assert!(text.contains("[behaviours.behaviour.nodes]"), "{text}");
    }

    /// Entities running several behaviours (a `run` list) follow too, and
    /// their own values of a variable go with it.
    #[test]
    fn run_lists_follow_renames_deletes_and_variables() {
        let mut app = BehavioursApp::new();
        let text = SCENE.replace(
            "[entity.Behaviour]\ngraph = \"door\"",
            "[entity.Behaviour]\nrun = [{ graph = \"door\", open = true }, { graph = \"lamp\" }]",
        ) + "\n[behaviours.lamp.nodes]\n";
        app.receive(&serde_json::json!({ "type": "scene", "file": "main.scene.toml", "text": text }).to_string());
        app.take_outgoing();
        app.rename_behaviour("door", "gate");
        let text = written(&mut app);
        assert!(text.contains(r#"run = [{ graph = "gate", open = true }, { graph = "lamp" }]"#), "{text}");
        // Its default becomes a number: the entity's `true` no longer fits, and goes.
        app.set_variable("open", Some("0"));
        let text = written(&mut app);
        assert!(text.contains(r#"run = [{ graph = "gate" }, { graph = "lamp" }]"#), "{text}");
        app.delete_behaviour("gate");
        let text = written(&mut app);
        assert!(text.contains(r#"run = [{ graph = "lamp" }]"#), "{text}");
    }

    #[test]
    fn the_selection_goes_to_properties() {
        let mut app = app();
        app.selected = Some("reply".into());
        app.send_select();
        let out = app.take_outgoing();
        let v: serde_json::Value = serde_json::from_str(&out[0]).unwrap();
        assert_eq!(v["type"], "select");
        assert_eq!(v["item"]["op"], "send");
        let pins = v["item"]["pins"].as_array().unwrap();
        let to = pins.iter().find(|p| p["name"] == "to").unwrap();
        assert_eq!(to["wired"], "asked.from");
        assert_eq!(v["item"]["variables"], serde_json::json!(["open"]));
        assert_eq!(v["item"]["entities"], serde_json::json!(["door"]));
    }

    #[test]
    fn show_picks_a_behaviour_and_the_scenes_machines_reach_the_form() {
        let mut app = BehavioursApp::new();
        let text = format!("{SCENE}\n[behaviours.lamp.nodes]\ngo = {{ op = \"on_tick\" }}\n[[machine]]\nname = \"show\"\n");
        app.receive(&serde_json::json!({ "type": "scene", "file": "main.scene.toml", "text": text }).to_string());
        assert_eq!(app.shown_name.as_deref(), Some("door"));
        app.receive(&serde_json::json!({ "type": "show", "name": "lamp" }).to_string());
        assert_eq!(app.shown_name.as_deref(), Some("lamp"));
        assert_eq!(app.scene.machines, ["show"]);
        app.receive(&serde_json::json!({ "type": "show", "name": "nothing" }).to_string());
        assert_eq!(app.shown_name.as_deref(), Some("lamp"));
    }
}

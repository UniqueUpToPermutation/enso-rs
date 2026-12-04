//! [`MaterialGraphView`]: a material's (or a material function's) graph,
//! drawn with egui-snarl from an [`InspectedGraph`]
//! (`enso_protocol::material`). Read-only for now: it's snarl so that it can
//! become the material editor (moving nodes already works; wiring will).
//!
//! It looks like the workstream viewer ([`GraphView`](crate::GraphView)):
//! the same node frames, sizes and sharp text ([`crate::canvas`]). What it
//! adds is about values:
//!
//! - **Every pin shows its type**: an icon (dots for `f32`..`vec4`, a
//!   toggle for `bool`, a picture for `texture`, a struct for a light, a
//!   list for `lights`), and the pin and its wires in the type's colour.
//! - **Everything a value comes from is a node**, so every input is a wire:
//!   a constant gets a **constant node** of its own (a colour swatch for a
//!   `vec3`/`vec4`), a parameter one node however many inputs read it (its
//!   default shown: a swatch, or **the texture itself**), and a stage input
//!   (`uv`, `time`) one node too. A swizzle (`.rgb`) is written on the
//!   input it feeds.
//! - **A node has as many outputs as it has** (a function's each).
//! - An input left to a function's default has no wire; its default is
//!   written beside it.
//! - The title bar is coloured by the stage the node runs in; a node with
//!   an error is outlined in red, and so is the input the error names.
//! - A function's node and a `for_each` have an open button: the app
//!   shows that graph next ([`GraphEvent::Open`]).

use std::collections::HashMap;

use egui::{
    Align2, Color32, CornerRadius, FontId, Frame, Margin, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2,
    emath::TSTransform, pos2, vec2,
};
use egui_snarl::{
    InPin, InPinId, NodeId, OutPin, OutPinId, Snarl,
    ui::{PinInfo, PinShape, SnarlStyle, SnarlViewer, SnarlWidget},
};
use enso_protocol::material::{InspectedGraph, InspectedValue, InspectionError, PortSource};

use crate::{
    canvas::{CanvasText, NODE_ROUNDING, PIN_LABEL_SIZE, SUBTITLE_SIZE, TITLE_SIZE, square},
    icons,
};

/// What a parameter node shows: a material's parameter, a function's
/// input, or in a compiled stage a slot.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParamInfo {
    /// What sources name it (`tint`, `s0`, `texture0`).
    pub name: String,
    pub ty: String,
    /// Under the title (`parameter`, `per instance`, `← tint`).
    pub note: String,
    /// Its default (or this material's value), when it's a value.
    pub value: Option<InspectedValue>,
    /// Its texture, a path in the content folder, when it's a texture.
    pub texture: Option<String>,
}

/// What the view needs besides the graph.
#[derive(Default)]
pub struct GraphContext<'a> {
    /// The parameters (or inputs, or slots) the graph's sources name.
    pub parameters: &'a [ParamInfo],
    /// Problems naming this graph's nodes (`output` for its outputs).
    pub errors: &'a [InspectionError],
    /// A node to outline (an error's, clicked in a list).
    pub marked: Option<&'a str>,
}

/// Where textures come from: the app reads them (a webview through its
/// extension) and decodes them.
pub trait Textures {
    /// `path`'s texture and its size in pixels, once there; asking starts
    /// the reading.
    fn texture(&mut self, path: &str) -> Option<(egui::TextureId, Vec2)>;
}

/// No textures (tests, or before any are read).
pub struct NoTextures;

impl Textures for NoTextures {
    fn texture(&mut self, _path: &str) -> Option<(egui::TextureId, Vec2)> {
        None
    }
}

/// What the user asked for in the last [`MaterialGraphView::show`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphEvent {
    /// Open node `node`: its function's graph, or its body.
    Open { node: String },
}

// ---- the nodes the view draws (pure: built and laid out without egui) -------------

/// One pin.
#[derive(Debug, Clone, Default, PartialEq)]
struct PinView {
    name: String,
    /// `"vec3"`; empty when unknown.
    ty: String,
    /// Written after the name, dimmed: a swizzle (`.rgb`), or the default
    /// of an input left out.
    note: String,
    /// The hover text.
    tip: String,
    /// An error about this input.
    error: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    /// An op or a function call (the node id in the graph).
    Op {
        id: String,
        openable: bool,
        doc: String,
    },
    Constant {
        value: InspectedValue,
    },
    Parameter(ParamInfo),
    /// A stage input, a body's `item`/`acc`, a node around a body.
    Input,
    /// The graph's outputs.
    Outputs,
}

/// A node of the view.
#[derive(Debug, Clone, PartialEq)]
pub struct ViewNode {
    /// Stable across updates of the same graph: positions are kept by it.
    key: String,
    title: String,
    subtitle: String,
    kind: Kind,
    inputs: Vec<PinView>,
    outputs: Vec<PinView>,
    stages: Vec<String>,
    errors: Vec<String>,
    marked: bool,
    /// From the file's `[layout]`.
    position: Option<Pos2>,
}

/// A wire: (node, output) → (node, input), by index.
type Wire = ((usize, usize), (usize, usize));

/// The swizzle or field path after a source, as written (`.rgb`).
fn path_note(path: &[String]) -> String {
    path.iter().map(|p| format!(".{p}")).collect()
}

/// A value as written: `0.5`, `[1.0, 0.5, 0.0]`, `true`.
fn value_text(value: &InspectedValue) -> String {
    let number = |v: f32| {
        let text = format!("{v:.3}");
        let text = text.trim_end_matches('0');
        if text.ends_with('.') { format!("{text}0") } else { text.to_owned() }
    };
    match (value.ty.as_str(), value.values.as_slice()) {
        ("bool", [v]) => (if *v != 0.0 { "true" } else { "false" }).to_owned(),
        (_, [v]) => number(*v),
        (_, values) => format!("[{}]", values.iter().map(|v| number(*v)).collect::<Vec<_>>().join(", ")),
    }
}

/// A `vec3`/`vec4` as a colour (its numbers linear, clamped).
fn swatch(value: &InspectedValue) -> Option<Color32> {
    match value.values.as_slice() {
        [r, g, b] | [r, g, b, _] if value.ty == "vec3" || value.ty == "vec4" => {
            let c = |v: f32| v.clamp(0.0, 1.0);
            Some(egui::Rgba::from_rgb(c(*r), c(*g), c(*b)).into())
        }
        _ => None,
    }
}

/// The view's nodes and wires for `graph`.
fn build(graph: &InspectedGraph, cx: &GraphContext<'_>) -> (Vec<ViewNode>, Vec<Wire>) {
    let mut nodes: Vec<ViewNode> = Vec::new();
    let mut wires: Vec<Wire> = Vec::new();
    let errors_of =
        |id: &str| -> Vec<&InspectionError> { cx.errors.iter().filter(|e| e.node.as_deref() == Some(id)).collect() };
    let pins = |id: &str, ports: &[enso_protocol::material::InspectedPort]| -> Vec<PinView> {
        ports
            .iter()
            .map(|p| {
                let note = match &p.from {
                    None => p.source.clone(),
                    Some(
                        PortSource::Node { path, .. }
                        | PortSource::Parameter { path, .. }
                        | PortSource::Stage { path, .. }
                        | PortSource::Outer { path, .. },
                    ) => path_note(path),
                    Some(PortSource::Constant { .. }) => String::new(),
                };
                let ty = if p.ty.is_empty() { "?".to_owned() } else { p.ty.clone() };
                PinView {
                    name: p.name.clone(),
                    ty: p.ty.clone(),
                    note,
                    tip: format!("{}: {ty}\n← {}", p.name, p.source),
                    error: errors_of(id)
                        .into_iter()
                        .find(|e| e.input.as_deref() == Some(&p.name))
                        .map(|e| e.message.clone()),
                }
            })
            .collect()
    };

    // The graph's own nodes, then its outputs.
    for node in &graph.nodes {
        let openable = node.body.is_some() || node.op.contains('/') || node.op.contains(':');
        let title = if node.id == node.op { node.op.clone() } else { node.id.clone() };
        nodes.push(ViewNode {
            key: format!("node:{}", node.id),
            subtitle: if node.id == node.op { String::new() } else { node.op.clone() },
            title,
            kind: Kind::Op { id: node.id.clone(), openable, doc: node.doc.clone() },
            inputs: pins(&node.id, &node.inputs),
            outputs: node
                .outputs
                .iter()
                .map(|o| PinView {
                    name: o.name.clone(),
                    ty: o.ty.clone(),
                    tip: format!("{}: {}", o.name, if o.ty.is_empty() { "?" } else { &o.ty }),
                    ..PinView::default()
                })
                .collect(),
            stages: node.stages.clone(),
            errors: errors_of(&node.id).into_iter().filter(|e| e.input.is_none()).map(|e| e.message.clone()).collect(),
            marked: cx.marked == Some(node.id.as_str()),
            position: node.position.map(|[x, y]| pos2(x, y)),
        });
    }
    let outputs_index = nodes.len();
    nodes.push(ViewNode {
        key: "outputs".to_owned(),
        title: "outputs".to_owned(),
        subtitle: String::new(),
        kind: Kind::Outputs,
        inputs: pins("output", &graph.outputs),
        outputs: Vec::new(),
        stages: Vec::new(),
        errors: errors_of("output").into_iter().filter(|e| e.input.is_none()).map(|e| e.message.clone()).collect(),
        marked: cx.marked == Some("output"),
        position: None,
    });

    // A source node, shared by key (a parameter, a stage input), or one
    // per use (a constant).
    let mut by_key: HashMap<String, usize> = HashMap::new();
    let mut source = |nodes: &mut Vec<ViewNode>, key: String, make: &dyn Fn() -> ViewNode| -> usize {
        *by_key.entry(key).or_insert_with(|| {
            nodes.push(make());
            nodes.len() - 1
        })
    };
    let consumers: Vec<(usize, Vec<enso_protocol::material::InspectedPort>)> = graph
        .nodes
        .iter()
        .enumerate()
        .map(|(k, n)| (k, n.inputs.clone()))
        .chain([(outputs_index, graph.outputs.clone())])
        .collect();
    for (to, ports) in consumers {
        let owner = nodes[to].key.clone();
        for (input, port) in ports.iter().enumerate() {
            let Some(from) = &port.from else { continue };
            let base_ty = |path: &[String]| if path.is_empty() { port.ty.clone() } else { String::new() };
            let (node, output) = match from {
                PortSource::Node { node, output, .. } => {
                    let Some(at) = graph.nodes.iter().position(|n| n.id == *node) else { continue };
                    let Some(out) = graph.nodes[at].outputs.iter().position(|o| o.name == *output) else { continue };
                    (at, out)
                }
                PortSource::Constant { value } => {
                    let value = value.clone();
                    let key = format!("const:{owner}.{}", port.name);
                    let at = source(&mut nodes, key.clone(), &|| ViewNode {
                        key: key.clone(),
                        title: value_text(&value),
                        subtitle: format!("constant · {}", value.ty),
                        kind: Kind::Constant { value: value.clone() },
                        inputs: Vec::new(),
                        outputs: vec![PinView {
                            ty: value.ty.clone(),
                            tip: format!("{}: {}", value_text(&value), value.ty),
                            ..PinView::default()
                        }],
                        stages: Vec::new(),
                        errors: Vec::new(),
                        marked: false,
                        position: None,
                    });
                    (at, 0)
                }
                PortSource::Parameter { name, path } => {
                    let info = cx.parameters.iter().find(|p| p.name == *name).cloned().unwrap_or_else(|| ParamInfo {
                        name: name.clone(),
                        ty: base_ty(path),
                        ..ParamInfo::default()
                    });
                    let key = format!("param:{name}");
                    let at = source(&mut nodes, key.clone(), &|| ViewNode {
                        key: key.clone(),
                        title: info.name.clone(),
                        subtitle: if info.note.is_empty() {
                            format!("parameter · {}", info.ty)
                        } else {
                            format!("{} · {}", info.note, info.ty)
                        },
                        kind: Kind::Parameter(info.clone()),
                        inputs: Vec::new(),
                        outputs: vec![PinView {
                            ty: info.ty.clone(),
                            tip: format!("{}: {}", info.name, info.ty),
                            ..PinView::default()
                        }],
                        stages: Vec::new(),
                        errors: Vec::new(),
                        marked: false,
                        position: None,
                    });
                    (at, 0)
                }
                PortSource::Stage { name, path } | PortSource::Outer { node: name, path } => {
                    let outer = matches!(from, PortSource::Outer { .. });
                    let what = match (outer, name.as_str()) {
                        (true, _) => "around the body",
                        (false, "item") => "the light (for_each)",
                        (false, "acc") => "the value so far (for_each)",
                        (false, n) if n.starts_with("var") => "varying",
                        _ => "stage input",
                    };
                    let key = format!("input:{name}");
                    let ty = base_ty(path);
                    let at = source(&mut nodes, key.clone(), &|| ViewNode {
                        key: key.clone(),
                        title: name.clone(),
                        subtitle: what.to_owned(),
                        kind: Kind::Input,
                        inputs: Vec::new(),
                        outputs: vec![PinView { ty: ty.clone(), tip: name.clone(), ..PinView::default() }],
                        stages: Vec::new(),
                        errors: Vec::new(),
                        marked: false,
                        position: None,
                    });
                    // Learn the type from a reference without a path.
                    if nodes[at].outputs[0].ty.is_empty() && !ty.is_empty() {
                        nodes[at].outputs[0].ty = ty.clone();
                        nodes[at].outputs[0].tip = format!("{name}: {ty}");
                    }
                    (at, 0)
                }
            };
            wires.push(((node, output), (to, input)));
        }
    }
    (nodes, wires)
}

/// Rough size of a node before snarl measures it, for laying out.
fn estimated_height(node: &ViewNode) -> f32 {
    let rows = node.inputs.len().max(node.outputs.len()).max(1) as f32;
    let body = match &node.kind {
        Kind::Parameter(p) if p.texture.is_some() => 80.0,
        Kind::Parameter(_) | Kind::Constant { .. } => 26.0,
        _ => 0.0,
    };
    44.0 + 20.0 * rows + body
}

const COLUMN: f32 = 260.0;
const GAP: f32 = 24.0;

/// Where each node goes: columns by depth (a node one right of the deepest
/// node it reads), a source (constant, parameter, input) just left of the
/// first node reading it, the outputs last; `[layout]` positions win.
fn layout(nodes: &[ViewNode], wires: &[Wire]) -> Vec<Pos2> {
    let n = nodes.len();
    let mut level = vec![0usize; n];
    // Longest path (graphs are acyclic; a broken one stops after n rounds).
    for _ in 0..n {
        let mut changed = false;
        for &((from, _), (to, _)) in wires {
            if level[to] < level[from] + 1 {
                level[to] = level[from] + 1;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let is_source = |k: usize| matches!(nodes[k].kind, Kind::Constant { .. } | Kind::Parameter(_) | Kind::Input);
    for k in (0..n).filter(|&k| is_source(k)) {
        if let Some(first) = wires.iter().filter(|w| w.0.0 == k).map(|w| level[w.1.0]).min() {
            level[k] = first.saturating_sub(1);
        }
    }
    let outputs = nodes.iter().position(|v| v.kind == Kind::Outputs);
    if let Some(o) = outputs {
        level[o] = (0..n).filter(|&k| k != o).map(|k| level[k] + 1).max().unwrap_or(0);
    }
    let columns = level.iter().max().map_or(1, |m| m + 1);
    let mut heights = vec![0.0f32; columns];
    (0..n)
        .map(|k| {
            let at = pos2(level[k] as f32 * COLUMN, heights[level[k]]);
            heights[level[k]] += estimated_height(&nodes[k]) + GAP;
            nodes[k].position.unwrap_or(at)
        })
        .collect()
}

// ---- types: colours and icons --------------------------------------------------------

/// A graph type's colour (pins, wires, icons).
pub fn type_color(ty: &str) -> Color32 {
    match ty {
        "f32" => Color32::from_rgb(132, 204, 92),
        "vec2" => Color32::from_rgb(88, 200, 178),
        "vec3" => Color32::from_rgb(236, 200, 72),
        "vec4" => Color32::from_rgb(224, 124, 204),
        "bool" => Color32::from_rgb(226, 88, 88),
        "texture" => Color32::from_rgb(96, 152, 240),
        "light" | "lights" => Color32::from_rgb(210, 160, 110),
        _ => Color32::from_gray(140),
    }
}

/// A graph type's pin.
fn type_pin(ty: &str) -> PinInfo {
    let shape = match ty {
        "texture" | "light" | "lights" => PinShape::Square,
        "bool" => PinShape::Triangle,
        _ => PinShape::Circle,
    };
    let color = type_color(ty);
    PinInfo::default().with_shape(shape).with_fill(color).with_wire_color(color)
}

/// Size of a type icon.
const ICON: f32 = 12.0;

/// A type's icon, in `rect`: dots for the widths of `f32`..`vec4`, a toggle
/// for `bool`, Codicons for the rest (a picture for a texture, a struct for
/// a light, a list for `lights`, `?` unknown).
fn draw_type_icon(ui: &Ui, words: &CanvasText, rect: Rect, ty: &str) {
    let painter = ui.painter();
    let color = type_color(ty);
    let c = rect.center();
    let dot = |at: Pos2, r: f32| painter.circle_filled(at, r, color);
    match ty {
        "f32" => {
            dot(c, 3.2);
        }
        "vec2" => {
            dot(c - vec2(2.8, 0.0), 2.3);
            dot(c + vec2(2.8, 0.0), 2.3);
        }
        "vec3" => {
            dot(c + vec2(0.0, -2.6), 2.1);
            dot(c + vec2(-2.8, 2.2), 2.1);
            dot(c + vec2(2.8, 2.2), 2.1);
        }
        "vec4" => {
            for (dx, dy) in [(-2.6, -2.6), (2.6, -2.6), (-2.6, 2.6), (2.6, 2.6)] {
                painter.rect_filled(square(c + vec2(dx, dy), 3.6), 0.8, color);
            }
        }
        "bool" => {
            let track = Rect::from_center_size(c, vec2(11.0, 6.5));
            painter.rect_stroke(track, 3.25, Stroke::new(1.2, color), egui::StrokeKind::Inside);
            dot(c + vec2(2.4, 0.0), 2.0);
        }
        _ => {
            let glyph = match ty {
                "texture" => icons::FILE_MEDIA,
                "light" => icons::SYMBOL_STRUCTURE,
                "lights" => icons::SYMBOL_ARRAY,
                _ => '?',
            };
            words.text(c, Align2::CENTER_CENTER, glyph, FontId::proportional(ICON), color);
        }
    }
}

/// What a type icon means, for its tooltip.
fn type_doc(ty: &str) -> &'static str {
    match ty {
        "f32" => "a number",
        "vec2" | "vec3" | "vec4" => "a vector",
        "bool" => "true or false",
        "texture" => "a texture (sampled with `sample`)",
        "light" => "a struct: one light (color, position, direction, intensity, range)",
        "lights" => "the scene's lights (a `for_each` runs over them)",
        _ => "type unknown (the graph doesn't check here)",
    }
}

/// A stage's title bar colour (muted, so the white title reads); `None`
/// for a node whose stages aren't known (inside a function).
pub fn stage_color(stages: &[String]) -> Option<Color32> {
    let vertex = stages.iter().any(|s| s == "vertex");
    let fragment = stages.iter().any(|s| s == "fragment");
    match (vertex, fragment) {
        (true, true) => Some(Color32::from_rgb(110, 80, 140)),
        (true, false) => Some(Color32::from_rgb(56, 92, 150)),
        (false, true) => Some(Color32::from_rgb(150, 92, 48)),
        (false, false) => None,
    }
}

// ---- the widget ----------------------------------------------------------------------

/// The material graph: see the [module docs](self).
pub struct MaterialGraphView {
    snarl: Snarl<ViewNode>,
    /// Which graph is shown (the app's name for it): the same graph again
    /// keeps where its nodes were moved; another starts laid out afresh.
    shown: Option<String>,
    /// Part of the widget's id: a new one is a new view (pan and zoom
    /// reset), for another graph or *Fit*.
    generation: u64,
    style: SnarlStyle,
    events: Vec<GraphEvent>,
}

impl Default for MaterialGraphView {
    fn default() -> Self {
        let style = SnarlStyle {
            collapsible: Some(false),
            pin_size: Some(9.0),
            wire_width: Some(1.8),
            min_scale: Some(0.1),
            max_scale: Some(3.0),
            ..SnarlStyle::new()
        };
        Self { snarl: Snarl::new(), shown: None, generation: 0, style, events: Vec::new() }
    }
}

impl MaterialGraphView {
    pub fn new() -> Self {
        Self::default()
    }

    /// Show `graph`, named `identity` by the app (the same name: the same
    /// graph, updated; its nodes stay where they were moved).
    pub fn set_graph(&mut self, identity: &str, graph: &InspectedGraph, cx: &GraphContext<'_>) {
        let (nodes, wires) = build(graph, cx);
        let auto = layout(&nodes, &wires);
        let same = self.shown.as_deref() == Some(identity);
        let kept: HashMap<String, Pos2> =
            if same { self.snarl.nodes_info().map(|n| (n.value.key.clone(), n.pos)).collect() } else { HashMap::new() };
        if !same {
            self.generation += 1;
        }
        self.shown = Some(identity.to_owned());
        let mut snarl = Snarl::new();
        let ids: Vec<NodeId> = nodes
            .into_iter()
            .zip(auto)
            .map(|(node, at)| {
                let at = kept.get(&node.key).copied().unwrap_or(at);
                snarl.insert_node(at, node)
            })
            .collect();
        for ((from, output), (to, input)) in wires {
            snarl.connect(OutPinId { node: ids[from], output }, InPinId { node: ids[to], input });
        }
        self.snarl = snarl;
    }

    /// Forget the graph.
    pub fn clear(&mut self) {
        self.snarl = Snarl::new();
        self.shown = None;
    }

    /// Show the whole graph again (pan and zoom reset).
    pub fn fit(&mut self) {
        self.generation += 1;
    }

    /// Draw it; `textures` gives parameter nodes their pictures.
    pub fn show(&mut self, ui: &mut Ui, textures: &mut dyn Textures) {
        icons::install(ui.ctx());
        let mut viewer =
            Viewer { outer: ui.layer_id(), to_global: TSTransform::IDENTITY, textures, events: &mut self.events };
        SnarlWidget::new().id_salt(("enso-material-graph", self.generation)).style(self.style).show(
            &mut self.snarl,
            &mut viewer,
            ui,
        );
    }

    /// What the user asked for since the last call.
    pub fn take_events(&mut self) -> Vec<GraphEvent> {
        std::mem::take(&mut self.events)
    }

    #[cfg(test)]
    fn node(&self, key: &str) -> Option<(&ViewNode, Pos2)> {
        self.snarl.nodes_info().find(|n| n.value.key == key).map(|n| (&n.value, n.pos))
    }
}

/// Draws the nodes, each frame.
struct Viewer<'a> {
    /// The layer the widget is shown in (sharp text goes just above it).
    outer: egui::LayerId,
    /// Scene → screen, from snarl, this frame.
    to_global: TSTransform,
    textures: &'a mut dyn Textures,
    events: &'a mut Vec<GraphEvent>,
}

impl Viewer<'_> {
    fn words(&self, ui: &Ui) -> CanvasText {
        CanvasText::with_transform(ui, self.outer, self.to_global)
    }

    /// A pin's row: its type icon and name (inputs: icon first), its note.
    fn pin_row(&self, ui: &mut Ui, pin: &PinView, input: bool, wired: bool) {
        let words = self.words(ui);
        let text = ui.visuals().text_color();
        let weak = ui.visuals().weak_text_color();
        let error = ui.visuals().error_fg_color;
        let name_color = if pin.error.is_some() { error } else { text };
        let row = ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let icon = |ui: &mut Ui| {
                let (rect, response) = ui.allocate_exact_size(Vec2::splat(ICON), Sense::hover());
                draw_type_icon(ui, &words, rect, &pin.ty);
                response.on_hover_text(format!(
                    "{}: {}",
                    if pin.ty.is_empty() { "?" } else { &pin.ty },
                    type_doc(&pin.ty)
                ));
            };
            let font = FontId::proportional(PIN_LABEL_SIZE);
            if input {
                icon(ui);
                if !pin.name.is_empty() {
                    words.label(ui, &pin.name, font.clone(), name_color);
                }
                // A swizzle shows on the wire's input; a default, without one.
                if !pin.note.is_empty() && (wired || pin.note.starts_with("default") || pin.note == "missing") {
                    let color = if pin.note == "missing" { error } else { weak };
                    words.label(ui, &pin.note, FontId::proportional(SUBTITLE_SIZE), color);
                }
            } else {
                if !pin.name.is_empty() {
                    words.label(ui, &pin.name, font, name_color);
                }
                icon(ui);
            }
        });
        let mut tip = pin.tip.clone();
        if let Some(err) = &pin.error {
            tip = format!("{tip}\n{err}");
        }
        if !tip.is_empty() {
            row.response.on_hover_text(tip);
        }
    }
}

impl SnarlViewer<ViewNode> for Viewer<'_> {
    fn title(&mut self, node: &ViewNode) -> String {
        node.title.clone()
    }

    fn current_transform(&mut self, to_global: &mut TSTransform, _snarl: &mut Snarl<ViewNode>) {
        self.to_global = *to_global;
    }

    fn node_frame(
        &mut self,
        default: Frame,
        node: NodeId,
        _inputs: &[InPin],
        _outputs: &[OutPin],
        snarl: &Snarl<ViewNode>,
    ) -> Frame {
        let node = &snarl[node];
        let frame = default.corner_radius(CornerRadius::same(NODE_ROUNDING as u8));
        if !node.errors.is_empty() || node.marked || node.inputs.iter().any(|p| p.error.is_some()) {
            frame.stroke(Stroke::new(2.0, Color32::from_rgb(230, 80, 80)))
        } else {
            frame
        }
    }

    fn header_frame(
        &mut self,
        default: Frame,
        node: NodeId,
        _inputs: &[InPin],
        _outputs: &[OutPin],
        snarl: &Snarl<ViewNode>,
    ) -> Frame {
        let node = &snarl[node];
        let frame = default.inner_margin(Margin::symmetric(8, 4));
        match stage_color(&node.stages) {
            Some(fill) => frame.fill(fill),
            None => frame,
        }
    }

    fn show_header(
        &mut self,
        node: NodeId,
        _inputs: &[InPin],
        _outputs: &[OutPin],
        ui: &mut Ui,
        snarl: &mut Snarl<ViewNode>,
    ) {
        let view = &snarl[node];
        let words = self.words(ui);
        let staged = stage_color(&view.stages).is_some();
        let text = if staged { Color32::WHITE } else { ui.visuals().text_color() };
        let weak = if staged { Color32::from_white_alpha(190) } else { ui.visuals().weak_text_color() };
        let mut open = None;
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                let title = words.label(ui, &view.title, FontId::proportional(TITLE_SIZE), text);
                let mut tip = view.errors.join("\n");
                if let Kind::Op { doc, .. } = &view.kind
                    && !doc.is_empty()
                {
                    tip = if tip.is_empty() { doc.clone() } else { format!("{doc}\n{tip}") };
                }
                if !tip.is_empty() {
                    title.on_hover_text(tip);
                }
                if !view.subtitle.is_empty() {
                    words.label(ui, &view.subtitle, FontId::proportional(SUBTITLE_SIZE), weak);
                }
            });
            if let Kind::Op { id, openable: true, .. } = &view.kind {
                let button = ui
                    .add(egui::Button::new(RichText::new(icons::CHEVRON_RIGHT.to_string()).color(text)).frame(false))
                    .on_hover_text(if view.subtitle.contains('/') || view.subtitle.contains(':') {
                        "Open the function's graph"
                    } else {
                        "Open its body"
                    });
                if button.clicked() {
                    open = Some(id.clone());
                }
            }
        });
        if let Some(node) = open {
            self.events.push(GraphEvent::Open { node });
        }
    }

    fn inputs(&mut self, node: &ViewNode) -> usize {
        node.inputs.len()
    }

    fn outputs(&mut self, node: &ViewNode) -> usize {
        node.outputs.len()
    }

    fn show_input(
        &mut self,
        pin: &InPin,
        ui: &mut Ui,
        snarl: &mut Snarl<ViewNode>,
    ) -> impl egui_snarl::ui::SnarlPin + 'static {
        let view = snarl[pin.id.node].inputs[pin.id.input].clone();
        self.pin_row(ui, &view, true, !pin.remotes.is_empty());
        let info = type_pin(&view.ty);
        if pin.remotes.is_empty() {
            info.with_fill(Color32::TRANSPARENT).with_stroke(Stroke::new(1.5, type_color(&view.ty)))
        } else {
            info
        }
    }

    fn show_output(
        &mut self,
        pin: &OutPin,
        ui: &mut Ui,
        snarl: &mut Snarl<ViewNode>,
    ) -> impl egui_snarl::ui::SnarlPin + 'static {
        let view = snarl[pin.id.node].outputs[pin.id.output].clone();
        self.pin_row(ui, &view, false, !pin.remotes.is_empty());
        type_pin(&view.ty)
    }

    fn has_body(&mut self, node: &ViewNode) -> bool {
        matches!(node.kind, Kind::Constant { .. } | Kind::Parameter(_))
    }

    fn show_body(
        &mut self,
        node: NodeId,
        _inputs: &[InPin],
        _outputs: &[OutPin],
        ui: &mut Ui,
        snarl: &mut Snarl<ViewNode>,
    ) {
        let kind = snarl[node].kind.clone();
        let words = self.words(ui);
        let weak = ui.visuals().weak_text_color();
        let swatch_box = |ui: &mut Ui, color: Color32| {
            let (rect, _) = ui.allocate_exact_size(vec2(36.0, 18.0), Sense::hover());
            ui.painter().rect(rect, 3.0, color, Stroke::new(1.0, weak), egui::StrokeKind::Inside);
        };
        match kind {
            Kind::Constant { value } => {
                if let Some(color) = swatch(&value) {
                    swatch_box(ui, color);
                }
            }
            Kind::Parameter(info) => {
                if let Some(path) = &info.texture {
                    match self.textures.texture(path) {
                        Some((texture, size)) => {
                            let fit = (72.0 / size.x.max(size.y)).min(1.0);
                            ui.image((texture, size * fit));
                        }
                        None => {
                            let (rect, _) = ui.allocate_exact_size(Vec2::splat(72.0), Sense::hover());
                            ui.painter().rect_stroke(rect, 3.0, Stroke::new(1.0, weak), egui::StrokeKind::Inside);
                            words.text(
                                rect.center(),
                                Align2::CENTER_CENTER,
                                icons::FILE_MEDIA,
                                FontId::proportional(20.0),
                                weak,
                            );
                        }
                    }
                    words.label(ui, path, FontId::proportional(SUBTITLE_SIZE), weak);
                } else if let Some(value) = &info.value {
                    ui.horizontal(|ui| {
                        if let Some(color) = swatch(value) {
                            swatch_box(ui, color);
                        }
                        words.label(ui, &value_text(value), FontId::monospace(SUBTITLE_SIZE), weak);
                    });
                } else if info.ty == "texture" {
                    words.label(ui, "white (no texture)", FontId::proportional(SUBTITLE_SIZE), weak);
                }
            }
            _ => {}
        }
    }

    // Read-only for now: wiring changes nothing.
    fn connect(&mut self, _from: &OutPin, _to: &InPin, _snarl: &mut Snarl<ViewNode>) {}
    fn disconnect(&mut self, _from: &OutPin, _to: &InPin, _snarl: &mut Snarl<ViewNode>) {}
    fn drop_outputs(&mut self, _pin: &OutPin, _snarl: &mut Snarl<ViewNode>) {}
    fn drop_inputs(&mut self, _pin: &InPin, _snarl: &mut Snarl<ViewNode>) {}
}

#[cfg(test)]
mod tests {
    use enso_protocol::material::{InspectedNode, InspectedOutput, InspectedPort};

    use super::*;

    fn port(name: &str, ty: &str, source: &str, from: Option<PortSource>) -> InspectedPort {
        InspectedPort { name: name.into(), ty: ty.into(), source: source.into(), from }
    }

    fn out(name: &str, ty: &str) -> InspectedOutput {
        InspectedOutput { name: name.into(), ty: ty.into() }
    }

    /// `lit = functions/glow(x: tint)` with outputs y and z; `base = mul(lit.y.rgb, 2.0)`;
    /// `color = base`, `opacity = uv.x`.
    fn graph() -> InspectedGraph {
        let node = |id: &str, op: &str, inputs, outputs| InspectedNode {
            id: id.into(),
            op: op.into(),
            inputs,
            outputs,
            stages: vec!["fragment".into()],
            ..Default::default()
        };
        InspectedGraph {
            nodes: vec![
                node(
                    "lit",
                    "functions/glow",
                    vec![
                        port("x", "vec3", "tint", Some(PortSource::Parameter { name: "tint".into(), path: vec![] })),
                        port("k", "f32", "default 2.0", None),
                    ],
                    vec![out("y", "vec4"), out("z", "f32")],
                ),
                node(
                    "base",
                    "mul",
                    vec![
                        port(
                            "a",
                            "vec3",
                            "lit.y.rgb",
                            Some(PortSource::Node { node: "lit".into(), output: "y".into(), path: vec!["rgb".into()] }),
                        ),
                        port(
                            "b",
                            "vec3",
                            "[1.0, 0.5, 0.0]",
                            Some(PortSource::Constant {
                                value: InspectedValue { ty: "vec3".into(), values: vec![1.0, 0.5, 0.0] },
                            }),
                        ),
                    ],
                    vec![out("out", "vec3")],
                ),
            ],
            outputs: vec![
                port(
                    "color",
                    "vec3",
                    "base",
                    Some(PortSource::Node { node: "base".into(), output: "out".into(), path: vec![] }),
                ),
                port("opacity", "f32", "uv.x", Some(PortSource::Stage { name: "uv".into(), path: vec!["x".into()] })),
            ],
        }
    }

    fn params() -> Vec<ParamInfo> {
        vec![ParamInfo {
            name: "tint".into(),
            ty: "vec3".into(),
            value: Some(InspectedValue { ty: "vec3".into(), values: vec![0.2, 0.4, 0.8] }),
            ..Default::default()
        }]
    }

    #[test]
    fn every_source_is_a_node_and_every_input_a_wire() {
        let params = params();
        let (nodes, wires) = build(&graph(), &GraphContext { parameters: &params, ..Default::default() });
        let at = |key: &str| nodes.iter().position(|n| n.key == key).unwrap_or_else(|| panic!("no {key}"));
        // A function's outputs, each a pin.
        assert_eq!(nodes[at("node:lit")].outputs.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["y", "z"]);
        // The constant, the parameter and the stage input are nodes.
        let constant = &nodes[at("const:node:base.b")];
        assert_eq!(constant.title, "[1.0, 0.5, 0.0]");
        assert_eq!(constant.outputs[0].ty, "vec3");
        assert!(matches!(nodes[at("param:tint")].kind, Kind::Parameter(ref p) if p.value.is_some()));
        assert_eq!(nodes[at("input:uv")].subtitle, "stage input");
        // Wires: lit.y → base.a (with its swizzle noted), constant → base.b,
        // tint → lit.x, base → color, uv → opacity. The default isn't one.
        assert!(wires.contains(&((at("node:lit"), 0), (at("node:base"), 0))));
        assert!(wires.contains(&((at("const:node:base.b"), 0), (at("node:base"), 1))));
        assert!(wires.contains(&((at("param:tint"), 0), (at("node:lit"), 0))));
        assert!(wires.contains(&((at("input:uv"), 0), (at("outputs"), 1))));
        assert_eq!(wires.len(), 5);
        assert_eq!(nodes[at("node:base")].inputs[0].note, ".rgb");
        assert_eq!(nodes[at("node:lit")].inputs[1].note, "default 2.0");
    }

    #[test]
    fn sources_sit_left_of_what_reads_them_and_outputs_last() {
        let (nodes, wires) = build(&graph(), &GraphContext::default());
        let at = |key: &str| nodes.iter().position(|n| n.key == key).unwrap();
        let place = layout(&nodes, &wires);
        assert!(place[at("param:tint")].x < place[at("node:lit")].x);
        assert!(place[at("node:lit")].x < place[at("node:base")].x);
        assert_eq!(place[at("const:node:base.b")].x, place[at("node:lit")].x, "just left of base");
        assert!(place[at("outputs")].x > place[at("node:base")].x);
    }

    #[test]
    fn values_colours_and_types() {
        let v = |ty: &str, values: &[f32]| InspectedValue { ty: ty.into(), values: values.to_vec() };
        assert_eq!(value_text(&v("f32", &[0.5])), "0.5");
        assert_eq!(value_text(&v("f32", &[2.0])), "2.0");
        assert_eq!(value_text(&v("bool", &[1.0])), "true");
        assert_eq!(swatch(&v("vec3", &[1.0, 0.0, 0.0])), Some(Color32::from_rgb(255, 0, 0)));
        assert_eq!(swatch(&v("vec2", &[1.0, 0.0])), None);
        assert_ne!(type_color("vec3"), type_color("f32"));
    }

    #[test]
    fn errors_mark_nodes_and_inputs() {
        let errors = [
            InspectionError { node: Some("base".into()), input: Some("b".into()), message: "wrong".into() },
            InspectionError { node: Some("lit".into()), input: None, message: "broken".into() },
        ];
        let (nodes, _) = build(&graph(), &GraphContext { errors: &errors, ..Default::default() });
        let base = nodes.iter().find(|n| n.key == "node:base").unwrap();
        assert_eq!(base.inputs[1].error.as_deref(), Some("wrong"));
        assert_eq!(nodes.iter().find(|n| n.key == "node:lit").unwrap().errors, ["broken"]);
    }

    #[test]
    fn draws_headless_and_keeps_moved_nodes() {
        let params = params();
        let cx = GraphContext { parameters: &params, ..Default::default() };
        let mut view = MaterialGraphView::new();
        view.set_graph("m", &graph(), &cx);
        let ctx = egui::Context::default();
        for _ in 0..2 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| view.show(ui, &mut NoTextures));
            output.textures_delta.clear();
        }
        // Move a node, update the same graph: it stays; another graph: laid out again.
        let id = view.snarl.node_ids().find(|(_, n)| n.key == "node:base").unwrap().0;
        view.snarl.get_node_info_mut(id).unwrap().pos = pos2(999.0, 999.0);
        view.set_graph("m", &graph(), &cx);
        assert_eq!(view.node("node:base").unwrap().1, pos2(999.0, 999.0));
        view.set_graph("other", &graph(), &cx);
        assert_ne!(view.node("node:base").unwrap().1, pos2(999.0, 999.0));
    }
}

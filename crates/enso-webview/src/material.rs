//! The **material inspector** (docs/design/materials.md §9): one material's
//! graph, bindings, shader and errors, from an
//! [`enso_protocol::material::MaterialInspection`] the extension gets from
//! `enso-content-builder --inspect`. Read-only. It shows a function file
//! too (`function` set): its graph, inputs and outputs, and errors; no
//! shader, since a function compiles only inside a material.
//!
//! ```text
//! extension → view   inspection { inspection }     (the material, again after each change)
//!                    busy                          (inspecting it again)
//!                    error { message }             (inspecting failed: cargo's error)
//! view → extension   open { path }                 (inspect another material: a "shares
//!                                                   its shader" link was clicked)
//!                    open_file { path }            (show a material or function file
//!                                                   in the editor; content-relative)
//!                    (`open` takes a `.function.toml` too: "Inspect" on a
//!                    function's graph)
//!                    refresh                       (inspect it again now)
//! ```
//!
//! **The graph tab** draws a graph's nodes in columns by depth (inputs on
//! the left, the outputs last), or where the file's `[layout]` puts them,
//! each coloured by the stage it runs in. Clicking a function's node opens
//! its graph, a `for_each` its body; the path back is above the graph. A
//! toggle shows the compiled stages instead: canonical values, which is
//! why two materials share a shader.

use egui::{Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};
use enso_protocol::material::{InspectedGraph, InspectedNode, InspectionError, MaterialInspection};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MaterialMessage {
    Inspection {
        inspection: Box<MaterialInspection>,
    },
    Busy,
    Error {
        message: String,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MaterialRequest {
    Open { path: String },
    OpenFile { path: String },
    Refresh,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Graph,
    Bindings,
    Shader,
    Errors,
}

/// Which graph is shown: the authored one or a compiled stage (by index).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Authored,
    Compiled(usize),
}

/// A step into a graph from the one around it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Crumb {
    /// A function's graph (its path).
    Function(String),
    /// A node's body (its id).
    Body(String),
}

/// The material inspector's app: see the [module docs](self).
pub struct MaterialInspector {
    inspection: Option<MaterialInspection>,
    busy: bool,
    error: Option<String>,
    tab: Tab,
    mode: Mode,
    crumbs: Vec<Crumb>,
    /// The graph view's pan and zoom (the scene's visible rect); zero:
    /// fit the graph.
    scene_rect: Rect,
    /// A node to mark (an error's), in the material's own graph.
    marked: Option<String>,
    outgoing: Vec<String>,
}

impl Default for MaterialInspector {
    fn default() -> Self {
        Self {
            inspection: None,
            busy: false,
            error: None,
            tab: Tab::Graph,
            mode: Mode::Authored,
            crumbs: Vec::new(),
            scene_rect: Rect::ZERO,
            marked: None,
            outgoing: Vec::new(),
        }
    }
}

impl MaterialInspector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Handle one message from the extension. Bad input is shown, never
    /// fatal.
    pub fn receive(&mut self, json: &str) {
        match serde_json::from_str::<MaterialMessage>(json) {
            Ok(MaterialMessage::Inspection { inspection }) => {
                let same = self.inspection.as_ref().is_some_and(|old| old.path == inspection.path);
                if !same {
                    // Another material: start at its top, fitted.
                    self.mode = Mode::Authored;
                    self.crumbs.clear();
                    self.scene_rect = Rect::ZERO;
                    self.marked = None;
                }
                self.inspection = Some(*inspection);
                // Where we were may be gone (a node renamed): back out of
                // what no longer resolves.
                while !self.crumbs.is_empty() && self.graph().is_none() {
                    self.crumbs.pop();
                }
                if self.graph().is_none() {
                    self.mode = Mode::Authored;
                }
                self.busy = false;
                self.error = None;
            }
            Ok(MaterialMessage::Busy) => self.busy = true,
            Ok(MaterialMessage::Error { message }) => {
                self.busy = false;
                self.error = Some(message);
            }
            Ok(MaterialMessage::Unknown) => {}
            Err(err) => self.error = Some(format!("couldn't read a message: {err}")),
        }
    }

    pub fn take_outgoing(&mut self) -> Vec<String> {
        std::mem::take(&mut self.outgoing)
    }

    fn post(&mut self, request: &MaterialRequest) {
        match serde_json::to_string(request) {
            Ok(json) => self.outgoing.push(json),
            Err(err) => self.error = Some(err.to_string()),
        }
    }

    /// The graph shown: the mode's, then down the crumbs.
    fn graph(&self) -> Option<&InspectedGraph> {
        let inspection = self.inspection.as_ref()?;
        let mut graph = match self.mode {
            Mode::Authored => inspection.graph.as_ref()?,
            Mode::Compiled(stage) => &inspection.compiled.as_ref()?.stages.get(stage)?.1,
        };
        for crumb in &self.crumbs {
            graph = match crumb {
                Crumb::Function(path) => inspection.functions.iter().find(|f| f.path == *path)?.graph.as_ref()?,
                Crumb::Body(id) => graph.node(id)?.body.as_deref()?,
            };
        }
        Some(graph)
    }

    /// Step into `node`: its function's graph or its body.
    fn enter(&mut self, node: &InspectedNode) {
        let crumb = if node.body.is_some() {
            Crumb::Body(node.id.clone())
        } else if self.mode == Mode::Authored && is_function(&node.op) {
            Crumb::Function(node.op.clone())
        } else {
            return;
        };
        self.crumbs.push(crumb);
        if self.graph().is_none() {
            // A function that didn't load: nothing to show.
            self.crumbs.pop();
            return;
        }
        self.scene_rect = Rect::ZERO;
    }

    /// The errors about the graph shown (only the material's own graph's
    /// nodes are named by errors).
    fn errors_here(&self) -> &[InspectionError] {
        match (&self.inspection, self.mode, self.crumbs.is_empty()) {
            (Some(inspection), Mode::Authored, true) => &inspection.errors,
            _ => &[],
        }
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        egui::Panel::top("material-header").show(ui, |ui| self.header(ui));
        egui::CentralPanel::default().show(ui, |ui| {
            if let Some(err) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, err);
            }
            if self.inspection.is_none() {
                if self.error.is_none() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.weak("Inspecting the material (the first time builds enso-content-builder)…");
                    });
                }
                return;
            }
            match self.tab {
                Tab::Graph => self.graph_tab(ui),
                Tab::Bindings => {
                    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.bindings_tab(ui));
                }
                Tab::Shader if !self.is_function() => self.shader_tab(ui),
                Tab::Shader => self.bindings_tab(ui),
                Tab::Errors => {
                    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.errors_tab(ui));
                }
            }
        });
    }

    /// Whether a function is shown (rather than a material).
    fn is_function(&self) -> bool {
        self.inspection.as_ref().is_some_and(|i| i.function.is_some())
    }

    fn header(&mut self, ui: &mut Ui) {
        let Some(inspection) = &self.inspection else { return };
        let path = inspection.path.clone();
        let facts = match &inspection.function {
            Some(function) => vec!["function".to_owned(), signature(function)],
            None => {
                let mut facts = vec![inspection.domain.clone(), inspection.blend.clone()];
                if inspection.double_sided {
                    facts.push("double-sided".to_owned());
                }
                facts
            }
        };
        let errors = inspection.errors.len();
        let function = inspection.function.is_some();
        ui.horizontal(|ui| {
            ui.label(RichText::new(&path).strong());
            ui.weak(facts.join(" · "));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Refresh").clicked() {
                    self.post(&MaterialRequest::Refresh);
                }
                if ui.button("Open file").clicked() {
                    self.post(&MaterialRequest::OpenFile { path: path.clone() });
                }
                if self.busy {
                    ui.spinner();
                }
            });
        });
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.tab, Tab::Graph, "Graph");
            if function {
                ui.selectable_value(&mut self.tab, Tab::Bindings, "Inputs and outputs");
            } else {
                ui.selectable_value(&mut self.tab, Tab::Bindings, "Bindings");
                ui.selectable_value(&mut self.tab, Tab::Shader, "Shader");
            }
            let label = if errors == 0 { "Errors".to_owned() } else { format!("Errors ({errors})") };
            let text = if errors == 0 {
                RichText::new(label)
            } else {
                RichText::new(label).color(ui.visuals().error_fg_color)
            };
            ui.selectable_value(&mut self.tab, Tab::Errors, text);
        });
    }

    fn graph_tab(&mut self, ui: &mut Ui) {
        let Some(inspection) = &self.inspection else { return };
        let stages: Vec<String> =
            inspection.compiled.as_ref().map(|c| c.stages.iter().map(|(s, _)| s.clone()).collect()).unwrap_or_default();
        // The mode toggle and the way back.
        let (mut mode, mut crumbs) = (self.mode, self.crumbs.len());
        ui.horizontal(|ui| {
            ui.selectable_value(&mut mode, Mode::Authored, "Authored");
            for (k, stage) in stages.iter().enumerate() {
                ui.selectable_value(&mut mode, Mode::Compiled(k), format!("Compiled: {stage}"));
            }
            if stages.is_empty() {
                ui.weak(if inspection.function.is_some() {
                    "(a function compiles only inside a material)"
                } else {
                    "(not compiled)"
                });
            }
            ui.separator();
            let root = match self.mode {
                Mode::Authored => if inspection.function.is_some() { "function" } else { "material" }.to_owned(),
                Mode::Compiled(k) => stages.get(k).cloned().unwrap_or_default(),
            };
            if ui.link(root).clicked() {
                crumbs = 0;
            }
            for (k, crumb) in self.crumbs.iter().enumerate() {
                ui.weak("›");
                let name = match crumb {
                    Crumb::Function(path) => path.clone(),
                    Crumb::Body(id) => format!("{id} (body)"),
                };
                if ui.link(name).clicked() {
                    crumbs = k + 1;
                }
            }
            if let Some(Crumb::Function(path)) = self.crumbs.last()
                && !path.contains(':')
            {
                let file = format!("{path}.function.toml");
                if ui.small_button("Inspect").on_hover_text("Open this function in an inspector of its own").clicked() {
                    self.outgoing.push(request(&MaterialRequest::Open { path: file.clone() }));
                }
                if ui.small_button("Open file").clicked() {
                    self.outgoing.push(request(&MaterialRequest::OpenFile { path: file }));
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("Fit").clicked() {
                    self.scene_rect = Rect::ZERO;
                }
            });
        });
        if mode != self.mode {
            self.mode = mode;
            self.crumbs.clear();
            self.scene_rect = Rect::ZERO;
        } else if crumbs < self.crumbs.len() {
            self.crumbs.truncate(crumbs);
            self.scene_rect = Rect::ZERO;
        }
        legend(ui);
        ui.separator();

        let Some(graph) = self.graph().cloned() else {
            ui.weak("Nothing to draw: the file didn't parse (see Errors).");
            return;
        };
        let errors = self.errors_here().to_vec();
        let marked = if self.mode == Mode::Authored && self.crumbs.is_empty() { self.marked.clone() } else { None };
        let mut scene_rect = self.scene_rect;
        let mut entered = None;
        egui::Frame::canvas(ui.style()).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            egui::Scene::new().zoom_range(0.1..=2.0).show(ui, &mut scene_rect, |ui| {
                entered = draw_graph(ui, &graph, &errors, marked.as_deref());
            });
        });
        self.scene_rect = scene_rect;
        if let Some(id) = entered
            && let Some(node) = graph.node(&id)
        {
            self.enter(&node.clone());
        }
    }

    fn bindings_tab(&mut self, ui: &mut Ui) {
        let Some(inspection) = &self.inspection else { return };
        if let Some(function) = &inspection.function {
            ui.heading("Inputs");
            if inspection.parameters.is_empty() {
                ui.weak("None.");
            }
            egui::Grid::new("inputs").striped(true).show(ui, |ui| {
                for p in &inspection.parameters {
                    ui.label(RichText::new(&p.name).strong());
                    ui.monospace(&p.ty);
                    if p.default.is_empty() {
                        ui.weak("required");
                    } else {
                        ui.monospace(format!("default {}", p.default));
                    }
                    ui.end_row();
                }
            });
            ui.add_space(8.0);
            ui.heading("Outputs");
            egui::Grid::new("outputs").striped(true).show(ui, |ui| {
                for (name, ty) in &function.outputs {
                    ui.label(RichText::new(name).strong());
                    ui.monospace(ty);
                    ui.end_row();
                }
            });
            return;
        }
        ui.heading("Parameters");
        if inspection.parameters.is_empty() {
            ui.weak("None.");
        }
        egui::Grid::new("parameters").striped(true).show(ui, |ui| {
            for p in &inspection.parameters {
                ui.label(RichText::new(&p.name).strong());
                ui.monospace(&p.ty);
                ui.monospace(if p.default.is_empty() { "(white)" } else { &p.default });
                ui.weak(if p.per == "instance" { "per instance" } else { "" });
                ui.end_row();
            }
        });
        ui.add_space(8.0);
        ui.heading("Slots");
        let Some(compiled) = &inspection.compiled else {
            ui.weak("Not compiled (see Errors).");
            return;
        };
        ui.weak("The shader's `struct Material` (s…) and `struct Instance` (i…) fields, and its textures.");
        egui::Grid::new("slots").striped(true).show(ui, |ui| {
            for slot in &compiled.slots {
                ui.monospace(&slot.field);
                ui.monospace(&slot.ty);
                match &slot.parameter {
                    Some(name) => ui.label(RichText::new(name).strong()),
                    None => ui.weak("constant"),
                };
                ui.monospace(&slot.value);
                ui.end_row();
            }
            for texture in &compiled.textures {
                ui.monospace(&texture.field);
                ui.monospace("texture");
                ui.label(RichText::new(&texture.parameter).strong());
                ui.monospace(texture.default.as_deref().unwrap_or("(white)"));
                ui.end_row();
            }
        });
    }

    fn shader_tab(&mut self, ui: &mut Ui) {
        let Some(compiled) = self.inspection.as_ref().and_then(|i| i.compiled.clone()) else {
            ui.weak("Not compiled (see Errors).");
            return;
        };
        ui.horizontal(|ui| {
            ui.label("Key");
            ui.monospace(format!("@shaders/{}", compiled.key));
        });
        ui.horizontal_wrapped(|ui| {
            if compiled.shared_with.is_empty() {
                ui.weak("No other material shares this shader (as of the last build).");
            } else {
                ui.label("Shared with");
                for path in &compiled.shared_with {
                    if ui.link(path).on_hover_text("Inspect it").clicked() {
                        self.post(&MaterialRequest::Open { path: path.clone() });
                    }
                }
            }
        });
        ui.separator();
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            egui::CollapsingHeader::new("Canonical graph (the key is its hash)").show(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(&compiled.text).monospace()).selectable(true));
            });
            ui.add(egui::Label::new(RichText::new(&compiled.wgsl).monospace()).selectable(true));
        });
    }

    fn errors_tab(&mut self, ui: &mut Ui) {
        let Some(inspection) = &self.inspection else { return };
        if inspection.errors.is_empty() {
            ui.weak("No errors.");
            return;
        }
        let mut show = None;
        for error in &inspection.errors {
            ui.horizontal_wrapped(|ui| {
                if let Some(node) = &error.node {
                    let at = match &error.input {
                        Some(input) => format!("{node}.{input}"),
                        None => node.clone(),
                    };
                    if ui.link(RichText::new(at).monospace()).on_hover_text("Show it in the graph").clicked() {
                        show = Some(node.clone());
                    }
                }
                ui.colored_label(ui.visuals().error_fg_color, &error.message);
            });
        }
        if let Some(node) = show {
            self.tab = Tab::Graph;
            self.mode = Mode::Authored;
            self.crumbs.clear();
            self.marked = Some(node);
        }
    }
}

/// `(x: vec3, k: f32) → y: vec3`.
fn signature(function: &enso_protocol::material::InspectedFunction) -> String {
    let list =
        |items: &[(String, String)]| items.iter().map(|(n, t)| format!("{n}: {t}")).collect::<Vec<_>>().join(", ");
    format!("({}) → {}", list(&function.inputs), list(&function.outputs))
}

fn request(request: &MaterialRequest) -> String {
    serde_json::to_string(request).unwrap_or_default()
}

/// Whether an op names a function (a path) rather than a built-in op.
fn is_function(op: &str) -> bool {
    op.contains('/') || op.contains(':')
}

// ---- drawing the graph -----------------------------------------------------------------

const NODE_WIDTH: f32 = 190.0;
const TITLE: f32 = 22.0;
const ROW: f32 = 18.0;
const COLUMN: f32 = 250.0;
const GAP: f32 = 18.0;
/// The id the graph's outputs are drawn under (errors call them that too).
const OUTPUT: &str = "output";

fn stage_color(stages: &[String]) -> Color32 {
    let vertex = stages.iter().any(|s| s == "vertex");
    let fragment = stages.iter().any(|s| s == "fragment");
    match (vertex, fragment) {
        (true, true) => Color32::from_rgb(120, 85, 150),
        (true, false) => Color32::from_rgb(60, 100, 160),
        (false, true) => Color32::from_rgb(160, 100, 50),
        (false, false) => Color32::from_gray(80),
    }
}

fn legend(ui: &mut Ui) {
    ui.horizontal(|ui| {
        for (name, stages) in
            [("per vertex", &["vertex"][..]), ("per pixel", &["fragment"][..]), ("both", &["vertex", "fragment"][..])]
        {
            let stages: Vec<String> = stages.iter().map(|s| (*s).to_owned()).collect();
            let (rect, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
            ui.painter().rect_filled(rect, 2.0, stage_color(&stages));
            ui.weak(name);
        }
        ui.weak("· click a function or for_each to open it · drag to pan, scroll to zoom");
    });
}

/// Where each node goes (its top left), and the outputs' box: columns by
/// depth (a node one right of everything it reads), unless `[layout]`
/// says. The outputs come last, under [`OUTPUT`].
fn layout(graph: &InspectedGraph) -> Vec<(String, Pos2)> {
    fn level(graph: &InspectedGraph, id: &str, levels: &mut Vec<(String, Option<usize>)>) -> usize {
        match levels.iter().find(|(n, _)| n == id) {
            Some((_, Some(l))) => return *l,
            Some((_, None)) => return 0, // a cycle (a broken graph): stop
            None => {}
        }
        levels.push((id.to_owned(), None));
        let node = graph.node(id);
        let inputs = node.map(|n| n.inputs.as_slice()).unwrap_or_default();
        let l = inputs
            .iter()
            .filter_map(|p| p.link.as_deref())
            .filter(|link| graph.node(link).is_some())
            .map(|link| level(graph, link, levels) + 1)
            .max()
            .unwrap_or(0);
        if let Some(entry) = levels.iter_mut().find(|(n, _)| n == id) {
            entry.1 = Some(l);
        }
        l
    }
    let mut levels = Vec::new();
    for node in &graph.nodes {
        level(graph, &node.id, &mut levels);
    }
    let level_of = |id: &str| levels.iter().find(|(n, _)| n == id).and_then(|(_, l)| *l).unwrap_or(0);
    let last = graph.nodes.iter().map(|n| level_of(&n.id) + 1).max().unwrap_or(0);
    let mut heights = vec![0.0f32; last + 1];
    let mut placed = Vec::new();
    for node in &graph.nodes {
        let column = level_of(&node.id);
        let at =
            node.position.map(|[x, y]| pos2(x, y)).unwrap_or_else(|| pos2(column as f32 * COLUMN, heights[column]));
        heights[column] += node_height(node.inputs.len()) + GAP;
        placed.push((node.id.clone(), at));
    }
    placed.push((OUTPUT.to_owned(), pos2(last as f32 * COLUMN, 0.0)));
    placed
}

fn node_height(rows: usize) -> f32 {
    TITLE + ROW * rows.max(1) as f32 + 4.0
}

/// Cut `text` to `max` characters.
fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_owned()
    } else {
        let cut: String = text.chars().take(max - 1).collect();
        format!("{cut}…")
    }
}

/// Draw `graph` into the scene; the node clicked to open, if any.
fn draw_graph(ui: &mut Ui, graph: &InspectedGraph, errors: &[InspectionError], marked: Option<&str>) -> Option<String> {
    let placed = layout(graph);
    let at = |id: &str| placed.iter().find(|(n, _)| n == id).map(|(_, p)| *p);
    let rect_of = |id: &str, rows: usize| at(id).map(|p| Rect::from_min_size(p, vec2(NODE_WIDTH, node_height(rows))));
    let text = ui.visuals().text_color();
    let weak = ui.visuals().weak_text_color();
    let error_color = ui.visuals().error_fg_color;
    let painter = ui.painter().clone();
    let font = FontId::proportional(12.0);
    let mono = FontId::monospace(11.0);
    let mut entered = None;

    // Each box: a title and one row per input (the outputs' box: one per output).
    let boxes: Vec<(&str, String, Vec<String>, &[enso_protocol::material::InspectedPort])> = graph
        .nodes
        .iter()
        .map(|n| {
            let title = if n.ty.is_empty() { n.op.clone() } else { format!("{}: {}", n.op, n.ty) };
            (n.id.as_str(), title, n.stages.clone(), n.inputs.as_slice())
        })
        .chain([(OUTPUT, "outputs".to_owned(), Vec::new(), graph.outputs.as_slice())])
        .collect();

    // Wires first, under the boxes.
    for (id, _, _, ports) in &boxes {
        let Some(rect) = rect_of(id, ports.len()) else { continue };
        for (row, port) in ports.iter().enumerate() {
            let Some(from_id) = port.link.as_deref() else { continue };
            let Some(from_node) = graph.node(from_id) else { continue };
            let Some(from) = rect_of(from_id, from_node.inputs.len()) else { continue };
            let start = pos2(from.right(), from.top() + TITLE / 2.0);
            let end = pos2(rect.left(), rect.top() + TITLE + ROW * (row as f32 + 0.5));
            let bend = ((end.x - start.x).abs() / 2.0).max(40.0);
            painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
                [start, start + vec2(bend, 0.0), end - vec2(bend, 0.0), end],
                false,
                Color32::TRANSPARENT,
                Stroke::new(1.5, weak),
            ));
        }
    }

    for (id, title, stages, ports) in &boxes {
        let Some(rect) = rect_of(id, ports.len()) else { continue };
        let node_errors: Vec<&InspectionError> = errors.iter().filter(|e| e.node.as_deref() == Some(*id)).collect();
        let response = ui.interact(rect, ui.scope_id().with(("node", *id)), Sense::click());
        let node = graph.node(id);
        let openable = node.is_some_and(|n| n.body.is_some() || is_function(&n.op));
        painter.rect_filled(rect, 4.0, ui.visuals().extreme_bg_color);
        let title_rect = Rect::from_min_size(rect.min, vec2(rect.width(), TITLE));
        let fill = if *id == OUTPUT { Color32::from_gray(60) } else { stage_color(stages) };
        painter.rect_filled(title_rect, egui::CornerRadius { nw: 4, ne: 4, sw: 0, se: 0 }, fill);
        let name = if *id == OUTPUT || id == title { title.clone() } else { format!("{id} = {title}") };
        painter.text(
            title_rect.left_center() + vec2(6.0, 0.0),
            Align2::LEFT_CENTER,
            clip(&name, 28),
            font.clone(),
            Color32::WHITE,
        );
        if openable {
            painter.text(
                title_rect.right_center() - vec2(6.0, 0.0),
                Align2::RIGHT_CENTER,
                "›",
                font.clone(),
                Color32::WHITE,
            );
        }
        for (row, port) in ports.iter().enumerate() {
            let y = rect.top() + TITLE + ROW * (row as f32 + 0.5);
            let bad = node_errors.iter().any(|e| e.input.as_deref() == Some(&port.name));
            let color = if bad { error_color } else { text };
            painter.text(pos2(rect.left() + 6.0, y), Align2::LEFT_CENTER, &port.name, font.clone(), color);
            if port.link.is_none() {
                painter.text(
                    pos2(rect.right() - 6.0, y),
                    Align2::RIGHT_CENTER,
                    clip(&port.source, 16),
                    mono.clone(),
                    weak,
                );
            }
        }
        let outline = if !node_errors.is_empty() || marked == Some(*id) {
            Stroke::new(2.0, error_color)
        } else if response.hovered() {
            Stroke::new(1.5, text)
        } else {
            Stroke::new(1.0, Color32::from_gray(70))
        };
        painter.rect_stroke(rect, 4.0, outline, egui::StrokeKind::Outside);
        let response = response.on_hover_ui(|ui| {
            ui.label(RichText::new(name.clone()).strong());
            for port in ports.iter() {
                ui.monospace(format!("{} ← {}", port.name, port.source));
            }
            for error in &node_errors {
                ui.colored_label(error_color, &error.message);
            }
            if openable {
                ui.weak("Click to open.");
            }
        });
        if openable && response.clicked() {
            entered = Some((*id).to_owned());
        }
    }
    entered
}

#[cfg(test)]
mod tests {
    use super::*;

    const INSPECTION: &str = r#"{"type":"inspection","inspection":{
        "path":"materials/lit.material.toml","domain":"mesh","blend":"opaque",
        "parameters":[{"name":"tint","ty":"vec3","default":"[1.0, 0.5, 0.0]","per":"material"}],
        "graph":{"nodes":[
            {"id":"pre","op":"functions/glow","inputs":[{"name":"x","source":"tint"}],"stages":["vertex"]},
            {"id":"lifted","op":"interpolate","ty":"vec3","inputs":[{"name":"value","source":"pre.y","link":"pre"}],"stages":["fragment"]},
            {"id":"base","op":"mul","ty":"vec3","inputs":[{"name":"a","source":"lifted","link":"lifted"},{"name":"b","source":"tint"}],"stages":["fragment"],"position":[500.0,40.0]}],
          "outputs":[{"name":"color","source":"base","link":"base"}]},
        "functions":[{"path":"functions/glow","inputs":[["x","vec3"]],"outputs":[["y","vec3"]],
          "graph":{"nodes":[{"id":"output.y","op":"mul","inputs":[{"name":"a","source":"x"},{"name":"b","source":"2.0"}]}],
                   "outputs":[{"name":"y","source":"output.y","link":"output.y"}]}}],
        "compiled":{"key":"0123456789abcdef","text":"domain mesh\n","wgsl":"fn fs_main() {}",
          "stages":[["fragment",{"nodes":[{"id":"v0","op":"mul","ty":"vec3","inputs":[{"name":"a0","source":"s0"}]}],
                                 "outputs":[{"name":"color","source":"v0","link":"v0"}]}]],
          "slots":[{"field":"s0","ty":"vec3","parameter":"tint","value":"[1.0, 0.5, 0.0]"}],
          "textures":[],"shared_with":["materials/twin.material.toml"]},
        "errors":[]}}"#;

    fn frame(ctx: &egui::Context, app: &mut MaterialInspector) {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| app.ui(ui));
        out.textures_delta.clear();
    }

    #[test]
    fn shows_every_tab_and_opens_functions() {
        let ctx = egui::Context::default();
        let mut app = MaterialInspector::new();
        frame(&ctx, &mut app);
        app.receive(r#"{"type":"busy"}"#);
        app.receive(INSPECTION);
        assert!(!app.busy);
        for tab in [Tab::Graph, Tab::Bindings, Tab::Shader, Tab::Errors] {
            app.tab = tab;
            frame(&ctx, &mut app);
        }
        app.tab = Tab::Graph;

        let pre = app.graph().unwrap().node("pre").unwrap().clone();
        app.enter(&pre);
        assert_eq!(app.crumbs, [Crumb::Function("functions/glow".into())]);
        assert!(app.graph().unwrap().node("output.y").is_some());
        frame(&ctx, &mut app);
        // A built-in op opens nothing.
        let mul = app.graph().unwrap().node("output.y").unwrap().clone();
        app.enter(&mul);
        assert_eq!(app.crumbs.len(), 1);

        // The same material again keeps the place; it can't resolve any
        // more once the function's gone.
        app.receive(INSPECTION);
        assert_eq!(app.crumbs.len(), 1);
        app.receive(&INSPECTION.replace(r#""path":"functions/glow""#, r#""path":"functions/other""#));
        assert!(app.crumbs.is_empty());

        app.mode = Mode::Compiled(0);
        assert!(app.graph().unwrap().node("v0").is_some());
        frame(&ctx, &mut app);
    }

    #[test]
    fn shows_a_function() {
        let ctx = egui::Context::default();
        let mut app = MaterialInspector::new();
        app.receive(r#"{"type":"inspection","inspection":{"path":"functions/shade.function.toml",
            "function":{"path":"functions/shade","inputs":[["x","vec3"],["k","f32"]],"outputs":[["y","vec3"]]},
            "parameters":[{"name":"x","ty":"vec3","default":"","per":"input"},{"name":"k","ty":"f32","default":"2.0","per":"input"}],
            "graph":{"nodes":[{"id":"g","op":"functions/glow","inputs":[{"name":"x","source":"x"}]}],
                     "outputs":[{"name":"y","source":"g.y","link":"g"}]},
            "functions":[{"path":"functions/glow","inputs":[["x","vec3"]],"outputs":[["y","vec3"]],
              "graph":{"nodes":[],"outputs":[{"name":"y","source":"x"}]}}]}}"#);
        assert!(app.is_function());
        assert_eq!(
            signature(app.inspection.as_ref().unwrap().function.as_ref().unwrap()),
            "(x: vec3, k: f32) → y: vec3"
        );
        for tab in [Tab::Graph, Tab::Bindings, Tab::Shader, Tab::Errors] {
            app.tab = tab;
            frame(&ctx, &mut app);
        }
        app.tab = Tab::Graph;
        let g = app.graph().unwrap().node("g").unwrap().clone();
        app.enter(&g);
        assert_eq!(app.crumbs, [Crumb::Function("functions/glow".into())]);
        frame(&ctx, &mut app);
    }

    #[test]
    fn links_ask_the_extension() {
        let mut app = MaterialInspector::new();
        app.receive(INSPECTION);
        app.post(&MaterialRequest::Open { path: "materials/twin.material.toml".into() });
        app.post(&MaterialRequest::Refresh);
        assert_eq!(
            app.take_outgoing(),
            [r#"{"type":"open","path":"materials/twin.material.toml"}"#, r#"{"type":"refresh"}"#]
        );
        app.receive(r#"{"type":"error","message":"cargo failed"}"#);
        assert_eq!(app.error.as_deref(), Some("cargo failed"));
        app.receive("{");
        assert!(app.error.as_deref().is_some_and(|e| e.starts_with("couldn't read")));
    }

    #[test]
    fn nodes_go_in_columns_by_depth_unless_laid_out() {
        let mut app = MaterialInspector::new();
        app.receive(INSPECTION);
        let graph = app.graph().unwrap();
        let placed = layout(graph);
        let at = |id: &str| placed.iter().find(|(n, _)| n == id).unwrap().1;
        assert_eq!(at("pre").x, 0.0);
        assert_eq!(at("lifted").x, COLUMN);
        assert_eq!(at("base"), pos2(500.0, 40.0), "[layout] wins");
        assert_eq!(at(OUTPUT).x, 3.0 * COLUMN, "the outputs after the deepest node");
    }

    #[test]
    fn an_error_names_a_node_to_mark() {
        let ctx = egui::Context::default();
        let mut app = MaterialInspector::new();
        app.receive(&INSPECTION.replace(
            r#""errors":[]"#,
            r#""errors":[{"node":"base","input":"b","message":"wrong type"},{"message":"about the file"}]"#,
        ));
        assert_eq!(app.errors_here().len(), 2);
        app.tab = Tab::Errors;
        frame(&ctx, &mut app);
        app.tab = Tab::Graph;
        app.marked = Some("base".into());
        frame(&ctx, &mut app);
        let pre = app.graph().unwrap().node("pre").unwrap().clone();
        app.enter(&pre);
        assert!(app.errors_here().is_empty(), "errors name the material's own nodes");
    }
}

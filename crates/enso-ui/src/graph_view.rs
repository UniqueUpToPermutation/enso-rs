//! [`GraphView`]: draws an engine's compute graph (an
//! [`EngineGraph`](enso_protocol::EngineGraph)) read-only, for inspection.
//!
//! Used by the VS Code extension's webview (`enso-webview`, compiled to
//! WebAssembly), and usable in the app itself. It only needs the wire
//! types, never the engine, which is what lets it run in a browser.
//!
//! Layout: one horizontal **lane per workstream**, stacked. Lanes start
//! **collapsed** to their title bar; clicking the title (or
//! [`GraphView::show_workstream`]) opens one. In an open lane, blocks that
//! do work (leaves, or blocks with interfaces of their own) are boxes;
//! pure composites aren't drawn (VS Code's Workstreams view shows the
//! block tree).
//! A block's **column** is its depth along port links (a block sits right
//! of everything it reads), and within a column blocks follow execution
//! order. A workstream with **phases** is drawn as three bands, Begin,
//! Parallel and End, left to right, each holding its phase's blocks.
//! Port links are solid curves; mailbox links are dashed, and those the
//! engine made between workstreams are drawn in the accent colour (to a
//! collapsed lane's title bar when its end is hidden).

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
};

use egui::{
    Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2,
    epaint::{CubicBezierShape, Hsva},
    pos2, vec2,
};
use enso_protocol::{BlockNode, EngineGraph, FieldSchema, InterfaceNode, TypeSchema, WorkstreamGraph};

// Layout metrics, in scene units (pixels at zoom 1).
const HEADER: f32 = 38.0;
const ROW: f32 = 18.0;
const PAD: f32 = 8.0;
const CHAR: f32 = 7.2;
const MIN_WIDTH: f32 = 150.0;
const COLUMN_GAP: f32 = 90.0;
const NODE_GAP: f32 = 24.0;
const LANE_TITLE: f32 = 30.0;
const LANE_GAP: f32 = 50.0;
const BAND_TITLE: f32 = 22.0;
const COLLAPSED_WIDTH: f32 = 420.0;
const PIN: f32 = 4.5;

/// A read-only view of an engine's compute graph, with pan (drag), zoom
/// (scroll or pinch) and selection (click a block).
///
/// ```ignore
/// view.set_graph(graph);                 // whenever a new snapshot arrives
/// egui::Panel::right("details").show(ui, |ui| view.show_details(ui));
/// egui::CentralPanel::default().show(ui, |ui| view.show(ui));
/// ```
pub struct GraphView {
    graph: Option<EngineGraph>,
    layout: GraphLayout,
    scene_rect: Rect,
    /// Block ID.
    selected: Option<String>,
    /// Fit the whole graph on the next frame.
    fit: bool,
    /// A block was clicked in the last `show` (even the selected one).
    clicked: bool,
    /// A block to go to, asked for in the details (see `take_jump`).
    jump: Option<String>,
    /// A type whose source was asked for in the details (see `take_open_type`).
    open_type: Option<String>,
    /// Workstreams (by ID) shown open; the rest are collapsed.
    expanded: HashSet<u32>,
}

impl Default for GraphView {
    fn default() -> Self {
        // `Rect::ZERO` is invalid as a scene rect: the first frame resets it.
        Self {
            graph: None,
            layout: GraphLayout::default(),
            scene_rect: Rect::ZERO,
            selected: None,
            fit: false,
            clicked: false,
            jump: None,
            open_type: None,
            expanded: HashSet::new(),
        }
    }
}

impl GraphView {
    pub fn new() -> Self {
        Self::default()
    }

    /// Show `graph` (a new snapshot). Selection and view position are kept
    /// where they still make sense; the first graph is fitted to the view.
    pub fn set_graph(&mut self, graph: EngineGraph) {
        self.fit |= self.graph.is_none();
        self.layout = GraphLayout::new(&graph, &self.expanded);
        if let Some(id) = &self.selected
            && !graph.workstreams.iter().any(|w| w.blocks.iter().any(|b| &b.id == id))
        {
            self.selected = None;
        }
        self.graph = Some(graph);
    }

    /// Forget the graph (e.g. the app disconnected).
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn graph(&self) -> Option<&EngineGraph> {
        self.graph.as_ref()
    }

    /// The selected block's ID.
    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    /// Whether workstream `id` is shown open.
    pub fn is_expanded(&self, id: u32) -> bool {
        self.expanded.contains(&id)
    }

    /// Open or close workstream `id`'s lane.
    pub fn set_expanded(&mut self, id: u32, expanded: bool) {
        let changed = if expanded { self.expanded.insert(id) } else { self.expanded.remove(&id) };
        if changed && let Some(graph) = &self.graph {
            self.layout = GraphLayout::new(graph, &self.expanded);
        }
    }

    /// Open workstream `id` and bring its lane into view (e.g. clicked in
    /// VS Code's Workstreams view).
    pub fn show_workstream(&mut self, id: u32) {
        self.set_expanded(id, true);
        if let Some(lane) = self.layout.lanes.iter().find(|l| l.workstream == id) {
            self.scene_rect = lane.rect.expand(40.0);
            self.fit = false;
        }
    }

    /// Select a block by ID and bring it into view (opening its workstream).
    pub fn select(&mut self, block: &str) {
        let workstream = self
            .graph
            .as_ref()
            .and_then(|g| g.workstreams.iter().find(|w| w.blocks.iter().any(|b| b.id == block)))
            .map(|w| w.id);
        if let Some(id) = workstream {
            self.set_expanded(id, true);
        }
        self.selected = Some(block.to_owned());
        if let Some(node) = self.layout.nodes.iter().find(|n| n.block == block) {
            // Same zoom, centred on the block.
            let size = if self.scene_rect.is_positive() { self.scene_rect.size() } else { node.rect.size() * 3.0 };
            self.scene_rect = Rect::from_center_size(node.rect.center(), size);
        }
    }

    /// Set the selection without moving the view (e.g. a details-only
    /// view following another view's selection). `None`: nothing selected.
    pub fn set_selected(&mut self, block: Option<&str>) {
        self.selected = block.map(str::to_owned);
    }

    /// Fit the whole graph on the next frame.
    pub fn fit(&mut self) {
        self.fit = true;
    }

    /// The graph itself: fills the available space.
    pub fn show(&mut self, ui: &mut Ui) {
        crate::icons::install(ui.ctx());
        let Some(graph) = &self.graph else {
            ui.centered_and_justified(|ui| ui.weak("Waiting for enso…"));
            return;
        };
        if self.fit && self.layout.bounds.is_positive() {
            self.scene_rect = self.layout.bounds.expand(40.0);
            self.fit = false;
        }
        let blocks: HashMap<&str, &BlockNode> =
            graph.workstreams.iter().flat_map(|w| &w.blocks).map(|b| (b.id.as_str(), b)).collect();
        let layout = &self.layout;
        let mut clicked = None;
        let mut toggled = None;
        let scene = egui::Scene::new().zoom_range(0.1..=4.0);
        let outer_layer = ui.layer_id();
        scene.show(ui, &mut self.scene_rect, |ui| {
            let painter = ui.painter().clone();
            let words = CanvasText::new(ui, outer_layer);
            let visuals = ui.visuals().clone();
            let text = visuals.text_color();
            let weak = visuals.weak_text_color();

            for lane in &layout.lanes {
                let header = ui
                    .interact(lane.header, egui::Id::unique(("enso-graph-lane", lane.workstream)), Sense::click())
                    .on_hover_text(if lane.expanded { "Click to close" } else { "Click to open" });
                if header.clicked() {
                    toggled = Some((lane.workstream, !lane.expanded));
                }
                let fill = if header.hovered() { visuals.widgets.hovered.weak_bg_fill } else { visuals.faint_bg_color };
                painter.rect_filled(lane.rect, 6.0, visuals.faint_bg_color);
                painter.rect_filled(lane.header, 6.0, fill);
                let chevron = if lane.expanded { crate::icons::CHEVRON_DOWN } else { crate::icons::CHEVRON_RIGHT };
                words.text(
                    lane.header.left_center() + vec2(PAD, 0.0),
                    Align2::LEFT_CENTER,
                    format!("{chevron} {}", lane.title),
                    FontId::proportional(15.0),
                    text,
                );
                for band in &lane.bands {
                    painter.rect(
                        band.rect,
                        4.0,
                        Color32::TRANSPARENT,
                        Stroke::new(1.0, visuals.widgets.noninteractive.bg_stroke.color),
                        egui::StrokeKind::Inside,
                    );
                    words.text(
                        band.rect.left_top() + vec2(PAD, 4.0),
                        Align2::LEFT_TOP,
                        band.title,
                        FontId::proportional(12.0),
                        weak,
                    );
                }
            }

            let selected = self.selected.as_deref();
            for edge in &layout.edges {
                let touches = |id: &Option<String>| id.as_deref().is_some_and(|b| Some(b) == selected);
                let highlight = touches(&edge.from_block) || touches(&edge.to_block);
                let color = match edge.kind {
                    EdgeKind::Port => type_color(&edge.type_name),
                    EdgeKind::Mail => weak,
                    EdgeKind::Engine => visuals.selection.stroke.color,
                };
                let stroke = Stroke::new(if highlight { 3.0 } else { 1.6 }, color);
                draw_curve(&painter, edge.from, edge.to, stroke, edge.kind != EdgeKind::Port);
                if edge.listener {
                    words.text(edge.to, Align2::LEFT_CENTER, " host", FontId::proportional(11.0), weak);
                }
            }

            for node in &layout.nodes {
                let Some(block) = blocks.get(node.block.as_str()) else { continue };
                let response =
                    ui.interact(node.rect, egui::Id::unique(("enso-graph-block", &node.block)), Sense::click());
                if response.clicked() {
                    clicked = Some(node.block.clone());
                }
                let is_selected = selected == Some(node.block.as_str());
                let stroke = if is_selected {
                    Stroke::new(2.5, visuals.selection.stroke.color)
                } else if response.hovered() {
                    visuals.widgets.hovered.bg_stroke
                } else {
                    visuals.widgets.noninteractive.bg_stroke
                };
                painter.rect(node.rect, 5.0, visuals.window_fill, stroke, egui::StrokeKind::Inside);
                words.text(
                    node.rect.left_top() + vec2(PAD, 5.0),
                    Align2::LEFT_TOP,
                    format!("{} {}", block_icon(block, None), title(block)),
                    FontId::proportional(14.0),
                    text,
                );
                words.text(
                    node.rect.left_top() + vec2(PAD, 22.0),
                    Align2::LEFT_TOP,
                    format!("{} · #{}", fold_params(&short_type(&block.type_name)).0, block.order),
                    FontId::proportional(11.0),
                    weak,
                );
                for pin in &node.pins {
                    let Some(interface) = block.interfaces.iter().find(|i| i.id == pin.interface) else { continue };
                    draw_pin(&painter, &words, pin, interface, text, weak);
                    let hit = Rect::from_center_size(pin.pos, Vec2::splat(ROW));
                    ui.interact(hit, egui::Id::unique(("enso-graph-pin", &pin.interface)), Sense::hover())
                        .on_hover_text(interface_tooltip(interface));
                }
            }
        });
        self.clicked = clicked.is_some();
        if let Some(block) = clicked {
            self.selected = Some(block);
        }
        if let Some((id, expanded)) = toggled {
            self.set_expanded(id, expanded);
        }
    }

    /// Whether a block was clicked in the last [`show`](Self::show) (also
    /// when it was already selected): the user picked it, e.g. to see its
    /// details.
    pub fn clicked(&self) -> bool {
        self.clicked
    }

    /// The selected block: identity, interfaces, links.
    pub fn show_details(&mut self, ui: &mut Ui) {
        crate::icons::install(ui.ctx());
        let Some(graph) = &self.graph else { return };
        let Some(id) = self.selected.as_deref() else {
            ui.weak("Click a block to see its details.");
            return;
        };
        let Some((ws, block)) = graph.workstreams.iter().find_map(|w| Some((w, w.blocks.iter().find(|b| b.id == id)?)))
        else {
            return;
        };
        ui.heading(format!("{} {}", block_icon(block, Some(ws)), title(block)));
        egui::Grid::new("block").num_columns(2).striped(true).show(ui, |ui| {
            let mut row = |name: &str, value: String| {
                ui.weak(name);
                ui.label(value);
                ui.end_row();
            };
            row("workstream", ws.label.clone());
            row("path", if block.path.is_empty() { "(root)".into() } else { block.path.clone() });
            ui.weak("type");
            if type_link(ui, egui::RichText::new(&block.type_name), &block.type_name, false) {
                self.open_type = source_type(&block.type_name, false);
            }
            ui.end_row();
            let mut row = |name: &str, value: String| {
                ui.weak(name);
                ui.label(value);
                ui.end_row();
            };
            row("runs", format!("#{} of {}", block.order, ws.blocks.len()));
            row("children", block.children.len().to_string());
            row("id", block.id.clone());
        });
        // Every interface's place, across every workstream: links may end
        // in another one.
        let names: HashMap<&str, End<'_>> = graph
            .workstreams
            .iter()
            .flat_map(|w| w.blocks.iter().map(move |b| (w, b)))
            .flat_map(|(w, b)| b.interfaces.iter().map(move |i| (w, b, i)))
            .map(|(w, b, i)| {
                let end = End { workstream: &w.label, path: &i.path, block: &b.id, block_path: &b.path };
                (i.id.as_str(), end)
            })
            .collect();
        let own = |id: &str| block.interfaces.iter().any(|i| i.id == id);
        // Each link under the block's own end of it: an output (or outbox)
        // lists where it goes, an input (or inbox) where it comes from. A
        // link from the block to itself shows under both ends.
        let mut ends: Ends<'_> = HashMap::new();
        let all = ws
            .links
            .iter()
            .map(|l| (EdgeKind::Port, l.from.as_str(), Some(l.to.as_str())))
            .chain(ws.mail_links.iter().map(|l| (EdgeKind::Mail, l.from.as_str(), Some(l.to.as_str()))))
            .chain(graph.mail_links.iter().map(|l| (EdgeKind::Engine, l.from.as_str(), l.to.as_deref())));
        for (kind, from, to) in all {
            if own(from) {
                ends.entry(from).or_default().push((kind, to));
            }
            if let Some(to) = to.filter(|to| own(to)) {
                ends.entry(to).or_default().push((kind, Some(from)));
            }
        }
        let links = Links {
            ends: &ends,
            names: &names,
            workstream: &ws.label,
            jump: RefCell::new(None),
            open_type: RefCell::new(None),
        };

        let (inputs, outputs): (Vec<&InterfaceNode>, Vec<&InterfaceNode>) =
            block.interfaces.iter().partition(|i| is_input(&i.kind));
        interface_table(ui, "Input", &inputs, &links);
        interface_table(ui, "Output", &outputs, &links);

        // A type was clicked: its source, for whoever shows this to open.
        if let Some(name) = links.open_type.into_inner() {
            self.open_type = Some(name);
        }
        // The other end of a link was clicked: go to its block.
        if let Some(block) = links.jump.into_inner() {
            self.select(&block);
            self.jump = Some(block);
        }
    }

    /// A type whose definition the user asked to see (clicked its name in
    /// the details), once: its full path (`enso_visual::scene::RenderSceneGlobals`),
    /// for the host to find in the source (VS Code: the extension does).
    pub fn take_open_type(&mut self) -> Option<String> {
        self.open_type.take()
    }

    /// A block the user asked to go to from the details (clicked the other
    /// end of a link), once. This view has already selected it; a
    /// details-only copy (VS Code's Properties view) passes it on to the
    /// graph it follows.
    pub fn take_jump(&mut self) -> Option<String> {
        self.jump.take()
    }
}

/// Where an interface is, for showing a link's other end.
#[derive(Clone, Copy)]
struct End<'a> {
    workstream: &'a str,
    /// The interface's path in its workstream (`patch/synth/out`).
    path: &'a str,
    /// Its block's ID and path.
    block: &'a str,
    block_path: &'a str,
}

/// The links at each of the selected block's interfaces (by its ID): the
/// kind, and the other end (`None`: a listener outside any block).
type Ends<'a> = HashMap<&'a str, Vec<(EdgeKind, Option<&'a str>)>>;

/// What the details need to show links under their interfaces.
struct Links<'a> {
    ends: &'a Ends<'a>,
    /// Every interface's place, by ID.
    names: &'a HashMap<&'a str, End<'a>>,
    /// The selected block's workstream (left out of the other end's place
    /// when it's the same).
    workstream: &'a str,
    /// The block to go to, if a link's other end was clicked.
    jump: RefCell<Option<String>>,
    /// The type whose source to open, if one was clicked.
    open_type: RefCell<Option<String>>,
}

/// A block's interfaces of one direction (nothing if none). One row each;
/// a type that says what it's made of (`Describe`) opens into its fields.
fn interface_table(ui: &mut Ui, heading: &str, interfaces: &[&InterfaceNode], links: &Links<'_>) {
    if interfaces.is_empty() {
        return;
    }
    ui.add_space(8.0);
    ui.strong(heading);
    for i in interfaces {
        let mut flags: Vec<String> = Vec::new();
        if i.knob {
            flags.push("knob".into());
        }
        if i.merge != "single" {
            flags.push(i.merge.clone());
        }
        if !i.exposed {
            flags.push("private".into());
        }
        if let Some(tag) = &i.provides {
            flags.push(format!("provides {tag}"));
        }
        if let Some(tag) = &i.requests {
            flags.push(format!("requests {tag}"));
        }
        let mut text = egui::text::LayoutJob::default();
        let style = ui.style();
        let strong = egui::TextFormat::simple(egui::TextStyle::Body.resolve(style), ui.visuals().text_color());
        let (label, label_parts) = fold_params(&i.label);
        let (type_name, _) = fold_params(&short_type(&i.type_name));
        text.append(&format!("{} {}", kind_symbol(&i.kind), label), 0.0, strong);
        // What a folded type (`Query`, `DatabaseDelta`) is made of: shown on
        // request. Full paths, so each can be opened.
        let parts = fold_params(&i.type_name).1.or(label_parts);
        let parts_id = ui.make_persistent_id(("type-parts", &i.id));
        let mut parts_open = parts.is_some() && ui.data(|d| d.get_temp::<bool>(parts_id)).unwrap_or(false);
        // After the line's text: the type (click: its source), the button
        // that opens its parts, then the flags.
        let mut after_text = |ui: &mut Ui| {
            ui.add_space(4.0);
            if type_link(ui, egui::RichText::new(&type_name).weak(), &i.type_name, true) {
                *links.open_type.borrow_mut() = source_type(&i.type_name, false);
            }
            if parts.is_some() {
                let icon = if parts_open { crate::icons::CHEVRON_DOWN } else { crate::icons::CHEVRON_RIGHT };
                let button = egui::Button::new(egui::RichText::new(icon.to_string()).weak()).frame(false);
                let hint = if parts_open { "Hide the types it's made of" } else { "Show the types it's made of" };
                if ui.add(button).on_hover_text(hint).clicked() {
                    parts_open = !parts_open;
                    ui.data_mut(|d| d.insert_temp(parts_id, parts_open));
                }
            }
            if !flags.is_empty() {
                ui.label(egui::RichText::new(flags.join(", ")).weak());
            }
        };
        let ends = links.ends.get(i.id.as_str());
        // Under the line: the type's parts if open, then the links (whose
        // arrow passes left of the parts, which are indented past it).
        let under_line = |ui: &mut Ui, row: Rect, text_left: f32, open: bool| {
            if let Some(parts) = parts.as_deref().filter(|_| open) {
                type_parts_rows(ui, parts, text_left - ui.min_rect().left() + 22.0, &links.open_type);
            }
            if let Some(ends) = ends {
                link_rows(ui, row, text_left, kind_symbol(&i.kind), is_input(&i.kind), &i.type_name, ends, links);
            }
        };
        match i.schema.as_ref().filter(|s| has_parts(s)) {
            // A type with parts opens into them. Drawn by hand (not a
            // `CollapsingHeader`) so the order is: the interface's line, its
            // links, *then* the opened type: the links' arrow stays short
            // and never runs through the fields.
            Some(schema) => {
                let id = ui.make_persistent_id(("schema", &i.id));
                let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false);
                let header = ui.horizontal(|ui| {
                    let spacing = ui.spacing().item_spacing;
                    ui.spacing_mut().item_spacing.x = 0.0; // the button takes the whole indent
                    state.show_toggle_button(ui, egui::collapsing_header::paint_default_icon);
                    ui.spacing_mut().item_spacing = spacing;
                    // The line itself opens and closes it too, like a header.
                    let label = ui.add(egui::Label::new(text).sense(Sense::click())).on_hover_text(interface_tooltip(i));
                    if label.clicked() {
                        state.toggle(ui);
                    }
                    after_text(ui);
                    label.rect.left()
                });
                under_line(ui, header.response.rect, header.inner, parts_open);
                state.show_body_indented(&header.response, ui, |ui| schema_tree(ui, schema, &i.id));
            }
            None => {
                let row = ui.horizontal(|ui| {
                    // Line up with the headers' text, past their arrow.
                    ui.add_space(ui.spacing().icon_width + ui.spacing().icon_spacing);
                    let left = ui.label(text).on_hover_text(interface_tooltip(i)).rect.left();
                    after_text(ui);
                    left
                });
                under_line(ui, row.response.rect, row.inner, parts_open);
            }
        }
    }
}

/// A folded type's parts (`Query<(A, Option<B>)>` → `A`, `Option<B>`), one
/// per row, `indent` in from the panel's left. Clicking one asks for the
/// source of the type it's about (`B` for `Option<B>` or `With<B>`).
fn type_parts_rows(ui: &mut Ui, parts: &[String], indent: f32, open_type: &RefCell<Option<String>>) {
    for part in parts {
        ui.horizontal(|ui| {
            ui.add_space(indent.max(0.0));
            if type_link(ui, egui::RichText::new(short_type(part)).weak(), part, true) {
                *open_type.borrow_mut() = source_type(part, true);
            }
        });
    }
}

/// A type's name that opens its source when clicked (`true`), if it has
/// one to open (see [`source_type`]; `parts`: look past ECS filters too).
fn type_link(ui: &mut Ui, text: egui::RichText, full: &str, parts: bool) -> bool {
    let Some(target) = source_type(full, parts) else {
        ui.label(text);
        return false;
    };
    let response = ui.add(egui::Label::new(text).sense(Sense::click()));
    let response = if response.hovered() {
        // Underlined while hovered, like a link.
        ui.painter().hline(response.rect.x_range(), response.rect.bottom(), Stroke::new(1.0, ui.visuals().weak_text_color()));
        response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(format!("Go to {target}"))
    } else {
        response
    };
    response.clicked()
}

/// Crates whose types are never opened: the standard library's. Their
/// source isn't in the workspace, and they're mostly wrappers (`Option`,
/// `Arc`, `Box`, `Vec`, `Mutex`) around the type that matters.
const STD_CRATES: [&str; 3] = ["core", "alloc", "std"];

/// ECS filters looked past when a part of a folded type is clicked:
/// `With<B>` is about `B`.
const FILTERS: [&str; 2] = ["With", "Without"];

/// ECS wrappers always looked past: the asset section's, whose one
/// parameter is what matters (`Assets<SceneBackend>` opens `SceneBackend`).
const WRAPPERS: [&str; 2] = ["Assets", "AssetStore"];

/// The type to open for a full type name: the outermost one with a path
/// that isn't the standard library's (`a::Query<(b::X,)>` → `a::Query`;
/// `core::option::Option<alloc::sync::Arc<dyn b::Window>>` → `b::Window`).
/// With `skip_filters`, ECS filters are looked past too (`With<b::X>` →
/// `b::X`). The asset section's wrappers are always looked past
/// (`Assets<b::X>` → `b::X`, see [`WRAPPERS`]). `None` if nothing is left
/// to open (`f32`, `core::option::Option<f32>`, `alloc::string::String`).
pub fn source_type(type_name: &str, skip_filters: bool) -> Option<String> {
    let looked_past = |word: &str| {
        let name = word.rsplit("::").next().unwrap_or(word);
        WRAPPERS.contains(&name) || (skip_filters && FILTERS.contains(&name))
    };
    type_name
        .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == ':'))
        .filter(|word| word.contains("::"))
        .filter(|word| !STD_CRATES.contains(&word.split("::").next().unwrap_or(word)))
        .find(|word| !looked_past(word))
        .map(str::to_owned)
}

/// An interface's links, one row each under its line: only the other end,
/// joined to the interface's **icon** by a drawn arrow. Into an input, it
/// goes **up** from each source into the icon; out of an output, it comes
/// **down** from the icon to each target. Solid for ports,
/// dashed for mail (as in the graph).
#[allow(clippy::too_many_arguments)]
fn link_rows(
    ui: &mut Ui,
    row: Rect,
    text_left: f32,
    icon: char,
    input: bool,
    type_name: &str,
    ends: &[(EdgeKind, Option<&str>)],
    links: &Links<'_>,
) {
    // The icon is the first thing in the row's text (which starts at
    // `text_left`, past the open/close arrow's column). The trunk hangs
    // from the icon's middle, starting just under it; the branches reach
    // past it to where the other end is written.
    let body = egui::TextStyle::Body.resolve(ui.style());
    let glyph = ui.painter().layout_no_wrap(icon.to_string(), body, Color32::WHITE).size();
    let trunk = text_left + glyph.x * 0.5;
    let top = row.center().y + glyph.y * 0.5 - 1.0;
    let gutter = trunk - row.left() + 16.0;
    let mut drawn = Vec::new();
    for &(kind, other) in ends {
        let rect = ui
            .horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                let (rect, response) =
                    ui.allocate_exact_size(vec2(gutter, ui.spacing().interact_size.y), Sense::hover());
                response.on_hover_text(match kind {
                    EdgeKind::Port => "port link: same step, sets the order",
                    EdgeKind::Mail => "mailbox link: delivered next step",
                    EdgeKind::Engine => "mailbox link between workstreams",
                });
                match other {
                    Some(id) => other_end(ui, links.names.get(id).copied(), links.workstream, &links.jump),
                    None => {
                        ui.label(egui::RichText::new("host listener").italics().weak());
                    }
                }
                rect
            })
            .inner;
        let color = match kind {
            EdgeKind::Port => type_color(type_name),
            EdgeKind::Mail => ui.visuals().weak_text_color(),
            EdgeKind::Engine => ui.visuals().selection.stroke.color,
        };
        drawn.push((rect, color, kind != EdgeKind::Port));
    }
    // Farthest first, so the nearest link's colour is on top where they share the trunk.
    let painter = ui.painter();
    for &(rect, color, dashed) in drawn.iter().rev() {
        let stroke = Stroke::new(2.0, color);
        let (y, end) = (rect.center().y, rect.right() - 2.0);
        if input {
            // From the source, left along the branch, up the trunk, into the line.
            let tip = pos2(trunk, top);
            line(painter, &[pos2(end, y), pos2(trunk, y), tip + vec2(0.0, 7.0)], stroke, dashed);
            painter.add(Shape::convex_polygon(
                vec![tip, tip + vec2(-5.0, 9.0), tip + vec2(5.0, 9.0)],
                color,
                Stroke::NONE,
            ));
        } else {
            // From the line, down the trunk, right along the branch, into the target.
            let tip = pos2(end, y);
            line(painter, &[pos2(trunk, top), pos2(trunk, y), tip - vec2(7.0, 0.0)], stroke, dashed);
            painter.add(Shape::convex_polygon(
                vec![tip, tip + vec2(-9.0, -5.0), tip + vec2(-9.0, 5.0)],
                color,
                Stroke::NONE,
            ));
        }
    }
}

/// A polyline, solid or dashed.
fn line(painter: &egui::Painter, points: &[Pos2], stroke: Stroke, dashed: bool) {
    if dashed {
        painter.extend(Shape::dashed_line(points, stroke, 4.0, 3.0));
    } else {
        painter.add(Shape::line(points.to_vec(), stroke));
    }
}

/// Whether a type has anything to open: fields, variants, list items.
fn has_parts(schema: &TypeSchema) -> bool {
    match schema.kind.as_str() {
        "struct" => !schema.fields.is_empty(),
        "enum" => !schema.variants.is_empty(),
        "list" => schema.item.is_some(),
        _ => false,
    }
}

/// A type's parts, as rows that open into their own parts. `path` keeps
/// each row's open/closed state apart.
fn schema_tree(ui: &mut Ui, schema: &TypeSchema, path: &str) {
    match schema.kind.as_str() {
        "struct" => {
            for field in &schema.fields {
                field_row(ui, field, path);
            }
        }
        "list" => {
            if let Some(item) = &schema.item {
                let each = FieldSchema { name: "each".into(), ty: (**item).clone() };
                field_row(ui, &each, path);
            }
        }
        "enum" => {
            // All unit variants (a key, a button): one wrapped line.
            if schema.variants.iter().all(|v| v.fields.is_empty()) {
                ui.label(egui::RichText::new(format!("one of ({})", schema.variants.len())).weak());
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    for v in &schema.variants {
                        ui.label(egui::RichText::new(&v.name).monospace().small());
                    }
                });
                return;
            }
            for v in &schema.variants {
                let path = format!("{path}/{}", v.name);
                match v.fields.as_slice() {
                    [] => {
                        leaf_row(ui, egui::RichText::new(&v.name).italics());
                    }
                    // `Key(KeyEvent)`: open straight into the one field's type.
                    [only] if only.name == "0" => {
                        let text = format!("{}({})", v.name, short_type(&only.ty.name));
                        if has_parts(&only.ty) {
                            egui::CollapsingHeader::new(egui::RichText::new(text).italics())
                                .id_salt(&path)
                                .show(ui, |ui| schema_tree(ui, &only.ty, &path));
                        } else {
                            leaf_row(ui, egui::RichText::new(text).italics());
                        }
                    }
                    fields => {
                        let names: Vec<&str> = fields.iter().map(|f| f.name.as_str()).collect();
                        let text = format!("{} {{ {} }}", v.name, names.join(", "));
                        egui::CollapsingHeader::new(egui::RichText::new(text).italics()).id_salt(&path).show(ui, |ui| {
                            for field in fields {
                                field_row(ui, field, &path);
                            }
                        });
                    }
                }
            }
        }
        _ => {}
    }
}

/// `name: Type`, opening into the type's parts if it has any.
fn field_row(ui: &mut Ui, field: &FieldSchema, path: &str) {
    let mut text = egui::text::LayoutJob::default();
    let font = egui::TextStyle::Body.resolve(ui.style());
    text.append(&field.name, 0.0, egui::TextFormat::simple(font.clone(), ui.visuals().text_color()));
    let type_name = short_type(&field.ty.name);
    let type_text = if field.ty.kind == "unknown" { format!("{type_name} ?") } else { type_name };
    text.append(&type_text, 8.0, egui::TextFormat::simple(font, ui.visuals().weak_text_color()));
    if has_parts(&field.ty) {
        let path = format!("{path}/{}", field.name);
        egui::CollapsingHeader::new(text).id_salt(&path).show(ui, |ui| schema_tree(ui, &field.ty, &path));
    } else {
        let response = leaf_row(ui, text);
        if field.ty.kind == "unknown" {
            response.on_hover_text(format!("{}
not described (no `Describe`)", field.ty.name));
        }
    }
}

/// A row with nothing to open, lined up with the headers' text.
fn leaf_row(ui: &mut Ui, text: impl Into<egui::WidgetText>) -> egui::Response {
    ui.horizontal(|ui| {
        ui.add_space(ui.spacing().icon_width + ui.spacing().icon_spacing);
        ui.label(text)
    })
    .inner
}

/// A boxed word: the interface (`pin`) stands out, the places around it
/// don't. A pin can be clicked (see [`other_end`]).
fn chip(ui: &mut Ui, text: egui::RichText, pin: bool) -> egui::Response {
    let visuals = ui.visuals();
    let fill = if pin { visuals.widgets.inactive.weak_bg_fill } else { visuals.faint_bg_color };
    let response = egui::Frame::new()
        .fill(fill)
        .stroke(visuals.widgets.noninteractive.bg_stroke)
        .corner_radius(3.0)
        .inner_margin(egui::Margin::symmetric(5, 1))
        .show(ui, |ui| ui.label(text))
        .response;
    if pin { response.interact(Sense::click()) } else { response }
}

/// The other end of a link, as boxes: where it is (`block › port`), led by
/// its workstream only when that isn't the selected block's (`here`).
/// Clicking the port (the bold box) asks to go to its block (`jump`).
fn other_end(ui: &mut Ui, end: Option<End<'_>>, here: &str, jump: &RefCell<Option<String>>) {
    let Some(end) = end else {
        ui.weak("?");
        return;
    };
    let place = (end.workstream != here).then_some(end.workstream);
    let segments: Vec<&str> = place.into_iter().chain(end.path.split('/').filter(|s| !s.is_empty())).collect();
    let last = segments.len().saturating_sub(1);
    for (n, segment) in segments.iter().enumerate() {
        if n > 0 {
            ui.weak("›");
        }
        let text = egui::RichText::new(fold_params(segment).0);
        if n < last {
            chip(ui, text, false);
            continue;
        }
        let block = if end.block_path.is_empty() { "the workstream's root" } else { end.block_path };
        let response = chip(ui, text.strong(), true)
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(format!("Go to {block}"));
        if response.clicked() {
            *jump.borrow_mut() = Some(end.block.to_owned());
        }
    }
}

fn draw_pin(
    painter: &egui::Painter,
    words: &CanvasText,
    pin: &PinBox,
    interface: &InterfaceNode,
    text: Color32,
    weak: Color32,
) {
    let color = if interface.knob { weak } else { type_color(&interface.type_name) };
    let mailbox = interface.kind == "inbox" || interface.kind == "outbox";
    if mailbox {
        painter.rect_filled(Rect::from_center_size(pin.pos, Vec2::splat(PIN * 2.0)), 1.0, color);
    } else if interface.knob {
        painter.circle_stroke(pin.pos, PIN, Stroke::new(1.5, color));
    } else {
        painter.circle_filled(pin.pos, PIN, color);
    }
    let (offset, align) = if pin.input {
        (vec2(PIN + 5.0, 0.0), Align2::LEFT_CENTER)
    } else {
        (vec2(-PIN - 5.0, 0.0), Align2::RIGHT_CENTER)
    };
    words.text(
        pin.pos + offset,
        align,
        fold_params(&interface.label).0,
        FontId::proportional(12.0),
        if interface.knob { weak } else { text },
    );
}

/// Text on the zoomable canvas, kept sharp at any zoom.
///
/// `egui::Scene` zooms by scaling the finished shapes of its layer, text
/// included: glyphs rasterised for zoom 1 get stretched (blurry zoomed in,
/// smeared zoomed out). So the canvas's text isn't drawn there. Each piece
/// is laid out at its *zoomed* size and placed through the scene's
/// transform on a layer of its own, with no transform, drawn right above
/// the scene's: the glyphs are rasterised for the pixels they cover.
///
/// Tiny text (zoomed far out) is still drawn, the old way: laid out at
/// zoom 1 on the scene's own layer and shrunk with it. Sharpness doesn't
/// matter at that size, and its proportions stay exact (rounding a
/// one-pixel font size would make it much wider or narrower).
struct CanvasText {
    painter: egui::Painter,
    /// The scene's own painter (transformed with it), for tiny text.
    scene: egui::Painter,
    /// Scene → screen (this frame's: the scene sets it before drawing).
    to_global: egui::emath::TSTransform,
}

impl CanvasText {
    /// For the scene whose content `scene` draws; `outer` is the layer the
    /// scene was shown in (the scene's layer is its sublayer; this one
    /// becomes the next, so it's drawn after it).
    fn new(scene: &Ui, outer: egui::LayerId) -> Self {
        let ctx = scene.ctx();
        let to_global = ctx.layer_transform_to_global(scene.layer_id()).unwrap_or_default();
        let layer = egui::LayerId::new(outer.order, scene.layer_id().id.with("enso-graph-text"));
        ctx.set_sublayer(outer, layer);
        let painter = egui::Painter::new(ctx.clone(), layer, to_global * scene.clip_rect());
        Self { painter, scene: scene.painter().clone(), to_global }
    }

    /// Like `Painter::text`, in scene coordinates.
    fn text(&self, pos: Pos2, align: Align2, text: impl ToString, font: FontId, color: Color32) {
        let size = font.size * self.to_global.scaling;
        if size < 6.0 {
            self.scene.text(pos, align, text, font, color);
            return;
        }
        // Whole points (halves when small), so zooming doesn't fill the
        // font atlas with a size per frame.
        let size = if size < 8.0 { (size * 2.0).round() / 2.0 } else { size.round() };
        self.painter.text(self.to_global * pos, align, text, FontId::new(size, font.family), color);
    }
}

fn draw_curve(painter: &egui::Painter, from: Pos2, to: Pos2, stroke: Stroke, dashed: bool) {
    let dx = ((to.x - from.x).abs() * 0.5).max(40.0);
    let curve = CubicBezierShape::from_points_stroke(
        [from, from + vec2(dx, 0.0), to - vec2(dx, 0.0), to],
        false,
        Color32::TRANSPARENT,
        stroke,
    );
    if dashed {
        painter.extend(Shape::dashed_line(&curve.flatten(Some(0.5)), stroke, 6.0, 4.0));
    } else {
        painter.add(curve);
    }
}

fn interface_tooltip(i: &InterfaceNode) -> String {
    let mut tip = format!("{} ({})\n{}\nmerge: {}", i.path, i.kind, i.type_name, i.merge);
    if i.knob {
        tip.push_str("\nunconnected input: a knob");
    }
    if !i.exposed {
        tip.push_str("\nprivate (not exposed by the root)");
    }
    tip.push_str(&format!("\nid: {}", i.id));
    tip
}

/// An interface kind's icon (VS Code's: see [`crate::icons`]).
fn kind_symbol(kind: &str) -> char {
    use crate::icons::*;
    match kind {
        "in" => SIGN_IN,
        "out" => SIGN_OUT,
        "inbox" => MAIL,
        "outbox" => SEND,
        _ => '?',
    }
}

/// A block's icon, as VS Code's sidebar shows it: a workstream (its root:
/// the workstream's own icon), a composite, or a leaf.
fn block_icon(block: &BlockNode, ws: Option<&WorkstreamGraph>) -> char {
    use crate::icons::*;
    if block.parent.is_none() {
        ws.map_or(SERVER_PROCESS, |ws| workstream(ws.icon.as_deref(), ws.realtime))
    } else if !block.children.is_empty() {
        SYMBOL_NAMESPACE
    } else {
        SYMBOL_CLASS
    }
}

/// A block's display name: its label (a root's is its workstream's), or,
/// from engines that don't name roots, its type.
fn title(block: &BlockNode) -> String {
    if block.label.is_empty() { format!("{} (root)", short_type(&block.type_name)) } else { block.label.clone() }
}

/// `enso_audio::blocks::Gain` → `Gain`; `a::Events<b::MidiEvent>` →
/// `Events<MidiEvent>`: every path shortened to its last segment.
pub fn short_type(type_name: &str) -> String {
    let mut out = String::with_capacity(type_name.len());
    let mut token = String::new();
    let flush = |token: &mut String, out: &mut String| {
        out.push_str(token.rsplit("::").next().unwrap_or(token));
        token.clear();
    };
    for c in type_name.chars() {
        if c.is_alphanumeric() || c == '_' || c == ':' {
            token.push(c);
        } else {
            flush(&mut token, &mut out);
            out.push(c);
        }
    }
    flush(&mut token, &mut out);
    out
}

/// Generic types shown without their parameters: an ECS query's, delta's
/// or store's components make a name too long to read. The details list
/// the parameters on request.
const FOLDED: [&str; 3] = ["Query", "DatabaseDelta", "Store"];

/// `text` (a type name, shortened, or a label) with the parameters of every
/// [`FOLDED`] type left out, and the parameters of the first one, split:
/// `Query<(A, Option<B>)>` → (`Query`, [`A`, `Option<B>`]);
/// `Option<DatabaseDelta<(A, B)>>` → (`Option<DatabaseDelta>`, [`A`, `B`]). A single
/// tuple parameter is split into its elements. Anything else is unchanged.
pub fn fold_params(text: &str) -> (String, Option<Vec<String>>) {
    let chars: Vec<char> = text.chars().collect();
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == ':';
    let (mut out, mut parts) = (String::with_capacity(text.len()), None);
    let mut at = 0;
    while at < chars.len() {
        if !is_word(chars[at]) {
            out.push(chars[at]);
            at += 1;
            continue;
        }
        let start = at;
        while at < chars.len() && is_word(chars[at]) {
            at += 1;
        }
        let word: String = chars[start..at].iter().collect();
        out.push_str(&word);
        let name = word.rsplit("::").next().unwrap_or(&word);
        if !FOLDED.contains(&name) || chars.get(at) != Some(&'<') {
            continue;
        }
        // The matching `>` (`->`, in a `fn` type, isn't one).
        let mut depth = 0usize;
        let close = (at..chars.len()).find(|&j| {
            match chars[j] {
                '<' => depth += 1,
                '>' if j == 0 || chars[j - 1] != '-' => depth -= 1,
                _ => {}
            }
            depth == 0
        });
        let Some(close) = close else { continue }; // unbalanced: leave it as it is
        let inner: String = chars[at + 1..close].iter().collect();
        parts.get_or_insert_with(|| {
            let mut items = split_top_level(&inner);
            if let [only] = items.as_slice()
                && let Some(tuple) = only.strip_prefix('(').and_then(|t| t.strip_suffix(')'))
            {
                items = split_top_level(tuple);
            }
            items
        });
        at = close + 1;
    }
    (out, parts)
}

/// `a, B<c, d>, (e, f)` → `a`, `B<c, d>`, `(e, f)`: split at commas outside
/// any brackets, trimmed.
fn split_top_level(text: &str) -> Vec<String> {
    let (mut items, mut item, mut depth, mut previous) = (Vec::new(), String::new(), 0i32, ' ');
    for c in text.chars() {
        match c {
            '<' | '(' | '[' => depth += 1,
            '>' if previous != '-' => depth -= 1,
            ')' | ']' => depth -= 1,
            ',' if depth == 0 => {
                items.push(std::mem::take(&mut item).trim().to_owned());
                previous = c;
                continue;
            }
            _ => {}
        }
        item.push(c);
        previous = c;
    }
    items.push(item.trim().to_owned());
    items.retain(|i| !i.is_empty());
    items
}

/// A stable colour per type, so links carrying the same type look alike.
fn type_color(type_name: &str) -> Color32 {
    // FNV-1a: stable across runs and platforms.
    let hash = type_name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3));
    Hsva::new((hash % 360) as f32 / 360.0, 0.55, 0.9, 1.0).into()
}

// ---- layout (pure: no egui context needed, so it's unit-tested) ---------------------

#[derive(Debug)]
struct GraphLayout {
    lanes: Vec<LaneBox>,
    nodes: Vec<NodeBox>,
    edges: Vec<EdgeLine>,
    bounds: Rect,
}

impl Default for GraphLayout {
    fn default() -> Self {
        Self { lanes: Vec::new(), nodes: Vec::new(), edges: Vec::new(), bounds: Rect::NOTHING }
    }
}

#[derive(Debug)]
struct LaneBox {
    workstream: u32,
    title: String,
    rect: Rect,
    /// The title bar: click to open or close.
    header: Rect,
    expanded: bool,
    /// Begin, Parallel and End, in an open workstream with phases.
    bands: Vec<BandBox>,
}

#[derive(Debug)]
struct BandBox {
    title: &'static str,
    rect: Rect,
}

#[derive(Debug)]
struct NodeBox {
    block: String,
    #[cfg_attr(not(test), allow(dead_code))] // checked by the tests
    column: usize,
    rect: Rect,
    pins: Vec<PinBox>,
}

#[derive(Debug)]
struct PinBox {
    interface: String,
    input: bool,
    pos: Pos2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EdgeKind {
    Port,
    Mail,
    Engine,
}

#[derive(Debug)]
struct EdgeLine {
    from: Pos2,
    to: Pos2,
    kind: EdgeKind,
    type_name: String,
    from_block: Option<String>,
    to_block: Option<String>,
    /// Ends at a listener outside the engine (no inbox to point at).
    listener: bool,
}

fn is_input(kind: &str) -> bool {
    kind == "in" || kind == "inbox"
}

/// Blocks drawn as boxes: those doing work, not pure composites.
fn drawn(block: &BlockNode) -> bool {
    !block.interfaces.is_empty() || (block.children.is_empty() && block.parent.is_some())
}

/// The phases, in order, as the protocol names them, and their band titles.
const PHASES: [(&str, &str); 3] = [("begin", "Begin"), ("parallel", "Parallel"), ("end", "End")];

impl GraphLayout {
    fn new(graph: &EngineGraph, expanded: &HashSet<u32>) -> Self {
        let mut layout = GraphLayout::default();
        // Interface ID → (block ID, input?, type).
        let mut owner: HashMap<&str, (&str, &InterfaceNode)> = HashMap::new();
        for block in graph.workstreams.iter().flat_map(|w| &w.blocks) {
            for i in &block.interfaces {
                owner.insert(&i.id, (&block.id, i));
            }
        }
        // Where links end whose interface is in a collapsed lane: its title
        // bar (inputs on the left, outputs on the right).
        let mut anchors: HashMap<&str, Pos2> = HashMap::new();

        let mut top = 0.0;
        for ws in &graph.workstreams {
            let open = expanded.contains(&ws.id);
            let phased = ws.blocks.iter().any(|b| b.phase.is_some());
            let icon = crate::icons::workstream(ws.icon.as_deref(), ws.realtime);
            let realtime = if ws.realtime { " · real-time" } else { "" };
            let phases = if phased { " · begin → parallel → end" } else { "" };
            let lane_title = format!("{icon} {}{realtime} · {} blocks{phases}", ws.label, ws.blocks.len());
            let lane_top = top;

            if !open {
                let width = COLLAPSED_WIDTH.max(lane_title.chars().count() as f32 * CHAR + 6.0 * PAD);
                let rect = Rect::from_min_size(pos2(0.0, lane_top), vec2(width, LANE_TITLE + PAD));
                for block in &ws.blocks {
                    for i in &block.interfaces {
                        let pos = if is_input(&i.kind) { rect.left_center() } else { rect.right_center() };
                        anchors.insert(&i.id, pos);
                    }
                }
                layout.lanes.push(LaneBox {
                    workstream: ws.id,
                    title: lane_title,
                    rect,
                    header: rect,
                    expanded: false,
                    bands: Vec::new(),
                });
                top = rect.bottom() + LANE_GAP;
                continue;
            }

            let mut blocks: Vec<&BlockNode> = ws.blocks.iter().filter(|b| drawn(b)).collect();
            blocks.sort_by_key(|b| b.order);
            // Column = depth along port links, and never left of the
            // block's phase band. Execution order puts every source (and
            // every earlier phase) first, so one pass suffices.
            let rank = |b: &BlockNode| PHASES.iter().position(|(p, _)| b.phase.as_deref() == Some(*p));
            let mut column: HashMap<&str, usize> = HashMap::new();
            // Per phase: the first and last column used.
            let mut band_columns: [Option<(usize, usize)>; 3] = [None; 3];
            let mut next_band = 0;
            let mut current = None;
            for block in &blocks {
                let phase = rank(block);
                if phased && phase != current {
                    // A new band starts right of everything so far.
                    next_band = column.values().max().map_or(0, |c| c + 1);
                    current = phase;
                }
                let depth = ws
                    .links
                    .iter()
                    .filter(|l| block.interfaces.iter().any(|i| i.id == l.to))
                    .filter_map(|l| column.get(owner.get(l.from.as_str())?.0).map(|c| c + 1))
                    .max()
                    .unwrap_or(0)
                    .max(if phased { next_band } else { 0 });
                column.insert(&block.id, depth);
                if let Some(p) = phase {
                    let band = band_columns[p].get_or_insert((depth, depth));
                    *band = (band.0.min(depth), band.1.max(depth));
                }
            }
            // An empty phase still gets a (narrow) band, so Begin and End
            // always show.
            let mut columns = column.values().max().map_or(0, |c| c + 1);
            if phased {
                for p in 0..3 {
                    if band_columns[p].is_none() {
                        let at = band_columns[..p].iter().flatten().map(|b| b.1 + 1).max().unwrap_or(0);
                        // Shift later columns right to make room.
                        for c in column.values_mut() {
                            if *c >= at {
                                *c += 1;
                            }
                        }
                        for band in band_columns.iter_mut().flatten() {
                            if band.0 >= at {
                                *band = (band.0 + 1, band.1 + 1);
                            }
                        }
                        band_columns[p] = Some((at, at));
                        columns += 1;
                    }
                }
            }
            let width = |b: &BlockNode| {
                let label = |i: &InterfaceNode| fold_params(&i.label).0.chars().count();
                let longest_in = b.interfaces.iter().filter(|i| is_input(&i.kind)).map(label).max();
                let longest_out = b.interfaces.iter().filter(|i| !is_input(&i.kind)).map(label).max();
                let pins = (longest_in.unwrap_or(0) + longest_out.unwrap_or(0)) as f32 * CHAR + 50.0;
                let type_name = fold_params(&short_type(&b.type_name)).0;
                let header = (title(b).len() + 2).max(type_name.chars().count() + 5) as f32 * CHAR + 2.0 * PAD;
                pins.max(header).max(MIN_WIDTH)
            };
            let mut column_width = vec![if phased { 60.0f32 } else { 0.0 }; columns];
            for b in &blocks {
                column_width[column[b.id.as_str()]] = column_width[column[b.id.as_str()]].max(width(b));
            }
            let mut column_x = Vec::with_capacity(columns);
            let mut x = PAD * 2.0;
            for w in &column_width {
                column_x.push(x);
                x += w + COLUMN_GAP;
            }

            let blocks_top = lane_top + LANE_TITLE + PAD + if phased { BAND_TITLE } else { 0.0 };
            let mut column_y = vec![blocks_top; columns];
            for b in &blocks {
                let c = column[b.id.as_str()];
                let inputs: Vec<&InterfaceNode> = b.interfaces.iter().filter(|i| is_input(&i.kind)).collect();
                let outputs: Vec<&InterfaceNode> = b.interfaces.iter().filter(|i| !is_input(&i.kind)).collect();
                let rows = inputs.len().max(outputs.len()) as f32;
                let rect = Rect::from_min_size(
                    pos2(column_x[c], column_y[c]),
                    vec2(column_width[c], HEADER + rows * ROW + PAD),
                );
                column_y[c] = rect.bottom() + NODE_GAP;
                let pin = |(row, i): (usize, &&InterfaceNode), input: bool| PinBox {
                    interface: i.id.clone(),
                    input,
                    pos: pos2(
                        if input { rect.left() } else { rect.right() },
                        rect.top() + HEADER + (row as f32 + 0.5) * ROW,
                    ),
                };
                let mut pins: Vec<PinBox> = inputs.iter().enumerate().map(|p| pin(p, true)).collect();
                pins.extend(outputs.iter().enumerate().map(|p| pin(p, false)));
                layout.nodes.push(NodeBox { block: b.id.clone(), column: c, rect, pins });
            }
            let lane_bottom = column_y.iter().copied().fold(lane_top + LANE_TITLE + 40.0, f32::max);
            let right = x.max(MIN_WIDTH + 4.0 * PAD) - COLUMN_GAP + 2.0 * PAD;
            let rect = Rect::from_min_max(pos2(0.0, lane_top), pos2(right.max(COLLAPSED_WIDTH), lane_bottom));
            let bands = band_columns
                .iter()
                .zip(PHASES)
                .filter_map(|(columns, (_, name))| {
                    let (first, last) = (*columns)?;
                    let left = column_x[first] - PAD * 1.5;
                    let right = column_x[last] + column_width[last] + PAD * 1.5;
                    let rect = Rect::from_min_max(pos2(left, lane_top + LANE_TITLE), pos2(right, lane_bottom - PAD));
                    Some(BandBox { title: name, rect })
                })
                .collect();
            layout.lanes.push(LaneBox {
                workstream: ws.id,
                title: lane_title,
                header: Rect::from_min_size(rect.min, vec2(rect.width(), LANE_TITLE)),
                rect,
                expanded: true,
                bands,
            });
            top = lane_bottom + LANE_GAP;
        }

        let pins: HashMap<&str, (Pos2, &str)> = layout
            .nodes
            .iter()
            .flat_map(|n| n.pins.iter().map(move |p| (p.interface.as_str(), (p.pos, n.block.as_str()))))
            .collect();
        let mut edge = |from: &str, to: Option<&str>, kind: EdgeKind| {
            // An end in an open lane is its pin; in a closed one, the lane's
            // title bar. A link with both ends in the same closed lane
            // isn't drawn.
            let start = pins.get(from).map(|&(p, b)| (p, Some(b))).or_else(|| Some((*anchors.get(from)?, None)));
            let Some((start, from_block)) = start else { return };
            let end = to.and_then(|to| pins.get(to).map(|&(p, b)| (p, Some(b))).or_else(|| Some((*anchors.get(to)?, None))));
            if from_block.is_none() && end.is_some_and(|(p, b)| b.is_none() && p.y == start.y) {
                return;
            }
            if from_block.is_none() && to.is_none() {
                return; // a listener on a closed lane
            }
            let type_name = owner.get(from).map(|(_, i)| i.type_name.clone()).unwrap_or_default();
            layout.edges.push(EdgeLine {
                from: start,
                to: end.map_or(start + vec2(60.0, 0.0), |(p, _)| p),
                kind,
                type_name,
                from_block: from_block.map(str::to_owned),
                to_block: end.and_then(|(_, b)| b.map(str::to_owned)),
                listener: to.is_none(),
            });
        };
        for ws in &graph.workstreams {
            for l in &ws.links {
                edge(&l.from, Some(&l.to), EdgeKind::Port);
            }
            for l in &ws.mail_links {
                edge(&l.from, Some(&l.to), EdgeKind::Mail);
            }
        }
        for l in &graph.mail_links {
            edge(&l.from, l.to.as_deref(), EdgeKind::Engine);
        }

        layout.bounds = layout.lanes.iter().map(|l| l.rect).reduce(|a, b| a.union(b)).unwrap_or(Rect::NOTHING);
        layout
    }
}

#[cfg(test)]
mod tests {
    use enso_protocol::{EngineMailLink, Link, WorkstreamGraph};

    use super::*;

    fn interface(id: &str, kind: &str) -> InterfaceNode {
        InterfaceNode {
            id: id.into(),
            label: id.into(),
            path: id.into(),
            kind: kind.into(),
            type_name: "f32".into(),
            merge: "single".into(),
            exposed: true,
            knob: false,
            schema: None,
            provides: None,
            requests: None,
        }
    }

    fn block(id: &str, parent: Option<&str>, order: usize, interfaces: Vec<InterfaceNode>) -> BlockNode {
        BlockNode {
            id: id.into(),
            label: id.into(),
            path: id.into(),
            type_name: format!("crate::{id}"),
            parent: parent.map(Into::into),
            children: Vec::new(),
            order,
            interfaces,
            phase: None,
        }
    }

    /// root → (a → b), plus a second workstream `c` mailed from b.
    fn graph() -> EngineGraph {
        let mut root = block("root", None, 0, Vec::new());
        root.children = vec!["a".into(), "b".into()];
        let a = block("a", Some("root"), 1, vec![interface("a.out", "out")]);
        let b = block("b", Some("root"), 2, vec![interface("b.in", "in"), interface("b.level", "outbox")]);
        let c = block("c", None, 0, vec![interface("c.level", "inbox")]);
        let lane = |id, label: &str, blocks, links| WorkstreamGraph {
            id,
            label: label.into(),
            icon: None,
            realtime: false,
            root: "root".into(),
            blocks,
            links,
            mail_links: Vec::new(),
        };
        EngineGraph {
            revision: 1,
            workstreams: vec![
                lane(0, "audio", vec![root, a, b], vec![Link { from: "a.out".into(), to: "b.in".into(), by_tag: false }]),
                lane(1, "render", vec![c], Vec::new()),
            ],
            mail_links: vec![
                EngineMailLink { from: "b.level".into(), to: Some("c.level".into()), by_tag: false },
                EngineMailLink { from: "b.level".into(), to: None, by_tag: false },
            ],
            unresolved_tags: Vec::new(),
        }
    }

    fn all_open(graph: &EngineGraph) -> HashSet<u32> {
        graph.workstreams.iter().map(|w| w.id).collect()
    }

    /// Zoomed in, the canvas's text is laid out at its zoomed size (sharp),
    /// not laid out at zoom 1 and stretched by the scene's transform.
    #[test]
    fn canvas_text_is_laid_out_at_the_zoomed_size() {
        let graph = graph();
        let mut view = GraphView::new();
        view.set_graph(graph.clone());
        for ws in &graph.workstreams {
            view.set_expanded(ws.id, true);
        }
        // An 800×600 view of a 400×300 part of the scene: zoom 2.
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        view.scene_rect = Rect::from_center_size(view.layout.bounds.center(), vec2(400.0, 300.0));
        view.fit = false;

        let ctx = egui::Context::default();
        let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
        let mut output = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| view.show(ui));
        });
        output.textures_delta.clear();

        let sizes: Vec<f32> = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                Shape::Text(text) => text.galley.job.sections.first().map(|s| s.format.font_id.size),
                _ => None,
            })
            .collect();
        assert!(!sizes.is_empty(), "the canvas drew no text");
        // The smallest canvas text is 11 pt: doubled, 22.
        assert!(sizes.iter().all(|&size| size >= 22.0), "text laid out at zoom 1: {sizes:?}");
    }

    /// Zoomed far out, no text disappears: tiny text is shrunk with the
    /// scene instead of laid out at a pixel or two.
    #[test]
    fn zoomed_far_out_every_text_is_still_drawn() {
        let graph = graph();
        let count_texts = |zoom: f32| {
            let mut view = GraphView::new();
            view.set_graph(graph.clone());
            for ws in &graph.workstreams {
                view.set_expanded(ws.id, true);
            }
            let screen = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
            view.scene_rect = Rect::from_center_size(view.layout.bounds.center(), screen.size() / zoom);
            view.fit = false;
            let ctx = egui::Context::default();
            let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| view.show(ui));
            });
            output.textures_delta.clear();
            output.shapes.iter().filter(|c| matches!(c.shape, Shape::Text(_))).count()
        };
        let normal = count_texts(1.0);
        assert!(normal > 0);
        assert_eq!(count_texts(0.15), normal, "text went missing zoomed out");
    }

    #[test]
    fn layout_columns_lanes_and_edges() {
        let graph = graph();
        let layout = GraphLayout::new(&graph, &all_open(&graph));
        let node = |id: &str| layout.nodes.iter().find(|n| n.block == id).unwrap();
        // The pure composite root isn't a box; the root of `render` is (it
        // has interfaces).
        assert_eq!(layout.nodes.len(), 3);
        assert!(layout.nodes.iter().all(|n| n.block != "root"));
        assert_eq!((node("a").column, node("b").column), (0, 1));
        assert!(node("a").rect.right() < node("b").rect.left());
        assert_eq!(layout.lanes.len(), 2);
        assert!(layout.lanes[0].rect.bottom() < layout.lanes[1].rect.top());
        assert!(layout.lanes[1].rect.contains_rect(node("c").rect));

        let kinds: Vec<EdgeKind> = layout.edges.iter().map(|e| e.kind).collect();
        assert_eq!(kinds, [EdgeKind::Port, EdgeKind::Engine, EdgeKind::Engine]);
        // The port link runs from a's output pin (right edge) to b's input (left edge).
        let port = &layout.edges[0];
        assert_eq!((port.from.x, port.to.x), (node("a").rect.right(), node("b").rect.left()));
        assert!(layout.edges[2].listener);
        assert!(layout.bounds.contains_rect(node("c").rect));
    }

    #[test]
    fn lanes_start_closed_and_links_end_at_their_title() {
        let layout = GraphLayout::new(&graph(), &HashSet::new());
        // No boxes, just two title bars.
        assert!(layout.nodes.is_empty());
        assert_eq!(layout.lanes.len(), 2);
        assert!(layout.lanes.iter().all(|l| !l.expanded && l.header == l.rect));
        // The in-lane port link isn't drawn; the engine's mail link runs
        // between the two title bars (the listener has nowhere to go).
        assert_eq!(layout.edges.len(), 1);
        let edge = &layout.edges[0];
        assert_eq!(edge.kind, EdgeKind::Engine);
        assert_eq!(edge.from, layout.lanes[0].rect.right_center());
        assert_eq!(edge.to, layout.lanes[1].rect.left_center());

        // Opening one: its blocks appear, the mail link starts at b's pin.
        let layout = GraphLayout::new(&graph(), &HashSet::from([0]));
        assert_eq!(layout.nodes.len(), 2);
        assert!(layout.edges.iter().any(|e| e.kind == EdgeKind::Engine && e.from_block.as_deref() == Some("b")));
    }

    /// One workstream with phases: begin (a leaf), work (x → y), end (a leaf).
    fn phased() -> EngineGraph {
        let mut root = block("root", None, 0, Vec::new());
        root.children = vec!["begin".into(), "parallel".into(), "end".into()];
        let phase = |mut b: BlockNode, p: &str| {
            b.phase = Some(p.into());
            b
        };
        let begin = phase(block("begin", Some("root"), 1, vec![interface("begin.tick", "out")]), "begin");
        let mut work = phase(block("parallel", Some("root"), 2, Vec::new()), "parallel");
        work.children = vec!["x".into(), "y".into()];
        let x = phase(block("x", Some("parallel"), 3, vec![interface("x.in", "in"), interface("x.out", "out")]), "parallel");
        let y = phase(block("y", Some("parallel"), 4, vec![interface("y.in", "in")]), "parallel");
        let end = phase(block("end", Some("root"), 5, Vec::new()), "end");
        let link = |from: &str, to: &str| Link { from: from.into(), to: to.into(), by_tag: true };
        EngineGraph {
            revision: 1,
            workstreams: vec![WorkstreamGraph {
                id: 7,
                label: "render".into(),
                icon: Some("device-camera-video".into()),
                realtime: false,
                root: "root".into(),
                blocks: vec![root, begin, work, x, y, end],
                links: vec![link("begin.tick", "x.in"), link("x.out", "y.in")],
                mail_links: Vec::new(),
            }],
            mail_links: Vec::new(),
            unresolved_tags: Vec::new(),
        }
    }

    #[test]
    fn phases_are_bands_begin_work_end() {
        let layout = GraphLayout::new(&phased(), &HashSet::from([7]));
        let lane = &layout.lanes[0];
        let titles: Vec<&str> = lane.bands.iter().map(|b| b.title).collect();
        assert_eq!(titles, ["Begin", "Parallel", "End"]);
        let node = |id: &str| layout.nodes.iter().find(|n| n.block == id).unwrap();
        // Each phase's blocks sit inside its band, bands left to right.
        assert!(lane.bands[0].rect.contains_rect(node("begin").rect));
        assert!(lane.bands[1].rect.contains_rect(node("x").rect));
        assert!(lane.bands[1].rect.contains_rect(node("y").rect));
        assert!(lane.bands[2].rect.contains_rect(node("end").rect));
        assert!(lane.bands[0].rect.right() < lane.bands[1].rect.left());
        assert!(lane.bands[1].rect.right() < lane.bands[2].rect.left());
        assert!(lane.rect.contains_rect(lane.bands[2].rect));
        assert!(lane.title.contains("begin → parallel → end"));
    }

    #[test]
    fn short_type_names() {
        assert_eq!(short_type("enso_audio::blocks::synth::TestSynth"), "TestSynth");
        assert_eq!(short_type("enso_block::Events<enso_core::midi::MidiEvent>"), "Events<MidiEvent>");
        assert_eq!(short_type("f32"), "f32");
        assert_eq!(short_type("(f32, alloc::vec::Vec<u8>)"), "(f32, Vec<u8>)");
    }

    #[test]
    fn queries_and_deltas_are_shown_without_their_parameters() {
        let parts = |items: &[&str]| Some(items.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(
            fold_params("Query<(RenderSceneGlobals, Option<MaterialValues>)>"),
            ("Query".to_owned(), parts(&["RenderSceneGlobals", "Option<MaterialValues>"]))
        );
        assert_eq!(
            fold_params(&short_type("core::option::Option<enso_ecs::delta::DatabaseDelta<(a::Transform, b::Pose)>>")),
            ("Option<DatabaseDelta>".to_owned(), parts(&["Transform", "Pose"]))
        );
        assert_eq!(fold_params("Query<(Position,)>"), ("Query".to_owned(), parts(&["Position"])));
        assert_eq!(fold_params("Store<RenderSceneGlobals>"), ("Store".to_owned(), parts(&["RenderSceneGlobals"])));
        assert_eq!(fold_params("Events<MidiEvent>"), ("Events<MidiEvent>".to_owned(), None), "others keep theirs");
        assert_eq!(fold_params("QueryView<A>"), ("QueryView<A>".to_owned(), None), "whole words only");
        assert_eq!(fold_params("Query<(fn() -> A, B)>").1, parts(&["fn() -> A", "B"]));
        assert_eq!(fold_params("Query<(A, B"), ("Query<(A, B".to_owned(), None), "unbalanced: unchanged");
    }

    #[test]
    fn a_clicked_type_opens_its_outermost_path_or_past_wrappers() {
        let query = "enso_ecs::query::Query<(enso_visual::scene::RenderSceneGlobals, core::option::Option<x::Values>)>";
        assert_eq!(source_type(query, false).as_deref(), Some("enso_ecs::query::Query"));
        assert_eq!(source_type("core::option::Option<x::Values>", true).as_deref(), Some("x::Values"));
        assert_eq!(source_type("enso_ecs::query::With<x::Frozen>", true).as_deref(), Some("x::Frozen"));
        // The asset section's wrappers: what they hold, on the line too.
        let assets = "enso_ecs::query::Assets<enso_ecs::scene::SceneBackend>";
        assert_eq!(source_type(assets, false).as_deref(), Some("enso_ecs::scene::SceneBackend"));
        let store = "enso_ecs::store::AssetStore<x::Backend>";
        assert_eq!(source_type(store, false).as_deref(), Some("x::Backend"));
        assert_eq!(source_type("f32", false), None, "a primitive has no source here");
        assert_eq!(source_type("(f32, bool)", false), None);
        // The standard library's wrappers are looked past, `dyn` too.
        assert_eq!(source_type("core::option::Option<x::Values>", false).as_deref(), Some("x::Values"));
        let window = "core::option::Option<alloc::sync::Arc<dyn enso_engine::window::NativeWindow>>";
        assert_eq!(source_type(window, false).as_deref(), Some("enso_engine::window::NativeWindow"));
        assert_eq!(source_type("alloc::vec::Vec<alloc::boxed::Box<x::Node>>", false).as_deref(), Some("x::Node"));
        // Nothing left to open: not a link.
        assert_eq!(source_type("core::option::Option<f32>", false), None);
        assert_eq!(source_type("alloc::string::String", false), None);
    }
}

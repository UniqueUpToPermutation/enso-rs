//! # enso-webview
//!
//! The compute-graph viewer that runs in the VS Code extension's webview,
//! compiled to WebAssembly. Build it with `cargo xtask webview`.
//!
//! ```text
//!   enso ──TCP──▶ extension.js ──postMessage──▶ webview JS ──receive(json)──▶ Inspector (this crate)
//!                      ▲                                                          │
//!                      └────────────── post(json) (e.g. request_snapshot) ◀───────┘
//! ```
//!
//! Two apps, picked by the page (`EnsoView.start(canvas, post, app)`):
//! the graph [`Inspector`] and the [`ContentBrowser`] (a project's
//! content, with a property inspector for its build settings).
//!
//! [`Inspector`] is the whole graph UI (tree, graph, details) and its message
//! handling. The three panes are dockable tabs (egui_dock): drag a tab to
//! split, stack or float it; "Reset layout" puts them back. It's ordinary egui code, the same on every target, so it's
//! tested natively. The `web` module (WebAssembly only) wraps it in an
//! eframe web app and exposes it to JavaScript as `EnsoView`.

pub mod content;
pub mod history;
#[cfg(target_arch = "wasm32")]
mod web;

pub use content::ContentBrowser;

use egui_dock::{DockArea, DockState, NodeIndex, TabViewer};
use enso_protocol::{EngineGraph, HostMessage};
use enso_ui::GraphView;
use serde::Deserialize;

/// What the web wrapper needs of an app: messages in, messages out, a UI.
pub trait WebApp {
    /// One JSON message from the extension.
    fn receive(&mut self, json: &str);
    /// JSON messages for the extension since the last call.
    fn take_outgoing(&mut self) -> Vec<String>;
    fn ui(&mut self, ui: &mut egui::Ui);
    /// Where things can be dropped (rect in points → folder), from the
    /// last frame. Most specific first.
    fn drop_zones(&self) -> Vec<(egui::Rect, String)> {
        Vec::new()
    }
    /// A drag from outside is at this point (`None`: it left or dropped).
    fn set_drag_hover(&mut self, _pos: Option<egui::Pos2>) {}
}

impl WebApp for Inspector {
    fn receive(&mut self, json: &str) {
        Inspector::receive(self, json);
    }
    fn take_outgoing(&mut self) -> Vec<String> {
        Inspector::take_outgoing(self)
    }
    fn ui(&mut self, ui: &mut egui::Ui) {
        Inspector::ui(self, ui);
    }
}

impl WebApp for ContentBrowser {
    fn receive(&mut self, json: &str) {
        ContentBrowser::receive(self, json);
    }
    fn take_outgoing(&mut self) -> Vec<String> {
        ContentBrowser::take_outgoing(self)
    }
    fn ui(&mut self, ui: &mut egui::Ui) {
        ContentBrowser::ui(self, ui);
    }
    fn drop_zones(&self) -> Vec<(egui::Rect, String)> {
        ContentBrowser::drop_zones(self)
    }
    fn set_drag_hover(&mut self, pos: Option<egui::Pos2>) {
        ContentBrowser::set_drag_hover(self, pos);
    }
}

/// The app called `name` (`"graph"` or `"content"`; anything else: the graph).
pub fn app(name: &str) -> Box<dyn WebApp> {
    match name {
        "content" => Box::new(ContentBrowser::new()),
        _ => Box::new(Inspector::new()),
    }
}

/// What the extension posts to the webview: the client's own messages
/// (`hello`, `snapshot`), forwarded unchanged, plus a few of its own.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ViewMessage {
    Hello {
        app: String,
        pid: u32,
    },
    Snapshot {
        engine: EngineGraph,
    },
    /// The enso process went away (the last graph stays on screen).
    Disconnected,
    /// Select a block (clicked in VS Code's sidebar tree).
    Select {
        block: String,
    },
    #[serde(other)]
    Unknown,
}

/// The inspector's panes, each a dockable tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    /// Workstreams and their blocks, as a tree.
    Workstreams,
    /// The graph canvas.
    Graph,
    /// The selected block's interfaces and links.
    Details,
}

impl Pane {
    fn title(self) -> &'static str {
        match self {
            Pane::Workstreams => "Workstreams",
            Pane::Graph => "Graph",
            Pane::Details => "Details",
        }
    }
}

/// The default arrangement: tree | graph | details, graph widest.
fn default_layout() -> DockState<Pane> {
    let mut dock = DockState::new(vec![Pane::Graph]);
    let surface = dock.main_surface_mut();
    // Each split keeps `fraction` of the node for the old pane (the graph).
    let [graph, _tree] = surface.split_left(NodeIndex::root(), 0.2, vec![Pane::Workstreams]);
    surface.split_right(graph, 0.72, vec![Pane::Details]);
    dock
}

/// Draws each pane's tab; borrows the view for one frame.
struct Panes<'a> {
    view: &'a mut GraphView,
}

impl TabViewer for Panes<'_> {
    type Tab = Pane;

    fn id(&mut self, pane: &mut Pane) -> egui::Id {
        egui::Id::unique(("enso-inspector-pane", pane.title()))
    }

    fn title(&mut self, pane: &mut Pane) -> egui::WidgetText {
        pane.title().into()
    }

    fn ui(&mut self, ui: &mut egui::Ui, pane: &mut Pane) {
        match pane {
            Pane::Workstreams => self.view.show_tree(ui),
            Pane::Graph => self.view.show(ui),
            Pane::Details => self.view.show_details(ui),
        }
    }

    // Panes can be moved but not closed: there would be no way to get one
    // back short of "Reset layout".
    fn is_closeable(&self, _pane: &Pane) -> bool {
        false
    }

    // The graph pans and zooms itself; the others scroll vertically.
    fn scroll_bars(&self, pane: &Pane) -> [bool; 2] {
        [false, *pane != Pane::Graph]
    }
}

/// The inspector UI and its state.
pub struct Inspector {
    view: GraphView,
    /// Where the panes are (tabs, splits, floating windows).
    dock: DockState<Pane>,
    /// (app, pid) from `hello`.
    peer: Option<(String, u32)>,
    connected: bool,
    /// JSON messages for the extension (forwarded to enso when they're
    /// protocol messages).
    outgoing: Vec<String>,
    error: Option<String>,
}

// Written by hand: `DockState` has no `Default`.
impl Default for Inspector {
    fn default() -> Self {
        Self {
            view: GraphView::default(),
            dock: default_layout(),
            peer: None,
            connected: false,
            outgoing: Vec::new(),
            error: None,
        }
    }
}

impl Inspector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Where the panes are (for tests and layout persistence).
    pub fn dock(&self) -> &DockState<Pane> {
        &self.dock
    }

    /// Put the panes back in their default places.
    pub fn reset_layout(&mut self) {
        self.dock = default_layout();
    }

    /// Handle one message from the extension. Bad input is shown, never
    /// fatal.
    pub fn receive(&mut self, json: &str) {
        match serde_json::from_str::<ViewMessage>(json) {
            Ok(ViewMessage::Hello { app, pid }) => {
                self.peer = Some((app, pid));
                self.connected = true;
            }
            Ok(ViewMessage::Snapshot { engine }) => {
                self.connected = true;
                self.error = None;
                self.view.set_graph(engine);
            }
            Ok(ViewMessage::Disconnected) => self.connected = false,
            Ok(ViewMessage::Select { block }) => self.view.select(&block),
            Ok(ViewMessage::Unknown) => {}
            Err(err) => self.error = Some(format!("couldn't read a message: {err}")),
        }
    }

    /// Messages for the extension since the last call.
    pub fn take_outgoing(&mut self) -> Vec<String> {
        std::mem::take(&mut self.outgoing)
    }

    pub fn view(&self) -> &GraphView {
        &self.view
    }

    fn request_snapshot(&mut self) {
        // Serialising a unit variant can't fail.
        if let Ok(json) = serde_json::to_string(&HostMessage::RequestSnapshot) {
            self.outgoing.push(json);
        }
    }

    /// The whole UI: toolbar, then the docked panes (by default tree on
    /// the left, graph, details on the right).
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("toolbar").show(ui, |ui| {
            ui.horizontal(|ui| {
                match &self.peer {
                    Some((app, pid)) => ui.strong(format!("{app} · pid {pid}")),
                    None => ui.strong("enso"),
                };
                if !self.connected && self.peer.is_some() {
                    ui.colored_label(ui.visuals().warn_fg_color, "disconnected: showing the last snapshot");
                }
                if let Some(graph) = self.view.graph() {
                    let blocks: usize = graph.workstreams.iter().map(|w| w.blocks.len()).sum();
                    ui.separator();
                    ui.label(format!(
                        "{} workstream(s) · {blocks} blocks · revision {}",
                        graph.workstreams.len(),
                        graph.revision
                    ));
                }
                if let Some(err) = &self.error {
                    ui.colored_label(ui.visuals().error_fg_color, err);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Refresh").on_hover_text("Ask enso for a fresh snapshot").clicked() {
                        self.request_snapshot();
                    }
                    if ui.button("Fit").on_hover_text("Show the whole graph").clicked() {
                        self.view.fit();
                    }
                    if ui.button("Reset layout").on_hover_text("Put the panes back where they started").clicked() {
                        self.reset_layout();
                    }
                });
            });
        });
        // No margin (the dock paints its own tab bars), but a fill: tabs
        // have rounded corners, and on the web the canvas behind them clears
        // to black, which would show through.
        let fill = egui::Frame::NONE.fill(ui.visuals().panel_fill);
        egui::CentralPanel::default().frame(fill).show(ui, |ui| {
            DockArea::new(&mut self.dock)
                .id(egui::Id::unique("enso-inspector-dock"))
                .show_leaf_collapse_buttons(false)
                .show_leaf_close_all_buttons(false)
                .show_inside(ui, &mut Panes { view: &mut self.view });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SNAPSHOT: &str = r#"{"type":"snapshot","engine":{"revision":3,"mail_links":[],"workstreams":[
        {"id":0,"label":"audio","realtime":true,"root":"r","links":[],"mail_links":[],"blocks":[
          {"id":"r","label":"","path":"","type_name":"x::Root","parent":null,"children":["g"],"order":0,"interfaces":[]},
          {"id":"g","label":"gain","path":"gain","type_name":"x::Gain","parent":"r","children":[],"order":1,
           "interfaces":[{"id":"g:01","label":"level","path":"gain/level","kind":"in","type_name":"f32",
                          "merge":"single","exposed":true,"knob":true}]}]}]}}"#;

    #[test]
    fn handles_messages() {
        let mut inspector = Inspector::new();
        inspector.receive(r#"{"type":"hello","protocol":1,"app":"enso","pid":42}"#);
        assert_eq!(inspector.peer, Some(("enso".into(), 42)));
        inspector.receive(SNAPSHOT);
        assert_eq!(inspector.view().graph().unwrap().revision, 3);
        inspector.receive(r#"{"type":"select","block":"g"}"#);
        assert_eq!(inspector.view().selected(), Some("g"));
        inspector.receive(r#"{"type":"disconnected"}"#);
        assert!(!inspector.connected);
        // Unknown messages are ignored; broken ones are reported, not fatal.
        inspector.receive(r#"{"type":"something_new"}"#);
        assert!(inspector.error.is_none());
        inspector.receive("{");
        assert!(inspector.error.is_some());
        assert_eq!(inspector.view().graph().unwrap().revision, 3);
    }

    #[test]
    fn refresh_asks_enso() {
        let mut inspector = Inspector::new();
        inspector.request_snapshot();
        assert_eq!(inspector.take_outgoing(), [r#"{"type":"request_snapshot"}"#]);
        assert!(inspector.take_outgoing().is_empty());
    }

    /// Default layout: tree left, graph in the middle and widest, details
    /// right; and "Reset layout" restores it after a pane moves.
    #[test]
    fn default_layout() {
        let ctx = egui::Context::default();
        let input = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 700.0))),
            ..Default::default()
        };
        let mut inspector = Inspector::new();
        inspector.receive(SNAPSHOT);
        // Rects are laid out by the first frame, settled by the second.
        for _ in 0..2 {
            ctx.run_ui(input(), |ui| inspector.ui(ui)).textures_delta.clear();
        }
        let rect_of = |dock: &DockState<Pane>, pane| {
            dock.iter_all_nodes()
                .find(|(_, node)| node.tabs().is_some_and(|tabs| tabs.contains(&pane)))
                .and_then(|(_, node)| node.rect())
                .unwrap()
        };
        let dock = inspector.dock();
        let [tree, graph, details] = [Pane::Workstreams, Pane::Graph, Pane::Details].map(|p| rect_of(dock, p));
        assert!(tree.center().x < graph.center().x && graph.center().x < details.center().x);
        assert!(graph.width() > tree.width() && graph.width() > details.width(), "{tree:?} {graph:?} {details:?}");

        // Move the details pane into the graph's tab group, then reset.
        let surface = inspector.dock.main_surface_mut();
        let details = surface.find_tab(&Pane::Details).unwrap();
        let _ = surface.remove_tab(details);
        surface.push_to_first_leaf(Pane::Details);
        assert_eq!(inspector.dock().main_surface().num_tabs(), 3);
        inspector.reset_layout();
        let leaves = inspector.dock().iter_all_nodes().filter(|(_, n)| n.is_leaf()).count();
        assert_eq!(leaves, 3);
    }

    /// The UI runs headless without panicking, with and without a graph.
    #[test]
    fn draws() {
        let ctx = egui::Context::default();
        let mut inspector = Inspector::new();
        for message in [None, Some(SNAPSHOT), Some(r#"{"type":"select","block":"g"}"#)] {
            if let Some(message) = message {
                inspector.receive(message);
            }
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| inspector.ui(ui));
            // No renderer here to upload the font atlas to.
            output.textures_delta.clear();
        }
    }
}

//! # enso-inspector
//!
//! The compute-graph viewer that runs in the VS Code extension's webview,
//! compiled to WebAssembly. Build it with `cargo xtask inspector`.
//!
//! ```text
//!   enso ──TCP──▶ extension.js ──postMessage──▶ webview JS ──receive(json)──▶ Inspector (this crate)
//!                      ▲                                                          │
//!                      └────────────── post(json) (e.g. request_snapshot) ◀───────┘
//! ```
//!
//! [`Inspector`] is the whole UI (tree, graph, details) and its message
//! handling. It's ordinary egui code, the same on every target, so it's
//! tested natively. The `web` module (WebAssembly only) wraps it in an
//! eframe web app and exposes it to JavaScript as `WebInspector`.

#[cfg(target_arch = "wasm32")]
mod web;

use enso_protocol::{EngineGraph, HostMessage};
use enso_ui::GraphView;
use serde::Deserialize;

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

/// The inspector UI and its state.
#[derive(Default)]
pub struct Inspector {
    view: GraphView,
    /// (app, pid) from `hello`.
    peer: Option<(String, u32)>,
    connected: bool,
    /// JSON messages for the extension (forwarded to enso when they're
    /// protocol messages).
    outgoing: Vec<String>,
    error: Option<String>,
}

impl Inspector {
    pub fn new() -> Self {
        Self::default()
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

    /// The whole UI: toolbar, tree (left), details (right), graph.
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
                });
            });
        });
        egui::Panel::left("tree").resizable(true).default_size(240.0).show(ui, |ui| {
            ui.strong("Workstreams");
            ui.separator();
            self.view.show_tree(ui);
        });
        egui::Panel::right("details").resizable(true).default_size(300.0).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| self.view.show_details(ui));
        });
        egui::CentralPanel::default().show(ui, |ui| self.view.show(ui));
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

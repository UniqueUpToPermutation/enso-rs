//! Undo/redo, shared by all of enso's VS Code panels: content browsers,
//! the Properties view, and the Projects view's folder commands. The
//! history lives in the extension (`tools/enso-vscode/undo.js`), the one
//! place they all share, and the extension does the undoing itself, so a
//! step can be undone after the panel that made it has closed.
//!
//! The webviews' part: they send the changes that become steps
//! ([`FileRequest`]: each is done *and recorded* by the extension), ask
//! for `undo` / `redo` (their buttons and Ctrl/Cmd+Z), and show the labels
//! the extension broadcasts ([`HistoryLabels`]). Before undoing, the
//! extension asks each content browser to `flush` its waiting settings
//! edits and waits for `flushed`, so an undo right after a drag doesn't
//! race the write.

use serde::{Deserialize, Serialize};

/// A change to files that the extension makes and records as one undo
/// step.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FileRequest {
    /// A settings file's text went from `before` to `after` (`None`: no
    /// file). A run of edits (a slider drag) is one of these.
    Settings { path: String, before: Option<String>, after: Option<String> },
    /// Move `paths` to the OS trash (the extension copies them to its
    /// stash first, so undo can bring them back).
    Trash { paths: Vec<String> },
    /// Rename each `from` to `to`, in order.
    Rename { pairs: Vec<(String, String)> },
}

/// The shared history's next steps, as the extension describes them
/// ("renaming logo.png"); `None`: nothing to undo/redo.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct HistoryLabels {
    #[serde(default)]
    pub undo: Option<String>,
    #[serde(default)]
    pub redo: Option<String>,
}

/// Undo/Redo buttons for a right-to-left toolbar (Redo is added first, so
/// it ends up on the right), labelled from `labels`; returns `(undo
/// clicked, redo clicked)`.
pub fn buttons(ui: &mut egui::Ui, labels: &HistoryLabels) -> (bool, bool) {
    use enso_ui::icons;
    let redo = ui.add_enabled(labels.redo.is_some(), egui::Button::new(format!("{} Redo", icons::REDO)));
    let redo = redo
        .on_hover_text(labels.redo.as_ref().map_or("Nothing to redo".into(), |l| format!("Redo {l} (Ctrl+Shift+Z)")))
        .clicked();
    let undo = ui.add_enabled(labels.undo.is_some(), egui::Button::new(format!("{} Undo", icons::DISCARD)));
    let undo = undo
        .on_hover_text(labels.undo.as_ref().map_or("Nothing to undo".into(), |l| format!("Undo {l} (Ctrl+Z)")))
        .clicked();
    (undo, redo)
}

/// [`buttons`] as icons only (for a one-line toolbar); the tooltips name
/// the step.
pub fn icon_buttons(ui: &mut egui::Ui, labels: &HistoryLabels) -> (bool, bool) {
    use enso_ui::icons;
    let redo = ui.add_enabled(labels.redo.is_some(), egui::Button::new(icons::REDO.to_string()));
    let redo = named(redo, "Redo", labels.redo.as_ref().map_or("nothing to redo".into(), |l| format!("{l} (Ctrl+Shift+Z)")));
    let undo = ui.add_enabled(labels.undo.is_some(), egui::Button::new(icons::DISCARD.to_string()));
    let undo = named(undo, "Undo", labels.undo.as_ref().map_or("nothing to undo".into(), |l| format!("{l} (Ctrl+Z)")));
    (undo.clicked(), redo.clicked())
}

/// An icon-only button's tooltip: its `name`, then what it would do. Also
/// while it's disabled (egui shows `on_hover_text` only on enabled ones).
pub fn named(response: egui::Response, name: &str, detail: impl std::fmt::Display) -> egui::Response {
    let text = format!("{name}: {detail}");
    response.on_disabled_hover_text(&text).on_hover_text(text)
}

/// Ctrl/Cmd+Z → `(true, false)`; Ctrl/Cmd+Shift+Z or Ctrl+Y → `(false,
/// true)`. Not while a text box has focus (it has its own undo).
pub fn shortcuts(ctx: &egui::Context) -> (bool, bool) {
    if ctx.egui_wants_keyboard_input() {
        return (false, false);
    }
    ctx.input(|i| {
        let z = i.modifiers.command && i.key_pressed(egui::Key::Z);
        (z && !i.modifiers.shift, (z && i.modifiers.shift) || (i.modifiers.ctrl && i.key_pressed(egui::Key::Y)))
    })
}

/// A webview's request to the extension: undo or redo the shared history.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HistoryRequest {
    Undo,
    Redo,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_shapes() {
        let settings = FileRequest::Settings { path: "a.png.toml".into(), before: None, after: Some("x = 1\n".into()) };
        assert_eq!(
            serde_json::to_string(&settings).unwrap(),
            r#"{"type":"settings","path":"a.png.toml","before":null,"after":"x = 1\n"}"#
        );
        assert_eq!(serde_json::to_string(&HistoryRequest::Undo).unwrap(), r#"{"type":"undo"}"#);
        let labels: HistoryLabels = serde_json::from_str(r#"{"undo":"renaming a.png"}"#).unwrap();
        assert_eq!((labels.undo.as_deref(), labels.redo), (Some("renaming a.png"), None));
    }

    /// Ctrl+Z and Ctrl+Shift+Z, from egui's input (modifiers arrive as an
    /// event of their own in egui 0.37).
    #[test]
    fn shortcut_keys() {
        let ctx = egui::Context::default();
        let press = |shift| {
            let modifiers = egui::Modifiers { ctrl: true, command: true, shift, ..Default::default() };
            egui::RawInput {
                events: vec![
                    egui::Event::ModifiersChanged(modifiers),
                    egui::Event::Key { key: egui::Key::Z, physical_key: None, pressed: true, repeat: false, modifiers },
                ],
                ..Default::default()
            }
        };
        for (shift, expected) in [(false, (true, false)), (true, (false, true))] {
            let mut got = (false, false);
            ctx.run_ui(press(shift), |ui| got = shortcuts(ui.ctx())).textures_delta.clear();
            assert_eq!(got, expected);
        }
    }
}

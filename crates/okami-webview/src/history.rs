//! Undo/redo, shared by all of okami's VS Code panels: content browsers,
//! the Properties view, and the Projects view's folder commands. The
//! history lives in the extension (`tools/okami-vscode/undo.js`), the one
//! place they all share, and the extension does the undoing itself, so a
//! step can be undone after the panel that made it has closed.
//!
//! The webviews' part: they send the changes that become steps
//! ([`FileRequest`]: each is done *and recorded* by the extension), ask
//! for `undo` / `redo` (Ctrl/Cmd+Z, Ctrl/Cmd+Shift+Z or Ctrl+Y: no
//! buttons, owner 2026-12-07: "get rid of the undo and redo buttons
//! everywhere"). Before undoing, the
//! extension asks each content browser to `flush` its waiting settings
//! edits and waits for `flushed`, so an undo right after a drag doesn't
//! race the write.

use serde::Serialize;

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

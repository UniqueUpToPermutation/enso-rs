//! The scene editor's helper (docs/design/scene-editor.md): the project's
//! own program in editor mode, drawing the scene being edited, offscreen,
//! for the VS Code scene editor. JSON lines: [`SceneCommand`]s on its
//! stdin, [`SceneEvent`]s on its stdout (the extension passes them between
//! the helper and the scene editor's webview).
//!
//! Entities are named by **their place in the file**: the index of their
//! `[[entity]]`, from 0.

use serde::{Deserialize, Serialize};

/// The scene editor → the helper.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SceneCommand {
    /// The scene file as it is now (saved or not): drawn instead of the
    /// last one (a text that doesn't load isn't: an [`SceneEvent::Error`]).
    Scene { text: String },
    /// The entity the gizmo is on (`None`: none).
    Select {
        #[serde(default)]
        entity: Option<usize>,
    },
    /// The pointer over the viewport, in the frame's pixels.
    Pointer(Pointer),
    /// Draw frames this size (pixels).
    Resize { width: u32, height: u32 },
    /// The last frame was shown: send the next.
    Frame,
    /// The camera back where it started (the scene's camera, else the
    /// whole scene in view).
    Home,
    /// Stop (said when stdin closes).
    Quit,
    /// Anything this version doesn't know (ignored).
    #[serde(other)]
    Unknown,
}

/// What the pointer did over the viewport.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Pointer {
    pub kind: PointerKind,
    /// From the frame's left, in its pixels.
    pub x: f32,
    /// From the frame's top, in its pixels.
    pub y: f32,
    /// The button pressed or released (`down`, `up`).
    #[serde(default)]
    pub button: PointerButton,
    /// Shift held: dragging pans instead of turning.
    #[serde(default)]
    pub shift: bool,
    /// `wheel`: how far, in lines (positive: towards the user, zooming out).
    #[serde(default)]
    pub delta: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PointerKind {
    Down,
    Move,
    Up,
    Wheel,
    /// It left the viewport (a drag ends).
    Leave,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PointerButton {
    #[default]
    Left,
    Middle,
    Right,
}

/// The helper → the scene editor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SceneEvent {
    /// Up: every component name scene files can use in this program.
    Ready { components: Vec<String> },
    /// A scene text was taken: it's what's drawn now.
    Loaded { entities: usize },
    /// A frame: `jpeg`, base64.
    Frame { width: u32, height: u32, jpeg: String },
    /// Something went wrong (a scene text that doesn't load: the last good
    /// one stays drawn).
    Error { message: String },
    /// The gizmo is moving `entity` (drawn moved; the file isn't yet).
    Moving { entity: usize },
    /// The gizmo let go of `entity`: its `Transform.translation` is now
    /// this (relative to its parent), for the editor to write.
    Moved { entity: usize, translation: [f32; 3] },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_and_events_read_as_json_lines() {
        let pointer: SceneCommand =
            serde_json::from_str(r#"{"type":"pointer","kind":"down","x":3,"y":4,"button":"right"}"#).unwrap();
        assert_eq!(
            pointer,
            SceneCommand::Pointer(Pointer {
                kind: PointerKind::Down,
                x: 3.0,
                y: 4.0,
                button: PointerButton::Right,
                shift: false,
                delta: 0.0
            })
        );
        let select: SceneCommand = serde_json::from_str(r#"{"type":"select"}"#).unwrap();
        assert_eq!(select, SceneCommand::Select { entity: None });
        let unknown: SceneCommand = serde_json::from_str(r#"{"type":"later"}"#).unwrap();
        assert_eq!(unknown, SceneCommand::Unknown);
        let moved = serde_json::to_string(&SceneEvent::Moved { entity: 2, translation: [1.0, 0.0, 0.5] }).unwrap();
        assert_eq!(moved, r#"{"type":"moved","entity":2,"translation":[1.0,0.0,0.5]}"#);
    }
}

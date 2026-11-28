//! egui panels for enso.
//!
//! * [`PatchEditor`] (feature `patch-editor`, on by default): the audio
//!   patch as a node graph (egui-snarl), applied to any
//!   [`AudioEngine`](enso_audio::AudioEngine): it creates and destroys
//!   nodes and submits an `AudioWorld` describing the wiring and knob
//!   values.
//! * [`GraphView`]: the block engine's compute graph, read-only, from an
//!   [`EngineGraph`](enso_protocol::EngineGraph) snapshot. Needs no engine,
//!   so it also runs in WebAssembly (the VS Code extension's webview).

mod graph_view;
#[cfg(feature = "patch-editor")]
mod patch_editor;

pub use graph_view::{GraphView, short_type};
#[cfg(feature = "patch-editor")]
pub use patch_editor::{MidiPort, PatchEditor, PatchNode};

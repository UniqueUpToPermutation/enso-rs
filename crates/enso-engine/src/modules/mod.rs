//! Modules enso provides (registered by [`Registry::builtin`](crate::Registry::builtin)).
//!
//! `render` lives in enso-visual (it needs the renderer) and `sim` in
//! enso-sim: the sim mails `RenderDelta`s to the render workstream
//! (design/render-delta.md).

pub mod audio;
pub mod midi;

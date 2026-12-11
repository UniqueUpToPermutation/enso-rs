//! The native window, as something modules hand each other: the module
//! that opens a window (okami-ui's `winit`) adds a startup block whose
//! output provides [`WINDOW`]; a module that draws into it (okami-visual's
//! `render`) adds a startup block whose input requests it. Neither depends
//! on the other, and the renderer never sees winit.
//!
//! The handles are [`raw_window_handle`]'s, the crate winit, wgpu and
//! every other Rust window or graphics library share for exactly this.

use std::sync::Arc;

use okami_block::Tag;
pub use raw_window_handle;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};

/// An open window: its native handles (for creating a GPU surface) and its
/// size. Shared between threads (`Send + Sync`).
pub trait NativeWindow: HasWindowHandle + HasDisplayHandle + Send + Sync {
    /// The drawable inside, in physical pixels. `(0, 0)` while minimised.
    /// Cheap: called every frame from the render thread.
    fn size(&self) -> (u32, u32);
}

/// What the [`WINDOW`] port carries: the open window, or `None` if it
/// couldn't be opened.
pub type WindowPort = Option<Arc<dyn NativeWindow>>;

/// The tag of the startup output holding the window.
pub const WINDOW: Tag<WindowPort> = Tag::named("okami_engine::window");

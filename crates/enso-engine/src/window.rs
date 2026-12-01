//! The native window, as an interface between modules: the module that
//! opens a window (enso-ui's `winit`) [provides](crate::Configure::provide)
//! a [`NativeWindowProvider`]; a module that draws into it (enso-visual's
//! `render`) [queries](crate::Context::query) it. Neither depends on the
//! other, and the renderer never sees winit.
//!
//! The handles are [`raw_window_handle`]'s, the crate winit, wgpu and
//! every other Rust window or graphics library share for exactly this.

use std::sync::Arc;

pub use raw_window_handle;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};

/// An open window: its native handles (for creating a GPU surface) and its
/// size. Shared between threads (`Send + Sync`).
pub trait NativeWindow: HasWindowHandle + HasDisplayHandle + Send + Sync {
    /// The drawable inside, in physical pixels. `(0, 0)` while minimised.
    /// Cheap: called every frame from the render thread.
    fn size(&self) -> (u32, u32);
}

/// Hands out the window once it exists: window systems create windows
/// only after their event loop starts, which is after modules are
/// configured.
pub trait NativeWindowProvider: Send + Sync {
    /// `None` until the window is open.
    fn window(&self) -> Option<Arc<dyn NativeWindow>>;
}

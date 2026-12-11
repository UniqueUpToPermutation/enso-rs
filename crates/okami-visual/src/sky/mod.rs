//! The sky: one fullscreen triangle behind everything else, shaded by a
//! user-written fragment shader (kind `sky`).
//!
//! The vertex stage is fixed (it lives in [`PRELUDE`]) and hands the
//! fragment shader the view direction for each pixel. Skies use ordinary
//! materials: make one from a `sky` shader, set its `struct Material` knobs
//! with [`MaterialValues::set`](crate::MaterialValues::set), and show it
//! with [`RenderSceneGlobals::sky`](crate::RenderSceneGlobals::sky)` =
//! Some(material)`. Your shader must define `fs_main(in: SkyIn) ->
//! @location(0) vec4<f32>`, and may declare `struct Material { .. }`.

mod prep;
mod renderer;

pub use prep::SkyPrep;
pub use renderer::{SKY_COLOR, SkyColorPass, SkyRenderer};

/// The WGSL contract prepended to every sky shader (after the globals and
/// material declarations). It provides the vertex shader; you write `fs_main`.
pub const PRELUDE: &str = include_str!("prelude.wgsl");

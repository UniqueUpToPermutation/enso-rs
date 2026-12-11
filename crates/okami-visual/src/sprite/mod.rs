//! Sprites: textured quads, optionally billboarded (turned to face the
//! camera).
//!
//! * [`Billboard::Fixed`]: a flat quad oriented by its transform (decals,
//!   cards, panels).
//! * [`Billboard::Camera`]: always parallel to the screen (particles, glows).
//! * [`Billboard::Upright`]: turns only around the world's vertical axis, so
//!   it stays standing when seen from above (trees, posts, characters).
//!
//! The texture is the material's `texture0`; sprite shaders are written
//! against [`PRELUDE`], whose `sprite_corner()` does the billboard maths.

mod prep;
mod renderer;

use okami_asset::{Material, Resource};
use glam::{Vec2, Vec4};

pub(crate) use prep::VERTEX_BUFFERS;
pub use prep::SpritePrep;
pub use renderer::{SPRITE_COLOR, SPRITE_ID, SpriteColorPass, SpriteIdPass, SpriteRenderer};

/// The WGSL contract prepended to every sprite shader (after the globals
/// and material declarations).
pub const PRELUDE: &str = include_str!("prelude.wgsl");

/// The default vertex stage (`vertex.wgsl`): `struct VsOut` and `vs_main`,
/// added to a shader that has no `vs_main` of its own (a material without
/// a vertex graph).
pub const DEFAULT_VERTEX: &str = include_str!("vertex.wgsl");

/// How a sprite is oriented.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Billboard {
    /// Oriented by the transform: the quad lies in its local XY plane,
    /// facing +Z.
    #[default]
    Fixed,
    /// Faces the camera: parallel to the screen, upright on screen.
    Camera,
    /// Faces the camera around the world's Y axis only; stays vertical.
    Upright,
}

impl Billboard {
    fn index(self) -> u32 {
        match self {
            Self::Fixed => 0,
            Self::Camera => 1,
            Self::Upright => 2,
        }
    }
}

/// An object's sprite (a component of the scene), drawn once its material
/// has a backend.
/// Placed by the object's transform: its position and scale (and, for
/// [`Billboard::Fixed`], rotation). Its fields reach the shader as
/// `SpriteIn` (see [`PRELUDE`]).
///
/// In a scene file: `[entity.SpriteDraw]` with `material` (a path); the
/// rest as [`new`](Self::new) sets them unless given (`billboard =
/// "fixed" | "camera" | "upright"`).
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields, from = "SpriteFile")]
pub struct SpriteDraw {
    /// Its shader must be of kind `sprite`.
    pub material: Resource<Material>,
    /// Width and height, in world units (before the transform's scale).
    pub size: Vec2,
    /// The point of the quad placed at the transform's position: (0, 0) =
    /// bottom-left, (0.5, 0.5) = centre, (0.5, 0) = bottom-centre (for
    /// things standing on the ground).
    pub anchor: Vec2,
    /// Rotation within the sprite's own plane, in radians (counter-clockwise).
    pub spin: f32,
    /// The part of the texture to show: `[u0, v0, u1, v1]`, (u0, v0) =
    /// top-left.
    pub uv_rect: [f32; 4],
    pub color: Vec4,
    pub billboard: Billboard,
}

/// [`SpriteDraw`] as a scene file has it: unset fields as `new` sets them.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SpriteFile {
    material: Resource<Material>,
    size: Option<Vec2>,
    anchor: Option<Vec2>,
    spin: Option<f32>,
    uv_rect: Option<[f32; 4]>,
    color: Option<Vec4>,
    billboard: Option<Billboard>,
}

impl From<SpriteFile> for SpriteDraw {
    fn from(file: SpriteFile) -> Self {
        let new = Self::new(file.material);
        Self {
            size: file.size.unwrap_or(new.size),
            anchor: file.anchor.unwrap_or(new.anchor),
            spin: file.spin.unwrap_or(new.spin),
            uv_rect: file.uv_rect.unwrap_or(new.uv_rect),
            color: file.color.unwrap_or(new.color),
            billboard: file.billboard.unwrap_or(new.billboard),
            material: new.material,
        }
    }
}

impl SpriteDraw {
    pub fn new(material: Resource<Material>) -> Self {
        Self {
            material,
            size: Vec2::ONE,
            anchor: Vec2::splat(0.5),
            spin: 0.0,
            uv_rect: [0.0, 0.0, 1.0, 1.0],
            color: Vec4::ONE,
            billboard: Billboard::Fixed,
        }
    }
    pub fn with_size(mut self, size: Vec2) -> Self {
        self.size = size;
        self
    }
    pub fn with_anchor(mut self, anchor: Vec2) -> Self {
        self.anchor = anchor;
        self
    }
    pub fn with_spin(mut self, spin: f32) -> Self {
        self.spin = spin;
        self
    }
    pub fn with_uv_rect(mut self, uv_rect: [f32; 4]) -> Self {
        self.uv_rect = uv_rect;
        self
    }
    pub fn with_color(mut self, color: Vec4) -> Self {
        self.color = color;
        self
    }
    pub fn with_billboard(mut self, billboard: Billboard) -> Self {
        self.billboard = billboard;
        self
    }
}

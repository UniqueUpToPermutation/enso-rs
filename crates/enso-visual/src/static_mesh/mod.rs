//! Static meshes: indexed triangle geometry drawn with per-instance
//! transforms and user-written shaders.
//!
//! This module holds the *public contract* of the static mesh subrenderer:
//! the data you create resources from, and the scene component
//! ([`MeshDraw`]). The subrenderer itself is private.
//! Shaders ([`ShaderDesc`](crate::ShaderDesc)) and materials
//! ([`MaterialDesc`](crate::MaterialDesc)) are shared with skinned meshes.
//!
//! The shader side of the contract is [`PRELUDE`] (`prelude.wgsl`).

mod geometry;
mod renderer;

use glam::Vec4;

pub use geometry::{MeshData, Vertex};
pub(crate) use renderer::StaticMeshRenderer;

use crate::{MaterialId, MeshId};

/// The WGSL contract prepended to every static mesh shader (after the
/// globals and material declarations).
pub const PRELUDE: &str = include_str!("prelude.wgsl");

/// An object's static mesh (a component of the scene), drawn where its
/// [`Transform`](crate::Transform) puts it. Its fields reach the shader as
/// `InstanceIn` (see [`PRELUDE`]); its shader's `struct Instance` values
/// are the object's [`InstanceValues`](crate::InstanceValues).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeshDraw {
    pub mesh: MeshId,
    /// Must use a mesh shader ([`MeshShaderId`](crate::MeshShaderId)).
    pub material: MaterialId,
    pub color: Vec4,
}

impl MeshDraw {
    pub fn new(mesh: MeshId, material: MaterialId) -> Self {
        Self { mesh, material, color: Vec4::ONE }
    }
    pub fn with_color(mut self, color: Vec4) -> Self {
        self.color = color;
        self
    }
}

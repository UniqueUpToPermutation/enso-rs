//! Static meshes: indexed triangle geometry drawn with per-instance
//! transforms and user-written shaders (kind `mesh`).
//!
//! The scene component is [`MeshDraw`] (a [`Mesh`] asset, a material whose
//! shader is of kind `mesh`, a colour); [`MeshPass`] draws them. The shader
//! side of the contract is [`PRELUDE`] (`prelude.wgsl`).

mod pass;

use enso_asset::{Material, Mesh, Resource};
use glam::Vec4;

pub use enso_asset::mesh::{MeshData, Vertex};
pub use pass::MeshPass;
pub(crate) use pass::VERTEX_BUFFERS;

/// The WGSL contract prepended to every `mesh` shader (after the globals
/// and material declarations).
pub const PRELUDE: &str = include_str!("prelude.wgsl");

/// The default vertex stage (`vertex.wgsl`): `struct VsOut` and `vs_main`,
/// added to a shader that has no `vs_main` of its own (a material without
/// a vertex graph).
pub const DEFAULT_VERTEX: &str = include_str!("vertex.wgsl");

/// An object's static mesh (a component of the scene), drawn where its
/// [`Transform`](crate::Transform) puts it. Its fields reach the shader as
/// `InstanceIn` (see [`PRELUDE`]); its shader's `struct Instance` values
/// are the object's [`InstanceValues`](crate::InstanceValues). Not drawn
/// until its mesh and material have backends.
///
/// In a scene file: `[entity.MeshDraw]` with `mesh`, `material` (paths)
/// and `color` (default white).
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeshDraw {
    pub mesh: Resource<Mesh>,
    /// Its shader must be of kind `mesh`.
    pub material: Resource<Material>,
    #[serde(default = "crate::scene::white")]
    pub color: Vec4,
}

impl MeshDraw {
    pub fn new(mesh: Resource<Mesh>, material: Resource<Material>) -> Self {
        Self { mesh, material, color: Vec4::ONE }
    }
    pub fn with_color(mut self, color: Vec4) -> Self {
        self.color = color;
        self
    }
}

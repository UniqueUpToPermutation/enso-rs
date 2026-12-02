//! Skinned meshes: geometry deformed by a skeleton of joints, posed every
//! frame.
//!
//! * Geometry ([`SkinnedMeshData`]) stores, per vertex, up to four joints
//!   and weights.
//! * A skeleton ([`SkeletonDesc`]) is a joint hierarchy plus its rest pose.
//! * An object's [`SkinnedDraw`] is posed by the *local* transform of every
//!   joint ([`Pose`](crate::Pose), a component, sent when it changes).
//!   The renderer walks the hierarchy and uploads one skinning matrix per
//!   joint.
//!
//! Materials and shaders are shared with static meshes; a skinned draw
//! needs a material whose shader is a [`SkinnedShaderId`](crate::SkinnedShaderId).
//! The shader side of the contract is [`PRELUDE`] (`prelude.wgsl`).

mod geometry;
mod renderer;
mod skeleton;

use glam::Vec4;

pub use geometry::{SkinnedMeshData, SkinnedVertex};
pub(crate) use renderer::SkinnedMeshRenderer;
pub use skeleton::SkeletonDesc;

use crate::{MaterialId, SkeletonId, SkinnedMeshId};

/// The WGSL contract prepended to every skinned mesh shader (after the
/// globals and material declarations).
pub const PRELUDE: &str = include_str!("prelude.wgsl");

/// An object's skinned mesh (a component of the scene), drawn where its
/// transform puts it, in its [`Pose`](crate::Pose).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkinnedDraw {
    pub mesh: SkinnedMeshId,
    pub skeleton: SkeletonId,
    /// Must use a skinned shader ([`SkinnedShaderId`](crate::SkinnedShaderId)).
    pub material: MaterialId,
    pub color: Vec4,
}

impl SkinnedDraw {
    pub fn new(mesh: SkinnedMeshId, skeleton: SkeletonId, material: MaterialId) -> Self {
        Self { mesh, skeleton, material, color: Vec4::ONE }
    }
    pub fn with_color(mut self, color: Vec4) -> Self {
        self.color = color;
        self
    }
}

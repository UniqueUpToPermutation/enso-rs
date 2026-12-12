//! Geometry (docs/design/visibility.md): primitives and the tests between
//! them, and a dynamic bounding volume hierarchy over boxes.
//!
//! - [`Aabb`]: an axis-aligned box; union, surface area, overlap, a local
//!   box carried into the world by a matrix.
//! - [`Frustum`]: a camera's six planes, from its `view_proj`; whether a box
//!   is outside, crossing or inside it.
//! - [`DynamicTree`]: a binary tree of boxes kept good as objects come, go
//!   and move, after Erin Catto's *Dynamic Bounding Volume Hierarchies*
//!   (GDC 2019): a new leaf's sibling chosen by branch and bound on the
//!   surface area heuristic, enlarged boxes so small moves cost nothing,
//!   tree rotations on the way back up; queries by box and by frustum.
//!
//! Plain data, no blocks: the blocks keeping a tree (the renderer's
//! `BoundsTree`) live in the workstream that owns it. Nothing here panics on
//! bad input (a NaN box, an unknown proxy): it's on the live path.

mod aabb;
mod frustum;
mod ray;
mod tree;

pub use aabb::Aabb;
pub use frustum::{Containment, Frustum};
pub use ray::{BoxHit, Ray};
pub use tree::{DynamicTree, ProxyId, QueryStack};

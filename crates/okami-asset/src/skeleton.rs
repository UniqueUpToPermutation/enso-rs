//! [`Skeleton`]: a joint hierarchy and its rest pose (the front end), and
//! its inverse bind matrices ([`SkeletonData`]). Made in code for now.

use okami_block::Tag;
use glam::{Mat4, Vec3};

use crate::{Asset, ContentPort, LoadRequest, Loaded, Registry, Release, Resource, Transform};

/// A joint hierarchy and its rest (bind) pose: what animation needs, so it's
/// the front end.
///
/// Joint `j`'s transform is relative to its parent `parents[j]`. Joints
/// must be ordered so every parent comes before its children (index 0 is
/// a root). The rest pose is the pose the mesh was modelled in: drawing a
/// skinned mesh with its rest pose shows it undeformed.
#[derive(Debug, Clone, PartialEq)]
pub struct Skeleton {
    pub parents: Vec<Option<usize>>,
    /// Local transform of each joint in the rest pose.
    pub rest_pose: Vec<Transform>,
}

/// What skinning needs besides the pose, mailed once in
/// [`Loaded<Skeleton>`](crate::Loaded).
#[derive(Debug, Clone, PartialEq)]
pub struct SkeletonData {
    /// Inverse of each joint's model-space rest transform: takes a vertex
    /// from model space into that joint's local space.
    pub inverse_bind: Vec<Mat4>,
}

impl Skeleton {
    /// A straight chain of `joints` joints along +Y, from y = 0 to
    /// y = `length`. Joint `j`'s parent is `j - 1`. Pairs with
    /// [`SkinnedMeshData::tube`](crate::mesh::SkinnedMeshData::tube).
    pub fn chain(joints: usize, length: f32) -> Self {
        let joints = joints.max(1);
        let segment = chain_segment(joints, length);
        Self {
            parents: (0..joints).map(|j| j.checked_sub(1)).collect(),
            rest_pose: (0..joints)
                .map(|j| {
                    let offset = if j == 0 { 0.0 } else { segment };
                    Transform::from_translation(Vec3::new(0.0, offset, 0.0))
                })
                .collect(),
        }
    }

    pub fn joint_count(&self) -> usize {
        self.parents.len()
    }

    /// Why it isn't a skeleton, if it isn't: no joints, a rest pose of the
    /// wrong length, or a child before its parent.
    pub fn check(&self) -> Result<(), String> {
        let n = self.parents.len();
        if n == 0 {
            return Err("no joints".into());
        }
        if self.rest_pose.len() != n {
            return Err(format!("{n} parents but {} rest-pose transforms", self.rest_pose.len()));
        }
        for (joint, parent) in self.parents.iter().enumerate() {
            if let Some(parent) = *parent
                && parent >= joint
            {
                return Err(format!("joint {joint} has parent {parent}; parents must come before their children"));
            }
        }
        Ok(())
    }

    /// Each joint's model-space transform for `pose` (local transforms),
    /// into `out`. Joints missing from `pose` use the rest pose; extra
    /// entries are ignored. Assumes [`check`](Self::check) passed.
    pub fn model_space(&self, pose: &[Transform], out: &mut Vec<Mat4>) {
        out.clear();
        for (joint, parent) in self.parents.iter().enumerate() {
            let local = pose.get(joint).unwrap_or(&self.rest_pose[joint]).to_matrix();
            // Parents come first, so out[parent] is already computed.
            let global = match parent {
                Some(parent) => out[*parent] * local,
                None => local,
            };
            out.push(global);
        }
    }

    /// Its data, if it [checks](Self::check).
    pub fn data(&self) -> Result<SkeletonData, String> {
        self.check()?;
        let mut globals = Vec::new();
        self.model_space(&self.rest_pose, &mut globals);
        Ok(SkeletonData { inverse_bind: globals.iter().map(Mat4::inverse).collect() })
    }

    /// `self` as the skeleton at `path` (`gen:chain5`), its data to the
    /// backends through `port`; an `Err` if it doesn't
    /// [check](Self::check). If `path` is live, that skeleton is returned.
    pub fn insert(
        self,
        registry: &Registry,
        port: &ContentPort<Skeleton>,
        path: &str,
    ) -> Result<Resource<Skeleton>, String> {
        let data = self.data()?;
        Ok(registry.insert(port, path, self, data))
    }
}

/// Distance between neighbouring joints of a [`Skeleton::chain`].
pub(crate) fn chain_segment(joints: usize, length: f32) -> f32 {
    if joints > 1 { length / (joints - 1) as f32 } else { 0.0 }
}

impl Asset for Skeleton {
    type Data = SkeletonData;
    const KIND: &'static str = "skeleton";
    const LOAD: Tag<LoadRequest<Self>> = Tag::named("okami_asset::skeleton::load");
    const LOADED: Tag<Loaded<Self>> = Tag::named("okami_asset::skeleton::loaded");
    const RELEASE: Tag<Release<Self>> = Tag::named("okami_asset::skeleton::release");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chain_s_inverse_binds_undo_its_rest_pose() {
        let skeleton = Skeleton::chain(3, 2.0);
        let data = skeleton.data().unwrap();
        let mut globals = Vec::new();
        skeleton.model_space(&[], &mut globals);
        for (global, inverse) in globals.iter().zip(&data.inverse_bind) {
            assert!((*global * *inverse).abs_diff_eq(Mat4::IDENTITY, 1e-5));
        }
        assert!(globals[2].transform_point3(Vec3::ZERO).abs_diff_eq(Vec3::new(0.0, 2.0, 0.0), 1e-5));
    }

    #[test]
    fn rejects_children_before_parents() {
        let skeleton = Skeleton { parents: vec![Some(1), None], rest_pose: vec![Transform::IDENTITY; 2] };
        assert!(skeleton.check().is_err());
        assert!(Skeleton { parents: vec![], rest_pose: vec![] }.data().is_err());
    }
}

//! Collision: boxes on entities ([`BoxCollider`]) kept in a bounding
//! volume tree ([`Colliders`]) by the [`CollisionTree`] block, for the
//! game's blocks to ask what's where: a ray's first hit
//! ([`Colliders::raycast`]), what holds a point, what overlaps a box.
//! The sim's counterpart of the renderer's culling tree
//! (okami-visual's `BoundsTree`), on the same `okami-geometry` BVH.
//!
//! ```text
//!  sim Parallel:  database load ── Changed<BoxCollider>, Changed<WorldTransform>,
//!                                  Query<(BoxCollider, WorldTransform)> ──▶ CollisionTree
//!                 CollisionTree ── Colliders (tag COLLIDERS) ──▶ game blocks (requests = COLLIDERS)
//! ```
//!
//! - **One step behind the transforms:** the tree is brought up to date
//!   from the start-of-step world, so a collider moved this step is where
//!   it was until the next. Level geometry doesn't move; something that
//!   does is found where the previous step left it.
//! - A collider's box turns with its entity (an oriented box): the tree
//!   holds its world AABB, the exact tests are in its own space.
//! - Nothing here moves anything: there's no physics, only queries.

use std::collections::HashMap;

use glam::{Mat4, Vec3};
use okami_block::{Block, In, Io, Out, Ports, Tag};
use okami_ecs::{Changed, Component, Entity, Query, WorldTransform};
use okami_geometry::{Aabb, DynamicTree, ProxyId, QueryStack, Ray};
use serde::{Deserialize, Serialize};

/// The tag of [`CollisionTree`]'s output: a game block's
/// `#[input(requests = COLLIDERS)] colliders: In<Colliders>`.
pub const COLLIDERS: Tag<Colliders> = Tag::named("okami_sim::colliders");

/// Every layer: what [`BoxCollider::layers`] is unless set, and the mask
/// that asks about every collider.
pub const ALL_LAYERS: u32 = u32::MAX;

/// A solid box on an entity, placed by its world transform (it turns and
/// scales with it).
///
/// In a scene file:
///
/// ```toml
/// [entity.BoxCollider]
/// size = [1.0, 1.0, 1.0]     # across, in the entity's own space (default 1)
/// center = [0.0, 0.0, 0.0]   # from the entity's origin (default 0)
/// layers = 1                 # a bit mask queries filter by (default: every layer)
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct BoxCollider {
    pub size: Vec3,
    pub center: Vec3,
    pub layers: u32,
}

impl Default for BoxCollider {
    fn default() -> Self {
        Self { size: Vec3::ONE, center: Vec3::ZERO, layers: ALL_LAYERS }
    }
}

impl BoxCollider {
    /// The box in the entity's own space.
    pub fn local(&self) -> Aabb {
        Aabb::from_center_half(self.center, self.size.abs() * 0.5)
    }
}

impl Component for BoxCollider {}

/// A ray's first hit ([`Colliders::raycast`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RayHit {
    pub entity: Entity,
    /// How far from the ray's origin, in world units.
    pub distance: f32,
    pub point: Vec3,
    /// The world normal of the face hit (unit length); zero if the ray
    /// started inside the box.
    pub normal: Vec3,
}

/// One collider as the tree keeps it.
#[derive(Clone, Copy, Debug)]
struct Entry {
    proxy: ProxyId,
    local: Aabb,
    world: Mat4,
    /// World to the entity's own space.
    inverse: Mat4,
    layers: u32,
}

/// Every [`BoxCollider`]'s world box, in a bounding volume tree: what the
/// game asks what's where. Plain data: [`CollisionTree`] keeps it up to
/// date; game blocks read it (tag [`COLLIDERS`]).
///
/// The queries take a `layers` mask: only colliders sharing a bit with it
/// count ([`ALL_LAYERS`]: all).
#[derive(Default)]
pub struct Colliders {
    tree: DynamicTree<Entity>,
    entries: HashMap<Entity, Entry>,
    dirty: Vec<Entity>,
}

impl Colliders {
    /// How many entities have a collider.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn contains(&self, entity: Entity) -> bool {
        self.entries.contains_key(&entity)
    }

    /// Every entity with a collider.
    pub fn entities(&self) -> impl Iterator<Item = Entity> + '_ {
        self.entries.keys().copied()
    }

    /// `entity`'s collider in the world: its box in its own space, and the
    /// transform placing it.
    pub fn get(&self, entity: Entity) -> Option<(Aabb, Mat4)> {
        self.entries.get(&entity).map(|e| (e.local, e.world))
    }

    /// The tree (each leaf's data its entity), e.g. to draw it.
    pub fn tree(&self) -> &DynamicTree<Entity> {
        &self.tree
    }

    /// The first collider `ray` meets within `max_distance` (world units:
    /// the ray's `dir` needn't be of length 1).
    pub fn raycast(&self, ray: Ray, max_distance: f32, layers: u32) -> Option<RayHit> {
        let length = ray.dir.length();
        if length <= 0.0 || !length.is_finite() {
            return None;
        }
        let ray = Ray::new(ray.origin, ray.dir / length);
        let (_, entity, t) = self.tree.query_ray(ray, max_distance, &mut QueryStack::default(), |_, entity| {
            let entry = self.entries.get(&entity).filter(|e| e.layers & layers != 0)?;
            // In the box's own space, `t` is the same (`Ray::transformed`).
            entry.local.ray_hit(ray.transformed(entry.inverse), max_distance).map(|hit| hit.t)
        })?;
        let entry = &self.entries[&entity];
        let local = entry.local.ray_hit(ray.transformed(entry.inverse), max_distance).map_or(Vec3::ZERO, |h| h.normal);
        // A normal goes to the world by the inverse transpose.
        let normal = entry.inverse.transpose().transform_vector3(local).normalize_or_zero();
        Some(RayHit { entity, distance: t, point: ray.at(t), normal })
    }

    /// Every collider holding `point` (on its surface counts).
    pub fn at_point(&self, point: Vec3, layers: u32, mut hit: impl FnMut(Entity)) {
        self.overlapping(Aabb::new(point, point), layers, |entity| {
            let entry = &self.entries[&entity];
            if entry.local.expanded(Vec3::splat(1e-4)).contains_point(entry.inverse.transform_point3(point)) {
                hit(entity);
            }
        });
    }

    /// Whether any collider holds `point`.
    pub fn is_solid(&self, point: Vec3, layers: u32) -> bool {
        let mut any = false;
        self.at_point(point, layers, |_| any = true);
        any
    }

    /// Every collider whose world box overlaps `aabb` (by their world AABBs:
    /// a turned collider's is bigger than it).
    pub fn overlapping(&self, aabb: Aabb, layers: u32, mut hit: impl FnMut(Entity)) {
        self.tree.query_aabb(aabb, &mut QueryStack::default(), |_, entity| {
            if let Some(entry) = self.entries.get(&entity)
                && entry.layers & layers != 0
                && entry.local.transformed(entry.world).overlaps(aabb)
            {
                hit(entity);
            }
        });
    }

    /// Bring the tree up to date: `changed` are the entities whose collider
    /// or world transform changed (set or removed), `now` what each has
    /// now (`None`: no collider).
    pub fn update(
        &mut self,
        changed: impl IntoIterator<Item = Entity>,
        mut now: impl FnMut(Entity) -> Option<(BoxCollider, Mat4)>,
    ) {
        self.dirty.clear();
        self.dirty.extend(changed);
        self.dirty.sort_unstable();
        self.dirty.dedup();
        for i in 0..self.dirty.len() {
            let entity = self.dirty[i];
            let Some((collider, world)) = now(entity) else {
                if let Some(entry) = self.entries.remove(&entity) {
                    self.tree.remove(entry.proxy);
                }
                continue;
            };
            let local = collider.local();
            let aabb = local.transformed(world).repaired();
            let inverse = world.inverse();
            if !aabb.is_valid() || !inverse.is_finite() {
                // A degenerate transform (scale 0): nothing to hit.
                if let Some(entry) = self.entries.remove(&entity) {
                    self.tree.remove(entry.proxy);
                }
                continue;
            }
            let layers = collider.layers;
            match self.entries.get_mut(&entity) {
                Some(entry) => {
                    self.tree.move_proxy(entry.proxy, aabb);
                    *entry = Entry { proxy: entry.proxy, local, world, inverse, layers };
                }
                None => {
                    let proxy = self.tree.insert(aabb, entity);
                    self.entries.insert(entity, Entry { proxy, local, world, inverse, layers });
                }
            }
        }
    }
}

/// Keeps [`Colliders`] up to date in its output (tag [`COLLIDERS`]): the
/// world box of every entity with a [`BoxCollider`], placed by its
/// [`WorldTransform`] (none: where it is in its own space), in a bounding
/// volume tree. Each step it touches only the entities whose collider or
/// world transform changed since the last (`Changed<T>`).
#[derive(Ports, Default)]
pub struct CollisionTree {
    #[input]
    pub moved: In<Changed<WorldTransform>>,
    #[input]
    pub changed: In<Changed<BoxCollider>>,
    #[input]
    pub colliders: In<Query<(BoxCollider, Option<WorldTransform>)>>,
    /// The tree, kept here from step to step (readers borrow it).
    #[output(provides = COLLIDERS)]
    pub tree: Out<Colliders>,
}

impl Block for CollisionTree {
    fn process(&mut self, io: &Io) {
        let (moved, changed, colliders) = (io.read(self.moved), io.read(self.changed), io.read(self.colliders));
        let colliders = colliders.view();
        let dirty = both(&moved).chain(both(&changed));
        io.write(self.tree).update(dirty, |entity| {
            let (collider, world) = colliders.get(entity)?;
            Some((*collider, world.map_or(Mat4::IDENTITY, |w| w.matrix())))
        });
    }
}

/// Both lists of a `Changed<T>`: every entity whose `T` changed.
fn both<T>(changed: &Changed<T>) -> impl Iterator<Item = Entity> + '_ {
    changed.set().iter().chain(changed.removed()).copied()
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Quat;

    fn grid() -> (Colliders, Vec<Entity>) {
        // Three unit cubes along x at 0, 1, 2; a fourth turned 45° at (0, 3, 0).
        let mut colliders = Colliders::default();
        let mut world = okami_ecs::World::new();
        let ids: Vec<Entity> = (0..4).map(|_| world.spawn()).collect();
        let place = |i: usize| match i {
            3 => Mat4::from_rotation_translation(Quat::from_rotation_y(45f32.to_radians()), Vec3::new(0.0, 3.0, 0.0)),
            _ => Mat4::from_translation(Vec3::new(i as f32, 0.0, 0.0)),
        };
        colliders.update(ids.clone(), |e| {
            let i = ids.iter().position(|x| *x == e)?;
            Some((BoxCollider { layers: if i == 2 { 2 } else { 1 }, ..Default::default() }, place(i)))
        });
        (colliders, ids)
    }

    #[test]
    fn a_ray_hits_the_nearest_collider_and_its_face() {
        let (colliders, ids) = grid();
        let hit = colliders.raycast(Ray::new(Vec3::new(-5.0, 0.2, 0.0), Vec3::X * 3.0), 100.0, ALL_LAYERS).unwrap();
        assert_eq!(hit.entity, ids[0]);
        assert!((hit.distance - 4.5).abs() < 1e-5, "{hit:?}");
        assert_eq!(hit.normal, Vec3::NEG_X);
        let hit = colliders.raycast(Ray::new(Vec3::new(1.1, 5.0, 0.1), Vec3::NEG_Y), 100.0, ALL_LAYERS).unwrap();
        assert_eq!((hit.entity, hit.normal), (ids[1], Vec3::Y));
    }

    #[test]
    fn layers_filter_what_a_ray_sees() {
        let (colliders, ids) = grid();
        let ray = Ray::new(Vec3::new(2.0, 5.0, 0.0), Vec3::NEG_Y);
        assert_eq!(colliders.raycast(ray, 100.0, 2).map(|h| h.entity), Some(ids[2]));
        assert_eq!(colliders.raycast(ray, 100.0, 1), None);
    }

    #[test]
    fn a_turned_collider_is_hit_where_it_really_is() {
        let (colliders, ids) = grid();
        // Turned 45°, its corner reaches x = 0.707: a ray at x = 0.6 hits it.
        let ray = Ray::new(Vec3::new(0.6, 3.0, -5.0), Vec3::Z);
        let hit = colliders.raycast(ray, 100.0, ALL_LAYERS).unwrap();
        assert_eq!(hit.entity, ids[3]);
        // Right of its middle, it meets the face turned from its own +X.
        let expected = Quat::from_rotation_y(45f32.to_radians()) * Vec3::X;
        assert!((hit.normal - expected).length() < 1e-4, "{hit:?}");
        // x = 0.75 passes its corner, though inside its world AABB.
        assert_eq!(colliders.raycast(Ray::new(Vec3::new(0.75, 3.0, -5.0), Vec3::Z), 100.0, ALL_LAYERS), None);
    }

    #[test]
    fn points_are_solid_inside_colliders_only() {
        let (colliders, _) = grid();
        assert!(colliders.is_solid(Vec3::new(1.0, 0.0, 0.0), ALL_LAYERS));
        assert!(colliders.is_solid(Vec3::new(0.5, 0.0, 0.0), ALL_LAYERS)); // between two: on both
        assert!(!colliders.is_solid(Vec3::new(1.0, 1.0, 0.0), ALL_LAYERS));
        assert!(!colliders.is_solid(Vec3::new(0.6, 3.0, 0.6), ALL_LAYERS)); // the turned one's AABB corner
    }

    #[test]
    fn removed_colliders_are_forgotten_and_moved_ones_follow() {
        let (mut colliders, ids) = grid();
        colliders.update([ids[0]], |_| None);
        assert_eq!(colliders.len(), 3);
        assert!(!colliders.is_solid(Vec3::ZERO, ALL_LAYERS));
        colliders
            .update([ids[1]], |_| Some((BoxCollider::default(), Mat4::from_translation(Vec3::new(0.0, 0.0, 9.0)))));
        assert!(colliders.is_solid(Vec3::new(0.0, 0.0, 9.0), ALL_LAYERS));
        assert!(!colliders.is_solid(Vec3::new(1.0, 0.0, 0.0), ALL_LAYERS));
    }
}

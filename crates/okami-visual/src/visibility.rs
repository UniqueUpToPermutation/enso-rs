//! Visibility (docs/design/visibility.md): what each view of the frame
//! sees, so the passes draw only that.
//!
//! - [`BoundsTree`] keeps a bounding volume tree of the world boxes of the
//!   entities drawn as meshes ([`SceneBounds`], output tag [`BOUNDS`]),
//!   touching only the entities that changed (`Changed<T>`) and those whose
//!   mesh just arrived or changed.
//! - [`Visibility`] walks it once per view ([`FrameInfo::views`]: the
//!   camera's, then each shadow cascade's) and outputs [`Visible`] (tag
//!   [`VISIBLE`]): per entity, the views that see it.
//!
//! Only static and skinned meshes have boxes yet: anything else (sprites,
//! text) isn't in the tree and counts as seen by every view.

use std::collections::HashMap;

use glam::Mat4;
use okami_asset::AssetKey;
use okami_block::{Block, In, Io, Out, Ports, Tag};
use okami_ecs::{Assets, Changed, Entity, WorldTransform};
use okami_geometry::{Aabb, DynamicTree, Frustum, ProxyId, QueryStack};
use rayon::prelude::*;

use crate::{
    DebugDraw, MeshBackend, MeshQuery, SkinnedQuery,
    frame::{FRAME, FrameInfo},
    skinned_mesh::SkinnedDraw,
    static_mesh::MeshDraw,
};

/// The tag of [`BoundsTree`]'s output.
pub const BOUNDS: Tag<SceneBounds> = Tag::named("okami_visual::render::bounds");
/// The tag of [`Visibility`]'s output: the prep blocks request it.
pub const VISIBLE: Tag<Visible> = Tag::named("okami_visual::render::visible");
/// The tag of [`ShowBounds`]'s drawing: the debug drawing's prep requests it.
pub const BOUNDS_DRAW: Tag<DebugDraw> = Tag::named("okami_visual::render::bounds_draw");

/// The scene camera's view: the colour and ID passes draw it.
pub const MAIN_VIEW: usize = 0;

/// Shadow cascade `i`'s view.
pub const fn cascade_view(i: usize) -> usize {
    1 + i
}

/// The most views a frame has: the camera and every cascade.
pub const MAX_VIEWS: usize = 1 + crate::MAX_CASCADES;

/// How visibility works: `[modules.render.visibility]` in the project's
/// `config/engine.toml`, changeable while running (the scene editor's
/// Properties).
#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct VisibilitySettings {
    /// Draw in each view only what it sees. Off: every view draws
    /// everything (to compare: the picture is the same, only slower).
    pub cull: bool,
    /// Draw the bounding volume tree as debug drawing: its inner boxes
    /// tinted by height, the meshes' boxes in green.
    pub show_bounds: bool,
}

impl VisibilitySettings {
    /// The defaults, usable in a `const`: culling on, the tree not shown.
    pub const DEFAULT: Self = Self { cull: true, show_bounds: false };
}

impl Default for VisibilitySettings {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// How much bigger than its rest pose a skinned mesh's box is taken to be,
/// on every side: this fraction of the rest box's longest side. A pose can
/// reach outside the rest box; a box too big only draws a little more.
pub const SKINNED_MARGIN: f32 = 0.5;

// ---- the tree --------------------------------------------------------------------

/// The world boxes of the entities drawn as meshes, in a bounding volume
/// tree. Plain data: [`BoundsTree`] keeps it up to date.
#[derive(Default)]
pub struct SceneBounds {
    tree: DynamicTree<Entity>,
    entries: HashMap<Entity, Entry>,
    /// Drawn, but their mesh has no bounds yet (not loaded): tried again
    /// every step.
    pending: Vec<Entity>,
    /// Every mesh's bounds as last seen, and the step it was last seen in.
    meshes: HashMap<AssetKey, (Aabb, u64)>,
    step: u64,
    /// Reused each step.
    dirty: Vec<Entity>,
    changed_meshes: Vec<AssetKey>,
}

struct Entry {
    proxy: ProxyId,
    mesh: AssetKey,
}

/// What an entity draws, as [`SceneBounds::update`] needs it.
#[derive(Clone, Copy, Debug)]
pub struct DrawnMesh {
    pub mesh: AssetKey,
    /// Its world transform.
    pub world: Mat4,
    /// Skinned: its box gets [`SKINNED_MARGIN`].
    pub skinned: bool,
}

impl SceneBounds {
    /// The tree of world boxes (each leaf's data its entity).
    pub fn tree(&self) -> &DynamicTree<Entity> {
        &self.tree
    }

    /// Whether `entity` has a box in the tree.
    pub fn contains(&self, entity: Entity) -> bool {
        self.entries.contains_key(&entity)
    }

    /// How many entities have a box.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Every entity with a box.
    pub fn entities(&self) -> impl Iterator<Item = Entity> + '_ {
        self.entries.keys().copied()
    }

    /// `entity`'s box in the tree (enlarged: see [`DynamicTree`]).
    pub fn fat_aabb(&self, entity: Entity) -> Option<Aabb> {
        self.tree.fat_aabb(self.entries.get(&entity)?.proxy)
    }

    /// Bring the tree up to date: `changed` are the entities whose draw or
    /// world transform changed (set or removed); `meshes` every mesh's
    /// bounds now; `drawn` what an entity draws (`None`: nothing, or not a
    /// mesh). Entities whose mesh's bounds changed, or came, are redone
    /// too.
    pub fn update(
        &mut self,
        changed: impl IntoIterator<Item = Entity>,
        meshes: impl IntoIterator<Item = (AssetKey, Aabb)>,
        drawn: impl Fn(Entity) -> Option<DrawnMesh>,
    ) {
        self.step += 1;
        let step = self.step;
        self.dirty.clear();
        self.dirty.extend(changed);
        self.dirty.append(&mut self.pending);

        // A mesh that's new or other than it was (hot reload): its users
        // are redone. One that's gone is forgotten (its draws aren't drawn).
        self.changed_meshes.clear();
        for (key, bounds) in meshes {
            match self.meshes.insert(key, (bounds, step)) {
                Some((old, _)) if old == bounds => {}
                _ => self.changed_meshes.push(key),
            }
        }
        self.meshes.retain(|_, (_, seen)| *seen == step);
        if !self.changed_meshes.is_empty() {
            let users = self.entries.iter().filter(|(_, e)| self.changed_meshes.contains(&e.mesh)).map(|(&k, _)| k);
            self.dirty.extend(users);
        }

        self.dirty.sort_unstable();
        self.dirty.dedup();
        for i in 0..self.dirty.len() {
            let entity = self.dirty[i];
            let Some(draw) = drawn(entity) else {
                self.forget(entity);
                continue;
            };
            let Some(&(local, _)) = self.meshes.get(&draw.mesh) else {
                // Not loaded yet: not drawn either. Again next step.
                self.forget(entity);
                self.pending.push(entity);
                continue;
            };
            let local = if draw.skinned {
                local.expanded(glam::Vec3::splat(local.size().max_element() * SKINNED_MARGIN))
            } else {
                local
            };
            let world = local.transformed(draw.world);
            match self.entries.get_mut(&entity) {
                Some(entry) => {
                    entry.mesh = draw.mesh;
                    self.tree.move_proxy(entry.proxy, world);
                }
                None => {
                    let proxy = self.tree.insert(world, entity);
                    self.entries.insert(entity, Entry { proxy, mesh: draw.mesh });
                }
            }
        }
    }

    fn forget(&mut self, entity: Entity) {
        if let Some(entry) = self.entries.remove(&entity) {
            self.tree.remove(entry.proxy);
        }
    }
}

/// Keeps the [`SceneBounds`] of the scene's meshes up to date, in its
/// output (tag [`BOUNDS`]): the world box of each [`MeshDraw`] and
/// [`SkinnedDraw`] entity (its mesh's bounds through its
/// [`WorldTransform`]) in a bounding volume tree.
///
/// Each step it touches only the entities whose draw or world transform
/// changed since the last one (`Changed<T>`, from database load), and
/// those whose mesh came or changed. A skinned mesh's box is its rest
/// pose's, grown by [`SKINNED_MARGIN`].
#[derive(Ports, Default)]
pub struct BoundsTree {
    #[input]
    pub moved: In<Changed<WorldTransform>>,
    #[input]
    pub mesh_draws: In<Changed<MeshDraw>>,
    #[input]
    pub skinned_draws: In<Changed<SkinnedDraw>>,
    #[input]
    pub draws: In<MeshQuery>,
    #[input]
    pub skinned: In<SkinnedQuery>,
    #[input]
    pub meshes: In<Assets<MeshBackend>>,
    /// The tree, kept here from step to step (not copied: readers borrow it).
    #[output(provides = BOUNDS)]
    pub bounds: Out<SceneBounds>,
}

impl Block for BoundsTree {
    fn process(&mut self, io: &Io) {
        let (moved, mesh_draws, skinned_draws) =
            (io.read(self.moved), io.read(self.mesh_draws), io.read(self.skinned_draws));
        let (draws, skinned, meshes) = (io.read(self.draws), io.read(self.skinned), io.read(self.meshes));
        let (draws, skinned, meshes) = (draws.view(), skinned.view(), meshes.view());
        let changed = (moved.set().iter().chain(moved.removed()))
            .chain(mesh_draws.set().iter().chain(mesh_draws.removed()))
            .chain(skinned_draws.set().iter().chain(skinned_draws.removed()))
            .copied();
        let world = |t: Option<&WorldTransform>| t.map_or(Mat4::IDENTITY, |w| w.matrix());
        io.write(self.bounds).update(changed, meshes.iter().map(|(key, mesh)| (key, mesh.bounds)), |entity| {
            if let Some((draw, transform, _)) = draws.get(entity) {
                Some(DrawnMesh { mesh: draw.mesh.key(), world: world(transform), skinned: false })
            } else {
                let (draw, transform, _, _) = skinned.get(entity)?;
                Some(DrawnMesh { mesh: draw.mesh.key(), world: world(transform), skinned: true })
            }
        });
    }
}

// ---- what each view sees -----------------------------------------------------------

/// Which views see each entity this frame ([`Visibility`]'s output, tag
/// [`VISIBLE`]): a bit per view, [`MAIN_VIEW`] the camera's,
/// [`cascade_view`] each shadow cascade's.
///
/// An entity without a box (no bounds tree entry: a sprite, text, a mesh
/// not loaded) is seen by every view: it's never culled.
#[derive(Clone, Debug, Default)]
pub struct Visible {
    /// By entity index: [`TRACKED`] (in the tree) and a bit per view.
    masks: Vec<u8>,
    views: usize,
}

/// Set in a mask when the entity is in the tree (its view bits mean
/// something).
const TRACKED: u8 = 0x80;
/// Every view's bit.
const ALL_VIEWS: u8 = (1 << MAX_VIEWS) - 1;

impl Visible {
    /// How many views this frame has (0 while there's nothing to draw into).
    pub fn views(&self) -> usize {
        self.views
    }

    /// The views that see `entity`, a bit each (bit `v` for view `v`).
    pub fn mask(&self, entity: Entity) -> u8 {
        match self.masks.get(entity.index() as usize) {
            Some(&m) if m & TRACKED != 0 => m & !TRACKED,
            _ => ALL_VIEWS,
        }
    }

    /// Whether `view` sees `entity`.
    pub fn sees(&self, view: usize, entity: Entity) -> bool {
        view < 8 && self.mask(entity) & (1 << view) != 0
    }

    /// Every entity seen by all `views` views (culling off).
    pub fn everything(&mut self, views: usize) {
        self.views = views.min(MAX_VIEWS);
        self.masks.clear();
    }

    /// Recompute for `views` from `bounds`: each view's query results in
    /// `hits` (one list per view, kept between frames), then the masks.
    pub fn compute(&mut self, bounds: &SceneBounds, views: &[Frustum], scratch: &mut VisibilityScratch) {
        let views = &views[..views.len().min(MAX_VIEWS)];
        self.views = views.len();
        self.masks.fill(0);
        for entity in bounds.entities() {
            *slot(&mut self.masks, entity) = TRACKED;
        }
        scratch.per_view.resize_with(views.len(), Default::default);
        // The views side by side: each walks the tree on its own.
        scratch.per_view[..views.len()].par_iter_mut().zip(views).for_each(|((stack, hits), frustum)| {
            hits.clear();
            bounds.tree.query_frustum(frustum, stack, |_, entity| hits.push(entity));
        });
        for (view, (_, hits)) in scratch.per_view[..views.len()].iter().enumerate() {
            for &entity in hits {
                *slot(&mut self.masks, entity) |= 1 << view;
            }
        }
    }
}

/// `entity`'s mask, the masks grown to hold it. (A function, not a
/// closure: a closure can't say its result borrows from its argument.)
fn slot(masks: &mut Vec<u8>, entity: Entity) -> &mut u8 {
    let i = entity.index() as usize;
    if masks.len() <= i {
        masks.resize(i + 1, 0);
    }
    &mut masks[i]
}

/// [`Visible::compute`]'s working memory, kept between frames.
#[derive(Default)]
pub struct VisibilityScratch {
    per_view: Vec<(QueryStack, Vec<Entity>)>,
}

/// Works out what each view of the frame sees ([`FrameInfo::views`]: the
/// camera, each shadow cascade): walks the bounds tree once per view, the
/// views side by side, and outputs [`Visible`] (tag [`VISIBLE`]). One block
/// for every view: how many cascades there are is a setting that can
/// change while running. With culling off ([`VisibilitySettings::cull`]),
/// every view sees everything.
#[derive(Ports, Default)]
pub struct Visibility {
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input(requests = BOUNDS)]
    pub bounds: In<SceneBounds>,
    #[output(provides = VISIBLE)]
    pub visible: Out<Visible>,
    #[state]
    scratch: VisibilityScratch,
}

impl Block for Visibility {
    fn process(&mut self, io: &Io) {
        let frame = io.read(self.frame);
        let views = frame.as_ref().map_or(&[][..], |f| &f.views[..]);
        let mut visible = io.write(self.visible);
        if frame.as_ref().is_some_and(|f| !f.visibility.cull) {
            visible.everything(views.len());
        } else {
            visible.compute(&io.read(self.bounds), views, &mut self.scratch);
        }
    }
}

/// Draws the bounding volume tree, when the project asks
/// ([`VisibilitySettings::show_bounds`]): every inner box, tinted by its
/// height (blue low, magenta high), and every mesh's box in green, as
/// debug drawing (output tag [`BOUNDS_DRAW`], drawn with the sim's).
#[derive(Ports, Default)]
pub struct ShowBounds {
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input(requests = BOUNDS)]
    pub bounds: In<SceneBounds>,
    #[output(provides = BOUNDS_DRAW)]
    pub draw: Out<DebugDraw>,
}

impl Block for ShowBounds {
    fn process(&mut self, io: &Io) {
        let mut draw = io.write(self.draw);
        *draw = DebugDraw::default();
        let frame = io.read(self.frame);
        if !frame.as_ref().is_some_and(|f| f.visibility.show_bounds) {
            return;
        }
        let bounds = io.read(self.bounds);
        let tallest = bounds.tree().height().max(1) as f32;
        bounds.tree().for_each_node(|aabb, height| {
            let color = if height == 0 {
                glam::Vec4::new(0.2, 1.0, 0.3, 1.0)
            } else {
                let t = height as f32 / tallest;
                glam::Vec4::new(0.3 + 0.7 * t, 0.4 * (1.0 - t), 1.0, 0.35 + 0.4 * t)
            };
            draw.aabb(aabb.min, aabb.max, color);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{Vec3, camera};
    use okami_ecs::World;

    fn key(n: u32) -> AssetKey {
        AssetKey::new(n, 0)
    }

    fn unit() -> Aabb {
        Aabb::new(Vec3::splat(-0.5), Vec3::splat(0.5))
    }

    fn at(x: f32) -> Mat4 {
        Mat4::from_translation(Vec3::new(x, 0.0, 0.0))
    }

    /// Looking down -Z from z = 10 at the origin; x from about -4 to 4 at z = 0.
    fn camera() -> Frustum {
        let proj = camera::rh::proj::directx::perspective(0.8, 1.0, 0.1, 100.0);
        Frustum::from_view_proj(proj * camera::rh::view::look_at_mat4(Vec3::Z * 10.0, Vec3::ZERO, Vec3::Y))
    }

    #[test]
    fn only_what_changed_is_touched_and_meshes_come_late() {
        let mut world = World::new();
        let (a, b, c) = (world.spawn(), world.spawn(), world.spawn());
        let mut drawn: HashMap<Entity, DrawnMesh> = HashMap::new();
        drawn.insert(a, DrawnMesh { mesh: key(1), world: at(0.0), skinned: false });
        drawn.insert(b, DrawnMesh { mesh: key(2), world: at(20.0), skinned: false });
        let mut bounds = SceneBounds::default();

        // Mesh 2 isn't loaded yet: b waits.
        bounds.update([a, b, c], [(key(1), unit())], |e| drawn.get(&e).copied());
        assert!(bounds.contains(a) && !bounds.contains(b) && !bounds.contains(c));
        // It loads: b gets its box without being "changed".
        bounds.update([], [(key(1), unit()), (key(2), unit())], |e| drawn.get(&e).copied());
        assert!(bounds.contains(b));
        assert!(bounds.fat_aabb(b).unwrap().contains_point(Vec3::new(20.0, 0.0, 0.0)));

        // a moves, but nobody says so: its box stays (only changes are read).
        drawn.get_mut(&a).unwrap().world = at(50.0);
        bounds.update([], [(key(1), unit()), (key(2), unit())], |e| drawn.get(&e).copied());
        assert!(bounds.fat_aabb(a).unwrap().contains_point(Vec3::ZERO));
        bounds.update([a], [(key(1), unit()), (key(2), unit())], |e| drawn.get(&e).copied());
        assert!(bounds.fat_aabb(a).unwrap().contains_point(Vec3::new(50.0, 0.0, 0.0)));

        // Mesh 1 reloads bigger: its user is redone.
        let big = Aabb::new(Vec3::splat(-5.0), Vec3::splat(5.0));
        bounds.update([], [(key(1), big), (key(2), unit())], |e| drawn.get(&e).copied());
        assert!(bounds.fat_aabb(a).unwrap().contains(big.transformed(at(50.0))));

        // b's draw goes.
        drawn.remove(&b);
        bounds.update([b], [(key(1), big), (key(2), unit())], |e| drawn.get(&e).copied());
        assert!(!bounds.contains(b));
        assert_eq!(bounds.len(), 1);
        bounds.tree().validate().unwrap();
    }

    #[test]
    fn skinned_boxes_are_grown() {
        let mut world = World::new();
        let e = world.spawn();
        let mut bounds = SceneBounds::default();
        let draw = DrawnMesh { mesh: key(1), world: Mat4::IDENTITY, skinned: true };
        bounds.update([e], [(key(1), unit())], |_| Some(draw));
        // Half the longest side (1) on every side: out to 1.0.
        assert!(bounds.fat_aabb(e).unwrap().contains(Aabb::new(Vec3::splat(-1.0), Vec3::splat(1.0))));
    }

    #[test]
    fn each_view_sees_what_is_in_its_frustum() {
        let mut world = World::new();
        let (seen, beside, behind, untracked) = (world.spawn(), world.spawn(), world.spawn(), world.spawn());
        let places = [(seen, at(0.0)), (beside, at(30.0)), (behind, Mat4::from_translation(Vec3::Z * 20.0))];
        let mut bounds = SceneBounds::default();
        bounds.update(places.map(|(e, _)| e), [(key(1), unit())], |e| {
            places.iter().find(|(p, _)| *p == e).map(|&(_, world)| DrawnMesh { mesh: key(1), world, skinned: false })
        });

        // View 1: a box around x = 30, like a cascade's.
        let ortho = camera::rh::proj::directx::orthographic(-2.0, 2.0, -2.0, 2.0, 0.0, 20.0);
        let side = Frustum::from_view_proj(
            ortho * camera::rh::view::look_at_mat4(Vec3::new(30.0, 10.0, 0.0), Vec3::new(30.0, 0.0, 0.0), -Vec3::Z),
        );
        let mut visible = Visible::default();
        let mut scratch = VisibilityScratch::default();
        visible.compute(&bounds, &[camera(), side], &mut scratch);
        assert_eq!(visible.views(), 2);
        assert_eq!(visible.mask(seen), 0b01);
        assert_eq!(visible.mask(beside), 0b10);
        assert_eq!(visible.mask(behind), 0b00);
        assert_eq!(visible.mask(untracked), ALL_VIEWS, "not in the tree: never culled");
        assert!(visible.sees(MAIN_VIEW, seen) && !visible.sees(MAIN_VIEW, beside));

        // Next frame, one view: nothing left over from the last.
        visible.compute(&bounds, &[side], &mut scratch);
        assert_eq!((visible.mask(seen), visible.mask(beside)), (0, 0b01));
    }
}

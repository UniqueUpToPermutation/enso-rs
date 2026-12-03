//! The entity hierarchy ([`Parent`], [`Children`]), world transforms
//! ([`WorldTransform`], [`propagate_transforms`]) and [`Name`]
//! (docs/design/scenes.md S6, S11).

use enso_asset::Transform;
use glam::Mat4;
use serde::{Deserialize, Serialize};

use crate::{Component, Entity, World};

/// An entity's name, as a scene file gives it: how game blocks find
/// "cube" (`Query<(Name, ..)>`). Not unique: two instances of a scene
/// have the same names.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Name(pub String);

impl Name {
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Component for Name {}

/// The entity this one is a child of. Setting it (insert, a store, a
/// delta) moves the entity under the parent; removing it makes the entity
/// a root again. The world keeps the parents' [`Children`] in step, and
/// refuses a `Parent` that doesn't exist or would make a cycle (the
/// entity itself, or one of its descendants): the write is dropped.
///
/// Read-only once set (no `get_mut` can change it behind the world's
/// back): set a new `Parent` to move an entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Parent(Entity);

impl Parent {
    pub fn new(parent: Entity) -> Self {
        Self(parent)
    }

    pub fn get(self) -> Entity {
        self.0
    }
}

impl Component for Parent {
    fn map_entities(&mut self, map: &mut dyn FnMut(Entity) -> Entity) {
        self.0 = map(self.0);
    }
}

/// An entity's children, in the order they got their [`Parent`]. Kept by
/// the world (set a child's `Parent` instead): inserting or removing a
/// `Children` yourself is refused, and deltas don't need to carry it (the
/// receiving world rebuilds it from `Parent`). Despawning an entity
/// despawns its children.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Children(pub(crate) Vec<Entity>);

impl Children {
    pub fn as_slice(&self) -> &[Entity] {
        &self.0
    }

    pub fn iter(&self) -> impl Iterator<Item = Entity> + '_ {
        self.0.iter().copied()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Component for Children {}

/// Where an entity is in the world: its [`Transform`] (local, relative to
/// its parent) times every ancestor's. Written by
/// [`propagate_transforms`]; the renderer draws by it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct WorldTransform(pub Mat4);

impl WorldTransform {
    pub const IDENTITY: Self = Self(Mat4::IDENTITY);

    pub fn matrix(&self) -> Mat4 {
        self.0
    }
}

impl Component for WorldTransform {}

/// Bring every [`WorldTransform`] up to date with the hierarchy: an entity
/// has one when it has a [`Transform`] or a [`Parent`], and it is the
/// parent's world transform (identity for a root) times the entity's own
/// `Transform` (identity if it has none, so a child of an untransformed
/// group still follows its ancestors). Stale ones are removed.
///
/// Writes only values that changed, so a world that is watched sends only
/// those. The sim runs it each step after its writes are applied and
/// before its deltas are made ([`EcsParallel::after_writes`]), so a frame
/// never draws last step's hierarchy.
///
/// [`EcsParallel::after_writes`]: crate::EcsParallel::after_writes
pub fn propagate_transforms(world: &mut World) {
    let has_parent = |world: &World, e: Entity| world.get::<Parent>(e).is_some();
    // Roots: entities without a parent that have a Transform or children.
    let mut stack: Vec<(Entity, Mat4)> = Vec::new();
    if let Some(transforms) = world.storage::<Transform>() {
        stack.extend(transforms.entities().iter().filter(|&&e| !has_parent(world, e)).map(|&e| (e, Mat4::IDENTITY)));
    }
    if let Some(children) = world.storage::<Children>() {
        let untransformed = |e: Entity| world.get::<Transform>(e).is_none() && !has_parent(world, e);
        stack.extend(children.entities().iter().filter(|&&e| untransformed(e)).map(|&e| (e, Mat4::IDENTITY)));
    }

    let mut computed: Vec<(Entity, Mat4)> = Vec::new();
    while let Some((entity, parent)) = stack.pop() {
        let local = world.get::<Transform>(entity);
        let matrix = match local {
            Some(t) => parent * t.to_matrix(),
            None => parent,
        };
        if local.is_some() || has_parent(world, entity) {
            computed.push((entity, matrix));
        }
        if let Some(children) = world.get::<Children>(entity) {
            stack.extend(children.iter().map(|child| (child, matrix)));
        }
    }

    for &(entity, matrix) in &computed {
        if world.get::<WorldTransform>(entity).map(|w| w.0) != Some(matrix) {
            world.insert(entity, WorldTransform(matrix));
        }
    }
    computed.sort_unstable_by_key(|&(e, _)| e);
    let stale: Vec<Entity> = world
        .storage::<WorldTransform>()
        .map(|s| s.entities().iter().copied().filter(|e| computed.binary_search_by_key(e, |&(c, _)| c).is_err()).collect())
        .unwrap_or_default();
    for entity in stale {
        world.remove::<WorldTransform>(entity);
    }
}

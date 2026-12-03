//! The entity hierarchy ([`Parent`], [`Children`]), world transforms
//! ([`WorldTransform`], the [`Propagate`] block) and [`Name`]
//! (docs/design/scenes.md S6, S11).

use enso_asset::Transform;
use enso_block::{Block, In, Io, Out, Ports};
use glam::Mat4;
use serde::{Deserialize, Serialize};

use crate::{Component, Entity, Query, Store, Without};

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
/// its parent) times every ancestor's. Written by [`Propagate`]; the
/// renderer draws by it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct WorldTransform(pub Mat4);

impl WorldTransform {
    pub const IDENTITY: Self = Self(Mat4::IDENTITY);

    pub fn matrix(&self) -> Mat4 {
        self.0
    }
}

impl Component for WorldTransform {}

/// [`Propagate`]'s query for roots without a transform.
pub type Groups = Query<(Children, Without<Parent>, Without<Transform>)>;

/// Keeps every [`WorldTransform`] up to date with the hierarchy, a block
/// in the Parallel phase: like any block that writes the world, it runs
/// before database store. An entity has a world transform when it has a
/// [`Transform`] or a [`Parent`]: its parent's world transform (identity
/// for a root) times its own `Transform` (identity if it has none, so a
/// child of an untransformed group still follows its ancestors). Stale
/// ones are removed.
///
/// It reads the world as it was at the start of the step (its queries), so
/// a `Transform` written this step shows in the `WorldTransform` the step
/// after. Writes only values that changed, so a watched world sends only
/// those.
#[derive(Ports, Default)]
pub struct Propagate {
    /// Roots with a transform.
    #[input]
    pub roots: In<Query<(Transform, Without<Parent>)>>,
    /// Roots without one, that have children (a group).
    #[input]
    pub groups: In<Groups>,
    #[input]
    pub transforms: In<Query<(Transform,)>>,
    #[input]
    pub children: In<Query<(Children,)>>,
    #[input]
    pub world_transforms: In<Query<(WorldTransform,)>>,
    #[output]
    pub write: Out<Store<WorldTransform>>,
    /// Reused each step.
    stack: Vec<(Entity, Mat4, bool)>,
    computed: Vec<(Entity, Mat4)>,
}

impl Block for Propagate {
    fn process(&mut self, io: &Io) {
        let (roots, groups) = (io.read(self.roots), io.read(self.groups));
        let (transforms, children) = (io.read(self.transforms), io.read(self.children));
        let current = io.read(self.world_transforms);
        let (transforms, children, current) = (transforms.view(), children.view(), current.view());

        // (entity, its parent's world transform, whether it has a parent)
        self.stack.clear();
        self.stack.extend(roots.entities().iter().map(|&e| (e, Mat4::IDENTITY, false)));
        self.stack.extend(groups.entities().iter().map(|&e| (e, Mat4::IDENTITY, false)));
        self.computed.clear();
        while let Some((entity, parent, has_parent)) = self.stack.pop() {
            let local = transforms.get(entity).map(|(t,)| t);
            let matrix = match local {
                Some(t) => parent * t.to_matrix(),
                None => parent,
            };
            if local.is_some() || has_parent {
                self.computed.push((entity, matrix));
            }
            if let Some((kids,)) = children.get(entity) {
                self.stack.extend(kids.iter().map(|child| (child, matrix, true)));
            }
        }

        let mut write = io.write(self.write);
        for &(entity, matrix) in &self.computed {
            if current.get(entity).map(|(w,)| w.0) != Some(matrix) {
                write.set(entity, WorldTransform(matrix));
            }
        }
        self.computed.sort_unstable_by_key(|&(e, _)| e);
        for (entity, _) in current.iter() {
            if self.computed.binary_search_by_key(&entity, |&(e, _)| e).is_err() {
                write.remove(entity);
            }
        }
    }
}

//! [`World`]: the entities and their components.

use std::{any::TypeId, collections::HashMap};

use crate::{
    Component, ComponentSet, EcsDelta, Entity, SparseSet,
    entity::Entities,
    storage::AnyStorage,
};

/// Every entity and component of one ECS. Blocks never change it
/// directly: they read it through queries and stage changes through
/// stores, which ECS store applies at the end of the step. Change it
/// directly only to set it up, or between steps ([`Ecs::world_mut`]).
///
/// [`Ecs::world_mut`]: crate::Ecs::world_mut
#[derive(Default)]
pub struct World {
    entities: Entities,
    storages: HashMap<TypeId, Box<dyn AnyStorage>>,
    /// Staged changes that came to nothing (their entity was gone).
    dropped: u64,
    /// Component sets whose changes are recorded, for [`EcsDelta`]s.
    watches: Vec<Watch>,
    /// For each set this world receives deltas of: the sender's entities
    /// and the ones they are here.
    maps: HashMap<TypeId, EntityMap>,
}

/// One watched [`ComponentSet`]: which entities each of its types was
/// changed on since the last [`World::collect`].
#[derive(Default)]
struct Watch {
    /// `None` only while taken out (see `collect`).
    set: Option<TypeId>,
    types: Vec<TypeId>,
    /// Per type, the entities set or removed on (repeats allowed).
    logs: Vec<Vec<Entity>>,
    despawned: Vec<Entity>,
    /// Not collected yet: the first delta holds every value.
    fresh: bool,
    /// Reused when removing repeats.
    scratch: Vec<(Entity, u32)>,
}

/// Remove repeats from `log`, keeping the first of each (so the order
/// changes were first made in stays).
fn dedup(log: &mut Vec<Entity>, scratch: &mut Vec<(Entity, u32)>) {
    scratch.clear();
    scratch.extend(log.iter().enumerate().map(|(i, &e)| (e, i as u32)));
    scratch.sort_unstable();
    scratch.dedup_by_key(|(e, _)| *e);
    scratch.sort_unstable_by_key(|&(_, i)| i);
    log.clear();
    log.extend(scratch.iter().map(|&(e, _)| e));
}

/// A sender's entities and the ones they are in the receiving world.
#[derive(Default)]
#[doc(hidden)]
pub struct EntityMap(HashMap<Entity, Entity>);

impl EntityMap {
    pub fn local(&self, source: Entity) -> Option<Entity> {
        self.0.get(&source).copied()
    }

    pub fn local_or_spawn(&mut self, source: Entity, world: &mut World) -> Entity {
        *self.0.entry(source).or_insert_with(|| world.spawn())
    }
}

impl World {
    pub fn new() -> Self {
        Self::default()
    }

    /// A new entity, with no components.
    pub fn spawn(&mut self) -> Entity {
        self.entities.spawn()
    }

    /// Remove `entity` and all its components. `false`: it didn't exist.
    pub fn despawn(&mut self, entity: Entity) -> bool {
        if !self.entities.despawn(entity) {
            return false;
        }
        for watch in &mut self.watches {
            let had = watch.types.iter().any(|t| self.storages.get(t).is_some_and(|s| s.contains_entity(entity)));
            if had && !watch.fresh {
                watch.despawned.push(entity);
            }
        }
        for storage in self.storages.values_mut() {
            storage.remove_entity(entity);
        }
        true
    }

    /// Whether `entity` exists (a placeholder or a despawned one doesn't).
    pub fn contains(&self, entity: Entity) -> bool {
        self.entities.is_alive(entity)
    }

    /// Give `entity` a `T` (replacing any it had). `false`: it doesn't
    /// exist, and nothing changed.
    pub fn insert<T: Component>(&mut self, entity: Entity, value: T) -> bool {
        if !self.contains(entity) {
            return false;
        }
        self.storage_mut::<T>().insert(entity, value);
        self.touch::<T>(entity);
        true
    }

    /// Take `entity`'s `T` away.
    pub fn remove<T: Component>(&mut self, entity: Entity) -> Option<T> {
        let removed = self.storages.get_mut(&TypeId::of::<T>())?.as_any_mut().downcast_mut::<SparseSet<T>>()?.remove(entity)?;
        self.touch::<T>(entity);
        Some(removed)
    }

    pub fn get<T: Component>(&self, entity: Entity) -> Option<&T> {
        self.storage::<T>()?.get(entity)
    }

    /// `entity`'s `T`, to change in place (directly: setting up, or
    /// between steps; blocks stage changes through stores instead). Counts
    /// as a change for watches, whether or not you change it.
    pub fn get_mut<T: Component>(&mut self, entity: Entity) -> Option<&mut T> {
        self.get::<T>(entity)?;
        self.touch::<T>(entity);
        self.storages.get_mut(&TypeId::of::<T>())?.as_any_mut().downcast_mut::<SparseSet<T>>()?.get_mut(entity)
    }

    /// How many entities exist.
    pub fn len(&self) -> usize {
        self.entities.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Every entity, in index order.
    pub fn entities(&self) -> impl Iterator<Item = Entity> + '_ {
        self.entities.iter()
    }

    /// All the `T`s (`None`: no entity ever had one).
    pub fn storage<T: Component>(&self) -> Option<&SparseSet<T>> {
        self.storages.get(&TypeId::of::<T>())?.as_any().downcast_ref()
    }

    fn storage_mut<T: Component>(&mut self) -> &mut SparseSet<T> {
        self.storages
            .entry(TypeId::of::<T>())
            .or_insert_with(|| Box::new(SparseSet::<T>::default()))
            .as_any_mut()
            .downcast_mut()
            .expect("storages are keyed by their type")
    }

    /// Staged changes that came to nothing because their entity was gone
    /// (despawned, or a placeholder of another step). Never an error: a
    /// block can't know what others did this step.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    pub(crate) fn count_dropped(&mut self) {
        self.dropped += 1;
    }

    // ---- deltas ---------------------------------------------------------------------

    /// Record changes to the components of `S` from now on, for
    /// [`collect`](Self::collect). Watching a set already watched changes
    /// nothing. ECS store does this for its delta pins.
    pub fn watch<S: ComponentSet>(&mut self) {
        let set = TypeId::of::<S>();
        if !self.watches.iter().any(|w| w.set == Some(set)) {
            let types = S::types();
            let logs = types.iter().map(|_| Vec::new()).collect();
            self.watches.push(Watch { set: Some(set), types, logs, fresh: true, ..Watch::default() });
        }
    }

    /// Stop recording changes for every set but `keep` (ECS store, rebuilt
    /// without some delta pin).
    pub(crate) fn keep_watches(&mut self, keep: &[TypeId]) {
        self.watches.retain(|w| w.set.is_some_and(|s| keep.contains(&s)));
    }

    /// Whether changes to `S` are recorded.
    pub fn is_watched<S: ComponentSet>(&self) -> bool {
        self.watches.iter().any(|w| w.set == Some(TypeId::of::<S>()))
    }

    /// Fill `delta` (cleared first) with what changed in `S` since the
    /// last `collect` of `S`: each value set (as it is now), each removed,
    /// each entity that had one and was despawned. The first collect of a
    /// set (watched now if it wasn't) holds **every** value instead, so it
    /// describes the whole set. Changes are recorded until collected:
    /// collect every step.
    pub fn collect<S: ComponentSet>(&mut self, delta: &mut EcsDelta<S>) {
        delta.clear();
        self.watch::<S>();
        let set = TypeId::of::<S>();
        let Some(index) = self.watches.iter().position(|w| w.set == Some(set)) else { return };
        // Out while it reads the world.
        let mut watch = std::mem::take(&mut self.watches[index]);
        let (columns, despawned) = delta.parts_mut();
        if watch.fresh {
            S::collect(columns, self, None);
            watch.fresh = false;
        } else {
            for log in &mut watch.logs {
                dedup(log, &mut watch.scratch);
            }
            S::collect(columns, self, Some(&watch.logs));
            despawned.append(&mut watch.despawned);
        }
        for log in &mut watch.logs {
            log.clear();
        }
        self.watches[index] = watch;
    }

    /// Bring this world up to date with `delta`, the next of its sender's
    /// deltas of `S`, emptying it. The sender's entities become entities
    /// of this world (made when first seen, kept per set: see
    /// [`mirrored`](Self::mirrored)).
    pub fn apply_delta<S: ComponentSet>(&mut self, delta: &mut EcsDelta<S>) {
        let set = TypeId::of::<S>();
        let mut map = self.maps.remove(&set).unwrap_or_default();
        let (columns, despawned) = delta.parts_mut();
        S::apply(columns, self, &mut map);
        for source in despawned.drain(..) {
            if let Some(local) = map.0.remove(&source) {
                self.despawn(local);
            }
        }
        self.maps.insert(set, map);
    }

    /// The entity of this world that the sender's `source` is, for deltas of
    /// `S` (`None`: none set it yet, or it was despawned).
    pub fn mirrored<S: ComponentSet>(&self, source: Entity) -> Option<Entity> {
        self.maps.get(&TypeId::of::<S>())?.local(source)
    }

    fn touch<T: Component>(&mut self, entity: Entity) {
        let ty = TypeId::of::<T>();
        for watch in &mut self.watches {
            if watch.fresh {
                continue;
            }
            if let Some(i) = watch.types.iter().position(|&t| t == ty) {
                watch.logs[i].push(entity);
            }
        }
    }
}

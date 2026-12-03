//! [`World`]: the entities and their components.

use std::{
    any::{Any, TypeId},
    collections::HashMap,
};

use enso_asset::AssetKey;

use crate::{
    AssetSet, Children, Component, ComponentSet, DatabaseDelta, Entity, Parent, SparseSet,
    delta::Logs,
    entity::Entities,
    storage::AnyStorage,
};

/// Every entity and component of one ECS, and its **asset section**:
/// components kept by [`AssetKey`] (a path) instead of by entity, with no
/// spawning or despawning (an asset is there while it has a component).
/// Blocks never change it
/// directly: they read it through queries and stage changes through
/// stores, which database store applies at the end of the step. Change it
/// directly only to set it up, or between steps ([`Ecs::world_mut`]).
///
/// [`Ecs::world_mut`]: crate::Ecs::world_mut
#[derive(Default)]
pub struct World {
    entities: Entities,
    storages: HashMap<TypeId, Box<dyn AnyStorage>>,
    /// The asset section: per type, an `AssetSet<T>`.
    assets: HashMap<TypeId, Box<dyn Any + Send + Sync>>,
    /// Staged changes that came to nothing (their entity was gone).
    dropped: u64,
    /// Component sets whose changes are recorded, for [`DatabaseDelta`]s.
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
    /// Per type, the asset keys set or removed on (repeats allowed).
    asset_logs: Vec<Vec<AssetKey>>,
    despawned: Vec<Entity>,
    /// Not collected yet: the first delta holds every value.
    fresh: bool,
    /// Reused when removing repeats.
    scratch: Vec<(Entity, u32)>,
    asset_scratch: Vec<(AssetKey, u32)>,
}

/// Remove repeats from `log`, keeping the first of each (so the order
/// changes were first made in stays).
fn dedup<K: Copy + Ord>(log: &mut Vec<K>, scratch: &mut Vec<(K, u32)>) {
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

    /// Remove `entity`, all its components and all its descendants
    /// ([`Children`]), children first. `false`: it didn't exist.
    pub fn despawn(&mut self, entity: Entity) -> bool {
        if !self.contains(entity) {
            return false;
        }
        if let Some(children) = self.get::<Children>(entity).map(|c| c.0.clone()) {
            for child in children {
                self.despawn(child);
            }
        }
        if let Some(parent) = self.get::<Parent>(entity).map(|p| p.get()) {
            self.unlink_child(parent, entity);
        }
        self.entities.despawn(entity);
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
    ///
    /// The hierarchy is kept here: a [`Parent`] that doesn't exist or would
    /// make a cycle is refused (`false`), and so is a [`Children`] (the
    /// world keeps those).
    pub fn insert<T: Component>(&mut self, entity: Entity, value: T) -> bool {
        if !self.contains(entity) {
            return false;
        }
        let any = &value as &dyn Any;
        if any.is::<Children>() {
            return false;
        }
        if let Some(&parent) = any.downcast_ref::<Parent>() {
            return self.set_parent(entity, parent.get());
        }
        self.storage_mut::<T>().insert(entity, value);
        self.touch::<T>(entity);
        true
    }

    /// Take `entity`'s `T` away. Removing a [`Parent`] makes the entity a
    /// root; a [`Children`] can't be removed (`None`).
    pub fn remove<T: Component>(&mut self, entity: Entity) -> Option<T> {
        if TypeId::of::<T>() == TypeId::of::<Children>() {
            return None;
        }
        let removed = self.storages.get_mut(&TypeId::of::<T>())?.as_any_mut().downcast_mut::<SparseSet<T>>()?.remove(entity)?;
        self.touch::<T>(entity);
        if let Some(parent) = (&removed as &dyn Any).downcast_ref::<Parent>() {
            self.unlink_child(parent.get(), entity);
        }
        Some(removed)
    }

    // ---- the hierarchy ----------------------------------------------------------------

    /// Move `entity` under `parent` (both exist; checked for cycles).
    fn set_parent(&mut self, entity: Entity, parent: Entity) -> bool {
        if !self.contains(parent) || self.is_ancestor_or_self(entity, parent) {
            return false;
        }
        let old = self.get::<Parent>(entity).map(|p| p.get());
        if old == Some(parent) {
            return true;
        }
        self.storage_mut::<Parent>().insert(entity, Parent::new(parent));
        self.touch::<Parent>(entity);
        if let Some(old) = old {
            self.unlink_child(old, entity);
        }
        match self.storage_mut::<Children>().get_mut(parent) {
            Some(children) => children.0.push(entity),
            None => self.storage_mut::<Children>().insert(parent, Children(vec![entity])),
        }
        self.touch::<Children>(parent);
        true
    }

    /// Whether `ancestor` is `entity` or above it.
    fn is_ancestor_or_self(&self, ancestor: Entity, mut entity: Entity) -> bool {
        loop {
            if entity == ancestor {
                return true;
            }
            match self.get::<Parent>(entity) {
                Some(parent) => entity = parent.get(),
                None => return false,
            }
        }
    }

    fn unlink_child(&mut self, parent: Entity, child: Entity) {
        let Some(children) = self.storage_mut::<Children>().get_mut(parent) else { return };
        children.0.retain(|&c| c != child);
        if children.0.is_empty() {
            self.storage_mut::<Children>().remove(parent);
        }
        self.touch::<Children>(parent);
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

    // ---- the asset section ----------------------------------------------------------

    /// Set the asset `key`'s `T` (replacing any it had). Any key may have
    /// components: there's nothing to spawn.
    pub fn set_asset<T: Component>(&mut self, key: AssetKey, value: T) {
        self.asset_storage_mut::<T>().insert(key, value);
        self.touch_asset::<T>(key);
    }

    /// Take the asset `key`'s `T` away.
    pub fn remove_asset<T: Component>(&mut self, key: AssetKey) -> Option<T> {
        let removed = self.assets.get_mut(&TypeId::of::<T>())?.downcast_mut::<AssetSet<T>>()?.remove(key)?;
        self.touch_asset::<T>(key);
        Some(removed)
    }

    pub fn asset<T: Component>(&self, key: AssetKey) -> Option<&T> {
        self.asset_storage::<T>()?.get(key)
    }

    /// The asset `key`'s `T`, to change in place (directly; blocks stage
    /// changes through `AssetStore`s). Counts as a change for watches.
    pub fn asset_mut<T: Component>(&mut self, key: AssetKey) -> Option<&mut T> {
        self.asset::<T>(key)?;
        self.touch_asset::<T>(key);
        self.assets.get_mut(&TypeId::of::<T>())?.downcast_mut::<AssetSet<T>>()?.get_mut(key)
    }

    /// Every asset's `T` (`None`: no asset ever had one).
    pub fn asset_storage<T: Component>(&self) -> Option<&AssetSet<T>> {
        self.assets.get(&TypeId::of::<T>())?.downcast_ref()
    }

    fn asset_storage_mut<T: Component>(&mut self) -> &mut AssetSet<T> {
        self.assets
            .entry(TypeId::of::<T>())
            .or_insert_with(|| Box::new(AssetSet::<T>::default()))
            .downcast_mut()
            .expect("asset storages are keyed by their type")
    }

    // ---- entities ---------------------------------------------------------------------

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
    /// nothing. Database store does this for its delta pins.
    pub fn watch<S: ComponentSet>(&mut self) {
        let set = TypeId::of::<S>();
        if !self.watches.iter().any(|w| w.set == Some(set)) {
            let types = S::types();
            let logs = types.iter().map(|_| Vec::new()).collect();
            let asset_logs = types.iter().map(|_| Vec::new()).collect();
            self.watches.push(Watch { set: Some(set), types, logs, asset_logs, fresh: true, ..Watch::default() });
        }
    }

    /// Stop recording changes for every set but `keep` (database store, rebuilt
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
    /// each entity that had one and was despawned; the same for assets
    /// (by key). The first collect of a
    /// set (watched now if it wasn't) holds **every** value instead, so it
    /// describes the whole set. Changes are recorded until collected:
    /// collect every step.
    pub fn collect<S: ComponentSet>(&mut self, delta: &mut DatabaseDelta<S>) {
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
            for log in &mut watch.asset_logs {
                dedup(log, &mut watch.asset_scratch);
            }
            S::collect(columns, self, Some(Logs { entities: &watch.logs, assets: &watch.asset_logs }));
            despawned.append(&mut watch.despawned);
        }
        for log in &mut watch.logs {
            log.clear();
        }
        for log in &mut watch.asset_logs {
            log.clear();
        }
        self.watches[index] = watch;
    }

    /// Bring this world up to date with `delta`, the next of its sender's
    /// deltas of `S`, emptying it. The sender's entities become entities
    /// of this world (made when first seen, kept per set: see
    /// [`mirrored`](Self::mirrored)); assets keep their keys (a path means
    /// the same in every world).
    pub fn apply_delta<S: ComponentSet>(&mut self, delta: &mut DatabaseDelta<S>) {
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

    fn touch_asset<T: Component>(&mut self, key: AssetKey) {
        let ty = TypeId::of::<T>();
        for watch in &mut self.watches {
            if watch.fresh {
                continue;
            }
            if let Some(i) = watch.types.iter().position(|&t| t == ty) {
                watch.asset_logs[i].push(key);
            }
        }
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

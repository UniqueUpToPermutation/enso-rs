//! [`World`]: the entities and their components.

use std::{any::TypeId, collections::HashMap};

use crate::{
    Component, Entity, SparseSet,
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
        true
    }

    /// Take `entity`'s `T` away.
    pub fn remove<T: Component>(&mut self, entity: Entity) -> Option<T> {
        self.storages.get_mut(&TypeId::of::<T>())?.as_any_mut().downcast_mut::<SparseSet<T>>()?.remove(entity)
    }

    pub fn get<T: Component>(&self, entity: Entity) -> Option<&T> {
        self.storage::<T>()?.get(entity)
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
}

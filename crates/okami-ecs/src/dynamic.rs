//! [`DynamicDelta`]: a set of entities and their components, of any types,
//! chosen at run time (a scene file's).

use std::any::{Any, TypeId};

use crate::{Changes, Component, Entity, World};

/// One component type's values in a [`DynamicDelta`], type-erased.
trait Column: Send + Sync {
    fn component(&self) -> TypeId;
    fn type_name(&self) -> &'static str;
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
    fn clone_box(&self) -> Box<dyn Column>;
    /// Give each `local[i]` a copy of the values set on entity `i`.
    fn spawn_into(&self, world: &mut World, local: &[Entity]);
}

impl<T: Component + Clone> Column for Changes<T> {
    fn component(&self) -> TypeId {
        TypeId::of::<T>()
    }
    fn type_name(&self) -> &'static str {
        std::any::type_name::<T>()
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
    fn clone_box(&self) -> Box<dyn Column> {
        Box::new(self.clone())
    }
    fn spawn_into(&self, world: &mut World, local: &[Entity]) {
        let map = |e: Entity| if e.generation() == 0 { local.get(e.index() as usize).copied().unwrap_or(e) } else { e };
        for (source, value) in self.iter() {
            let (Some(value), Some(&entity)) = (value, local.get(source.index() as usize)) else { continue };
            let mut value = value.clone();
            value.map_entities(&mut |e| map(e));
            world.insert(entity, value);
        }
    }
}

/// Entities and their components, of any [`Component`] types (each
/// `Clone`), chosen at run time: what a scene file holds (a
/// [`ComponentRegistry`](crate::ComponentRegistry) reads values into one
/// by name). The dynamic sibling of [`DatabaseDelta`](crate::DatabaseDelta),
/// whose set of types is fixed at compile time.
///
/// Its entities are its own, numbered in the order they were made
/// ([`spawn`](Self::spawn)); every entity a value refers to (a
/// [`Parent`](crate::Parent)) must be one of them.
/// [`spawn_into`](Self::spawn_into) makes fresh entities for them in a
/// world, as many times as you like (one instance each time).
#[derive(Default)]
pub struct DynamicDelta {
    entities: u32,
    columns: Vec<Box<dyn Column>>,
}

impl Clone for DynamicDelta {
    fn clone(&self) -> Self {
        Self { entities: self.entities, columns: self.columns.iter().map(|c| c.clone_box()).collect() }
    }
}

impl std::fmt::Debug for DynamicDelta {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DynamicDelta")
            .field("entities", &self.entities)
            .field("types", &self.columns.iter().map(|c| c.type_name()).collect::<Vec<_>>())
            .finish()
    }
}

impl DynamicDelta {
    pub fn new() -> Self {
        Self::default()
    }

    /// A new entity of this delta: the next number.
    pub fn spawn(&mut self) -> Entity {
        let entity = Entity::numbered(self.entities);
        self.entities += 1;
        entity
    }

    /// How many entities it has.
    pub fn len(&self) -> usize {
        self.entities as usize
    }

    pub fn is_empty(&self) -> bool {
        self.entities == 0
    }

    /// Its entities, in order.
    pub fn entities(&self) -> impl Iterator<Item = Entity> {
        (0..self.entities).map(Entity::numbered)
    }

    /// Whether `entity` is one of this delta's.
    pub fn contains(&self, entity: Entity) -> bool {
        entity.generation() == 0 && entity.index() < self.entities
    }

    /// Give `entity` (one of this delta's) a `T`. `false`: it isn't one
    /// of this delta's, and nothing changed.
    pub fn set<T: Component + Clone>(&mut self, entity: Entity, value: T) -> bool {
        if !self.contains(entity) {
            return false;
        }
        let column = match self.columns.iter().position(|c| c.component() == TypeId::of::<T>()) {
            Some(i) => &mut self.columns[i],
            None => {
                self.columns.push(Box::new(Changes::<T>::default()));
                self.columns.last_mut().expect("just pushed")
            }
        };
        column.as_any_mut().downcast_mut::<Changes<T>>().expect("columns are keyed by their type").set(entity, value);
        true
    }

    /// Every `T` set (`None`: none was).
    pub fn changes<T: Component>(&self) -> Option<&Changes<T>> {
        self.columns.iter().find(|c| c.component() == TypeId::of::<T>())?.as_any().downcast_ref()
    }

    /// `entity`'s `T` (the last set).
    pub fn get<T: Component>(&self, entity: Entity) -> Option<&T> {
        self.changes::<T>()?.iter().filter(|&(e, _)| e == entity).last()?.1
    }

    /// The component types it holds (their Rust names), in the order first set.
    pub fn types(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.columns.iter().map(|c| c.type_name())
    }

    /// Make a fresh entity in `world` for each of this delta's, in order,
    /// and give it copies of its values (entities they refer to mapped to
    /// the fresh ones): an instance. Returns the fresh entities, `[i]`
    /// being this delta's entity `i`. Types apply in the order first set;
    /// writes the world refuses (a `Parent` making a cycle) are skipped.
    pub fn spawn_into(&self, world: &mut World) -> Vec<Entity> {
        let local: Vec<Entity> = (0..self.entities).map(|_| world.spawn()).collect();
        for column in &self.columns {
            column.spawn_into(world, &local);
        }
        local
    }
}

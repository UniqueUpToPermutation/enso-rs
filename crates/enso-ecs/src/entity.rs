//! [`Entity`]: a generational index, and the allocator behind it.

use std::sync::atomic::{AtomicU32, Ordering};

/// An entity: an index and a generation. When an entity is despawned its
/// index is reused with the next generation, so an old `Entity` is
/// recognised as gone instead of naming the new one.
///
/// A **placeholder** ([`is_placeholder`](Self::is_placeholder)) is an
/// entity spawned this step ([`Spawn::spawn`](crate::Spawn::spawn)):
/// usable in any store this step, in no query (it isn't in the world
/// yet), and replaced by a real entity when database store applies the step
/// (blocks.md decision 21).
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Entity {
    index: u32,
    generation: u32,
}

/// The generation that marks a placeholder (real entities skip it).
const PLACEHOLDER: u32 = u32::MAX;

/// Placeholder numbers: unique across every block and workstream (Parallel
/// blocks spawn in parallel), without coordination.
static NEXT_PLACEHOLDER: AtomicU32 = AtomicU32::new(0);

impl Entity {
    pub fn index(self) -> u32 {
        self.index
    }

    pub fn generation(self) -> u32 {
        self.generation
    }

    /// Spawned this step: not in the world until database store applies it.
    pub fn is_placeholder(self) -> bool {
        self.generation == PLACEHOLDER
    }

    /// An entity by number: the `index`th entity of a [`DynamicDelta`]
    /// (generation 0), which names entities in file order.
    ///
    /// [`DynamicDelta`]: crate::DynamicDelta
    pub(crate) fn numbered(index: u32) -> Self {
        Self { index, generation: 0 }
    }

    pub(crate) fn placeholder() -> Self {
        Self { index: NEXT_PLACEHOLDER.fetch_add(1, Ordering::Relaxed), generation: PLACEHOLDER }
    }
}

impl std::fmt::Debug for Entity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.is_placeholder() {
            write!(f, "spawned#{}", self.index)
        } else {
            write!(f, "{}v{}", self.index, self.generation)
        }
    }
}

/// Which entities exist.
#[derive(Default)]
pub(crate) struct Entities {
    generations: Vec<u32>,
    alive: Vec<bool>,
    free: Vec<u32>,
    count: usize,
}

impl Entities {
    pub fn spawn(&mut self) -> Entity {
        self.count += 1;
        if let Some(index) = self.free.pop() {
            self.alive[index as usize] = true;
            return Entity { index, generation: self.generations[index as usize] };
        }
        let index = self.generations.len() as u32;
        self.generations.push(0);
        self.alive.push(true);
        Entity { index, generation: 0 }
    }

    /// Whether `entity` was despawned now (`false`: it didn't exist).
    pub fn despawn(&mut self, entity: Entity) -> bool {
        if !self.is_alive(entity) {
            return false;
        }
        let i = entity.index as usize;
        self.alive[i] = false;
        let next = self.generations[i].wrapping_add(1);
        self.generations[i] = if next == PLACEHOLDER { 0 } else { next };
        self.free.push(entity.index);
        self.count -= 1;
        true
    }

    pub fn is_alive(&self, entity: Entity) -> bool {
        let i = entity.index as usize;
        !entity.is_placeholder()
            && self.alive.get(i).copied().unwrap_or(false)
            && self.generations[i] == entity.generation
    }

    pub fn len(&self) -> usize {
        self.count
    }

    /// Every living entity, in index order.
    pub fn iter(&self) -> impl Iterator<Item = Entity> + '_ {
        self.alive
            .iter()
            .enumerate()
            .filter(|(_, alive)| **alive)
            .map(|(i, _)| Entity { index: i as u32, generation: self.generations[i] })
    }
}

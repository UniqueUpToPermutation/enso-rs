//! [`Entity`]: a generational index, and the allocator behind it.

use std::{
    collections::VecDeque,
    sync::{
        Mutex,
        atomic::{AtomicU32, Ordering},
    },
};

/// An entity: an index and a generation, **the same in every world of the
/// process**: one allocator hands them out, so the renderer's entity for a
/// thing is the sim's. A world holds the entities it spawned (it owns
/// them) and those it mirrors through deltas. When the owner despawns an
/// entity its index is reused with the next generation, so an old
/// `Entity` is recognised as gone instead of naming the new one.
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

/// The ids of every world in the process: one allocator, so an entity is
/// the same `Entity` in every workstream (the sim's, the renderer's).
/// Locked briefly by spawning and despawning an owned entity: never do
/// either on the audio thread.
struct Allocator {
    /// Per index: the generation in use, or the next to hand out if free.
    generations: Vec<u32>,
    /// Free indices, oldest first: reused as late as possible.
    free: VecDeque<u32>,
}

static ALLOCATOR: Mutex<Allocator> = Mutex::new(Allocator { generations: Vec::new(), free: VecDeque::new() });

fn allocator() -> std::sync::MutexGuard<'static, Allocator> {
    // A panic while holding it can't leave it half-changed: carry on.
    ALLOCATOR.lock().unwrap_or_else(|p| p.into_inner())
}

/// A new id, unique in the process until released.
fn allocate() -> Entity {
    let mut a = allocator();
    if let Some(index) = a.free.pop_front() {
        return Entity { index, generation: a.generations[index as usize] };
    }
    let index = a.generations.len() as u32;
    a.generations.push(0);
    Entity { index, generation: 0 }
}

/// Free `entity`'s id: its index comes back with the next generation.
fn release(entity: Entity) {
    let mut a = allocator();
    let next = entity.generation.wrapping_add(1);
    a.generations[entity.index as usize] = if next == PLACEHOLDER { 0 } else { next };
    a.free.push_back(entity.index);
}

/// Whether generation `a` is later than `b` (wrapping).
fn later(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) > 0
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Held {
    No,
    /// Another world's entity, mirrored here (through a delta).
    Mirrored,
    /// Spawned here: this world frees its id when it despawns it.
    Owned,
}

/// What [`Entities::adopt`] did.
pub(crate) enum Adopted {
    /// It's here (already, or now).
    Yes,
    /// It's here now, replacing an earlier generation of its index, which
    /// the caller must despawn first.
    Replacing(Entity),
    /// A later generation of its index is here: `entity` is gone.
    Stale,
}

/// Which entities one world holds, by their process-wide ids.
#[derive(Default)]
pub(crate) struct Entities {
    generations: Vec<u32>,
    held: Vec<Held>,
    count: usize,
}

impl Entities {
    /// A new entity, owned by this world.
    pub fn spawn(&mut self) -> Entity {
        let entity = allocate();
        self.hold(entity, Held::Owned);
        entity
    }

    fn hold(&mut self, entity: Entity, held: Held) {
        let i = entity.index as usize;
        if self.held.len() <= i {
            self.held.resize(i + 1, Held::No);
            self.generations.resize(i + 1, 0);
        }
        self.held[i] = held;
        self.generations[i] = entity.generation;
        self.count += 1;
    }

    /// Hold another world's `entity` here, as it is there.
    pub fn adopt(&mut self, entity: Entity) -> Adopted {
        if entity.is_placeholder() {
            return Adopted::Stale;
        }
        let i = entity.index as usize;
        match self.held.get(i).copied().unwrap_or(Held::No) {
            Held::No => {
                self.hold(entity, Held::Mirrored);
                Adopted::Yes
            }
            _ if self.generations[i] == entity.generation => Adopted::Yes,
            _ if later(entity.generation, self.generations[i]) => {
                Adopted::Replacing(Entity { index: entity.index, generation: self.generations[i] })
            }
            _ => Adopted::Stale,
        }
    }

    /// Whether `entity` was despawned now (`false`: it wasn't here). Its
    /// id is freed if this world owned it.
    pub fn despawn(&mut self, entity: Entity) -> bool {
        if !self.is_alive(entity) {
            return false;
        }
        let i = entity.index as usize;
        if self.held[i] == Held::Owned {
            release(entity);
        }
        self.held[i] = Held::No;
        self.count -= 1;
        true
    }

    pub fn is_alive(&self, entity: Entity) -> bool {
        let i = entity.index as usize;
        !entity.is_placeholder()
            && self.held.get(i).is_some_and(|&h| h != Held::No)
            && self.generations[i] == entity.generation
    }

    pub fn len(&self) -> usize {
        self.count
    }

    /// Every entity here, in index order.
    pub fn iter(&self) -> impl Iterator<Item = Entity> + '_ {
        self.held
            .iter()
            .enumerate()
            .filter(|(_, h)| **h != Held::No)
            .map(|(i, _)| Entity { index: i as u32, generation: self.generations[i] })
    }
}

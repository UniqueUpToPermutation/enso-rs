//! [`Changed<T>`]: which entities' `T` changed since the previous step
//! (docs/design/visibility.md §3).

use std::{any::Any, marker::PhantomData, sync::Arc};

use okami_block::{Mark, Marked, PortType};

use crate::{Component, Entity, World};

/// The entities whose `T` changed since the previous step's Parallel
/// phase, whoever changed it: the previous step's writes (database store)
/// and this step's deltas (database load). Read it to keep something
/// derived from components up to date (a bounding volume tree, a list of
/// sound sources) without going through every entity each step.
///
/// ```ignore
/// #[input]
/// moved: In<Changed<WorldTransform>>,   // unlinked: database load fills it
/// #[input]
/// transforms: In<Query<(WorldTransform,)>>,
///
/// let moved = io.read(self.moved);
/// let transforms = io.read(self.transforms);
/// for &e in moved.set() { /* e's transform: transforms.view().get(e) */ }
/// for &e in moved.removed() { /* forget e */ }
/// ```
///
/// - **Each entity at most once**, by where it ended up: in [`set`] if it
///   has a `T` now (inserted or replaced, perhaps several times), in
///   [`removed`] if it had one at the previous step and hasn't now
///   (removed, or despawned). One added and removed between two steps is
///   in neither.
/// - **No values**: read them through a query, which shows the world after
///   the changes.
/// - **The first step after a build** (or a rebuild) has every entity with
///   a `T` in [`set`], so a block starting late (or keeping its state
///   across a rebuild) catches up.
/// - A type is tracked only while some block asks for its `Changed`: it
///   costs nothing otherwise.
///
/// [`set`]: Self::set
/// [`removed`]: Self::removed
pub struct Changed<T> {
    pub(crate) set: Vec<Entity>,
    pub(crate) removed: Vec<Entity>,
    _type: PhantomData<fn() -> T>,
}

impl<T> Default for Changed<T> {
    fn default() -> Self {
        Self { set: Vec::new(), removed: Vec::new(), _type: PhantomData }
    }
}

impl<T> Clone for Changed<T> {
    fn clone(&self) -> Self {
        Self { set: self.set.clone(), removed: self.removed.clone(), _type: PhantomData }
    }
}

impl<T> std::fmt::Debug for Changed<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Changed").field("set", &self.set).field("removed", &self.removed).finish()
    }
}

impl<T> Changed<T> {
    /// Entities that have a `T` now that was inserted or replaced (or, on
    /// the first step after a build, every entity with a `T`).
    pub fn set(&self) -> &[Entity] {
        &self.set
    }

    /// Entities that had a `T` and haven't now: removed, or despawned.
    pub fn removed(&self) -> &[Entity] {
        &self.removed
    }

    pub fn is_empty(&self) -> bool {
        self.set.is_empty() && self.removed.is_empty()
    }

    /// How many entities, set and removed.
    pub fn len(&self) -> usize {
        self.set.len() + self.removed.len()
    }
}

// ---- for database load ---------------------------------------------------------------

/// The kind of [`Mark`] `Changed` pins carry.
pub(crate) struct ChangedKind;

/// Fills a `Changed` pin's value (type-erased) from the world's log, and
/// empties the log.
pub(crate) type TakeFn = fn(&mut dyn Any, &mut World);

/// What a `Changed` pin's mark carries.
pub(crate) struct ChangedInfo {
    pub port: PortType,
    /// The component's type, to track.
    pub component: std::any::TypeId,
    pub take: TakeFn,
}

fn take_erased<T: Component>(value: &mut dyn Any, world: &mut World) {
    if let Some(changed) = value.downcast_mut::<Changed<T>>() {
        world.take_changes(changed);
    }
}

impl<T: Component> Marked for Changed<T> {
    fn mark() -> Mark {
        let info = ChangedInfo {
            port: PortType::of::<Changed<T>>(),
            component: std::any::TypeId::of::<T>(),
            take: take_erased::<T>,
        };
        Mark { kind: std::any::TypeId::of::<ChangedKind>(), info: Arc::new(info) }
    }
}

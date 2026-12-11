//! **Blocks built last** (*late* blocks) and the **marks** they look for.
//!
//! A late block registers after the rest of its tree has registered,
//! linked and resolved its tags. It gets the interfaces that are **still
//! unlinked** and whose value type carries a [`Mark`], declares its own
//! ports from them, and links itself to them
//! ([`Registrar::connect_late`](crate::Registrar::connect_late)). The ECS
//! is built this way (`docs/design/ecs.md`): database load gets an output per
//! unlinked query pin type in the Parallel phase, database store an input per
//! unlinked store pin type. Nothing here knows about the ECS.
//!
//! Late blocks register in the order they were added. Each is handed what
//! the late blocks before it left unlinked as well (their own ports
//! included), never its own: `PropagateTransforms` takes the step's transform
//! writes first and passes them on, for database store, with its own.
//!
//! A late block can't name the types it meets (`Query<(Position,
//! Velocity)>` is the user's), so marks carry what it needs, type-erased:
//! a [`PortType`] to declare a port of that type, and whatever else the
//! mark's kind defines (`info`).

use std::{
    any::{Any, TypeId},
    marker::PhantomData,
    sync::Arc,
};

use crate::{
    InterfaceKind, Merge, MergeMode, PortHandle, PortValue,
    graph::Value,
    merge::{ClearFn, DrainFn, MergeFn, clear_erased, drain_erased, merge_erased},
};

/// What a port's value type tells late blocks about itself: a `kind` (the
/// late block looks for the kinds it knows, by type ID) and anything that
/// kind needs, type-erased (`info`, downcast by whoever knows the kind).
#[derive(Clone)]
pub struct Mark {
    pub kind: TypeId,
    pub info: Arc<dyn Any + Send + Sync>,
}

impl std::fmt::Debug for Mark {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Mark").field("kind", &self.kind).finish_non_exhaustive()
    }
}

/// Port value types that carry a [`Mark`]. `#[derive(Ports)]` finds it on
/// every port and mailbox field (types without it carry none); blocks
/// registering by hand call [`Registrar::mark`](crate::Registrar::mark).
pub trait Marked {
    fn mark() -> Mark;
}

// The derive asks `(&&mark_port(&self.field)).port_mark()`: method lookup
// tries `ViaMarked` (on `&MarkProbe<T>`, for `T: Marked`) first, and only
// then `ViaUnmarked` (on every `MarkProbe<T>`), as `Describe`'s probe does.

#[doc(hidden)]
pub struct MarkProbe<T>(PhantomData<fn() -> T>);

#[doc(hidden)]
pub fn mark_port<H: PortValue>(_port: &H) -> MarkProbe<H::Value> {
    MarkProbe(PhantomData)
}

#[doc(hidden)]
pub trait ViaMarked {
    fn port_mark(&self) -> Option<Mark>;
}

impl<T: Marked> ViaMarked for &MarkProbe<T> {
    fn port_mark(&self) -> Option<Mark> {
        Some(T::mark())
    }
}

#[doc(hidden)]
pub trait ViaUnmarked {
    fn port_mark(&self) -> Option<Mark>;
}

impl<T> ViaUnmarked for MarkProbe<T> {
    fn port_mark(&self) -> Option<Mark> {
        None
    }
}

/// A port value type, type-erased: what a late block needs to declare a
/// port of a type it can't name ([`Registrar::output_of`],
/// [`Registrar::input_of`]). Usually carried in a [`Mark`]'s `info`.
///
/// [`Registrar::output_of`]: crate::Registrar::output_of
/// [`Registrar::input_of`]: crate::Registrar::input_of
#[derive(Clone, Copy)]
pub struct PortType {
    pub(crate) type_id: TypeId,
    pub(crate) type_name: &'static str,
    pub(crate) make: fn() -> Value,
    /// For merging inputs (`None`: only `Single`).
    pub(crate) merging: Option<MergingFns>,
}

/// A merging type's operations: which modes it supports, clear, merge, drain.
pub(crate) type MergingFns = (fn(MergeMode) -> bool, ClearFn, MergeFn, DrainFn);

impl PortType {
    /// `T`, whose value starts as `T::default()`.
    pub fn of<T: Default + Send + Sync + 'static>() -> Self {
        Self { type_id: TypeId::of::<T>(), type_name: std::any::type_name::<T>(), make: make::<T>, merging: None }
    }

    /// `T`, which can also be a merging input ([`Merge`]).
    pub fn merging<T: Merge + Default>() -> Self {
        Self {
            merging: Some((T::supports, clear_erased::<T>, merge_erased::<T>, drain_erased::<T>)),
            ..Self::of::<T>()
        }
    }

    pub fn type_id(&self) -> TypeId {
        self.type_id
    }

    /// For display (`okami_ecs::Query<(Position, Velocity)>`).
    pub fn type_name(&self) -> &'static str {
        self.type_name
    }
}

fn make<T: Default + Send + Sync + 'static>() -> Value {
    Box::new(T::default())
}

/// A port declared by type ID ([`Registrar::output_of`],
/// [`Registrar::input_of`]), or one a late block found: a handle without a
/// value type. Read and written with [`Io::read_any`] / [`Io::write_any`].
///
/// [`Registrar::output_of`]: crate::Registrar::output_of
/// [`Registrar::input_of`]: crate::Registrar::input_of
/// [`Io::read_any`]: crate::Io::read_any
/// [`Io::write_any`]: crate::Io::write_any
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AnyPort {
    pub(crate) index: u32,
    pub(crate) tree: u32,
}

impl Default for AnyPort {
    fn default() -> Self {
        Self { index: u32::MAX, tree: u32::MAX }
    }
}

impl PortHandle for AnyPort {
    fn port_index(&self) -> u32 {
        self.index
    }
    fn port_tree(&self) -> u32 {
        self.tree
    }
}

/// Where a late block looks for unlinked interfaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LateScope {
    /// The workstream's Parallel phase (a `Phased` root's `parallel`
    /// subtree).
    Parallel,
    /// The whole tree.
    Tree,
}

/// An interface a late block was handed: still unlinked after linking and
/// tags, and marked.
#[derive(Debug, Clone)]
pub struct Unlinked {
    pub port: AnyPort,
    /// The phase of the block that owns it (`None` without phases).
    pub phase: Option<crate::Phase>,
    pub kind: InterfaceKind,
    pub type_id: TypeId,
    pub type_name: &'static str,
    pub mark: Mark,
    /// For display: its labels from the root.
    pub path: String,
}

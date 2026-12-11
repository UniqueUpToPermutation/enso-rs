//! [`Asset`], [`Resource<T>`] and [`WeakResource<T>`].

use std::{
    fmt,
    hash::{Hash, Hasher},
    sync::{
        Arc, OnceLock, Weak,
        atomic::{AtomicU8, Ordering},
    },
};

use okami_block::Tag;

use crate::{AssetKey, LoadRequest, Loaded, Release, registry::Shared};

/// A kind of asset: its front end (`Self`, what everyone sees) and its
/// data (what loading hands the backends, once). Front ends are `Clone`:
/// [`Loaded`] hands backends a copy, beside the data.
pub trait Asset: Clone + Send + Sync + Sized + 'static {
    /// A texture's pixels, a font's atlas: mailed once, in [`Loaded`].
    type Data: Send + Sync + 'static;
    /// For messages and logs: `"texture"`.
    const KIND: &'static str;
    /// Content's loader inbox for this kind ([`ContentPort`](crate::ContentPort)).
    const LOAD: Tag<LoadRequest<Self>>;
    /// Content's outbox of finished loads (data or error).
    const LOADED: Tag<Loaded<Self>>;
    /// Content's outbox of released resources.
    const RELEASE: Tag<Release<Self>>;
}

/// Whether a resource's asset has been loaded yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadState {
    /// Requested; content hasn't finished.
    Pending,
    /// The front end is there ([`Resource::get`]).
    Loaded,
    /// Loading failed ([`Resource::error`]). Not retried.
    Failed,
}

// `state` values. SETTLING: one thread is filling the front end or the
// error; readers still see Pending until it's done.
const PENDING: u8 = 0;
const SETTLING: u8 = 1;
const LOADED: u8 = 2;
const FAILED: u8 = 3;

pub(crate) struct Inner<T: Asset> {
    pub(crate) key: AssetKey,
    pub(crate) path: Arc<str>,
    state: AtomicU8,
    front: OnceLock<T>,
    error: OnceLock<Arc<str>>,
    shared: Arc<Shared>,
}

impl<T: Asset> Inner<T> {
    pub(crate) fn new(key: AssetKey, path: Arc<str>, shared: Arc<Shared>) -> Self {
        Self { key, path, state: AtomicU8::new(PENDING), front: OnceLock::new(), error: OnceLock::new(), shared }
    }

    fn load_state(&self) -> LoadState {
        match self.state.load(Ordering::Acquire) {
            LOADED => LoadState::Loaded,
            FAILED => LoadState::Failed,
            _ => LoadState::Pending,
        }
    }
}

/// What [`Dependency`] reads of a resource of any kind.
trait AnyInner: Send + Sync {
    fn key(&self) -> AssetKey;
    fn path(&self) -> &str;
    fn kind(&self) -> &'static str;
    fn state(&self) -> LoadState;
}

impl<T: Asset> AnyInner for Inner<T> {
    fn key(&self) -> AssetKey {
        self.key
    }
    fn path(&self) -> &str {
        &self.path
    }
    fn kind(&self) -> &'static str {
        T::KIND
    }
    fn state(&self) -> LoadState {
        self.load_state()
    }
}

/// A [`Resource`] of any kind, counted like one: an asset another one's
/// file named while it loaded ([`LoadContext::recording`](crate::import::LoadContext::recording)).
/// Content holds an asset back until each of these has settled.
#[derive(Clone)]
pub struct Dependency(Arc<dyn AnyInner>);

impl Dependency {
    pub fn key(&self) -> AssetKey {
        self.0.key()
    }

    pub fn path(&self) -> &str {
        self.0.path()
    }

    pub fn kind(&self) -> &'static str {
        self.0.kind()
    }

    pub fn state(&self) -> LoadState {
        self.0.state()
    }

    /// Loaded or failed: nothing more will happen to it.
    pub fn is_settled(&self) -> bool {
        self.state() != LoadState::Pending
    }
}

impl fmt::Debug for Dependency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {:?} ({:?})", self.kind(), self.path(), self.state())
    }
}

impl<T: Asset> From<&Resource<T>> for Dependency {
    fn from(resource: &Resource<T>) -> Self {
        Self(resource.0.clone())
    }
}

impl<T: Asset> Drop for Inner<T> {
    /// The last reference went: tell the registry (which queues a
    /// [`Release`]). Runs on whichever thread dropped it.
    fn drop(&mut self) {
        self.shared.released::<T>(self.key, &self.path, self as *const Self);
    }
}

/// A counted reference to the asset at a path, and its front end once
/// loaded. Get one from the [`registry()`](crate::registry). Clone it
/// freely (an atomic increment); when the last one drops, the asset is
/// released.
///
/// Plain data: put it in components (`SpriteDraw { texture, .. }`); it can
/// travel in deltas to other workstreams, and every copy counts.
pub struct Resource<T: Asset>(pub(crate) Arc<Inner<T>>);

impl<T: Asset> Resource<T> {
    pub fn path(&self) -> &str {
        &self.0.path
    }

    /// The path as a key (not counted): what backends are kept by.
    pub fn key(&self) -> AssetKey {
        self.0.key
    }

    pub fn state(&self) -> LoadState {
        self.0.load_state()
    }

    pub fn is_loaded(&self) -> bool {
        self.state() == LoadState::Loaded
    }

    pub fn is_failed(&self) -> bool {
        self.state() == LoadState::Failed
    }

    /// The front end, once loaded.
    pub fn get(&self) -> Option<&T> {
        if self.is_loaded() { self.0.front.get() } else { None }
    }

    /// Why loading failed, if it did.
    pub fn error(&self) -> Option<&str> {
        if self.is_failed() { self.0.error.get().map(|e| &**e) } else { None }
    }

    /// **For loaders:** the front end is known; the resource is loaded.
    /// `false` (and nothing changes) if it was already loaded or failed.
    pub fn fulfil(&self, front: T) -> bool {
        if !self.settle() {
            return false;
        }
        let _ = self.0.front.set(front); // only the settling thread gets here
        self.0.state.store(LOADED, Ordering::Release);
        true
    }

    /// **For loaders:** loading failed. `false` (and nothing changes) if it
    /// was already loaded or failed.
    pub fn fail(&self, error: impl Into<Arc<str>>) -> bool {
        if !self.settle() {
            return false;
        }
        let _ = self.0.error.set(error.into());
        self.0.state.store(FAILED, Ordering::Release);
        true
    }

    /// Pending → settling, for exactly one caller.
    fn settle(&self) -> bool {
        self.0.state.compare_exchange(PENDING, SETTLING, Ordering::AcqRel, Ordering::Acquire).is_ok()
    }

    /// A reference that doesn't count (what load requests carry, so a
    /// request in flight doesn't keep its asset alive).
    pub fn downgrade(&self) -> WeakResource<T> {
        WeakResource { key: self.0.key, path: self.0.path.clone(), inner: Arc::downgrade(&self.0) }
    }

    /// How many `Resource`s there are for this path (this one included).
    pub fn references(&self) -> usize {
        Arc::strong_count(&self.0)
    }
}

/// Written as its path.
impl<T: Asset> serde::Serialize for Resource<T> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.path())
    }
}

/// Read from a path, loaded through this thread's current
/// [`LoadContext`](crate::import::LoadContext) (one is entered while a
/// file that holds components loads: a scene). Without one, an error.
impl<'de, T: Asset> serde::Deserialize<'de> for Resource<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let path = String::deserialize(deserializer)?;
        let cx = crate::import::LoadContext::current()
            .ok_or_else(|| D::Error::custom(format!("{path}: a {} path, read with no LoadContext entered", T::KIND)))?;
        cx.load::<T>(&path).map_err(D::Error::custom)
    }
}

// By hand: derives would require `T: Clone` etc.
impl<T: Asset> Clone for Resource<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

/// The same resource (not just the same path: a released and reloaded
/// path is a different resource).
impl<T: Asset> PartialEq for Resource<T> {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl<T: Asset> Eq for Resource<T> {}

impl<T: Asset> Hash for Resource<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.key.hash(state);
    }
}

impl<T: Asset> fmt::Debug for Resource<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Resource")
            .field("kind", &T::KIND)
            .field("path", &self.path())
            .field("key", &self.key())
            .field("state", &self.state())
            .finish()
    }
}

/// A [`Resource`] that doesn't count: upgrade it to use it, if the asset
/// is still alive.
pub struct WeakResource<T: Asset> {
    key: AssetKey,
    path: Arc<str>,
    inner: Weak<Inner<T>>,
}

impl<T: Asset> WeakResource<T> {
    pub fn key(&self) -> AssetKey {
        self.key
    }

    pub fn path(&self) -> &Arc<str> {
        &self.path
    }

    /// The resource, unless every `Resource` for it is gone.
    pub fn upgrade(&self) -> Option<Resource<T>> {
        self.inner.upgrade().map(Resource)
    }
}

impl<T: Asset> Clone for WeakResource<T> {
    fn clone(&self) -> Self {
        Self { key: self.key, path: self.path.clone(), inner: self.inner.clone() }
    }
}

impl<T: Asset> fmt::Debug for WeakResource<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WeakResource")
            .field("kind", &T::KIND)
            .field("path", &self.path)
            .field("key", &self.key)
            .finish()
    }
}

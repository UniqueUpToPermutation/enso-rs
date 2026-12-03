//! The messages between whoever loads, content, and whoever keeps
//! backends; and [`ContentPort`].

use std::{fmt, marker::PhantomData, sync::Arc};

use enso_block::{Engine, EngineError, MailSender};

use crate::{Asset, AssetKey, WeakResource};

/// To content's loader for `T` (its inbox provides [`Asset::LOAD`]). Sent
/// by the [`Registry`](crate::Registry), not by hand. Carries a weak
/// reference: a request in flight doesn't keep its asset alive, and the
/// loader skips one whose resource is gone.
pub enum LoadRequest<T: Asset> {
    /// Read the file at the resource's path, fill its front end, mail the
    /// data.
    Load(WeakResource<T>),
    /// Made in code ([`Registry::insert`](crate::Registry::insert)): the
    /// front end is filled already; mail the data on.
    Insert(WeakResource<T>, Arc<T::Data>),
}

impl<T: Asset> LoadRequest<T> {
    pub fn resource(&self) -> &WeakResource<T> {
        match self {
            Self::Load(resource) | Self::Insert(resource, _) => resource,
        }
    }
}

impl<T: Asset> Clone for LoadRequest<T> {
    fn clone(&self) -> Self {
        match self {
            Self::Load(resource) => Self::Load(resource.clone()),
            Self::Insert(resource, data) => Self::Insert(resource.clone(), data.clone()),
        }
    }
}

impl<T: Asset> fmt::Debug for LoadRequest<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let what = if matches!(self, Self::Load(_)) { "Load" } else { "Insert" };
        f.debug_tuple(what).field(self.resource()).finish()
    }
}

/// From content (tag [`Asset::LOADED`]): an asset finished loading. Sent
/// for failures too (A14), so a backend can stand in a default; never
/// retried.
pub struct Loaded<T: Asset> {
    pub key: AssetKey,
    pub path: Arc<str>,
    /// The data (shared: one load may go to several inboxes), or why it
    /// failed.
    pub result: Result<Arc<T::Data>, Arc<str>>,
}

impl<T: Asset> Clone for Loaded<T> {
    fn clone(&self) -> Self {
        Self { key: self.key, path: self.path.clone(), result: self.result.clone() }
    }
}

impl<T: Asset> fmt::Debug for Loaded<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let result = self.result.as_ref().map(|_| "loaded").map_err(|err| &**err);
        f.debug_struct("Loaded")
            .field("kind", &T::KIND)
            .field("key", &self.key)
            .field("path", &self.path)
            .field("result", &result)
            .finish()
    }
}

/// From content (tag [`Asset::RELEASE`]): the last
/// [`Resource`](crate::Resource) for `key` is gone; drop its backend.
pub struct Release<T: Asset> {
    pub key: AssetKey,
    pub path: Arc<str>,
    _kind: PhantomData<fn() -> T>,
}

impl<T: Asset> Release<T> {
    pub fn new(key: AssetKey, path: Arc<str>) -> Self {
        Self { key, path, _kind: PhantomData }
    }
}

impl<T: Asset> Clone for Release<T> {
    fn clone(&self) -> Self {
        Self::new(self.key, self.path.clone())
    }
}

impl<T: Asset> PartialEq for Release<T> {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key && self.path == other.path
    }
}

impl<T: Asset> fmt::Debug for Release<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Release").field("kind", &T::KIND).field("key", &self.key).field("path", &self.path).finish()
    }
}

/// A port to content's loader for `T`: give it to
/// [`Registry::load`](crate::Registry::load). Sends from any thread and
/// never blocks. Clone it freely; keep one in a block's state.
pub struct ContentPort<T: Asset> {
    sender: MailSender<LoadRequest<T>>,
}

impl<T: Asset> ContentPort<T> {
    pub fn new(sender: MailSender<LoadRequest<T>>) -> Self {
        Self { sender }
    }

    /// The loader for `T` in `engine` (the inbox providing [`Asset::LOAD`]):
    /// call it in a module's `configure`, after content's.
    pub fn from_engine(engine: &Engine) -> Result<Self, EngineError> {
        engine.sender_tag(T::LOAD).map(Self::new)
    }

    pub(crate) fn send(&self, request: LoadRequest<T>) {
        self.sender.send(request);
    }

    /// Requests lost because the loader's inbox was full. Always 0:
    /// mailboxes are lossless unless a real-time workstream is involved,
    /// and content's isn't.
    pub fn dropped(&self) -> u64 {
        self.sender.dropped()
    }
}

impl<T: Asset> Clone for ContentPort<T> {
    fn clone(&self) -> Self {
        Self { sender: self.sender.clone() }
    }
}

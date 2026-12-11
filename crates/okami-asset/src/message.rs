//! The messages between whoever loads, content, and whoever keeps
//! backends; and [`ContentPort`].

use std::{
    fmt,
    marker::PhantomData,
    path::{Path, PathBuf},
    sync::Arc,
};

use okami_block::{Engine, EngineError, MailSender};

use crate::{
    Asset, AssetKey, Resource, WeakResource,
    import::{self, Importer, LoadContext},
};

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
    /// The front end and data (shared: one load may go to several
    /// inboxes), or why it failed.
    pub result: Result<Contents<T>, Arc<str>>,
}

/// The settling [`Loaded::announce`] leaves to do.
#[must_use = "the resource stays pending until it's applied"]
pub struct Settle<T: Asset> {
    resource: Resource<T>,
    outcome: Result<T, Arc<str>>,
}

impl<T: Asset> Settle<T> {
    /// Fulfil the resource, or fail it.
    pub fn apply(self) {
        match self.outcome {
            Ok(front) => self.resource.fulfil(front),
            Err(err) => self.resource.fail(err),
        };
    }
}

/// What a load gave: the front end (as the resource has it) and the data.
///
/// The front end is a copy, and counts: a material's keeps its shader and
/// textures alive for as long as the message lives. Backends keep what
/// they need from it, never the message.
pub struct Contents<T: Asset> {
    pub front: Arc<T>,
    pub data: Arc<T::Data>,
}

impl<T: Asset> Clone for Contents<T> {
    fn clone(&self) -> Self {
        Self { front: self.front.clone(), data: self.data.clone() }
    }
}

impl<T: Asset> fmt::Debug for Contents<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Contents").field("kind", &T::KIND).finish_non_exhaustive()
    }
}

impl<T: Asset> Loaded<T> {
    /// **For loaders:** fulfil `resource` with `front` (or fail it), and
    /// the message saying so.
    pub fn settle(resource: &Resource<T>, result: Result<(T, T::Data), String>) -> Self {
        let (message, settle) = Self::announce(resource, result);
        settle.apply();
        message
    }

    /// **For loaders:** the message, and the settling of `resource` left
    /// to do: send the message first, then [`apply`](Settle::apply), so
    /// whoever sees the resource settled knows its mail is already in the
    /// inboxes (the renderer's, say).
    pub fn announce(resource: &Resource<T>, result: Result<(T, T::Data), String>) -> (Self, Settle<T>) {
        let (result, outcome) = match result {
            Ok((front, data)) => (Ok(Contents { front: Arc::new(front.clone()), data: Arc::new(data) }), Ok(front)),
            Err(err) => {
                let err: Arc<str> = err.into();
                (Err(err.clone()), Err(err))
            }
        };
        let message = Self { key: resource.key(), path: resource.path().into(), result };
        (message, Settle { resource: resource.clone(), outcome })
    }

    /// **For loaders:** an inserted resource (already fulfilled) and its
    /// data, passed on.
    pub fn inserted(resource: &Resource<T>, data: Arc<T::Data>) -> Self {
        let result = match resource.get() {
            Some(front) => Ok(Contents { front: Arc::new(front.clone()), data }),
            None => Err(resource.error().unwrap_or("inserted, yet not loaded").into()),
        };
        Self { key: resource.key(), path: resource.path().into(), result }
    }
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
///
/// Without content, [`direct`](Self::direct) (or
/// [`made_in_code`](Self::made_in_code)) loads on the caller's thread
/// instead, and the same `registry.load(&port, path)` works.
pub struct ContentPort<T: Asset> {
    route: Route<T>,
}

enum Route<T: Asset> {
    Mail(MailSender<LoadRequest<T>>),
    Call(Arc<dyn Fn(LoadRequest<T>) + Send + Sync>),
}

impl<T: Asset> ContentPort<T> {
    pub fn new(sender: MailSender<LoadRequest<T>>) -> Self {
        Self { route: Route::Mail(sender) }
    }

    /// The loader for `T` in `engine` (the inbox providing [`Asset::LOAD`]):
    /// call it in a module's `configure`, after content's.
    pub fn from_engine(engine: &Engine) -> Result<Self, EngineError> {
        engine.sender_tag(T::LOAD).map(Self::new)
    }

    /// Each request handed to `handle`, on the thread that loads. The
    /// building block of [`direct`](Self::direct); for tests and tools.
    pub fn from_fn(handle: impl Fn(LoadRequest<T>) + Send + Sync + 'static) -> Self {
        Self { route: Route::Call(Arc::new(handle)) }
    }

    /// Loads without content: on the caller's thread, inside
    /// `registry.load`, the **source** file at `root/<path>` is compiled
    /// and loaded in memory by `I` (with its TOML settings, as content's
    /// build would: [`import::params_for`]), the resource fulfilled (or
    /// failed), and the [`Loaded`] handed to `loaded` (say, a backend
    /// inbox's sender). Inserts are handed on as they are.
    ///
    /// Slow (it compiles every time) and blocking: for examples, tests and
    /// tools, not a running game.
    ///
    /// Files that name other assets (a material) fail: nothing loads them.
    /// Use [`direct_in`](Self::direct_in) for those.
    pub fn direct<I>(root: impl Into<PathBuf>, loaded: impl Fn(Loaded<T>) + Send + Sync + 'static) -> Self
    where
        I: Importer<Asset = T>,
    {
        Self::direct_in::<I>(root, &LoadContext::default(), loaded)
    }

    /// [`direct`](Self::direct), loading the assets a file names through
    /// `cx` (give it a port per kind: `cx.set_port(ContentPort::direct_in::<ShaderImporter>(root, &cx, ..))`).
    /// A material graph's shader is generated: compiling it keeps the
    /// shader in `cx`, where the shader port finds it.
    /// The port doesn't keep `cx`'s ports alive.
    pub fn direct_in<I>(
        root: impl Into<PathBuf>,
        cx: &LoadContext,
        loaded: impl Fn(Loaded<T>) + Send + Sync + 'static,
    ) -> Self
    where
        I: Importer<Asset = T>,
    {
        let root = root.into();
        Self::loading_in(cx, move |path, cx| load_source::<I>(&root, path, cx), loaded)
    }

    /// A port loading each path with `load` (the path, `cx` to load what
    /// the file names through) when asked, and handing the [`Loaded`] to
    /// `loaded`; inserts handed on as they are. Blocking, as
    /// [`direct_in`](Self::direct_in) (which loads sources): for tools that
    /// load content some other way (okami-preview's thumbnails read the
    /// compiled content with `okami_content::load`). The port doesn't keep
    /// `cx`'s ports alive.
    pub fn loading_in(
        cx: &LoadContext,
        load: impl Fn(&str, &LoadContext) -> Result<(T, T::Data), import::ContentError> + Send + Sync + 'static,
        loaded: impl Fn(Loaded<T>) + Send + Sync + 'static,
    ) -> Self {
        let cx = cx.downgrade();
        Self::from_fn(move |request| match request {
            LoadRequest::Insert(resource, data) => {
                if let Some(resource) = resource.upgrade() {
                    loaded(Loaded::inserted(&resource, data));
                }
            }
            LoadRequest::Load(resource) => {
                // Held until `loaded` has run, so a release can't overtake
                // the load.
                let Some(resource) = resource.upgrade() else { return };
                let result = load(resource.path(), &cx.upgrade()).map_err(|err| err.to_string());
                loaded(Loaded::settle(&resource, result));
            }
        })
    }

    /// For kinds made only in code (meshes, skeletons, materials), without
    /// content: inserts are handed to `loaded` at once; a load from a file
    /// fails (there's no importer).
    pub fn made_in_code(loaded: impl Fn(Loaded<T>) + Send + Sync + 'static) -> Self {
        Self::from_fn(move |request| match request {
            LoadRequest::Insert(resource, data) => {
                if let Some(resource) = resource.upgrade() {
                    loaded(Loaded::inserted(&resource, data));
                }
            }
            LoadRequest::Load(resource) => {
                let Some(resource) = resource.upgrade() else { return };
                let path = resource.path();
                loaded(Loaded::settle(&resource, Err(format!("{} {path:?}: made in code, not loaded", T::KIND))));
            }
        })
    }

    pub(crate) fn send(&self, request: LoadRequest<T>) {
        match &self.route {
            Route::Mail(sender) => sender.send(request),
            Route::Call(handle) => handle(request),
        }
    }

    /// Requests lost because the loader's inbox was full. Always 0:
    /// mailboxes are lossless unless a real-time workstream is involved,
    /// and content's isn't.
    pub fn dropped(&self) -> u64 {
        match &self.route {
            Route::Mail(sender) => sender.dropped(),
            Route::Call(_) => 0,
        }
    }
}

/// The asset at `root/<path>`, from its source file.
fn load_source<I: Importer>(
    root: &Path,
    path: &str,
    cx: &LoadContext,
) -> Result<(I::Asset, <I::Asset as Asset>::Data), import::ContentError> {
    import::load_file::<I>(root, path, cx)
}

impl<T: Asset> Clone for ContentPort<T> {
    fn clone(&self) -> Self {
        let route = match &self.route {
            Route::Mail(sender) => Route::Mail(sender.clone()),
            Route::Call(handle) => Route::Call(handle.clone()),
        };
        Self { route }
    }
}

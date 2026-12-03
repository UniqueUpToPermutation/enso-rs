//! Online: loading compiled content in a running engine.

use std::{
    marker::PhantomData,
    path::{Path, PathBuf},
    sync::Arc,
};

use enso_asset::{Asset, LoadRequest, Loaded, Registry, Release};
use enso_block::{Block, Inbox, Io, Outbox, Ports};

use crate::{ContentError, Importer};

/// Where the compiled form of `source` (a path in the content folder, `/`
/// separated, e.g. `textures/a.png`) is: `<out>/textures/a.png.ktx2`.
/// Keeping the source's extension keeps `a.png` and `a.jpg` apart.
pub fn compiled_path(out: &Path, source: &str, output_extension: &str) -> PathBuf {
    let mut path = out.to_path_buf();
    path.extend(source.split('/').filter(|part| !part.is_empty()));
    let mut name = path.into_os_string();
    name.push(".");
    name.push(output_extension);
    PathBuf::from(name)
}

/// Load `source` (as it's named in the content folder) from the compiled
/// content in `out`: its front end and its data. Refuses paths that leave
/// the folder (`..`, absolute) and generated ones (`gen:cube`: nothing to
/// read).
pub fn load<I: Importer>(out: &Path, source: &str) -> Result<(I::Asset, <I::Asset as Asset>::Data), ContentError> {
    enso_asset::import::check_path(source)?;
    let path = compiled_path(out, source, I::OUTPUT);
    let bytes = std::fs::read(&path).map_err(ContentError::io(&path))?;
    I::load(&bytes)
}

/// An importer's loader in the `content` workstream: reads compiled files
/// when the [registry](enso_asset::registry) asks (`requests`, tag
/// [`Asset::LOAD`]), fills each resource's front end (or marks it failed),
/// and sends the data, or the error, to the backends (`loaded`, tag
/// [`Asset::LOADED`]). A failed load is sent too, and never retried.
/// Generated assets (`LoadRequest::Insert`) are passed on as they are.
/// Requests whose resource is already gone are skipped.
///
/// Reading is synchronous (blocks.md decision 12), so it's in a
/// workstream of its own, never the audio one.
#[derive(Ports)]
pub struct Load<I: Importer> {
    out: PathBuf,
    #[inbox(provides = <I::Asset as Asset>::LOAD)]
    pub requests: Inbox<LoadRequest<I::Asset>>,
    #[outbox(provides = <I::Asset as Asset>::LOADED)]
    pub loaded: Outbox<Loaded<I::Asset>>,
    _importer: PhantomData<fn() -> I>,
}

impl<I: Importer> Load<I> {
    /// Loads from `out`, the content output folder.
    pub fn new(out: impl Into<PathBuf>) -> Self {
        Self { out: out.into(), requests: Inbox::default(), loaded: Outbox::default(), _importer: PhantomData }
    }
}

impl<I: Importer> Block for Load<I> {
    fn process(&mut self, io: &Io) {
        for request in io.receive(self.requests) {
            // Held until its message is sent: if this was the last
            // reference, its release comes after its `Loaded`.
            let Some(resource) = request.resource().upgrade() else { continue };
            let path = request.resource().path().clone();
            let result = match request {
                LoadRequest::Insert(_, data) => Ok(data),
                LoadRequest::Load(_) => match load::<I>(&self.out, resource.path()) {
                    Ok((front, data)) => {
                        resource.fulfil(front);
                        Ok(Arc::new(data))
                    }
                    Err(err) => {
                        let err: Arc<str> = err.to_string().into();
                        log::error!("content: {} {}: {err}", I::KIND, resource.path());
                        resource.fail(err.clone());
                        Err(err)
                    }
                },
            };
            io.send(self.loaded, Loaded { key: resource.key(), path, result });
            drop(resource);
        }
    }
}

/// A kind's loader when it has no importer: assets made in code only
/// (meshes, skeletons, materials: render-blocks.md §3). Passes inserts on
/// (`requests`, tag [`Asset::LOAD`] → `loaded`, tag [`Asset::LOADED`]);
/// a load from a file fails, and is announced like any failure.
#[derive(Ports)]
pub struct Inserts<T: Asset> {
    #[inbox(provides = T::LOAD)]
    pub requests: Inbox<LoadRequest<T>>,
    #[outbox(provides = T::LOADED)]
    pub loaded: Outbox<Loaded<T>>,
}

impl<T: Asset> Inserts<T> {
    pub fn new() -> Self {
        Self { requests: Inbox::default(), loaded: Outbox::default() }
    }
}

impl<T: Asset> Default for Inserts<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Asset> Block for Inserts<T> {
    fn process(&mut self, io: &Io) {
        for request in io.receive(self.requests) {
            let Some(resource) = request.resource().upgrade() else { continue };
            let path = request.resource().path().clone();
            let result = match request {
                LoadRequest::Insert(_, data) => Ok(data),
                LoadRequest::Load(_) => {
                    let err: Arc<str> = format!("{} {path:?}: made in code, not loaded", T::KIND).into();
                    log::error!("content: {err}");
                    resource.fail(err.clone());
                    Err(err)
                }
            };
            io.send(self.loaded, Loaded { key: resource.key(), path, result });
            drop(resource);
        }
    }
}

/// A kind's release block in the `content` workstream: each step, sends a
/// [`Release<T>`] (tag [`Asset::RELEASE`]) for every resource of its kind
/// whose last reference went, so backends (the renderer's `GpuBridge`)
/// drop theirs.
#[derive(Ports)]
pub struct Releases<T: Asset> {
    registry: Registry,
    #[outbox(provides = T::RELEASE)]
    pub released: Outbox<Release<T>>,
}

impl<T: Asset> Releases<T> {
    /// Releases of `registry`'s resources (the global one, but in tests).
    pub fn new(registry: Registry) -> Self {
        Self { registry, released: Outbox::default() }
    }
}

impl<T: Asset> Block for Releases<T> {
    fn process(&mut self, io: &Io) {
        for release in self.registry.take_released::<T>() {
            io.send(self.released, release);
        }
    }
}

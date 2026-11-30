//! Online: loading compiled content in a running engine.

use std::{
    marker::PhantomData,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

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
/// content in `out`. Refuses paths that leave the folder (`..`, absolute).
pub fn load<I: Importer>(out: &Path, source: &str) -> Result<I::Asset, ContentError> {
    let escapes = Path::new(source).components().any(|c| !matches!(c, Component::Normal(_) | Component::CurDir));
    if escapes || source.is_empty() {
        return Err(ContentError::Invalid(format!("{source:?} isn't a path in the content folder")));
    }
    let path = compiled_path(out, source, I::OUTPUT);
    let bytes = std::fs::read(&path).map_err(ContentError::io(&path))?;
    I::load(&bytes)
}

/// Asks a [`Load`] block for a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadRequest {
    /// Chosen by the asker, to match the reply.
    pub id: u64,
    /// As named in the content folder: `textures/a.png`.
    pub path: String,
}

/// A [`Load`] block's reply.
pub struct Loaded<A> {
    pub id: u64,
    pub path: String,
    /// Shared, so one load can go to several inboxes without copying.
    pub result: Result<Arc<A>, Arc<str>>,
}

// By hand: a derive would require `A: Clone`, but only the `Arc` is cloned.
impl<A> Clone for Loaded<A> {
    fn clone(&self) -> Self {
        Self { id: self.id, path: self.path.clone(), result: self.result.clone() }
    }
}

impl<A> std::fmt::Debug for Loaded<A> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let result = self.result.as_ref().map(|_| "loaded").map_err(|err| &**err);
        f.debug_struct("Loaded").field("id", &self.id).field("path", &self.path).field("result", &result).finish()
    }
}

/// An importer's online block: reads compiled files from the content
/// output folder when asked (`requests`) and sends what it loaded
/// (`loaded`).
///
/// Reading is synchronous (blocks.md decision 12), so put it in a
/// workstream of its own, never the audio one.
#[derive(Ports)]
pub struct Load<I: Importer> {
    out: PathBuf,
    #[inbox(capacity = 256)]
    pub requests: Inbox<LoadRequest>,
    #[outbox]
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
            let result = load::<I>(&self.out, &request.path).map(Arc::new).map_err(|err| err.to_string().into());
            io.send(self.loaded, Loaded { id: request.id, path: request.path, result });
        }
    }
}

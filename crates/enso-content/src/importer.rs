//! [`Importer`]: one kind of content (textures, fonts, ...), and
//! [`Importers`], the kinds a build knows.

use std::{marker::PhantomData, path::PathBuf, sync::Arc};

use enso_asset::{Asset, Registry};
use enso_block::{BlockId, Registrar};
use serde::{Serialize, de::DeserializeOwned};

use crate::params::{Compile, Defaults, Override};

/// Anything that can go wrong compiling or loading content.
#[derive(Debug, thiserror::Error)]
pub enum ContentError {
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// A file that couldn't be decoded, encoded or understood.
    #[error("{0}")]
    Invalid(String),
}

impl ContentError {
    pub(crate) fn io(path: impl Into<PathBuf>) -> impl FnOnce(std::io::Error) -> Self {
        let path = path.into();
        move |source| ContentError::Io { path, source }
    }
}

/// A kind of content: which source files it takes, its parameters, how it
/// compiles them (offline, at build time) and loads the result (online, in
/// a running engine).
///
/// Implementing this gives the kind its blocks for free: [`Defaults`],
/// [`Override`] and [`Compile`] in the build graph, [`Load`](crate::Load)
/// at run time.
pub trait Importer: Send + Sync + 'static {
    /// The settings a file is compiled with. `Default` is the importer's
    /// defaults; TOML files override fields by name (so use
    /// `#[serde(default, deny_unknown_fields)]`: a missing field keeps its
    /// value, a misspelt one is an error).
    type Params: Serialize + DeserializeOwned + Default + Clone + PartialEq + std::fmt::Debug + Send + Sync + 'static;
    /// What loading a compiled file gives: the asset's front end (what
    /// everyone sees, in a [`Resource`](enso_asset::Resource)), whose data
    /// goes to the backends once, in [`Loaded`](enso_asset::Loaded).
    type Asset: Asset;

    /// For messages and the manifest: `"texture"`.
    const KIND: &'static str;
    /// A folder's override file for this kind: `"textures.toml"`.
    const CONFIG: &'static str;
    /// Source file extensions, lowercase, without the dot: `["png", "jpg"]`.
    const EXTENSIONS: &'static [&'static str];
    /// The compiled file's extension: `"ktx2"` (`a.png` → `a.png.ktx2`).
    const OUTPUT: &'static str;
    /// Bump when `compile`'s output changes, to rebuild everything of this
    /// kind.
    const VERSION: u32;

    /// Offline: the compiled file's bytes, from the source file's.
    fn compile(source: &[u8], params: &Self::Params) -> Result<Vec<u8>, ContentError>;

    /// Online: the asset's front end and its data, from the compiled
    /// file's bytes.
    fn load(compiled: &[u8]) -> Result<(Self::Asset, <Self::Asset as Asset>::Data), ContentError>;

    /// The parameters, described for editors (the content browser).
    /// Defaults to the fields of `Params::default()` without docs; override
    /// to add docs and ranges:
    /// `infer_properties(&Self::Params::default()).doc("mips", "...")`.
    fn properties() -> Vec<enso_protocol::content::PropertySchema> {
        crate::describe::infer_properties(&Self::Params::default())
    }
}

/// The importers a build uses. [`Importers::builtin`] has enso's; a
/// project with kinds of its own adds them and calls
/// [`build`](crate::build) itself.
#[derive(Clone)]
pub struct Importers {
    pub(crate) list: Vec<Arc<dyn AnyImporter>>,
}

impl Importers {
    pub fn new() -> Self {
        Self { list: Vec::new() }
    }

    /// enso's importers: textures (`png`, `jpg`, `jpeg`) and fonts (`ttf`,
    /// `otf`).
    pub fn builtin() -> Self {
        let mut importers = Self::new();
        importers.add::<crate::TextureImporter>();
        importers.add::<crate::FontImporter>();
        importers
    }

    /// Add (or replace, by [`Importer::KIND`]) an importer.
    pub fn add<I: Importer>(&mut self) -> &mut Self {
        self.list.retain(|i| i.kind() != I::KIND);
        self.list.push(Arc::new(Erased::<I>(PhantomData)));
        self
    }

    pub fn kinds(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.list.iter().map(|i| i.kind())
    }
}

impl Default for Importers {
    fn default() -> Self {
        Self::builtin()
    }
}

/// An [`Importer`] with its types erased, so a build can hold several
/// kinds in one list and add their (generic) blocks to one graph.
pub(crate) trait AnyImporter: Send + Sync {
    fn kind(&self) -> &'static str;
    fn config(&self) -> &'static str;
    fn handles(&self, extension: &str) -> bool;
    fn output(&self) -> &'static str;
    fn describe(&self) -> enso_protocol::content::ContentKind;
    /// What the defaults are built from: version and default parameters.
    fn defaults_fingerprint(&self) -> String;
    fn add_defaults(&self, r: &mut Registrar<'_>, id: BlockId, label: String);
    fn add_override(&self, r: &mut Registrar<'_>, id: BlockId, label: String, file: String, text: String);
    fn add_compile(&self, r: &mut Registrar<'_>, id: BlockId, label: String, source: PathBuf, output: PathBuf);
    /// The online blocks: the loader and the release block.
    fn add_online(&self, r: &mut Registrar<'_>, out: PathBuf, registry: Registry);
}

struct Erased<I>(PhantomData<fn() -> I>);

impl<I: Importer> AnyImporter for Erased<I> {
    fn kind(&self) -> &'static str {
        I::KIND
    }

    fn config(&self) -> &'static str {
        I::CONFIG
    }

    fn handles(&self, extension: &str) -> bool {
        I::EXTENSIONS.iter().any(|e| e.eq_ignore_ascii_case(extension))
    }

    fn output(&self) -> &'static str {
        I::OUTPUT
    }

    fn describe(&self) -> enso_protocol::content::ContentKind {
        crate::describe::describe::<I>()
    }

    fn defaults_fingerprint(&self) -> String {
        let defaults = toml::to_string(&I::Params::default()).unwrap_or_else(|err| format!("unserializable: {err}"));
        format!("{} v{}\n{defaults}", I::KIND, I::VERSION)
    }

    fn add_defaults(&self, r: &mut Registrar<'_>, id: BlockId, label: String) {
        let _ = r.child_with_id(id, label, Defaults::<I>::new());
    }

    fn add_override(&self, r: &mut Registrar<'_>, id: BlockId, label: String, file: String, text: String) {
        let _ = r.child_with_id(id, label, Override::<I>::new(file, &text));
    }

    fn add_compile(&self, r: &mut Registrar<'_>, id: BlockId, label: String, source: PathBuf, output: PathBuf) {
        let _ = r.child_with_id(id, label, Compile::<I>::new(source, output));
    }

    fn add_online(&self, r: &mut Registrar<'_>, out: PathBuf, registry: Registry) {
        crate::runtime::add_online::<I>(r, out, registry)
    }
}

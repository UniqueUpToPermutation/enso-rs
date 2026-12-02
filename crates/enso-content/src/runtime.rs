//! Content in a running engine: the **`content` workstream** (on a thread
//! of its own, so reading files never stalls audio, the UI or the sim) and
//! the `content` engine module that adds it.
//!
//! ```text
//! content  Content          the workstream's root
//! ├─ texture  Load<texture>   requests: LoadRequest ──▶ loaded: Loaded<Texture>
//! └─ ...      one per importer
//! ```
//!
//! ```toml
//! [modules.content]
//! out = "target/content"   # the compiled content, relative to the project
//! build = true             # build content/ into it when the engine starts
//! rate = 60                # steps per second (how often requests are served)
//! ```

use std::{any::Any, collections::BTreeMap, path::PathBuf};

use enso_block::{Block, Child, Engine, Inbox, Outbox, Ports, Registrar, Spec};
use enso_engine::{Configure, Module, ModuleError, Registry};
use serde::Deserialize;

use crate::{BuildOptions, Importer, Importers, Load, LoadRequest, Loaded, build};

/// The label of the workstream the `content` module adds.
pub const WORKSTREAM: &str = "content";

/// Make the `content` module available to `config/engine.toml`.
pub fn register(registry: &mut Registry) {
    registry.add("content", |settings| Ok(Box::new(ContentModule::new(settings.parse()?, Importers::builtin()))));
}

/// The `content` workstream's root: a [`Load`] child per importer.
#[derive(Ports)]
pub struct Content {
    out: PathBuf,
    importers: Importers,
    /// Importer kind → its `Child<Load<I>>`, typed away (see [`find`]).
    loaders: BTreeMap<&'static str, Box<dyn Any + Send>>,
}

impl Content {
    /// Loads from `out` (the content output folder), one loader per
    /// importer.
    pub fn new(out: impl Into<PathBuf>, importers: Importers) -> Self {
        Self { out: out.into(), importers, loaders: BTreeMap::new() }
    }
}

impl Block for Content {
    fn register(&mut self, r: &mut Registrar) {
        for importer in &self.importers.list {
            let child = importer.add_load(r, self.out.clone());
            self.loaders.insert(importer.kind(), child);
        }
    }
}

pub(crate) fn add_load<I: Importer>(r: &mut Registrar<'_>, out: PathBuf) -> Box<dyn Any + Send> {
    let child: Child<Load<I>> = r.child(Spec::new(enso_block::Key::named(I::KIND), I::KIND), Load::<I>::new(out));
    Box::new(child)
}

/// A loader's mailboxes: send it [`LoadRequest`]s, get [`Loaded`] assets
/// back (connect them with `engine.connect_mail`).
pub struct Loader<A> {
    pub requests: Inbox<LoadRequest>,
    pub loaded: Outbox<Loaded<A>>,
}

/// Importer `I`'s loader in the `content` workstream. Call it in
/// `configure`, from a module listed after `content` (the engine still
/// holds the workstream then).
pub fn find<I: Importer>(engine: &Engine) -> Option<Loader<I::Asset>> {
    engine.workstreams().find_map(|(id, _)| {
        // The Work phase of the module's workstream, or the root of one
        // built by hand (tests).
        let root = engine.work::<Content>(id).or_else(|_| engine.root::<Content>(id)).ok()?;
        let child = root.loaders.get(I::KIND)?.downcast_ref::<Child<Load<I>>>()?;
        let loader = engine.get(*child).ok()?;
        Some(Loader { requests: loader.requests, loaded: loader.loaded })
    })
}

/// `[modules.content]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ContentSettings {
    /// The compiled content, relative to the project folder.
    pub out: PathBuf,
    /// Build `content/` into `out` when the engine starts (only what
    /// changed; quick when nothing did).
    pub build: bool,
    /// Steps per second: how often load requests are served.
    pub rate: f64,
}

impl Default for ContentSettings {
    fn default() -> Self {
        Self { out: PathBuf::from("target/content"), build: true, rate: 60.0 }
    }
}

/// The `content` module: see the [module docs](self).
pub struct ContentModule {
    settings: ContentSettings,
    importers: Importers,
}

impl ContentModule {
    pub fn new(settings: ContentSettings, importers: Importers) -> Self {
        Self { settings, importers }
    }
}

impl Module for ContentModule {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        let out = cx.project().root().join(&self.settings.out);
        if self.settings.build {
            // A broken file is reported, not fatal: the rest still loads.
            match build(&cx.content_dir(), &out, &self.importers, &BuildOptions::default()) {
                Ok(report) => {
                    for warning in &report.warnings {
                        log::warn!("content: {warning}");
                    }
                    for (file, why) in &report.failed {
                        log::error!("content: {file}: {why}");
                    }
                    log::info!(
                        "content: {} compiled, {} up to date, {} failed",
                        report.compiled.len(),
                        report.up_to_date,
                        report.failed.len()
                    );
                }
                Err(err) => log::error!("content: build failed: {err}"),
            }
        }
        let id = cx.add_paced(WORKSTREAM, Content::new(out, self.importers.clone()), self.settings.rate)?;
        cx.engine().set_icon(id, "library")?;
        Ok(())
    }
}

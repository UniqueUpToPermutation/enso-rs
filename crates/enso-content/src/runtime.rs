//! Content in a running engine: the **`content` workstream** (on a thread
//! of its own, so reading files never stalls audio, the UI or the sim) and
//! the `content` engine module that adds it.
//!
//! ```text
//! content  Content          the workstream's root (no phases); should_loop
//! ├─ pace     Every           sleeps until the next step (`rate` a second)
//! ├─ texture  Load<texture>   requests: LoadRequest ──▶ loaded: Loaded<Texture>
//! └─ ...      one per importer
//! ```
//!
//! **Not phased:** there's nothing to run in parallel, so it's one block
//! tree, run in order on its thread: the pacer first (it has no inputs and
//! is registered first), then the loaders. It loops for as long as its
//! `should_loop` output says (always, while paced).
//!
//! ```toml
//! [modules.content]
//! out = "target/content"   # the compiled content, relative to the project
//! build = true             # build content/ into it when the engine starts
//! rate = 60                # steps per second (how often requests are served)
//! ```

use std::{any::Any, collections::BTreeMap, path::PathBuf};

use enso_block::{Block, Child, Engine, Inbox, Out, Outbox, Ports, Registrar, SHOULD_LOOP, Spec};
use enso_engine::{Configure, Every, Module, ModuleError, Registry, Schedule};
use serde::Deserialize;

use crate::{BuildOptions, Importer, Importers, Load, LoadRequest, Loaded, build};

/// The label of the workstream the `content` module adds.
pub const WORKSTREAM: &str = "content";

/// Make the `content` module available to `config/engine.toml`.
pub fn register(registry: &mut Registry) {
    registry.add("content", |settings| Ok(Box::new(ContentModule::new(settings.parse()?, Importers::builtin()))));
}

/// The `content` workstream's root (not phased): a pacer (if
/// [`paced`](Self::paced)), then a [`Load`] child per importer.
#[derive(Ports)]
pub struct Content {
    out: PathBuf,
    importers: Importers,
    /// Importer kind → its `Child<Load<I>>`, typed away (see [`find`]).
    loaders: BTreeMap<&'static str, Box<dyn Any + Send>>,
    pace: Option<Every>,
    /// Asks for another step while paced: the module's thread steps it
    /// until the engine shuts down. Unpaced (stepped by hand), `false`.
    #[output(initial = self.pace.is_some(), provides = SHOULD_LOOP)]
    pub should_loop: Out<bool>,
}

impl Content {
    /// Loads from `out` (the content output folder), one loader per
    /// importer. Unpaced: step it yourself (tests).
    pub fn new(out: impl Into<PathBuf>, importers: Importers) -> Self {
        Self { out: out.into(), importers, loaders: BTreeMap::new(), pace: None, should_loop: Out::default() }
    }

    /// Paced by `every` (a step at a time), and looping: for a thread of
    /// its own.
    pub fn paced(mut self, every: Every) -> Self {
        self.pace = Some(every);
        self
    }
}

impl Block for Content {
    fn register(&mut self, r: &mut Registrar) {
        // First: with no inputs, it runs first, so each step waits for its
        // tick before serving requests.
        if let Some(every) = self.pace.take() {
            r.child("pace", every);
        }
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
        let root = engine.root::<Content>(id).ok()?;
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
        let every = Every::new(self.settings.rate, cx.clock()).map_err(|err| format!("content: {err}"))?;
        let root = Content::new(out, self.importers.clone()).paced(every);
        let id = cx.add_workstream(WORKSTREAM, enso_block::Workstream::build(root)?, Schedule::Thread)?;
        cx.engine().set_icon(id, "library")?;
        Ok(())
    }
}

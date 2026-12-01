//! [`Module`]: a part of the engine (audio, visuals, a project's own
//! simulation) that sets up workstreams at startup, and the
//! [`Registry`] that creates modules by name from the project's config.

use std::{
    cell::RefCell,
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
};

use enso_block::{Engine, Workstream, WorkstreamId};
use enso_core::Clock;

use crate::{Project, Services, Settings};

/// Anything a module can fail with (boxed, so `?` works on any error).
pub type ModuleError = Box<dyn std::error::Error + Send + Sync>;

/// A part of the engine.
///
/// Lifecycle, all on the host thread (the one that called
/// [`Runtime::start`](crate::Runtime::start)):
/// 1. created by its [`Registry`] factory from its settings;
/// 2. [`configure`](Self::configure), in `engine.modules` order: add
///    workstreams to the shared block engine (each on its own thread,
///    see [`Schedule`]), connect mailboxes to earlier modules';
/// 3. the runtime starts a thread per scheduled workstream;
/// 4. [`start`](Self::start): open devices and the like;
/// 5. [`update`](Self::update), regularly (`engine.update_rate`, default
///    30 Hz): housekeeping, e.g. MIDI hot-plugging;
/// 6. [`stop`](Self::stop) at shutdown, after the threads have stopped.
///
/// A module that must own the host thread's loop (a window's event loop)
/// hands it over with [`host_loop`](Self::host_loop) after starting.
///
/// A module whose `configure` or `start` fails is reported and left out;
/// the rest of the engine runs on (a show shouldn't stop because one part
/// can't start).
pub trait Module {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError>;

    fn start(&mut self, cx: &mut Context<'_>) -> Result<(), ModuleError> {
        let _ = cx;
        Ok(())
    }

    fn update(&mut self, cx: &mut Context<'_>) {
        let _ = cx;
    }

    fn stop(&mut self) {}

    /// Take over the host thread's loop, if this module has to run it
    /// itself: a window system's event loop must run on the main thread
    /// on some platforms (macOS, iOS, the web), and windows belong to the
    /// thread that made them. Asked once, after [`start`](Self::start);
    /// at most one module may say yes (a second is reported and left
    /// out). The default is no: the runtime's own loop calls
    /// [`update`](Self::update).
    fn host_loop(&mut self) -> Option<Box<dyn HostLoop>> {
        None
    }
}

/// A module's loop for the host thread (see [`Module::host_loop`]), run by
/// [`Runtime::run`](crate::Runtime::run) in place of its own.
///
/// It must call [`Host::update`](crate::Host::update) about every
/// [`Host::update_period`](crate::Host::update_period) (module updates,
/// garbage, VS Code), and return soon after
/// [`Host::is_stopped`](crate::Host::is_stopped) turns true. Returning
/// (e.g. the window was closed) shuts the engine down.
pub trait HostLoop {
    fn run(self: Box<Self>, host: &mut crate::Host<'_>);
}

/// How a workstream added with [`Configure::add_workstream`] is stepped.
///
/// Workstreams stepped elsewhere (audio: by the sound card's callback)
/// aren't scheduled: the module takes the runner out of the engine itself
/// (`Engine::take`) and hands it to whatever steps it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Schedule {
    /// A thread of its own, stepping `rate` times a second. Each step
    /// gets a [`Tick`](crate::Tick) as its context. If a step overruns, the
    /// next starts at once; a thread far behind skips ahead rather than
    /// racing to catch up.
    Thread { rate: f64 },
}

/// A scheduled workstream, waiting for its thread.
pub(crate) struct Scheduled {
    pub module: String,
    pub label: String,
    pub id: WorkstreamId,
    pub schedule: Schedule,
}

/// What [`Module::configure`] gets.
pub struct Configure<'a> {
    pub(crate) context: Context<'a>,
    pub(crate) scheduled: Vec<Scheduled>,
}

impl<'a> Configure<'a> {
    /// Add `workstream` to the shared engine, to be stepped as `schedule`
    /// says once every module is configured. Get the handles you need
    /// (`engine().root::<R>(id)`) before then: the runner moves to its
    /// thread.
    pub fn add_workstream(
        &mut self,
        label: &str,
        workstream: Workstream,
        schedule: Schedule,
    ) -> Result<WorkstreamId, ModuleError> {
        let Schedule::Thread { rate } = schedule;
        if !(rate.is_finite() && rate > 0.0) {
            return Err(format!(
                "workstream {label:?}: rate must be a positive number of steps per second, not {rate}"
            )
            .into());
        }
        let id = self.context.engine().add(label, workstream);
        self.scheduled.push(Scheduled { module: self.context.name.to_owned(), label: label.to_owned(), id, schedule });
        Ok(id)
    }

    /// Offer `service` to the modules configured after this one, as
    /// interface `T` (usually `dyn SomeTrait`; see [`Services`]). They find
    /// it with [`Context::query`]. The first provider of an interface keeps
    /// it.
    pub fn provide<T>(&self, service: Arc<T>) -> Result<(), crate::AlreadyProvided>
    where
        T: ?Sized + Send + Sync + 'static,
    {
        self.context.services.borrow_mut().provide(self.context.name, service)
    }
}

impl<'a> std::ops::Deref for Configure<'a> {
    type Target = Context<'a>;
    fn deref(&self) -> &Context<'a> {
        &self.context
    }
}

/// What modules get in every phase: who they are, the project, the clock
/// and the shared block engine.
pub struct Context<'a> {
    pub(crate) name: &'a str,
    pub(crate) project: &'a Project,
    pub(crate) clock: Clock,
    pub(crate) engine: &'a Arc<Mutex<Engine>>,
    /// A `RefCell` (a borrow checked at run time) because `Configure`
    /// provides through the same shared `Context` it derefs to. Modules
    /// live on one thread, so no lock is needed.
    pub(crate) services: &'a RefCell<Services>,
}

impl<'a> Context<'a> {
    /// This instance's name (its `[modules.<name>]` key). Borrowed from the
    /// config, not from `self`, so `cx.add_workstream(cx.name(), ...)`
    /// compiles.
    pub fn name(&self) -> &'a str {
        self.name
    }

    pub fn project(&self) -> &'a Project {
        self.project
    }

    /// The project's `content/` folder.
    pub fn content_dir(&self) -> PathBuf {
        self.project.content_dir()
    }

    /// The one clock every thread stamps events with.
    pub fn clock(&self) -> Clock {
        self.clock
    }

    /// The shared block engine, locked: add or rebuild workstreams, connect
    /// mailboxes, get handles and senders. Keep the guard short; never
    /// lock it from a real-time thread.
    pub fn engine(&self) -> MutexGuard<'_, Engine> {
        lock(self.engine)
    }

    /// The shared block engine itself, for modules that keep changing their
    /// workstreams while running (the audio module's patch).
    pub fn shared_engine(&self) -> Arc<Mutex<Engine>> {
        self.engine.clone()
    }

    /// The service another module offers as interface `T` (see
    /// [`Configure::provide`]). In `configure`, only modules listed earlier
    /// have provided theirs.
    pub fn query<T>(&self) -> Option<Arc<T>>
    where
        T: ?Sized + Send + Sync + 'static,
    {
        self.services.borrow().query::<T>()
    }

    /// Which module provides interface `T`.
    pub fn provider<T>(&self) -> Option<String>
    where
        T: ?Sized + 'static,
    {
        self.services.borrow().provider::<T>().map(str::to_owned)
    }
}

/// Lock the engine, ignoring poisoning: what it guards is control-side
/// data that stays usable, and the show goes on.
pub(crate) fn lock(engine: &Mutex<Engine>) -> MutexGuard<'_, Engine> {
    engine.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

type Factory = Box<dyn Fn(&Settings) -> Result<Box<dyn Module>, ModuleError>>;

/// Module kinds by name: what `engine.modules` (or `kind = ...`) can ask
/// for. A project's app starts from [`Registry::builtin`] and adds its own:
///
/// ```ignore
/// let mut registry = enso_engine::Registry::builtin();
/// registry.add("pulse", |settings| Ok(Box::new(Pulse::new(settings.parse()?))));
/// enso_engine::main(registry)
/// ```
#[derive(Default)]
pub struct Registry {
    factories: BTreeMap<String, Factory>,
}

impl Registry {
    /// No modules.
    pub fn new() -> Self {
        Self::default()
    }

    /// The modules enso-engine provides: `audio`. (The window, `winit`, is
    /// in `enso-ui`: `enso_ui::register(&mut registry)`.)
    pub fn builtin() -> Self {
        let mut registry = Self::new();
        registry.add("audio", |settings| Ok(Box::new(crate::modules::audio::AudioModule::new(settings.parse()?))));
        registry
    }

    /// Register (or replace) a module kind.
    pub fn add(
        &mut self,
        kind: &str,
        factory: impl Fn(&Settings) -> Result<Box<dyn Module>, ModuleError> + 'static,
    ) -> &mut Self {
        self.factories.insert(kind.to_owned(), Box::new(factory));
        self
    }

    pub fn kinds(&self) -> impl Iterator<Item = &str> {
        self.factories.keys().map(String::as_str)
    }

    pub(crate) fn create(&self, kind: &str, settings: &Settings) -> Result<Box<dyn Module>, ModuleError> {
        let factory = self.factories.get(kind).ok_or_else(|| {
            let known = self.kinds().collect::<Vec<_>>().join(", ");
            format!("no module kind {kind:?} is registered (known: {known})")
        })?;
        factory(settings)
    }
}

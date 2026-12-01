//! [`Runtime`]: creates a project's modules, lets them configure the
//! shared block engine, runs each scheduled workstream on its own thread,
//! and keeps the host side going (module updates, freeing swapped-out
//! graphs, publishing the graph to VS Code).

use std::{
    cell::RefCell,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use enso_block::{Engine, Workstream};
use enso_core::{Clock, Timestamp};
use enso_vscode::{ClientOptions, RemoteClient};

use crate::{
    Configure, Context, HostLoop, Module, Project, Registry, Schedule, Services,
    module::{Scheduled, lock},
};

/// What every step of a thread-scheduled workstream gets as its context
/// (`io.context::<Tick>()`).
#[derive(Debug, Clone, Copy)]
pub struct Tick {
    /// 0, 1, 2, ...
    pub index: u64,
    /// The nominal time between steps (1 / rate).
    pub period: Duration,
    /// When this step began, on the shared clock.
    pub time: Timestamp,
}

/// A module that couldn't be created, configured or started (and was left
/// out).
#[derive(Debug, Clone, PartialEq)]
pub struct ModuleFailure {
    pub module: String,
    pub error: String,
}

struct Instance {
    name: String,
    module: Box<dyn Module>,
}

struct Worker {
    label: String,
    handle: JoinHandle<()>,
}

/// Stops a running [`Runtime::run`] from anywhere (another thread, a
/// signal handler).
#[derive(Clone, Default)]
pub struct StopHandle(Arc<AtomicBool>);

impl StopHandle {
    pub fn stop(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_stopped(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// A running engine. Dropping it stops the threads.
pub struct Runtime {
    project: Project,
    clock: Clock,
    engine: Arc<Mutex<Engine>>,
    /// What modules provide each other. Dropped with the runtime, on the
    /// host thread, after `Drop` joined the workstream threads: a service
    /// (the window) outlives the workstreams using it.
    services: RefCell<Services>,
    modules: Vec<Instance>,
    failed: Vec<ModuleFailure>,
    workers: Vec<Worker>,
    /// Tells the workstream threads to finish (set at shutdown).
    halt: Arc<AtomicBool>,
    /// Ends `run`.
    stop: StopHandle,
    vscode: Option<RemoteClient>,
    published: Option<u64>,
    /// A module's loop for the host thread, run by `run` instead of ours.
    host_loop: Option<Box<dyn HostLoop>>,
}

impl Runtime {
    /// Create the project's modules (from `registry`), configure them in
    /// order, start the workstream threads, then start the modules. Module
    /// failures are logged and listed in [`failed`](Self::failed); the
    /// rest runs.
    pub fn start(project: Project, registry: &Registry) -> Self {
        let clock = Clock::new();
        let engine = Arc::new(Mutex::new(Engine::new()));
        let services = RefCell::new(Services::new());
        let mut failed = Vec::new();
        let mut fail = |module: &str, phase: &str, error: String| {
            log::error!("module {module:?} failed to {phase}: {error}");
            failed.push(ModuleFailure { module: module.to_owned(), error: format!("{phase}: {error}") });
        };

        let mut modules = Vec::new();
        let mut scheduled: Vec<Scheduled> = Vec::new();
        for config in &project.engine().modules {
            let mut module = match registry.create(&config.kind, &config.settings) {
                Ok(module) => module,
                Err(err) => {
                    fail(&config.name, "be created", err.to_string());
                    continue;
                }
            };
            let mut cx = Configure {
                context: Context { name: &config.name, project: &project, clock, engine: &engine, services: &services },
                scheduled: Vec::new(),
            };
            match module.configure(&mut cx) {
                Ok(()) => {
                    scheduled.append(&mut cx.scheduled);
                    modules.push(Instance { name: config.name.clone(), module });
                }
                // Its workstreams stay in the engine (visible when
                // inspecting) but nothing steps them.
                Err(err) => fail(&config.name, "configure", err.to_string()),
            }
        }

        // Every workstream is in: report how linking by tag across them went
        // (blocks.md §5a). Errors are logged like a module's; the rest runs.
        {
            let engine = lock(&engine);
            if let Err(err) = engine.check_tags() {
                fail("engine", "link by tag", err.to_string());
            }
            for warning in engine.unresolved_tags() {
                log::warn!("{warning}");
            }
        }

        let halt = Arc::new(AtomicBool::new(false));
        let mut workers = Vec::new();
        for s in scheduled {
            let Some(workstream) = lock(&engine).take(s.id) else {
                fail(
                    &s.module,
                    "start",
                    format!("workstream {:?} was taken out of the engine before it could start", s.label),
                );
                continue;
            };
            let Schedule::Thread { rate } = s.schedule;
            let name = format!("enso:{}/{}", s.module, s.label);
            let halt = halt.clone();
            match thread::Builder::new().name(name).spawn(move || step_at(workstream, rate, clock, &halt)) {
                Ok(handle) => workers.push(Worker { label: s.label, handle }),
                Err(err) => fail(&s.module, "start", format!("no thread for {:?}: {err}", s.label)),
            }
        }

        let mut started = Vec::new();
        let mut host_loop: Option<(String, Box<dyn HostLoop>)> = None;
        for mut instance in modules {
            let mut cx = Context { name: &instance.name, project: &project, clock, engine: &engine, services: &services };
            if let Err(err) = instance.module.start(&mut cx) {
                fail(&instance.name, "start", err.to_string());
                continue;
            }
            if let Some(main) = instance.module.host_loop() {
                if let Some((owner, _)) = &host_loop {
                    let error = format!("it needs the host thread's loop, which {owner:?} already runs");
                    fail(&instance.name, "start", error);
                    instance.module.stop();
                    continue;
                }
                host_loop = Some((instance.name.clone(), main));
            }
            started.push(instance);
        }

        let vscode = project.vscode_address().map(|address| {
            RemoteClient::with_options(address, ClientOptions { app: project.name().to_owned(), ..Default::default() })
        });
        let runtime = Self {
            project,
            clock,
            engine,
            services,
            modules: started,
            failed,
            workers,
            halt,
            stop: StopHandle::default(),
            vscode,
            published: None,
            host_loop: host_loop.map(|(_, main)| main),
        };
        log::info!(
            "{}: {} module(s) running, {} workstream thread(s): {}",
            runtime.project.name(),
            runtime.modules.len(),
            runtime.workers.len(),
            runtime.workers.iter().map(|w| w.label.as_str()).collect::<Vec<_>>().join(", ")
        );
        runtime
    }

    /// One round of host work: module updates, freeing what workstreams
    /// swapped out, and sending the graph to VS Code if it changed.
    pub fn update(&mut self) {
        for instance in &mut self.modules {
            let mut cx =
                Context {
                name: &instance.name,
                project: &self.project,
                clock: self.clock,
                engine: &self.engine,
                services: &self.services,
            };
            instance.module.update(&mut cx);
        }
        let mut engine = lock(&self.engine);
        engine.collect_garbage();
        if let Some(vscode) = &self.vscode
            && self.published != Some(engine.revision())
        {
            vscode.publish(&engine.snapshot());
            self.published = Some(engine.revision());
        }
    }

    /// Call [`update`](Self::update) at the configured rate until
    /// [`stop_handle`](Self::stop_handle) is used, then shut down.
    ///
    /// If a module took over the host thread's loop
    /// ([`Module::host_loop`]), that loop runs instead and calls `update`
    /// itself; when it returns (the window was closed), the engine shuts
    /// down.
    pub fn run(mut self) {
        if let Some(main) = self.host_loop.take() {
            main.run(&mut Host { runtime: &mut self });
            return;
        }
        let period = self.update_period();
        while !self.stop.is_stopped() {
            let began = Instant::now();
            self.update();
            thread::sleep(period.saturating_sub(began.elapsed()));
        }
    }

    /// How often [`update`](Self::update) should run (`engine.update_rate`).
    pub fn update_period(&self) -> Duration {
        Duration::from_secs_f64(1.0 / self.project.engine().update_rate)
    }

    /// Whether a module runs the host thread's loop (see [`run`](Self::run)).
    pub fn has_host_loop(&self) -> bool {
        self.host_loop.is_some()
    }

    pub fn stop_handle(&self) -> StopHandle {
        self.stop.clone()
    }

    pub fn project(&self) -> &Project {
        &self.project
    }

    pub fn clock(&self) -> Clock {
        self.clock
    }

    /// The shared block engine (the control side of every workstream).
    pub fn engine(&self) -> &Arc<Mutex<Engine>> {
        &self.engine
    }

    /// Modules left out, and why.
    pub fn failed(&self) -> &[ModuleFailure] {
        &self.failed
    }

    /// Names of the running modules, in order.
    pub fn modules(&self) -> impl Iterator<Item = &str> {
        self.modules.iter().map(|m| m.name.as_str())
    }

    /// Labels of the workstreams that have threads.
    pub fn threads(&self) -> impl Iterator<Item = &str> {
        self.workers.iter().map(|w| w.label.as_str())
    }
}

/// What a module's [`HostLoop`] gets: the runtime's host-side work, to do
/// between its own.
pub struct Host<'a> {
    runtime: &'a mut Runtime,
}

impl Host<'_> {
    /// One round of host work: see [`Runtime::update`].
    pub fn update(&mut self) {
        self.runtime.update();
    }

    /// How often to call [`update`](Self::update).
    pub fn update_period(&self) -> Duration {
        self.runtime.update_period()
    }

    /// The [`StopHandle`] was used: return from the loop.
    pub fn is_stopped(&self) -> bool {
        self.runtime.stop.is_stopped()
    }

    /// End the loop from inside (it should then return).
    pub fn stop(&self) {
        self.runtime.stop.stop();
    }

    pub fn clock(&self) -> Clock {
        self.runtime.clock
    }
}

impl Drop for Runtime {
    /// Stop the threads (each finishes its current step), then the modules
    /// (in reverse order).
    fn drop(&mut self) {
        self.halt.store(true, Ordering::Relaxed);
        for worker in self.workers.drain(..) {
            if worker.handle.join().is_err() {
                log::error!("workstream thread {:?} panicked", worker.label);
            }
        }
        for instance in self.modules.iter_mut().rev() {
            instance.module.stop();
        }
        lock(&self.engine).collect_garbage();
    }
}

/// A workstream thread: step `rate` times a second until halted.
fn step_at(mut workstream: Workstream, rate: f64, clock: Clock, halt: &AtomicBool) {
    let period = Duration::from_secs_f64(1.0 / rate);
    let mut next = Instant::now();
    let mut index = 0;
    while !halt.load(Ordering::Relaxed) {
        workstream.step_with(&Tick { index, period, time: clock.now() });
        index += 1;
        next += period;
        let now = Instant::now();
        if next > now {
            thread::sleep(next - now);
        } else if now - next > 4 * period {
            // Far behind (a stall, a debugger): skip ahead, don't burst.
            next = now;
        }
    }
}

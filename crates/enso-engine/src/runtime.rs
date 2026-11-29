//! [`Runtime`]: creates a project's modules, lets them configure the
//! shared block engine, runs each scheduled workstream on its own thread,
//! and keeps the host side going (module updates, freeing swapped-out
//! graphs, publishing the graph to VS Code).

use std::{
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
    Configure, Context, Module, Project, Registry, Schedule,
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
    modules: Vec<Instance>,
    failed: Vec<ModuleFailure>,
    workers: Vec<Worker>,
    /// Tells the workstream threads to finish (set at shutdown).
    halt: Arc<AtomicBool>,
    /// Ends `run`.
    stop: StopHandle,
    vscode: Option<RemoteClient>,
    published: Option<u64>,
}

impl Runtime {
    /// Create the project's modules (from `registry`), configure them in
    /// order, start the workstream threads, then start the modules. Module
    /// failures are logged and listed in [`failed`](Self::failed); the
    /// rest runs.
    pub fn start(project: Project, registry: &Registry) -> Self {
        let clock = Clock::new();
        let engine = Arc::new(Mutex::new(Engine::new()));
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
                context: Context { name: &config.name, project: &project, clock, engine: &engine },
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
        for mut instance in modules {
            let mut cx = Context { name: &instance.name, project: &project, clock, engine: &engine };
            match instance.module.start(&mut cx) {
                Ok(()) => started.push(instance),
                Err(err) => fail(&instance.name, "start", err.to_string()),
            }
        }

        let vscode = vscode_address(&project).map(|address| {
            RemoteClient::with_options(address, ClientOptions { app: project.name().to_owned(), ..Default::default() })
        });
        let runtime = Self {
            project,
            clock,
            engine,
            modules: started,
            failed,
            workers,
            halt,
            stop: StopHandle::default(),
            vscode,
            published: None,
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
                Context { name: &instance.name, project: &self.project, clock: self.clock, engine: &self.engine };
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
    pub fn run(mut self) {
        let period = Duration::from_secs_f64(1.0 / self.project.engine().update_rate);
        while !self.stop.is_stopped() {
            let began = Instant::now();
            self.update();
            thread::sleep(period.saturating_sub(began.elapsed()));
        }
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

/// `ENSO_VSCODE` if set, else the project's `[vscode] address`.
fn vscode_address(project: &Project) -> Option<String> {
    match std::env::var_os(enso_vscode::ADDRESS_VAR) {
        Some(_) => enso_vscode::address_from_env(),
        None => project.engine().vscode.clone(),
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

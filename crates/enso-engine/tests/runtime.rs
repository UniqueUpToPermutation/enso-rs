//! The runtime with small test modules: threads, ticks, failures, audio.

use std::time::{Duration, Instant};

use enso_block::{Block, Delivery, InterfaceKind, Io, MailReceiver, Outbox, Ports, Workstream};
use enso_engine::{
    Configure, EngineConfig, Module, ModuleConfig, ModuleError, Project, Registry, Runtime, Schedule, Settings, Tick,
};

/// Mails the index of every tick it's stepped with.
#[derive(Ports, Default)]
struct Ticker {
    #[outbox]
    ticks: Outbox<u64>,
}

impl Block for Ticker {
    fn process(&mut self, io: &Io) {
        if let Some(tick) = io.context::<Tick>() {
            io.send(self.ticks, tick.index);
        }
    }
}

struct TickerModule {
    rate: f64,
    listener: std::sync::Arc<std::sync::Mutex<Option<MailReceiver<u64>>>>,
}

impl Module for TickerModule {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        let workstream = Workstream::build(Ticker::default())?;
        let id = cx.add_workstream(cx.name(), workstream, Schedule::Thread { rate: self.rate })?;
        let mut engine = cx.engine();
        let ticks = engine.root::<Ticker>(id)?.ticks;
        *self.listener.lock().unwrap() = Some(engine.listen(ticks, Delivery::Queue(10_000))?);
        Ok(())
    }
}

struct Failing;

impl Module for Failing {
    fn configure(&mut self, _cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        Err("deliberately broken".into())
    }
}

fn project(modules: &[(&str, &str, &str)]) -> Project {
    let modules = modules
        .iter()
        .map(|(name, kind, settings)| ModuleConfig {
            name: (*name).into(),
            kind: (*kind).into(),
            settings: Settings::new(toml::from_str(settings).unwrap()),
        })
        .collect();
    let config = EngineConfig { modules, vscode: None, update_rate: 30.0 };
    Project::in_memory(std::env::temp_dir(), "test", config)
}

type Listener = std::sync::Arc<std::sync::Mutex<Option<MailReceiver<u64>>>>;

fn registry(listener: &Listener) -> Registry {
    let mut registry = Registry::builtin();
    let listener = listener.clone();
    registry.add("ticker", move |settings| {
        let rate = settings.table().get("rate").and_then(|v| v.as_float()).unwrap_or(200.0);
        Ok(Box::new(TickerModule { rate, listener: listener.clone() }))
    });
    registry.add("failing", |_| Ok(Box::new(Failing)));
    registry
}

#[test]
fn scheduled_workstreams_step_on_their_own_threads() {
    let listener = Listener::default();
    let runtime = Runtime::start(project(&[("clock", "ticker", "rate = 200.0")]), &registry(&listener));
    assert!(runtime.failed().is_empty(), "{:?}", runtime.failed());
    assert_eq!(runtime.threads().collect::<Vec<_>>(), ["clock"]);

    let receiver = listener.lock().unwrap().take().unwrap();
    let start = Instant::now();
    let mut seen = Vec::new();
    while seen.len() < 20 && start.elapsed() < Duration::from_secs(5) {
        seen.extend(receiver.drain());
        std::thread::sleep(Duration::from_millis(5));
    }
    // Ticks arrive in order, counted from 0, at about the rate asked for.
    assert!(seen.len() >= 20, "only {} ticks in 5 s", seen.len());
    assert_eq!(seen[..20], (0..20).collect::<Vec<u64>>()[..]);
    assert!(start.elapsed() >= Duration::from_millis(80), "200 Hz shouldn't give 20 ticks in {:?}", start.elapsed());

    // Dropping the runtime stops and joins the thread.
    drop(runtime);
    let after = receiver.drain().count();
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(receiver.drain().count(), 0, "still ticking after shutdown ({after} drained)");
}

#[test]
fn broken_modules_are_left_out_and_the_rest_runs() {
    let listener = Listener::default();
    let runtime = Runtime::start(
        project(&[
            ("nope", "no-such-kind", ""),
            ("bad", "failing", ""),
            ("clock", "ticker", "rate = 0.0"),
            ("ok", "ticker", ""),
        ]),
        &registry(&listener),
    );
    let failed: Vec<&str> = runtime.failed().iter().map(|f| f.module.as_str()).collect();
    assert_eq!(failed, ["nope", "bad", "clock"]);
    assert!(runtime.failed()[0].error.contains("no module kind \"no-such-kind\""));
    assert!(runtime.failed()[2].error.contains("rate must be a positive number"));
    assert_eq!(runtime.modules().collect::<Vec<_>>(), ["ok"]);
    assert_eq!(runtime.threads().collect::<Vec<_>>(), ["ok"]);
}

#[test]
fn audio_module_joins_the_shared_engine() {
    let listener = Listener::default();
    let mut runtime = Runtime::start(
        project(&[("audio", "audio", r#"device = "none""#), ("clock", "ticker", "")]),
        &registry(&listener),
    );
    assert!(runtime.failed().is_empty(), "{:?}", runtime.failed());
    runtime.update();
    let snapshot = runtime.engine().lock().unwrap().snapshot();
    let labels: Vec<(&str, bool)> = snapshot.workstreams.iter().map(|w| (w.label.as_str(), w.realtime)).collect();
    assert_eq!(labels, [("audio", true), ("clock", false)]);
    // The synth patch is built: MIDI in → synth → gain → speakers.
    let audio = &snapshot.workstreams[0];
    let types: Vec<&str> = audio.blocks.iter().map(|b| b.type_name.rsplit("::").next().unwrap()).collect();
    for wanted in ["MidiFilter", "TestSynth", "Gain", "AudioOut"] {
        assert!(types.contains(&wanted), "{wanted} missing from {types:?}");
    }
    assert!(audio.blocks.iter().flat_map(|b| &b.interfaces).any(|i| i.kind == InterfaceKind::Inbox));
    // The audio thread isn't a runtime thread: the sound card steps it.
    assert_eq!(runtime.threads().collect::<Vec<_>>(), ["clock"]);
}

/// Takes over the host thread's loop: runs `updates` host updates, then
/// returns (like a window being closed).
struct LoopModule {
    updates: usize,
    counted: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

struct CountingLoop {
    updates: usize,
}

impl enso_engine::HostLoop for CountingLoop {
    fn run(self: Box<Self>, host: &mut enso_engine::Host<'_>) {
        for _ in 0..self.updates {
            assert!(!host.is_stopped());
            host.update();
        }
    }
}

impl Module for LoopModule {
    fn configure(&mut self, _cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        Ok(())
    }

    fn update(&mut self, _cx: &mut enso_engine::Context<'_>) {
        self.counted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    fn host_loop(&mut self) -> Option<Box<dyn enso_engine::HostLoop>> {
        Some(Box::new(CountingLoop { updates: self.updates }))
    }
}

#[test]
fn a_module_can_run_the_host_loop_but_only_one() {
    let counted = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut registry = Registry::new();
    let c = counted.clone();
    registry.add("looper", move |_| Ok(Box::new(LoopModule { updates: 3, counted: c.clone() })));
    let runtime = Runtime::start(project(&[("first", "looper", ""), ("second", "looper", "")]), &registry);

    // The second can't have the loop too: left out, like any failure.
    assert_eq!(runtime.modules().collect::<Vec<_>>(), ["first"]);
    assert_eq!(runtime.failed().len(), 1);
    assert!(runtime.failed()[0].error.contains("already runs"), "{:?}", runtime.failed());
    assert!(runtime.has_host_loop());

    // `run` hands the thread to the module's loop, whose updates reach the
    // modules, and returns when the loop does.
    runtime.run();
    assert_eq!(counted.load(std::sync::atomic::Ordering::Relaxed), 3);
}


/// An interface one module provides and another finds (see `Services`).
trait Answer: Send + Sync {
    fn answer(&self) -> u32;
}

struct Provider(u32);

impl Answer for Provider {
    fn answer(&self) -> u32 {
        self.0
    }
}

impl Module for Provider {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        cx.provide::<dyn Answer>(std::sync::Arc::new(Provider(self.0)))?;
        Ok(())
    }
}

/// What an `Asker` found: the answer and who provided it.
type Found = std::sync::Arc<std::sync::Mutex<Vec<Option<(u32, String)>>>>;

/// Records what it found in configure and in start.
struct Asker(Found);

impl Module for Asker {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        let found = cx.query::<dyn Answer>().map(|a| (a.answer(), cx.provider::<dyn Answer>().unwrap()));
        self.0.lock().unwrap().push(found);
        Ok(())
    }

    fn start(&mut self, cx: &mut enso_engine::Context<'_>) -> Result<(), ModuleError> {
        let found = cx.query::<dyn Answer>().map(|a| (a.answer(), cx.provider::<dyn Answer>().unwrap()));
        self.0.lock().unwrap().push(found);
        Ok(())
    }
}

#[test]
fn modules_find_services_of_earlier_modules_by_interface() {
    let seen = Found::default();
    let mut registry = Registry::new();
    registry.add("provider", |settings| {
        Ok(Box::new(Provider(settings.table().get("n").and_then(|v| v.as_integer()).unwrap_or(0) as u32)))
    });
    let asker = seen.clone();
    registry.add("asker", move |_| Ok(Box::new(Asker(asker.clone()))));

    let runtime = Runtime::start(
        project(&[
            ("early", "asker", ""),
            ("answers", "provider", "n = 42"),
            ("late", "asker", ""),
            ("again", "provider", "n = 7"),
        ]),
        &registry,
    );
    // The second provider of the same interface fails; the first keeps it.
    let failed: Vec<&str> = runtime.failed().iter().map(|f| f.module.as_str()).collect();
    assert_eq!(failed, ["again"]);
    assert!(runtime.failed()[0].error.contains("already provided by \"answers\""), "{:?}", runtime.failed());

    let answer = Some((42, "answers".to_owned()));
    // configure: `early` comes before the provider, `late` after; start: both see it.
    assert_eq!(*seen.lock().unwrap(), [None, answer.clone(), answer.clone(), answer]);
}

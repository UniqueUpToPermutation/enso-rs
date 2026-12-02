//! The sim workstream: worlds circulate between it and the renderer.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering::SeqCst},
    },
    thread,
    time::{Duration, Instant},
};

use enso_block::{AwaitMail, Block, Delivery, Engine, In, Interrupter, Io, MailReceiver, Phased, Ports, Repeat, Tag, Workstream};
use enso_sim::{Publish, SimBegin, SimSettings, SimWork};
use enso_visual::{
    RenderWorld,
    runtime::{DRAWN, WORLD},
};

/// A workstream stepped on its own thread until interrupted, as the
/// runtime's threads do.
struct Running {
    stop: Interrupter,
    thread: thread::JoinHandle<()>,
}

impl Running {
    fn start(mut ws: Workstream) -> Self {
        let stop = ws.interrupter();
        let stopping = stop.clone();
        let thread = thread::spawn(move || {
            while !stopping.is_interrupted() {
                ws.step();
                if !ws.should_loop() {
                    break;
                }
            }
        });
        Self { stop, thread }
    }

    /// Interrupt and join: fails the test if the thread doesn't stop.
    fn stop(self) {
        self.stop.interrupt();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !self.thread.is_finished() {
            assert!(Instant::now() < deadline, "the workstream didn't stop when interrupted");
            thread::sleep(Duration::from_millis(1));
        }
        self.thread.join().unwrap();
    }
}

fn settings(worlds: usize) -> SimSettings {
    SimSettings { worlds, max_dt: 0.1, clear_color: [0.25, 0.5, 0.75] }
}

/// Wait (up to a second) until `receiver` has `count` worlds in total.
fn receive(receiver: &MailReceiver<RenderWorld>, got: &mut Vec<RenderWorld>, count: usize) {
    let deadline = Instant::now() + Duration::from_secs(1);
    while got.len() < count && Instant::now() < deadline {
        got.extend(receiver.drain());
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(got.len(), count, "worlds published");
}

/// Wait a moment, then check that nothing more came.
fn nothing_more(receiver: &MailReceiver<RenderWorld>) {
    thread::sleep(Duration::from_millis(100));
    assert_eq!(receiver.drain().count(), 0, "the sim should be waiting for a world");
}

/// The sim in an engine, with the test standing in for the renderer: it
/// receives the worlds (`WORLD`) and hands them back (`DRAWN`).
fn sim(settings: &SimSettings) -> (Running, MailReceiver<RenderWorld>, enso_block::MailSender<RenderWorld>) {
    let mut engine = Engine::new();
    let id = engine.add("sim", enso_sim::workstream(settings).unwrap());
    let end = engine.root::<Phased<SimBegin, SimWork, Publish>>(id).unwrap().end;
    let out = engine.get(end).unwrap().out;
    let worlds = engine.listen(out, Delivery::Queue(16)).unwrap();
    let drawn = engine.sender_tag(DRAWN).unwrap();
    (Running::start(engine.take(id).unwrap()), worlds, drawn)
}

#[test]
fn the_first_steps_go_at_once_then_the_sim_waits_for_a_world() {
    let (running, worlds, drawn) = sim(&settings(3));
    let mut got = Vec::new();
    receive(&worlds, &mut got, 3);
    nothing_more(&worlds);
    assert!(got.iter().all(|w| w.clear_color.to_array() == [0.25, 0.5, 0.75, 1.0]));
    assert_eq!(got[0].time, 0.0, "the first step has no time before it");

    drawn.send(got.remove(0));
    receive(&worlds, &mut got, 3);
    nothing_more(&worlds);
    running.stop();
}

#[test]
fn drawn_worlds_are_cleared_and_reused() {
    let (running, worlds, drawn) = sim(&settings(2));
    let mut got = Vec::new();
    receive(&worlds, &mut got, 2);

    let mut world = got.remove(0);
    world.meshes.reserve(1000); // a mark: its memory comes back
    world.time = 1e9;
    drawn.send(world);
    receive(&worlds, &mut got, 2);
    let reused = &got[1];
    assert!(reused.meshes.capacity() >= 1000, "the same world, memory kept");
    assert!(reused.meshes.is_empty());
    assert!(reused.time < 1.0, "the sim's time, not what the world held");
    running.stop();
}

#[test]
fn worlds_beyond_the_limit_are_dropped() {
    // The renderer keeps one world, so with 2 in circulation at most one
    // ever comes back to the sim: a second (the render module's own first
    // world) would let it run further ahead.
    let (running, worlds, drawn) = sim(&settings(2));
    let mut got = Vec::new();
    receive(&worlds, &mut got, 2);
    drawn.send(got.remove(0));
    drawn.send(got.remove(0));
    drawn.send(RenderWorld::default());
    receive(&worlds, &mut got, 1);
    nothing_more(&worlds);
    running.stop();
}

#[test]
fn a_step_is_at_most_max_dt() {
    let settings = SimSettings { max_dt: 0.001, ..settings(2) };
    let (running, worlds, drawn) = sim(&settings);
    let mut got = Vec::new();
    receive(&worlds, &mut got, 2);
    thread::sleep(Duration::from_millis(50));
    drawn.send(got.remove(0));
    receive(&worlds, &mut got, 2);
    // Three steps: the first has no dt, the others at most 1 ms each,
    // though the last waited 50 ms.
    assert!(got[1].time > 0.0 && got[1].time <= 0.002 + 1e-6, "time {}", got[1].time);
    running.stop();
}

#[test]
fn shutting_down_wakes_a_waiting_sim() {
    let (running, worlds, _drawn) = sim(&settings(2));
    receive(&worlds, &mut Vec::new(), 2);
    nothing_more(&worlds);
    running.stop();
    assert_eq!(worlds.drain().count(), 0, "nothing published while shutting down");
}

// ---- with a renderer ----------------------------------------------------------------

const LATEST: Tag<Option<RenderWorld>> = Tag::named("test::latest_world");

/// A stand-in for the render workstream's Work: records the time of every
/// world it draws.
#[derive(Ports)]
struct Draw {
    #[input(requests = LATEST)]
    world: In<Option<RenderWorld>>,
    times: Arc<Mutex<Vec<f64>>>,
    frames: Arc<AtomicU64>,
}

impl Block for Draw {
    fn process(&mut self, io: &Io) {
        if let Some(world) = &*io.read(self.world) {
            self.times.lock().unwrap().push(world.time);
            self.frames.fetch_add(1, SeqCst);
            thread::sleep(Duration::from_millis(2)); // "vsync"
        }
    }
}

#[test]
fn sim_and_renderer_step_each_other() {
    let times = Arc::new(Mutex::new(Vec::new()));
    let frames = Arc::new(AtomicU64::new(0));
    let mut engine = Engine::new();
    let sim = engine.add("sim", enso_sim::workstream(&settings(2)).unwrap());
    let draw = Draw { world: In::default(), times: times.clone(), frames: frames.clone() };
    let begin = AwaitMail::new(WORLD, LATEST).returning(DRAWN);
    let render = engine.add("render", Workstream::build(Phased::new(begin, draw, Repeat::default())).unwrap());
    assert!(engine.unresolved_tags().is_empty(), "{:?}", engine.unresolved_tags());
    assert!(engine.work::<SimWork>(sim).is_ok());

    let render = Running::start(engine.take(render).unwrap());
    let sim = Running::start(engine.take(sim).unwrap());
    let deadline = Instant::now() + Duration::from_secs(2);
    while frames.load(SeqCst) < 20 {
        assert!(Instant::now() < deadline, "only {} frames", frames.load(SeqCst));
        thread::sleep(Duration::from_millis(1));
    }
    sim.stop();
    render.stop();

    // Every frame drew a newer world than the one before.
    let times = times.lock().unwrap();
    assert!(times.windows(2).all(|w| w[0] < w[1]), "{times:?}");
}

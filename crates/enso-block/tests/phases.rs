//! Workstream phases (design §3a, decisions 28–29): Begin → Work → End,
//! and looping only when End asks.

use std::sync::{Arc, Mutex};

use enso_block::{
    Block, BuildError, Child, Engine, In, Io, Nothing, Out, Phase, Phased, Ports, Repeat, SHOULD_LOOP, Tag, Workstream,
};

type Log = Arc<Mutex<Vec<&'static str>>>;

/// Logs its name when it runs.
#[derive(Ports)]
struct Note {
    name: &'static str,
    log: Log,
}

impl Block for Note {
    fn process(&mut self, _io: &Io) {
        self.log.lock().unwrap().push(self.name);
    }
}

fn note(name: &'static str, log: &Log) -> Note {
    Note { name, log: log.clone() }
}

/// Two notes as one phase.
#[derive(Ports)]
struct Pair {
    #[child(init = note(self.names.0, &self.log))]
    a: Child<Note>,
    #[child(init = note(self.names.1, &self.log))]
    b: Child<Note>,
    names: (&'static str, &'static str),
    log: Log,
}

impl Block for Pair {}

fn pair(names: (&'static str, &'static str), log: &Log) -> Pair {
    Pair { a: Child::default(), b: Child::default(), names, log: log.clone() }
}

#[test]
fn phases_run_in_order() {
    let log = Log::default();
    let mut ws =
        Workstream::build(Phased::new(pair(("b1", "b2"), &log), pair(("w1", "w2"), &log), note("e", &log))).unwrap();
    assert!(ws.is_phased());
    ws.step();
    assert_eq!(*log.lock().unwrap(), ["b1", "b2", "w1", "w2", "e"]);
    // No SHOULD_LOOP in End: the workstream has finished.
    assert!(!ws.should_loop());
}

/// Counts its steps; provides the count.
const COUNT: Tag<u32> = Tag::named("count");

#[derive(Ports, Default)]
struct Counter {
    #[output(provides = COUNT)]
    count: Out<u32>,
}

impl Block for Counter {
    fn process(&mut self, io: &Io) {
        *io.write(self.count) += 1;
    }
}

/// End: loops until the count reaches 3.
#[derive(Ports, Default)]
struct UntilThree {
    #[input(requests = COUNT)]
    count: In<u32>,
    #[output(provides = SHOULD_LOOP)]
    again: Out<bool>,
}

impl Block for UntilThree {
    fn process(&mut self, io: &Io) {
        *io.write(self.again) = *io.read(self.count) < 3;
    }
}

#[test]
fn end_decides_whether_to_loop() {
    let mut ws = Workstream::build(Phased::new(Nothing, Counter::default(), UntilThree::default())).unwrap();
    let mut steps = 0;
    loop {
        ws.step();
        steps += 1;
        if !ws.should_loop() {
            break;
        }
    }
    assert_eq!(steps, 3);

    let mut forever = Workstream::build(Phased::new(Nothing, Counter::default(), Repeat::default())).unwrap();
    forever.step();
    assert!(forever.should_loop());

    // Without phases there's no End: it has finished after any step.
    let mut plain = Workstream::build(Counter::default()).unwrap();
    plain.step();
    assert!(!plain.should_loop());
}

#[test]
fn the_work_block_is_reachable_by_type() {
    let ws = Workstream::build(Phased::new(Nothing, Counter::default(), Repeat::default())).unwrap();
    let count = ws.work::<Counter>().unwrap().count;
    assert!(ws.work::<Repeat>().is_none(), "wrong type");
    let mut engine = Engine::new();
    let id = engine.add("counter", ws);
    engine.step_all();
    assert_eq!(*engine.workstream(id).unwrap().read(count).unwrap(), 1);
    assert!(engine.work::<Counter>(id).is_ok());
}

/// A Work block that wants something End computes: a link back in time.
#[derive(Ports, Default)]
struct WantsCount {
    #[input(requests = COUNT)]
    count: In<u32>,
}

impl Block for WantsCount {}

#[test]
fn a_link_back_to_an_earlier_phase_is_an_error() {
    let err = Workstream::build(Phased::new(Nothing, WantsCount::default(), Counter::default())).err().expect("error");
    match err {
        BuildError::PhaseOrder { from, to, from_phase, to_phase } => {
            assert_eq!((from.as_str(), to.as_str()), ("end/count", "work/count"));
            assert_eq!((from_phase, to_phase), (Phase::End, Phase::Work));
        }
        other => panic!("expected PhaseOrder, got {other}"),
    }
}

#[test]
fn the_snapshot_shows_phases() {
    let log = Log::default();
    let mut engine = Engine::new();
    engine.add(
        "ws",
        Workstream::build(Phased::new(note("b", &log), pair(("w1", "w2"), &log), Repeat::default())).unwrap(),
    );
    let snapshot = engine.snapshot();
    let phases: Vec<(&str, Option<Phase>)> =
        snapshot.workstreams[0].blocks.iter().map(|b| (b.path.as_str(), b.phase)).collect();
    assert_eq!(
        phases,
        [
            ("", None),
            ("begin", Some(Phase::Begin)),
            ("work", Some(Phase::Work)),
            ("work/a", Some(Phase::Work)),
            ("work/b", Some(Phase::Work)),
            ("end", Some(Phase::End)),
        ]
    );
}

#[test]
fn phased_must_be_the_root() {
    #[derive(Ports)]
    struct Nested {
        #[child(init = Phased::new(Nothing, Nothing, Nothing))]
        inner: Child<Phased<Nothing, Nothing, Nothing>>,
    }
    impl Block for Nested {}
    let err = Workstream::build(Nested { inner: Child::default() }).err().expect("error");
    assert!(err.to_string().contains("root"), "{err}");
}

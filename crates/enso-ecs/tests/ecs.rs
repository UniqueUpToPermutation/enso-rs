//! The ECS in a workstream: queries see the start-of-step world, stores
//! apply at the end (last writer wins), placeholders resolve, despawns
//! come last, buffers drain, hand-linked pins are left alone.

use enso_block::{Block, Child, In, Io, LinkError, Linker, Nothing, Out, Phased, Ports, WorkPool, Workstream};
use enso_ecs::{Component, Despawn, Ecs, EcsBegin, EcsEnd, Entity, Query, Spawn, Store, With, Without, World};

#[derive(Debug, Clone, Copy, PartialEq)]
struct Position(f32);
impl Component for Position {}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Velocity(f32);
impl Component for Velocity {}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Frozen;
impl Component for Frozen {}

fn ecs_with(things: &[(f32, Option<f32>)]) -> (Ecs, Vec<Entity>) {
    let ecs = Ecs::new();
    let entities = {
        let mut world = ecs.world_mut();
        things
            .iter()
            .map(|&(p, v)| {
                let e = world.spawn();
                world.insert(e, Position(p));
                if let Some(v) = v {
                    world.insert(e, Velocity(v));
                }
                e
            })
            .collect()
    };
    (ecs, entities)
}

fn position(ecs: &Ecs, e: Entity) -> Option<f32> {
    ecs.world().get::<Position>(e).map(|p| p.0)
}

type Root<W> = Phased<EcsBegin<Nothing>, W, EcsEnd<Nothing>>;

fn workstream<W: Block>(ecs: &Ecs, work: W) -> Workstream {
    Workstream::build(enso_ecs::phased(ecs, Nothing, work, Nothing)).unwrap()
}

// ---- moving -------------------------------------------------------------------------

/// Moves everything with a velocity that isn't frozen.
#[derive(Ports, Default)]
struct Move {
    #[input]
    movers: In<Query<(Position, Velocity, Without<Frozen>)>>,
    #[output]
    moved: Out<Store<Position>>,
}

impl Block for Move {
    fn process(&mut self, io: &Io) {
        let movers = io.read(self.movers);
        let mut moved = io.write(self.moved);
        for (entity, (p, v, ())) in movers.view().iter() {
            moved.set(entity, Position(p.0 + v.0));
        }
    }
}

/// Reads positions in the same step as `Move`, after it (by a link): sees
/// the start-of-step world anyway.
#[derive(Ports, Default)]
struct Watch {
    #[input]
    after: In<u32>,
    #[input]
    all: In<Query<(Position,)>>,
    #[output]
    sum: Out<f32>,
}

impl Block for Watch {
    fn process(&mut self, io: &Io) {
        *io.write(self.sum) = io.read(self.all).view().iter().map(|(_, (p,))| p.0).sum();
    }
}

/// Runs first (its output orders `Watch` after `Move`'s step-mate).
#[derive(Ports, Default)]
struct Tick {
    #[output]
    out: Out<u32>,
}
impl Block for Tick {}

#[derive(Ports, Default)]
struct MoveAndWatch {
    #[child]
    movement: Child<Move>,
    #[child]
    tick: Child<Tick>,
    #[child]
    watch: Child<Watch>,
}

impl Block for MoveAndWatch {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.tick].out, l[self.watch].after)
    }
}

#[test]
fn queries_read_the_start_of_step_world_and_stores_apply_at_the_end() {
    let (ecs, e) = ecs_with(&[(0.0, Some(1.0)), (10.0, Some(2.0)), (100.0, None)]);
    let mut ws = workstream(&ecs, MoveAndWatch::default());
    ws.step();
    assert_eq!([position(&ecs, e[0]), position(&ecs, e[1]), position(&ecs, e[2])], [Some(1.0), Some(12.0), Some(100.0)]);
    // `Watch` read the world as it was when the step began.
    let sum = |ws: &Workstream| {
        let work = ws.work::<MoveAndWatch>().unwrap();
        *ws.read(ws.get(work.watch).unwrap().sum).unwrap()
    };
    assert_eq!(sum(&ws), 110.0);
    ws.step();
    assert_eq!(sum(&ws), 113.0);
    assert_eq!(position(&ecs, e[0]), Some(2.0));
}

#[test]
fn one_port_per_type_and_filters_apply() {
    let (ecs, e) = ecs_with(&[(0.0, Some(1.0)), (0.0, Some(1.0))]);
    ecs.world_mut().insert(e[1], Frozen);
    let mut ws = workstream(&ecs, MoveAndWatch::default());
    ws.step();
    assert_eq!(position(&ecs, e[0]), Some(1.0));
    assert_eq!(position(&ecs, e[1]), Some(0.0), "frozen: Without<Frozen> excludes it");

    let root = ws.root::<Root<MoveAndWatch>>().unwrap();
    let load = ws.get(ws.get(root.begin).unwrap().load).unwrap();
    let store = ws.get(ws.get(root.end).unwrap().store).unwrap();
    assert_eq!(load.queries(), 2, "two query types: (Position, Velocity, Without<Frozen>) and (Position,)");
    assert_eq!(store.stores(), 1);
}

#[test]
fn the_ecs_runs_the_same_on_a_pool() {
    let (ecs, e) = ecs_with(&[(0.0, Some(1.0)), (5.0, Some(-1.0))]);
    let mut ws = workstream(&ecs, MoveAndWatch::default());
    ws.use_pool(&WorkPool::new(3).unwrap());
    assert!(ws.is_pooled());
    for _ in 0..4 {
        ws.step();
    }
    assert_eq!([position(&ecs, e[0]), position(&ecs, e[1])], [Some(4.0), Some(1.0)]);
}

// ---- several writers -----------------------------------------------------------------

/// Sets every position to `value`.
#[derive(Ports, Default)]
struct SetAll {
    value: f32,
    #[input]
    all: In<Query<(With<Position>,)>>,
    #[output]
    out: Out<Store<Position>>,
}

impl Block for SetAll {
    fn process(&mut self, io: &Io) {
        let all = io.read(self.all);
        let mut out = io.write(self.out);
        for &entity in all.entities() {
            out.set(entity, Position(self.value));
        }
    }
}

#[derive(Ports, Default)]
struct TwoWriters {
    #[child(init = SetAll { value: 1.0, ..Default::default() })]
    first: Child<SetAll>,
    #[child(init = SetAll { value: 2.0, ..Default::default() })]
    second: Child<SetAll>,
}

impl Block for TwoWriters {}

#[test]
fn the_later_writer_wins_and_buffers_start_each_step_empty() {
    let (ecs, e) = ecs_with(&[(0.0, None)]);
    let mut ws = workstream(&ecs, TwoWriters::default());
    ws.use_pool(&WorkPool::new(2).unwrap());
    for _ in 0..5 {
        ws.step();
        // `second` runs after `first` (registration order), so it wins,
        // even when the pool runs them at once.
        assert_eq!(position(&ecs, e[0]), Some(2.0));
    }
    let work = ws.work::<TwoWriters>().unwrap();
    let first = ws.get(work.first).unwrap().out;
    assert!(ws.read(first).unwrap().is_empty(), "drained by ECS store");
}

// ---- spawning and despawning --------------------------------------------------------

/// Spawns one entity a step with a position and a velocity, and despawns
/// everything at or past 3.
#[derive(Ports, Default)]
struct Life {
    #[input]
    all: In<Query<(Position,)>>,
    #[output]
    spawn: Out<Spawn>,
    #[output]
    positions: Out<Store<Position>>,
    #[output]
    velocities: Out<Store<Velocity>>,
    #[output]
    despawn: Out<Despawn>,
}

impl Block for Life {
    fn process(&mut self, io: &Io) {
        let born = io.write(self.spawn).spawn();
        assert!(born.is_placeholder());
        io.write(self.positions).set(born, Position(0.0));
        io.write(self.velocities).set(born, Velocity(1.0));
        let all = io.read(self.all);
        let mut despawn = io.write(self.despawn);
        let mut positions = io.write(self.positions);
        for (entity, (p,)) in all.view().iter() {
            if p.0 >= 3.0 {
                despawn.despawn(entity);
                // Dropped: the despawn comes last.
                positions.set(entity, Position(-1.0));
            }
        }
    }
}

#[derive(Ports, Default)]
struct LifeAndMove {
    #[child]
    life: Child<Life>,
    #[child]
    movement: Child<Move>,
}
impl Block for LifeAndMove {}

#[test]
fn spawned_placeholders_resolve_and_despawn_comes_last() {
    let ecs = Ecs::new();
    let mut ws = workstream(&ecs, LifeAndMove::default());
    ws.step();
    {
        let world = ecs.world();
        assert_eq!(world.len(), 1, "spawned at the end of the step");
        let e = world.entities().next().unwrap();
        assert!(!e.is_placeholder());
        assert_eq!(world.get::<Position>(e), Some(&Position(0.0)));
        assert_eq!(world.get::<Velocity>(e), Some(&Velocity(1.0)));
    }
    for _ in 0..10 {
        ws.step();
    }
    let world = ecs.world();
    // Born each step, moving 1 a step, gone at 3: never more than 4 alive.
    assert_eq!(world.len(), 4);
    // The -1 writes to despawning entities never show: the despawn is last.
    assert!(world.storage::<Position>().unwrap().iter().all(|(_, p)| (0.0..=3.0).contains(&p.0)));
}

/// Writes to one entity, whatever happened to it.
#[derive(Ports, Default)]
struct WriteTo {
    target: Option<Entity>,
    #[output]
    out: Out<Store<Position>>,
}

impl Block for WriteTo {
    fn process(&mut self, io: &Io) {
        if let Some(target) = self.target {
            io.write(self.out).set(target, Position(7.0));
        }
    }
}

#[test]
fn writes_to_entities_already_gone_are_dropped_and_counted() {
    let (ecs, e) = ecs_with(&[(0.0, None)]);
    ecs.world_mut().despawn(e[0]);
    let mut ws = workstream(&ecs, WriteTo { target: Some(e[0]), out: Out::default() });
    ws.step();
    ws.step();
    let world = ecs.world();
    assert_eq!(world.dropped(), 2);
    assert!(world.is_empty(), "nothing was brought back");
}

// ---- left alone -----------------------------------------------------------------------

/// Provides a query value of its own, linked by hand.
#[derive(Ports, Default)]
struct Fake {
    #[output]
    out: Out<Query<(Position,)>>,
}
impl Block for Fake {}

#[derive(Ports, Default)]
struct HandLinked {
    #[child]
    fake: Child<Fake>,
    #[child]
    watch: Child<Watch>,
}

impl Block for HandLinked {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.fake].out, l[self.watch].all)
    }
}

#[test]
fn a_hand_linked_query_pin_is_left_alone() {
    let (ecs, _) = ecs_with(&[(5.0, None)]);
    let mut ws = workstream(&ecs, HandLinked::default());
    ws.step();
    let root = ws.root::<Root<HandLinked>>().unwrap();
    let load = ws.get(ws.get(root.begin).unwrap().load).unwrap();
    assert_eq!(load.queries(), 0);
    let work = ws.work::<HandLinked>().unwrap();
    assert_eq!(*ws.read(ws.get(work.watch).unwrap().sum).unwrap(), 0.0, "the fake query is empty");
}

#[test]
fn without_an_ecs_queries_are_empty() {
    // The same block in a workstream without ECS load: its pin keeps its
    // default, an empty query.
    let mut ws = Workstream::build(Phased::new(Nothing, Watch::default(), Nothing)).unwrap();
    ws.step();
    let watch = ws.work::<Watch>().unwrap();
    assert_eq!(*ws.read(watch.sum).unwrap(), 0.0);
}

// ---- the world itself -----------------------------------------------------------------

#[test]
fn stale_entities_are_recognised() {
    let mut world = World::new();
    let a = world.spawn();
    world.insert(a, Position(1.0));
    assert!(world.despawn(a));
    let b = world.spawn();
    assert_eq!(a.index(), b.index(), "the index is reused");
    assert_ne!(a, b);
    assert!(!world.contains(a));
    assert!(!world.insert(a, Position(2.0)), "a stale entity can't be written");
    assert_eq!(world.get::<Position>(b), None);
    assert!(!world.despawn(a));
}

#[test]
fn sparse_sets_stay_dense() {
    let mut world = World::new();
    let es: Vec<Entity> = (0..5).map(|_| world.spawn()).collect();
    for (i, &e) in es.iter().enumerate() {
        world.insert(e, Position(i as f32));
    }
    world.remove::<Position>(es[1]);
    world.remove::<Position>(es[3]);
    let set = world.storage::<Position>().unwrap();
    assert_eq!(set.len(), 3);
    for (i, &e) in es.iter().enumerate() {
        let expected = (i != 1 && i != 3).then_some(Position(i as f32));
        assert_eq!(set.get(e).copied(), expected);
    }
    // A large index gets its own page, not a huge array.
    let far = (0..5000).map(|_| world.spawn()).last().unwrap();
    world.insert(far, Position(9.0));
    assert_eq!(world.get::<Position>(far), Some(&Position(9.0)));
}

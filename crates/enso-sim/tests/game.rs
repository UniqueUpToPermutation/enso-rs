//! The scene's step: `fixed_dt`, the default scene, game blocks (docs/design/scenes.md §5).

use std::sync::Arc;

use enso_block::{Block, In, Io, Out, Ports, Workstream};
use enso_ecs::{DynamicDelta, Ecs, Name, Query, Scene, SceneBackend, Store, WorldTransform};
use enso_sim::{GameBlock, SIM_STEP, SimParallel, SimSettings, SimStep};
use enso_visual::{
    RenderSceneGlobals, Transform,
    enso_asset::{ContentPort, Registry},
};

/// Steps go at once (the deltas never come back, so allow plenty), each
/// half a second.
fn settings() -> SimSettings {
    SimSettings { deltas: 1000, fixed_dt: Some(0.5), ..SimSettings::default() }
}

fn by_hand(ecs: &Ecs, parallel: SimParallel) -> Workstream {
    enso_sim::workstream_with_parallel(&settings(), ecs, parallel).unwrap()
}

fn scene_time(ecs: &Ecs) -> f64 {
    ecs.world().storage::<RenderSceneGlobals>().unwrap().iter().next().unwrap().1.time
}

#[test]
fn with_fixed_dt_every_step_after_the_first_is_that_long() {
    let ecs = Ecs::new();
    let mut ws = by_hand(&ecs, SimParallel::default());
    let mut times = Vec::new();
    for _ in 0..4 {
        ws.step();
        times.push(scene_time(&ecs));
    }
    assert_eq!(times, [0.0, 0.5, 1.0, 1.5]);
}

#[test]
fn the_default_scene_is_made_once_loaded_and_its_time_starts_then() {
    let registry = Registry::new();
    let mut data = DynamicDelta::new();
    let ring = data.spawn();
    data.set(ring, Name::new("ring"));
    let scene = registry.insert(&ContentPort::made_in_code(|_| {}), "gen:main", Scene::default(), data.clone());
    let ecs = Ecs::new();
    let mut ws = by_hand(&ecs, SimParallel::default().with_scene(Some(scene.clone())));
    let rings = |ecs: &Ecs| ecs.world().storage::<Name>().map_or(0, |s| s.len());

    for _ in 0..3 {
        ws.step();
        assert_eq!((rings(&ecs), scene_time(&ecs)), (0, 0.0), "not loaded yet: nothing, and no time");
    }
    // What the scene uploader does when content's mail comes.
    ecs.world_mut().set_asset(scene.key(), SceneBackend::Loaded(Arc::new(data)));
    let mut times = Vec::new();
    for _ in 0..3 {
        ws.step();
        assert_eq!(rings(&ecs), 1, "made once");
        times.push(scene_time(&ecs));
    }
    assert_eq!(times, [0.0, 0.5, 1.0], "the scene's time counts from the step it was made");
}

/// Moves every entity with a transform to x = the scene's time.
#[derive(Ports, Default)]
struct Mover {
    #[input(requests = SIM_STEP)]
    step: In<SimStep>,
    #[input]
    movers: In<Query<(Transform,)>>,
    #[output]
    moved: Out<Store<Transform>>,
}

impl Block for Mover {
    fn process(&mut self, io: &Io) {
        let time = io.read(self.step).time as f32;
        let movers = io.read(self.movers);
        let mut moved = io.write(self.moved);
        for (entity, (transform,)) in movers.view().iter() {
            let mut transform = *transform;
            transform.translation.x = time;
            moved.set(entity, transform);
        }
    }
}

#[test]
fn game_blocks_run_in_the_sim_and_its_world_transforms_follow() {
    let ecs = Ecs::new();
    let entity = {
        let mut world = ecs.world_mut();
        let entity = world.spawn();
        world.insert(entity, Transform::default());
        entity
    };
    let mut ws = by_hand(&ecs, SimParallel::default().with_game([GameBlock::new("mover", Mover::default())]));
    let x = |ecs: &Ecs| {
        let world = ecs.world();
        (
            world.get::<Transform>(entity).unwrap().translation.x,
            world.get::<WorldTransform>(entity).map(|w| w.0.w_axis.x),
        )
    };
    ws.step();
    assert_eq!(x(&ecs), (0.0, Some(0.0)));
    ws.step();
    assert_eq!(x(&ecs), (0.5, Some(0.5)), "world transforms are the step's, not a step behind");
    ws.step();
    assert_eq!(x(&ecs), (1.0, Some(1.0)));
}

#[test]
fn settings_are_checked() {
    let check = |s: SimSettings| s.check();
    assert!(check(SimSettings { fixed_dt: Some(0.0), ..SimSettings::default() }).unwrap_err().contains("fixed_dt"));
    assert!(check(SimSettings { scene: Some("../x.scene.toml".into()), ..SimSettings::default() }).is_err());
    let parsed: SimSettings = toml::from_str("fixed_dt = 0.25\nscene = \"scenes/main.scene.toml\"").unwrap();
    assert_eq!((parsed.fixed_dt, parsed.scene.as_deref()), (Some(0.25), Some("scenes/main.scene.toml")));
    assert!(check(parsed).is_ok());
}

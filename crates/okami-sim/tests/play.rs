//! Play (the scene editor's ▶): the play workstream runs a scene it's given
//! with the sim's blocks, a step each time it's asked, and throws it away
//! when stopped.

use std::sync::Arc;

use okami_block::{Delivery, Engine};
use okami_ecs::{Ecs, Name, SceneBackend, SceneImporter, SceneParams, WorldTransform};
use okami_sim::{
    SimParallel, SimSettings,
    play::{PlayFrame, PlayMail, PlayRoot, PlayScene, play_workstream},
};
use okami_visual::{
    Transform,
    okami_asset::{
        ContentPort, Registry,
        import::{Importer, LoadContext},
    },
};

/// An entity whose behaviour moves it with the scene's time (x = 2 × time).
const SCENE: &str = r#"
[[entity]]
name = "cube"
[entity.Transform]
[entity.Behaviour]
graph = "move"

[behaviours.move.nodes]
tick = { op = "on_tick", then = "go" }
go = { op = "set", component = "Transform", field = "translation", value = { op = "vec3", x = { op = "mul", a = "tick.time", b = 2 }, y = 0, z = 0 } }
"#;

/// [`SCENE`] as a scene asset made in code, under its own path (a
/// registry hands out a path's first asset).
fn scene(path: &str) -> PlayScene {
    let cx = LoadContext::new(Registry::new());
    let compiled = SceneImporter::compile(SCENE.as_bytes(), &SceneParams::default()).unwrap();
    let (front, data) = SceneImporter::load(&compiled, &cx).unwrap();
    let scene = Registry::new().insert(&ContentPort::made_in_code(|_| {}), path, front, data.clone());
    PlayScene { scene, data: Arc::new(data) }
}

fn cube_x(ecs: &Ecs) -> Option<f32> {
    let world = ecs.world();
    let (cube, _) = world.storage::<Name>()?.iter().find(|(_, n)| n.as_str() == "cube")?;
    Some(world.get::<Transform>(cube)?.translation.x)
}

fn settings() -> SimSettings {
    SimSettings { fixed_dt: Some(0.5), paused: true, play: true, ..SimSettings::default() }
}

#[test]
fn plays_a_scene_a_step_at_a_time_and_stops() {
    let ecs = Ecs::new();
    let mut engine = Engine::new();
    let id = engine.add("play", play_workstream(&settings(), &ecs, SimParallel::default()).unwrap());
    let root = engine.root::<PlayRoot>(id).unwrap();
    let mail = engine.sender(engine.get(root.begin).unwrap().mail).unwrap();
    let played = engine.listen(engine.get(root.end).unwrap().played, Delivery::Queue(16)).unwrap();
    // Every step is asked for before it's taken (the play sleeps until then).
    let mut step = |message: PlayMail| -> PlayFrame {
        mail.send(message);
        engine.step_all();
        played.try_recv().expect("a step sends what it made")
    };

    // As in the game: the first step (time 0) places the scene, the second
    // (time 0.5) is its behaviours' first tick.
    mail.send(PlayMail::Start(scene("gen:play/1")));
    let first = step(PlayMail::Step(None));
    assert_eq!((first.time, first.stopped), (0.0, false));
    assert!(first.delta.changes::<WorldTransform>().is_some_and(|c| !c.is_empty()), "the scene's cube, for the renderer");
    assert_eq!(cube_x(&ecs), Some(0.0));
    let second = step(PlayMail::Step(Some(first.delta)));
    assert_eq!(second.time, 0.5);
    assert_eq!(cube_x(&ecs), Some(1.0), "its behaviour ran: 2 × 0.5");

    // Stopped: the scene is gone, and the step's delta says so.
    let stop = step(PlayMail::Stop);
    assert!(stop.stopped);
    assert!(!stop.delta.despawned().is_empty());
    assert_eq!(cube_x(&ecs), None);
    assert!(ecs.world().entities().next().is_none(), "nothing left of it");

    // Started again: from the start.
    mail.send(PlayMail::Start(scene("gen:play/2")));
    let again = step(PlayMail::Step(None));
    assert_eq!(again.time, 0.0);
    assert_eq!(cube_x(&ecs), Some(0.0));
    let _ = step(PlayMail::Step(Some(again.delta)));
    assert_eq!(cube_x(&ecs), Some(1.0));
}

/// The same scene in the game's sim and in Play, stepped alike, is the same
/// world step for step: the two workstreams are one step with different ends.
#[test]
fn play_steps_as_the_game_does() {
    let PlayScene { scene: game_scene, data } = scene("gen:play/game");
    let game = Ecs::new();
    game.world_mut().set_asset(game_scene.key(), SceneBackend::Loaded(data));
    let game_settings = SimSettings { deltas: 1000, paused: false, play: false, ..settings() };
    let mut sim = okami_sim::workstream_with_parallel(&game_settings, &game, SimParallel::default().with_scene(Some(game_scene))).unwrap();

    let play = Ecs::new();
    let mut engine = Engine::new();
    let id = engine.add("play", play_workstream(&settings(), &play, SimParallel::default()).unwrap());
    let root = engine.root::<PlayRoot>(id).unwrap();
    let mail = engine.sender(engine.get(root.begin).unwrap().mail).unwrap();
    let played = engine.listen(engine.get(root.end).unwrap().played, Delivery::Queue(16)).unwrap();
    mail.send(PlayMail::Start(scene("gen:play/played")));

    let mut delta = None;
    for n in 0..6 {
        sim.step();
        mail.send(PlayMail::Step(delta.take()));
        engine.step_all();
        delta = Some(played.try_recv().expect("a step sends what it made").delta);
        assert_eq!(cube_x(&play), cube_x(&game), "after step {n}");
    }
    assert_eq!(cube_x(&game), Some(2.0 * 2.5), "six steps: time 2.5");
}

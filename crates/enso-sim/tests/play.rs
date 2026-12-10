//! Play (the scene editor's ▶): the play workstream runs a scene it's given
//! with the sim's blocks, a step each time it's asked, and throws it away
//! when stopped.

use std::sync::Arc;

use enso_block::{Delivery, Engine};
use enso_ecs::{Ecs, Name, SceneImporter, SceneParams, WorldTransform};
use enso_sim::{
    SimParallel, SimSettings,
    play::{PlayFrame, PlayMail, PlayRoot, play_workstream},
};
use enso_visual::{
    Transform,
    enso_asset::{Registry, import::{Importer, LoadContext}},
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

fn scene() -> Arc<enso_ecs::DynamicDelta> {
    let cx = LoadContext::new(Registry::new());
    let compiled = SceneImporter::compile(SCENE.as_bytes(), &SceneParams::default()).unwrap();
    Arc::new(SceneImporter::load(&compiled, &cx).unwrap().1)
}

fn cube_x(ecs: &Ecs) -> Option<f32> {
    let world = ecs.world();
    let (cube, _) = world.storage::<Name>()?.iter().find(|(_, n)| n.as_str() == "cube")?;
    Some(world.get::<Transform>(cube)?.translation.x)
}

#[test]
fn plays_a_scene_a_step_at_a_time_and_stops() {
    let ecs = Ecs::new();
    let settings = SimSettings { fixed_dt: Some(0.5), paused: true, play: true, ..SimSettings::default() };
    let mut engine = Engine::new();
    let id = engine.add("play", play_workstream(&settings, &ecs, SimParallel::default()).unwrap());
    let root = engine.root::<PlayRoot>(id).unwrap();
    let mail = engine.sender(engine.get(root.begin).unwrap().mail).unwrap();
    let played = engine.listen(engine.get(root.end).unwrap().played, Delivery::Queue(16)).unwrap();
    // Every step is asked for before it's taken (the play sleeps until then).
    let mut step = |message: PlayMail| -> PlayFrame {
        mail.send(message);
        engine.step_all();
        played.try_recv().expect("a step sends what it made")
    };

    mail.send(PlayMail::Start(scene()));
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

    // Started again: from the start.
    mail.send(PlayMail::Start(scene()));
    let again = step(PlayMail::Step(None));
    assert_eq!(again.time, 0.0);
    assert_eq!(cube_x(&ecs), Some(0.0));
}

//! Behaviours run by the sim (docs/design/behaviours.md): `RunBehaviours`
//! sends `start` and `tick`, runs waves of signals until none is left, and
//! applies what they did at the end of the step.

use std::sync::Arc;

use okami_block::Workstream;
use okami_ecs::{Behaviour, Component, ComponentRegistry, Ecs, Entity, Name, SceneBackend, SceneImporter, SceneParams};
use okami_sim::{SimParallel, SimSettings};
use okami_visual::{
    Transform,
    okami_asset::{
        ContentPort, Registry,
        import::{Importer, LoadContext},
    },
};

/// A level a behaviour sets: a component other than a transform.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
struct Level {
    value: f32,
}
impl Component for Level {}

/// - `spinner` follows the scene's time (x = 2 × time), every tick.
/// - `button`, on start, says `press` (3) to `lamp`; `lamp` sets its level
///   to it, counts, and says `lit` to its children; `bulb` grows and says
///   `done` to its parent; `lamp` then plays `bob` (`button` rising).
///   Four waves, one step.
/// - `pinger` pings itself forever: cut off, the rest unharmed; its count
///   reads the start-of-step value every time (writes land at the end).
const SCENE: &str = r#"
[[entity]]
name = "spinner"
[entity.Transform]
[entity.Behaviour]
graph = "spin"

[[entity]]
name = "button"
[entity.Transform]
[entity.Behaviour]
graph = "button"

[[entity]]
name = "lamp"
[entity.Level]
value = 0
[entity.Behaviour]
graph = "lamp"

[[entity]]
name = "bulb"
parent = "lamp"
[entity.Transform]
[entity.Behaviour]
graph = "bulb"

[[entity]]
name = "pinger"
[entity.Behaviour]
graph = "ping"

[[animation]]
name = "bob"
autoplay = false

[[track]]
animation = "bob"
entity = "button"
field = "Transform"
keys = [{ time = 0, translation = [0, 0, 0], interpolation = "linear" }, { time = 10, translation = [0, 10, 0] }]

[behaviours.spin.nodes]
tick = { op = "on_tick", then = "move" }
move = { op = "set", component = "Transform", field = "translation", value = { op = "vec3", x = { op = "mul", a = "tick.time", b = 2 }, y = 0, z = 0 } }

[behaviours.button.nodes]
start = { op = "on_start", then = "press" }
press = { op = "send", signal = "press", to = { op = "entity", name = "lamp" }, value = 3 }

[behaviours.lamp.variables]
presses = 0
[behaviours.lamp.nodes]
pressed = { op = "on", signal = "press", then = ["level", "count", "tell"] }
level = { op = "set", component = "Level", field = "value", value = "pressed.value" }
count = { op = "set_var", var = "presses", value = { op = "add", a = "presses", b = 1 } }
tell = { op = "send", signal = "lit", to = "children" }
done = { op = "on", signal = "done", then = "bob" }
bob = { op = "play", animation = "bob" }

[behaviours.bulb.nodes]
lit = { op = "on", signal = "lit", then = ["grow", "done"] }
grow = { op = "set", component = "Transform", field = "scale", value = 2 }
done = { op = "send", signal = "done", to = "parent" }

[behaviours.ping.variables]
n = 0
[behaviours.ping.nodes]
start = { op = "on_start", then = "ping" }
again = { op = "on", signal = "ping", then = ["count", "ping"] }
count = { op = "set_var", var = "n", value = { op = "add", a = "n", b = 1 } }
ping = { op = "send", signal = "ping", to = "self" }
"#;

fn load(text: &str) -> Result<(okami_ecs::Scene, okami_ecs::DynamicDelta), String> {
    ComponentRegistry::global().write().unwrap().add::<Level>("Level").unwrap();
    let cx = LoadContext::new(Registry::new());
    let compiled = SceneImporter::compile(text.as_bytes(), &SceneParams::default()).map_err(|e| e.to_string())?;
    SceneImporter::load(&compiled, &cx).map_err(|e| e.to_string())
}

fn sim(ecs: &Ecs) -> Workstream {
    sim_of(ecs, SCENE)
}

fn sim_of(ecs: &Ecs, text: &str) -> Workstream {
    let (front, data) = load(text).unwrap();
    let registry = Registry::new();
    let scene = registry.insert(&ContentPort::made_in_code(|_| {}), "gen:behaviours", front, data.clone());
    ecs.world_mut().set_asset(scene.key(), SceneBackend::Loaded(Arc::new(data)));
    let settings = SimSettings { deltas: 1000, fixed_dt: Some(0.5), ..SimSettings::default() };
    okami_sim::workstream_with_parallel(&settings, ecs, SimParallel::default().with_scene(Some(scene))).unwrap()
}

fn named(ecs: &Ecs, name: &str) -> Entity {
    let world = ecs.world();
    world.storage::<Name>().unwrap().iter().find(|(_, n)| n.as_str() == name).map(|(e, _)| e).unwrap()
}

#[test]
fn signals_run_in_waves_and_land_at_the_end_of_the_step() {
    let ecs = Ecs::new();
    let mut ws = sim(&ecs);
    // Step 1 makes the instance; step 2 (time 0.5) its behaviours start.
    ws.step();
    ws.step();
    let (spinner, button, lamp, bulb, pinger) =
        (named(&ecs, "spinner"), named(&ecs, "button"), named(&ecs, "lamp"), named(&ecs, "bulb"), named(&ecs, "pinger"));
    {
        let world = ecs.world();
        assert_eq!(world.get::<Transform>(spinner).unwrap().translation.x, 1.0, "tick: 2 × 0.5");
        assert_eq!(world.get::<Level>(lamp), Some(&Level { value: 3.0 }), "press → lamp, wave 2");
        assert_eq!(world.get::<Transform>(bulb).unwrap().scale.x, 2.0, "lit → bulb, wave 3");
        assert_eq!(world.get::<Behaviour>(lamp).unwrap().variable(0, 0), okami_behaviour::Value::Number(1.0));
        // Pinged MAX_WAVES − 1 times, each reading n = 0 as the step began.
        assert_eq!(world.get::<Behaviour>(pinger).unwrap().variable(0, 0), okami_behaviour::Value::Number(1.0));
        assert_eq!(world.get::<Transform>(button).unwrap().translation.y, 0.0, "bob starts from 0");
    }
    // Step 3: spinner on; nothing pressed again (start is once); bob plays.
    ws.step();
    let world = ecs.world();
    assert_eq!(world.get::<Transform>(spinner).unwrap().translation.x, 2.0);
    assert_eq!(world.get::<Behaviour>(lamp).unwrap().variable(0, 0), okami_behaviour::Value::Number(1.0));
    assert_eq!(world.get::<Transform>(button).unwrap().translation.y, 0.5, "done → lamp plays bob, wave 4");
    assert_eq!(world.get::<Transform>(bulb).unwrap().scale.x, 2.0, "kept");
}

#[test]
fn mistakes_in_a_scenes_behaviours_fail_its_load() {
    let base = "[[entity]]\nname = \"a\"\n[entity.Behaviour]\ngraph = \"b\"\n";
    let err = |extra: &str| load(&format!("{base}{extra}")).unwrap_err();
    assert!(err("").contains("no behaviour is named `b`"), "{}", err(""));
    let e = err("[behaviours.b.nodes]\nt = { op = \"on_tick\", then = \"s\" }\ns = { op = \"send\", signal = \"x\", to = { op = \"entity\", name = \"zed\" } }");
    assert!(e.contains("no entity is named `zed`"), "{e}");
    let e = err("[behaviours.b.nodes]\nt = { op = \"on_tick\", then = \"p\" }\np = { op = \"play\", animation = \"dance\" }");
    assert!(e.contains("no animation is named `dance`"), "{e}");
    let e = err("[behaviours.b.nodes]\nt = { op = \"on_tick\", then = \"f\" }\nf = { op = \"fire\", machine = \"door\", trigger = \"open\" }");
    assert!(e.contains("no state machine is named `door`"), "{e}");
    let e = err("[behaviours.b.nodes]\nt = { op = \"on_tick\", then = \"s\" }\ns = { op = \"set\", component = \"Glow\", field = \"x\", value = 1 }");
    assert!(e.contains("no component type is registered as `Glow`"), "{e}");
    let e = err("[behaviours.b.nodes]\nt = { op = \"on_tick\", then = \"s\" }\ns = { op = \"sequence\", then = \"s\" }");
    assert!(e.contains("comes back"), "{e}");
    let e = load("[[entity]]\nname = \"a\"\n[entity.Behaviour]\ngraph = 3\n").unwrap_err();
    assert!(e.contains("has `graph`"), "{e}");
    // An entity's own starting values: the graph's variables, of their kind.
    let graph = "[behaviours.b.variables]\nn = 0\n[behaviours.b.nodes]\nt = { op = \"on_tick\" }\n";
    let with = |entity: &str| load(&format!("[[entity]]\nname = \"a\"\n[entity.Behaviour]\n{entity}\n{graph}"));
    assert!(with("graph = \"b\"\nn = 4").is_ok());
    assert!(with("run = [{ graph = \"b\", n = 2 }, { graph = \"b\" }]").is_ok());
    assert!(with("").is_ok(), "no behaviours yet");
    let e = with("graph = \"b\"\nm = 4").unwrap_err();
    assert!(e.contains("no variable `m`"), "{e}");
    let e = with("run = [{ graph = \"b\", n = true }]").unwrap_err();
    assert!(e.contains("`n` is a number"), "{e}");
    let e = with("run = [{ graph = \"zed\" }]").unwrap_err();
    assert!(e.contains("no behaviour is named `zed`"), "{e}");
    let e = with("run = [\"b\"]").unwrap_err();
    assert!(e.contains("{ graph"), "{e}");
}

/// One entity running the same graph twice, the first starting from its
/// own value of `by`: each counts with its own variables.
#[test]
fn an_entity_runs_several_behaviours_each_its_own_variables() {
    let text = r#"
[[entity]]
name = "counter"
[entity.Behaviour]
run = [{ graph = "count", by = 2 }, { graph = "count" }]

[behaviours.count.variables]
n = 0
by = 1
[behaviours.count.nodes]
tick = { op = "on_tick", then = "add" }
add = { op = "set_var", var = "n", value = { op = "add", a = "n", b = "by" } }
"#;
    let ecs = Ecs::new();
    let mut ws = sim_of(&ecs, text);
    // Step 1 makes the instance; steps 2 and 3 tick.
    ws.step();
    ws.step();
    ws.step();
    let counter = named(&ecs, "counter");
    let world = ecs.world();
    let b = world.get::<Behaviour>(counter).unwrap();
    assert_eq!(b.len(), 2);
    // Variables in name order: by, n.
    assert_eq!((b.variable(0, 0), b.variable(0, 1)), (okami_behaviour::Value::Number(2.0), okami_behaviour::Value::Number(4.0)));
    assert_eq!((b.variable(1, 0), b.variable(1, 1)), (okami_behaviour::Value::Number(1.0), okami_behaviour::Value::Number(2.0)));
}

/// Places two instances of [`DOOR`] on its first step: one at x = -1, one
/// at x = 1.
#[derive(okami_block::Ports, Default)]
struct TwoDoors {
    #[output]
    instantiate: okami_block::Out<okami_ecs::Instantiate>,
    #[output]
    transforms: okami_block::Out<okami_ecs::Store<Transform>>,
    #[state]
    scene: Option<okami_visual::okami_asset::Resource<okami_ecs::Scene>>,
}

impl okami_block::Block for TwoDoors {
    fn process(&mut self, io: &okami_block::Io) {
        let Some(scene) = self.scene.take() else { return };
        for x in [-1.0, 1.0] {
            let instance = io.write(self.instantiate).instantiate(&scene, None);
            io.write(self.transforms).set(instance, Transform::from_translation(glam::Vec3::new(x, 0.0, 0.0)));
        }
    }
}

/// A door that, on start, plays its `spin` if its instance is right of the
/// middle: both instances run the same behaviour, only one plays.
const DOOR: &str = r#"
[[entity]]
name = "door"
[entity.Transform]
[entity.Behaviour]
graph = "door"

[[animation]]
name = "spin"
autoplay = false

[[track]]
animation = "spin"
entity = "door"
field = "Transform"
keys = [{ time = 0, rotation_degrees = [0, 0, 0], interpolation = "linear" }, { time = 1, rotation_degrees = [0, 90, 0] }]

[behaviours.door.nodes]
start = { op = "on_start", then = "check" }
check = { op = "branch", if = { op = "gt", a = { op = "x", of = { op = "get", of = "parent", component = "Transform", field = "translation" } }, b = 0 }, then = "spin" }
spin  = { op = "play", animation = "spin" }
"#;

#[test]
fn instances_of_a_scene_play_their_own_animations() {
    let ecs = Ecs::new();
    let (front, data) = load(DOOR).unwrap();
    let registry = Registry::new();
    let scene = registry.insert(&ContentPort::made_in_code(|_| {}), "gen:door", front, data.clone());
    ecs.world_mut().set_asset(scene.key(), SceneBackend::Loaded(Arc::new(data)));
    let settings = SimSettings { deltas: 1000, fixed_dt: Some(0.5), ..SimSettings::default() };
    let parallel = SimParallel::default().with_game([okami_sim::GameBlock::new("two doors", TwoDoors { scene: Some(scene), ..TwoDoors::default() })]);
    let mut ws = okami_sim::workstream_with_parallel(&settings, &ecs, parallel).unwrap();
    // Step 1 places them; step 2 their behaviours start (right plays from
    // 0); step 3 it has turned half a second's worth.
    for _ in 0..3 {
        ws.step();
    }
    let world = ecs.world();
    let doors: Vec<Entity> = world.storage::<Name>().unwrap().iter().filter(|(_, n)| n.as_str() == "door").map(|(e, _)| e).collect();
    assert_eq!(doors.len(), 2);
    let side = |door: Entity| {
        let parent = world.get::<okami_ecs::Parent>(door).unwrap().get();
        world.get::<Transform>(parent).unwrap().translation.x
    };
    let turned = |door: Entity| world.get::<Transform>(door).unwrap().rotation.angle_between(glam::Quat::IDENTITY).to_degrees();
    for door in doors {
        if side(door) > 0.0 {
            assert!((turned(door) - 45.0).abs() < 0.1, "the right door spins: {}", turned(door));
        } else {
            assert!(turned(door) < 1e-3, "the left door doesn't: {}", turned(door));
        }
    }
}

//! Behaviours run by the sim (docs/design/behaviours.md): `RunBehaviours`
//! sends `start` and `tick`, runs waves of signals until none is left, and
//! applies what they did at the end of the step.

use std::sync::Arc;

use enso_block::Workstream;
use enso_ecs::{Behaviour, Component, ComponentRegistry, Ecs, Entity, Name, SceneBackend, SceneImporter, SceneParams};
use enso_sim::{SimParallel, SimSettings};
use enso_visual::{
    Transform,
    enso_asset::{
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

fn load(text: &str) -> Result<(enso_ecs::Scene, enso_ecs::DynamicDelta), String> {
    ComponentRegistry::global().write().unwrap().add::<Level>("Level").unwrap();
    let cx = LoadContext::new(Registry::new());
    let compiled = SceneImporter::compile(text.as_bytes(), &SceneParams::default()).map_err(|e| e.to_string())?;
    SceneImporter::load(&compiled, &cx).map_err(|e| e.to_string())
}

fn sim(ecs: &Ecs) -> Workstream {
    let (front, data) = load(SCENE).unwrap();
    let registry = Registry::new();
    let scene = registry.insert(&ContentPort::made_in_code(|_| {}), "gen:behaviours", front, data.clone());
    ecs.world_mut().set_asset(scene.key(), SceneBackend::Loaded(Arc::new(data)));
    let settings = SimSettings { deltas: 1000, fixed_dt: Some(0.5), ..SimSettings::default() };
    enso_sim::workstream_with_parallel(&settings, ecs, SimParallel::default().with_scene(Some(scene))).unwrap()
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
        assert_eq!(world.get::<Behaviour>(lamp).unwrap().variable(0), enso_behaviour::Value::Number(1.0));
        // Pinged MAX_WAVES − 1 times, each reading n = 0 as the step began.
        assert_eq!(world.get::<Behaviour>(pinger).unwrap().variable(0), enso_behaviour::Value::Number(1.0));
        assert_eq!(world.get::<Transform>(button).unwrap().translation.y, 0.0, "bob starts from 0");
    }
    // Step 3: spinner on; nothing pressed again (start is once); bob plays.
    ws.step();
    let world = ecs.world();
    assert_eq!(world.get::<Transform>(spinner).unwrap().translation.x, 2.0);
    assert_eq!(world.get::<Behaviour>(lamp).unwrap().variable(0), enso_behaviour::Value::Number(1.0));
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
}

//! A scene's state machine played by the sim (docs/design/state-machines.md):
//! its initial state's animation plays from the start; the game fires a
//! trigger (`TrackControl::fire`) and the values blend into the next state's.
//! A file of its own: the registries are global, one process per file.

use std::sync::Arc;

use enso_block::{Block, In, Io, Out, Ports, Workstream};
use enso_ecs::{Ecs, Name, SceneBackend, SceneImporter, SceneParams, TrackControl};
use enso_sim::{GameBlock, SIM_STEP, SimParallel, SimSettings, SimStep};
use enso_visual::{
    Transform,
    enso_asset::{
        ContentPort, Registry,
        import::{Importer, LoadContext},
    },
};

/// `ball` slides along x, 1 per second, while `moving`; `halt` blends it
/// over a second into `resting` (no animations: the file's x, 0).
const SCENE: &str = r#"
[[entity]]
name = "ball"
[entity.Transform]

[[animation]]
name = "slide"
length = 10

[[track]]
animation = "slide"
entity = "ball"
field = "Transform"
keys = [{ time = 0, translation = [0, 0, 0], interpolation = "linear" }, { time = 10, translation = [10, 0, 0] }]

[[machine]]
name = "ball"
initial = "moving"

[[state]]
machine = "ball"
name = "moving"
animations = ["slide"]

[[state]]
machine = "ball"
name = "resting"

[[transition]]
machine = "ball"
from = "moving"
to = "resting"
trigger = "halt"
duration = 1.0
"#;

/// Fires `halt` on its third step.
#[derive(Ports, Default)]
struct Halt {
    #[input(requests = SIM_STEP)]
    step: In<SimStep>,
    #[output]
    tracks: Out<TrackControl>,
    #[state]
    steps: u32,
}

impl Block for Halt {
    fn process(&mut self, io: &Io) {
        self.steps += 1;
        if self.steps == 3 {
            io.write(self.tracks).fire("ball", "halt");
        }
    }
}

fn sim(ecs: &Ecs) -> Workstream {
    let cx = LoadContext::new(Registry::new());
    let compiled = SceneImporter::compile(SCENE.as_bytes(), &SceneParams::default()).unwrap();
    let (front, data) = SceneImporter::load(&compiled, &cx).unwrap();
    let registry = Registry::new();
    let scene = registry.insert(&ContentPort::made_in_code(|_| {}), "gen:machine", front, data.clone());
    ecs.world_mut().set_asset(scene.key(), SceneBackend::Loaded(Arc::new(data)));
    let settings = SimSettings { deltas: 1000, fixed_dt: Some(0.5), ..SimSettings::default() };
    let parallel = SimParallel::default().with_scene(Some(scene)).with_game([GameBlock::new("halt", Halt::default())]);
    enso_sim::workstream_with_parallel(&settings, ecs, parallel).unwrap()
}

#[test]
fn the_initial_state_plays_and_a_fired_trigger_blends_into_the_next() {
    let ecs = Ecs::new();
    let mut ws = sim(&ecs);
    let x = |ecs: &Ecs| {
        let world = ecs.world();
        let ball = world.storage::<Name>().unwrap().iter().find(|(_, n)| n.as_str() == "ball").map(|(e, _)| e).unwrap();
        world.get::<Transform>(ball).unwrap().translation.x
    };
    let mut seen = Vec::new();
    for _ in 0..6 {
        ws.step();
        seen.push(x(&ecs));
    }
    // `moving` slides from the start (not autoplayed: the machine plays it).
    assert_eq!(&seen[..3], &[0.0, 0.5, 1.0], "{seen:?}");
    // Fired on step 3: over the next second, `slide` (still going) fades
    // out. Half a second in: half of its 1.5, half of the file's 0.
    assert_eq!(seen[3], 0.75, "half blended: {seen:?}");
    // Then `resting`: the file's value.
    assert_eq!(&seen[4..], &[0.0, 0.0], "{seen:?}");
}

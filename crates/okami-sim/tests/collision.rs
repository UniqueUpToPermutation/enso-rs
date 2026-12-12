//! Collision in a real sim: `CollisionTree` keeps the colliders' tree, a
//! game block requests it by tag (docs/agents/okami-sim.md, *Collision*).

use std::sync::{Arc, Mutex};

use okami_block::{Block, In, Io, Ports};
use okami_ecs::Ecs;
use okami_geometry::Ray;
use okami_sim::{BoxCollider, COLLIDERS, Colliders, GameBlock, SimParallel, SimSettings, collision::ALL_LAYERS};
use okami_visual::{Transform, glam::Vec3};

/// Per step: the ray's hit height, and whether the origin is solid.
type Seen = Arc<Mutex<Vec<(Option<f32>, bool)>>>;

/// What a game block saw each step: a ray straight down at x = 2, and
/// whether there's anything at the origin.
#[derive(Ports)]
struct Probe {
    #[input(requests = COLLIDERS)]
    colliders: In<Colliders>,
    seen: Seen,
}

impl Block for Probe {
    fn process(&mut self, io: &Io) {
        let colliders = io.read(self.colliders);
        let down = colliders.raycast(Ray::new(Vec3::new(2.0, 10.0, 0.0), Vec3::NEG_Y), 100.0, ALL_LAYERS);
        let seen = (down.map(|h| h.point.y), colliders.is_solid(Vec3::ZERO, ALL_LAYERS));
        self.seen.lock().unwrap().push(seen);
    }
}

#[test]
fn a_game_block_finds_the_colliders_a_step_after_they_move() {
    let ecs = Ecs::new();
    let block = {
        let mut world = ecs.world_mut();
        let block = world.spawn();
        world.insert(block, Transform::from_translation(Vec3::ZERO));
        world.insert(block, BoxCollider { size: Vec3::new(1.0, 2.0, 1.0), ..Default::default() });
        block
    };
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = Probe { colliders: In::default(), seen: seen.clone() };
    let settings = SimSettings { deltas: 1000, fixed_dt: Some(0.5), ..SimSettings::default() };
    let parallel = SimParallel::default().with_game([GameBlock::new("probe", probe)]);
    let mut ws = okami_sim::workstream_with_parallel(&settings, &ecs, parallel).unwrap();
    // Content's and the renderer's mail go unanswered here; the colliders don't.
    assert!(!ws.unresolved_tags().iter().any(|u| u.tag.contains("colliders")), "{:?}", ws.unresolved_tags());

    ws.step(); // the collider has no world transform yet: placed by its own space
    ws.step();
    ecs.world_mut().insert(block, Transform::from_translation(Vec3::new(2.0, 0.0, 0.0)));
    ws.step(); // the new transform reaches WorldTransform this step…
    ws.step(); // …and the tree the next
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen[1], (None, true), "at the origin");
    assert_eq!(seen[3], (Some(1.0), false), "moved under the ray: its top at y = 1");
}

//! A sun and three coloured lamps over ridged shapes (`projects/lights`,
//! materials.md §6, §8). The scene file holds everything, the lights
//! included: each lamp is one entity with a bulb (`MeshDraw`) and a
//! `Light`, and a place in the circle ([`Orbit`](crate::Orbit)).
//! [`Motion`] circles the lamps and turns what has a [`Spin`]; the
//! renderer takes each light from where its entity is.

use enso_block::{Block, In, Io, Out, Ports};
use enso_ecs::{Query, Store};
use enso_engine::ModuleError;
use enso_sim::{Game, SIM_STEP, SimStep};
use enso_visual::{
    Transform,
    glam::{Quat, Vec3},
};

use crate::Orbit;

/// How many lamps circle (the scene file's).
const LAMPS: u32 = 3;

/// Turns around its Y axis where it stands. In a scene file: `[entity.Spin]`.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spin {}

impl enso_ecs::Component for Spin {}

/// The game: its components, and [`Motion`].
pub fn game(game: &mut Game<'_>) -> Result<(), ModuleError> {
    crate::register_component::<Orbit>("Orbit")?;
    crate::register_component::<Spin>("Spin")?;
    game.add("motion", Motion::default());
    Ok(())
}

/// A game block of this example, in the sim's Parallel phase: it moves
/// things, by writing their components, from the scene's time
/// ([`SceneClock`](enso_sim::SceneClock)), so every run looks the same at
/// the same moment (the golden-image test relies on it).
///
/// Each step, at the scene's time: the lamps' places on their circle, and
/// the turn of what spins.
#[derive(Ports, Default)]
pub struct Motion {
    #[input(requests = SIM_STEP)]
    pub step: In<SimStep>,
    #[input]
    pub lamps: In<Query<(Orbit,)>>,
    #[input]
    pub spinning: In<Query<(Spin, Transform)>>,
    #[output]
    pub set_transforms: Out<Store<Transform>>,
}

impl Block for Motion {
    fn process(&mut self, io: &Io) {
        let t = io.read(self.step).time as f32;
        let mut set = io.write(self.set_transforms);
        for (entity, (orbit,)) in io.read(self.lamps).view().iter() {
            let angle = t * 0.8 + orbit.index as f32 * std::f32::consts::TAU / LAMPS as f32;
            let height = 1.3 + 0.3 * (t * 1.1 + orbit.index as f32 * 2.0).sin();
            set.set(entity, Transform::from_translation(Vec3::new(angle.cos() * 2.4, height, angle.sin() * 2.4)));
        }
        for (entity, (_, transform)) in io.read(self.spinning).view().iter() {
            set.set(entity, transform.with_rotation(Quat::from_rotation_y(t * 0.5 + 0.4)));
        }
    }
}

//! MSDF text under a violet sky (`projects/text`): a title, a subtitle
//! and a ring of note names. The scene file holds the texts (the note
//! names each with an [`Orbit`]); [`Ring`] turns the ring, lights each
//! note as a playhead passes, and moves the camera.

use enso_block::{Block, In, Io, Out, Ports};
use enso_ecs::{Query, Store};
use enso_engine::ModuleError;
use enso_sim::{Game, SIM_STEP, SimStep};
use enso_visual::{
    Camera, InstanceValues, Param, Transform,
    glam::{Quat, Vec3},
};

use crate::Orbit;

/// How many note names the ring has (the scene file's).
const NOTES: u32 = 12;

/// The game: [`Ring`].
pub fn game(game: &mut Game<'_>) -> Result<(), ModuleError> {
    crate::register_component::<Orbit>("Orbit")?;
    game.add("ring", Ring::default());
    Ok(())
}

/// A game block of this example, in the sim's Parallel phase: it moves
/// things, by writing their components, from the scene's time
/// ([`SceneClock`](enso_sim::SceneClock)), so every run looks the same at
/// the same moment (the golden-image test relies on it).
///
/// Each step, at the scene's time: the note names' places and glow
/// (`energy`, a per-instance parameter of the text materials), and the
/// camera's eye.
#[derive(Ports)]
pub struct Ring {
    #[input(requests = SIM_STEP)]
    pub step: In<SimStep>,
    #[input]
    pub notes: In<Query<(Orbit,)>>,
    #[input]
    pub cameras: In<Query<(Camera,)>>,
    #[output]
    pub set_transforms: Out<Store<Transform>>,
    #[output]
    pub set_values: Out<Store<InstanceValues>>,
    #[output]
    pub set_cameras: Out<Store<Camera>>,
    energy: Param<f32>,
}

impl Default for Ring {
    fn default() -> Self {
        Self {
            step: In::default(),
            notes: In::default(),
            cameras: In::default(),
            set_transforms: Out::default(),
            set_values: Out::default(),
            set_cameras: Out::default(),
            energy: Param::new("energy"),
        }
    }
}

impl Block for Ring {
    fn process(&mut self, io: &Io) {
        let t = io.read(self.step).time as f32;

        let mut set = io.write(self.set_cameras);
        for (entity, (camera,)) in io.read(self.cameras).view().iter() {
            set.set(entity, Camera { eye: Vec3::new((t * 0.15).sin() * 1.5, 1.0, 6.5), ..*camera });
        }

        let (mut transforms, mut values) = (io.write(self.set_transforms), io.write(self.set_values));
        for (entity, (orbit,)) in io.read(self.notes).view().iter() {
            let k = orbit.index as f32;
            let angle = k / NOTES as f32 * std::f32::consts::TAU + t * 0.2;
            let position = Vec3::new(angle.sin() * 3.2, -1.1, angle.cos() * 3.2);
            // A playhead sweeping the ring: each note glows as it passes.
            let playhead = (t * 2.0 - k * 0.5).cos().max(0.0).powi(6);
            transforms.set(entity, Transform::from_translation(position).with_rotation(Quat::from_rotation_y(angle)));
            values.set(entity, InstanceValues::new().with(self.energy, playhead));
        }
    }
}

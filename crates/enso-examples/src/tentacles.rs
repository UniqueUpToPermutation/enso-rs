//! Skinned tentacles swaying under a dusk sky (`projects/tentacles`). The
//! scene file places them (each with an [`Orbit`]: its phase); the mesh
//! and skeleton are files too (`tube`, `chain`). [`Sway`] poses their
//! joints and moves the camera.

use enso_block::{Block, In, Io, Out, Ports};
use enso_ecs::{Query, Store};
use enso_engine::ModuleError;
use enso_sim::{Game, SIM_STEP, SimStep};
use enso_visual::{
    Camera, Pose,
    glam::{Quat, Vec3},
    skinned_mesh::SkinnedDraw,
};

use crate::Orbit;

/// The game: [`Sway`].
pub fn game(game: &mut Game<'_>) -> Result<(), ModuleError> {
    crate::register_component::<Orbit>("Orbit")?;
    game.add("sway", Sway::default());
    Ok(())
}

/// A game block of this example, in the sim's Parallel phase: it moves
/// things, by writing their components, from the scene's time
/// ([`SceneClock`](enso_sim::SceneClock)), so every run looks the same at
/// the same moment (the golden-image test relies on it).
///
/// Each step, at the scene's time: every tentacle's pose (its rest pose,
/// each joint bent by a travelling wave) and the camera's eye.
#[derive(Ports, Default)]
pub struct Sway {
    #[input(requests = SIM_STEP)]
    pub step: In<SimStep>,
    #[input]
    pub tentacles: In<Query<(Orbit, SkinnedDraw)>>,
    #[input]
    pub cameras: In<Query<(Camera,)>>,
    #[output]
    pub set_poses: Out<Store<Pose>>,
    #[output]
    pub set_cameras: Out<Store<Camera>>,
}

impl Block for Sway {
    fn process(&mut self, io: &Io) {
        let t = io.read(self.step).time as f32;

        let mut set = io.write(self.set_cameras);
        for (entity, (camera,)) in io.read(self.cameras).view().iter() {
            let eye = Vec3::new((t * 0.1).sin() * 7.0, 3.5, (t * 0.1).cos() * 7.0);
            set.set(entity, Camera { eye, ..*camera });
        }

        let mut set = io.write(self.set_poses);
        for (entity, (orbit, draw)) in io.read(self.tentacles).view().iter() {
            // Its skeleton's rest pose, once loaded.
            let Some(skeleton) = draw.skeleton.get() else { continue };
            let phase = orbit.index as f32 * 1.3;
            let joints = skeleton.rest_pose.iter().enumerate().map(|(j, rest)| {
                let j = j as f32;
                let sway = 0.15 * (t * 1.6 - j * 0.55 + phase).sin();
                let nod = 0.09 * (t * 1.1 - j * 0.4 + phase * 0.7).sin();
                // Tapering: each joint a little smaller than its parent.
                let scale = if j == 0.0 { 1.0 } else { 0.94 };
                rest.with_rotation(Quat::from_rotation_z(sway) * Quat::from_rotation_x(nod)).with_uniform_scale(scale)
            });
            set.set(entity, Pose::new(joints.collect()));
        }
    }
}

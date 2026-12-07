//! A procedural sky, its sun circling, over a ring of cubes
//! (`projects/sky`). The scene file holds the sky, the camera and the
//! cubes (each with an [`Orbit`]); [`Motion`] moves the camera and the
//! sun, and spins the cubes.

use enso_block::{Block, In, Io, Out, Ports};
use enso_ecs::{Query, Store};
use enso_engine::ModuleError;
use enso_sim::{Game, SIM_STEP, SimStep};
use enso_visual::{
    Camera, MaterialValues, Param, Transform,
    enso_asset::{Material, Resource},
    glam::{Quat, Vec3},
};

use crate::Orbit;

/// How many cubes the ring has (the scene file's).
const CUBES: u32 = 8;

/// The game: [`Motion`].
pub fn game(game: &mut Game<'_>) -> Result<(), ModuleError> {
    crate::register_component::<Orbit>("Orbit")?;
    let sky = crate::load::<Material>(game, "scenes/main.scene.toml#sky.material")?;
    game.add("motion", Motion::new(sky));
    Ok(())
}

/// A game block of this example, in the sim's Parallel phase: it moves
/// things, by writing their components, from the scene's time
/// ([`SceneClock`](enso_sim::SceneClock)), so every run looks the same at
/// the same moment (the golden-image test relies on it).
///
/// Each step, at the scene's time: the camera's eye, the sun's direction
/// (a sky material parameter), the cubes' turn.
#[derive(Ports)]
pub struct Motion {
    #[input(requests = SIM_STEP)]
    pub step: In<SimStep>,
    #[input]
    pub cubes: In<Query<(Orbit,)>>,
    #[input]
    pub cameras: In<Query<(Camera,)>>,
    #[input]
    pub values: In<Query<(MaterialValues,)>>,
    #[output]
    pub set_transforms: Out<Store<Transform>>,
    #[output]
    pub set_cameras: Out<Store<Camera>>,
    #[output]
    pub set_values: Out<Store<MaterialValues>>,
    sky: Resource<Material>,
    sun_dir: Param<Vec3>,
}

impl Motion {
    pub fn new(sky: Resource<Material>) -> Self {
        Self {
            step: In::default(),
            cubes: In::default(),
            cameras: In::default(),
            values: In::default(),
            set_transforms: Out::default(),
            set_cameras: Out::default(),
            set_values: Out::default(),
            sky,
            sun_dir: Param::new("sun_dir"),
        }
    }
}

impl Block for Motion {
    fn process(&mut self, io: &Io) {
        let t = io.read(self.step).time as f32;

        let mut set = io.write(self.set_cameras);
        for (entity, (camera,)) in io.read(self.cameras).view().iter() {
            let eye = Vec3::new((t * 0.2).sin() * 6.0, 1.5, (t * 0.2).cos() * 6.0);
            set.set(entity, Camera { eye, ..*camera });
        }

        // The sun circles low over the horizon.
        let azimuth = -1.4 + t * 0.15;
        let sun = Vec3::new(azimuth.cos(), 0.25, azimuth.sin()).normalize();
        let mut set = io.write(self.set_values);
        for (entity, (values,)) in io.read(self.values).view().iter() {
            let mut values = values.clone();
            values.set(&self.sky, self.sun_dir, sun);
            set.set(entity, values);
        }

        let mut set = io.write(self.set_transforms);
        for (entity, (orbit,)) in io.read(self.cubes).view().iter() {
            let f = orbit.index as f32 / CUBES as f32;
            let angle = f * std::f32::consts::TAU;
            let position = Vec3::new(angle.cos() * 3.0, 0.4, angle.sin() * 3.0);
            set.set(
                entity,
                Transform::from_translation(position).with_rotation(Quat::from_rotation_y(t * 0.5 + f * 2.0)),
            );
        }
    }
}

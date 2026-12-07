//! A ring of textured cubes around a breathing sphere
//! (`projects/static_mesh`). The scene file places the cubes (each with
//! an [`Orbit`](crate::Orbit)) and the sphere; [`Motion`] turns the ring and the camera,
//! and sets the sphere's material parameters.

use enso_block::{Block, In, Io, Out, Ports};
use enso_ecs::{Query, Store};
use enso_engine::ModuleError;
use enso_sim::{Game, SIM_STEP, SimStep};

use crate::Orbit;
use enso_visual::{
    Camera, MaterialValues, Param, Transform,
    enso_asset::{Material, Resource},
    glam::{EulerRot, Quat, Vec3},
};

/// How many cubes the ring has (the scene file's).
const CUBES: u32 = 12;

/// The game: its component, and [`Motion`].
pub fn game(game: &mut Game<'_>) -> Result<(), ModuleError> {
    crate::register_component::<Orbit>("Orbit")?;
    let blob = crate::load::<Material>(game, "scenes/main.scene.toml#blob.material")?;
    game.add("motion", Motion::new(blob));
    Ok(())
}

/// A game block of this example, in the sim's Parallel phase: it moves
/// things, by writing their components, from the scene's time
/// ([`SceneClock`](enso_sim::SceneClock)), so every run looks the same at
/// the same moment (the golden-image test relies on it).
///
/// Each step, at the scene's time: the cubes' transforms, the camera, and
/// the sphere material's glow colour and wobble.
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
    blob: Resource<Material>,
    /// Parameters of blob.material (scenes/main.scene.toml).
    glow_color: Param<Vec3>,
    wobble: Param<f32>,
}

impl Motion {
    pub fn new(blob: Resource<Material>) -> Self {
        Self {
            step: In::default(),
            cubes: In::default(),
            cameras: In::default(),
            values: In::default(),
            set_transforms: Out::default(),
            set_cameras: Out::default(),
            set_values: Out::default(),
            blob,
            glow_color: Param::new("glow_color"),
            wobble: Param::new("wobble"),
        }
    }
}

impl Block for Motion {
    fn process(&mut self, io: &Io) {
        let t = io.read(self.step).time as f32;

        let mut set = io.write(self.set_cameras);
        for (entity, (camera,)) in io.read(self.cameras).view().iter() {
            let eye = Vec3::new((t * 0.2).sin() * 7.0, 3.0, (t * 0.2).cos() * 7.0);
            set.set(entity, Camera { eye, ..*camera });
        }

        let mut set = io.write(self.set_transforms);
        for (entity, (orbit,)) in io.read(self.cubes).view().iter() {
            let f = orbit.index as f32 / CUBES as f32;
            let angle = f * std::f32::consts::TAU + t * 0.8;
            let position = Vec3::new(angle.cos() * 3.0, (t * 2.0 + f * 6.0).sin() * 0.4, angle.sin() * 3.0);
            let rotation = Quat::from_euler(EulerRot::YXZ, t * 1.5 + f * 3.0, t, 0.0);
            set.set(entity, Transform::from_translation(position).with_rotation(rotation));
        }

        // Material knobs, by name: where MIDI CCs will plug in later.
        let mut set = io.write(self.set_values);
        for (entity, (values,)) in io.read(self.values).view().iter() {
            let mut values = values.clone();
            values.set(&self.blob, self.glow_color, crate::hue(t * 0.05).truncate());
            values.set(&self.blob, self.wobble, 0.08 + 0.06 * (t * 0.5).sin());
            set.set(entity, values);
        }
    }
}

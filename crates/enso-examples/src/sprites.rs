//! Sprites: trees standing in a ring, glowing orbs, a spinning decal
//! (`projects/sprites`). The scene file holds them all (the orbs each
//! with an [`Orbit`], the decal named `ring`); [`Float`] spins the decal,
//! moves and pulses the orbs, and moves the camera.

use enso_block::{Block, In, Io, Out, Ports};
use enso_ecs::{Name, Query, Store};
use enso_engine::ModuleError;
use enso_sim::{Game, SIM_STEP, SimStep};
use enso_visual::{
    Camera, Transform,
    glam::{Vec2, Vec3},
    sprite::SpriteDraw,
};

use crate::Orbit;

/// How many orbs there are (the scene file's).
const ORBS: u32 = 14;

/// The game: [`Float`].
pub fn game(game: &mut Game<'_>) -> Result<(), ModuleError> {
    crate::register_component::<Orbit>("Orbit")?;
    game.add("float", Float::default());
    Ok(())
}

/// A game block of this example, in the sim's Parallel phase: it moves
/// things, by writing their components, from the scene's time
/// ([`SceneClock`](enso_sim::SceneClock)), so every run looks the same at
/// the same moment (the golden-image test relies on it).
///
/// Each step, at the scene's time: the decal's spin, the orbs' places and
/// sizes, and the camera's eye.
#[derive(Ports, Default)]
pub struct Float {
    #[input(requests = SIM_STEP)]
    pub step: In<SimStep>,
    #[input]
    pub orbs: In<Query<(Orbit, SpriteDraw)>>,
    #[input]
    pub named: In<Query<(Name, SpriteDraw)>>,
    #[input]
    pub cameras: In<Query<(Camera,)>>,
    #[output]
    pub set_sprites: Out<Store<SpriteDraw>>,
    #[output]
    pub set_transforms: Out<Store<Transform>>,
    #[output]
    pub set_cameras: Out<Store<Camera>>,
}

impl Block for Float {
    fn process(&mut self, io: &Io) {
        let t = io.read(self.step).time as f32;

        let mut set = io.write(self.set_cameras);
        for (entity, (camera,)) in io.read(self.cameras).view().iter() {
            set.set(entity, Camera { eye: Vec3::new((t * 0.25).sin() * 6.5, 4.5, (t * 0.25).cos() * 6.5), ..*camera });
        }

        let mut sprites = io.write(self.set_sprites);
        for (entity, (name, sprite)) in io.read(self.named).view().iter() {
            if name.as_str() == "ring" {
                sprites.set(entity, SpriteDraw { spin: t * 0.3, ..sprite.clone() });
            }
        }

        let mut transforms = io.write(self.set_transforms);
        for (entity, (orbit, sprite)) in io.read(self.orbs).view().iter() {
            let i = orbit.index;
            let f = i as f32 / ORBS as f32;
            let angle = f * std::f32::consts::TAU + t * 0.4;
            let radius = 1.0 + 1.2 * ((i * 3 % 4) as f32 / 3.0);
            let position = Vec3::new(angle.cos() * radius, 1.2 + (t * 1.5 + f * 9.0).sin() * 0.5, angle.sin() * radius);
            let size = Vec2::splat(0.45 + 0.15 * (t * 3.0 + f * 5.0).sin());
            sprites.set(entity, SpriteDraw { size, ..sprite.clone() });
            transforms.set(entity, Transform::from_translation(position));
        }
    }
}

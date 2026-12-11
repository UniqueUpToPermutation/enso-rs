//! The field the `culling` and `cull_camera` examples look at: 24 × 24
//! pillars on a floor, 100 units across, every fourth turning; above some,
//! sprites (fixed ones spinning, upright and camera-facing billboards) and
//! their numbers as text. (A folder of its own, so Cargo doesn't take it
//! for an example: an example's file brings it in with `mod field;`.)

use okami_ecs::Entity;
use okami_visual::{
    TextString, Transform,
    glam::{Quat, Vec2, Vec3, Vec4},
    sprite::{Billboard, SpriteDraw},
    static_mesh::{MeshData, MeshDraw},
    text::{TextAlign, TextDraw},
};

use crate::common::{Setup, Sim, checkerboard, hue};

/// Pillars on each side of the field.
pub const SIDE: usize = 24;
/// Between two pillars' centres.
pub const SPACING: f32 = 4.0;

const FONT: &[u8] = include_bytes!("../fonts/NotoSans-Regular.ttf");

// Some fields are read by one example's tests only.
#[allow(dead_code)]
pub struct Field {
    pub floor: Entity,
    pub pillars: Vec<Entity>,
    /// Where each pillar stands (its centre).
    pub places: Vec<Vec3>,
    /// The pillars that turn.
    pub turning: Vec<Entity>,
    /// The sprites above pillars, and the numbers.
    pub sprites: Vec<Entity>,
    pub labels: Vec<Entity>,
}

impl Field {
    /// Spawn the field: its meshes, materials and font made in `setup`.
    pub fn new(setup: &mut Setup<'_>) -> Self {
        let floor_mesh = setup.mesh("floor", MeshData::quad(SIDE as f32 * SPACING + 8.0));
        let cube_mesh = setup.mesh("cube", MeshData::cube(1.0));
        let flat = setup.graph_material("flat", "lights", |m| m.with_param("bumps", 0.0f32));
        let sheet = setup.texture("sheet", 64, 64, checkerboard(64, 4));
        let card = setup.graph_material("card", "sprite", move |m| m.with_texture_named("image", sheet.clone()));
        let atlas = okami_content::font::build_atlas(FONT, &Default::default()).unwrap();
        let font = setup.font("Noto Sans", atlas);
        let plain = setup.graph_material("plain", "text_glow", |m| m);

        let sim = &mut setup.sim;
        let half = (SIDE as f32 - 1.0) * SPACING / 2.0;
        let floor = sim.spawn();
        sim.set(floor, MeshDraw::new(floor_mesh, flat.clone()).with_color(Vec4::new(0.8, 0.78, 0.72, 1.0)));
        sim.set(floor, Transform::from_rotation(Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2)));

        let mut field = Self {
            floor,
            pillars: Vec::new(),
            places: Vec::new(),
            turning: Vec::new(),
            sprites: Vec::new(),
            labels: Vec::new(),
        };
        for i in 0..SIDE * SIDE {
            let (x, z) = ((i % SIDE) as f32 * SPACING - half, (i / SIDE) as f32 * SPACING - half);
            let height = 1.0 + ((i * 7) % 5) as f32 * 0.6;
            let at = Vec3::new(x, height / 2.0, z);
            let pillar = sim.spawn();
            let color = hue(i as f32 / (SIDE * SIDE) as f32) * 0.6 + Vec4::splat(0.3);
            sim.set(pillar, MeshDraw::new(cube_mesh.clone(), flat.clone()).with_color(color.with_w(1.0)));
            sim.set(pillar, Transform::from_translation(at).with_scale(Vec3::new(0.8, height, 0.8)));
            field.pillars.push(pillar);
            field.places.push(at);
            if i % 4 == 0 {
                field.turning.push(pillar);
            }
            let above = Vec3::new(x, height + 0.9, z);
            if i % 6 == 2 {
                // A sprite: fixed (spinning, turned by the pillar's number),
                // upright or facing the camera, in turn.
                let billboard = [Billboard::Fixed, Billboard::Upright, Billboard::Camera][(i / 6) % 3];
                let sprite = sim.spawn();
                let size = Vec2::new(1.6, 1.0);
                sim.set(sprite, SpriteDraw::new(card.clone()).with_billboard(billboard).with_size(size).with_color(color.with_w(1.0)));
                sim.set(sprite, Transform::from_translation(above).with_rotation(Quat::from_rotation_y(i as f32)));
                field.sprites.push(sprite);
            } else if i % 6 == 4 {
                // Its number, turned by it.
                let label = sim.spawn();
                sim.set(label, TextDraw::new(font.clone(), plain.clone()).with_size(0.8).with_align(TextAlign::Center));
                sim.set(label, TextString::new(i.to_string()));
                sim.set(label, Transform::from_translation(above).with_rotation(Quat::from_rotation_y(i as f32 * 0.5)));
                field.labels.push(label);
            }
        }
        field
    }

    /// Turn the turning pillars and spin the fixed sprites (every third).
    pub fn animate(&self, time: f64, sim: &mut Sim<'_>) {
        for (i, &pillar) in self.turning.iter().enumerate() {
            let angle = time as f32 * 0.8 + i as f32 * 0.3;
            sim.get_mut::<Transform>(pillar).rotation = Quat::from_rotation_y(angle);
        }
        for &sprite in self.sprites.iter().step_by(3) {
            sim.get_mut::<SpriteDraw>(sprite).spin = time as f32 * 1.5;
        }
    }
}

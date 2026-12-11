//! Sprites on their own (`SpritePrep`, drawn by `ColorPass`), seen from slightly above:
//!
//! * **Fixed**: a ring decal lying flat, spinning (`spin`), and an upright
//!   card showing one frame of a sprite sheet (`uv_rect`);
//! * **Upright**: trees anchored at their base, standing straight;
//! * **Camera**: glowing orbs facing the screen (additive).
//!
//! Run with:   cargo run -p okami-visual --example sprite_pass
//!
//! `examples/materials.gen.toml`\'s `sprite` reloads when saved.

mod common;

use common::{Example, Setup, Sim, checkerboard, hue, ring_pixels, soft_dot_pixels, tree_pixels};
use okami_ecs::Entity;
use okami_visual::{
    BlendMode, Camera, Passes, Transform,
    okami_asset::{Material, Resource},
    glam::{Quat, Vec2, Vec3, Vec4},
    sprite::{Billboard, SpriteDraw},
};

fn main() {
    common::run::<SpritePassExample>();
}

struct SpritePassExample {
    decal: Resource<Material>,
    ring: Entity,
    orbs: Vec<Entity>,
}

impl Example for SpritePassExample {
    const TITLE: &'static str = "sprite pass";
    const PASSES: Passes = Passes { sprites: true, ..Passes::NONE };

    fn init(setup: &mut Setup<'_>) -> Self {
        let mut texture = |name: &str, (w, h, pixels): (u32, u32, Vec<u8>)| setup.texture(name, w, h, pixels);
        let tree_texture = texture("tree", tree_pixels(64, 128));
        let dot_texture = texture("soft dot", soft_dot_pixels(64));
        let ring_texture = texture("ring", ring_pixels(256));
        let sheet_texture = setup.texture("sheet", 64, 64, checkerboard(64, 8));

        // One graph (one shader), four materials: each its image, values
        // and blend.
        let file = "sprite";
        let tree = setup.graph_material("tree", file, move |m| {
            m.with_texture_named("image", tree_texture.clone()).with_param("cutoff", 0.5f32)
        });
        let card = setup.graph_material("card", file, move |m| m.with_texture_named("image", sheet_texture.clone()));
        let orb = setup.graph_material("orb", file, move |m| {
            m.with_blend(BlendMode::Additive).with_texture_named("image", dot_texture.clone()).with_param("emissive", 0.5f32)
        });
        let decal = setup.graph_material("decal", file, move |m| {
            m.with_blend(BlendMode::Alpha).with_texture_named("image", ring_texture.clone())
        });

        let sim = &mut setup.sim;
        sim.globals().clear_color = Vec4::new(0.02, 0.03, 0.06, 1.0);
        sim.set_camera(Camera {
            eye: Vec3::new(0.0, 3.5, 6.0),
            target: Vec3::new(0.0, 0.5, 0.0),
            ..Default::default()
        });

        // Fixed: the ring lies flat (the quad's XY plane turned onto XZ).
        let ring = sim.spawn();
        sim.set(ring, Transform::from_rotation(Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2)));
        // Fixed: a card standing at the back, showing the sheet's top-left
        // quarter (4x4 of the 8x8 checks), tinted.
        let card_entity = sim.spawn();
        sim.set(
            card_entity,
            SpriteDraw::new(card).with_size(Vec2::splat(1.2)).with_uv_rect([0.0, 0.0, 0.5, 0.5]).with_color(Vec4::new(1.0, 0.6, 0.3, 1.0)),
        );
        sim.set(card_entity, Transform::from_translation(Vec3::new(0.0, 1.0, -2.5)));
        // Upright: trees on either side.
        for (i, x) in [-2.4f32, -1.6, 1.6, 2.4].into_iter().enumerate() {
            let entity = sim.spawn();
            let height = 1.4 + 0.3 * i as f32;
            sim.set(
                entity,
                SpriteDraw::new(tree.clone())
                    .with_billboard(Billboard::Upright)
                    .with_anchor(Vec2::new(0.5, 0.0))
                    .with_size(Vec2::new(height * 0.5, height)),
            );
            sim.set(entity, Transform::from_translation(Vec3::new(x, 0.0, -0.5 - 0.4 * i as f32)));
        }
        // Camera: orbs, set every frame.
        let orbs = (0..6)
            .map(|i| {
                let entity = sim.spawn();
                sim.set(
                    entity,
                    SpriteDraw::new(orb.clone()).with_billboard(Billboard::Camera).with_size(Vec2::splat(0.5)).with_color(hue(i as f32 / 6.0)),
                );
                entity
            })
            .collect();
        Self { decal, ring, orbs }
    }

    fn simulate(&mut self, time: f64, sim: &mut Sim<'_>) {
        let t = time as f32;
        sim.set(
            self.ring,
            SpriteDraw::new(self.decal.clone()).with_size(Vec2::splat(4.5)).with_spin(t * 0.4).with_color(Vec4::new(0.4, 0.8, 1.0, 0.8)),
        );
        for (i, &orb) in self.orbs.iter().enumerate() {
            let f = i as f32 / self.orbs.len() as f32;
            let angle = f * std::f32::consts::TAU + t * 0.6;
            sim.set(orb, Transform::from_translation(Vec3::new(angle.cos() * 1.3, 1.0 + 0.3 * (t * 2.0 + f * 6.0).sin(), angle.sin() * 1.3)));
        }
    }
}

/// `cargo test` renders this example headless and compares it with
/// `examples/golden/sprite_pass.png` (see `common::assert_golden`).
#[cfg(test)]
mod tests {
    #[test]
    fn matches_golden_image() {
        crate::common::assert_golden::<crate::SpritePassExample>();
    }
}

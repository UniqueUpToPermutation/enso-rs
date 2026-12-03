//! A ring of textured cubes around a breathing sphere.
//!
//! Run with:   cargo run -p enso-visual --example static_mesh
//!
//! Shaders in `examples/shaders/` reload when saved.

mod common;

use common::{Example, Setup, Sim, checkerboard, hue};
use enso_ecs::Entity;
use enso_visual::{
    Camera, Param, Transform,
    enso_asset::{Material, Resource},
    glam::{EulerRot, Quat, Vec3, Vec4},
    static_mesh::{MeshData, MeshDraw},
};

fn main() {
    common::run::<StaticMesh>();
}

struct StaticMesh {
    /// The ring's cubes (entities of the scene).
    cubes: Vec<Entity>,
    blob_material: Resource<Material>,
    /// `struct Material` fields of wobble.wgsl.
    glow_color: Param<Vec3>,
    wobble: Param<f32>,
}

const CUBE_COUNT: u64 = 12;

impl Example for StaticMesh {
    const TITLE: &'static str = "static mesh";

    /// Make all assets once, up front, and the scene's objects.
    fn init(setup: &mut Setup<'_>) -> Self {
        let lit = setup.shader("lit.wgsl");
        let wobble = setup.shader("wobble.wgsl");
        let checker = setup.texture("checker", 64, 64, checkerboard(64, 8));

        let blob_material = setup.material("blob", Material::new(wobble));
        let cube = setup.mesh("cube", MeshData::cube(0.8));
        let sphere = setup.mesh("sphere", MeshData::uv_sphere(1.2, 64, 32));
        let cube_material = setup.material("cube", Material::new(lit).with_texture(checker));

        // The scene. The cubes' colours never change; they move (see
        // `simulate`). The sphere stays at the origin (no transform).
        let sim = &mut setup.sim;
        sim.globals().clear_color = Vec4::new(0.01, 0.01, 0.02, 1.0);
        let cubes = (0..CUBE_COUNT)
            .map(|i| {
                let f = i as f32 / CUBE_COUNT as f32;
                let cube_entity = sim.spawn();
                sim.set(cube_entity, MeshDraw::new(cube.clone(), cube_material.clone()).with_color(hue(f)));
                cube_entity
            })
            .collect();
        let blob = sim.spawn();
        sim.set(blob, MeshDraw::new(sphere, blob_material.clone()));
        Self {
            cubes,
            blob_material,
            // By name: a field wobble.wgsl lacks (or of another type) is ignored.
            glow_color: Param::new("glow_color"),
            wobble: Param::new("wobble"),
        }
    }

    /// One simulation tick: the scene at time `t`.
    fn simulate(&mut self, time: f64, sim: &mut Sim<'_>) {
        let t = time as f32;
        sim.globals().camera = Camera {
            eye: Vec3::new((t * 0.2).sin() * 7.0, 3.0, (t * 0.2).cos() * 7.0),
            ..Default::default()
        };

        for (i, &cube) in self.cubes.iter().enumerate() {
            let f = i as f32 / CUBE_COUNT as f32;
            let angle = f * std::f32::consts::TAU + t * 0.8;
            let transform = Transform::from_translation(Vec3::new(
                angle.cos() * 3.0,
                (t * 2.0 + f * 6.0).sin() * 0.4,
                angle.sin() * 3.0,
            ))
            .with_rotation(Quat::from_euler(EulerRot::YXZ, t * 1.5 + f * 3.0, t, 0.0));

            sim.set(cube, transform);
        }

        // Material knobs, by name: where MIDI CCs will plug in later. They
        // keep their values until set again.
        let materials = sim.materials();
        materials.set(&self.blob_material, self.glow_color, hue(t * 0.05).truncate());
        materials.set(&self.blob_material, self.wobble, 0.08 + 0.06 * (t * 0.5).sin());
    }
}

/// `cargo test` renders this example headless and compares it with
/// `examples/golden/static_mesh.png` (see `common::assert_golden`).
#[cfg(test)]
mod tests {
    #[test]
    fn matches_golden_image() {
        crate::common::assert_golden::<crate::StaticMesh>();
    }
}

//! A ring of textured cubes around a breathing sphere.
//!
//! Run with:   cargo run -p enso-visual --example static_mesh
//!
//! Shaders in `examples/shaders/` reload when saved.

mod common;

use common::{Example, Setup, Sim, checkerboard, hue};
use enso_ecs::Entity;
use enso_visual::{
    BlendMode, Camera, MaterialDesc, MaterialId, Param, Renderer, TextureDesc, Transform,
    glam::{EulerRot, Quat, Vec3, Vec4},
    static_mesh::{MeshData, MeshDraw},
};

fn main() {
    common::run::<StaticMesh>();
}

struct StaticMesh {
    /// The ring's cubes (entities of the scene).
    cubes: Vec<Entity>,
    blob_material: MaterialId,
    /// `struct Material` fields of wobble.wgsl.
    glow_color: Param<Vec3>,
    wobble: Param<f32>,
}

const CUBE_COUNT: u64 = 12;

impl Example for StaticMesh {
    const TITLE: &'static str = "static mesh";

    /// Create all GPU resources once, up front, and the scene's objects.
    fn init(setup: &mut Setup<'_>) -> Self {
        let lit = setup.mesh_shader("lit.wgsl", BlendMode::Opaque);
        let wobble = setup.mesh_shader("wobble.wgsl", BlendMode::Opaque);

        let renderer = &mut *setup.renderer;
        let pixels = checkerboard(64, 8);
        let checker = renderer
            .create_texture(&TextureDesc::rgba8(64, 64, Some(&pixels)).with_label("checker"))
            .unwrap();

        let blob_material = renderer.create_material(&MaterialDesc::new(wobble)).unwrap();
        let cube = renderer.create_mesh(&MeshData::cube(0.8));
        let sphere = renderer.create_mesh(&MeshData::uv_sphere(1.2, 64, 32));
        let cube_material = renderer.create_material(&MaterialDesc::new(lit).with_textures(&[checker])).unwrap();

        // The scene. The cubes' colours never change; they move (see
        // `simulate`). The sphere stays at the origin (no transform).
        let sim = &mut setup.sim;
        sim.globals().clear_color = Vec4::new(0.01, 0.01, 0.02, 1.0);
        let cubes = (0..CUBE_COUNT)
            .map(|i| {
                let f = i as f32 / CUBE_COUNT as f32;
                let cube_entity = sim.spawn();
                sim.set(cube_entity, MeshDraw::new(cube, cube_material).with_color(hue(f)));
                cube_entity
            })
            .collect();
        let blob = sim.spawn();
        sim.set(blob, MeshDraw::new(sphere, blob_material));
        Self {
            cubes,
            blob_material,
            // Checked: these fail here if wobble.wgsl lacks the field or it has another type.
            glow_color: renderer.material_param(blob_material, "glow_color").unwrap(),
            wobble: renderer.material_param(blob_material, "wobble").unwrap(),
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
        materials.set(self.blob_material, self.glow_color, hue(t * 0.05).truncate());
        materials.set(self.blob_material, self.wobble, 0.08 + 0.06 * (t * 0.5).sin());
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

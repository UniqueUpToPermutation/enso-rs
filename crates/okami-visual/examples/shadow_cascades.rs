//! Cascaded shadows: a row of pillars running 50 units away from a low
//! camera, a low sun casting their shadows across a long floor. Shadows
//! reach 60 units from the camera, in 4 cascades (the render settings,
//! `SHADOWS`: a project's `[modules.render.shadows]`): a shadow map per
//! slice of the view, the near ones small (sharp shadows at your feet), the
//! far ones large. The tests draw it with 4 cascades and with 1 (one map
//! over the whole distance: the near shadows blurred and blocky), to
//! compare: `examples/golden/shadow_cascades.png` and
//! `shadow_cascades.one.png`.
//!
//! `CascadesExample<N>` is the example with `N` cascades: a const generic,
//! so each test names its own version (see `tonemap_pass.rs`).
//!
//! Run with:   cargo run -p okami-visual --example shadow_cascades

mod common;

use common::{Example, Setup, Sim};
use okami_visual::{
    Camera, Light, Passes, ShadowSettings, Transform,
    glam::{Quat, Vec3, Vec4},
    static_mesh::{MeshData, MeshDraw},
};

fn main() {
    common::run::<CascadesExample>();
}

struct CascadesExample<const N: u32 = 4>;

impl<const N: u32> Example for CascadesExample<N> {
    const TITLE: &'static str = "shadow cascades";
    const PASSES: Passes = Passes { meshes: true, ..Passes::NONE };
    // One cascade keeps the old default map size, 2048 (owner's pick):
    // at 1024, stretched over the whole distance, the shadows near the
    // camera lose touch with what casts them.
    const SHADOWS: ShadowSettings = ShadowSettings {
        distance: 60.0,
        cascades: N,
        map_size: if N == 1 { 2048 } else { ShadowSettings::DEFAULT.map_size },
    };

    fn init(setup: &mut Setup<'_>) -> Self {
        let floor_mesh = setup.mesh("floor", MeshData::quad(120.0));
        let cube_mesh = setup.mesh("cube", MeshData::cube(1.0));
        let ball_mesh = setup.mesh("ball", MeshData::uv_sphere(0.35, 32, 16));
        let flat = setup.graph_material("flat", "lights", |m| m.with_param("bumps", 0.0f32));

        let sim = &mut setup.sim;
        sim.globals().clear_color = Vec4::new(0.35, 0.45, 0.6, 1.0);
        sim.set_camera(Camera { eye: Vec3::new(1.5, 1.6, 4.0), target: Vec3::new(-0.5, 0.6, -6.0), ..Default::default() });

        let floor = sim.spawn();
        sim.set(floor, MeshDraw::new(floor_mesh, flat.clone()).with_color(Vec4::new(0.8, 0.78, 0.72, 1.0)));
        sim.set(floor, Transform::from_rotation(Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2)));

        // Pillars every 4 units, from beside the camera to 50 away.
        for i in 0..13 {
            let pillar = sim.spawn();
            let z = 1.0 - 4.0 * i as f32;
            sim.set(pillar, MeshDraw::new(cube_mesh.clone(), flat.clone()).with_color(Vec4::new(0.55, 0.65, 0.8, 1.0)));
            sim.set(pillar, Transform::from_translation(Vec3::new(-1.5, 1.5, z)).with_scale(Vec3::new(0.4, 3.0, 0.4)));
        }
        // Small things near the camera: their shadows show the near map's detail.
        for (i, x) in [1.2f32, 0.4, -0.4].into_iter().enumerate() {
            let ball = sim.spawn();
            sim.set(ball, MeshDraw::new(ball_mesh.clone(), flat.clone()).with_color(Vec4::new(0.9, 0.45, 0.35, 1.0)));
            sim.set(ball, Transform::from_translation(Vec3::new(x, 0.35, 0.8 - i as f32 * 0.9)));
        }

        // A low sun from the left, so the pillars' shadows fall across the
        // floor in front of the camera. (From the right, the `lights`
        // material's fixed tilt of its normals turns the floor away from it.)
        let sun = sim.spawn();
        sim.set(sun, Light::directional(Vec3::new(1.0, 0.92, 0.8), 1.4).with_shadows());
        sim.set(sun, Transform::from_rotation(Quat::from_rotation_y(-1.2) * Quat::from_rotation_x(-0.45)));
        Self
    }

    fn simulate(&mut self, _time: f64, _sim: &mut Sim<'_>) {}
}

/// `cargo test` renders this example headless and compares it with
/// `examples/golden/shadow_cascades.png` (see `common::assert_golden`).
#[cfg(test)]
mod tests {
    use crate::common::{Headless, assert_golden_image};

    #[test]
    fn matches_golden_image() {
        crate::common::assert_golden::<crate::CascadesExample>();
    }

    /// One cascade over the whole distance, for comparison.
    #[test]
    fn one_cascade_matches_golden_image() {
        assert_golden_image("shadow_cascades.one", &Headless::<crate::CascadesExample<1>>::new().image());
    }
}

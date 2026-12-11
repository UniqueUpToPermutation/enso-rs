//! Culling (docs/design/visibility.md): a field of 24 × 24 pillars on a
//! floor, 100 units across, seen from a camera in its middle, a sun
//! casting their shadows in 4 cascades. The camera sees a wedge of the
//! field; each pass draws only what its view sees (the camera's colour and
//! ID passes, each cascade's shadow map). Every fourth pillar turns, so
//! boxes move in the tree every frame.
//!
//! `CullingExample<CULL, SHOW>`: culling on or off (`[modules.render.
//! visibility] cull`; the picture is the same), the tree drawn or not
//! (`show_bounds`). The tests compare the picture with culling on and off,
//! count what the camera's pass draws, and keep a picture of the tree
//! (`examples/golden/culling.bounds.png`).
//!
//! Run with:   cargo run -p okami-visual --example culling

mod common;

use common::{Example, Setup, Sim, hue};
use okami_ecs::Entity;
use okami_visual::{
    Camera, Light, Passes, ShadowSettings, Transform, VisibilitySettings,
    glam::{Quat, Vec3, Vec4},
    static_mesh::{MeshData, MeshDraw},
};

fn main() {
    common::run::<CullingExample>();
}

/// Pillars on each side of the field.
const SIDE: usize = 24;
/// Between two pillars' centres.
const SPACING: f32 = 4.0;

// `floor` and `pillars` are read by the tests only.
#[cfg_attr(not(test), allow(dead_code))]
struct CullingExample<const CULL: bool = true, const SHOW: bool = false> {
    floor: Entity,
    pillars: Vec<Entity>,
    /// The pillars that turn, and where they stand.
    turning: Vec<(Entity, Vec3)>,
}

impl<const CULL: bool, const SHOW: bool> Example for CullingExample<CULL, SHOW> {
    const TITLE: &'static str = "culling";
    const PASSES: Passes = Passes { meshes: true, debug: true, ..Passes::NONE };
    const SHADOWS: ShadowSettings = ShadowSettings { distance: 60.0, cascades: 4, ..ShadowSettings::DEFAULT };
    const VISIBILITY: VisibilitySettings = VisibilitySettings { cull: CULL, show_bounds: SHOW };

    fn init(setup: &mut Setup<'_>) -> Self {
        let floor_mesh = setup.mesh("floor", MeshData::quad(SIDE as f32 * SPACING + 8.0));
        let cube_mesh = setup.mesh("cube", MeshData::cube(1.0));
        let flat = setup.graph_material("flat", "lights", |m| m.with_param("bumps", 0.0f32));

        let sim = &mut setup.sim;
        sim.globals().clear_color = Vec4::new(0.35, 0.45, 0.6, 1.0);
        // In the middle of the field, looking towards one side: most of it
        // is behind or beside the camera.
        let half = (SIDE as f32 - 1.0) * SPACING / 2.0;
        sim.set_camera(Camera { eye: Vec3::new(0.0, 3.5, 0.0), target: Vec3::new(20.0, 0.5, -8.0), ..Default::default() });

        let floor = sim.spawn();
        sim.set(floor, MeshDraw::new(floor_mesh, flat.clone()).with_color(Vec4::new(0.8, 0.78, 0.72, 1.0)));
        sim.set(floor, Transform::from_rotation(Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2)));

        let mut pillars = Vec::new();
        let mut turning = Vec::new();
        for i in 0..SIDE * SIDE {
            let (x, z) = ((i % SIDE) as f32 * SPACING - half, (i / SIDE) as f32 * SPACING - half);
            let height = 1.0 + ((i * 7) % 5) as f32 * 0.6;
            let at = Vec3::new(x, height / 2.0, z);
            let pillar = sim.spawn();
            let color = hue(i as f32 / (SIDE * SIDE) as f32) * 0.6 + Vec4::splat(0.3);
            sim.set(pillar, MeshDraw::new(cube_mesh.clone(), flat.clone()).with_color(color.with_w(1.0)));
            sim.set(pillar, Transform::from_translation(at).with_scale(Vec3::new(0.8, height, 0.8)));
            pillars.push(pillar);
            if i % 4 == 0 {
                turning.push((pillar, at));
            }
        }

        let sun = sim.spawn();
        sim.set(sun, Light::directional(Vec3::new(1.0, 0.92, 0.8), 1.4).with_shadows());
        sim.set(sun, Transform::from_rotation(Quat::from_rotation_y(-0.6) * Quat::from_rotation_x(-0.7)));
        Self { floor, pillars, turning }
    }

    fn simulate(&mut self, time: f64, sim: &mut Sim<'_>) {
        for (i, &(pillar, _)) in self.turning.iter().enumerate() {
            let angle = time as f32 * 0.8 + i as f32 * 0.3;
            sim.get_mut::<Transform>(pillar).rotation = Quat::from_rotation_y(angle);
        }
    }
}

/// `cargo test` renders this example headless and compares it with
/// `examples/golden/culling.png` (see `common::assert_golden`).
#[cfg(test)]
mod tests {
    use crate::common::{Headless, assert_golden_image};
    use okami_visual::MAIN_VIEW;

    #[test]
    fn matches_golden_image() {
        crate::common::assert_golden::<crate::CullingExample>();
    }

    /// The tree drawn over the scene (`show_bounds`).
    #[test]
    fn bounds_match_golden_image() {
        assert_golden_image("culling.bounds", &Headless::<crate::CullingExample<true, true>>::new().image());
    }

    /// Culling only leaves out what nobody would see: the picture with it
    /// off is the same.
    #[test]
    fn culling_off_draws_the_same_picture() {
        let culled = Headless::<crate::CullingExample<true>>::new().image();
        let everything = Headless::<crate::CullingExample<false>>::new().image();
        let different = culled.pixels().zip(everything.pixels()).filter(|(a, b)| a != b).count();
        assert_eq!(different, 0, "{different} pixels differ");
    }

    /// The camera's pass draws what the camera sees: every mesh it sees,
    /// and far fewer than there are.
    #[test]
    fn the_camera_draws_only_what_it_sees() {
        let headless = Headless::<crate::CullingExample>::new();
        let x = headless.example();
        let visible = headless.visible();
        let all = 1 + x.pillars.len();
        assert_eq!(headless.bounds_len(), all);
        let seen = x.pillars.iter().chain([&x.floor]).filter(|&&e| visible.sees(MAIN_VIEW, e)).count();
        let drawn = headless.mesh_instances(MAIN_VIEW) as usize;
        assert_eq!(drawn, seen, "the camera's pass draws what it sees");
        assert!(drawn > 20 && drawn < all / 2, "{drawn} of {all} drawn");

        let everything = Headless::<crate::CullingExample<false>>::new();
        assert_eq!(everything.mesh_instances(MAIN_VIEW) as usize, all, "culling off: all of them");
    }
}

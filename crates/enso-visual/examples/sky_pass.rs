//! The sky pass on its own (`SkyPass`): a render workstream with no other
//! pass. A gradient sky with a sun that sets slowly.
//!
//! Run with:   cargo run -p enso-visual --example sky_pass
//!
//! The sky covers the target, so the frame isn't cleared first (`Compose`
//! uses a don't-care load op): any pixel it missed would show garbage.
//! `examples/shaders/sky.wgsl` reloads when saved.

mod common;

use common::{Example, Setup, Sim};
use enso_visual::{
    Camera, Param, Passes,
    enso_asset::{Material, Resource},
    glam::Vec3,
};

fn main() {
    common::run::<SkyPassExample>();
}

struct SkyPassExample {
    sky: Resource<Material>,
    sun_dir: Param<Vec3>,
}

impl Example for SkyPassExample {
    const TITLE: &'static str = "sky pass";
    const PASSES: Passes = Passes { sky: true, ..Passes::NONE };

    fn init(setup: &mut Setup<'_>) -> Self {
        let shader = setup.shader("sky.wgsl");
        let sky = setup.material(
            "sky",
            Material::new(shader)
                .with_param("horizon", Vec3::new(0.95, 0.60, 0.40))
                .with_param("zenith", Vec3::new(0.08, 0.15, 0.40)),
        );
        let sim = &mut setup.sim;
        sim.globals().sky = Some(sky.clone());
        // Looking a little above the horizon, towards the sun.
        sim.globals().camera = Camera {
            eye: Vec3::ZERO,
            target: Vec3::new(0.0, 0.25, -1.0),
            ..Default::default()
        };
        Self { sky, sun_dir: Param::new("sun_dir") }
    }

    fn simulate(&mut self, time: f64, sim: &mut Sim<'_>) {
        // The sun sinks towards the horizon, drifting right.
        let t = time as f32;
        let sun = Vec3::new(-0.3 + 0.05 * t, 0.35 - 0.03 * t, -1.0).normalize();
        sim.materials().set(&self.sky, self.sun_dir, sun);
    }
}

/// `cargo test` renders this example headless and compares it with
/// `examples/golden/sky_pass.png` (see `common::assert_golden`).
#[cfg(test)]
mod tests {
    #[test]
    fn matches_golden_image() {
        crate::common::assert_golden::<crate::SkyPassExample>();
    }
}

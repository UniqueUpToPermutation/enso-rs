//! Tone mapping on its own (`TonemapPass`, after `MainPass`): a sky of
//! patches of light from 1/16 to 64, a stop apart, in white, orange, green
//! and blue, through each of the camera's [`Tonemap`]s.
//!
//! Run with:   cargo run -p okami-visual --example tonemap_pass
//!
//! The window cycles through the tone mappings, two seconds each: `None`
//! clips everything past 1 to flat colour, the others roll it off to white
//! (AgX keeping the hue longest). The tests draw each one (golden images
//! `tonemap_pass.<name>.png`).

mod common;

use common::{Example, Setup, Sim};
use okami_visual::{Camera, Passes, Tonemap, glam::Vec3};

/// Every tone mapping, in the order the window shows them.
const ALL: [Tonemap; 5] = [Tonemap::None, Tonemap::Reinhard, Tonemap::Aces, Tonemap::Agx, Tonemap::Uncharted2];

/// Cycles through [`ALL`] (the window).
const CYCLE: usize = usize::MAX;

fn main() {
    common::run::<TonemapExample<CYCLE>>();
}

/// The sky, through `ALL[T]` (or each in turn: [`CYCLE`]).
struct TonemapExample<const T: usize>;

fn camera(tonemap: Tonemap) -> Camera {
    // Straight along -Z, as the sky's patches are laid out.
    Camera { eye: Vec3::ZERO, target: Vec3::NEG_Z, tonemap, ..Default::default() }
}

impl<const T: usize> Example for TonemapExample<T> {
    const TITLE: &'static str = "tone mapping";
    const PASSES: Passes = Passes { sky: true, ..Passes::NONE };

    fn init(setup: &mut Setup<'_>) -> Self {
        let sky = setup.graph_material("hdr ramp", "hdr_ramp", |m| m);
        setup.sim.set_sky(sky);
        setup.sim.set_camera(camera(ALL[if T == CYCLE { 0 } else { T }]));
        Self
    }

    fn simulate(&mut self, time: f64, sim: &mut Sim<'_>) {
        if T == CYCLE {
            let which = (time / 2.0) as usize % ALL.len();
            sim.set_camera(camera(ALL[which]));
        }
    }
}

/// `cargo test` draws the sky through each tone mapping and compares it
/// with `examples/golden/tonemap_pass.<name>.png`.
#[cfg(test)]
mod tests {
    use crate::common::{Headless, assert_golden_image};

    #[test]
    fn none_matches_golden_image() {
        assert_golden_image("tonemap_pass.none", &Headless::<crate::TonemapExample<0>>::new().image());
    }

    #[test]
    fn reinhard_matches_golden_image() {
        assert_golden_image("tonemap_pass.reinhard", &Headless::<crate::TonemapExample<1>>::new().image());
    }

    #[test]
    fn aces_matches_golden_image() {
        assert_golden_image("tonemap_pass.aces", &Headless::<crate::TonemapExample<2>>::new().image());
    }

    #[test]
    fn agx_matches_golden_image() {
        assert_golden_image("tonemap_pass.agx", &Headless::<crate::TonemapExample<3>>::new().image());
    }

    #[test]
    fn uncharted2_matches_golden_image() {
        assert_golden_image("tonemap_pass.uncharted2", &Headless::<crate::TonemapExample<4>>::new().image());
    }
}

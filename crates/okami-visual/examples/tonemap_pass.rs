//! Tone mapping on its own (`TonemapPass`, after `ColorPass`): a sky of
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

/// The sky, through `ALL[T]` (or each in turn: [`CYCLE`]), at a gamma of
/// `GAMMA_TENTHS / 10`, into an sRGB target (or a plain one: `LINEAR`, as
/// a window without an sRGB format; the tone mapper encodes then).
///
/// Const generics (the numbers in `<...>` are part of the type): each test
/// names the setup it draws, as a type, with nothing passed at run time.
struct TonemapExample<const T: usize, const GAMMA_TENTHS: u32 = 10, const LINEAR: bool = false>;

/// Looking straight along -Z, as the sky's patches are laid out.
const AHEAD: Vec3 = Vec3::NEG_Z;

impl<const T: usize, const GAMMA_TENTHS: u32, const LINEAR: bool> TonemapExample<T, GAMMA_TENTHS, LINEAR> {
    fn camera(tonemap: Tonemap) -> Camera {
        let gamma = GAMMA_TENTHS as f32 / 10.0;
        Camera { tonemap, gamma, ..Default::default() }
    }
}

impl<const T: usize, const GAMMA_TENTHS: u32, const LINEAR: bool> Example for TonemapExample<T, GAMMA_TENTHS, LINEAR> {
    const TITLE: &'static str = "tone mapping";
    const PASSES: Passes = Passes { sky: true, ..Passes::NONE };
    const TARGET_FORMAT: wgpu::TextureFormat =
        if LINEAR { wgpu::TextureFormat::Rgba8Unorm } else { wgpu::TextureFormat::Rgba8UnormSrgb };

    fn init(setup: &mut Setup<'_>) -> Self {
        let sky = setup.graph_material("hdr ramp", "hdr_ramp", |m| m);
        setup.sim.set_sky(sky);
        setup.sim.set_camera(Self::camera(ALL[if T == CYCLE { 0 } else { T }]), Vec3::ZERO, AHEAD);
        Self
    }

    fn simulate(&mut self, time: f64, sim: &mut Sim<'_>) {
        if T == CYCLE {
            let which = (time / 2.0) as usize % ALL.len();
            sim.set_camera(Self::camera(ALL[which]), Vec3::ZERO, AHEAD);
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

    /// Gamma 2: the midtones brighter, black and white where they were.
    #[test]
    fn gamma_matches_golden_image() {
        assert_golden_image("tonemap_pass.gamma2", &Headless::<crate::TonemapExample<0, 20>>::new().image());
    }

    /// A target that isn't sRGB (some windows): the tone mapper encodes
    /// itself, so the picture is the sRGB target's.
    #[test]
    fn a_plain_target_is_encoded_as_an_srgb_one_is() {
        assert_golden_image("tonemap_pass.none", &Headless::<crate::TonemapExample<0, 10, true>>::new().image());
    }

    #[test]
    fn uncharted2_matches_golden_image() {
        assert_golden_image("tonemap_pass.uncharted2", &Headless::<crate::TonemapExample<4>>::new().image());
    }
}

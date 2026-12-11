//! The environment BRDF table (docs/design/ambient.md): how much a GGX
//! surface (`engine:functions/cook_torrance`) reflects of light arriving
//! from every direction alike, `F0·a + b`, by `n·v` (across) and roughness
//! (down). Shaders read it through the renderer's
//! `okami_env_brdf(n_dot_v, roughness) -> vec2<f32>` (the `env_brdf` op);
//! the graph evaluator through [`lookup`].
//!
//! Baked once by `cargo xtask env-brdf` ([`bake`]) into `env_brdf.rg16f`,
//! checked in and compiled into the program (`include_bytes!`): nothing to
//! bake at startup, nothing to load. A test bakes texels again and compares,
//! so a change to the bake (or to the shading model it follows) without a
//! new file fails.

use glam::Vec2;

pub mod bake;

pub use bake::SIZE;

/// The table as the renderer uploads it: [`SIZE`]² texels of `Rg16Float`,
/// rows by roughness.
pub fn bytes() -> &'static [u8] {
    static BYTES: &[u8] = include_bytes!("env_brdf.rg16f");
    BYTES
}

/// The texel at `x` (`n·v`), `y` (roughness), as stored.
pub fn texel(x: usize, y: usize) -> Vec2 {
    let at = (y * SIZE + x) * 4;
    let half = |i: usize| bake::f16_value(u16::from_le_bytes([bytes()[i], bytes()[i + 1]]));
    Vec2::new(half(at), half(at + 2))
}

/// `a` and `b` at `n_dot_v` and `roughness`, filtered as the GPU's sampler
/// does (bilinear between texels' centres, clamped at the edges).
pub fn lookup(n_dot_v: f32, roughness: f32) -> Vec2 {
    let coordinate = |t: f32| {
        let p = (t.clamp(0.0, 1.0) * SIZE as f32 - 0.5).clamp(0.0, (SIZE - 1) as f32);
        let i = (p as usize).min(SIZE - 2);
        (i, p - i as f32)
    };
    let ((x, fx), (y, fy)) = (coordinate(n_dot_v), coordinate(roughness));
    let row = |y: usize| texel(x, y).lerp(texel(x + 1, y), fx);
    row(y).lerp(row(y + 1), fy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_is_the_bake() {
        assert_eq!(bytes().len(), SIZE * SIZE * 4, "run `cargo xtask env-brdf`");
        // A spread of texels, edges included: baking every one takes a while.
        for (x, y) in [(0, 0), (SIZE - 1, 0), (0, SIZE - 1), (SIZE - 1, SIZE - 1), (17, 90), (64, 64), (101, 3), (40, 120)]
        {
            let [a, b] = bake::texel(x, y);
            let stored = texel(x, y);
            assert!(
                (stored.x - a as f32).abs() < 1e-3 && (stored.y - b as f32).abs() < 1e-3,
                "texel ({x}, {y}): the file has {stored}, the bake {a}, {b}: run `cargo xtask env-brdf`"
            );
        }
    }

    /// What's known of the integral: nothing reflects more than arrives, a
    /// smooth surface seen head-on reflects about F0, and a grazing view
    /// reflects most of it (Fresnel).
    #[test]
    fn the_table_reflects_as_a_surface_does() {
        for y in 0..SIZE {
            for x in 0..SIZE {
                let t = texel(x, y);
                assert!(t.x >= 0.0 && t.y >= 0.0 && t.x + t.y <= 1.001, "({x}, {y}): {t}");
            }
        }
        let smooth_head_on = lookup(1.0, 0.0);
        assert!((0.04 * smooth_head_on.x + smooth_head_on.y - 0.04).abs() < 0.01, "{smooth_head_on}");
        let smooth_grazing = lookup(0.05, 0.0);
        assert!(0.04 * smooth_grazing.x + smooth_grazing.y > 0.4, "{smooth_grazing}");
        // Rougher: less of it comes back (shadowing between the facets).
        let rough = lookup(1.0, 1.0);
        assert!(rough.x + rough.y < smooth_head_on.x + smooth_head_on.y, "{rough}");
    }

    #[test]
    fn lookup_filters_between_texels() {
        let centre = |i: usize| (i as f32 + 0.5) / SIZE as f32;
        assert_eq!(lookup(centre(10), centre(20)), texel(10, 20), "a texel's centre is that texel");
        let between = lookup((centre(10) + centre(11)) / 2.0, centre(20));
        assert!((between - (texel(10, 20) + texel(11, 20)) / 2.0).length() < 1e-6);
        assert_eq!(lookup(-1.0, 2.0), texel(0, SIZE - 1), "clamped at the edges");
    }

    #[test]
    fn half_floats_round_trip() {
        for value in [0.0, 1.0, 0.5, 0.04, 1e-5, 3e-8, 0.333, 65504.0, -2.5] {
            let back = bake::f16_value(bake::f16_bits(value));
            assert!((back - value).abs() <= value.abs() * 1e-3 + 6e-8, "{value} came back {back}");
        }
        assert_eq!(bake::f16_bits(1.0), 0x3c00);
        assert_eq!(bake::f16_bits(65520.0), 0x7c00, "past the largest: infinity");
        assert_eq!(bake::f16_bits(2f32.powi(-24)), 1, "the smallest");
    }
}

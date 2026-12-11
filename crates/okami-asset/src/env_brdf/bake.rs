//! Baking the environment BRDF table (docs/design/ambient.md): how much a
//! GGX surface reflects of light arriving from every direction alike, by
//! `n·v` and roughness, as two numbers `a`, `b` (it reflects `F0·a + b`).
//!
//! Plain `std`, no dependencies: `cargo xtask env-brdf` includes this file
//! (`#[path]`) to write `env_brdf.rg16f`, and okami-asset's tests bake a few
//! texels again to check the file still matches.
//!
//! The integral, after Karis ("Real Shading in Unreal Engine 4", 2013):
//! half vectors importance-sampled from GGX's distribution, so each sample
//! weighs `G·(v·h) / ((n·h)(n·v))`, Fresnel (Schlick's) split into its `F0`
//! part (`a`) and the rest (`b`). The same D and G as
//! `engine:functions/cook_torrance` (alpha = roughness², Smith with
//! Schlick-GGX), with `k = alpha / 2`: the remapping for light from every
//! direction (the direct lights' `(roughness + 1)² / 8` is for a point).

/// Texels across (`n·v`, from 0 to 1) and down (roughness, from 0 to 1),
/// each value at its texel's centre: `(i + 0.5) / SIZE`.
pub const SIZE: usize = 128;

/// Samples per texel.
pub const SAMPLES: u32 = 1024;

/// `a` and `b` at texel `x` (`n·v`), `y` (roughness).
pub fn texel(x: usize, y: usize) -> [f64; 2] {
    let at = |i: usize| (i as f64 + 0.5) / SIZE as f64;
    integrate(at(x), at(y))
}

/// `a` and `b` at `n_dot_v` and `roughness` (both 0..1).
pub fn integrate(n_dot_v: f64, roughness: f64) -> [f64; 2] {
    let n_dot_v = n_dot_v.clamp(1e-4, 1.0);
    // The view in the plane of x and the normal (z).
    let view = [(1.0 - n_dot_v * n_dot_v).sqrt(), 0.0, n_dot_v];
    let alpha = roughness * roughness;
    let alpha2 = alpha * alpha;
    let k = alpha / 2.0;
    let g1 = |x: f64| x / (x * (1.0 - k) + k);
    let (mut a, mut b) = (0.0, 0.0);
    for i in 0..SAMPLES {
        // Hammersley: evenly spread, the same every bake.
        let u1 = i as f64 / SAMPLES as f64;
        let u2 = i.reverse_bits() as f64 / 4_294_967_296.0;
        let phi = 2.0 * std::f64::consts::PI * u1;
        let cos_theta = ((1.0 - u2) / (1.0 + (alpha2 - 1.0) * u2)).sqrt();
        let sin_theta = (1.0 - cos_theta * cos_theta).max(0.0).sqrt();
        let half = [sin_theta * phi.cos(), sin_theta * phi.sin(), cos_theta];
        let v_dot_h = (view[0] * half[0] + view[1] * half[1] + view[2] * half[2]).max(0.0);
        // The light: the view reflected about the half vector.
        let n_dot_l = 2.0 * v_dot_h * half[2] - view[2];
        let n_dot_h = half[2];
        if n_dot_l > 0.0 && n_dot_h > 0.0 {
            let g = g1(n_dot_v) * g1(n_dot_l);
            let weight = g * v_dot_h / (n_dot_h * n_dot_v);
            let fresnel = (1.0 - v_dot_h).powi(5);
            a += (1.0 - fresnel) * weight;
            b += fresnel * weight;
        }
    }
    [a / SAMPLES as f64, b / SAMPLES as f64]
}

/// The whole table as the file holds it: rows by roughness, from 0, each
/// `SIZE` texels by `n·v`, each `a` then `b` as 16-bit floats, little-endian
/// (wgpu's `Rg16Float`).
pub fn bake() -> Vec<u8> {
    let mut out = Vec::with_capacity(SIZE * SIZE * 4);
    for y in 0..SIZE {
        for x in 0..SIZE {
            for value in texel(x, y) {
                out.extend_from_slice(&f16_bits(value as f32).to_le_bytes());
            }
        }
    }
    out
}

/// `value` as a 16-bit float, rounded to the nearest (ties to even).
pub fn f16_bits(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let abs = bits & 0x7fff_ffff;
    if abs >= 0x7f80_0000 {
        // Infinity, or NaN (kept a NaN).
        return sign | 0x7c00 | if abs > 0x7f80_0000 { 0x200 } else { 0 };
    }
    if abs >= 0x477f_f000 {
        // 65520 and up round past the largest (65504).
        return sign | 0x7c00;
    }
    if abs < 0x3880_0000 {
        // Below 2^-14: in steps of 2^-24 (scaling by a power of two is exact).
        return sign | (f32::from_bits(abs) * 16_777_216.0).round_ties_even() as u16;
    }
    // The exponent's bias from 127 to 15, the mantissa from 23 bits to 10,
    // rounded (a carry runs into the exponent, as it should).
    let rounded = abs + 0x0fff + ((abs >> 13) & 1);
    sign | ((rounded - 0x3800_0000) >> 13) as u16
}

/// A 16-bit float's value.
pub fn f16_value(bits: u16) -> f32 {
    let sign = if bits & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exponent = i32::from((bits >> 10) & 0x1f);
    let mantissa = f32::from(bits & 0x3ff);
    match exponent {
        0 => sign * mantissa * 2f32.powi(-24),
        31 if mantissa == 0.0 => sign * f32::INFINITY,
        31 => f32::NAN,
        _ => sign * (1.0 + mantissa / 1024.0) * 2f32.powi(exponent - 15),
    }
}

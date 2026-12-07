//! Baking a texture graph (domain `texture`): its compiled graph run on
//! the CPU once per texel ([`evaluate`]), the `color` it gives written as
//! 8-bit RGBA. On the CPU, not the GPU, so the same graph gives the same
//! bytes on every machine: what lets content share one file between every
//! graph that makes the same texture (docs/design/asset-graphs.md).
//!
//! The colour a graph computes is **linear**, as a material's is: an sRGB
//! texture stores it encoded, so a shader sampling it gets the value back.
//! A data texture (`srgb = false`) stores it as it is.

use glam::Vec2;
use rayon::prelude::*;

use super::{CompiledMaterial, Point, TextureSettings, Value, evaluate};

/// The texels of `compiled` (a texture graph's) at `settings`' size: RGBA8,
/// rows top-down (`uv` (0, 0) is the top-left corner). Rows are baked in
/// parallel.
pub fn bake(compiled: &CompiledMaterial, settings: &TextureSettings) -> Vec<u8> {
    let (width, height) = (settings.width as usize, settings.height as usize);
    let size = Vec2::new(settings.width as f32, settings.height as f32);
    let mut pixels = vec![0u8; width * height * 4];
    pixels.par_chunks_mut(width * 4).enumerate().for_each(|(y, row)| {
        let mut point = Point::default().with("texture_size", Value::vec2(size));
        for (x, texel) in row.chunks_mut(4).enumerate() {
            let pixel = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
            point.inputs.insert("pixel".into(), Value::vec2(pixel));
            point.inputs.insert("uv".into(), Value::vec2(pixel / size));
            texel.copy_from_slice(&texel_bytes(&evaluate(compiled, &point), settings.srgb));
        }
    });
    pixels
}

/// A texel's outputs (`color`, and `opacity` if it has one) as RGBA8.
fn texel_bytes(outputs: &std::collections::HashMap<String, Value>, srgb: bool) -> [u8; 4] {
    let color = outputs.get("color").copied().unwrap_or(Value::f32(0.0));
    let floats = color.floats();
    let rgb = color.as_vec3();
    let alpha = match outputs.get("opacity") {
        Some(opacity) => opacity.as_f32(),
        None if floats.len() == 4 => floats[3],
        None => 1.0,
    };
    let channel = |v: f32| if srgb { linear_to_srgb(v) } else { v };
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    [byte(channel(rgb.x)), byte(channel(rgb.y)), byte(channel(rgb.z)), byte(alpha)]
}

/// The sRGB encoding of a linear value, as the GPU decodes it back.
fn linear_to_srgb(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srgb_encoding_matches_the_standard() {
        assert_eq!(linear_to_srgb(0.0), 0.0);
        assert!((linear_to_srgb(1.0) - 1.0).abs() < 1e-6);
        // Linear 0.214 is sRGB ~0.5 (mid grey).
        assert!((linear_to_srgb(0.214) - 0.5).abs() < 0.01);
    }
}

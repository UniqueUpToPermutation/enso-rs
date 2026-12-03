//! Textures: `png`, `jpg` and `jpeg` files become KTX2 files of 8-bit RGBA
//! with a mip chain; loading gives a [`Texture`] front end and its
//! [`TextureData`].
//!
//! ```toml
//! # textures.toml (a folder's defaults) or name.png.toml (one file's)
//! mips = true       # generate smaller levels down to 1×1
//! srgb = true       # colour (sRGB); false for data (normal maps, masks)
//! max_size = 0      # scale down so neither side exceeds this; 0: no limit
//! ```

use enso_asset::{Texture, TextureData, TextureFormat};
use image::{RgbaImage, imageops::FilterType};
use serde::{Deserialize, Serialize};

use enso_protocol::content::{PropertyEditor, PropertySchema};

use crate::{
    ContentError, Importer, PropertiesExt, infer_properties,
    ktx::{self, Rgba8},
};

/// Textures: see the [module docs](self).
pub struct TextureImporter;

/// How a texture is compiled.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TextureParams {
    /// Generate the mip chain (smaller copies for when it's drawn small).
    pub mips: bool,
    /// The pixels are sRGB colour (the GPU decodes them when sampling);
    /// false for linear data.
    pub srgb: bool,
    /// Scale down, keeping the aspect ratio, so neither side exceeds this.
    /// 0: no limit.
    pub max_size: u32,
}

impl Default for TextureParams {
    fn default() -> Self {
        Self { mips: true, srgb: true, max_size: 0 }
    }
}

impl Importer for TextureImporter {
    type Params = TextureParams;
    type Asset = Texture;

    const KIND: &'static str = "texture";
    const CONFIG: &'static str = "textures.toml";
    const EXTENSIONS: &'static [&'static str] = &["png", "jpg", "jpeg"];
    const OUTPUT: &'static str = "ktx2";
    const VERSION: u32 = 1;

    fn properties() -> Vec<PropertySchema> {
        infer_properties(&TextureParams::default())
            .doc("mips", "Generate smaller copies, down to 1×1, for when the texture is drawn small.")
            .doc("srgb", "The pixels are sRGB colour. Turn off for data: normal maps, masks, noise.")
            .doc("max_size", "Scale down, keeping the aspect ratio, so neither side exceeds this. 0: no limit.")
            .label("srgb", "sRGB")
            .editor("max_size", PropertyEditor::Int { min: Some(0), max: Some(16384) })
    }

    fn compile(source: &[u8], params: &TextureParams) -> Result<Vec<u8>, ContentError> {
        let decoded = image::load_from_memory(source).map_err(|err| ContentError::Invalid(err.to_string()))?;
        let mut image = decoded.to_rgba8();
        let (w, h) = image.dimensions();
        if params.max_size > 0 && w.max(h) > params.max_size {
            let scale = params.max_size as f64 / w.max(h) as f64;
            let size = |side: u32| ((side as f64 * scale).round() as u32).max(1);
            image = image::imageops::resize(&image, size(w), size(h), FilterType::Lanczos3);
        }
        let (width, height) = image.dimensions();
        let mut levels = vec![image];
        if params.mips {
            // Each level from the one before: halving with a triangle
            // filter averages 2×2 blocks. (In sRGB values, not linear
            // light: slightly dark, as most tools do.)
            for level in 1..mip_count(width, height) {
                let (w, h) = ktx::level_size(width, height, level);
                let next = image::imageops::resize(levels.last().expect("level 0"), w, h, FilterType::Triangle);
                levels.push(next);
            }
        }
        let levels = levels.into_iter().map(RgbaImage::into_raw).collect();
        ktx::write(&Rgba8 { width, height, srgb: params.srgb, levels })
    }

    /// 8-bit RGBA, sRGB or linear as compiled; a buffer per mip, the full
    /// size first. Checked, so a backend can trust it.
    fn load(compiled: &[u8]) -> Result<(Texture, TextureData), ContentError> {
        let Rgba8 { width, height, srgb, levels } = ktx::read(compiled)?;
        let format = if srgb { TextureFormat::Rgba8UnormSrgb } else { TextureFormat::Rgba8Unorm };
        let texture = Texture::d2(format, width, height, levels.len() as u32);
        let data = TextureData { levels };
        data.check(&texture).map_err(ContentError::Invalid)?;
        Ok((texture, data))
    }
}

/// Levels in a full chain down to 1×1.
fn mip_count(width: u32, height: u32) -> usize {
    (32 - width.max(height).leading_zeros()) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let image = RgbaImage::from_fn(width, height, |x, y| image::Rgba([x as u8 * 10, y as u8 * 10, 200, 255]));
        let mut bytes = Vec::new();
        image.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png).unwrap();
        bytes
    }

    #[test]
    fn compiles_with_mips_by_default() {
        let (texture, data) =
            TextureImporter::load(&TextureImporter::compile(&png(8, 4), &TextureParams::default()).unwrap()).unwrap();
        assert_eq!((texture.width, texture.height, texture.format), (8, 4, TextureFormat::Rgba8UnormSrgb));
        assert_eq!(texture.mips, 4, "8×4, 4×2, 2×1, 1×1");
        assert_eq!(data.levels.len(), 4);
        assert_eq!(&data.levels[0][..4], &[0, 0, 200, 255]);
    }

    #[test]
    fn params_change_the_result() {
        let params = TextureParams { mips: false, srgb: false, max_size: 4 };
        let (texture, _) = TextureImporter::load(&TextureImporter::compile(&png(8, 4), &params).unwrap()).unwrap();
        assert_eq!((texture.width, texture.height, texture.format, texture.mips), (4, 2, TextureFormat::Rgba8Unorm, 1));
    }

    #[test]
    fn mip_counts() {
        assert_eq!([mip_count(1, 1), mip_count(2, 1), mip_count(8, 4), mip_count(9, 3)], [1, 2, 4, 4]);
    }

    #[test]
    fn garbage_is_an_error() {
        assert!(TextureImporter::compile(b"not an image", &TextureParams::default()).is_err());
    }
}

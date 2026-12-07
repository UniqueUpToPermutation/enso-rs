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
//!
//! **Texture graphs** (`.texture.toml`, docs/design/asset-graphs.md) are
//! textures too: a graph of domain `texture`, compiled as a material's is
//! (the same ops and functions) and **baked** on the CPU, once per texel
//! ([`graph::bake`]). Its own `size`, `srgb` and `mips` say how (the
//! settings above don't apply to it). The texels go to the **registry**,
//! `@textures/<key>.ktx2`, keyed by what the graph computes (its canonical
//! text, its parameters' values, its settings): however many graphs make
//! the same texture, one file holds it. The graph's own output is a
//! [redirect](super::redirect) to it.

use image::{RgbaImage, imageops::FilterType};
use serde::{Deserialize, Serialize};

use super::{
    CompileContext, ContentError, Importer,
    ktx::{self, Rgba8},
    material::ContextFunctions,
    redirect_to,
};
use crate::{
    Texture, TextureData, TextureFormat,
    graph::{self, CompiledMaterial, FunctionSource, GraphError, Library, MaterialGraph, TextureSettings},
};

/// The registry's folder of baked textures in the output: texture
/// `<key>` is `@textures/<key>.ktx2`.
pub const TEXTURES: &str = "@textures";

/// Bump when baking gives other bytes for the same graph (it's part of
/// the key, so old files aren't taken for new ones).
const BAKE_VERSION: u32 = 1;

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
    const EXTENSIONS: &'static [&'static str] = &["png", "jpg", "jpeg", "texture.toml"];
    const OUTPUT: &'static str = "ktx2";
    const VERSION: u32 = 2;
    /// A texture graph calls function files.
    const READS: &'static [&'static str] = &["function.toml"];

    fn compile(source: &[u8], params: &TextureParams) -> Result<Vec<u8>, ContentError> {
        Self::compile_in(source, params, &CompileContext::detached())
    }

    /// A picture, or a texture graph (told apart by the bytes: a picture's
    /// format is recognised from its first ones).
    fn compile_in(source: &[u8], params: &TextureParams, cx: &CompileContext) -> Result<Vec<u8>, ContentError> {
        if image::guess_format(source).is_err() {
            let text =
                std::str::from_utf8(source).map_err(|_| ContentError::Invalid("not a picture, nor a texture graph".into()))?;
            return compile_graph(text, cx);
        }
        let decoded = image::load_from_memory(source).map_err(|err| ContentError::Invalid(err.to_string()))?;
        let mut image = decoded.to_rgba8();
        let (w, h) = image.dimensions();
        if params.max_size > 0 && w.max(h) > params.max_size {
            let scale = params.max_size as f64 / w.max(h) as f64;
            let size = |side: u32| ((side as f64 * scale).round() as u32).max(1);
            image = image::imageops::resize(&image, size(w), size(h), FilterType::Lanczos3);
        }
        ktx_file(image, params.mips, params.srgb)
    }

    /// 8-bit RGBA, sRGB or linear as compiled; a buffer per mip, the full
    /// size first. Checked, so a backend can trust it.
    fn load(compiled: &[u8], _cx: &super::LoadContext) -> Result<(Texture, TextureData), ContentError> {
        let Rgba8 { width, height, srgb, levels } = ktx::read(compiled)?;
        let format = if srgb { TextureFormat::Rgba8UnormSrgb } else { TextureFormat::Rgba8Unorm };
        let texture = Texture::d2(format, width, height, levels.len() as u32);
        let data = TextureData { levels };
        data.check(&texture).map_err(ContentError::Invalid)?;
        Ok((texture, data))
    }
}

/// `image` as a KTX2 file, with its smaller levels if `mips`.
fn ktx_file(image: RgbaImage, mips: bool, srgb: bool) -> Result<Vec<u8>, ContentError> {
    let (width, height) = image.dimensions();
    ktx::write(&Rgba8 { width, height, srgb, levels: mip_levels(image, mips) })
}

/// `image`'s texels, then (if `mips`) each smaller level's.
fn mip_levels(image: RgbaImage, mips: bool) -> Vec<Vec<u8>> {
    let (width, height) = image.dimensions();
    let mut levels = vec![image];
    if mips {
        // Each level from the one before: halving with a triangle filter
        // averages 2×2 blocks. (In sRGB values, not linear light: slightly
        // dark, as most tools do.)
        for level in 1..mip_count(width, height) {
            let (w, h) = ktx::level_size(width, height, level);
            let next = image::imageops::resize(levels.last().expect("level 0"), w, h, FilterType::Triangle);
            levels.push(next);
        }
    }
    levels.into_iter().map(RgbaImage::into_raw).collect()
}

/// A texture graph: compiled, baked into the registry, and its own output
/// a redirect there.
fn compile_graph(text: &str, cx: &CompileContext) -> Result<Vec<u8>, ContentError> {
    let (graph, compiled) = compile_texture_graph(text, &Library::new(ContextFunctions(cx)))?;
    let path = format!("{TEXTURES}/{}.ktx2", bake_key(&compiled, &graph.texture));
    let (_, TextureData { levels }) = bake_texture(&compiled, &graph.texture);
    let TextureSettings { width, height, srgb, .. } = graph.texture;
    cx.share(&path, ktx::write(&Rgba8 { width, height, srgb, levels })?)?;
    Ok(redirect_to(&path))
}

/// A texture graph's text, parsed and compiled (calling `library`'s
/// functions); not a texture graph (another domain) is an error.
pub fn compile_texture_graph<S: FunctionSource>(
    text: &str,
    library: &Library<S>,
) -> Result<(MaterialGraph, CompiledMaterial), ContentError> {
    let broken = |errors: Vec<GraphError>| {
        let list: Vec<String> = errors.iter().map(ToString::to_string).collect();
        ContentError::Invalid(list.join("\n"))
    };
    let graph = MaterialGraph::parse(text).map_err(broken)?;
    if !graph.domain.is_texture() {
        return Err(ContentError::Invalid(format!(
            "domain `{}` makes a shader: a `.texture.toml` has domain = \"texture\" (a material is a `.material.toml`)",
            graph.domain
        )));
    }
    let compiled = graph::compile_material(&graph, library).map_err(broken)?;
    Ok((graph, compiled))
}

/// A compiled texture graph baked at `settings` (its slots' values as
/// they are in `compiled`: change one to bake another value): the texture,
/// and its texels, its smaller levels too if `settings.mips`.
pub fn bake_texture(compiled: &CompiledMaterial, settings: &TextureSettings) -> (Texture, TextureData) {
    let TextureSettings { width, height, srgb, mips } = *settings;
    let image = RgbaImage::from_raw(width, height, graph::bake(compiled, settings)).expect("bake gives width × height texels");
    let levels = mip_levels(image, mips);
    let format = if srgb { TextureFormat::Rgba8UnormSrgb } else { TextureFormat::Rgba8Unorm };
    (Texture::d2(format, width, height, levels.len() as u32), TextureData { levels })
}

/// What identifies a baked texture: what its graph computes (its canonical
/// text: names and layout don't count), its slots' values (a parameter
/// changes the texels, unlike a shader's), and its settings.
pub fn bake_key(compiled: &CompiledMaterial, settings: &TextureSettings) -> String {
    use std::fmt::Write as _;
    let mut text = compiled.text.clone();
    let _ = writeln!(text, "bake {BAKE_VERSION}");
    let TextureSettings { width, height, srgb, mips } = settings;
    let _ = writeln!(text, "size {width} {height} srgb {srgb} mips {mips}");
    for slot in compiled.uniforms.iter().chain(&compiled.instance) {
        let _ = writeln!(text, "{} = {:?}", slot.field, slot.value);
    }
    format!("{:016x}", graph::fnv1a(text.as_bytes()))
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
            TextureImporter::load(&TextureImporter::compile(&png(8, 4), &TextureParams::default()).unwrap(), &Default::default()).unwrap();
        assert_eq!((texture.width, texture.height, texture.format), (8, 4, TextureFormat::Rgba8UnormSrgb));
        assert_eq!(texture.mips, 4, "8×4, 4×2, 2×1, 1×1");
        assert_eq!(data.levels.len(), 4);
        assert_eq!(&data.levels[0][..4], &[0, 0, 200, 255]);
    }

    #[test]
    fn params_change_the_result() {
        let params = TextureParams { mips: false, srgb: false, max_size: 4 };
        let (texture, _) = TextureImporter::load(&TextureImporter::compile(&png(8, 4), &params).unwrap(), &Default::default()).unwrap();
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

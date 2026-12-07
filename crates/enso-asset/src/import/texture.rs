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
//! textures too: a graph of domain `texture`, **baked** on the CPU a
//! texture at a time, every node a block making a texture from those it
//! reads ([`graph::plan_bake`]). Its own `size`, `srgb` and `mips` say
//! how (the settings above don't apply to it); it may read pictures
//! (texture parameters). Each of its `[output]`s is a texture (`albedo`,
//! `normal`, `roughness` ..., with its own settings in `[textures]`), its
//! texels in the **registry**, `@textures/<key>.ktx2`, keyed by what it
//! computes (its canonical text: ops, sizes, values, pictures; not names):
//! however many graphs make the same texture, one file holds it. The
//! graph's own output is a [redirect](super::redirect) to them: an output
//! is loaded as `textures/rock.texture.toml#normal`, and the graph's own
//! name loads its `color`, or its only output.

use image::{RgbaImage, imageops::FilterType};
use serde::{Deserialize, Serialize};

use super::{
    CompileContext, ContentError, Importer,
    ktx::{self, Rgba8},
    material::ContextFunctions,
    redirect_parts,
};
use crate::{
    Texture, TextureData, TextureFormat,
    graph::{self, BakePlan, Constant, Field, FunctionGraphs, GraphError, Library, MaterialGraph, PlannedTexture, TextureSettings},
};

/// The registry's folder of baked textures in the output: texture
/// `<key>` is `@textures/<key>.ktx2`.
pub const TEXTURES: &str = "@textures";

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

/// A texture graph: planned, each output baked into the registry, and its
/// own output a redirect there. The pictures it reads are read through
/// `cx` (so a change to one rebuilds it).
fn compile_graph(text: &str, cx: &CompileContext) -> Result<Vec<u8>, ContentError> {
    let pictures = |path: &str| cx.read(path).map_err(|err| err.to_string()).and_then(|bytes| picture_field(&bytes));
    let plan = plan_texture_graph(text, &Library::new(ContextFunctions(cx)), &[], &pictures)?;
    let mut parts = Vec::new();
    for baked in bake_plan(&plan)? {
        let path = format!("{TEXTURES}/{}.ktx2", baked.key);
        let TextureSettings { width, height, srgb, .. } = baked.settings;
        cx.share(&path, ktx::write(&Rgba8 { width, height, srgb, levels: baked.data.levels })?)?;
        parts.push((baked.name, path));
    }
    let whole = whole(plan.textures()).map(|k| parts[k].1.clone());
    Ok(redirect_parts(whole.as_deref(), &parts))
}

/// Which of a graph's textures its own name loads: `color`, or its only
/// one (`None`: name one, `#albedo`).
pub fn whole(textures: &[PlannedTexture]) -> Option<usize> {
    textures.iter().position(|t| t.name == "color").or((textures.len() == 1).then_some(0))
}

/// A texture graph's text, parsed, checked and planned (its functions
/// from `functions`, `values` for its parameters, its pictures read by
/// `pictures`); not a texture graph (another domain) is an error.
pub fn plan_texture_graph(
    text: &str,
    functions: &dyn FunctionGraphs,
    values: &[(String, Constant)],
    pictures: &dyn Fn(&str) -> Result<Field, String>,
) -> Result<BakePlan, ContentError> {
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
    graph::plan_bake(&graph, functions, values, pictures).map_err(broken)
}

/// One of a texture graph's outputs, baked: its name, the texture, its
/// texels (its smaller levels too if its settings say), its settings, and
/// its key.
pub struct BakedTexture {
    pub name: String,
    pub texture: Texture,
    pub data: TextureData,
    pub settings: TextureSettings,
    pub key: String,
}

/// Bake `plan` (its blocks stepped once): a texture per output, in
/// [`BakePlan::textures`]' order.
pub fn bake_plan(plan: &BakePlan) -> Result<Vec<BakedTexture>, ContentError> {
    let baked = plan.bake().map_err(ContentError::Invalid)?;
    textures_of(plan, baked)
}

/// `plan`'s outputs as textures, from what [`BakePlan::bake`] (or
/// [`BakePlan::bake_all`]'s `textures`) gave.
pub fn textures_of(plan: &BakePlan, baked: Vec<Vec<u8>>) -> Result<Vec<BakedTexture>, ContentError> {
    plan.textures()
        .iter()
        .zip(baked)
        .map(|(planned, texels)| {
            let settings = planned.settings;
            let TextureSettings { width, height, srgb, mips } = settings;
            let image = RgbaImage::from_raw(width, height, texels)
                .ok_or_else(|| ContentError::Invalid(format!("`{}`: baked the wrong size", planned.name)))?;
            let levels = mip_levels(image, mips);
            let format = if srgb { TextureFormat::Rgba8UnormSrgb } else { TextureFormat::Rgba8Unorm };
            let texture = Texture::d2(format, width, height, levels.len() as u32);
            Ok(BakedTexture { name: planned.name.clone(), texture, data: TextureData { levels }, settings, key: planned.key() })
        })
        .collect()
}

/// A picture's texels as a texture graph reads them: RGBA, the colour
/// decoded from sRGB to linear (as a shader sampling it would get).
pub fn picture_field(bytes: &[u8]) -> Result<Field, String> {
    let image = image::load_from_memory(bytes).map_err(|err| err.to_string())?.to_rgba8();
    let (width, height) = image.dimensions();
    let data: Vec<f32> = image
        .pixels()
        .flat_map(|p| {
            let [r, g, b, a] = p.0.map(|c| c as f32 / 255.0);
            [graph::srgb_to_linear(r), graph::srgb_to_linear(g), graph::srgb_to_linear(b), a]
        })
        .collect();
    Ok(Field { ty: graph::Type::Vec4, width, height, data: data.into() })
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

//! [`Font`]: an MSDF font's front end (metrics), and its atlas texels.

use std::collections::BTreeMap;

use okami_block::Tag;
use okami_core::{FontAtlas, Glyph};

use crate::{Asset, LoadRequest, Loaded, Release, Texture, TextureFormat};

/// A font as everyone sees it: what's needed to lay text out, and the
/// atlas's size. No texels.
#[derive(Debug, Clone, PartialEq)]
pub struct Font {
    /// The atlas, in texels.
    pub width: u32,
    pub height: u32,
    /// Distance range encoded in the atlas, in atlas texels.
    pub px_range: f32,
    /// Baseline-to-baseline distance, in ems.
    pub line_height: f32,
    /// The characters it has.
    pub glyphs: BTreeMap<char, Glyph>,
}

/// A font's atlas texels: RGBA8, linear, rows top-down. Mailed once, in
/// [`Loaded<Font>`](crate::Loaded).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontData {
    pub pixels: Vec<u8>,
}

impl Font {
    /// An atlas split into front end and texels.
    pub fn split(atlas: FontAtlas) -> (Self, FontData) {
        let FontAtlas { width, height, pixels, px_range, line_height, glyphs } = atlas;
        (Self { width, height, px_range, line_height, glyphs }, FontData { pixels })
    }

    /// The atlas as a texture (linear RGBA8, one mip).
    pub fn atlas(&self) -> Texture {
        Texture::d2(TextureFormat::Rgba8Unorm, self.width, self.height, 1)
    }

    /// Why `data` can't be drawn as this font, if it can't (the same
    /// checks as [`FontAtlas::check`]).
    pub fn check(&self, data: &FontData) -> Result<(), String> {
        // Builds a FontAtlas only to share its checks: fonts load rarely.
        FontAtlas {
            width: self.width,
            height: self.height,
            pixels: data.pixels.clone(),
            px_range: self.px_range,
            line_height: self.line_height,
            glyphs: self.glyphs.clone(),
        }
        .check()
    }
}

impl Asset for Font {
    type Data = FontData;
    const KIND: &'static str = "font";
    const LOAD: Tag<LoadRequest<Self>> = Tag::named("okami_asset::font::load");
    const LOADED: Tag<Loaded<Self>> = Tag::named("okami_asset::font::loaded");
    const RELEASE: Tag<Release<Self>> = Tag::named("okami_asset::font::release");
}

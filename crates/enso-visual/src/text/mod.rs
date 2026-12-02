//! Text: strings drawn in the scene as one quad per glyph, shaded from a
//! multi-channel signed distance field (MSDF) atlas.
//!
//! An MSDF atlas stores, per texel, the distance to the glyph's outline
//! (in three channels, which keeps corners sharp). The shader turns that
//! distance into coverage, so text stays crisp at any size and angle, and
//! outlines, glows and weights are shader maths.
//!
//! * A font's atlas ([`FontAtlas`]) is built ahead of time by
//!   `enso-content` (its font importer, or `enso_content::font::build_atlas`);
//!   [`FontDesc`] → [`Renderer::create_font`](crate::Renderer::create_font)
//!   uploads it.
//! * Text shaders are written against [`PRELUDE`]; materials and named
//!   parameters work as for meshes.
//! * An object's text is a [`TextDraw`] (how it looks,
//!   a component) and its string ([`TextString`](crate::TextString)),
//!   laid out each frame.
//!
//! Layout is simple: lines split on `\n`, aligned per [`TextAlign`], no
//! kerning or complex-script shaping (yet).

mod font;
mod renderer;

use glam::Vec4;

pub use enso_core::{FontAtlas, Glyph};
pub(crate) use font::FontLayout;
pub(crate) use renderer::TextRenderer;

use crate::{FontId, MaterialId};

/// The WGSL contract prepended to every text shader (after the globals and
/// material declarations).
pub const PRELUDE: &str = include_str!("prelude.wgsl");

/// A font to upload: its (prebuilt) MSDF atlas.
#[derive(Debug, Clone, Copy)]
pub struct FontDesc<'a> {
    pub label: &'a str,
    pub atlas: &'a FontAtlas,
}

impl<'a> FontDesc<'a> {
    pub fn new(label: &'a str, atlas: &'a FontAtlas) -> Self {
        Self { label, atlas }
    }
}

/// Horizontal alignment of each line around the text's origin.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
}

/// How an object's text looks (a component of the scene); what it says is
/// its [`TextString`](crate::TextString).
/// The object's transform places it: the origin is the first line's
/// baseline, at the alignment point; text runs along +X with +Y up. Its
/// glyphs reach the shader as `GlyphIn` (see [`PRELUDE`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextDraw {
    pub font: FontId,
    /// Must use a text shader ([`TextShaderId`](crate::TextShaderId)).
    pub material: MaterialId,
    pub color: Vec4,
    /// Height of one em, in world units.
    pub size: f32,
    pub align: TextAlign,
}

impl TextDraw {
    pub fn new(font: FontId, material: MaterialId) -> Self {
        Self { font, material, color: Vec4::ONE, size: 1.0, align: TextAlign::Left }
    }
    pub fn with_color(mut self, color: Vec4) -> Self {
        self.color = color;
        self
    }
    pub fn with_size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }
    pub fn with_align(mut self, align: TextAlign) -> Self {
        self.align = align;
        self
    }
}

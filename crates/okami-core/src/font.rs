//! A font's MSDF atlas, as plain data: what `okami-content` builds from a
//! `.ttf`/`.otf` file (at build time) and `okami-visual` draws text with.
//!
//! An MSDF (multi-channel signed distance field) atlas stores, per texel,
//! the distance to a glyph's outline, so text stays crisp at any size and
//! outlines and glows are shader maths. Glyph metrics are in **ems** (1.0 =
//! the font's em size); the renderer scales them to world units.

use std::collections::BTreeMap;

/// One character's metrics and where it is in the atlas.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Glyph {
    /// Horizontal distance to the next glyph, in ems.
    pub advance: f32,
    /// The quad to draw, in ems relative to the pen position on the
    /// baseline: `[x0, y0, x1, y1]` (y up). `None` for blank glyphs (space).
    pub plane: Option<[f32; 4]>,
    /// The quad's texture coordinates in the atlas: `[u0, v0, u1, v1]`
    /// with v0 at the *top* edge.
    pub uv: [f32; 4],
}

/// A font's MSDF atlas and everything needed to lay text out.
#[derive(Debug, Clone, PartialEq)]
pub struct FontAtlas {
    pub width: u32,
    pub height: u32,
    /// RGBA8, rows top-down, linear (distances, not colours).
    pub pixels: Vec<u8>,
    /// Distance range encoded in the atlas, in atlas pixels.
    pub px_range: f32,
    /// Baseline-to-baseline distance, in ems.
    pub line_height: f32,
    /// The characters it has. Sorted, so the same font always serialises
    /// the same way.
    pub glyphs: BTreeMap<char, Glyph>,
}

impl FontAtlas {
    /// Why it can't be drawn, if it can't: pixels of the wrong size, a
    /// distance range that isn't positive, texture coordinates outside the
    /// atlas.
    pub fn check(&self) -> Result<(), String> {
        let expected = self.width as usize * self.height as usize * 4;
        if self.width == 0 || self.height == 0 || self.pixels.len() != expected {
            return Err(format!(
                "{}×{} atlas with {} bytes of pixels (expected {expected})",
                self.width,
                self.height,
                self.pixels.len()
            ));
        }
        if !(self.px_range > 0.0 && self.line_height.is_finite()) {
            return Err(format!("distance range {} must be positive", self.px_range));
        }
        if let Some((c, _)) = self.glyphs.iter().find(|(_, g)| g.uv.iter().any(|v| !(0.0..=1.0).contains(v))) {
            return Err(format!("glyph {c:?} lies outside the atlas"));
        }
        Ok(())
    }
}

//! Fonts: `ttf` and `otf` files become MSDF atlases (an [`FontAtlas`],
//! drawn by enso-visual's text renderer), stored as a KTX2 texture with the
//! glyph metrics in its key/value data.
//!
//! ```toml
//! # fonts.toml (a folder's defaults) or name.ttf.toml (one file's)
//! chars = " !\"#$%..."   # the characters to put in the atlas (default: DEFAULT_CHARS)
//! glyph_px = 48.0        # atlas pixels per em: sharper corners up close, bigger atlas
//! range_px = 6.0         # distance range around outlines: how far outlines and glows reach
//! ```
//!
//! **Font caveat:** the distance-field generator (`fdsm`) does not handle
//! glyphs whose outlines *overlap* (common in fonts exported straight from
//! a variable-font source, e.g. Inter): they show small spikes where
//! strokes join. Prefer fonts with overlaps removed (most "static" builds,
//! e.g. Noto Sans).

use std::collections::BTreeMap;

use enso_asset::{Font, FontData};
use enso_core::{FontAtlas, Glyph};
use fdsm::{
    bezier::{Point, Segment, scanline::FillRule},
    correct_error::{ErrorCorrectionConfig, correct_error_msdf},
    generate::generate_msdf,
    render::correct_sign_msdf,
    shape::{Contour, Shape},
};
use image::{DynamicImage, Rgb32FImage, RgbImage};
use serde::{Deserialize, Serialize};

use enso_protocol::content::{PropertyEditor, PropertySchema};

use crate::{
    ContentError, Importer, PropertiesExt, infer_properties,
    ktx::{self, Rgba8},
};

/// Printable ASCII plus a few symbols handy for music. Characters a font
/// lacks are skipped.
pub const DEFAULT_CHARS: &str = concat!(
    " !\"#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\]^_`abcdefghijklmnopqrstuvwxyz{|}~",
    "♯♭♮°·•–—…‘’“”"
);

/// The KTX2 metadata key holding the glyph metrics (TOML).
const METRICS_KEY: &str = "enso.font";
/// Width of the atlas texture; its height grows to fit.
const ATLAS_WIDTH: u32 = 1024;
/// Space between glyphs in the atlas, so linear filtering never mixes neighbours.
const PADDING: u32 = 1;

/// Fonts: see the [module docs](self).
pub struct FontImporter;

/// How a font's atlas is built.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FontParams {
    /// Characters to put in the atlas.
    pub chars: String,
    /// Atlas pixels per em. Higher = sharper corners up close, bigger atlas.
    pub glyph_px: f64,
    /// Distance range around each outline, in atlas pixels. Limits how far
    /// outlines and glows can reach.
    pub range_px: f64,
}

impl Default for FontParams {
    fn default() -> Self {
        Self { chars: DEFAULT_CHARS.to_owned(), glyph_px: 48.0, range_px: 6.0 }
    }
}

impl Importer for FontImporter {
    type Params = FontParams;
    type Asset = Font;

    const KIND: &'static str = "font";
    const CONFIG: &'static str = "fonts.toml";
    const EXTENSIONS: &'static [&'static str] = &["ttf", "otf"];
    const OUTPUT: &'static str = "ktx2";
    const VERSION: u32 = 1;

    fn properties() -> Vec<PropertySchema> {
        infer_properties(&FontParams::default())
            .doc("chars", "Characters to put in the atlas. Characters the font lacks are skipped.")
            .doc("glyph_px", "Atlas pixels per em. Higher: sharper corners up close, bigger atlas.")
            .doc("range_px", "Distance range around each outline, in atlas pixels: how far outlines and glows can reach.")
            .editor("chars", PropertyEditor::Text { multiline: true })
            .editor("glyph_px", PropertyEditor::Float { min: Some(8.0), max: Some(256.0) })
            .editor("range_px", PropertyEditor::Float { min: Some(1.0), max: Some(32.0) })
    }

    fn compile(source: &[u8], params: &FontParams) -> Result<Vec<u8>, ContentError> {
        let atlas = build_atlas(source, params)?;
        let image = Rgba8 { width: atlas.width, height: atlas.height, srgb: false, levels: vec![atlas.pixels] };
        let metrics = Metrics {
            px_range: atlas.px_range,
            line_height: atlas.line_height,
            glyphs: atlas
                .glyphs
                .into_iter()
                .map(|(c, g)| GlyphEntry { char: c, advance: g.advance, plane: g.plane, uv: g.uv })
                .collect(),
        };
        let metrics = toml::to_string(&metrics).map_err(|err| ContentError::Invalid(err.to_string()))?;
        ktx::write_with(&image, &BTreeMap::from([(METRICS_KEY.to_owned(), metrics.into_bytes())]))
    }

    /// The glyph metrics (front end) and the atlas texels (data), checked.
    fn load(compiled: &[u8]) -> Result<(Font, FontData), ContentError> {
        let (image, metadata) = ktx::read_with(compiled)?;
        let metrics = metadata
            .get(METRICS_KEY)
            .ok_or_else(|| ContentError::Invalid("a texture, but not a font atlas (no glyph metrics)".into()))?;
        let metrics: Metrics = std::str::from_utf8(metrics)
            .map_err(|err| err.to_string())
            .and_then(|text| toml::from_str(text).map_err(|err| err.to_string()))
            .map_err(|err| ContentError::Invalid(format!("font atlas metrics: {err}")))?;
        let Rgba8 { width, height, mut levels, .. } = image;
        let atlas = FontAtlas {
            width,
            height,
            pixels: levels.swap_remove(0),
            px_range: metrics.px_range,
            line_height: metrics.line_height,
            glyphs: metrics.glyphs.into_iter().map(|g| (g.char, Glyph { advance: g.advance, plane: g.plane, uv: g.uv })).collect(),
        };
        atlas.check().map_err(ContentError::Invalid)?;
        Ok(Font::split(atlas))
    }
}

/// The glyph metrics, as stored in the KTX2 file.
#[derive(Serialize, Deserialize)]
struct Metrics {
    px_range: f32,
    line_height: f32,
    glyphs: Vec<GlyphEntry>,
}

#[derive(Serialize, Deserialize)]
struct GlyphEntry {
    char: char,
    advance: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    plane: Option<[f32; 4]>,
    uv: [f32; 4],
}

/// Build an MSDF atlas for `params.chars` from a TrueType/OpenType font's
/// bytes. CPU work: tens of milliseconds for a few hundred glyphs.
pub fn build_atlas(font: &[u8], params: &FontParams) -> Result<FontAtlas, ContentError> {
    let face = ttf_parser::Face::parse(font, 0).map_err(|e| ContentError::Invalid(format!("not a font: {e}")))?;
    if !(params.glyph_px > 0.0 && params.range_px > 0.0) {
        return Err(ContentError::Invalid("glyph_px and range_px must be positive".into()));
    }
    let units_per_em = f64::from(face.units_per_em());
    let scale = params.glyph_px / units_per_em; // atlas pixels per font unit
    let range = params.range_px;

    // Generate every glyph's bitmap first, then pack them.
    let mut bitmaps: Vec<(char, RgbImage, [f32; 4])> = Vec::new();
    let mut glyphs = BTreeMap::new();
    for c in params.chars.chars() {
        if glyphs.contains_key(&c) {
            continue;
        }
        let Some(id) = face.glyph_index(c) else { continue };
        let advance = face.glyph_hor_advance(id).map_or(0.0, |a| f64::from(a) / units_per_em) as f32;
        let blank = Glyph { advance, plane: None, uv: [0.0; 4] };

        let Some(bbox) = face.glyph_bounding_box(id) else {
            glyphs.insert(c, blank); // e.g. space: advance only
            continue;
        };
        let (x_min, y_min, y_max) = (f64::from(bbox.x_min), f64::from(bbox.y_min), f64::from(bbox.y_max));
        let width = ((f64::from(bbox.x_max) - x_min) * scale + 2.0 * range).ceil() as u32;
        let height = ((y_max - y_min) * scale + 2.0 * range).ceil() as u32;

        // Outline -> fdsm shape in bitmap pixels, keeping the font's y-up
        // orientation: mirroring the outline here would reverse its
        // winding and break the distance field at corners. The finished
        // bitmap is flipped instead.
        let mut builder = ShapeBuilder::new(move |x, y| {
            Point::new((f64::from(x) - x_min) * scale + range, (f64::from(y) - y_min) * scale + range)
        });
        face.outline_glyph(id, &mut builder);
        let shape = builder.finish();
        if shape.contours.is_empty() {
            glyphs.insert(c, blank);
            continue;
        }

        let colored = Shape::edge_coloring_simple(shape, 0.03, 0x5eed);
        let prepared = colored.prepare();
        // Generated in f32 so the error-correction pass can run: it
        // removes the stray spikes plain MSDF can leave at sharp corners.
        let mut field = Rgb32FImage::new(width, height);
        generate_msdf(&prepared, range, &mut field);
        correct_sign_msdf(&mut field, &prepared, FillRule::Nonzero);
        correct_error_msdf(&mut field, &colored, &prepared, range, &ErrorCorrectionConfig::default());
        // Rows were generated bottom-up (y up); the atlas is top-down.
        let bitmap: RgbImage = image::imageops::flip_vertical(&DynamicImage::ImageRgb32F(field).to_rgb8());

        // The bitmap covers the glyph's box plus `range` pixels of margin.
        let em = |px: f64| (px / params.glyph_px) as f32;
        let x0 = (x_min / units_per_em) as f32 - em(range);
        let top = (y_max / units_per_em) as f32 + em(range);
        let plane = [x0, top - em(f64::from(height)), x0 + em(f64::from(width)), top];

        glyphs.insert(c, Glyph { advance, plane: Some(plane), uv: [0.0; 4] });
        bitmaps.push((c, bitmap, plane));
    }

    // Shelf packing: left to right in rows, tallest first so rows are tight.
    bitmaps.sort_by_key(|(_, b, _)| std::cmp::Reverse(b.height()));
    let mut placements = Vec::with_capacity(bitmaps.len());
    let (mut x, mut y, mut row_height) = (PADDING, PADDING, 0);
    for (_, bitmap, _) in &bitmaps {
        if x + bitmap.width() + PADDING > ATLAS_WIDTH {
            x = PADDING;
            y += row_height + PADDING;
            row_height = 0;
        }
        placements.push((x, y));
        x += bitmap.width() + PADDING;
        row_height = row_height.max(bitmap.height());
    }
    let height = (y + row_height + PADDING).next_power_of_two().max(4);

    let mut pixels = vec![0u8; (ATLAS_WIDTH * height * 4) as usize];
    for ((c, bitmap, _), (px, py)) in bitmaps.iter().zip(&placements) {
        for (bx, by, rgb) in bitmap.enumerate_pixels() {
            let i = (((py + by) * ATLAS_WIDTH + px + bx) * 4) as usize;
            pixels[i..i + 3].copy_from_slice(&rgb.0);
            pixels[i + 3] = 255;
        }
        let (w, h) = (ATLAS_WIDTH as f32, height as f32);
        glyphs.get_mut(c).expect("inserted above").uv = [
            *px as f32 / w,
            *py as f32 / h,
            (px + bitmap.width()) as f32 / w,
            (py + bitmap.height()) as f32 / h,
        ];
    }

    let line_height = f64::from(face.ascender() - face.descender() + face.line_gap()) / units_per_em;
    Ok(FontAtlas {
        width: ATLAS_WIDTH,
        height,
        pixels,
        px_range: range as f32,
        line_height: line_height as f32,
        glyphs,
    })
}

/// Collects ttf-parser outline commands into an fdsm shape, mapping each
/// point from font units to bitmap pixels.
struct ShapeBuilder<F> {
    map: F,
    contours: Vec<Contour>,
    current: Contour,
    start: Point,
    last: Point,
}

impl<F: Fn(f32, f32) -> Point> ShapeBuilder<F> {
    fn new(map: F) -> Self {
        let origin = Point::new(0.0, 0.0);
        Self { map, contours: Vec::new(), current: Contour::default(), start: origin, last: origin }
    }

    fn end_contour(&mut self) {
        if self.last != self.start {
            self.current.segments.push(Segment::line(self.last, self.start));
        }
        let contour = std::mem::take(&mut self.current);
        if !contour.segments.is_empty() {
            self.contours.push(contour);
        }
        self.last = self.start;
    }

    fn finish(mut self) -> Shape<Contour> {
        self.end_contour();
        Shape { contours: self.contours }
    }
}

impl<F: Fn(f32, f32) -> Point> ttf_parser::OutlineBuilder for ShapeBuilder<F> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.end_contour();
        self.start = (self.map)(x, y);
        self.last = self.start;
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let p = (self.map)(x, y);
        self.current.segments.push(Segment::line(self.last, p));
        self.last = p;
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let p = (self.map)(x, y);
        self.current.segments.push(Segment::quad(self.last, (self.map)(x1, y1), p));
        self.last = p;
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let p = (self.map)(x, y);
        self.current.segments.push(Segment::cubic(self.last, (self.map)(x1, y1), (self.map)(x2, y2), p));
        self.last = p;
    }
    fn close(&mut self) {
        self.end_contour();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTO_SANS: &[u8] = include_bytes!("../../enso-visual/examples/fonts/NotoSans-Regular.ttf");

    fn params(chars: &str) -> FontParams {
        FontParams { chars: chars.into(), ..Default::default() }
    }

    #[test]
    fn builds_glyphs_and_blank_space() {
        let atlas = build_atlas(NOTO_SANS, &params("AVa ?")).unwrap();
        atlas.check().unwrap();
        let a = atlas.glyphs[&'A'];
        let space = atlas.glyphs[&' '];
        assert!(a.plane.is_some() && a.advance > 0.4 && a.advance < 1.0, "{a:?}");
        assert!(space.plane.is_none() && space.advance > 0.1, "{space:?}");
        // Inside the glyph the median distance is > 0.5 (inside); at the
        // padded corner it is < 0.5 (outside).
        let [u0, v0, u1, v1] = a.uv;
        let texel = |u: f32, v: f32| {
            let (x, y) = ((u * atlas.width as f32) as u32, (v * atlas.height as f32) as u32);
            let i = ((y * atlas.width + x) * 4) as usize;
            let mut rgb = [atlas.pixels[i], atlas.pixels[i + 1], atlas.pixels[i + 2]];
            rgb.sort();
            rgb[1]
        };
        assert!(texel(u0 + 0.001, v0 + 0.001) < 128);
        // The A's crossbar: a little below the middle of its box.
        assert!(texel((u0 + u1) / 2.0, v0 + (v1 - v0) * 0.6) > 128);
    }

    #[test]
    fn compiles_to_ktx2_and_loads_back_exactly() {
        let params = params("Hello, \"world\" \\ ♭");
        let compiled = FontImporter::compile(NOTO_SANS, &params).unwrap();
        let loaded = FontImporter::load(&compiled).unwrap();
        assert_eq!(loaded, Font::split(build_atlas(NOTO_SANS, &params).unwrap()));
        // A plain texture viewer sees an ordinary (linear) RGBA texture.
        let texture = ktx::read(&compiled).unwrap();
        assert_eq!((texture.width, texture.srgb), (1024, false));
    }

    #[test]
    fn refuses_what_is_not_a_font() {
        assert!(FontImporter::compile(b"not a font", &FontParams::default()).is_err());
        let texture = ktx::write(&Rgba8 { width: 1, height: 1, srgb: false, levels: vec![vec![0; 4]] }).unwrap();
        assert!(FontImporter::load(&texture).unwrap_err().to_string().contains("not a font atlas"));
    }
}

//! What enso's graph views share: the workstream viewer ([`GraphView`]),
//! drawn by hand in an `egui::Scene`, and the material graph
//! ([`MaterialGraphView`]), drawn by egui-snarl. Both zoom by transforming
//! a layer, so both draw their text with [`CanvasText`]; both draw nodes
//! that look alike (the sizes below) and colour wires by type.
//!
//! [`GraphView`]: crate::GraphView
//! [`MaterialGraphView`]: crate::MaterialGraphView

use egui::{
    Align2, Color32, FontId, Pos2, Rect, Shape, Stroke, Ui, Vec2,
    emath::TSTransform,
    epaint::{CubicBezierShape, Hsva},
    vec2,
};

/// A node's title.
pub const TITLE_SIZE: f32 = 14.0;
/// The line under a node's title (its type, its op).
pub const SUBTITLE_SIZE: f32 = 11.0;
/// A pin's name.
pub const PIN_LABEL_SIZE: f32 = 12.0;
/// A pin's radius.
pub const PIN_RADIUS: f32 = 4.5;
/// A node's corners.
pub const NODE_ROUNDING: f32 = 5.0;
/// Space inside a node's edges.
pub const PAD: f32 = 8.0;

/// From a pin's centre (on the node's edge) to its label; also how far a
/// node's title is indented, so the title and the pin labels line up.
pub const NODE_INSET: f32 = 10.0;
/// From a node's top to its title's.
pub const TITLE_TOP: f32 = 5.0;
/// From the title's top to the subtitle's.
pub const SUBTITLE_TOP: f32 = 17.0;
/// From a node's top to its first pin row.
pub const HEADER_HEIGHT: f32 = 38.0;
/// A pin row's height.
pub const ROW_HEIGHT: f32 = 18.0;

/// A node's box, painted (a view that lays out its own nodes): the same
/// look as [`node_frame`].
pub fn paint_node(painter: &egui::Painter, rect: Rect, visuals: &egui::Visuals, stroke: Stroke) {
    painter.rect(rect, NODE_ROUNDING, visuals.window_fill, stroke, egui::StrokeKind::Inside);
}

/// A node's box as a frame (a view whose nodes are laid out by egui, such
/// as egui-snarl's): window colour, outline, rounded, no shadow; content
/// inset by [`NODE_INSET`] at the sides (so pins on the edge have their
/// labels where [`paint_node`] views put them) and [`TITLE_TOP`] above.
pub fn node_frame(visuals: &egui::Visuals, stroke: Stroke) -> egui::Frame {
    egui::Frame::new()
        .fill(visuals.window_fill)
        .stroke(stroke)
        .corner_radius(NODE_ROUNDING as u8)
        .inner_margin(egui::Margin { left: NODE_INSET as i8, right: NODE_INSET as i8, top: TITLE_TOP as i8, bottom: 6 })
}

/// A node's header: its icon and title, and under it a smaller, dimmer
/// subtitle (the workstream viewer: `MIDI in` over `MidiFilter · #3`; the
/// material graph: `mul` over `base · per pixel`).
pub struct NodeHeader<'a> {
    pub icon: char,
    pub title: &'a str,
    pub subtitle: &'a str,
}

impl NodeHeader<'_> {
    fn title_text(&self) -> String {
        format!("{} {}", self.icon, self.title)
    }

    /// Its size at zoom 1, from the title's top to the first pin row.
    pub fn size(&self, painter: &egui::Painter) -> Vec2 {
        let width =
            |text: String, size: f32| painter.layout_no_wrap(text, FontId::proportional(size), Color32::WHITE).size().x;
        let w = width(self.title_text(), TITLE_SIZE).max(width(self.subtitle.to_owned(), SUBTITLE_SIZE));
        vec2(w, HEADER_HEIGHT - TITLE_TOP - 4.0)
    }

    /// Draw it, the title's top left at `at` (a node's top left +
    /// (`NODE_INSET`, `TITLE_TOP`)).
    pub fn draw(&self, words: &CanvasText, at: Pos2, text: Color32, weak: Color32) {
        words.text(at, Align2::LEFT_TOP, self.title_text(), FontId::proportional(TITLE_SIZE), text);
        if !self.subtitle.is_empty() {
            words.text(
                at + vec2(0.0, SUBTITLE_TOP),
                Align2::LEFT_TOP,
                self.subtitle,
                FontId::proportional(SUBTITLE_SIZE),
                weak,
            );
        }
    }
}

/// A node's frame: the window colour, outlined; `selected` in the
/// selection colour, `hovered` brighter.
pub fn node_stroke(visuals: &egui::Visuals, selected: bool, hovered: bool) -> Stroke {
    if selected {
        Stroke::new(2.5, visuals.selection.stroke.color)
    } else if hovered {
        visuals.widgets.hovered.bg_stroke
    } else {
        visuals.widgets.noninteractive.bg_stroke
    }
}

/// Text on the zoomable canvas, kept sharp at any zoom.
///
/// `egui::Scene` (and egui-snarl, which works the same way) zooms by
/// scaling the finished shapes of its layer, text included: glyphs
/// rasterised for zoom 1 get stretched (blurry zoomed in, smeared zoomed
/// out). So the canvas's text isn't drawn there. Each piece is laid out at
/// its *zoomed* size and placed through the scene's transform on a layer of
/// its own, with no transform, drawn right above the scene's: the glyphs
/// are rasterised for the pixels they cover.
///
/// Tiny text (zoomed far out) is still drawn, the old way: laid out at
/// zoom 1 on the scene's own layer and shrunk with it. Sharpness doesn't
/// matter at that size, and its proportions stay exact (rounding a
/// one-pixel font size would make it much wider or narrower).
pub struct CanvasText {
    painter: egui::Painter,
    /// The scene's own painter (transformed with it), for tiny text.
    scene: egui::Painter,
    /// Scene → screen (this frame's: the scene sets it before drawing).
    to_global: TSTransform,
}

impl CanvasText {
    /// For the scene whose content `scene` draws; `outer` is the layer the
    /// scene was shown in (the scene's layer is its sublayer; this one
    /// becomes the next, so it's drawn after it).
    pub fn new(scene: &Ui, outer: egui::LayerId) -> Self {
        let to_global = scene.ctx().layer_transform_to_global(scene.layer_id()).unwrap_or_default();
        Self::with_transform(scene, outer, to_global)
    }

    /// As [`new`](Self::new), with the scene's transform given (egui-snarl
    /// hands it to its viewer before drawing the nodes).
    pub fn with_transform(scene: &Ui, outer: egui::LayerId, to_global: TSTransform) -> Self {
        let ctx = scene.ctx();
        let layer = egui::LayerId::new(outer.order, scene.layer_id().id.with("enso-graph-text"));
        ctx.set_sublayer(outer, layer);
        let painter = egui::Painter::new(ctx.clone(), layer, to_global * scene.clip_rect());
        Self { painter, scene: scene.painter().clone(), to_global }
    }

    /// Like `Painter::text`, in scene coordinates.
    pub fn text(&self, pos: Pos2, align: Align2, text: impl ToString, font: FontId, color: Color32) {
        let size = font.size * self.to_global.scaling;
        if size < 6.0 {
            self.scene.text(pos, align, text, font, color);
            return;
        }
        // Whole points (halves when small), so zooming doesn't fill the
        // font atlas with a size per frame.
        let size = if size < 8.0 { (size * 2.0).round() / 2.0 } else { size.round() };
        self.painter.text(self.to_global * pos, align, text, FontId::new(size, font.family), color);
    }

    /// Room for `text` in `ui` (laid out at zoom 1, as the scene measures),
    /// drawn sharp; the rect it took.
    pub fn label(&self, ui: &mut Ui, text: &str, font: FontId, color: Color32) -> egui::Response {
        let size = ui.painter().layout_no_wrap(text.to_owned(), font.clone(), color).size();
        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
        self.text(rect.left_center(), Align2::LEFT_CENTER, text, font, color);
        response
    }
}

/// A wire from an output (`from`, leaving rightwards) to an input (`to`).
pub fn draw_curve(painter: &egui::Painter, from: Pos2, to: Pos2, stroke: Stroke, dashed: bool) {
    let dx = ((to.x - from.x).abs() * 0.5).max(40.0);
    let curve = CubicBezierShape::from_points_stroke(
        [from, from + vec2(dx, 0.0), to - vec2(dx, 0.0), to],
        false,
        Color32::TRANSPARENT,
        stroke,
    );
    if dashed {
        painter.extend(Shape::dashed_line(&curve.flatten(Some(0.5)), stroke, 6.0, 4.0));
    } else {
        painter.add(curve);
    }
}

/// A polyline, solid or dashed.
pub fn line(painter: &egui::Painter, points: &[Pos2], stroke: Stroke, dashed: bool) {
    if dashed {
        painter.extend(Shape::dashed_line(points, stroke, 4.0, 3.0));
    } else {
        painter.add(Shape::line(points.to_vec(), stroke));
    }
}

/// A stable colour per Rust type name, so links carrying the same type
/// look alike (the workstream viewer's; the material graph's types have
/// colours of their own, `material_graph::type_color`).
pub fn type_color(type_name: &str) -> Color32 {
    // FNV-1a: stable across runs and platforms.
    let hash = type_name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3));
    Hsva::new((hash % 360) as f32 / 360.0, 0.55, 0.9, 1.0).into()
}

/// A square of `size` around `center`.
pub fn square(center: Pos2, size: f32) -> Rect {
    Rect::from_center_size(center, Vec2::splat(size))
}

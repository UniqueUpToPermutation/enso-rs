//! The material inspector's **live preview**: frames of the material drawn
//! by the real renderer, from a process the extension runs beside the
//! inspector (`enso-material-preview`, crates/enso-preview). The engine
//! can't run in the webview (the webview draws with WebGL2; the renderer
//! needs wgpu's native backends, and threads), so it draws offscreen there
//! and streams JPEG frames; this side shows them, turns the camera, and
//! sends the parameter values edited in Bindings (the preview's only:
//! nothing is written to the file).
//!
//! The extension forwards the process's events as `preview { event }`
//! (plus its own `starting` and `stopped`), and this side's commands as
//! `preview { command }`. A frame is acknowledged (`frame`) once shown:
//! the process draws the next only then, so a slow or hidden view isn't
//! flooded.

use std::collections::BTreeMap;

use base64::Engine as _;
use egui::{RichText, TextureHandle, Ui};
use enso_protocol::material::InspectedParameter;
use serde::{Deserialize, Serialize};

/// What the extension says about the preview process.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PreviewEvent {
    /// The process was started (the first time, cargo builds it first).
    Starting,
    /// The material was (re)loaded, drawn as `domain` (`mesh`, `sky`, ...);
    /// a texture graph's `outputs` (their names).
    Loaded {
        domain: String,
        #[serde(default)]
        outputs: Vec<String>,
    },
    /// A frame: `jpeg`, base64.
    Frame { width: u32, height: u32, jpeg: String },
    /// Something went wrong (the last good material is still drawn).
    Error { message: String },
    /// The process ended: `message` if it failed (cargo's error).
    Stopped {
        #[serde(default)]
        message: Option<String>,
    },
    #[serde(other)]
    Unknown,
}

/// What this side asks of the preview process.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PreviewCommand {
    /// The last frame was shown: send the next.
    Frame,
    /// Draw with parameter `name` set to `value` (1 to 4 numbers).
    Set { name: String, value: Vec<f32> },
    /// Back to the file's value: `name`'s, or every one.
    Reset {
        #[serde(skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// Turn the camera (radians: around the vertical, up).
    Orbit { yaw: f32, pitch: f32 },
    /// The camera back where it started.
    Home,
    /// What to show: node `node`'s value (a material drawn with it as its
    /// colour; a texture graph's node's textures), or a texture graph's
    /// output `output` alone; neither: the material, or every output.
    Show {
        #[serde(skip_serializing_if = "Option::is_none")]
        output: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        node: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Status {
    Off,
    Starting,
    Running,
    Stopped(Option<String>),
}

/// What the preview shows (its dropdown).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Showing {
    /// The material; a texture graph's every output.
    #[default]
    All,
    /// A texture graph's output, alone.
    Output(String),
    /// A node (right-click, Preview), computed then: a material drawn with
    /// its value as its colour, or a texture graph's node baked on its own.
    Node(String),
}

/// Radians the camera turns per point dragged.
const TURN: f32 = 0.01;
/// The preview's side until it's sized ([`LivePreview::size_at_first`]),
/// and at least (points).
const SIDE: f32 = 280.0;
const MIN_SIDE: f32 = 120.0;
/// The preview's side at first: this share of the graph view's shorter
/// side.
pub const FIRST_SHARE: f32 = 0.3;
/// The resize grip's side.
const GRIP: f32 = 14.0;

/// A bottom corner of the square, with a resize grip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Corner {
    Left,
    Right,
}

fn grip_id(corner: Corner) -> egui::Id {
    egui::Id::unique(("material-preview-grip", corner))
}

/// What's wrong, over the bottom of the frame, on a dark band.
fn overlay(ui: &mut Ui, contents: impl FnOnce(&mut Ui)) {
    ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
        egui::Frame::new().fill(egui::Color32::from_black_alpha(190)).inner_margin(6).corner_radius(4).show(ui, |ui| {
            ui.set_width(ui.available_width());
            contents(ui);
        });
    });
}

/// The live preview's state: see the [module docs](self).
pub struct LivePreview {
    /// The inspector's floating window (a dropdown, resize grips), or
    /// (false) a square in the Properties tab, the selected node's
    /// ([`Self::embedded`]).
    window: bool,
    status: Status,
    /// The square's side (points), as resized.
    side: f32,
    /// Sized to the view it's shown over yet.
    sized: bool,
    /// Whether the window was drawn in the last update.
    drawn: bool,
    /// The last frame's bytes, not yet decoded (decoding needs the UI's
    /// context).
    jpeg: Option<Vec<u8>>,
    texture: Option<TextureHandle>,
    error: Option<String>,
    /// Parameter values set in Bindings, by name.
    values: BTreeMap<String, Vec<f32>>,
    /// A texture graph's outputs; what's shown (picked in the dropdown over
    /// the frame, or a node previewed from the graph); and what the process
    /// was last told to show.
    outputs: Vec<String>,
    showing: Showing,
    told: (Option<String>, Option<String>),
    commands: Vec<PreviewCommand>,
}

impl Default for LivePreview {
    fn default() -> Self {
        Self {
            window: true,
            status: Status::Off,
            side: SIDE,
            sized: false,
            drawn: false,
            jpeg: None,
            texture: None,
            error: None,
            values: BTreeMap::new(),
            outputs: Vec::new(),
            showing: Showing::All,
            told: (None, None),
            commands: Vec::new(),
        }
    }
}

impl LivePreview {
    /// A preview drawn in a square of the Properties tab (the selected
    /// node's): no dropdown (the extension says what it shows), no grips
    /// (as wide as the tab, [`Self::set_side`]).
    pub fn embedded() -> Self {
        Self { window: false, ..Self::default() }
    }

    /// The square's side (points), set by what it's in.
    pub fn set_side(&mut self, side: f32) {
        self.side = side;
    }

    /// An update begins: the window isn't drawn until [`Self::ui`] is.
    pub fn begin_update(&mut self) {
        self.drawn = false;
    }

    /// The first time it's shown, its side: [`FIRST_SHARE`] of `view`'s
    /// shorter side (the graph view's), so it starts small beside the
    /// graph whatever the panel's size; after that, as resized.
    pub fn size_at_first(&mut self, view: egui::Vec2) {
        if !std::mem::replace(&mut self.sized, true) {
            self.side = (view.x.min(view.y) * FIRST_SHARE).max(MIN_SIDE);
        }
    }

    /// The square's side (points), as last resized.
    pub fn side(&self) -> f32 {
        self.side
    }

    /// Whether the preview is shown (asked for, running or not).
    pub fn is_on(&self) -> bool {
        self.status != Status::Off
    }

    /// Asked for (the inspector tells the extension to start it).
    pub fn turn_on(&mut self) {
        self.status = Status::Starting;
        self.error = None;
    }

    /// Not shown any more (the inspector tells the extension to stop it).
    pub fn turn_off(&mut self) {
        self.status = Status::Off;
        self.jpeg = None;
    }

    pub fn receive(&mut self, event: PreviewEvent) {
        match event {
            PreviewEvent::Starting => {
                self.status = Status::Starting;
                self.error = None;
                // A new process knows nothing: the values set so far.
                for (name, value) in &self.values {
                    self.commands.push(PreviewCommand::Set { name: name.clone(), value: value.clone() });
                }
                self.told = (None, None);
                self.tell();
            }
            PreviewEvent::Loaded { outputs, .. } => {
                self.status = Status::Running;
                self.error = None;
                // An output gone (renamed in the file): all of them again
                // (as the process shows them).
                if matches!(&self.showing, Showing::Output(name) if !outputs.contains(name)) {
                    self.showing = Showing::All;
                }
                self.outputs = outputs;
                self.tell();
            }
            PreviewEvent::Frame { jpeg, .. } => match base64::engine::general_purpose::STANDARD.decode(jpeg) {
                Ok(bytes) => {
                    // Two frames between two updates: the first is never
                    // shown, but it was sent, so it's acknowledged too (the
                    // process keeps two in flight), if the window is drawn
                    // at all (else the process waits, as it should).
                    if self.jpeg.replace(bytes).is_some() && self.drawn {
                        self.commands.push(PreviewCommand::Frame);
                    }
                }
                Err(err) => {
                    self.error = Some(format!("a frame that isn't base64: {err}"));
                    self.commands.push(PreviewCommand::Frame);
                }
            },
            PreviewEvent::Error { message } => self.error = Some(message),
            PreviewEvent::Stopped { message } if self.status != Status::Off => {
                self.status = Status::Stopped(message);
            }
            PreviewEvent::Stopped { .. } | PreviewEvent::Unknown => {}
        }
    }

    /// Show `showing`: the whole, an output alone, or a node.
    pub fn show(&mut self, showing: Showing) {
        self.showing = showing;
        self.tell();
    }

    /// What's shown.
    pub fn showing(&self) -> &Showing {
        &self.showing
    }

    /// The process told what to show, if that changed.
    fn tell(&mut self) {
        let wanted = match &self.showing {
            Showing::All => (None, None),
            Showing::Output(name) => (Some(name.clone()), None),
            Showing::Node(node) => (None, Some(node.clone())),
        };
        if wanted != self.told {
            self.told = wanted.clone();
            let (output, node) = wanted;
            self.commands.push(PreviewCommand::Show { output, node });
        }
    }

    /// The commands to send since the last call.
    pub fn take_commands(&mut self) -> Vec<PreviewCommand> {
        std::mem::take(&mut self.commands)
    }

    /// The value set for parameter `name`, if one is.
    pub fn value(&self, name: &str) -> Option<&[f32]> {
        self.values.get(name).map(Vec::as_slice)
    }

    pub fn set(&mut self, name: &str, value: Vec<f32>) {
        self.values.insert(name.to_owned(), value.clone());
        self.commands.push(PreviewCommand::Set { name: name.to_owned(), value });
    }

    /// Back to the file's value: `name`'s, or (`None`) every one.
    pub fn reset(&mut self, name: Option<&str>) {
        match name {
            Some(name) => {
                self.values.remove(name);
            }
            None => self.values.clear(),
        }
        self.commands.push(PreviewCommand::Reset { name: name.map(str::to_owned) });
    }

    pub fn has_values(&self) -> bool {
        !self.values.is_empty()
    }

    /// The material changed: values for parameters it no longer has (or
    /// of another type now) are dropped.
    pub fn keep_parameters(&mut self, parameters: &[InspectedParameter]) {
        let gone: Vec<String> = self
            .values
            .iter()
            .filter(|(name, value)| {
                !parameters.iter().any(|p| p.name == **name && editable(&p.ty) == Some(value.len()))
            })
            .map(|(name, _)| name.clone())
            .collect();
        for name in gone {
            self.reset(Some(&name));
        }
    }

    /// The preview window's contents: one square, `side` points (resized
    /// from its bottom corners, up to `max_side`: [`Self::resize`]), the frame in it,
    /// and what's wrong over it. Returns whether "Start again" was
    /// clicked.
    pub fn ui(&mut self, ui: &mut Ui, max_side: f32) -> bool {
        self.drawn = true;
        self.decode(ui.ctx());
        let side = self.side.clamp(MIN_SIDE, max_side.max(MIN_SIDE));
        let (rect, response) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::click_and_drag());
        match &self.texture {
            Some(texture) => {
                egui::Image::new(egui::load::SizedTexture::new(texture.id(), rect.size())).paint_at(ui, rect);
            }
            None => {
                ui.painter().rect_filled(rect, 0.0, ui.visuals().extreme_bg_color);
            }
        }
        let drag = response.drag_delta();
        if drag != egui::Vec2::ZERO {
            self.commands.push(PreviewCommand::Orbit { yaw: -drag.x * TURN, pitch: drag.y * TURN });
        }
        if response.double_clicked() {
            self.commands.push(PreviewCommand::Home);
        }

        // What's wrong, over the frame.
        let mut again = false;
        let inner = egui::UiBuilder::new().max_rect(rect.shrink(6.0));
        // A child that takes no room: the square stays the window's size,
        // whatever's said (clipped to it).
        let mut over = ui.new_child(inner);
        over.set_clip_rect(rect.intersect(ui.clip_rect()));
        match &self.status {
            Status::Starting if self.texture.is_none() => {
                over.vertical_centered(|ui| {
                    ui.add_space(ui.available_height() / 2.0 - 24.0);
                    ui.spinner();
                    let text = RichText::new("Starting (the first time builds it: minutes)…").weak();
                    ui.add(egui::Label::new(text).wrap());
                });
            }
            Status::Stopped(message) => {
                overlay(&mut over, |ui| {
                    ui.colored_label(ui.visuals().warn_fg_color, "The preview stopped.");
                    if let Some(message) = message {
                        ui.add(egui::Label::new(RichText::new(message).monospace().small()).wrap());
                    }
                    again = ui.button("Start again").clicked();
                });
            }
            _ => {
                if let Some(error) = &self.error {
                    overlay(&mut over, |ui| {
                        ui.add(
                            egui::Label::new(RichText::new(error).color(ui.visuals().error_fg_color).small()).wrap(),
                        );
                    });
                }
            }
        }

        // What to look at: the material (a texture graph's outputs, or
        // one); a node previewed (from the graph's right-click menu).
        if self.window && self.status == Status::Running {
            let mut top = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(6.0)));
            top.set_clip_rect(rect.intersect(ui.clip_rect()));
            let mut chosen = self.showing.clone();
            let whole = if self.outputs.is_empty() { "Material" } else { "All outputs" };
            let text = match &chosen {
                Showing::All => whole.to_owned(),
                Showing::Output(name) => name.clone(),
                Showing::Node(node) => format!("Node: {node}"),
            };
            egui::ComboBox::from_id_salt("material-preview-output")
                .selected_text(text)
                .show_ui(&mut top, |ui| {
                    ui.selectable_value(&mut chosen, Showing::All, whole);
                    if self.outputs.len() > 1 {
                        for name in &self.outputs {
                            ui.selectable_value(&mut chosen, Showing::Output(name.clone()), name);
                        }
                    }
                })
                .response
                .on_hover_text(
                    "What the preview shows: the whole or one output. To see a node, right-click it in \
                     the graph, Preview (a material drawn with the node's value as its colour; a texture \
                     graph's node baked on its own)",
                );
            if chosen != self.showing {
                self.show(chosen);
            }
        }

        // The grips, in both bottom corners: held here, resized by
        // [`Self::resize`] before the window is laid out.
        if !self.window {
            return again;
        }
        let stroke = ui.visuals().widgets.noninteractive.fg_stroke;
        for corner in [Corner::Left, Corner::Right] {
            let (at, cursor, inward) = match corner {
                Corner::Left => (rect.left_bottom(), egui::CursorIcon::ResizeNeSw, 1.0),
                Corner::Right => (rect.right_bottom(), egui::CursorIcon::ResizeNwSe, -1.0),
            };
            let area = egui::Rect::from_two_pos(at, at + egui::vec2(inward * GRIP, -GRIP));
            let grip = ui.interact(area, grip_id(corner), egui::Sense::drag());
            if grip.hovered() || grip.dragged() {
                ui.ctx().set_cursor_icon(cursor);
            }
            for k in [4.0, 8.0] {
                let (a, b) = (egui::vec2(inward * (2.0 + k), -2.0), egui::vec2(inward * 2.0, -2.0 - k));
                ui.painter().line_segment([at + a, at + b], stroke);
            }
        }
        again
    }

    /// A grip held: the square resized by the pointer's pull (out of the
    /// corner: the mean of its two ways, so it stays square), up to
    /// `max_side`. Before the window is laid out, so it's laid out at the
    /// new size. Returns how much wider it got from the left grip: the
    /// window moves left as much (its right edge stays).
    pub fn resize(&mut self, ctx: &egui::Context, max_side: f32) -> f32 {
        let Some(corner) = [Corner::Left, Corner::Right].into_iter().find(|c| ctx.is_being_dragged(grip_id(*c))) else {
            return 0.0;
        };
        let pull = ctx.input(|i| i.pointer.delta());
        let out = match corner {
            Corner::Left => (pull.y - pull.x) / 2.0,
            Corner::Right => (pull.y + pull.x) / 2.0,
        };
        let before = self.side.clamp(MIN_SIDE, max_side.max(MIN_SIDE));
        self.side = (before + out).clamp(MIN_SIDE, max_side.max(MIN_SIDE));
        match corner {
            Corner::Left => self.side - before,
            Corner::Right => 0.0,
        }
    }

    /// The last frame received, into the texture; acknowledged (the
    /// process draws the next).
    fn decode(&mut self, ctx: &egui::Context) {
        let Some(bytes) = self.jpeg.take() else { return };
        match image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg) {
            Ok(frame) => {
                let rgb = frame.to_rgb8();
                let pixels = egui::ColorImage::from_rgb([rgb.width() as usize, rgb.height() as usize], rgb.as_raw());
                match &mut self.texture {
                    Some(texture) => texture.set(pixels, egui::TextureOptions::LINEAR),
                    None => {
                        self.texture = Some(ctx.load_texture("material-preview", pixels, egui::TextureOptions::LINEAR))
                    }
                }
            }
            Err(err) => self.error = Some(format!("a frame that isn't a JPEG: {err}")),
        }
        self.commands.push(PreviewCommand::Frame);
    }
}

/// How many numbers a parameter of type `ty` takes, if it can be edited
/// (a texture can't).
pub fn editable(ty: &str) -> Option<usize> {
    match ty {
        "f32" => Some(1),
        "vec2" => Some(2),
        "vec3" => Some(3),
        "vec4" => Some(4),
        _ => None,
    }
}

/// An editor for a parameter's value: a colour button for a vec3 or vec4
/// (linear, as materials take colours), then each number. Whether it changed.
pub fn value_editor(ui: &mut Ui, value: &mut [f32]) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        match value {
            [r, g, b] => {
                let mut rgb = [*r, *g, *b];
                if ui.color_edit_button_rgb(&mut rgb).changed() {
                    [*r, *g, *b] = rgb;
                    changed = true;
                }
            }
            [r, g, b, a] => {
                let mut rgba = [*r, *g, *b, *a];
                if ui.color_edit_button_rgba_unmultiplied(&mut rgba).changed() {
                    [*r, *g, *b, *a] = rgba;
                    changed = true;
                }
            }
            _ => {}
        }
        for x in value.iter_mut() {
            changed |= ui.add(egui::DragValue::new(x).speed(0.01).max_decimals(3)).changed();
        }
    });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jpeg() -> String {
        let image = image::RgbImage::from_pixel(8, 8, image::Rgb([200, 40, 40]));
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgb8(image)
            .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Jpeg)
            .unwrap();
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    fn event(json: &str) -> PreviewEvent {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn a_texture_graphs_outputs_are_picked_one_at_a_time() {
        let ctx = egui::Context::default();
        let mut live = LivePreview::default();
        live.turn_on();
        live.receive(event(r#"{"type":"loaded","domain":"texture","outputs":["albedo","normal"]}"#));
        assert_eq!(live.outputs, ["albedo", "normal"]);
        let show = |output: Option<&str>, node: Option<&str>| PreviewCommand::Show {
            output: output.map(str::to_owned),
            node: node.map(str::to_owned),
        };
        live.show(Showing::Output("normal".into()));
        live.show(Showing::Output("normal".into()));
        assert_eq!(live.take_commands(), [show(Some("normal"), None)]);
        assert_eq!(serde_json::to_string(&show(None, None)).unwrap(), r#"{"type":"show"}"#, "every one");
        // A new process is told again; a renamed output: all again.
        live.receive(PreviewEvent::Starting);
        assert_eq!(live.take_commands(), [show(Some("normal"), None)]);
        live.receive(event(r#"{"type":"loaded","domain":"texture","outputs":["albedo","bump"]}"#));
        assert_eq!(live.showing, Showing::All);
        assert_eq!(live.take_commands(), [show(None, None)]);
        // A node previewed, then another, then the whole again.
        live.show(Showing::Node("cells".into()));
        live.show(Showing::Node("grain".into()));
        live.show(Showing::All);
        assert_eq!(live.take_commands(), [show(None, Some("cells")), show(None, Some("grain")), show(None, None)]);
        // The dropdown is drawn (and asks nothing by itself).
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            live.ui(ui, 300.0);
        });
        out.textures_delta.clear();
        assert!(live.take_commands().is_empty());
    }

    #[test]
    fn a_frame_is_shown_then_acknowledged() {
        let ctx = egui::Context::default();
        let mut live = LivePreview::default();
        live.turn_on();
        live.receive(event(r#"{"type":"loaded","domain":"mesh"}"#));
        live.receive(PreviewEvent::Frame { width: 8, height: 8, jpeg: jpeg() });
        assert!(live.take_commands().is_empty(), "not shown yet");
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            live.ui(ui, 300.0);
        });
        out.textures_delta.clear();
        assert_eq!(live.texture.as_ref().map(|t| t.size()), Some([8, 8]));
        assert_eq!(live.take_commands(), [PreviewCommand::Frame]);
        assert_eq!(live.status, Status::Running);

        // A broken frame: said, and acknowledged all the same.
        live.receive(PreviewEvent::Frame { width: 8, height: 8, jpeg: "AAAA".into() });
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            live.ui(ui, 300.0);
        });
        out.textures_delta.clear();
        assert!(live.error.is_some());
        assert_eq!(live.take_commands(), [PreviewCommand::Frame]);
    }

    #[test]
    fn a_frame_replaced_unseen_is_acknowledged_only_while_drawn() {
        let ctx = egui::Context::default();
        let mut live = LivePreview::default();
        live.turn_on();
        let update = |live: &mut LivePreview, draw: bool| {
            live.begin_update();
            if draw {
                let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                    live.ui(ui, 300.0);
                });
                out.textures_delta.clear();
            }
        };
        update(&mut live, true);
        // Two between updates: the first acknowledged on arrival, the
        // second once shown.
        live.receive(PreviewEvent::Frame { width: 8, height: 8, jpeg: jpeg() });
        live.receive(PreviewEvent::Frame { width: 8, height: 8, jpeg: jpeg() });
        assert_eq!(live.take_commands(), [PreviewCommand::Frame]);
        update(&mut live, true);
        assert_eq!(live.take_commands(), [PreviewCommand::Frame]);
        // Not drawn (another tab): nothing, so the process waits.
        update(&mut live, false);
        live.receive(PreviewEvent::Frame { width: 8, height: 8, jpeg: jpeg() });
        live.receive(PreviewEvent::Frame { width: 8, height: 8, jpeg: jpeg() });
        assert!(live.take_commands().is_empty());
    }

    #[test]
    fn a_small_preview_is_square_whatever_it_says() {
        let ctx = egui::Context::default();
        let mut live = LivePreview { side: MIN_SIDE, ..LivePreview::default() };
        for status in [Status::Starting, Status::Stopped(Some("error: ".repeat(40)))] {
            live.status = status;
            live.error = Some("a long error ".repeat(20));
            let mut size = egui::Vec2::ZERO;
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                ui.vertical(|ui| {
                    live.ui(ui, 300.0);
                    size = ui.min_rect().size();
                });
            });
            out.textures_delta.clear();
            assert_eq!(size, egui::vec2(MIN_SIDE, MIN_SIDE), "{:?}", live.status);
        }
    }

    #[test]
    fn values_are_sent_again_to_a_new_process_and_dropped_with_their_parameter() {
        let mut live = LivePreview::default();
        live.turn_on();
        live.set("tint", vec![0.0, 1.0, 0.0]);
        live.set("rough", vec![0.5]);
        assert_eq!(live.take_commands().len(), 2);

        live.receive(event(r#"{"type":"stopped","message":"error: could not compile"}"#));
        assert_eq!(live.status, Status::Stopped(Some("error: could not compile".into())));
        live.receive(event(r#"{"type":"starting"}"#));
        let sent = live.take_commands();
        assert!(sent.contains(&PreviewCommand::Set { name: "tint".into(), value: vec![0.0, 1.0, 0.0] }));
        assert_eq!(sent.len(), 2);

        // `rough` is a vec2 now, `tint` gone.
        let rough: InspectedParameter =
            serde_json::from_str(r#"{"name":"rough","ty":"vec2","default":"[0.0, 0.0]","per":"material"}"#).unwrap();
        live.keep_parameters(&[rough]);
        assert!(!live.has_values());
        assert_eq!(live.take_commands().len(), 2);
        assert_eq!(serde_json::to_string(&PreviewCommand::Reset { name: None }).unwrap(), r#"{"type":"reset"}"#);
    }
}

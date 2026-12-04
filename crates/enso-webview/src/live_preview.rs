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
    /// The material was (re)loaded, drawn as `domain` (`mesh`, `sky`, ...).
    Loaded { domain: String },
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Status {
    Off,
    Starting,
    Running,
    Stopped(Option<String>),
}

/// Radians the camera turns per point dragged.
const TURN: f32 = 0.01;

/// The live preview's state: see the [module docs](self).
pub struct LivePreview {
    status: Status,
    domain: Option<String>,
    /// The last frame's bytes, not yet decoded (decoding needs the UI's
    /// context).
    jpeg: Option<Vec<u8>>,
    texture: Option<TextureHandle>,
    error: Option<String>,
    /// Parameter values set in Bindings, by name.
    values: BTreeMap<String, Vec<f32>>,
    commands: Vec<PreviewCommand>,
}

impl Default for LivePreview {
    fn default() -> Self {
        Self {
            status: Status::Off,
            domain: None,
            jpeg: None,
            texture: None,
            error: None,
            values: BTreeMap::new(),
            commands: Vec::new(),
        }
    }
}

impl LivePreview {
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
            }
            PreviewEvent::Loaded { domain } => {
                self.status = Status::Running;
                self.domain = Some(domain);
                self.error = None;
            }
            PreviewEvent::Frame { jpeg, .. } => match base64::engine::general_purpose::STANDARD.decode(jpeg) {
                Ok(bytes) => self.jpeg = Some(bytes),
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

    /// The preview panel. Returns whether "Start again" was clicked.
    pub fn ui(&mut self, ui: &mut Ui) -> bool {
        self.decode(ui.ctx());
        let mut again = false;
        ui.horizontal(|ui| {
            ui.strong("Preview");
            if let Some(domain) = &self.domain {
                ui.weak(domain);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Home").on_hover_text("The camera back where it started").clicked() {
                    self.commands.push(PreviewCommand::Home);
                }
                if self.has_values()
                    && ui.button("Reset values").on_hover_text("Every parameter back to the file's").clicked()
                {
                    self.reset(None);
                }
            });
        });
        match &self.status {
            Status::Starting => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.weak("Starting the preview (the first time builds enso-material-preview: minutes)…");
                });
            }
            Status::Stopped(message) => {
                ui.colored_label(ui.visuals().warn_fg_color, "The preview stopped.");
                if let Some(message) = message {
                    ui.add(egui::Label::new(RichText::new(message).monospace().small()).wrap());
                }
                again = ui.button("Start again").clicked();
            }
            Status::Off | Status::Running => {}
        }
        if let Some(error) = &self.error {
            ui.add(egui::Label::new(RichText::new(error).color(ui.visuals().error_fg_color).small()).wrap());
        }
        if let Some(texture) = &self.texture {
            let side = ui.available_width().min(ui.available_height()).max(64.0);
            let image = egui::Image::new(egui::load::SizedTexture::new(texture.id(), egui::vec2(side, side)))
                .sense(egui::Sense::click_and_drag());
            let response = ui.add(image).on_hover_text("Drag to turn the camera, double-click for where it started");
            let drag = response.drag_delta();
            if drag != egui::Vec2::ZERO {
                self.commands.push(PreviewCommand::Orbit { yaw: -drag.x * TURN, pitch: drag.y * TURN });
            }
            if response.double_clicked() {
                self.commands.push(PreviewCommand::Home);
            }
        }
        again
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
    fn a_frame_is_shown_then_acknowledged() {
        let ctx = egui::Context::default();
        let mut live = LivePreview::default();
        live.turn_on();
        live.receive(event(r#"{"type":"loaded","domain":"mesh"}"#));
        live.receive(PreviewEvent::Frame { width: 8, height: 8, jpeg: jpeg() });
        assert!(live.take_commands().is_empty(), "not shown yet");
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            live.ui(ui);
        });
        out.textures_delta.clear();
        assert_eq!(live.texture.as_ref().map(|t| t.size()), Some([8, 8]));
        assert_eq!(live.take_commands(), [PreviewCommand::Frame]);
        assert_eq!(live.domain.as_deref(), Some("mesh"));

        // A broken frame: said, and acknowledged all the same.
        live.receive(PreviewEvent::Frame { width: 8, height: 8, jpeg: "AAAA".into() });
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            live.ui(ui);
        });
        out.textures_delta.clear();
        assert!(live.error.is_some());
        assert_eq!(live.take_commands(), [PreviewCommand::Frame]);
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

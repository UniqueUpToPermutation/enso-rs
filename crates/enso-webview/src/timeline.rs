//! The **Timeline** view (docs/design/timeline.md §5): VS Code's bottom
//! panel, beside Content. It shows the active scene editor's animation
//! tracks (`[[track]]`s of its `.scene.toml`), a row each, grouped by
//! entity, their keys as marks on a time ruler (a circle: `bezier`, a
//! diamond: `linear`, a square: `constant`), and the playhead.
//!
//! - Drag on the ruler to scrub; ▶ plays (the playhead runs to the longest
//!   track's end and starts again), Space too.
//! - Click a key to select it (its time, value and interpolation in the
//!   bar above, edited there); drag it in time (snapped to 0.05 s; Shift:
//!   free); Delete removes it. Double-click a row to key its value there.
//! - A row's buttons: loop on/off, delete the track. Ctrl+scroll zooms,
//!   Shift+scroll pans; ⛶ fits every key.
//!
//! The view only reads the text (with `toml` and enso-animation, which
//! also samples values); every change is asked of the extension by kind,
//! which makes it in the text (tools/enso-vscode/sceneText.js `editTrack`,
//! `keyTrack`: the same code keys from Properties and the gizmo):
//!
//! ```text
//! extension ──scene { file, text, time } · clear──▶ Timeline
//!           ◀──time { seconds } · track_edit { edit } · key { entity, field, time, value } · undo · redo──
//! ```
//!
//! Changes show at once in the view's copy; the extension sends the text
//! again once it has them.

use egui::{Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Shape, Stroke, Ui, Vec2, pos2, vec2};
use enso_animation::{Interpolation, Track, Value as TrackValue};
use enso_ui::icons;
use serde::{Deserialize, Serialize};

use crate::history::{self, HistoryRequest};

/// A row's height, the ruler's too.
const ROW: f32 = 22.0;
/// The names column's width.
const NAMES: f32 = 230.0;
/// A dragged key's time snaps to this (seconds), Shift held: free.
const SNAP: f32 = 0.05;
/// A key's mark: its half size.
const MARK: f32 = 5.0;

/// What the extension posts.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TimelineMessage {
    /// The active scene editor's file (its name), its text, its playhead.
    Scene { file: String, text: String, #[serde(default)] time: f32 },
    /// No scene editor is open.
    Clear,
    #[serde(other)]
    Unknown,
}

/// An edit of one track, as sceneText.js's `editTrack` takes it. `entity`
/// and `field` say which track `track` (its index in the file) was, so an
/// edit made against an older text is refused rather than misplaced.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TrackEdit {
    #[serde(flatten)]
    pub kind: EditKind,
    pub track: usize,
    pub entity: String,
    pub field: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EditKind {
    /// Key `key` moved or changed (what's `None` stays).
    SetKey {
        key: usize,
        #[serde(skip_serializing_if = "Option::is_none")]
        time: Option<f32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        value: Option<Vec<f32>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        interpolation: Option<&'static str>,
    },
    DeleteKey { key: usize },
    SetTrack {
        #[serde(rename = "loop")]
        looping: bool,
    },
    DeleteTrack,
}

/// What the view asks of the extension.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TimelineRequest {
    /// The playhead moved (the scene editor draws the scene at it).
    Time { seconds: f32 },
    TrackEdit { edit: TrackEdit },
    /// `value` keyed at `time` on `entity`'s `field` (into its track, or a
    /// new one).
    Key { entity: String, field: String, time: f32, value: Vec<f32> },
}

/// One `[[track]]` of the file.
#[derive(Debug, Clone)]
struct Row {
    entity: String,
    field: String,
    /// The track, or why it can't be used (shown on its row).
    track: Result<Track, String>,
}

/// The rows of `text`'s tracks, in file order. Err: the text isn't TOML
/// (being typed): the last rows stay.
fn read_rows(text: &str) -> Result<Vec<Row>, String> {
    let table: toml::Table = text.parse().map_err(|e: toml::de::Error| e.message().to_owned())?;
    let Some(items) = table.get("track") else { return Ok(Vec::new()) };
    let Some(items) = items.as_array() else { return Err("`track` is [[track]] tables".into()) };
    Ok(items
        .iter()
        .map(|item| {
            let text = |key| item.get(key).and_then(toml::Value::as_str).unwrap_or_default().to_owned();
            let track = item.clone().try_into::<Track>().map_err(|e| e.message().to_owned());
            let track = track.and_then(|t| t.check().map(|()| t));
            Row { entity: text("entity"), field: text("field"), track }
        })
        .collect())
}

/// The view's time window: the time at its left edge, and its zoom.
#[derive(Debug, Clone, Copy)]
struct Window {
    start: f32,
    px_per_s: f32,
}

impl Window {
    fn x(&self, lanes: Rect, t: f32) -> f32 {
        lanes.left() + (t - self.start) * self.px_per_s
    }
    fn time(&self, lanes: Rect, x: f32) -> f32 {
        self.start + (x - lanes.left()) / self.px_per_s
    }
}

/// A key being dragged: where it is now.
#[derive(Debug, Clone, Copy)]
struct KeyDrag {
    track: usize,
    key: usize,
    time: f32,
}

/// The Timeline view.
pub struct TimelineApp {
    /// The scene's file name, and its tracks' rows (none: no scene editor).
    file: Option<String>,
    rows: Vec<Row>,
    /// The text isn't TOML just now (the rows are the last that were).
    error: Option<String>,
    time: f32,
    playing: bool,
    /// The selected track (a row) and key.
    track: Option<usize>,
    key: Option<usize>,
    /// After a move: the key to select once the text comes back (its time).
    reselect: Option<(usize, f32)>,
    drag: Option<KeyDrag>,
    /// The selected key's value being dragged in the bar (sent once let go).
    value_edit: Option<Vec<f32>>,
    window: Window,
    /// Fit the window to the keys next frame (a new file).
    fit: bool,
    outgoing: Vec<String>,
}

impl Default for TimelineApp {
    fn default() -> Self {
        Self {
            file: None,
            rows: Vec::new(),
            error: None,
            time: 0.0,
            playing: false,
            track: None,
            key: None,
            reselect: None,
            drag: None,
            value_edit: None,
            window: Window { start: 0.0, px_per_s: 100.0 },
            fit: true,
            outgoing: Vec::new(),
        }
    }
}

impl TimelineApp {
    pub fn new() -> Self {
        Self::default()
    }

    /// One message from the extension. Bad input is ignored.
    pub fn receive(&mut self, json: &str) {
        let Ok(message) = serde_json::from_str::<TimelineMessage>(json) else { return };
        match message {
            TimelineMessage::Scene { file, text, time } => {
                if self.file.as_ref() != Some(&file) {
                    self.track = None;
                    self.key = None;
                    self.reselect = None;
                    self.playing = false;
                    self.fit = true;
                }
                if !self.playing && time.is_finite() {
                    self.time = time.max(0.0);
                }
                self.file = Some(file);
                match read_rows(&text) {
                    Ok(rows) => {
                        self.rows = rows;
                        self.error = None;
                    }
                    Err(error) => self.error = Some(error),
                }
                self.settle_selection();
            }
            TimelineMessage::Clear => *self = Self { window: self.window, ..Self::default() },
            TimelineMessage::Unknown => {}
        }
    }

    pub fn take_outgoing(&mut self) -> Vec<String> {
        std::mem::take(&mut self.outgoing)
    }

    fn post(&mut self, request: &TimelineRequest) {
        if let Ok(json) = serde_json::to_string(request) {
            self.outgoing.push(json);
        }
    }

    /// The selection still pointing at a track and key the rows have (a
    /// moved key found again by its time).
    fn settle_selection(&mut self) {
        if let Some((track, time)) = self.reselect.take()
            && let Some(Ok(t)) = self.rows.get(track).map(|r| r.track.as_ref())
        {
            self.track = Some(track);
            self.key = t.keys.iter().position(|k| (k.time - time).abs() < 1e-3);
        }
        if self.track.is_some_and(|t| t >= self.rows.len()) {
            self.track = None;
        }
        let keys = self.selected_track().map_or(0, |t| t.keys.len());
        if self.key.is_some_and(|k| k >= keys) {
            self.key = None;
        }
        self.value_edit = None;
    }

    fn selected_track(&self) -> Option<&Track> {
        self.rows.get(self.track?)?.track.as_ref().ok()
    }

    fn set_time(&mut self, seconds: f32) {
        let seconds = seconds.max(0.0);
        if seconds != self.time {
            self.time = seconds;
            self.post(&TimelineRequest::Time { seconds });
        }
    }

    /// Ask for `kind` on track `track`.
    fn edit(&mut self, track: usize, kind: EditKind) {
        let Some(row) = self.rows.get(track) else { return };
        let edit = TrackEdit { kind, track, entity: row.entity.clone(), field: row.field.clone() };
        self.post(&TimelineRequest::TrackEdit { edit });
    }

    /// Key track `track`'s own value at `time` (a key where there was none).
    fn key_at(&mut self, track: usize, time: f32) {
        let Some(row) = self.rows.get(track) else { return };
        let Ok(t) = &row.track else { return };
        let Some(value) = t.value_at(time) else { return };
        let request = TimelineRequest::Key {
            entity: row.entity.clone(),
            field: row.field.clone(),
            time,
            value: value.as_slice().to_vec(),
        };
        self.post(&request);
    }

    /// Where the longest track ends (seconds; at least 1).
    fn end(&self) -> f32 {
        self.rows.iter().filter_map(|r| r.track.as_ref().ok()).map(Track::length).fold(1.0, f32::max)
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        icons::install(ui.ctx());
        match history::shortcuts(ui.ctx()) {
            (true, _) => self.outgoing.push(json(&HistoryRequest::Undo)),
            (_, true) => self.outgoing.push(json(&HistoryRequest::Redo)),
            _ => {}
        }
        egui::CentralPanel::default().show(ui, |ui| {
            if self.file.is_none() {
                ui.weak("Open a scene (a .scene.toml) to see its animation tracks.");
                return;
            }
            self.play(ui);
            self.keys_pressed(ui);
            self.toolbar(ui);
            ui.separator();
            if let Some(error) = &self.error {
                ui.colored_label(ui.visuals().warn_fg_color, format!("{} {error}", icons::WARNING));
            }
            if self.rows.is_empty() {
                ui.weak(
                    "No tracks. Select an entity and press the diamond beside a value in the Properties view to key it at the playhead.",
                );
                return;
            }
            self.tracks(ui);
        });
    }

    /// Playing: the playhead moves on, round to the start after the end.
    fn play(&mut self, ui: &Ui) {
        if !self.playing {
            return;
        }
        let dt = ui.input(|i| i.stable_dt).min(0.1);
        let end = self.end();
        let mut t = self.time + dt;
        if t > end {
            t = 0.0;
        }
        self.set_time(t);
        ui.ctx().request_repaint();
    }

    /// Space: play/pause; Delete: the selected key; Home: to the start.
    fn keys_pressed(&mut self, ui: &Ui) {
        if ui.ctx().egui_wants_keyboard_input() {
            return;
        }
        let (space, delete, home) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::Space),
                i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace),
                i.key_pressed(egui::Key::Home),
            )
        });
        if space {
            self.playing = !self.playing;
        }
        if home {
            self.set_time(0.0);
        }
        if delete && let (Some(track), Some(key)) = (self.track, self.key) {
            self.edit(track, EditKind::DeleteKey { key });
            self.key = None;
        }
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let start = icon("debug-reverse-continue", '⏮');
            if ui.button(start.to_string()).on_hover_text("To the start (Home)").clicked() {
                self.set_time(0.0);
            }
            let (glyph, tip) =
                if self.playing { (icon("debug-pause", '⏸'), "Pause (Space)") } else { (icon("play", '▶'), "Play (Space)") };
            if ui.button(glyph.to_string()).on_hover_text(tip).clicked() {
                self.playing = !self.playing;
            }
            let mut t = self.time;
            let drag = egui::DragValue::new(&mut t).speed(0.01).range(0.0..=f32::MAX).max_decimals(3).suffix(" s");
            if ui.add(drag).on_hover_text("The playhead").changed() {
                self.set_time(t);
            }
            if ui.button(icon("screen-full", '⛶').to_string()).on_hover_text("Fit every key in view").clicked() {
                self.fit = true;
            }
            let add = ui
                .add_enabled(self.selected_track().is_some(), egui::Button::new(format!("{} Key", icons::ADD)))
                .on_hover_text("Key the selected track's value at the playhead")
                .on_disabled_hover_text("Select a track (its row) to key it");
            if add.clicked()
                && let Some(track) = self.track
            {
                self.key_at(track, self.time);
            }
            ui.separator();
            self.key_bar(ui);
        });
    }

    /// The selected key: its time, value and interpolation, edited; delete.
    fn key_bar(&mut self, ui: &mut Ui) {
        let (Some(track), Some(k)) = (self.track, self.key) else {
            ui.weak("Click a key to edit it.");
            return;
        };
        let Some(key) = self.selected_track().and_then(|t| t.keys.get(k)).copied() else { return };
        ui.label(RichText::new(&self.rows[track].field).strong());
        let mut time = key.time;
        let response = ui.add(egui::DragValue::new(&mut time).speed(0.01).range(0.0..=f32::MAX).max_decimals(3).suffix(" s"));
        if response.changed() {
            self.set_key_local(track, k, |key| key.time = time);
        }
        if (response.changed() && !response.dragged()) || response.drag_stopped() {
            let time = self.selected_track().and_then(|t| t.keys.get(k)).map_or(time, |key| key.time);
            self.reselect = Some((track, time));
            self.edit(track, EditKind::SetKey { key: k, time: Some(time), value: None, interpolation: None });
        }
        let mut values = self.value_edit.clone().unwrap_or_else(|| key.value.as_slice().to_vec());
        let (mut changed, mut done) = (false, false);
        for v in &mut values {
            let response = ui.add(egui::DragValue::new(v).speed(0.01).max_decimals(4));
            changed |= response.changed();
            done |= (response.changed() && !response.dragged()) || response.drag_stopped();
        }
        if changed {
            self.value_edit = Some(values.clone());
            if let Some(value) = TrackValue::vector(&values) {
                self.set_key_local(track, k, |key| key.value = value);
            }
        }
        if done {
            self.value_edit = None;
            self.edit(track, EditKind::SetKey { key: k, time: None, value: Some(values), interpolation: None });
        }
        let mut picked = None;
        egui::ComboBox::from_id_salt("interpolation").selected_text(key.interpolation.word()).show_ui(ui, |ui| {
            for way in Interpolation::ALL {
                if ui.selectable_label(way == key.interpolation, way.word()).clicked() && way != key.interpolation {
                    picked = Some(way);
                }
            }
        });
        if let Some(way) = picked {
            self.set_key_local(track, k, |key| key.interpolation = way);
            self.edit(track, EditKind::SetKey { key: k, time: None, value: None, interpolation: Some(way.word()) });
        }
        if ui.button(icons::TRASH.to_string()).on_hover_text("Delete this key (Delete)").clicked() {
            self.edit(track, EditKind::DeleteKey { key: k });
            self.key = None;
        }
    }

    /// Change the view's copy of a key (shown before the text comes back).
    fn set_key_local(&mut self, track: usize, key: usize, change: impl FnOnce(&mut enso_animation::Key)) {
        if let Some(Ok(t)) = self.rows.get_mut(track).map(|r| r.track.as_mut())
            && let Some(key) = t.keys.get_mut(key)
        {
            change(key);
        }
    }

    /// The ruler, then a row per track (grouped by entity), the playhead over them.
    fn tracks(&mut self, ui: &mut Ui) {
        let width = ui.available_width();
        let lanes_left = ui.max_rect().left() + NAMES;
        let lanes_width = (width - NAMES).max(40.0);
        if self.fit {
            self.fit = false;
            let end = self.end();
            let px_per_s = ((lanes_width - 36.0) / end).max(1.0);
            // A little room left of 0, so a key there shows whole.
            self.window = Window { start: -12.0 / px_per_s, px_per_s };
        }
        // The ruler.
        let (ruler, _) = ui.allocate_exact_size(vec2(width, ROW), Sense::hover());
        let ruler = Rect::from_min_max(pos2(lanes_left, ruler.top()), pos2(lanes_left + lanes_width, ruler.bottom()));
        let scrub = ui.interact(ruler, ui.make_persistent_id("ruler"), Sense::click_and_drag());
        if (scrub.clicked() || scrub.dragged())
            && let Some(at) = scrub.interact_pointer_pos()
        {
            let t = self.window.time(ruler, at.x);
            self.set_time(t);
        }
        self.draw_ruler(ui, ruler);
        self.zoom_and_pan(ui, ruler);

        // Entities in the order the file first names them.
        let mut order: Vec<usize> = (0..self.rows.len()).collect();
        let first = |entity: &str| self.rows.iter().position(|r| r.entity == entity).unwrap_or(0);
        order.sort_by_key(|&i| first(&self.rows[i].entity));

        let lanes_top = ui.cursor().top();
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let mut last_entity: Option<&str> = None;
            let rows = self.rows.clone();
            for &i in &order {
                let row = &rows[i];
                if last_entity != Some(row.entity.as_str()) {
                    last_entity = Some(row.entity.as_str());
                    let (rect, _) = ui.allocate_exact_size(vec2(width, ROW), Sense::hover());
                    let name = if row.entity.is_empty() { "(no entity)" } else { row.entity.as_str() };
                    ui.painter().text(
                        pos2(rect.left() + 4.0, rect.center().y),
                        Align2::LEFT_CENTER,
                        name,
                        FontId::proportional(13.0),
                        ui.visuals().strong_text_color(),
                    );
                }
                self.row(ui, i, row, width, lanes_left, lanes_width);
            }
        });
        // The playhead, over the ruler and every row.
        let x = self.window.x(ruler, self.time);
        if (ruler.left()..=ruler.right()).contains(&x) {
            let bottom = ui.max_rect().bottom().max(lanes_top);
            let color = ui.visuals().selection.stroke.color;
            let painter = ui.painter_at(Rect::from_min_max(ruler.min, pos2(ruler.right(), bottom)));
            painter.line_segment([pos2(x, ruler.top()), pos2(x, bottom)], Stroke::new(1.5, color));
            painter.add(Shape::convex_polygon(
                vec![pos2(x - 5.0, ruler.top()), pos2(x + 5.0, ruler.top()), pos2(x, ruler.top() + 7.0)],
                color,
                Stroke::NONE,
            ));
        }
    }

    fn draw_ruler(&self, ui: &Ui, ruler: Rect) {
        let painter = ui.painter_at(ruler);
        let visuals = ui.visuals();
        painter.rect_filled(ruler, 0.0, visuals.faint_bg_color);
        let step = [0.05, 0.1, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 30.0, 60.0]
            .into_iter()
            .find(|s| s * self.window.px_per_s >= 56.0)
            .unwrap_or(120.0);
        let first = (self.window.start / step).floor() as i64;
        let last = (self.window.time(ruler, ruler.right()) / step).ceil() as i64;
        for n in first.max(0)..=last {
            let t = n as f32 * step;
            let x = self.window.x(ruler, t);
            painter.line_segment([pos2(x, ruler.bottom() - 6.0), pos2(x, ruler.bottom())], visuals.widgets.noninteractive.fg_stroke);
            painter.text(
                pos2(x + 3.0, ruler.center().y - 2.0),
                Align2::LEFT_CENTER,
                seconds(t),
                FontId::proportional(11.0),
                visuals.weak_text_color(),
            );
        }
    }

    /// Over the ruler or the rows: Ctrl+scroll (or a pinch) zooms about the
    /// pointer, Shift+scroll (or a sideways swipe) pans.
    fn zoom_and_pan(&mut self, ui: &Ui, ruler: Rect) {
        let area = Rect::from_min_max(ruler.min, pos2(ruler.right(), ui.max_rect().bottom()));
        let Some(pointer) = ui.input(|i| i.pointer.hover_pos()).filter(|p| area.contains(*p)) else { return };
        let (zoom, scroll) = ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta));
        if zoom != 1.0 {
            let at = self.window.time(ruler, pointer.x);
            self.window.px_per_s = (self.window.px_per_s * zoom).clamp(4.0, 4000.0);
            self.window.start = at - (pointer.x - ruler.left()) / self.window.px_per_s;
        }
        if scroll.x != 0.0 {
            self.window.start -= scroll.x / self.window.px_per_s;
        }
        // Not before the start, but a little room left of it.
        self.window.start = self.window.start.max(-12.0 / self.window.px_per_s);
    }

    /// Track `i`'s row: its name and buttons, then its lane of keys.
    fn row(&mut self, ui: &mut Ui, i: usize, row: &Row, width: f32, lanes_left: f32, lanes_width: f32) {
        let (rect, _) = ui.allocate_exact_size(vec2(width, ROW), Sense::hover());
        let names = Rect::from_min_max(rect.min, pos2(lanes_left, rect.bottom()));
        let lane = Rect::from_min_max(pos2(lanes_left, rect.top()), pos2(lanes_left + lanes_width, rect.bottom()));
        let selected = self.track == Some(i);
        let visuals = ui.visuals().clone();
        if selected {
            ui.painter().rect_filled(rect, 0.0, visuals.selection.bg_fill.gamma_multiply(0.35));
        }

        // The name: click selects the track.
        let pick = ui.interact(names, ui.make_persistent_id(("track", i)), Sense::click());
        if pick.clicked() {
            self.track = Some(i);
            self.key = None;
        }
        let (component_field, error) = match &row.track {
            Ok(_) => (row.field.clone(), None),
            Err(error) => (row.field.clone(), Some(error.clone())),
        };
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(names.shrink2(vec2(4.0, 0.0)))
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        if child.small_button(icons::TRASH.to_string()).on_hover_text("Delete this track").clicked() {
            self.edit(i, EditKind::DeleteTrack);
        }
        if let Ok(track) = &row.track {
            let glyph = RichText::new(icon("sync", '↻').to_string());
            let glyph = if track.looping { glyph.color(visuals.selection.stroke.color) } else { glyph.weak() };
            let tip = if track.looping { "Loops: click to play once" } else { "Plays once: click to loop" };
            if child.add(egui::Button::new(glyph).frame(false)).on_hover_text(tip).clicked() {
                self.edit(i, EditKind::SetTrack { looping: !track.looping });
            }
        }
        child.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.add_space(12.0);
            let label = if let Some(error) = &error {
                ui.colored_label(visuals.warn_fg_color, format!("{} {component_field}", icons::WARNING)).on_hover_text(error)
            } else {
                ui.add(egui::Label::new(&component_field).truncate())
            };
            if let Ok(track) = &row.track
                && let Some(value) = track.value_at(self.time)
            {
                label.on_hover_text(format!("{} at the playhead", values_text(value.as_slice())));
            }
        });

        // The lane.
        let painter = ui.painter_at(lane);
        painter.rect_filled(lane, 0.0, visuals.extreme_bg_color.gamma_multiply(if i.is_multiple_of(2) { 1.0 } else { 0.8 }));
        let Ok(track) = &row.track else {
            if let Some(error) = &error {
                painter.text(lane.left_center() + vec2(8.0, 0.0), Align2::LEFT_CENTER, error, FontId::proportional(11.0), visuals.warn_fg_color);
            }
            return;
        };
        let mid = lane.center().y;
        // A looping track's end, where it starts again.
        if track.looping {
            let x = self.window.x(lane, track.length());
            painter.line_segment([pos2(x, lane.top() + 3.0), pos2(x, lane.bottom() - 3.0)], Stroke::new(1.0, visuals.weak_text_color()));
        }
        // Double-click: a key of the track's own value there.
        let background = ui.interact(lane, ui.make_persistent_id(("lane", i)), Sense::click());
        if background.clicked() {
            self.track = Some(i);
            self.key = None;
        }
        if background.double_clicked()
            && let Some(at) = background.interact_pointer_pos()
        {
            let t = snap(self.window.time(lane, at.x), false);
            self.key_at(i, t);
        }
        for (k, key) in track.keys.iter().enumerate() {
            let dragging = self.drag.filter(|d| d.track == i && d.key == k);
            let time = dragging.map_or(key.time, |d| d.time);
            let center = pos2(self.window.x(lane, time), mid);
            let hit = Rect::from_center_size(center, Vec2::splat(MARK * 2.0 + 4.0));
            let response = ui.interact(hit, ui.make_persistent_id(("key", i, k)), Sense::click_and_drag());
            if response.clicked() || response.drag_started() {
                self.track = Some(i);
                self.key = Some(k);
                self.value_edit = None;
            }
            if response.dragged()
                && let Some(at) = response.interact_pointer_pos()
            {
                let free = ui.input(|i| i.modifiers.shift);
                let t = snap(self.window.time(lane, at.x), free).max(0.0);
                self.drag = Some(KeyDrag { track: i, key: k, time: t });
            }
            if response.drag_stopped()
                && let Some(drag) = self.drag.take()
                && drag.time != key.time
            {
                self.set_key_local(i, k, |key| key.time = drag.time);
                self.reselect = Some((i, drag.time));
                self.edit(i, EditKind::SetKey { key: k, time: Some(drag.time), value: None, interpolation: None });
            }
            let response = response.on_hover_text(format!(
                "{} · {} · {}",
                seconds(time),
                key.interpolation.word(),
                values_text(key.value.as_slice())
            ));
            let on = selected && self.key == Some(k);
            let fill = if on { visuals.selection.stroke.color } else if response.hovered() { visuals.strong_text_color() } else { visuals.text_color() };
            mark(&painter, center, key.interpolation, fill, visuals.extreme_bg_color);
        }
    }
}

/// The codicon `name`, else `fallback`.
fn icon(name: &str, fallback: char) -> char {
    icons::by_name(name).unwrap_or(fallback)
}

/// A key's mark: a circle (`bezier`), a diamond (`linear`) or a square (`constant`).
fn mark(painter: &egui::Painter, c: Pos2, way: Interpolation, fill: Color32, outline: Color32) {
    let stroke = Stroke::new(1.0, outline);
    match way {
        Interpolation::Bezier => {
            painter.circle(c, MARK, fill, stroke);
        }
        Interpolation::Linear => {
            let points = vec![c + vec2(0.0, -MARK - 1.0), c + vec2(MARK + 1.0, 0.0), c + vec2(0.0, MARK + 1.0), c + vec2(-MARK - 1.0, 0.0)];
            painter.add(Shape::convex_polygon(points, fill, stroke));
        }
        Interpolation::Constant => {
            painter.rect(Rect::from_center_size(c, Vec2::splat(MARK * 1.8)), 0.0, fill, stroke, egui::StrokeKind::Middle);
        }
    }
}

/// `t` on the snapping grid (or to the millisecond, `free`).
fn snap(t: f32, free: bool) -> f32 {
    if free { (t * 1000.0).round() / 1000.0 } else { (t / SNAP).round() * SNAP }
}

/// `1.5s`, `0.25s`.
fn seconds(t: f32) -> String {
    format!("{}s", trim(t))
}

fn trim(x: f32) -> String {
    let s = format!("{:.3}", x);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

/// `2.5`, `[0, 1.5, 0]`.
fn values_text(values: &[f32]) -> String {
    match values {
        [x] => trim(*x),
        _ => format!("[{}]", values.iter().map(|x| trim(*x)).collect::<Vec<_>>().join(", ")),
    }
}

fn json(value: &impl Serialize) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCENE: &str = r#"
[[entity]]
name = "cube"
[entity.Transform]
translation = [0, 0, 0]

[[track]]
entity = "cube"
field = "Transform.translation"
loop = true
keys = [
  { time = 0, value = [0, 0, 0] },
  { time = 2, value = [0, 1, 0], interpolation = "linear" },
]

[[track]]
entity = "lamp"
field = "Light.intensity"
keys = [{ time = 1, value = 3 }, { time = 0.5, value = 1 }]
"#;

    fn scene(text: &str, time: f32) -> String {
        serde_json::json!({ "type": "scene", "file": "main.scene.toml", "text": text, "time": time }).to_string()
    }

    fn frame(app: &mut TimelineApp, input: egui::RawInput) {
        let ctx = egui::Context::default();
        for raw in [egui::RawInput::default(), input] {
            ctx.run_ui(raw, |ui| app.ui(ui)).textures_delta.clear();
        }
    }

    /// Rows in file order; a track that doesn't check shows why; a text
    /// that isn't TOML keeps the last rows.
    #[test]
    fn reads_tracks_and_keeps_them_through_bad_text() {
        let mut app = TimelineApp::new();
        app.receive(&scene(SCENE, 0.5));
        assert_eq!(app.rows.len(), 2);
        assert_eq!(app.rows[0].track.as_ref().unwrap().keys.len(), 2);
        assert!(app.rows[1].track.as_ref().unwrap_err().contains("time order"), "{:?}", app.rows[1].track);
        assert_eq!(app.time, 0.5);
        app.receive(&scene("[[track]\n", 0.0));
        assert_eq!(app.rows.len(), 2, "the last rows stay");
        assert!(app.error.is_some());
        frame(&mut app, egui::RawInput::default());
        assert!(app.take_outgoing().is_empty(), "drawing asks for nothing");
        app.receive(r#"{"type":"clear"}"#);
        assert!(app.file.is_none() && app.rows.is_empty());
        frame(&mut app, egui::RawInput::default());
    }

    /// Edits go out by kind, naming the track they were made on.
    #[test]
    fn edits_name_their_track() {
        let mut app = TimelineApp::new();
        app.receive(&scene(SCENE, 0.0));
        app.edit(0, EditKind::SetKey { key: 1, time: Some(1.5), value: None, interpolation: None });
        app.edit(0, EditKind::SetTrack { looping: false });
        app.key_at(0, 1.0);
        app.set_time(0.25);
        assert_eq!(
            app.take_outgoing(),
            [
                r#"{"type":"track_edit","edit":{"kind":"set_key","key":1,"time":1.5,"track":0,"entity":"cube","field":"Transform.translation"}}"#,
                r#"{"type":"track_edit","edit":{"kind":"set_track","loop":false,"track":0,"entity":"cube","field":"Transform.translation"}}"#,
                r#"{"type":"key","entity":"cube","field":"Transform.translation","time":1.0,"value":[0.0,0.5,0.0]}"#,
                r#"{"type":"time","seconds":0.25}"#,
            ]
        );
    }

    /// A key moved is selected again once the text comes back with it.
    #[test]
    fn a_moved_key_stays_selected() {
        let mut app = TimelineApp::new();
        app.receive(&scene(SCENE, 0.0));
        app.track = Some(0);
        app.key = Some(0);
        app.reselect = Some((0, 3.0));
        let moved = SCENE.replace("{ time = 0, value = [0, 0, 0] },\n  { time = 2, value = [0, 1, 0], interpolation = \"linear\" },",
            "{ time = 2, value = [0, 1, 0], interpolation = \"linear\" },\n  { time = 3, value = [0, 0, 0] },");
        app.receive(&scene(&moved, 0.0));
        assert_eq!((app.track, app.key), (Some(0), Some(1)));
        // Another file: nothing selected.
        app.receive(&serde_json::json!({ "type": "scene", "file": "other.scene.toml", "text": SCENE }).to_string());
        assert_eq!((app.track, app.key), (None, None));
    }

    /// Playing moves the playhead and says so; Space toggles it.
    #[test]
    fn plays_and_wraps() {
        let mut app = TimelineApp::new();
        app.receive(&scene(SCENE, 1.99));
        let space = |pressed| egui::Event::Key { key: egui::Key::Space, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
        frame(&mut app, egui::RawInput { events: vec![space(true), space(false)], ..Default::default() });
        assert!(app.playing);
        let ctx = egui::Context::default();
        for _ in 0..3 {
            ctx.run_ui(egui::RawInput { predicted_dt: 1.0 / 30.0, ..Default::default() }, |ui| app.ui(ui)).textures_delta.clear();
        }
        let out = app.take_outgoing();
        assert!(out.iter().all(|m| m.starts_with(r#"{"type":"time""#)), "{out:?}");
        assert!(app.time < 1.0, "wrapped at the longest track's end: {}", app.time);
    }

    #[test]
    fn formats() {
        assert_eq!(values_text(&[0.0, 1.5, -2.0]), "[0, 1.5, -2]");
        assert_eq!(seconds(0.25), "0.25s");
        assert_eq!(snap(0.123, false), 0.1);
        assert_eq!(snap(0.1234, true), 0.123);
    }
}

//! A content folder's files as tiles, shared by the content browser
//! ([`crate::content`]) and the [`AssetPicker`] (the mini content browser
//! an asset field in the Properties view opens): the listing of a folder
//! ([`entries`]), the way up ([`breadcrumb`]), a tile and its preview
//! ([`tile`], [`art`]), and what kind a file is by its name ([`kind_of`]).

use std::collections::{BTreeMap, BTreeSet};

use egui::{Align2, Color32, FontId, Painter, Rect, Response, RichText, Sense, Ui, Vec2, vec2};
use enso_ui::icons;
use serde::Deserialize;

use crate::{
    content::{FileInfo, file_name, folders_down_to, parent},
    history,
    preview::{Preview, Previews},
};

/// A content folder's files and folders, as the extension lists them
/// (`content.scanContent`), with where it is: `root` (the extension's key
/// for the folder) tells a drag from another project's content apart.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct Listing {
    #[serde(default)]
    pub root: String,
    /// Every folder, relative and `/` separated (not the top one, `""`).
    #[serde(default)]
    pub dirs: BTreeSet<String>,
    #[serde(default, deserialize_with = "files_by_path")]
    pub files: BTreeMap<String, FileInfo>,
}

fn files_by_path<'de, D: serde::Deserializer<'de>>(d: D) -> Result<BTreeMap<String, FileInfo>, D::Error> {
    let files: Vec<FileInfo> = Vec::deserialize(d)?;
    Ok(files.into_iter().map(|f| (f.path.clone(), f)).collect())
}

impl Listing {
    pub fn mtime(&self, path: &str) -> f64 {
        self.files.get(path).map_or(0.0, |f| f.mtime)
    }

    pub fn contains(&self, path: &str) -> bool {
        self.files.contains_key(path)
    }
}

/// What's in `dir`: its folders, then its files, those whose name contains
/// `filter` (any case) and that `keep` keeps.
pub fn entries(
    dirs: &BTreeSet<String>,
    files: &BTreeMap<String, FileInfo>,
    dir: &str,
    filter: &str,
    keep: impl Fn(&str) -> bool,
) -> (Vec<String>, Vec<String>) {
    let filter = filter.to_lowercase();
    let named = |path: &str| filter.is_empty() || file_name(path).to_lowercase().contains(&filter);
    let dirs = dirs.iter().filter(|d| parent(d) == dir && named(d)).cloned().collect();
    let files = files.keys().filter(|f| parent(f) == dir && named(f) && keep(f)).cloned().collect();
    (dirs, files)
}

/// Up (inside a scene: Back, out of it), Top and the folders down to
/// `folder`, as buttons: the folder
/// clicked, if any.
pub fn breadcrumb(ui: &mut Ui, folder: &str, inside: bool) -> Option<String> {
    let mut go = None;
    let up = ui.add_enabled(inside || !folder.is_empty(), egui::Button::new(icons::ARROW_UP.to_string()).frame(false));
    let (what, tip) = if inside { ("Back", "out of it, to its folder") } else { ("Up", "the folder above") };
    if history::named(up, what, tip).clicked() {
        go = Some(if inside { folder.to_owned() } else { parent(folder).to_owned() });
    }
    let top = ui.add(egui::Button::new(icons::HOME.to_string()).frame(false));
    if history::named(top, "Top", "the content folder itself").clicked() {
        go = Some(String::new());
    }
    for dir in folders_down_to(folder).iter().skip(1) {
        ui.weak("›");
        if ui.add(egui::Button::new(file_name(dir)).frame(false)).clicked() {
            go = Some((*dir).to_owned());
        }
    }
    go
}

/// How a tile looks.
#[derive(Debug, Clone, Default)]
pub struct TileLook {
    /// The preview square's side, in points.
    pub side: f32,
    pub is_dir: bool,
    /// Under the name: the file's kind (`texture`), or `folder`.
    pub kind: String,
    pub selected: bool,
    /// Where a drag from outside is: a folder tile under it is highlighted
    /// (it would drop there).
    pub drag_hover: Option<egui::Pos2>,
    /// The file has settings of its own (a dot in the corner).
    pub has_settings: bool,
    /// The name shown, if not the path's file name (a generator's
    /// output: `rock.albedo`).
    pub label: Option<String>,
}

/// A small button in the bottom-right corner of a tile's preview square
/// (`tile`: the tile's rect, `side` its `TileLook::side`), showing
/// `glyph`, saying `tip` on hover; `salt` names it (the tile's path). Made
/// after the tile, so it's on top: a click on it isn't the tile's.
pub fn corner_button(ui: &mut Ui, tile: Rect, side: f32, salt: &str, glyph: char, tip: &str) -> Response {
    let square = Rect::from_min_size(tile.min + vec2(6.0, 6.0), Vec2::splat(side - 12.0));
    let button = Rect::from_min_size(square.right_bottom() - vec2(26.0, 26.0), Vec2::splat(22.0));
    let response = ui.interact(button, ui.scope_id().with(("corner", salt)), Sense::click()).on_hover_text(tip);
    if ui.is_rect_visible(button) {
        let visuals = ui.visuals();
        let (fill, color) = if response.hovered() {
            (visuals.selection.bg_fill, visuals.selection.stroke.color)
        } else {
            (visuals.window_fill.gamma_multiply(0.85), visuals.text_color())
        };
        let painter = ui.painter_at(tile);
        painter.rect_filled(button, 4.0, fill);
        painter.rect_stroke(button, 4.0, visuals.widgets.noninteractive.bg_stroke, egui::StrokeKind::Inside);
        painter.text(button.center(), Align2::CENTER_CENTER, glyph, FontId::proportional(14.0), color);
    }
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

/// One tile: a preview square and the name under it (the name and the
/// kind elided to fit).
pub fn tile(ui: &mut Ui, path: &str, look: &TileLook, preview: Option<&Preview>) -> Response {
    let side = look.side;
    let text_height = 34.0;
    let (rect, response) = ui.allocate_exact_size(vec2(side, side + text_height), Sense::click());
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let visuals = ui.visuals().clone();
    let drop_here = look.is_dir && look.drag_hover.is_some_and(|p| rect.contains(p));
    let fill = if look.selected || drop_here {
        visuals.selection.bg_fill
    } else if response.hovered() {
        visuals.widgets.hovered.weak_bg_fill
    } else {
        Color32::TRANSPARENT
    };
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6.0, fill);
    let square = Rect::from_min_size(rect.min + vec2(6.0, 6.0), Vec2::splat(side - 12.0));
    art(&painter, square, look.is_dir, path, preview, &visuals);
    if look.has_settings {
        painter.circle_filled(square.right_top() + vec2(-8.0, 8.0), 4.0, visuals.selection.stroke.color);
    }

    let color = if look.selected { visuals.selection.stroke.color } else { visuals.text_color() };
    let name = elided(ui, look.label.as_deref().unwrap_or(file_name(path)), FontId::proportional(12.0), color, side - 8.0);
    let text_pos = egui::pos2(rect.center().x - name.size().x / 2.0, square.bottom() + 6.0);
    painter.galley(text_pos, name, visuals.text_color());
    painter.text(
        egui::pos2(rect.center().x, square.bottom() + 22.0),
        Align2::CENTER_TOP,
        &look.kind,
        FontId::proportional(10.0),
        visuals.weak_text_color(),
    );
    response.on_hover_text(path)
}

/// A tile's square: the preview (an image fitted in, a font's "Aa"), or an
/// icon (a folder, a file, a warning when the preview failed).
/// The icon a file without a picture of its own is drawn with, by its
/// name, and its colour (VS Code's for that kind of symbol); `None`: the
/// plain file icon.
pub fn file_glyph(path: &str) -> Option<(char, Color32)> {
    let name = file_name(path).to_ascii_lowercase();
    if name.ends_with(".function.toml") {
        // VS Code's function/method symbol, in its purple (symbolIcon.functionForeground).
        return Some((icons::by_name("symbol-method")?, Color32::from_rgb(0xB1, 0x80, 0xD7)));
    }
    None
}

pub fn art(painter: &Painter, square: Rect, is_dir: bool, path: &str, preview: Option<&Preview>, visuals: &egui::Visuals) {
    painter.rect_filled(square, 4.0, visuals.extreme_bg_color);
    let side = square.width();
    let icon = |glyph: char, color: Color32| {
        painter.text(square.center(), Align2::CENTER_CENTER, glyph, FontId::proportional(side * 0.45), color);
    };
    if is_dir {
        return icon(icons::FOLDER, visuals.weak_text_color());
    }
    match preview {
        Some(Preview::Image { texture, size }) => {
            let fit = Vec2::new(size[0] as f32, size[1] as f32);
            let scale = (square.width() / fit.x).min(square.height() / fit.y);
            let image = Rect::from_center_size(square.center(), fit * scale);
            let uv = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
            painter.image(texture.id(), image, uv, Color32::WHITE);
        }
        Some(Preview::Font { family }) => {
            let font = FontId::new(side * 0.38, family.clone());
            painter.text(square.center(), Align2::CENTER_CENTER, "Aa", font, visuals.strong_text_color());
        }
        Some(Preview::Failed(_)) => icon(icons::WARNING, visuals.warn_fg_color),
        Some(Preview::Requested) => icon(icons::FILE_MEDIA, visuals.weak_text_color()),
        None => match file_glyph(path) {
            Some((glyph, color)) => icon(glyph, color),
            None => icon(icons::FILE_BINARY, visuals.weak_text_color()),
        },
    }
}

/// `text` on one line, cut with "…" to fit `width`.
fn elided(ui: &Ui, text: &str, font: FontId, color: Color32, width: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    ui.painter().layout_job(job)
}

/// What kind of asset a file is, by its name (`meshes/cube.mesh.toml` →
/// `mesh`, `a.png` → `texture`), for tiles where the importers' schema
/// isn't at hand. Unknown: the part of the name after its first dot.
pub fn kind_of(path: &str) -> String {
    let name = file_name(path).to_lowercase();
    let suffix = name.find('.').map_or("", |i| &name[i + 1..]);
    let kind = match suffix.rsplit('.').next().unwrap_or("") {
        "png" | "jpg" | "jpeg" | "ktx2" | "hdr" | "exr" => "texture",
        "ttf" | "otf" => "font",
        "wgsl" => "shader",
        "toml" => match suffix.strip_suffix(".toml").and_then(|s| s.rsplit('.').next()) {
            Some(kind) if !kind.is_empty() => return kind.to_owned(),
            _ => "settings",
        },
        _ => "",
    };
    if kind.is_empty() { suffix.to_owned() } else { kind.to_owned() }
}

/// Whether `value` (a text value in a scene) names an asset: a file in
/// `listing`, or something with a folder and an extension (an asset that
/// isn't there: shown as missing). A generator's output
/// (`#cube.mesh`, `textures.gen.toml#rock.albedo`) isn't a file: no.
pub fn is_asset_path(value: &str, listing: &Listing) -> bool {
    if value.contains('#') {
        return false;
    }
    if listing.contains(value) {
        return true;
    }
    let name = file_name(value);
    value.contains('/')
        && !value.contains(char::is_whitespace)
        && name.rfind('.').is_some_and(|i| i > 0 && i + 1 < name.len())
}

/// The mini content browser an asset field opens: the content folder's
/// folders and the files of one kind, as the content browser shows them;
/// a file clicked is chosen. Kept per field in egui's memory.
#[derive(Debug, Clone, Default)]
pub struct AssetPicker {
    /// The folder shown.
    pub folder: String,
    pub filter: String,
}

/// The tiles' side in the picker.
const PICKER_TILE: f32 = 76.0;

impl AssetPicker {
    /// Draw it: the way up, a filter, then the folders holding files of
    /// `kind` and those files (`current` highlighted). Previews are asked
    /// for as with the content browser (`reads`: paths whose bytes to ask
    /// the extension for). Returns the file clicked.
    pub fn ui(
        &mut self,
        ui: &mut Ui,
        listing: &Listing,
        kind: &str,
        current: &str,
        previews: &mut Previews,
        reads: &mut Vec<String>,
    ) -> Option<String> {
        let mut chosen = None;
        if !self.folder.is_empty() && !listing.dirs.contains(&self.folder) {
            self.folder.clear();
        }
        ui.horizontal(|ui| {
            if let Some(folder) = breadcrumb(ui, &self.folder, false) {
                self.folder = folder;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("Filter").desired_width(90.0));
            });
        });
        ui.separator();
        let of_kind = |path: &str| kind_of(path) == kind;
        // Folders with something to choose in them, at any depth.
        let useful = |dir: &str| listing.files.keys().any(|f| f.starts_with(&format!("{dir}/")) && of_kind(f));
        let (dirs, files) = entries(&listing.dirs, &listing.files, &self.folder, &self.filter, of_kind);
        let dirs: Vec<String> = dirs.into_iter().filter(|d| useful(d)).collect();
        egui::ScrollArea::vertical().max_height(300.0).auto_shrink([false, true]).show(ui, |ui| {
            if dirs.is_empty() && files.is_empty() {
                ui.weak(if kind.is_empty() { "Nothing here.".to_owned() } else { format!("No {kind} here.") });
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                for dir in &dirs {
                    let look = TileLook { side: PICKER_TILE, is_dir: true, kind: "folder".into(), ..TileLook::default() };
                    if tile(ui, dir, &look, None).clicked() {
                        self.folder = dir.clone();
                    }
                }
                for file in &files {
                    if previews.request(file, listing.mtime(file)) {
                        reads.push(file.clone());
                    }
                    let look = TileLook {
                        side: PICKER_TILE,
                        kind: kind_of(file),
                        selected: file == current,
                        ..TileLook::default()
                    };
                    if tile(ui, file, &look, previews.get(file)).clicked() {
                        chosen = Some(file.clone());
                    }
                }
            });
        });
        chosen
    }
}

/// An asset field: the asset `value` names as a small tile (its preview,
/// name, kind and folder; a warning if the content folder hasn't it).
/// Clicking it opens an [`AssetPicker`] for files of the same kind below
/// it. `drag_hover`: where a drag from outside is (over the field: it's
/// highlighted, the drop would land there).
/// Returns its response (for drop zones) and the file chosen.
pub fn asset_field(
    ui: &mut Ui,
    value: &str,
    listing: &Listing,
    previews: &mut Previews,
    reads: &mut Vec<String>,
    drag_hover: Option<egui::Pos2>,
) -> (Response, Option<String>) {
    let height = 40.0;
    let width = ui.available_width().max(120.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let drop_here = drag_hover.is_some_and(|p| rect.contains(p));
    let found = listing.contains(value);
    if found && previews.request(value, listing.mtime(value)) {
        reads.push(value.to_owned());
    }
    if ui.is_rect_visible(rect) {
        let visuals = ui.visuals().clone();
        let widget = if drop_here { &visuals.widgets.active } else { visuals.widgets.style(&response) };
        let fill = if drop_here { visuals.selection.bg_fill } else { widget.weak_bg_fill };
        let painter = ui.painter_at(rect);
        painter.rect(rect, 4.0, fill, widget.bg_stroke, egui::StrokeKind::Inside);
        let square = Rect::from_min_size(rect.min + vec2(3.0, 3.0), Vec2::splat(height - 6.0));
        let missing = Preview::Failed(String::new());
        art(&painter, square, false, value, if found { previews.get(value) } else { Some(&missing) }, &visuals);
        let left = square.right() + 8.0;
        let room = rect.right() - left - 20.0;
        let name = elided(ui, file_name(value), FontId::proportional(13.0), visuals.strong_text_color(), room);
        painter.galley(egui::pos2(left, rect.top() + 4.0), name, visuals.strong_text_color());
        let below = if found {
            let folder = parent(value);
            if folder.is_empty() { kind_of(value) } else { format!("{} · {folder}", kind_of(value)) }
        } else {
            "not in the content folder".to_owned()
        };
        let color = if found { visuals.weak_text_color() } else { visuals.warn_fg_color };
        let below = elided(ui, &below, FontId::proportional(11.0), color, room);
        painter.galley(egui::pos2(left, rect.top() + 21.0), below, color);
        painter.text(
            egui::pos2(rect.right() - 10.0, rect.center().y),
            Align2::CENTER_CENTER,
            icons::CHEVRON_DOWN,
            FontId::proportional(12.0),
            visuals.weak_text_color(),
        );
    }
    let response = response.on_hover_text(RichText::new(value).monospace());

    let popup_id = egui::Popup::default_response_id(&response);
    let was_open = egui::Popup::is_id_open(ui.ctx(), popup_id);
    let mut chosen = None;
    egui::Popup::from_toggle_button_response(&response)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(width.max(300.0))
        .show(|ui| {
            let mut picker: AssetPicker = ui.data_mut(|d| d.get_temp(popup_id)).unwrap_or_default();
            if !was_open {
                // Opened: where the current file is.
                picker = AssetPicker { folder: parent(value).to_owned(), filter: String::new() };
            }
            chosen = picker.ui(ui, listing, &kind_of(value), value, previews, reads);
            ui.data_mut(|d| d.insert_temp(popup_id, picker));
        });
    if chosen.is_some() {
        egui::Popup::close_id(ui.ctx(), popup_id);
    }
    (response, chosen.filter(|c| c != value))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listing() -> Listing {
        serde_json::from_str(
            r#"{"root":"/p/content","dirs":["meshes","meshes/old","textures"],"files":[
                {"path":"meshes/cube.mesh.toml","mtime":1},{"path":"meshes/old/ball.mesh.toml","mtime":1},
                {"path":"textures/logo.png","mtime":2},{"path":"scenes/a.gen.toml"}]}"#,
        )
        .unwrap()
    }

    #[test]
    fn functions_have_an_icon() {
        assert!(file_glyph("functions/Rim.Function.toml").is_some());
        assert_eq!(file_glyph("textures/a.png"), None);
    }

    #[test]
    fn kinds_by_name() {
        assert_eq!(kind_of("scenes/main.gen.toml"), "gen");
        assert_eq!(kind_of("ui/logo.PNG"), "texture");
        assert_eq!(kind_of("fonts/Noto.ttf"), "font");
        assert_eq!(kind_of("textures.toml"), "settings");
        assert_eq!(kind_of("data.bin"), "bin");
        assert_eq!(kind_of("README"), "");
    }

    #[test]
    fn asset_paths_and_entries() {
        let l = listing();
        assert!(is_asset_path("meshes/cube.mesh.toml", &l));
        assert!(is_asset_path("meshes/gone.mesh.toml", &l), "missing, but a path");
        assert!(!is_asset_path("camera", &l) && !is_asset_path("center", &l) && !is_asset_path("a b/c.d", &l));
        assert!(!is_asset_path("scenes/main.gen.toml#cube.mesh", &l), "a generator's output: not a file");
        let (dirs, files) = entries(&l.dirs, &l.files, "meshes", "", |f| kind_of(f) == "mesh");
        assert_eq!((dirs, files), (vec!["meshes/old".to_owned()], vec!["meshes/cube.mesh.toml".to_owned()]));
        let (_, files) = entries(&l.dirs, &l.files, "meshes", "BALL", |_| true);
        assert!(files.is_empty());
    }

    /// The field and its picker draw (closed and open), and ask for the
    /// preview once.
    #[test]
    fn a_field_and_its_picker_draw() {
        let l = listing();
        let ctx = egui::Context::default();
        let mut previews = Previews::default();
        let mut reads = Vec::new();
        let mut picker = AssetPicker { folder: "meshes".into(), filter: String::new() };
        for _ in 0..2 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                icons::install(ui.ctx());
                let (_, chosen) = asset_field(ui, "textures/logo.png", &l, &mut previews, &mut reads, None);
                assert_eq!(chosen, None);
                assert_eq!(picker.ui(ui, &l, "mesh", "meshes/cube.mesh.toml", &mut previews, &mut reads), None);
            });
            output.textures_delta.clear();
        }
        // Only what has a preview (images, fonts) is read: not the mesh.
        assert_eq!(reads, ["textures/logo.png"]);
    }
}

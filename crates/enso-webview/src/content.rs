//! The content browser: a project's `content/` folder as tiles with
//! previews, and a property inspector for the TOML settings that control
//! how each file is compiled.
//!
//! The webview can't read files, so the extension does (`contentPanel.js`)
//! and sends them here; edits go back as TOML text to write. Messages,
//! JSON both ways:
//!
//! ```text
//! extension → view   content { project, dirs, files: [{path, size, mtime, text?}] }   (text: .toml files only)
//!                    schema { schema }  ·  schema_error { message }  ·  status { message }
//!                    bytes { path, mtime, data?: base64, error? }                     (answers `read`)
//!                    imported { paths }  (a drop was copied in: the new top-level paths)
//!                    op_error { message }  ·  navigate { folder, select? }
//!                    tree_new_folder { parent, name }  ·  tree_rename { path, name }  ·  tree_delete { path }
//!                    (the Projects view's folder menu, done here so they can be undone)
//! view → extension   read { path }  ·  create_folder { path }  ·  open { path }  ·  reveal { path }
//!                    import_dialog { target, folders }  ·  build  ·  describe
//!                    write { path, text }  ·  delete { path }   (settings files; delete is permanent)
//!                    trash { paths, stash }  ·  stash { paths, stash }  ·  restore { paths, stash }
//!                    rename { pairs: [[from, to], ...] }        (see `history`)
//! page JS → extension  import { target, uris? | files? }   (drag and drop: media/main.js)
//! ```
//!
//! Undo/redo ([`crate::history`]) covers settings edits, new folders,
//! drops, renames and deletes. Delete sends things to the OS trash, after
//! a copy into the panel's stash so undo can bring them back. Drops are
//! handled by the page's JavaScript (eframe's own drop handling can't read
//! folders): it asks [`ContentBrowser::drop_target`] where the pointer is,
//! reads the files and sends them to the extension, whose `imported`
//! answer is recorded here.
//!
//! Settings are layered as the build layers them (`enso_content::plan`):
//! the importer's defaults, then the folder files (`textures.toml`) from
//! the top folder down, then the file's own (`a.png.toml`). The inspector
//! edits one layer: the selected file's own, or, with nothing selected, the
//! current folder's. Properties are read-only until their modify toggle
//! is on, and "modified" means "in this layer's TOML": turning it on writes
//! the key (creating the file if needed), turning it off removes it (and
//! the file, once no settings are left). Edits are written after a short
//! pause (so dragging a slider doesn't write every frame), with
//! `toml_edit`, which keeps the file's comments and layout.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use base64::Engine as _;
use egui::{Align2, Color32, FontFamily, FontId, Rect, RichText, Sense, TextureHandle, Ui, Vec2, vec2};
use egui_dock::{DockArea, DockState, NodeIndex, TabViewer};
use enso_protocol::content::{ContentKind, ContentSchema, PropertyValue};
use enso_ui::{Property, PropertyChange, PropertyInspector, icons};
use serde::{Deserialize, Serialize};

use crate::history::{Action, FileRequest, History};

/// How to drop things in: VS Code opens files dropped on a webview unless
/// Shift is held.
const DROP_HINT: &str = "To drag files in, hold Shift as you drop (otherwise VS Code opens them), \
or drop them on a folder under the content folder in the Projects view.";

/// How long edits wait for a pause before they're written.
const WRITE_DELAY: f64 = 0.4;
/// Thumbnails are decoded at most this big (pixels per side).
const THUMB_SIDE: u32 = 256;
const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg"];
const FONT_EXTENSIONS: &[&str] = &["ttf", "otf"];

// ---- messages -----------------------------------------------------------------------

/// What the extension sends.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentMessage {
    /// The whole content folder (sent on open and whenever it changes).
    Content {
        project: String,
        /// Every folder, relative and `/` separated (not the top one, `""`).
        #[serde(default)]
        dirs: Vec<String>,
        files: Vec<FileInfo>,
    },
    /// The importers (from `enso-content-builder --describe`).
    Schema { schema: ContentSchema },
    SchemaError { message: String },
    /// Something to show while waiting (e.g. "compiling the builder").
    Status { message: String },
    /// A file's bytes, for its preview.
    Bytes {
        path: String,
        mtime: f64,
        #[serde(default)]
        data: Option<String>,
        #[serde(default)]
        error: Option<String>,
    },
    /// Things dropped into the browser were copied in, as these paths
    /// (top level: a dropped folder is one path).
    Imported { paths: Vec<String> },
    /// A file operation failed.
    OpError { message: String },
    /// Show this folder, and select this file in it (clicked in the
    /// Projects view).
    Navigate {
        folder: String,
        #[serde(default)]
        select: Option<String>,
    },
    /// From the Projects view's folder menu, done here so it can be undone:
    /// make folder `name` in `parent`, rename `path` to `name`, or delete `path`.
    TreeNewFolder { parent: String, name: String },
    TreeRename { path: String, name: String },
    TreeDelete { path: String },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct FileInfo {
    pub path: String,
    #[serde(default)]
    pub size: u64,
    /// Modification time (ms since the epoch): previews are redone when it changes.
    #[serde(default)]
    pub mtime: f64,
    /// The text of a `.toml` file.
    #[serde(default)]
    pub text: Option<String>,
}

/// What the view asks of the extension.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentRequest {
    Read { path: String },
    /// Make a folder (its parent exists).
    CreateFolder { path: String },
    /// Pick files (or, with `folders`, folders) with VS Code's dialog and
    /// copy them into `target`; answered by `imported`.
    ImportDialog { target: String, folders: bool },
    /// Open the file in VS Code.
    Open { path: String },
    /// Show it in VS Code's explorer.
    Reveal { path: String },
    Build,
    /// Ask for the schema again.
    Describe,
}

// ---- paths and layers (pure) ---------------------------------------------------------

/// `a/b/c.png` → `a/b`; `c.png` → `""`.
pub fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

pub fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

pub fn extension(path: &str) -> Option<&str> {
    file_name(path).rsplit_once('.').map(|(_, ext)| ext)
}

/// `dir` + `name`, `/` separated.
pub fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() { name.to_owned() } else { format!("{dir}/{name}") }
}

/// `a/b` → `["", "a", "a/b"]`.
pub fn folders_down_to(dir: &str) -> Vec<&str> {
    let mut out = vec![""];
    for (i, c) in dir.char_indices() {
        if c == '/' {
            out.push(&dir[..i]);
        }
    }
    if !dir.is_empty() {
        out.push(dir);
    }
    out
}

/// A TOML file's top-level values. Tables and arrays are skipped (not
/// edited here).
pub fn parse_values(text: &str) -> Result<BTreeMap<String, PropertyValue>, String> {
    let doc = text.parse::<toml_edit::DocumentMut>().map_err(|err| err.message().to_owned())?;
    Ok(doc
        .iter()
        .filter_map(|(key, item)| {
            let value = match item.as_value()? {
                toml_edit::Value::Boolean(b) => PropertyValue::Bool(*b.value()),
                toml_edit::Value::Integer(i) => PropertyValue::Int(*i.value()),
                toml_edit::Value::Float(f) => PropertyValue::Float(*f.value()),
                toml_edit::Value::String(s) => PropertyValue::Text(s.value().clone()),
                _ => return None,
            };
            Some((key.to_owned(), value))
        })
        .collect())
}

/// `text` with `change` applied, keeping its comments and layout. `None`:
/// no settings are left in it, so the file can go (comments alone don't
/// keep it: a settings file with nothing set is just clutter).
pub fn edit_toml(text: &str, change: &PropertyChange) -> Result<Option<String>, String> {
    let mut doc = text.parse::<toml_edit::DocumentMut>().map_err(|err| err.message().to_owned())?;
    match change {
        PropertyChange::Set { name, value } => {
            let mut new = match value {
                PropertyValue::Bool(b) => toml_edit::Value::from(*b),
                PropertyValue::Int(i) => toml_edit::Value::from(*i),
                // Sliders give values like 47.38291; four decimals is plenty.
                PropertyValue::Float(f) => toml_edit::Value::from((f * 1e4).round() / 1e4),
                PropertyValue::Text(s) => toml_edit::Value::from(s.as_str()),
            };
            match doc.get_mut(name).and_then(|item| item.as_value_mut()) {
                Some(old) => {
                    // Keep the comment after it (`max_size = 512  # for phones`).
                    *new.decor_mut() = old.decor().clone();
                    *old = new;
                }
                None => doc[name.as_str()] = toml_edit::Item::Value(new),
            }
        }
        PropertyChange::Reset { name } => {
            // Comments above a key belong to it in toml_edit; keep them
            // (on the next key, or at the end) rather than lose what the
            // user wrote.
            let comment = doc
                .as_table()
                .key(name)
                .and_then(|key| key.leaf_decor().prefix())
                .and_then(|raw| raw.as_str())
                .filter(|prefix| prefix.contains('#'))
                .map(str::to_owned);
            let next = doc.iter().map(|(k, _)| k.to_owned()).skip_while(|k| k != name).nth(1);
            doc.remove(name);
            if let Some(comment) = comment {
                match next.as_deref().and_then(|next| doc.as_table_mut().key_mut(next)) {
                    Some(mut key) => {
                        let rest = key.leaf_decor().prefix().and_then(|raw| raw.as_str()).unwrap_or("").to_owned();
                        key.leaf_decor_mut().set_prefix(format!("{comment}{rest}"));
                    }
                    None => {
                        let rest = doc.trailing().as_str().unwrap_or("").to_owned();
                        doc.set_trailing(format!("{comment}{rest}"));
                    }
                }
            }
        }
    }
    Ok(if doc.as_table().is_empty() { None } else { Some(doc.to_string()) })
}

/// Characters no folder name may have on some system enso runs on
/// (Windows is the strictest), so a project stays portable.
const BAD_NAME_CHARS: &[char] = &['/', '\\', '<', '>', ':', '"', '|', '?', '*'];

/// The path of a new folder `name` in `parent`, or why it can't be made.
/// `taken`: whether a path is already used (compared without case: on
/// Windows and macOS `Icons` and `icons` are the same folder).
pub fn new_folder_path(parent: &str, name: &str, taken: impl Fn(&str) -> bool) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Type a name.".into());
    }
    if name.starts_with('.') {
        return Err("Names starting with a dot are hidden: the build skips them.".into());
    }
    if let Some(c) = name.chars().find(|c| BAD_NAME_CHARS.contains(c) || c.is_control()) {
        return Err(format!("A name can't contain {c:?}."));
    }
    if name.ends_with('.') {
        return Err("A name can't end with a dot.".into());
    }
    let path = join(parent, name);
    if taken(&path) {
        return Err(format!("{name} already exists here."));
    }
    Ok(path)
}

/// One kind's settings for one layer: what it inherits and what it sets.
#[derive(Debug, Clone, PartialEq)]
pub struct Resolved {
    /// Per property: the value from above, and which file it comes from.
    pub inherited: BTreeMap<String, (PropertyValue, String)>,
    /// What the edited layer sets; `Err`: its file can't be read.
    pub own: Result<BTreeMap<String, PropertyValue>, String>,
    /// Files above that can't be read (skipped).
    pub warnings: Vec<String>,
}

// ---- previews ------------------------------------------------------------------------

enum Preview {
    /// Asked for its bytes.
    Requested,
    Image { texture: TextureHandle, size: [u32; 2] },
    Font { family: FontFamily },
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreviewKind {
    Image,
    Font,
}

fn preview_kind(path: &str) -> Option<PreviewKind> {
    let ext = extension(path)?;
    if IMAGE_EXTENSIONS.iter().any(|e| e.eq_ignore_ascii_case(ext)) {
        Some(PreviewKind::Image)
    } else if FONT_EXTENSIONS.iter().any(|e| e.eq_ignore_ascii_case(ext)) {
        Some(PreviewKind::Font)
    } else {
        None
    }
}

/// TrueType, OpenType, or a collection.
fn looks_like_font(bytes: &[u8]) -> bool {
    matches!(bytes.get(..4), Some([0, 1, 0, 0] | b"OTTO" | b"true" | b"ttcf"))
}

// ---- the browser ---------------------------------------------------------------------

/// A settings file's edit waiting to be written.
struct Pending {
    /// The new text (`None`: delete the file).
    text: Option<String>,
    /// When it last changed.
    at: f64,
    /// The text before this run of edits, for undo.
    before: Option<String>,
}

/// The browser's panes, each a dockable tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentPane {
    Assets,
    Properties,
}

impl ContentPane {
    fn title(self) -> &'static str {
        match self {
            ContentPane::Assets => "Assets",
            ContentPane::Properties => "Properties",
        }
    }
}

fn default_layout() -> DockState<ContentPane> {
    let mut dock = DockState::new(vec![ContentPane::Assets]);
    let surface = dock.main_surface_mut();
    // The split keeps `fraction` of the node for the old pane (the assets).
    // (Folders are in VS Code's Projects view, under the content folder.)
    surface.split_right(NodeIndex::root(), 0.7, vec![ContentPane::Properties]);
    dock
}

/// The content browser: see the [module docs](self).
pub struct ContentBrowser {
    dock: DockState<ContentPane>,
    state: State,
}

/// Everything but the dock (so the panes can borrow it while the dock
/// draws them).
struct State {
    project: String,
    dirs: BTreeSet<String>,
    files: BTreeMap<String, FileInfo>,
    loaded: bool,
    schema: Option<ContentSchema>,
    schema_error: Option<String>,
    status: Option<String>,
    /// The folder shown.
    folder: String,
    /// The file whose settings are edited; `None`: the folder's.
    selected: Option<String>,
    previews: HashMap<String, (f64, Preview)>,
    /// Bytes waiting to be decoded (one per frame).
    decode: VecDeque<(String, f64, Vec<u8>)>,
    /// TOML edits not written yet, by path.
    pending: BTreeMap<String, Pending>,
    history: History,
    /// Names the next stash (unique for the panel's life).
    stashes: u64,
    /// A file or folder being renamed: (path, new name so far, focus).
    renaming: Option<(String, String, bool)>,
    /// Where things can be dropped, from the last frame: folder tiles first,
    /// then the assets pane (→ the current folder).
    drop_zones: Vec<(Rect, String)>,
    /// Where a drag is (from the page), for highlighting the target.
    drag_hover: Option<egui::Pos2>,
    now: f64,
    tile: f32,
    filter: String,
    /// A folder being named: (parent, name so far, focus the box next frame).
    new_folder: Option<(String, String, bool)>,
    outgoing: Vec<String>,
    error: Option<String>,
}

impl Default for ContentBrowser {
    fn default() -> Self {
        Self {
            dock: default_layout(),
            state: State {
                project: String::new(),
                dirs: BTreeSet::new(),
                files: BTreeMap::new(),
                loaded: false,
                schema: None,
                schema_error: None,
                status: None,
                folder: String::new(),
                selected: None,
                previews: HashMap::new(),
                decode: VecDeque::new(),
                pending: BTreeMap::new(),
                history: History::default(),
                stashes: 0,
                renaming: None,
                drop_zones: Vec::new(),
                drag_hover: None,
                now: 0.0,
                tile: 112.0,
                filter: String::new(),
                new_folder: None,
                outgoing: Vec::new(),
                error: None,
            },
        }
    }
}

impl ContentBrowser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Handle one message from the extension. Bad input is shown, never
    /// fatal.
    pub fn receive(&mut self, json: &str) {
        let s = &mut self.state;
        match serde_json::from_str::<ContentMessage>(json) {
            Ok(ContentMessage::Content { project, dirs, files }) => {
                s.project = project;
                s.dirs = dirs.into_iter().collect();
                s.files = files.into_iter().map(|f| (f.path.clone(), f)).collect();
                s.loaded = true;
                // Where we were may be gone.
                while !s.folder.is_empty() && !s.dirs.contains(&s.folder) {
                    s.folder = parent(&s.folder).to_owned();
                }
                if s.selected.as_ref().is_some_and(|p| !s.files.contains_key(p)) {
                    s.selected = None;
                }
            }
            Ok(ContentMessage::Schema { schema }) => {
                s.schema = Some(schema);
                s.schema_error = None;
                s.status = None;
            }
            Ok(ContentMessage::SchemaError { message }) => {
                s.schema_error = Some(message);
                s.status = None;
            }
            Ok(ContentMessage::Status { message }) => s.status = Some(message),
            Ok(ContentMessage::Bytes { path, mtime, data, error }) => {
                let bytes = data.ok_or_else(|| error.unwrap_or_else(|| "no data".into())).and_then(|data| {
                    base64::engine::general_purpose::STANDARD.decode(data).map_err(|err| err.to_string())
                });
                match bytes {
                    Ok(bytes) => s.decode.push_back((path, mtime, bytes)),
                    Err(err) => {
                        s.previews.insert(path, (mtime, Preview::Failed(err)));
                    }
                }
            }
            Ok(ContentMessage::Imported { paths }) => s.imported(paths),
            Ok(ContentMessage::OpError { message }) => s.error = Some(message),
            Ok(ContentMessage::Navigate { folder, select }) => {
                // A folder made outside the browser may be newer than the
                // last listing; the next one confirms it.
                if !folder.is_empty() {
                    s.dirs.insert(folder.clone());
                }
                s.open_folder(&folder);
                s.selected = select;
            }
            Ok(ContentMessage::TreeNewFolder { parent, name }) => {
                s.start_new_folder(&parent);
                if let Some((_, typed, _)) = &mut s.new_folder {
                    *typed = name;
                }
                if let Err(err) = s.create_folder() {
                    s.new_folder = None;
                    s.error = Some(err);
                }
            }
            Ok(ContentMessage::TreeRename { path, name }) => {
                s.start_rename(&path);
                if let Some((_, typed, _)) = &mut s.renaming {
                    *typed = name;
                }
                if let Err(err) = s.rename() {
                    s.renaming = None;
                    s.error = Some(err);
                }
            }
            Ok(ContentMessage::TreeDelete { path }) => s.delete(&path),
            Ok(ContentMessage::Unknown) => {}
            Err(err) => s.error = Some(format!("couldn't read a message: {err}")),
        }
    }

    /// Messages for the extension since the last call.
    pub fn take_outgoing(&mut self) -> Vec<String> {
        std::mem::take(&mut self.state.outgoing)
    }

    pub fn dock(&self) -> &DockState<ContentPane> {
        &self.dock
    }

    pub fn reset_layout(&mut self) {
        self.dock = default_layout();
    }

    /// The folder shown.
    pub fn folder(&self) -> &str {
        &self.state.folder
    }

    /// Show `dir` (and edit its settings).
    pub fn open_folder(&mut self, dir: &str) {
        self.state.open_folder(dir);
    }

    /// Edit `path`'s settings; `None`: the folder's.
    pub fn select(&mut self, path: Option<&str>) {
        self.state.selected = path.map(str::to_owned);
    }

    /// Undo the last change (if any).
    pub fn undo(&mut self) {
        self.state.undo();
    }

    pub fn redo(&mut self) {
        self.state.redo();
    }

    /// Delete a file (with its own settings file) or folder: to the OS
    /// trash, undoably.
    pub fn delete(&mut self, path: &str) {
        self.state.delete(path);
    }

    /// Start renaming `path` (a file or folder).
    pub fn start_rename(&mut self, path: &str) {
        self.state.start_rename(path);
    }

    /// Rename what's being renamed to `name`. The error says why not.
    pub fn rename(&mut self, name: &str) -> Result<(), String> {
        if let Some((_, typed, _)) = &mut self.state.renaming {
            *typed = name.to_owned();
        }
        self.state.rename()
    }

    /// The folder (relative to the content folder) something dropped at
    /// `pos` (in points from the canvas's top left) should go into: the
    /// folder under it, else the folder shown. `None`: not over the
    /// browser's drop areas.
    pub fn drop_target(&self, pos: egui::Pos2) -> Option<String> {
        drop_target(&self.state.drop_zones, pos)
    }

    /// Where things can be dropped (for the page, which asks between frames).
    pub fn drop_zones(&self) -> Vec<(Rect, String)> {
        self.state.drop_zones.clone()
    }

    /// A drag is over the page at `pos` (`None`: it left or dropped).
    pub fn set_drag_hover(&mut self, pos: Option<egui::Pos2>) {
        self.state.drag_hover = pos;
    }

    /// Start naming a new folder in `parent` (shown when it's the current
    /// folder).
    pub fn start_new_folder(&mut self, parent: &str) {
        self.state.start_new_folder(parent);
    }

    /// Make the folder being named, called `name`. The error says why not.
    pub fn create_folder(&mut self, name: &str) -> Result<(), String> {
        if let Some((_, typed, _)) = &mut self.state.new_folder {
            *typed = name.to_owned();
        }
        self.state.create_folder()
    }

    /// The settings of `kind` for `path` (a file) or, with `None`, for the
    /// current folder.
    pub fn resolve(&self, kind: &ContentKind, path: Option<&str>) -> Resolved {
        self.state.resolve(kind, path)
    }

    /// Apply an inspector change to `kind`'s settings of `path` (or the
    /// folder's); written after a pause ([`flush`](Self::flush)).
    pub fn change(&mut self, kind: &ContentKind, path: Option<&str>, change: &PropertyChange) {
        self.state.change(kind, path, change);
    }

    /// Write edits that have waited [`WRITE_DELAY`] (all of them with
    /// `force`).
    pub fn flush(&mut self, now: f64, force: bool) {
        self.state.flush(now, force);
    }

    /// The whole UI: toolbar, then the docked panes.
    pub fn ui(&mut self, ui: &mut Ui) {
        icons::install(ui.ctx());
        self.state.now = ui.input(|i| i.time);
        self.state.decode_one(ui.ctx());
        self.state.flush(self.state.now, false);
        if !self.state.pending.is_empty() {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(WRITE_DELAY));
        }
        self.state.drop_zones.clear();
        self.state.shortcuts(ui.ctx());

        let mut reset = false;
        egui::Panel::top("toolbar").show(ui, |ui| {
            ui.horizontal(|ui| {
                let s = &mut self.state;
                ui.strong(if s.project.is_empty() { "enso content" } else { &s.project });
                if let Some(status) = &s.status {
                    ui.spinner();
                    ui.weak(status);
                }
                if let Some(err) = &s.error {
                    ui.colored_label(ui.visuals().error_fg_color, err);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let redo = s.history.next_redo().map(Action::label);
                    let button = ui.add_enabled(redo.is_some(), egui::Button::new(format!("{} Redo", icons::REDO)));
                    if button.on_hover_text(redo.map_or("Nothing to redo".into(), |l| format!("Redo {l} (Ctrl+Shift+Z)"))).clicked() {
                        s.redo();
                    }
                    let undo = s.history.next_undo().map(Action::label);
                    let button = ui.add_enabled(undo.is_some(), egui::Button::new(format!("{} Undo", icons::DISCARD)));
                    if button.on_hover_text(undo.map_or("Nothing to undo".into(), |l| format!("Undo {l} (Ctrl+Z)"))).clicked() {
                        s.undo();
                    }
                    ui.separator();
                    let build = format!("{} Build", icons::PACKAGE);
                    if ui.button(build).on_hover_text("Compile what changed (enso-content-builder)").clicked() {
                        s.flush(s.now, true);
                        s.post(&ContentRequest::Build);
                    }
                    if ui.button("Reset layout").on_hover_text("Put the panes back where they started").clicked() {
                        reset = true;
                    }
                    if !s.pending.is_empty() {
                        ui.weak("saving…");
                    }
                });
            });
        });
        if reset {
            self.reset_layout();
        }
        // A fill behind the dock: on the web the canvas clears to black,
        // which would show through the tabs' rounded corners.
        let fill = egui::Frame::NONE.fill(ui.visuals().panel_fill);
        egui::CentralPanel::default().frame(fill).show(ui, |ui| {
            DockArea::new(&mut self.dock)
                .id(egui::Id::unique("enso-content-dock"))
                .show_leaf_collapse_buttons(false)
                .show_leaf_close_all_buttons(false)
                .show_inside(ui, &mut Panes { state: &mut self.state });
        });
    }
}

impl State {
    fn post(&mut self, request: &impl Serialize) {
        match serde_json::to_string(request) {
            Ok(json) => self.outgoing.push(json),
            Err(err) => self.error = Some(err.to_string()),
        }
    }

    fn open_folder(&mut self, dir: &str) {
        self.folder = dir.to_owned();
        self.selected = None;
        // Naming a folder somewhere else: give up on it.
        if self.new_folder.as_ref().is_some_and(|(parent, _, _)| parent != dir) {
            self.new_folder = None;
        }
    }

    fn start_new_folder(&mut self, parent: &str) {
        self.open_folder(parent);
        self.new_folder = Some((parent.to_owned(), String::new(), true));
    }

    /// Whether `path` is used by a folder or file (without case).
    fn taken(&self, path: &str) -> bool {
        let path = path.to_lowercase();
        self.dirs.iter().chain(self.files.keys()).any(|p| p.to_lowercase() == path)
    }

    /// The path the folder being named would get, or why it can't.
    fn new_folder_check(&self) -> Result<String, String> {
        let Some((parent, name, _)) = &self.new_folder else { return Err("Not naming a folder.".into()) };
        new_folder_path(parent, name, |p| self.taken(p))
    }

    fn create_folder(&mut self) -> Result<(), String> {
        let path = self.new_folder_check()?;
        self.new_folder = None;
        // Shown now; the extension's listing confirms it.
        self.dirs.insert(path.clone());
        self.post(&ContentRequest::CreateFolder { path: path.clone() });
        let stash = self.new_stash();
        self.history.push(Action::Created { paths: vec![path], stash });
        Ok(())
    }

    /// A file's text, with edits not yet written.
    fn text(&self, path: &str) -> Option<&str> {
        match self.pending.get(path) {
            Some(pending) => pending.text.as_deref(),
            None => self.files.get(path).and_then(|f| f.text.as_deref()),
        }
    }

    fn exists(&self, path: &str) -> bool {
        match self.pending.get(path) {
            Some(pending) => pending.text.is_some(),
            None => self.files.contains_key(path),
        }
    }

    /// The file a layer is stored in: the file's own, or the folder's.
    fn layer_file(&self, kind: &ContentKind, path: Option<&str>) -> String {
        match path {
            Some(path) => format!("{path}.toml"),
            None => join(&self.folder, &kind.config),
        }
    }

    fn resolve(&self, kind: &ContentKind, path: Option<&str>) -> Resolved {
        let mut inherited: BTreeMap<String, (PropertyValue, String)> =
            kind.properties.iter().map(|p| (p.name.clone(), (p.default.clone(), "default".to_owned()))).collect();
        let mut warnings = Vec::new();
        // Folder files above the edited layer: down to the file's folder,
        // or to (not including) the current folder.
        let (dir, include_last) = match path {
            Some(path) => (parent(path), true),
            None => (self.folder.as_str(), false),
        };
        let mut folders = folders_down_to(dir);
        if !include_last {
            folders.pop();
        }
        for folder in folders {
            let file = join(folder, &kind.config);
            let Some(text) = self.text(&file) else { continue };
            match parse_values(text) {
                Ok(values) => {
                    for (key, value) in values {
                        if let Some(slot) = inherited.get_mut(&key) {
                            *slot = (value, file.clone());
                        }
                    }
                }
                Err(err) => warnings.push(format!("{file}: {err} (skipped)")),
            }
        }
        let own_file = self.layer_file(kind, path);
        let own = match self.text(&own_file) {
            Some(text) => parse_values(text).map_err(|err| format!("{own_file}: {err}")),
            None => Ok(BTreeMap::new()),
        };
        Resolved { inherited, own, warnings }
    }

    fn change(&mut self, kind: &ContentKind, path: Option<&str>, change: &PropertyChange) {
        let file = self.layer_file(kind, path);
        let text = self.text(&file).unwrap_or("").to_owned();
        match edit_toml(&text, change) {
            Ok(new) => {
                let before = match self.pending.remove(&file) {
                    Some(pending) => pending.before,
                    None => self.files.get(&file).and_then(|f| f.text.clone()),
                };
                let existed = self.files.contains_key(&file);
                if new.is_none() && !existed {
                    // Never written: nothing to delete.
                } else {
                    self.pending.insert(file, Pending { text: new, at: self.now, before });
                }
            }
            Err(err) => self.error = Some(format!("{file}: {err}")),
        }
    }

    fn flush(&mut self, now: f64, force: bool) {
        let due: Vec<String> = self
            .pending
            .iter()
            .filter(|(_, pending)| force || now - pending.at >= WRITE_DELAY)
            .map(|(path, _)| path.clone())
            .collect();
        for path in due {
            let Some(Pending { text, before, .. }) = self.pending.remove(&path) else { continue };
            if text == before {
                // Changed and changed back (modify on, then off): nothing to do.
                continue;
            }
            self.history.push(Action::Settings { path: path.clone(), before, after: text.clone() });
            self.send(match text {
                Some(text) => FileRequest::Write { path, text },
                None => FileRequest::Delete { path },
            });
        }
    }

    /// Ask the extension for `request`, and show its effect now (the next
    /// listing confirms it).
    fn send(&mut self, request: FileRequest) {
        self.apply_locally(&request);
        self.post(&request);
    }

    fn apply_locally(&mut self, request: &FileRequest) {
        match request {
            FileRequest::Write { path, text } => {
                let mtime = self.files.get(path).map_or(0.0, |f| f.mtime);
                let info = FileInfo { path: path.clone(), size: text.len() as u64, mtime, text: Some(text.clone()) };
                self.files.insert(path.clone(), info);
            }
            FileRequest::Delete { path } => {
                self.files.remove(path);
            }
            FileRequest::Trash { paths, .. } | FileRequest::Stash { paths, .. } => {
                for path in paths {
                    self.forget(path);
                }
            }
            // What comes back is in the next listing.
            FileRequest::Restore { .. } => {}
            FileRequest::Rename { pairs } => {
                for (from, to) in pairs {
                    self.move_locally(from, to);
                }
            }
        }
    }

    /// Drop `path` and everything under it from the view.
    fn forget(&mut self, path: &str) {
        let inside = |p: &String| p == path || p.starts_with(&format!("{path}/"));
        self.files.retain(|p, _| !inside(p));
        self.dirs.retain(|p| !inside(p));
        self.previews.retain(|p, _| !inside(p));
        if self.selected.as_ref().is_some_and(inside) {
            self.selected = None;
        }
        if inside(&self.folder) {
            self.folder = parent(path).to_owned();
        }
    }

    /// Move `from` (and everything under it) to `to` in the view.
    fn move_locally(&mut self, from: &str, to: &str) {
        let moved = |p: &str| -> Option<String> {
            if p == from {
                Some(to.to_owned())
            } else {
                p.strip_prefix(&format!("{from}/")).map(|rest| format!("{to}/{rest}"))
            }
        };
        self.files = std::mem::take(&mut self.files)
            .into_iter()
            .map(|(p, mut f)| match moved(&p) {
                Some(new) => {
                    f.path = new.clone();
                    (new, f)
                }
                None => (p, f),
            })
            .collect();
        self.dirs = std::mem::take(&mut self.dirs).into_iter().map(|p| moved(&p).unwrap_or(p)).collect();
        self.previews.retain(|p, _| moved(p).is_none());
        if let Some(new) = self.selected.as_deref().and_then(moved) {
            self.selected = Some(new);
        }
        if let Some(new) = moved(&self.folder) {
            self.folder = new;
        }
    }

    /// A name for a new stash (unique for the panel's life).
    fn new_stash(&mut self) -> String {
        self.stashes += 1;
        format!("s{}", self.stashes)
    }

    fn undo(&mut self) {
        // Edits still waiting are a step of their own: write them first.
        self.flush(self.now, true);
        if let Some(action) = self.history.undo() {
            for request in action.undo() {
                self.send(request);
            }
        }
    }

    fn redo(&mut self) {
        self.flush(self.now, true);
        if let Some(action) = self.history.redo() {
            for request in action.redo() {
                self.send(request);
            }
        }
    }

    /// What deleting `path` removes: a file takes its own settings file along.
    fn with_settings(&self, path: &str) -> Vec<String> {
        let mut paths = vec![path.to_owned()];
        let own = format!("{path}.toml");
        if self.files.contains_key(path) && self.exists(&own) {
            paths.push(own);
        }
        paths
    }

    fn delete(&mut self, path: &str) {
        if path.is_empty() {
            return; // the content folder itself
        }
        self.flush(self.now, true);
        let paths = self.with_settings(path);
        let stash = self.new_stash();
        let action = Action::Deleted { paths, stash };
        for request in action.redo() {
            self.send(request);
        }
        self.history.push(action);
    }

    fn start_rename(&mut self, path: &str) {
        if !path.is_empty() {
            self.renaming = Some((path.to_owned(), file_name(path).to_owned(), true));
        }
    }

    /// The pairs renaming would do, or why it can't.
    fn rename_check(&self) -> Result<Vec<(String, String)>, String> {
        let Some((path, name, _)) = &self.renaming else { return Err("Not renaming.".into()) };
        if name.trim() == file_name(path) {
            return Ok(Vec::new());
        }
        let own = format!("{path}.toml");
        let has_own = self.files.contains_key(path.as_str()) && self.exists(&own);
        // Taken, unless by itself (a change of case only).
        let taken = |p: &str| !p.eq_ignore_ascii_case(path) && self.taken(p);
        let to = new_folder_path(parent(path), name, taken)?;
        let mut pairs = vec![(path.clone(), to.clone())];
        if has_own {
            let to_own = format!("{to}.toml");
            if self.taken(&to_own) && !to_own.eq_ignore_ascii_case(&own) {
                return Err(format!("{} already exists here.", file_name(&to_own)));
            }
            pairs.push((own, to_own));
        }
        Ok(pairs)
    }

    fn rename(&mut self) -> Result<(), String> {
        let pairs = self.rename_check()?;
        self.renaming = None;
        if pairs.is_empty() {
            return Ok(());
        }
        self.flush(self.now, true);
        let action = Action::Renamed { pairs };
        for request in action.redo() {
            self.send(request);
        }
        self.history.push(action);
        Ok(())
    }

    /// A drop was copied in: undoable like a new folder.
    fn imported(&mut self, paths: Vec<String>) {
        if paths.is_empty() {
            return;
        }
        let stash = self.new_stash();
        self.history.push(Action::Created { paths, stash });
    }

    /// Ctrl/Cmd+Z, Ctrl/Cmd+Shift+Z or Ctrl+Y, Delete, F2: not while
    /// typing (text boxes have their own undo).
    fn shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let (undo, redo, delete, rename) = ctx.input(|i| {
            let z = i.modifiers.command && i.key_pressed(egui::Key::Z);
            (
                z && !i.modifiers.shift,
                (z && i.modifiers.shift) || (i.modifiers.ctrl && i.key_pressed(egui::Key::Y)),
                i.key_pressed(egui::Key::Delete) || (i.modifiers.command && i.key_pressed(egui::Key::Backspace)),
                i.key_pressed(egui::Key::F2),
            )
        });
        if undo {
            self.undo();
        } else if redo {
            self.redo();
        } else if let Some(selected) = self.selected.clone() {
            if delete {
                self.delete(&selected);
            } else if rename {
                self.start_rename(&selected);
            }
        }
    }

    /// Decode one file's preview (they can be big: one per frame keeps
    /// the UI responsive).
    fn decode_one(&mut self, ctx: &egui::Context) {
        let Some((path, mtime, bytes)) = self.decode.pop_front() else { return };
        let preview = match preview_kind(&path) {
            Some(PreviewKind::Image) => match image::load_from_memory(&bytes) {
                Ok(image) => {
                    let size = [image.width(), image.height()];
                    let thumb = image.thumbnail(THUMB_SIDE, THUMB_SIDE).to_rgba8();
                    let pixels = egui::ColorImage::from_rgba_unmultiplied(
                        [thumb.width() as usize, thumb.height() as usize],
                        thumb.as_raw(),
                    );
                    let texture = ctx.load_texture(format!("content:{path}"), pixels, egui::TextureOptions::LINEAR);
                    Preview::Image { texture, size }
                }
                Err(err) => Preview::Failed(err.to_string()),
            },
            Some(PreviewKind::Font) if looks_like_font(&bytes) => {
                // A family of its own, named by path and time, so a
                // changed file is loaded again.
                let name = format!("content:{path}@{mtime}");
                let family = FontFamily::Name(name.as_str().into());
                ctx.add_font(egui::epaint::text::FontInsert {
                    name,
                    data: egui::FontData::from_owned(bytes),
                    families: vec![egui::epaint::text::InsertFontFamily {
                        family: family.clone(),
                        priority: egui::epaint::text::FontPriority::Highest,
                    }],
                });
                Preview::Font { family }
            }
            Some(PreviewKind::Font) => Preview::Failed("not a TrueType or OpenType font".into()),
            None => return,
        };
        self.previews.insert(path, (mtime, preview));
        ctx.request_repaint();
    }

    /// The preview of `path`, asking for its bytes the first time (and
    /// when the file changed).
    fn preview(&mut self, path: &str) -> Option<&Preview> {
        preview_kind(path)?;
        let mtime = self.files.get(path).map_or(0.0, |f| f.mtime);
        let stale = self.previews.get(path).is_none_or(|(at, _)| *at != mtime);
        if stale {
            self.previews.insert(path.to_owned(), (mtime, Preview::Requested));
            self.post(&ContentRequest::Read { path: path.to_owned() });
        }
        self.previews.get(path).map(|(_, p)| p)
    }

    /// Settings files are shown on their files' tiles, not as tiles.
    fn is_settings_file(&self, path: &str) -> bool {
        let Some(stem) = path.strip_suffix(".toml") else { return false };
        self.files.contains_key(stem) || self.schema.as_ref().is_some_and(|s| s.kind_for_config(file_name(path)).is_some())
    }

    fn kind_of(&self, path: &str) -> Option<&ContentKind> {
        self.schema.as_ref()?.kind_for_extension(extension(path)?)
    }

    /// What's in `dir`: its folders, then its files (settings files left
    /// out), filtered.
    fn entries(&self, dir: &str) -> (Vec<String>, Vec<String>) {
        let filter = self.filter.to_lowercase();
        let keep = |path: &str| filter.is_empty() || file_name(path).to_lowercase().contains(&filter);
        let dirs = self.dirs.iter().filter(|d| parent(d) == dir && keep(d)).cloned().collect();
        let files = self
            .files
            .keys()
            .filter(|f| parent(f) == dir && keep(f) && !self.is_settings_file(f))
            .cloned()
            .collect();
        (dirs, files)
    }
}

// ---- panes ---------------------------------------------------------------------------

struct Panes<'a> {
    state: &'a mut State,
}

impl TabViewer for Panes<'_> {
    type Tab = ContentPane;

    fn id(&mut self, pane: &mut ContentPane) -> egui::Id {
        egui::Id::unique(("enso-content-pane", pane.title()))
    }

    fn title(&mut self, pane: &mut ContentPane) -> egui::WidgetText {
        pane.title().into()
    }

    fn ui(&mut self, ui: &mut Ui, pane: &mut ContentPane) {
        match pane {
            ContentPane::Assets => assets(ui, self.state),
            ContentPane::Properties => properties(ui, self.state),
        }
    }

    fn is_closeable(&self, _pane: &ContentPane) -> bool {
        false
    }

    // The assets pane scrolls its tiles itself (its toolbar stays put).
    fn scroll_bars(&self, pane: &ContentPane) -> [bool; 2] {
        [false, *pane != ContentPane::Assets]
    }
}

fn assets(ui: &mut Ui, s: &mut State) {
    // Path, filter, tile size.
    ui.horizontal(|ui| {
        let up = ui.add_enabled(!s.folder.is_empty(), egui::Button::new(icons::ARROW_UP.to_string()).frame(false));
        if up.on_hover_text("Up a folder").clicked() {
            let up = parent(&s.folder).to_owned();
            s.open_folder(&up);
        }
        if ui.add(egui::Button::new(format!("{} content", icons::HOME)).frame(false)).clicked() {
            s.open_folder("");
        }
        let folders: Vec<String> = folders_down_to(&s.folder).iter().skip(1).map(|f| (*f).to_owned()).collect();
        for dir in folders {
            ui.weak("›");
            if ui.add(egui::Button::new(file_name(&dir)).frame(false)).clicked() {
                s.open_folder(&dir);
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add(egui::Slider::new(&mut s.tile, 64.0..=192.0).show_value(false)).on_hover_text("Tile size");
            ui.add(egui::TextEdit::singleline(&mut s.filter).hint_text("Filter").desired_width(120.0));
            // VS Code opens files dropped on a webview unless Shift is held,
            // so importing has a button (and the Projects view takes drops).
            ui.add_enabled_ui(s.loaded, |ui| {
                ui.menu_button(format!("{} Import", icons::IMPORT), |ui| {
                    for (label, folders) in [("Files…", false), ("Folders…", true)] {
                        if ui.button(label).clicked() {
                            s.post(&ContentRequest::ImportDialog { target: s.folder.clone(), folders });
                        }
                    }
                    ui.separator();
                    ui.weak(DROP_HINT);
                })
                .response
                .on_hover_text(format!("Copy files or folders in here.\n{DROP_HINT}"));
            });
            let new = ui.add_enabled(s.loaded, egui::Button::new(format!("{} New Folder", icons::NEW_FOLDER)));
            if new.on_hover_text("Make a folder here").clicked() {
                let here = s.folder.clone();
                s.start_new_folder(&here);
            }
        });
    });
    if s.new_folder.as_ref().is_some_and(|(parent, _, _)| *parent == s.folder) {
        new_folder_row(ui, s);
    }
    if s.renaming.is_some() {
        rename_row(ui, s);
    }
    ui.separator();

    if !s.loaded {
        ui.weak("Reading content/…");
        return;
    }
    let (dirs, files) = s.entries(&s.folder.clone());
    // Dropping anywhere on the pane (not on a folder) puts things here.
    let pane = ui.available_rect_before_wrap();
    let folder_zone = (pane, s.folder.clone());
    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        // Clicking the background (not a tile) edits the folder's settings.
        let background = ui.interact(ui.max_rect(), ui.scope_id().with("background"), Sense::click());
        if background.clicked() {
            s.selected = None;
        }
        background.context_menu(|ui| {
            if ui.button(format!("{} New Folder…", icons::NEW_FOLDER)).clicked() {
                let here = s.folder.clone();
                s.start_new_folder(&here);
            }
            ui.separator();
            ui.weak(DROP_HINT);
        });
        if dirs.is_empty() && files.is_empty() {
            if s.filter.is_empty() {
                ui.weak("This folder is empty.");
                ui.weak(DROP_HINT);
            } else {
                ui.weak("Nothing matches the filter.");
            }
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            for dir in &dirs {
                let response = tile(ui, s, dir, true);
                s.drop_zones.push((response.rect, dir.clone()));
                if response.clicked() {
                    s.open_folder(dir);
                }
                response.context_menu(|ui| {
                    if ui.button("Open").clicked() {
                        s.open_folder(dir);
                    }
                    item_menu(ui, s, dir);
                });
            }
            for file in &files {
                let response = tile(ui, s, file, false);
                if response.double_clicked() {
                    s.post(&ContentRequest::Open { path: file.clone() });
                } else if response.clicked() {
                    s.selected = Some(file.clone());
                }
                response.context_menu(|ui| {
                    if ui.button("Open").clicked() {
                        s.post(&ContentRequest::Open { path: file.clone() });
                    }
                    if ui.button("Reveal in Explorer").clicked() {
                        s.post(&ContentRequest::Reveal { path: file.clone() });
                    }
                    let own = format!("{file}.toml");
                    if s.exists(&own) && ui.button(format!("Open {}", file_name(&own))).clicked() {
                        s.post(&ContentRequest::Open { path: own });
                    }
                    item_menu(ui, s, file);
                });
            }
        });
    });
    // A drop here (not on a folder tile): outline the pane.
    if s.drag_hover.is_some_and(|p| pane.contains(p) && drop_target(&s.drop_zones, p).is_none()) {
        let accent = ui.visuals().selection.stroke.color;
        ui.painter().rect_stroke(pane.shrink(2.0), 6.0, egui::Stroke::new(2.0, accent), egui::StrokeKind::Inside);
    }
    // Last: folder tiles win over the pane.
    s.drop_zones.push(folder_zone);
}

/// Rename and Delete, for a file's or folder's context menu.
fn item_menu(ui: &mut Ui, s: &mut State, path: &str) {
    ui.separator();
    if ui.button(format!("{} Rename…", icons::RENAME)).on_hover_text("F2").clicked() {
        s.start_rename(path);
    }
    let delete = ui.button(format!("{} Delete", icons::TRASH));
    if delete.on_hover_text("Move to the trash (Delete; Ctrl+Z brings it back)").clicked() {
        s.delete(path);
    }
}

/// Renaming: a name box, Rename and Cancel. Enter renames, Escape cancels.
fn rename_row(ui: &mut Ui, s: &mut State) {
    let check = s.rename_check();
    let Some((path, name, focus)) = &mut s.renaming else { return };
    let mut rename = false;
    let mut cancel = false;
    ui.horizontal(|ui| {
        ui.label(format!("{} Rename {} to", icons::RENAME, file_name(path)));
        let edit = ui.add(egui::TextEdit::singleline(name).desired_width(200.0));
        if std::mem::take(focus) {
            edit.request_focus();
            // Select the name without its extension, as file managers do.
            let stem = name.rfind('.').filter(|i| *i > 0).unwrap_or(name.len());
            let range = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(stem));
            if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), edit.id) {
                state.cursor.set_char_range(Some(range));
                state.store(ui.ctx(), edit.id);
            }
        }
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        cancel = ui.input(|i| i.key_pressed(egui::Key::Escape));
        rename = ui.add_enabled(check.is_ok(), egui::Button::new("Rename")).clicked() || (enter && check.is_ok());
        cancel |= ui.button("Cancel").clicked();
        if let Err(why) = &check {
            ui.colored_label(ui.visuals().warn_fg_color, why);
        }
    });
    if rename {
        if let Err(err) = s.rename() {
            s.error = Some(err);
        }
    } else if cancel {
        s.renaming = None;
    }
}

/// The folder for a drop at `pos`: the first zone containing it (folder
/// tiles come before the pane).
pub fn drop_target(zones: &[(Rect, String)], pos: egui::Pos2) -> Option<String> {
    zones.iter().find(|(rect, _)| rect.contains(pos)).map(|(_, dir)| dir.clone())
}

/// Naming a new folder: a name box, Create and Cancel. Enter creates,
/// Escape cancels.
fn new_folder_row(ui: &mut Ui, s: &mut State) {
    let check = s.new_folder_check();
    let Some((_, name, focus)) = &mut s.new_folder else { return };
    let mut create = false;
    let mut cancel = false;
    ui.horizontal(|ui| {
        ui.label(icons::NEW_FOLDER.to_string());
        let edit = ui.add(egui::TextEdit::singleline(name).hint_text("Folder name").desired_width(200.0));
        if std::mem::take(focus) {
            edit.request_focus();
        }
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        cancel = ui.input(|i| i.key_pressed(egui::Key::Escape));
        create = ui.add_enabled(check.is_ok(), egui::Button::new("Create")).clicked() || (enter && check.is_ok());
        cancel |= ui.button("Cancel").clicked();
        if let Err(why) = &check
            && !name.trim().is_empty()
        {
            ui.colored_label(ui.visuals().warn_fg_color, why);
        }
    });
    if create {
        if let Err(err) = s.create_folder() {
            s.error = Some(err);
        }
    } else if cancel {
        s.new_folder = None;
    }
}

/// One tile: a preview square and the name under it.
fn tile(ui: &mut Ui, s: &mut State, path: &str, is_dir: bool) -> egui::Response {
    let side = s.tile;
    let text_height = 34.0;
    let (rect, response) = ui.allocate_exact_size(vec2(side, side + text_height), Sense::click());
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let visuals = ui.visuals().clone();
    let selected = !is_dir && s.selected.as_deref() == Some(path);
    let drop_here = is_dir && s.drag_hover.is_some_and(|p| rect.contains(p));
    let fill = if selected || drop_here {
        visuals.selection.bg_fill
    } else if response.hovered() {
        visuals.widgets.hovered.weak_bg_fill
    } else {
        Color32::TRANSPARENT
    };
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6.0, fill);
    let art = Rect::from_min_size(rect.min + vec2(6.0, 6.0), Vec2::splat(side - 12.0));
    painter.rect_filled(art, 4.0, visuals.extreme_bg_color);

    let icon = |painter: &egui::Painter, glyph: char, color: Color32| {
        painter.text(art.center(), Align2::CENTER_CENTER, glyph, FontId::proportional(side * 0.4), color);
    };
    if is_dir {
        icon(&painter, icons::FOLDER, visuals.weak_text_color());
    } else {
        match s.preview(path) {
            Some(Preview::Image { texture, size }) => {
                let fit = Vec2::new(size[0] as f32, size[1] as f32);
                let scale = (art.width() / fit.x).min(art.height() / fit.y);
                let image = Rect::from_center_size(art.center(), fit * scale);
                painter.image(texture.id(), image, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
            }
            Some(Preview::Font { family }) => {
                let font = FontId::new(side * 0.34, family.clone());
                painter.text(art.center(), Align2::CENTER_CENTER, "Aa", font, visuals.strong_text_color());
            }
            Some(Preview::Failed(_)) => icon(&painter, icons::WARNING, visuals.warn_fg_color),
            Some(Preview::Requested) => icon(&painter, icons::FILE_MEDIA, visuals.weak_text_color()),
            None => icon(&painter, icons::FILE_BINARY, visuals.weak_text_color()),
        }
        // A dot: this file has settings of its own.
        if s.exists(&format!("{path}.toml")) {
            let accent = visuals.selection.stroke.color;
            painter.circle_filled(art.right_top() + vec2(-8.0, 8.0), 4.0, accent);
        }
    }

    let name = file_name(path).to_owned();
    let galley = ui.painter().layout(
        name.clone(),
        FontId::proportional(12.0),
        if selected { visuals.selection.stroke.color } else { visuals.text_color() },
        side - 8.0,
    );
    // One line, elided: re-layout with truncation if it wrapped.
    let galley = if galley.rows.len() > 1 {
        let mut job = egui::text::LayoutJob::simple_singleline(name.clone(), FontId::proportional(12.0), visuals.text_color());
        job.wrap = egui::text::TextWrapping::truncate_at_width(side - 8.0);
        ui.painter().layout_job(job)
    } else {
        galley
    };
    let text_pos = egui::pos2(rect.center().x - galley.size().x / 2.0, art.bottom() + 6.0);
    painter.galley(text_pos, galley, visuals.text_color());
    let kind = if is_dir { "folder".to_owned() } else { s.kind_of(path).map_or_else(String::new, |k| k.kind.clone()) };
    painter.text(
        egui::pos2(rect.center().x, art.bottom() + 22.0),
        Align2::CENTER_TOP,
        kind,
        FontId::proportional(10.0),
        visuals.weak_text_color(),
    );
    response.on_hover_text(path)
}

fn properties(ui: &mut Ui, s: &mut State) {
    let Some(schema) = s.schema.clone() else {
        match (&s.schema_error, &s.status) {
            (Some(err), _) => {
                ui.colored_label(ui.visuals().error_fg_color, "Couldn't read the importers' settings:");
                ui.label(RichText::new(err).monospace().small());
                if ui.button(format!("{} Try again", icons::REFRESH)).clicked() {
                    s.schema_error = None;
                    s.post(&ContentRequest::Describe);
                }
            }
            (None, Some(status)) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.weak(status);
                });
            }
            (None, None) => {
                ui.weak("Waiting for the importers' settings…");
            }
        }
        return;
    };

    ui.weak(format!("Click {} to modify a value.", icons::EDIT));
    ui.add_space(4.0);
    match s.selected.clone() {
        Some(path) => file_properties(ui, s, &schema, &path),
        None => folder_properties(ui, s, &schema),
    }
}

fn file_properties(ui: &mut Ui, s: &mut State, schema: &ContentSchema, path: &str) {
    // Preview, name and facts.
    let width = ui.available_width();
    let mut facts = Vec::new();
    match s.preview(path) {
        Some(Preview::Image { texture, size }) => {
            let fit = vec2(size[0] as f32, size[1] as f32);
            let scale = (width / fit.x).min(200.0 / fit.y).min(1.0);
            ui.vertical_centered(|ui| ui.image((texture.id(), fit * scale)));
            facts.push(format!("{}×{}", size[0], size[1]));
        }
        Some(Preview::Font { family }) => {
            let family = family.clone();
            ui.label(RichText::new("Aa Bb Cc 123").font(FontId::new(32.0, family.clone())));
            ui.label(RichText::new("The quick brown fox jumps over the lazy dog ♯♭").font(FontId::new(15.0, family)));
        }
        Some(Preview::Failed(err)) => {
            let err = err.clone();
            ui.colored_label(ui.visuals().warn_fg_color, format!("{} No preview: {err}", icons::WARNING));
        }
        _ => {}
    }
    ui.add_space(4.0);
    ui.label(RichText::new(file_name(path)).heading());
    if let Some(file) = s.files.get(path) {
        facts.insert(0, size_text(file.size));
    }
    let kind = schema.kind_for_extension(extension(path).unwrap_or("")).cloned();
    if let Some(kind) = &kind {
        facts.insert(0, kind.kind.clone());
    }
    ui.weak(facts.join(" · "));
    ui.separator();

    let Some(kind) = kind else {
        let ext = extension(path).unwrap_or("");
        ui.weak(format!("No importer handles .{ext} files: the build leaves this file alone."));
        return;
    };
    layer_editor(ui, s, &kind, Some(path));
}

fn folder_properties(ui: &mut Ui, s: &mut State, schema: &ContentSchema) {
    for kind in &schema.kinds {
        let title = enso_ui::humanize(&kind.kind);
        egui::CollapsingHeader::new(RichText::new(title).strong())
            .id_salt(("folder-kind", &kind.kind))
            .default_open(true)
            .show(ui, |ui| layer_editor(ui, s, kind, None));
    }
}

/// The inspector for one layer: `kind`'s settings of `path`, or of the
/// current folder.
fn layer_editor(ui: &mut Ui, s: &mut State, kind: &ContentKind, path: Option<&str>) {
    let file = s.layer_file(kind, path);
    let resolved = s.resolve(kind, path);
    for warning in &resolved.warnings {
        ui.colored_label(ui.visuals().warn_fg_color, format!("{} {warning}", icons::WARNING));
    }
    let own = match resolved.own {
        Ok(own) => own,
        Err(err) => {
            // Don't edit a file we can't read: writing would lose it.
            ui.colored_label(ui.visuals().error_fg_color, format!("Can't read {err}"));
            if ui.button(format!("Open {}", file_name(&file))).clicked() {
                s.post(&ContentRequest::Open { path: file });
            }
            return;
        }
    };
    let rows: Vec<Property<'_>> = kind
        .properties
        .iter()
        .map(|schema| {
            let (inherited, from) =
                resolved.inherited.get(&schema.name).cloned().unwrap_or((schema.default.clone(), "default".into()));
            Property { schema, inherited, inherited_from: from, own: own.get(&schema.name).cloned() }
        })
        .collect();
    let changes = PropertyInspector::new((&kind.kind, &file)).show(ui, &rows);
    for change in &changes {
        s.change(kind, path, change);
    }

    let extra: Vec<&String> = own.keys().filter(|k| !kind.properties.iter().any(|p| &p.name == *k)).collect();
    if !extra.is_empty() {
        let names: Vec<&str> = extra.iter().map(|k| k.as_str()).collect();
        ui.colored_label(
            ui.visuals().warn_fg_color,
            format!("{} Unknown settings in the file (the build will fail): {}", icons::WARNING, names.join(", ")),
        );
    }
}

fn size_text(bytes: u64) -> String {
    match bytes {
        0..1_000 => format!("{bytes} B"),
        1_000..1_000_000 => format!("{:.1} KB", bytes as f64 / 1e3),
        _ => format!("{:.1} MB", bytes as f64 / 1e6),
    }
}

#[cfg(test)]
mod tests {
    use enso_protocol::content::{PropertyEditor, PropertySchema};

    use super::*;

    fn texture_kind() -> ContentKind {
        let prop =
            |name: &str, default, editor| PropertySchema { name: name.into(), label: None, doc: String::new(), default, editor };
        ContentKind {
            kind: "texture".into(),
            config: "textures.toml".into(),
            extensions: vec!["png".into()],
            output: "ktx2".into(),
            properties: vec![
                prop("mips", PropertyValue::Bool(true), PropertyEditor::Bool),
                prop("max_size", PropertyValue::Int(0), PropertyEditor::Int { min: Some(0), max: Some(16384) }),
            ],
        }
    }

    fn browser() -> ContentBrowser {
        let mut b = ContentBrowser::new();
        let schema = ContentSchema { kinds: vec![texture_kind()] };
        b.receive(&serde_json::json!({ "type": "schema", "schema": schema }).to_string());
        b.receive(
            &serde_json::json!({
                "type": "content", "project": "demo", "dirs": ["ui", "ui/icons"],
                "files": [
                    { "path": "textures.toml", "text": "max_size = 2048\n" },
                    { "path": "ui/textures.toml", "text": "# small things\nmips = false\n" },
                    { "path": "ui/icons/play.png", "size": 10 },
                    { "path": "ui/icons/play.png.toml", "text": "max_size = 64  # tiny\n" },
                    { "path": "ui/logo.png", "size": 10 },
                    { "path": "README.md", "size": 3 },
                ]
            })
            .to_string(),
        );
        b
    }

    #[test]
    fn paths() {
        assert_eq!(folders_down_to("a/b"), ["", "a", "a/b"]);
        assert_eq!(folders_down_to(""), [""]);
        assert_eq!((parent("a/b.png"), parent("b.png")), ("a", ""));
        assert_eq!(join("", "x"), "x");
        assert_eq!(extension("a/b.c/d.PNG"), Some("PNG"));
    }

    #[test]
    fn layers_inherit_top_down() {
        let b = browser();
        let kind = texture_kind();
        // A file: defaults → textures.toml → ui/textures.toml, then its own.
        let r = b.resolve(&kind, Some("ui/icons/play.png"));
        assert_eq!(r.inherited["max_size"], (PropertyValue::Int(2048), "textures.toml".into()));
        assert_eq!(r.inherited["mips"], (PropertyValue::Bool(false), "ui/textures.toml".into()));
        assert_eq!(r.own.unwrap()["max_size"], PropertyValue::Int(64));
        // A folder edits its own file and inherits from above it.
        let mut b = b;
        b.open_folder("ui");
        let r = b.resolve(&kind, None);
        assert_eq!(r.inherited["mips"], (PropertyValue::Bool(true), "default".into()));
        assert_eq!(r.own.unwrap()["mips"], PropertyValue::Bool(false));
    }

    #[test]
    fn edits_keep_comments_and_wait_for_a_pause() {
        let mut b = browser();
        let kind = texture_kind();
        let set = |value| PropertyChange::Set { name: "max_size".into(), value: PropertyValue::Int(value) };
        b.change(&kind, Some("ui/icons/play.png"), &set(100));
        b.change(&kind, Some("ui/icons/play.png"), &set(128));
        b.flush(0.1, false);
        assert!(b.take_outgoing().is_empty(), "too soon");
        // The UI already shows the new value.
        assert_eq!(b.resolve(&kind, Some("ui/icons/play.png")).own.unwrap()["max_size"], PropertyValue::Int(128));
        b.flush(1.0, false);
        let out = b.take_outgoing();
        assert_eq!(out, [r##"{"type":"write","path":"ui/icons/play.png.toml","text":"max_size = 128  # tiny\n"}"##]);

        // A new file for a file without one.
        b.change(&kind, Some("ui/logo.png"), &PropertyChange::Set { name: "mips".into(), value: PropertyValue::Bool(false) });
        b.flush(0.0, true);
        assert_eq!(b.take_outgoing(), [r#"{"type":"write","path":"ui/logo.png.toml","text":"mips = false\n"}"#]);

        // Turning off the last modified setting deletes the file, even
        // with a comment left in it.
        b.change(&kind, Some("ui/icons/play.png"), &PropertyChange::Reset { name: "max_size".into() });
        b.open_folder("ui");
        b.change(&kind, None, &PropertyChange::Reset { name: "mips".into() });
        b.flush(0.0, true);
        assert_eq!(
            b.take_outgoing(),
            [r#"{"type":"delete","path":"ui/icons/play.png.toml"}"#, r#"{"type":"delete","path":"ui/textures.toml"}"#]
        );

        // Modify on, then off before it was ever written: nothing to do.
        let p = Property {
            schema: &kind.properties[0],
            inherited: PropertyValue::Bool(true),
            inherited_from: "default".into(),
            own: None,
        };
        b.change(&kind, Some("ui/logo.png"), &enso_ui::modify(&p, true));
        b.change(&kind, Some("ui/logo.png"), &enso_ui::modify(&p, false));
        b.change(&kind, Some("README.md"), &enso_ui::modify(&p, true));
        b.change(&kind, Some("README.md"), &enso_ui::modify(&p, false));
        b.flush(0.0, true);
        // logo.png.toml was written above (mips = false); removing its only
        // key deletes it; README.md.toml never existed.
        assert_eq!(b.take_outgoing(), [r#"{"type":"delete","path":"ui/logo.png.toml"}"#]);
    }

    /// A run of edits (a slider drag) is one undo step; undo and redo
    /// write the text back.
    #[test]
    fn settings_undo_and_redo() {
        let mut b = browser();
        let kind = texture_kind();
        let set = |value| PropertyChange::Set { name: "max_size".into(), value: PropertyValue::Int(value) };
        for v in [65, 70, 80] {
            b.change(&kind, Some("ui/icons/play.png"), &set(v));
        }
        b.flush(1.0, false);
        b.take_outgoing();
        b.undo();
        assert_eq!(
            b.take_outgoing(),
            [r##"{"type":"write","path":"ui/icons/play.png.toml","text":"max_size = 64  # tiny\n"}"##]
        );
        assert_eq!(b.resolve(&kind, Some("ui/icons/play.png")).own.unwrap()["max_size"], PropertyValue::Int(64));
        b.redo();
        assert_eq!(
            b.take_outgoing(),
            [r##"{"type":"write","path":"ui/icons/play.png.toml","text":"max_size = 80  # tiny\n"}"##]
        );
        // A new file: undo deletes it.
        b.change(&kind, Some("ui/logo.png"), &set(32));
        b.undo(); // writes the pending edit first, then undoes it
        assert_eq!(
            b.take_outgoing(),
            [
                r#"{"type":"write","path":"ui/logo.png.toml","text":"max_size = 32\n"}"#,
                r#"{"type":"delete","path":"ui/logo.png.toml"}"#,
            ]
        );
        assert!(!b.state.exists("ui/logo.png.toml"));
    }

    #[test]
    fn delete_rename_and_their_undo() {
        let mut b = browser();
        // A file goes with its settings file, to the trash via a stash.
        b.select(Some("ui/icons/play.png"));
        b.delete("ui/icons/play.png");
        assert_eq!(
            b.take_outgoing(),
            [r#"{"type":"trash","paths":["ui/icons/play.png","ui/icons/play.png.toml"],"stash":"s1"}"#]
        );
        assert!(!b.state.files.contains_key("ui/icons/play.png"));
        assert_eq!(b.state.selected, None);
        b.undo();
        assert_eq!(
            b.take_outgoing(),
            [r#"{"type":"restore","paths":["ui/icons/play.png","ui/icons/play.png.toml"],"stash":"s1"}"#]
        );
        b.redo();
        assert!(b.take_outgoing()[0].contains(r#""type":"trash""#));

        // Renaming a file renames its settings file too; a folder moves
        // everything under it, and the view follows.
        let mut b = browser();
        b.start_rename("ui/icons/play.png");
        assert!(b.rename("logo.png").is_ok(), "another folder's logo.png doesn't clash");
        assert_eq!(
            b.take_outgoing(),
            [r#"{"type":"rename","pairs":[["ui/icons/play.png","ui/icons/logo.png"],["ui/icons/play.png.toml","ui/icons/logo.png.toml"]]}"#]
        );
        b.start_rename("ui/icons/logo.png");
        assert!(b.rename("Logo.png").is_ok(), "a change of case is allowed");
        b.take_outgoing();
        b.open_folder("ui/icons");
        b.start_rename("ui");
        b.rename("art").unwrap();
        assert_eq!(b.folder(), "art/icons");
        assert!(b.state.files.contains_key("art/icons/Logo.png.toml"));
        b.start_rename("art/icons/Logo.png");
        assert!(b.rename("../x.png").is_err());
        b.take_outgoing();
        b.undo();
        assert_eq!(b.take_outgoing(), [r#"{"type":"rename","pairs":[["art","ui"]]}"#]);
        assert_eq!(b.folder(), "ui/icons");
        // The content folder itself can't go.
        b.delete("");
        assert!(b.take_outgoing().is_empty());
    }

    #[test]
    fn drops_and_new_folders_undo_into_the_stash() {
        let mut b = browser();
        b.receive(r#"{"type":"imported","paths":["ui/pack","ui/a.png"]}"#);
        b.undo();
        assert_eq!(b.take_outgoing(), [r#"{"type":"stash","paths":["ui/pack","ui/a.png"],"stash":"s1"}"#]);
        b.redo();
        assert_eq!(b.take_outgoing(), [r#"{"type":"restore","paths":["ui/pack","ui/a.png"],"stash":"s1"}"#]);
        b.start_new_folder("");
        b.create_folder("sprites").unwrap();
        b.take_outgoing();
        b.undo();
        assert_eq!(b.take_outgoing(), [r#"{"type":"stash","paths":["sprites"],"stash":"s2"}"#]);
        b.receive(r#"{"type":"op_error","message":"Couldn't undo: nope"}"#);
        assert_eq!(b.state.error.as_deref(), Some("Couldn't undo: nope"));
    }

    /// The Projects view's folder menu goes through the browser, so its
    /// changes are undoable there.
    #[test]
    fn tree_operations() {
        let mut b = browser();
        b.receive(r#"{"type":"navigate","folder":"ui","select":"ui/logo.png"}"#);
        assert_eq!((b.folder(), b.state.selected.as_deref()), ("ui", Some("ui/logo.png")));
        b.receive(r#"{"type":"navigate","folder":"ui/icons"}"#);
        assert_eq!((b.folder(), b.state.selected.as_deref()), ("ui/icons", None));
        // A file from the tree: renamed and deleted with its settings file.
        b.receive(r#"{"type":"tree_rename","path":"ui/icons/play.png","name":"go.png"}"#);
        assert_eq!(
            b.take_outgoing(),
            [r#"{"type":"rename","pairs":[["ui/icons/play.png","ui/icons/go.png"],["ui/icons/play.png.toml","ui/icons/go.png.toml"]]}"#]
        );
        b.receive(r#"{"type":"tree_delete","path":"ui/icons/go.png"}"#);
        assert_eq!(
            b.take_outgoing(),
            [r#"{"type":"trash","paths":["ui/icons/go.png","ui/icons/go.png.toml"],"stash":"s1"}"#]
        );
        b.receive(r#"{"type":"tree_new_folder","parent":"ui","name":"sprites"}"#);
        assert_eq!(b.take_outgoing(), [r#"{"type":"create_folder","path":"ui/sprites"}"#]);
        b.receive(r#"{"type":"tree_rename","path":"ui/sprites","name":"art"}"#);
        assert_eq!(b.take_outgoing(), [r#"{"type":"rename","pairs":[["ui/sprites","ui/art"]]}"#]);
        b.receive(r#"{"type":"tree_delete","path":"ui/art"}"#);
        assert_eq!(b.take_outgoing(), [r#"{"type":"trash","paths":["ui/art"],"stash":"s3"}"#]);
        b.undo();
        assert_eq!(b.take_outgoing(), [r#"{"type":"restore","paths":["ui/art"],"stash":"s3"}"#]);
        // A bad name is reported, not done.
        b.receive(r#"{"type":"tree_new_folder","parent":"ui","name":"icons"}"#);
        assert!(b.take_outgoing().is_empty());
        assert!(b.state.error.as_deref().unwrap().contains("already exists"));
    }

    #[test]
    fn drop_targets() {
        let zones = vec![
            (Rect::from_min_size(egui::pos2(10.0, 10.0), vec2(50.0, 50.0)), "ui/icons".to_owned()),
            (Rect::from_min_size(egui::pos2(0.0, 0.0), vec2(500.0, 500.0)), "ui".to_owned()),
        ];
        assert_eq!(drop_target(&zones, egui::pos2(20.0, 20.0)).as_deref(), Some("ui/icons"));
        assert_eq!(drop_target(&zones, egui::pos2(200.0, 20.0)).as_deref(), Some("ui"));
        assert_eq!(drop_target(&zones, egui::pos2(900.0, 20.0)), None);
    }

    #[test]
    fn new_folders() {
        let taken = |p: &str| p.eq_ignore_ascii_case("ui/icons");
        assert_eq!(new_folder_path("ui", " sprites ", taken), Ok("ui/sprites".into()));
        assert_eq!(new_folder_path("", "ui2", taken), Ok("ui2".into()));
        for bad in ["", "  ", ".git", "a/b", "a\\b", "what?", "con:", "trailing.", "Icons"] {
            assert!(new_folder_path("ui", bad, taken).is_err(), "{bad:?}");
        }

        let mut b = browser();
        b.start_new_folder("ui");
        assert_eq!(b.folder(), "ui");
        assert!(b.create_folder("ICONS").is_err(), "taken, whatever the case");
        b.create_folder("sprites").unwrap();
        assert_eq!(b.take_outgoing(), [r#"{"type":"create_folder","path":"ui/sprites"}"#]);
        assert_eq!(b.state.entries("ui").0, ["ui/icons", "ui/sprites"]);
        // Going elsewhere drops a half-named folder.
        b.start_new_folder("ui");
        b.open_folder("");
        assert!(b.state.new_folder.is_none());
    }

    #[test]
    fn edit_toml_cases() {
        let set = |name: &str, value| PropertyChange::Set { name: name.into(), value };
        assert_eq!(edit_toml("", &set("x", PropertyValue::Float(47.382_91))).unwrap().unwrap(), "x = 47.3829\n");
        assert_eq!(edit_toml("x = 1\n", &PropertyChange::Reset { name: "x".into() }).unwrap(), None);
        assert!(edit_toml("x = ", &set("x", PropertyValue::Int(1))).is_err());
        // A comment above a removed key moves to the next key.
        let text = "a = 1\n# about b\nb = 2\nc = 3\n";
        assert_eq!(edit_toml(text, &PropertyChange::Reset { name: "b".into() }).unwrap().unwrap(), "a = 1\n# about b\nc = 3\n");
    }

    #[test]
    fn listing_hides_settings_files_and_filters() {
        let mut b = browser();
        let (dirs, files) = b.state.entries("");
        assert_eq!(dirs, ["ui"]);
        assert_eq!(files, ["README.md"]);
        let (_, files) = b.state.entries("ui/icons");
        assert_eq!(files, ["ui/icons/play.png"]);
        b.state.filter = "LOGO".into();
        assert_eq!(b.state.entries("ui").1, ["ui/logo.png"]);
    }

    #[test]
    fn previews_are_requested_once_and_decoded() {
        let mut b = browser();
        b.open_folder("ui/icons");
        let ctx = egui::Context::default();
        let frame = |b: &mut ContentBrowser| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| b.ui(ui));
            out.textures_delta.clear();
        };
        frame(&mut b);
        frame(&mut b);
        let reads: Vec<String> = b.take_outgoing().into_iter().filter(|m| m.contains(r#""read""#)).collect();
        assert_eq!(reads, [r#"{"type":"read","path":"ui/icons/play.png"}"#]);

        // A 4×2 PNG.
        let mut png = Vec::new();
        image::RgbaImage::new(4, 2).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let data = base64::engine::general_purpose::STANDARD.encode(&png);
        b.receive(&serde_json::json!({ "type": "bytes", "path": "ui/icons/play.png", "mtime": 0.0, "data": data }).to_string());
        frame(&mut b);
        assert!(matches!(b.state.previews["ui/icons/play.png"].1, Preview::Image { size: [4, 2], .. }));

        // Broken input is shown, not fatal: bad image, bad font, bad base64.
        b.receive(&serde_json::json!({ "type": "bytes", "path": "ui/logo.png", "mtime": 0.0, "data": "AAAA" }).to_string());
        b.receive(&serde_json::json!({ "type": "bytes", "path": "f.ttf", "mtime": 0.0, "data": "AAEAAAAA" }).to_string());
        b.receive(&serde_json::json!({ "type": "bytes", "path": "x.png", "mtime": 0.0, "data": "!" }).to_string());
        for _ in 0..3 {
            frame(&mut b);
        }
        assert!(matches!(b.state.previews["ui/logo.png"].1, Preview::Failed(_)));
        assert!(matches!(b.state.previews["x.png"].1, Preview::Failed(_)));
        b.receive("{");
        assert!(b.state.error.is_some());
    }

    /// The UI draws headless, before and after data, file and folder selected.
    #[test]
    fn draws() {
        let ctx = egui::Context::default();
        let mut b = ContentBrowser::new();
        let frame = |b: &mut ContentBrowser| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1200.0, 700.0))),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| b.ui(ui));
            out.textures_delta.clear();
        };
        frame(&mut b);
        let mut b = browser();
        frame(&mut b);
        b.select(Some("ui/icons/play.png"));
        frame(&mut b);
        b.select(Some("README.md"));
        frame(&mut b);
        b.start_new_folder("ui");
        frame(&mut b);
        b.start_rename("ui/logo.png");
        b.set_drag_hover(Some(egui::pos2(400.0, 200.0)));
        frame(&mut b);
        assert!(!b.drop_zones().is_empty(), "the pane and folder tiles are drop zones");
        b.open_folder("ui");
        frame(&mut b);
        assert_eq!(b.dock().iter_all_tabs().count(), 2);
    }
}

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
//!                    inspect_material { path }   (open the material inspector on a .material.toml
//!                                                 or a .function.toml)
//!                    import_dialog { target, folders }  ·  build  ·  describe
//!                    picked   (a tile or the background was clicked: open the Properties view)
//!                    write { path, text }  ·  delete { path }   (settings files; delete is permanent)
//!                    trash { paths, stash }  ·  stash { paths, stash }  ·  restore { paths, stash }
//!                    rename { pairs: [[from, to], ...] }        (see `history`)
//! page JS → extension  import { target, uris? | files? }   (drag and drop: media/main.js)
//! ```
//!
//! Undo/redo ([`crate::history`]) here covers new folders, drops, renames
//! and deletes; settings edits are undone in the Properties view, which
//! keeps its own history ([`crate::properties`]). Delete sends things to the OS trash, after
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

use std::collections::{BTreeMap, BTreeSet};

use egui::{Align2, Color32, FontId, Rect, RichText, Sense, Ui, Vec2, vec2};
use enso_protocol::content::{ContentKind, ContentSchema, PropertyValue};
use enso_ui::{PropertyChange, icons};
use serde::{Deserialize, Serialize};

use crate::{
    history::{self, FileRequest, HistoryLabels, HistoryRequest},
    inspect::{InspectChange, InspectModel, Notice, PreviewRef, Row, Section},
    preview::{Preview, Previews, has_preview},
};

/// How to drop things in: VS Code opens files dropped on a webview unless
/// Shift is held.
const DROP_HINT: &str = "To drag files in, hold Shift as you drop (otherwise VS Code opens them), \
or drop them on a folder under the content folder in the Projects view.";

/// How long edits wait for a pause before they're written.
const WRITE_DELAY: f64 = 0.4;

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
    /// The shared undo history's next steps (for the toolbar).
    History {
        #[serde(flatten)]
        labels: HistoryLabels,
    },
    /// Write waiting settings edits now and answer `flushed` (before an
    /// undo, so it doesn't race them).
    Flush,
    /// A file operation failed.
    OpError { message: String },
    /// The Properties view changed a setting.
    InspectChange { change: InspectChange },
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
    /// The user picked something (clicked a tile, or the background for
    /// the folder's settings): the extension opens the Properties view.
    Picked,
    /// Pick files (or, with `folders`, folders) with VS Code's dialog and
    /// copy them into `target`; answered by `imported`.
    ImportDialog { target: String, folders: bool },
    /// Open the file in VS Code.
    Open { path: String },
    /// Show it in VS Code's explorer.
    Reveal { path: String },
    /// Open the material inspector on a `.material.toml` or
    /// `.function.toml` file ([`crate::material`]).
    InspectMaterial { path: String },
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

/// Whether `path` is a material graph (`.material.toml`, any case).
pub fn is_material(path: &str) -> bool {
    file_name(path).to_ascii_lowercase().ends_with(".material.toml")
}

/// Whether `path` is a material function (`.function.toml`, any case).
pub fn is_function(path: &str) -> bool {
    file_name(path).to_ascii_lowercase().ends_with(".function.toml")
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

/// The content browser: see the [module docs](self).
pub struct ContentBrowser {
    state: State,
}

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
    previews: Previews,
    /// The inspector last sent to the Properties view (JSON), so it's only
    /// sent when it changes.
    inspected: String,
    /// TOML edits not written yet, by path.
    pending: BTreeMap<String, Pending>,
    /// The shared undo history's next steps, from the extension.
    history: HistoryLabels,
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
                previews: Previews::default(),
                inspected: String::new(),
                pending: BTreeMap::new(),
                history: HistoryLabels::default(),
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
            Ok(ContentMessage::Bytes { path, mtime, data, error }) => s.previews.receive(path, mtime, data, error),
            Ok(ContentMessage::InspectChange { change }) => s.inspect_change(&change),
            // Recorded by the extension; the listing shows them.
            Ok(ContentMessage::Imported { .. }) => {}
            Ok(ContentMessage::History { labels }) => s.history = labels,
            Ok(ContentMessage::Flush) => {
                s.flush(s.now, true);
                s.post(&Flushed::Flushed);
            }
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

    /// What the Properties view should show now.
    pub fn inspect_model(&self) -> InspectModel {
        self.state.inspect_model()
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

    /// Undo the last file operation (if any): the browser's history.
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

    /// The whole UI: toolbar, then the assets. (Settings are edited in
    /// VS Code's Properties view: see [`crate::inspect`].)
    pub fn ui(&mut self, ui: &mut Ui) {
        icons::install(ui.ctx());
        self.state.now = ui.input(|i| i.time);
        self.state.previews.decode_one(ui.ctx());
        self.state.flush(self.state.now, false);
        if !self.state.pending.is_empty() {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(WRITE_DELAY));
        }
        self.state.drop_zones.clear();
        self.state.shortcuts(ui.ctx());

        // One line on top (the folder's path, then the tools), then the tiles.
        // The project's name is in the view's title.
        egui::CentralPanel::default().show(ui, |ui| assets(ui, &mut self.state));
        self.state.send_inspect_model();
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
        self.post(&ContentRequest::CreateFolder { path });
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
        self.change_file(file, change);
    }

    /// Apply `change` to the settings file `file` (written after a pause).
    fn change_file(&mut self, file: String, change: &PropertyChange) {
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
            self.send(FileRequest::Settings { path, before, after: text });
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
            FileRequest::Settings { path, after: Some(text), .. } => {
                let mtime = self.files.get(path).map_or(0.0, |f| f.mtime);
                let info = FileInfo { path: path.clone(), size: text.len() as u64, mtime, text: Some(text.clone()) };
                self.files.insert(path.clone(), info);
            }
            FileRequest::Settings { path, after: None, .. } => {
                self.files.remove(path);
            }
            FileRequest::Trash { paths } => {
                for path in paths {
                    self.forget(path);
                }
            }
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
        self.previews.retain(|p| !inside(&p.to_owned()));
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
        self.previews.retain(|p| moved(p).is_none());
        if let Some(new) = self.selected.as_deref().and_then(moved) {
            self.selected = Some(new);
        }
        if let Some(new) = moved(&self.folder) {
            self.folder = new;
        }
    }

    /// Undo/redo the shared history (the extension does it, after asking
    /// every browser to flush; this one flushes now anyway).
    fn undo(&mut self) {
        self.flush(self.now, true);
        self.post(&HistoryRequest::Undo);
    }

    fn redo(&mut self) {
        self.flush(self.now, true);
        self.post(&HistoryRequest::Redo);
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
        self.send(FileRequest::Trash { paths });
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
        self.send(FileRequest::Rename { pairs });
        Ok(())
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

    /// The preview of `path`, asking for its bytes the first time (and
    /// when the file changed).
    fn preview(&mut self, path: &str) -> Option<&Preview> {
        let mtime = self.files.get(path).map_or(0.0, |f| f.mtime);
        if self.previews.request(path, mtime) {
            self.post(&ContentRequest::Read { path: path.to_owned() });
        }
        self.previews.get(path)
    }

    /// Settings files are shown on their files' tiles, not as tiles.
    fn is_settings_file(&self, path: &str) -> bool {
        let Some(stem) = path.strip_suffix(".toml") else { return false };
        self.files.contains_key(stem) || self.schema.as_ref().is_some_and(|s| s.kind_for_config(file_name(path)).is_some())
    }

    fn kind_of(&self, path: &str) -> Option<&ContentKind> {
        self.schema.as_ref()?.kind_for_file(file_name(path))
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

fn assets(ui: &mut Ui, s: &mut State) {
    // One line: the folder's path on the left; undo/redo, build, state,
    // tile size, filter, import and new folder on the right.
    ui.horizontal(|ui| {
        let up = ui.add_enabled(!s.folder.is_empty(), egui::Button::new(icons::ARROW_UP.to_string()).frame(false));
        if history::named(up, "Up", "the folder above").clicked() {
            let up = parent(&s.folder).to_owned();
            s.open_folder(&up);
        }
        let top = ui.add(egui::Button::new(icons::HOME.to_string()).frame(false));
        if history::named(top, "Top", "the content folder itself").clicked() {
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
            let (undo, redo) = history::icon_buttons(ui, &s.history.clone());
            if undo {
                s.undo();
            }
            if redo {
                s.redo();
            }
            let build = ui.button(icons::PACKAGE.to_string());
            if history::named(build, "Build", "compile what changed (enso-content-builder)").clicked() {
                s.flush(s.now, true);
                s.post(&ContentRequest::Build);
            }
            ui.separator();
            // State, small: an error (click to dismiss), work going on.
            if let Some(err) = s.error.clone() {
                let warn = RichText::new(icons::WARNING.to_string()).color(ui.visuals().error_fg_color);
                if ui.add(egui::Button::new(warn).frame(false)).on_hover_text(format!("Error: {err}\n(click to dismiss)")).clicked() {
                    s.error = None;
                }
            }
            if let Some(status) = &s.status {
                ui.spinner().on_hover_text(format!("Working: {status}"));
            } else if !s.pending.is_empty() {
                ui.spinner().on_hover_text("Saving settings…");
            }
            ui.add(egui::Slider::new(&mut s.tile, 64.0..=192.0).show_value(false))
                .on_hover_text("Tile size: how big the previews are");
            ui.add(egui::TextEdit::singleline(&mut s.filter).hint_text("Filter").desired_width(100.0));
            // VS Code opens files dropped on a webview unless Shift is held,
            // so importing has a button (and the Projects view takes drops).
            ui.add_enabled_ui(s.loaded, |ui| {
                let import = ui.menu_button(icons::IMPORT.to_string(), |ui| {
                    for (label, folders) in [("Files…", false), ("Folders…", true)] {
                        if ui.button(label).clicked() {
                            s.post(&ContentRequest::ImportDialog { target: s.folder.clone(), folders });
                        }
                    }
                    ui.separator();
                    ui.weak(DROP_HINT);
                })
                .response;
                history::named(import, "Import", format!("copy files or folders in here.\n{DROP_HINT}"));
            });
            let new = ui.add_enabled(s.loaded, egui::Button::new(format!("{}", icons::NEW_FOLDER)));
            if history::named(new, "New Folder", "make a folder here").clicked() {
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
            s.post(&ContentRequest::Picked);
        }
        background.context_menu(|ui| {
            if ui.button(format!("{}", icons::NEW_FOLDER)).clicked() {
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
                    s.post(&ContentRequest::Picked);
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
                    s.post(&ContentRequest::Picked);
                }
                response.context_menu(|ui| {
                    if ui.button("Open").clicked() {
                        s.post(&ContentRequest::Open { path: file.clone() });
                    }
                    if ui.button("Reveal in Explorer").clicked() {
                        s.post(&ContentRequest::Reveal { path: file.clone() });
                    }
                    if is_material(file) && ui.button("Inspect Material").clicked() {
                        s.post(&ContentRequest::InspectMaterial { path: file.clone() });
                    }
                    if is_function(file) && ui.button("Inspect Function").clicked() {
                        s.post(&ContentRequest::InspectMaterial { path: file.clone() });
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

impl State {
    /// The Properties view's content: the selected file's settings, or
    /// (nothing selected) the folder's, a section per kind.
    fn inspect_model(&self) -> InspectModel {
        let folder_title = if self.folder.is_empty() { "content".to_owned() } else { format!("content/{}", self.folder) };
        let Some(schema) = &self.schema else {
            let notice = match (&self.schema_error, &self.status) {
                (Some(err), _) => Notice { text: format!("Couldn't read the importers' settings:\n{err}"), error: true, busy: false },
                (None, Some(status)) => Notice { text: status.clone(), error: false, busy: true },
                (None, None) => Notice { text: "Waiting for the importers' settings…".into(), error: false, busy: true },
            };
            return InspectModel { title: folder_title, notice: Some(notice), ..Default::default() };
        };
        let Some(path) = &self.selected else {
            let sections = schema
                .kinds
                .iter()
                .map(|kind| self.section(kind, None, Some(enso_ui::humanize(&kind.kind))))
                .collect();
            return InspectModel { title: folder_title, sections, ..Default::default() };
        };

        let mut facts = Vec::new();
        let kind = schema.kind_for_file(file_name(path));
        if let Some(kind) = kind {
            facts.push(kind.kind.clone());
        }
        let file = self.files.get(path);
        if let Some(file) = file {
            facts.push(size_text(file.size));
        }
        if let Some(Preview::Image { size, .. }) = self.previews.get(path) {
            facts.push(format!("{}×{}", size[0], size[1]));
        }
        let preview = has_preview(path).then(|| PreviewRef { path: path.clone(), mtime: file.map_or(0.0, |f| f.mtime) });
        let mut model = InspectModel { title: file_name(path).to_owned(), facts, preview, ..Default::default() };
        match kind {
            Some(kind) => model.sections.push(self.section(kind, Some(path), None)),
            None => {
                let ext = extension(path).unwrap_or("");
                model.notice = Some(Notice {
                    text: format!("No importer handles .{ext} files: the build leaves this file alone."),
                    error: false,
                    busy: false,
                });
            }
        }
        model
    }

    /// One kind's settings of `path` (or the folder shown).
    fn section(&self, kind: &ContentKind, path: Option<&str>, heading: Option<String>) -> Section {
        let file = self.layer_file(kind, path);
        let resolved = self.resolve(kind, path);
        let mut section = Section {
            kind: kind.kind.clone(),
            heading,
            target: path.map(str::to_owned),
            file: file.clone(),
            warnings: resolved.warnings,
            error: None,
            rows: Vec::new(),
            unknown: Vec::new(),
        };
        match resolved.own {
            Ok(own) => {
                section.rows = kind
                    .properties
                    .iter()
                    .map(|schema| {
                        let (inherited, from) = resolved
                            .inherited
                            .get(&schema.name)
                            .cloned()
                            .unwrap_or((schema.default.clone(), "default".into()));
                        Row { schema: schema.clone(), inherited, inherited_from: from, own: own.get(&schema.name).cloned() }
                    })
                    .collect();
                section.unknown =
                    own.keys().filter(|k| !kind.properties.iter().any(|p| &p.name == *k)).cloned().collect();
            }
            // Don't edit a file we can't read: writing would lose it.
            Err(err) => section.error = Some(format!("Can't read {err}")),
        }
        section
    }

    /// Send the Properties view's content if it changed.
    fn send_inspect_model(&mut self) {
        let model = self.inspect_model();
        let Ok(json) = serde_json::to_string(&model) else { return };
        if json != self.inspected {
            self.inspected = json;
            self.post(&InspectMessage::Inspect { model });
        }
    }

    /// A change made in the Properties view.
    /// It names the settings file it's for, so it applies there whatever
    /// is shown now (an undo in the Properties view may come later). The
    /// file's owner must still exist: a file's asset, or a folder.
    fn inspect_change(&mut self, change: &InspectChange) {
        let Some(kind) = self.schema.as_ref().and_then(|s| s.kinds.iter().find(|k| k.kind == change.kind)) else {
            return;
        };
        let file = &change.file;
        let owner_exists = if file_name(file) == kind.config {
            let dir = parent(file);
            dir.is_empty() || self.dirs.contains(dir)
        } else {
            file.strip_suffix(".toml").is_some_and(|asset| self.files.contains_key(asset))
        };
        if !owner_exists {
            self.error = Some(format!("Can't change {file}: what it configures isn't there any more."));
            return;
        }
        self.change_file(file.clone(), &change.property_change());
    }
}

/// Answers `flush`.
#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Flushed {
    Flushed,
}

/// The content browser's message to the Properties view (via the extension).
#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum InspectMessage {
    Inspect { model: InspectModel },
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
    use base64::Engine as _;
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
        assert!(is_material("m/Lit.Material.toml") && !is_material("m/lit.material.toml.bak"));
        assert!(!is_material("materials.toml"));
        assert!(is_function("functions/Rim.function.toml") && !is_function("functions.toml"));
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
        // One step for the run, with the text before it started.
        assert_eq!(
            out,
            [r##"{"type":"settings","path":"ui/icons/play.png.toml","before":"max_size = 64  # tiny\n","after":"max_size = 128  # tiny\n"}"##]
        );

        // A new file for a file without one.
        b.change(&kind, Some("ui/logo.png"), &PropertyChange::Set { name: "mips".into(), value: PropertyValue::Bool(false) });
        b.flush(0.0, true);
        assert_eq!(
            b.take_outgoing(),
            [r#"{"type":"settings","path":"ui/logo.png.toml","before":null,"after":"mips = false\n"}"#]
        );

        // Turning off the last modified setting deletes the file, even
        // with a comment left in it.
        b.change(&kind, Some("ui/icons/play.png"), &PropertyChange::Reset { name: "max_size".into() });
        b.open_folder("ui");
        b.change(&kind, None, &PropertyChange::Reset { name: "mips".into() });
        b.flush(0.0, true);
        assert_eq!(
            b.take_outgoing(),
            [
                r##"{"type":"settings","path":"ui/icons/play.png.toml","before":"max_size = 128  # tiny\n","after":null}"##,
                r##"{"type":"settings","path":"ui/textures.toml","before":"# small things\nmips = false\n","after":null}"##,
            ]
        );

        // Modify on, then off before it was ever written: nothing to do.
        let p = enso_ui::Property {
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
        assert_eq!(
            b.take_outgoing(),
            [r#"{"type":"settings","path":"ui/logo.png.toml","before":"mips = false\n","after":null}"#]
        );
    }

    #[test]
    fn delete_rename_and_their_undo() {
        let mut b = browser();
        // A file goes with its settings file, to the trash.
        b.select(Some("ui/icons/play.png"));
        b.delete("ui/icons/play.png");
        assert_eq!(b.take_outgoing(), [r#"{"type":"trash","paths":["ui/icons/play.png","ui/icons/play.png.toml"]}"#]);
        assert!(!b.state.files.contains_key("ui/icons/play.png"));
        assert_eq!(b.state.selected, None);
        // Undo and redo are the extension's (the shared history).
        b.undo();
        b.redo();
        assert_eq!(b.take_outgoing(), [r#"{"type":"undo"}"#, r#"{"type":"redo"}"#]);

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
        // The content folder itself can't go.
        b.delete("");
        assert!(b.take_outgoing().is_empty());
    }

    /// The extension keeps the history and asks before undoing: labels
    /// arrive for the toolbar, `flush` writes waiting edits and answers.
    #[test]
    fn shared_history() {
        let mut b = browser();
        b.receive(r#"{"type":"history","undo":"renaming logo.png","redo":null}"#);
        assert_eq!(b.state.history.undo.as_deref(), Some("renaming logo.png"));
        let kind = texture_kind();
        b.change(&kind, Some("ui/logo.png"), &PropertyChange::Set { name: "mips".into(), value: PropertyValue::Bool(false) });
        b.receive(r#"{"type":"flush"}"#);
        let out = b.take_outgoing();
        assert!(out[0].starts_with(r#"{"type":"settings","path":"ui/logo.png.toml""#));
        assert_eq!(out[1], r#"{"type":"flushed"}"#);
        // New folders and drops are the extension's to record.
        b.start_new_folder("");
        b.create_folder("sprites").unwrap();
        assert_eq!(b.take_outgoing(), [r#"{"type":"create_folder","path":"sprites"}"#]);
        b.receive(r#"{"type":"op_error","message":"Couldn't undo: nope"}"#);
        assert_eq!(b.state.error.as_deref(), Some("Couldn't undo: nope"));
    }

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
            [r#"{"type":"trash","paths":["ui/icons/go.png","ui/icons/go.png.toml"]}"#]
        );
        b.receive(r#"{"type":"tree_new_folder","parent":"ui","name":"sprites"}"#);
        assert_eq!(b.take_outgoing(), [r#"{"type":"create_folder","path":"ui/sprites"}"#]);
        b.receive(r#"{"type":"tree_rename","path":"ui/sprites","name":"art"}"#);
        assert_eq!(b.take_outgoing(), [r#"{"type":"rename","pairs":[["ui/sprites","ui/art"]]}"#]);
        b.receive(r#"{"type":"tree_delete","path":"ui/art"}"#);
        assert_eq!(b.take_outgoing(), [r#"{"type":"trash","paths":["ui/art"]}"#]);

        // A bad name is reported, not done.
        b.receive(r#"{"type":"tree_new_folder","parent":"ui","name":"icons"}"#);
        assert!(b.take_outgoing().is_empty());
        assert!(b.state.error.as_deref().unwrap().contains("already exists"));
    }

    /// What the Properties view gets, and its changes coming back.
    #[test]
    fn inspect_model_and_changes() {
        let mut b = browser();
        b.open_folder("ui");
        let model = b.inspect_model();
        assert_eq!(model.title, "content/ui");
        assert_eq!(model.sections.len(), 1, "a section per kind");
        let section = &model.sections[0];
        assert_eq!((section.target.as_deref(), section.file.as_str()), (None, "ui/textures.toml"));
        let mips = section.rows.iter().find(|r| r.schema.name == "mips").unwrap();
        assert_eq!(mips.own, Some(PropertyValue::Bool(false)));

        b.select(Some("ui/icons/play.png"));
        let model = b.inspect_model();
        assert_eq!(model.title, "play.png");
        assert_eq!(model.preview.as_ref().map(|p| p.path.as_str()), Some("ui/icons/play.png"));
        let size = model.sections[0].rows.iter().find(|r| r.schema.name == "max_size").unwrap();
        assert_eq!(size.own, Some(PropertyValue::Int(64)));

        let change = r#"{"type":"inspect_change","change":{"kind":"texture","file":"ui/icons/play.png.toml","name":"max_size","value":128}}"#;
        b.receive(change);
        b.flush(0.0, true);
        assert_eq!(
            b.take_outgoing(),
            [r##"{"type":"settings","path":"ui/icons/play.png.toml","before":"max_size = 64  # tiny\n","after":"max_size = 128  # tiny\n"}"##]
        );
        // A change for something that's gone is refused, not made.
        b.receive(r#"{"type":"inspect_change","change":{"kind":"texture","file":"ui/gone.png.toml","name":"mips","value":false}}"#);
        b.receive(r#"{"type":"inspect_change","change":{"kind":"texture","file":"nope/textures.toml","name":"mips","value":false}}"#);
        b.flush(0.0, true);
        assert!(b.take_outgoing().is_empty());
        assert!(b.state.error.as_deref().unwrap().contains("isn't there"));
        // A folder's change applies to that folder, whatever is shown.
        b.open_folder("");
        b.receive(r#"{"type":"inspect_change","change":{"kind":"texture","file":"ui/textures.toml","name":"mips","value":true}}"#);
        b.flush(0.0, true);
        assert_eq!(
            b.take_outgoing(),
            [r##"{"type":"settings","path":"ui/textures.toml","before":"# small things\nmips = false\n","after":"# small things\nmips = true\n"}"##]
        );
        b.select(Some("README.md"));
        // A file no importer takes: a notice, no sections.
        b.select(Some("README.md"));
        let model = b.inspect_model();
        assert!(model.sections.is_empty() && model.notice.is_some());
        // Before the schema: waiting.
        assert!(ContentBrowser::new().inspect_model().notice.unwrap().busy);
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
        assert!(matches!(*b.state.previews.get("ui/icons/play.png").unwrap(), Preview::Image { size: [4, 2], .. }));

        // Broken input is shown, not fatal: bad image, bad font, bad base64.
        b.receive(&serde_json::json!({ "type": "bytes", "path": "ui/logo.png", "mtime": 0.0, "data": "AAAA" }).to_string());
        b.receive(&serde_json::json!({ "type": "bytes", "path": "f.ttf", "mtime": 0.0, "data": "AAEAAAAA" }).to_string());
        b.receive(&serde_json::json!({ "type": "bytes", "path": "x.png", "mtime": 0.0, "data": "!" }).to_string());
        for _ in 0..3 {
            frame(&mut b);
        }
        assert!(matches!(*b.state.previews.get("ui/logo.png").unwrap(), Preview::Failed(_)));
        assert!(matches!(*b.state.previews.get("x.png").unwrap(), Preview::Failed(_)));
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
        assert!(b.take_outgoing().iter().any(|m| m.starts_with(r#"{"type":"inspect""#)));
    }
}

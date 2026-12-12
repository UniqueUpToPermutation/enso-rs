//! # okami-editor
//!
//! The scene editor's **helper** (docs/design/scene-editor.md): the
//! project's own program, started by the VS Code scene editor with
//! [`EDITOR_VAR`] set, drawing the scene being edited. A project's app
//! calls [`main`] instead of `okami_engine::main`: without the variable, it
//! runs the project as ever.
//!
//! In editor mode it runs the project's `content` and `sim` modules (so the
//! game's components are registered, and what the scene names loads from
//! the project's content), but not the sim's steps: **the game is paused**.
//! The scene comes as text from the editor (saved or not), is kept in a
//! world of the [`Editor`]'s own and drawn offscreen through the editor's
//! orbit camera, the move gizmo over it. JSON lines: commands on stdin,
//! events and frames (JPEG) on stdout ([`okami_protocol::scene`]).
//!
//! ```text
//!  main thread  the runtime's host loop: module updates (the engine to VS Code), until `quit`
//!  content      the project's (its own thread)
//!  editor       commands → the scene; frames asked for when due, the gizmo over each (blocks)
//!  render       the renderer, offscreen; each frame read back (viewport)
//!  network      commands in, events out, the engine to VS Code (okami-preview's)
//!  encode       frames as JPEG, mailed to the network
//!  stdin        reads stdin, mails the network
//! ```
//!
//! Everything but the main thread is a workstream (the `editor` module,
//! [`EditorModule`]), run by okami-engine's `Runtime` as a game's are.
//! [`Session`] is the same scene, renderer and editor, stepped by hand
//! (tests).

mod blocks;
mod camera;
mod editor;
mod gizmo;
mod input;
mod module;

use std::{
    collections::BTreeMap,
    io::{BufRead, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Instant,
};

use okami_block::{Engine, MailReceiver, MailSender};
use okami_engine::{EngineConfig, ModuleConfig, Project, Registry, Runtime, Settings};
use okami_preview::network::{ErrorLog, Threads};
use okami_visual::{DEBUG_DRAW, DebugDraw, PICK, PICKED, PickRequest, Picked, RenderDelta, okami_asset::Asset, runtime::{FRAME_DELTA, RenderSettings}};

pub use blocks::{AwaitEditor, EditScene, EditorParallel, SendFrame};
pub use camera::OrbitCamera;
pub use editor::{Editor, Image};
pub use okami_ecs::propagate_transforms;
pub use gizmo::{Gizmo, Handle};
pub use module::{EditorIo, EditorModule, SIZE};
pub use okami_preview::viewport::{MAX_SIZE, Readback, Viewport};
pub use okami_protocol::scene::GizmoMode;

/// Set (to the scene's path, shown in VS Code): run as the scene editor's
/// helper, not the project.
pub const EDITOR_VAR: &str = "OKAMI_EDITOR";

/// Set to `settings`: print the project's live settings ([`live_settings`])
/// as one JSON line, `{"type":"settings","settings":[...]}`, and exit,
/// running nothing. VS Code's Project Settings asks this when no scene
/// editor has described them yet. Checked before [`EDITOR_VAR`]: the
/// extension sets both, so an app built before this mode existed starts
/// as the helper (whose `ready` carries the same list), never as the game.
pub const DESCRIBE_VAR: &str = "OKAMI_DESCRIBE";

/// A project app's `main`: the settings' description if [`DESCRIBE_VAR`]
/// is set, the scene editor's helper if [`EDITOR_VAR`] is, else the
/// project, as `okami_engine::main` runs it.
pub fn main(registry: Registry) -> ExitCode {
    let start = || {
        std::env::args_os()
            .nth(1)
            .or_else(|| std::env::var_os(okami_engine::PROJECT_VAR))
            .map(PathBuf::from)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."))
    };
    if let Ok(what) = std::env::var(DESCRIBE_VAR) {
        return describe(&start(), &what);
    }
    match std::env::var(EDITOR_VAR) {
        Ok(scene) => run_editor(&start(), registry, &scene),
        Err(_) => okami_engine::main(registry),
    }
}

/// [`main`] for a program that knows its project (examples).
pub fn run_project(start: &Path, registry: Registry) -> ExitCode {
    if let Ok(what) = std::env::var(DESCRIBE_VAR) {
        return describe(start, &what);
    }
    match std::env::var(EDITOR_VAR) {
        Ok(scene) => run_editor(start, registry, &scene),
        Err(_) => okami_engine::run_project(start, registry),
    }
}

/// [`DESCRIBE_VAR`]'s mode: what `what` names, of the project containing
/// `start`, as one JSON line on stdout.
pub fn describe(start: &Path, what: &str) -> ExitCode {
    if what != "settings" {
        eprintln!("error: {DESCRIBE_VAR}={what}: only `settings` can be described");
        return ExitCode::FAILURE;
    }
    let project = match Project::find(start) {
        Ok(project) => project,
        Err(err) => {
            eprintln!("error: the project's settings couldn't be described: {err}");
            return ExitCode::FAILURE;
        }
    };
    let line = describe_settings(project.engine());
    let mut out = std::io::stdout().lock();
    if writeln!(out, "{line}").and_then(|()| out.flush()).is_err() {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

/// The settings description line for a project configured by `config`.
fn describe_settings(config: &EngineConfig) -> String {
    // `json!` builds a `serde_json::Value` from JSON-like syntax; the
    // sections are `Serialize` (they go in `ready` too), so they nest as-is.
    serde_json::json!({ "type": "settings", "settings": live_settings(&render_module_name(config)) }).to_string()
}

/// What the project's config calls its render module (`render` if it has none).
fn render_module_name(config: &EngineConfig) -> String {
    config.modules.iter().find(|m| m.kind == "render").map_or_else(|| RenderModule::default().name, |m| m.name.clone())
}

/// Errors logged (by the renderer) go to the editor.
static ERRORS: ErrorLog = ErrorLog::new();

/// The helper, on stdin and stdout, until stdin closes or the editor says
/// `quit`.
pub fn run_editor(start: &Path, registry: Registry, scene: &str) -> ExitCode {
    log::set_logger(&ERRORS).ok();
    log::set_max_level(log::LevelFilter::Warn);
    let input = Box::new(std::io::BufReader::new(std::io::stdin()));
    run_helper(start, registry, scene, None, Some(input), Box::new(std::io::stdout()))
}

/// The helper with commands read from `input` (`None`: nothing reads)
/// and everything said written to `output`, until `quit` (or `input`
/// ends); content built into `out` if given (tests), else where its
/// settings say. Runs the project's `content`, its `sim` paused (the
/// game's components registered) and the [`EditorModule`] in a `Runtime`.
pub fn run_helper(
    start: &Path,
    mut registry: Registry,
    scene: &str,
    out: Option<&Path>,
    input: Option<Box<dyn BufRead + Send>>,
    output: Box<dyn Write + Send>,
) -> ExitCode {
    let (project, clear_color, render) = match editor_project(start, out) {
        Ok(found) => found,
        Err(message) => {
            eprintln!("error: the scene editor's helper didn't start: {message}");
            return ExitCode::FAILURE;
        }
    };
    let quit = Arc::new(AtomicBool::new(false));
    let app = format!("{} · scene editor · {scene}", project.name());
    let io = EditorIo { input, output, app, scene: scene.to_owned(), clear_color, render, quit: quit.clone() };
    registry.add(module::KIND, EditorModule::factory(io));
    let mut config = project.engine().clone();
    config.modules.push(ModuleConfig { name: module::KIND.into(), kind: module::KIND.into(), settings: Settings::default() });
    let project = Project::in_memory(project.root(), project.name(), config).without_vscode();

    let mut runtime = Runtime::start(project, &registry);
    if runtime.failed().is_empty() && runtime.startup() {
        let period = runtime.update_period();
        while !quit.load(Ordering::SeqCst) && !runtime.finished() {
            let began = Instant::now();
            runtime.update();
            thread::sleep(period.saturating_sub(began.elapsed()));
        }
    }
    runtime.shut_down();
    let failures = runtime.failed();
    for failure in failures {
        eprintln!("error: the scene editor's helper: {failure}");
    }
    if failures.is_empty() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

/// The project containing `start` in editor mode: its `content` (built
/// first, into `out` if given) and its `sim`, paused (configured, so the
/// game registers its components, but never run), the sim's scene
/// left out (the scene is the editor's); never connecting to VS Code
/// itself (the helper speaks through its pipes). And the sim's
/// `clear_color` and the render module's settings (`[modules.render]`:
/// its shadows), for the editor's view to draw as the game does.
fn editor_project(start: &Path, out: Option<&Path>) -> Result<(Project, [f32; 3], RenderModule), String> {
    let project = Project::find(start).map_err(|err| err.to_string())?;
    let mut config: EngineConfig = project.engine().clone();
    let render = match config.modules.iter().find(|m| m.kind == "render") {
        Some(module) => RenderModule {
            name: module.name.clone(),
            settings: module.settings.parse().map_err(|err| format!("[modules.{}]: {err}", module.name))?,
        },
        None => RenderModule::default(),
    };
    config.modules.retain(|m| m.kind == "content" || m.kind == "sim");
    let mut clear_color = [0.0; 3];
    for module in &mut config.modules {
        let mut table = module.settings.table().clone();
        if module.kind == "content" {
            table.insert("build".into(), true.into());
            if let Some(out) = out {
                table.insert("out".into(), out.to_string_lossy().into_owned().into());
            }
        } else {
            table.remove("scene");
            table.insert("paused".into(), true.into());
            // Waiting for the scene editor's Play.
            table.insert("play".into(), true.into());
            if let Ok(settings) = Settings::new(table.clone()).parse::<okami_sim::SimSettings>() {
                clear_color = settings.clear_color;
            }
        }
        module.settings = Settings::new(table);
    }
    Ok((Project::in_memory(project.root(), project.name(), config).without_vscode(), clear_color, render))
}

/// Every component name scene files can use in this program, sorted.
pub fn components() -> Vec<String> {
    let registry = okami_ecs::ComponentRegistry::global().read().unwrap_or_else(|p| p.into_inner());
    registry.names().into_iter().map(str::to_owned).collect()
}

/// For each component scene files can use, the words its enum fields take
/// (`okami_ecs::field_choices`); components with none left out.
pub fn choices() -> BTreeMap<String, BTreeMap<String, Vec<String>>> {
    let registry = okami_ecs::ComponentRegistry::global().read().unwrap_or_else(|p| p.into_inner());
    registry
        .names()
        .into_iter()
        .map(|name| (name.to_owned(), registry.choices(name)))
        .filter(|(_, fields)| !fields.is_empty())
        .collect()
}

/// For each component scene files can use that has them, its fields'
/// defaults (`ComponentRegistry::defaults`) as TOML text.
pub fn defaults() -> BTreeMap<String, Vec<okami_protocol::scene::FieldDefault>> {
    let registry = okami_ecs::ComponentRegistry::global().read().unwrap_or_else(|p| p.into_inner());
    registry
        .names()
        .into_iter()
        .map(|name| {
            let fields = registry.defaults(name).into_iter();
            let fields = fields.map(|(field, value)| okami_protocol::scene::FieldDefault { field, value: toml_text(&value) });
            (name.to_owned(), fields.collect::<Vec<_>>())
        })
        .filter(|(_, fields)| !fields.is_empty())
        .collect()
}

fn choice(choice: &okami_sim::okami_behaviour::Choice) -> okami_protocol::scene::BehaviourChoice {
    okami_protocol::scene::BehaviourChoice { name: choice.name.into(), doc: choice.doc.into() }
}

/// The game's signals ([`Game::signals`](okami_sim::Game::signals)).
pub fn signals() -> Vec<okami_protocol::scene::BehaviourChoice> {
    okami_sim::okami_behaviour::declared_signals().iter().flatten().map(choice).collect()
}

/// The game's own blocks for behaviours
/// ([`Game::behaviour_value`](okami_sim::Game::behaviour_value)), described.
pub fn behaviour_blocks() -> Vec<okami_protocol::scene::BehaviourBlock> {
    use okami_protocol::scene::{BehaviourBlock, BehaviourPin};
    use okami_sim::behaviour_catalogue::{self as catalogue, NodeKind, PinKind};
    let pin = |p: &catalogue::PinInfo| BehaviourPin {
        name: p.name.into(),
        text: p.kind.is_name(),
        optional: p.optional,
        signal: p.kind == PinKind::Signal,
        choices: match p.kind {
            PinKind::Enum(choices) => choices.iter().map(choice).collect(),
            _ => Vec::new(),
        },
    };
    catalogue::registered()
        .into_iter()
        .map(|info| BehaviourBlock {
            op: info.op.into(),
            action: info.kind == NodeKind::Action,
            waits: info.waits,
            inputs: info.inputs.iter().map(pin).collect(),
            outputs: info.outputs.iter().map(|&o| o.into()).collect(),
            doc: info.doc.into(),
        })
        .collect()
}

/// `value` as a file would write it, numbers as `f32`s (the components'
/// own: `60°` in radians is `1.0471976`, not the `f64` of that `f32`).
fn toml_text(value: &toml::Value) -> String {
    match value {
        toml::Value::Float(x) => {
            let text = (*x as f32).to_string();
            if text.contains(['.', 'e', 'i', 'N']) { text } else { format!("{text}.0") }
        }
        toml::Value::Array(items) => format!("[{}]", items.iter().map(toml_text).collect::<Vec<_>>().join(", ")),
        other => other.to_string(),
    }
}

/// The helper's scene, renderer and [`Editor`], **stepped by hand**: the
/// project's content on a thread of its own, the render workstream
/// stepped by [`render`](Self::render). What tests drive (the helper
/// itself runs the same pieces as blocks: [`run_helper`]).
pub struct Session {
    pub project: String,
    runtime: Runtime,
    engine: Arc<Mutex<Engine>>,
    pub editor: Editor,
    render: okami_block::WorkstreamId,
    deltas: MailSender<RenderDelta>,
    pick: MailSender<PickRequest>,
    /// The gizmo, to the renderer's debug drawing.
    debug: MailSender<DebugDraw>,
    picked: MailReceiver<Picked>,
    /// What clicks picked, in order ([`Editor::picked`]'s answers): taken
    /// by the caller.
    pub picks: Vec<Option<usize>>,
    /// Where drops landed, in order ([`Editor::placed`]'s answers: the
    /// point and the entity under it): taken by the caller.
    pub placed: Vec<(okami_visual::glam::Vec3, Option<usize>)>,
    frames: MailReceiver<Image>,
    scenes: MailReceiver<okami_visual::okami_asset::Loaded<okami_ecs::Scene>>,
    released: MailReceiver<okami_visual::okami_asset::Release<okami_ecs::Scene>>,
    /// Content's thread.
    pub threads: Threads,
    stopped: bool,
}

impl Session {
    /// The project containing `start`, in editor mode (its content built
    /// into `out` if given, else where its settings say), with a render
    /// workstream and an [`Editor`].
    pub fn start(start: &Path, registry: &Registry, out: Option<&Path>) -> Result<Self, String> {
        let (project, clear_color, render_settings) = editor_project(start, out)?;
        let name = project.name().to_owned();
        let mut runtime = Runtime::start(project, registry);
        if let Some(failure) = runtime.failed().first() {
            let message = failure.to_string();
            runtime.shut_down();
            return Err(message);
        }
        let engine = runtime.engine().clone();
        let mut threads = Threads::default();
        let parts = (|| {
            let mut engine = engine.lock().unwrap_or_else(|p| p.into_inner());
            let viewport = Viewport::new(SIZE)?;
            let (render, readback) = okami_preview::viewport::add_render(&mut engine, &viewport, &render_settings.settings)?;
            let delivery = okami_block::Delivery::default();
            let err = |err: okami_block::EngineError| err.to_string();
            let deltas = engine.sender_tag(FRAME_DELTA).map_err(err)?;
            let pick = engine.sender_tag(PICK).map_err(err)?;
            let debug = engine.sender_tag(DEBUG_DRAW).map_err(err)?;
            let picked = engine.listen_tag(PICKED, delivery).map_err(err)?;
            let frames = engine.listen(readback, delivery).map_err(err)?;
            let scenes = engine.listen_tag(okami_ecs::Scene::LOADED, delivery).map_err(err)?;
            let released = engine.listen_tag(okami_ecs::Scene::RELEASE, delivery).map_err(err)?;
            let editor = Editor::new(&engine, viewport, clear_color);
            let content = engine.workstreams().find(|(_, l)| *l == okami_content::runtime::WORKSTREAM).map(|(id, _)| id);
            if let Some(content) = content {
                threads.start(&mut engine, "okami-editor", content, true);
            }
            Ok::<_, String>((editor, render, deltas, pick, debug, picked, frames, scenes, released))
        })();
        match parts {
            Ok((editor, render, deltas, pick, debug, picked, frames, scenes, released)) => Ok(Self {
                project: name,
                runtime,
                engine,
                editor,
                render,
                deltas,
                pick,
                debug,
                picked,
                picks: Vec::new(),
                placed: Vec::new(),
                frames,
                scenes,
                released,
                threads,
                stopped: false,
            }),
            Err(message) => {
                threads.stop();
                runtime.shut_down();
                Err(message)
            }
        }
    }

    /// The engine (locked).
    pub fn engine(&self) -> MutexGuard<'_, Engine> {
        self.engine.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// A frame, as the helper's blocks make one: the scenes content loaded
    /// given to the editor, its delta drawn (one render step, here) with a
    /// click's pick request, if any (what it picked selected, and kept in
    /// [`picks`](Self::picks)) with the gizmo's debug drawing, and the frame
    /// read back.
    pub fn render(&mut self) -> Result<Image, String> {
        for loaded in self.scenes.drain() {
            self.editor.scene_loaded(loaded);
        }
        for release in self.released.drain() {
            self.editor.scene_released(release);
        }
        let mut delta = RenderDelta::default();
        let mut draw = DebugDraw::default();
        self.editor.frame(&mut delta, &mut draw);
        self.debug.send(draw);
        if let Some(pick) = self.editor.take_pick() {
            self.pick.send(pick);
        }
        self.deltas.send(delta);
        {
            let mut engine = self.engine.lock().unwrap_or_else(|p| p.into_inner());
            engine.workstream_mut(self.render).ok_or("the render workstream was taken out of the engine")?.step();
            engine.collect_garbage();
        }
        for picked in self.picked.drain() {
            match self.editor.placed(picked.entity) {
                Some(placed) => self.placed.push(placed),
                None => {
                    let (entity, _) = self.editor.picked(picked.entity);
                    self.picks.push(entity);
                }
            }
        }
        self.frames.drain().last().ok_or_else(|| "no frame came back (see the log)".to_string())
    }

    /// Stop its threads and shut the engine down.
    pub fn stop(&mut self) {
        if !std::mem::replace(&mut self.stopped, true) {
            self.threads.stop();
            self.runtime.shut_down();
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The project's settings that change while it runs (its "globals"):
/// where each is in `config/engine.toml` (the render module is called
/// `render_module` there), described for Properties. Sent in `ready`;
/// edited there, the file's new text comes back as a `config` command
/// ([`live_render_settings`]).
pub fn live_settings(render_module: &str) -> Vec<okami_protocol::scene::SettingsSection> {
    use okami_content::{PropertiesExt, infer_properties};
    use okami_protocol::content::PropertyEditor;
    let shadows = infer_properties(&okami_visual::ShadowSettings::default())
        .doc("distance", "How far from the camera shadows reach, in world units. Beyond it things are lit (shadows fade out over the last tenth). Smaller is sharper.")
        .doc("cascades", "How many shadow maps share that distance: each covers a slice of the view, near ones small and sharp, far ones large and coarse.")
        .doc("map_size", "Each shadow map's size, in texels each way. Bigger is sharper and uses more memory (4 bytes a texel, per cascade).")
        .editor("distance", PropertyEditor::Float { min: Some(1.0), max: Some(500.0) })
        .editor("cascades", PropertyEditor::Int { min: Some(1), max: Some(okami_visual::MAX_CASCADES as i64) })
        .editor("map_size", PropertyEditor::Int { min: Some(256), max: Some(8192) });
    let visibility = infer_properties(&okami_visual::VisibilitySettings::default())
        .doc("cull", "Draw in each view (the camera, each shadow map) only what it sees. Off: everything is drawn everywhere: the same picture, slower.")
        .doc("show_bounds", "Draw the bounding volume tree culling uses: inner boxes tinted by height, each mesh's box in green.");
    vec![
        okami_protocol::scene::SettingsSection {
            module: render_module.to_owned(),
            path: vec!["shadows".to_owned()],
            title: "Shadows".to_owned(),
            properties: shadows,
        },
        okami_protocol::scene::SettingsSection {
            module: render_module.to_owned(),
            path: vec!["visibility".to_owned()],
            title: "Visibility".to_owned(),
            properties: visibility,
        },
    ]
}

/// The live render settings `config/engine.toml`'s `text` gives the
/// module called `render_module` (its defaults if the file has none).
pub fn live_render_settings(text: &str, render_module: &str) -> Result<okami_visual::runtime::LiveRenderSettings, String> {
    let config = okami_engine::EngineConfig::parse(text)?;
    let settings = match config.modules.iter().find(|m| m.name == render_module) {
        Some(module) => module.settings.parse::<RenderSettings>().map_err(|err| format!("[modules.{render_module}]: {err}"))?,
        None => RenderSettings::default(),
    };
    Ok(settings.live())
}

/// The project's render module, as its config has it: its name there
/// (where its settings are written) and its settings (not run by the
/// helper: they go to its own render workstream).
#[derive(Debug, Clone)]
pub struct RenderModule {
    pub name: String,
    pub settings: RenderSettings,
}

impl Default for RenderModule {
    fn default() -> Self {
        Self { name: "render".to_owned(), settings: RenderSettings::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The description names the module as the config calls it, so an
    /// edit in Properties lands in that module's table.
    #[test]
    fn settings_are_described_under_the_configs_render_module() {
        let config = EngineConfig::parse("[engine]\nmodules = [\"view\"]\n[modules.view]\nkind = \"render\"").unwrap();
        let line: serde_json::Value = serde_json::from_str(&describe_settings(&config)).unwrap();
        assert_eq!(line["type"], "settings");
        let sections = line["settings"].as_array().unwrap();
        assert!(!sections.is_empty());
        assert!(sections.iter().all(|s| s["module"] == "view"));

        let none: serde_json::Value = serde_json::from_str(&describe_settings(&EngineConfig::parse("").unwrap())).unwrap();
        assert_eq!(none["settings"][0]["module"], "render");
    }
}

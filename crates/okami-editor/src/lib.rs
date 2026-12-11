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

/// A project app's `main`: the scene editor's helper if [`EDITOR_VAR`] is
/// set, else the project, as `okami_engine::main` runs it.
pub fn main(registry: Registry) -> ExitCode {
    match std::env::var(EDITOR_VAR) {
        Ok(scene) => {
            let start = std::env::args_os()
                .nth(1)
                .or_else(|| std::env::var_os(okami_engine::PROJECT_VAR))
                .map(PathBuf::from)
                .or_else(|| std::env::current_dir().ok())
                .unwrap_or_else(|| PathBuf::from("."));
            run_editor(&start, registry, &scene)
        }
        Err(_) => okami_engine::main(registry),
    }
}

/// [`main`] for a program that knows its project (examples).
pub fn run_project(start: &Path, registry: Registry) -> ExitCode {
    match std::env::var(EDITOR_VAR) {
        Ok(scene) => run_editor(start, registry, &scene),
        Err(_) => okami_engine::run_project(start, registry),
    }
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
fn editor_project(start: &Path, out: Option<&Path>) -> Result<(Project, [f32; 3], RenderSettings), String> {
    let project = Project::find(start).map_err(|err| err.to_string())?;
    let mut config: EngineConfig = project.engine().clone();
    let render = match config.modules.iter().find(|m| m.kind == "render") {
        Some(module) => module.settings.parse::<RenderSettings>().map_err(|err| format!("[modules.render]: {err}"))?,
        None => RenderSettings::default(),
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
            let (render, readback) = okami_preview::viewport::add_render(&mut engine, &viewport, &render_settings)?;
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

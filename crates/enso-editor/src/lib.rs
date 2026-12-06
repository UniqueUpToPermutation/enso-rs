//! # enso-editor
//!
//! The scene editor's **helper** (docs/design/scene-editor.md): the
//! project's own program, started by the VS Code scene editor with
//! [`EDITOR_VAR`] set, drawing the scene being edited. A project's app
//! calls [`main`] instead of `enso_engine::main`: without the variable, it
//! runs the project as ever.
//!
//! In editor mode it runs the project's `content` and `sim` modules (so the
//! game's components are registered, and what the scene names loads from
//! the project's content), but not the sim's steps: **the game is paused**.
//! The scene comes as text from the editor (saved or not), is kept in a
//! world of the [`Editor`]'s own and drawn offscreen through the editor's
//! orbit camera, the move gizmo over it. JSON lines: commands on stdin,
//! events and frames (JPEG) on stdout ([`enso_protocol::scene`]).
//!
//! ```text
//!  main thread     the Editor: commands → the world; a frame when due: render (stepped here), gizmo
//!  content         the project's (its own thread)
//!  network         commands in, events out, the engine to VS Code (enso-preview's)
//!  stdin           reads stdin, mails the network
//!  vscode-reader   VS Code's socket (with ENSO_VSCODE)
//!  encode          frames as JPEG, mailed to the network
//! ```

mod camera;
mod editor;
mod gizmo;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{Arc, Mutex, MutexGuard},
    thread,
    time::{Duration, Instant},
};

use enso_block::Engine;
use enso_engine::{Project, Registry, Runtime, Settings};
use enso_preview::{
    encode::{EncodeHandles, add_encoder},
    network::{ErrorLog, NetworkHandles, Threads, Traffic, add_network, add_stdin},
};
use enso_protocol::scene::{SceneCommand, SceneEvent};

pub use camera::OrbitCamera;
pub use editor::{Editor, Image, MAX_SIZE, propagate_transforms};
pub use gizmo::{Gizmo, Handle};
pub use enso_protocol::scene::GizmoMode;

/// Set (to the scene's path, shown in VS Code): run as the scene editor's
/// helper, not the project.
pub const EDITOR_VAR: &str = "ENSO_EDITOR";

/// A project app's `main`: the scene editor's helper if [`EDITOR_VAR`] is
/// set, else the project, as `enso_engine::main` runs it.
pub fn main(registry: Registry) -> ExitCode {
    match std::env::var(EDITOR_VAR) {
        Ok(scene) => {
            let start = std::env::args_os()
                .nth(1)
                .or_else(|| std::env::var_os(enso_engine::PROJECT_VAR))
                .map(PathBuf::from)
                .or_else(|| std::env::current_dir().ok())
                .unwrap_or_else(|| PathBuf::from("."));
            run_editor(&start, registry, &scene)
        }
        Err(_) => enso_engine::main(registry),
    }
}

/// [`main`] for a program that knows its project (examples).
pub fn run_project(start: &Path, registry: Registry) -> ExitCode {
    match std::env::var(EDITOR_VAR) {
        Ok(scene) => run_editor(start, registry, &scene),
        Err(_) => enso_engine::run_project(start, registry),
    }
}

/// The first frame's size, until the editor says its own.
const SIZE: (u32, u32) = (640, 400);
/// At most this many frames a second (and only while fewer than
/// [`IN_FLIGHT`] wait to be shown).
const FPS: f64 = 60.0;
/// Frames drawn and not yet shown, at most.
const IN_FLIGHT: u32 = 2;
const JPEG_QUALITY: u8 = 85;
/// After a change, frames keep coming this long (what it named may still
/// be loading); then only every [`IDLE`].
const SETTLE: Duration = Duration::from_secs(2);
const IDLE: Duration = Duration::from_millis(500);
/// Waiting for a frame to be shown, or for something to do: look again
/// this soon.
const POLL: Duration = Duration::from_millis(2);

/// Errors logged (by the renderer) go to the editor.
static ERRORS: ErrorLog = ErrorLog::new();

/// The helper, until stdin closes or the editor says `quit`.
pub fn run_editor(start: &Path, registry: Registry, scene: &str) -> ExitCode {
    log::set_logger(&ERRORS).ok();
    log::set_max_level(log::LevelFilter::Warn);

    let mut session = match Session::start(start, &registry, None) {
        Ok(session) => session,
        Err(message) => {
            eprintln!("error: the scene editor's helper didn't start: {message}");
            return ExitCode::FAILURE;
        }
    };
    let name = format!("{} · scene editor · {scene}", session.project);
    let io = {
        let mut engine = session.engine();
        add_io(&mut engine, enso_vscode::address_from_env().map(|address| (address, name)))
    };
    let (network, encoder, stdin) = match io {
        Ok(handles) => handles,
        Err(message) => {
            eprintln!("error: the helper's workstreams: {message}");
            session.stop();
            return ExitCode::FAILURE;
        }
    };
    ERRORS.connect(network.traffic.clone());
    {
        let mut engine = session.engine.lock().unwrap_or_else(|p| p.into_inner());
        for id in [network.id, encoder.id].into_iter().chain(network.reader) {
            session.threads.start(&mut engine, "enso-editor", id, true);
        }
        // Reading stdin can't be interrupted everywhere: not waited for.
        session.threads.start(&mut engine, "enso-editor", stdin, false);
    }
    let say = |event: SceneEvent| network.traffic.send(Traffic::event(&event));
    say(SceneEvent::Ready { components: components(), choices: choices() });

    let mut published = None;
    let period = Duration::from_secs_f64(1.0 / FPS);
    let mut next_frame = Instant::now();
    let mut busy_until = Instant::now() + SETTLE;
    let mut in_flight = 0u32;
    loop {
        for command in network.commands.drain() {
            if command != SceneCommand::Frame {
                busy_until = Instant::now() + SETTLE;
            }
            match command {
                SceneCommand::Frame => in_flight = in_flight.saturating_sub(1),
                SceneCommand::Quit => {
                    session.stop();
                    return ExitCode::SUCCESS;
                }
                SceneCommand::Scene { text } => match session.editor.scene(&text) {
                    Ok(entities) => say(SceneEvent::Loaded { entities }),
                    Err(message) => say(SceneEvent::Error { message }),
                },
                SceneCommand::Select { entity } => session.editor.select(entity),
                SceneCommand::Gizmo { mode } => session.editor.set_mode(mode),
                SceneCommand::Pointer(pointer) => {
                    for event in session.editor.pointer(pointer) {
                        say(event);
                    }
                }
                SceneCommand::Resize { width, height } => session.editor.resize(width, height),
                SceneCommand::Home => session.editor.home(),
                SceneCommand::Unknown => {}
            }
        }
        in_flight = in_flight.saturating_sub(encoder.unsent.drain().count() as u32);
        {
            let engine = session.engine();
            if published != Some(engine.revision()) {
                published = Some(engine.revision());
                network.traffic.send(Traffic::Publish(Arc::new(engine.snapshot())));
            }
        }
        let now = Instant::now();
        if in_flight >= IN_FLIGHT || now < next_frame {
            thread::sleep(POLL);
            continue;
        }
        next_frame = (next_frame + if now < busy_until { period } else { IDLE }).max(now);
        let frame = {
            let mut engine = session.engine.lock().unwrap_or_else(|p| p.into_inner());
            session.editor.render(&mut engine)
        };
        match frame {
            Ok(image) => {
                in_flight += 1;
                encoder.frames.send(image);
            }
            Err(message) => say(SceneEvent::Error { message }),
        }
    }
}

/// Every component name scene files can use in this program, sorted.
pub fn components() -> Vec<String> {
    let registry = enso_ecs::ComponentRegistry::global().read().unwrap_or_else(|p| p.into_inner());
    registry.names().into_iter().map(str::to_owned).collect()
}

/// For each component scene files can use, the words its enum fields take
/// (`enso_ecs::field_choices`); components with none left out.
pub fn choices() -> BTreeMap<String, BTreeMap<String, Vec<String>>> {
    let registry = enso_ecs::ComponentRegistry::global().read().unwrap_or_else(|p| p.into_inner());
    registry
        .names()
        .into_iter()
        .map(|name| (name.to_owned(), registry.choices(name)))
        .filter(|(_, fields)| !fields.is_empty())
        .collect()
}

/// The network (with its `vscode-reader`), encode and stdin workstreams.
fn add_io(
    engine: &mut Engine,
    vscode: Option<(String, String)>,
) -> Result<(NetworkHandles<SceneCommand>, EncodeHandles, enso_block::WorkstreamId), String> {
    let network = add_network::<SceneCommand>(engine, Box::new(std::io::stdout()), vscode)?;
    let encoder = add_encoder(engine, JPEG_QUALITY, network.inbox)?;
    let stdin = add_stdin(engine, network.inbox)?;
    Ok((network, encoder, stdin))
}

/// The project's engine in editor mode, and the [`Editor`] drawing in it:
/// what [`run_editor`] runs, and tests drive by hand.
pub struct Session {
    pub project: String,
    runtime: Runtime,
    engine: Arc<Mutex<Engine>>,
    pub editor: Editor,
    /// Content's thread, and those added later.
    pub threads: Threads,
    stopped: bool,
}

impl Session {
    /// The project containing `start`, in editor mode: its `content` (built
    /// first, into `out` if given, else where its settings say) on a thread
    /// of its own, its `sim` configured (the game's components registered)
    /// but never stepped, and an [`Editor`] with its render workstream.
    pub fn start(start: &Path, registry: &Registry, out: Option<&Path>) -> Result<Self, String> {
        let project = Project::find(start).map_err(|err| err.to_string())?;
        let mut config = project.engine().clone();
        // The helper says itself to VS Code (its network workstream).
        config.vscode = None;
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
                // The scene is the editor's.
                table.remove("scene");
                if let Ok(settings) = Settings::new(table.clone()).parse::<enso_sim::SimSettings>() {
                    clear_color = settings.clear_color;
                }
            }
            module.settings = Settings::new(table);
        }
        let name = project.name().to_owned();
        let project = Project::in_memory(project.root(), project.name(), config);
        let mut runtime = Runtime::start(project, registry);
        if let Some(failure) = runtime.failed().first() {
            let message = failure.to_string();
            runtime.shut_down();
            return Err(message);
        }
        let engine = runtime.engine().clone();
        let mut threads = Threads::default();
        let editor = {
            let mut engine = engine.lock().unwrap_or_else(|p| p.into_inner());
            let find = |engine: &Engine, label: &str| engine.workstreams().find(|(_, l)| *l == label).map(|(id, _)| id);
            // Paused: the sim's steps never run (its workstream only made
            // the game register its components).
            if let Some(sim) = find(&engine, enso_sim::WORKSTREAM) {
                drop(engine.take(sim));
            }
            let editor = Editor::new(&mut engine, SIZE, clear_color);
            if let Some(content) = find(&engine, enso_content::runtime::WORKSTREAM) {
                threads.start(&mut engine, "enso-editor", content, true);
            }
            editor
        };
        match editor {
            Ok(editor) => Ok(Self { project: name, runtime, engine, editor, threads, stopped: false }),
            Err(message) => {
                threads.stop();
                runtime.shut_down();
                Err(message)
            }
        }
    }

    /// The engine (locked): to render, or add workstreams.
    pub fn engine(&self) -> MutexGuard<'_, Engine> {
        self.engine.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// [`Editor::render`] in this session's engine.
    pub fn render(&mut self) -> Result<Image, String> {
        let mut engine = self.engine.lock().unwrap_or_else(|p| p.into_inner());
        self.editor.render(&mut engine)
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

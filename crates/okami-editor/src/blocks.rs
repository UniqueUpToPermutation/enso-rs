//! The **editor** workstream: the scene editor's commands applied to its
//! scene, frames asked of the renderer when due (the gizmo drawn by the
//! renderer, as debug drawing mailed with the frame's delta).
//!
//! ```text
//!  network ──SceneCommand──▶ editor (Phased)
//!                            ├─ begin     AwaitEditor: sleeps until a command, a frame drawn,
//!                            │            or a frame due; paces frames
//!                            ├─ parallel  EditorParallel
//!                            │  ├─ edit scene  EditScene: the Editor (the world, camera, gizmo);
//!                            │  │              events ──▶ network; RenderDelta ──FRAME_DELTA──▶ render;
//!                            │  │              the gizmo's DebugDraw ──DEBUG_DRAW──▶ render (before the delta);
//!                            │  │              a click's PickRequest ──PICK──▶ render (with the delta)
//!                            │  └─ send frame  SendFrame: the frame drawn ──▶ encode
//!                            └─ end       Repeat
//!  render (its own thread) … Readback ──Image──▶ AwaitEditor;  AwaitDeltas ──DRAWN──▶ EditScene;
//!                            IdPass ──PICKED──▶ EditScene (selects it, says `picked`)
//!  encode ──unsent──▶ AwaitEditor
//!  while playing: EditScene ──POINTER_INPUT, KEY_INPUT, WINDOW_INPUT, ALL_INPUT──▶ play (the game's blocks)
//! ```
//!
//! **One frame is drawn at a time:** a delta goes to the renderer only once
//! the last frame came back, so each frame that comes back is the answer to
//! the last delta, and the gizmo in it is the one sent with that delta.
//! (The renderer's first step draws a frame nobody asked for: dropped.)
//! **Paced by change:** 60 frames a second for 2 s after any command (what
//! a text names may still be loading), then 2 a second; never more than two
//! waiting to be shown (the scene editor says `frame` for each it showed).

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use okami_block::{Block, In, Inbox, Io, Out, Outbox, Ports, Registrar, Tag, Waited};
use okami_ecs::{Scene, WorldTransform};
use okami_core::{InputEvent, KeyEvent, PointerEvent, WindowEvent};
use okami_engine::{
    input::{ALL_INPUT, KEY_INPUT, POINTER_INPUT, WINDOW_INPUT},
    visualizers::{VISUALIZERS, Visualizers},
};
use okami_sim::play::{PLAY, PLAYED, PlayFrame, PlayMail};
use okami_preview::network::NetworkMail;
use okami_protocol::scene::{SceneCommand, SceneEvent};
use okami_visual::{
    Camera, DEBUG_DRAW, DebugDraw, PICK, PICKED, PickRequest, Picked, RenderDelta,
    glam::Mat4,
    okami_asset::{Asset, Loaded, Release},
    runtime::{DRAWN, FRAME_DELTA, LiveRenderSettings, RENDER_SETTINGS},
};

use crate::{Image, editor::Editor, input::GameInput};

/// At most this many frames a second (and only while fewer than
/// [`IN_FLIGHT`] wait to be shown).
const FPS: f64 = 60.0;
/// Frames drawn and not yet shown, at most.
const IN_FLIGHT: u32 = 2;
/// After a change, frames keep coming this long (what it named may still
/// be loading); then only every [`IDLE`].
const SETTLE: Duration = Duration::from_secs(2);
const IDLE: Duration = Duration::from_millis(500);
/// A frame that hasn't come back by then won't (it couldn't be read):
/// ask for the next.
const RENDER_TIMEOUT: Duration = Duration::from_secs(2);

/// [`AwaitEditor`] → the Parallel blocks.
const COMMANDS: Tag<Vec<SceneCommand>> = Tag::named("okami_editor::commands");
const FRAME_DUE: Tag<bool> = Tag::named("okami_editor::frame_due");
const DRAWN_FRAME: Tag<Option<Image>> = Tag::named("okami_editor::drawn_frame");

/// Keeps the editor asleep until there's something to do: a command from
/// the scene editor, a frame back from the renderer, or the next frame
/// due. Decides when a frame is due (see the [module docs](self)).
///
/// The editor workstream's Begin: waits on its inboxes
/// ([`Io::wait_any`]), until the next frame is due if one may be asked
/// for. `quit` (or stdin closing) sets the flag the helper's main thread
/// watches, and stops the frames.
#[derive(Ports)]
pub struct AwaitEditor {
    quit: Arc<AtomicBool>,
    /// From the network (its `ParseCommands`).
    #[inbox]
    pub commands: Inbox<SceneCommand>,
    /// From the render workstream (its `Readback`).
    #[inbox]
    pub frames: Inbox<Image>,
    /// From the encoder: frames it couldn't encode (as good as shown).
    #[inbox]
    pub unsent: Inbox<()>,
    /// This step's commands, for [`EditScene`] (not `frame` or `quit`).
    #[output(provides = COMMANDS)]
    pub received: Out<Vec<SceneCommand>>,
    /// Ask the renderer for a frame this step.
    #[output(provides = FRAME_DUE)]
    pub frame_due: Out<bool>,
    /// The frame that came back, for [`SendFrame`].
    #[output(provides = DRAWN_FRAME)]
    pub drawn: Out<Option<Image>>,
    next_frame: Instant,
    busy_until: Instant,
    /// Frames sent to be shown, not yet shown.
    in_flight: u32,
    /// When the frame being drawn was asked for, if one is.
    rendering: Option<Instant>,
    quitting: bool,
    /// Playing: frames keep coming (the scene moves on its own).
    playing: bool,
}

impl AwaitEditor {
    /// `quit`: set when the scene editor says `quit` (or stdin closes).
    pub fn new(quit: Arc<AtomicBool>) -> Self {
        let now = Instant::now();
        Self {
            quit,
            commands: Inbox::default(),
            frames: Inbox::default(),
            unsent: Inbox::default(),
            received: Out::default(),
            frame_due: Out::default(),
            drawn: Out::default(),
            next_frame: now,
            busy_until: now + SETTLE,
            in_flight: 0,
            rendering: None,
            quitting: false,
            playing: false,
        }
    }
}

impl Block for AwaitEditor {
    fn process(&mut self, io: &Io) {
        *io.write(self.frame_due) = false;
        let now = Instant::now();
        let timeout = match self.rendering {
            Some(asked) => Some((asked + RENDER_TIMEOUT).saturating_duration_since(now)),
            None if self.in_flight < IN_FLIGHT && !self.quitting => Some(self.next_frame.saturating_duration_since(now)),
            None => None, // nothing to do until something comes
        };
        if io.wait_any(&[self.commands.into(), self.frames.into(), self.unsent.into()], timeout) == Waited::Interrupted {
            return; // shutting down
        }
        let now = Instant::now();
        {
            let mut received = io.write(self.received);
            for command in io.receive(self.commands) {
                match command {
                    SceneCommand::Frame => self.in_flight = self.in_flight.saturating_sub(1),
                    SceneCommand::Quit => {
                        self.quitting = true;
                        self.quit.store(true, Ordering::SeqCst);
                    }
                    SceneCommand::Unknown => {}
                    command => {
                        if let SceneCommand::Play { on } = command {
                            self.playing = on;
                        }
                        self.busy_until = now + SETTLE;
                        received.push(command);
                    }
                }
            }
        }
        for () in io.receive(self.unsent) {
            self.in_flight = self.in_flight.saturating_sub(1);
        }
        for frame in io.receive(self.frames) {
            // Only the answer to the frame asked for.
            if self.rendering.take().is_some() {
                self.in_flight += 1;
                *io.write(self.drawn) = Some(frame);
            }
        }
        if self.rendering.is_some_and(|asked| now >= asked + RENDER_TIMEOUT) {
            self.rendering = None;
        }
        let due = self.rendering.is_none() && self.in_flight < IN_FLIGHT && !self.quitting && now >= self.next_frame;
        if due {
            self.rendering = Some(now);
            let period = if now < self.busy_until || self.playing { Duration::from_secs_f64(1.0 / FPS) } else { IDLE };
            // A frame behind: from now, not a burst.
            self.next_frame = (self.next_frame + period).max(now);
        }
        *io.write(self.frame_due) = due;
    }
}

/// The scene being edited ([`Editor`]): applies the scene editor's
/// commands (a new text, the selection, the gizmo's mode, the pointer,
/// the viewport's size, Home), says what came of them (`loaded`,
/// `moving`, `moved`, errors; `ready` first), and when a frame is due,
/// mails the renderer what changed (a `RenderDelta`, tagged
/// `FRAME_DELTA`) with the gizmo as debug drawing (`DEBUG_DRAW`, mailed
/// first, so the renderer's step for the delta draws it).
///
/// The scenes content loads for it (nested ones: prefabs) come by mail;
/// the deltas the renderer is done with come back here to be filled again.
#[derive(Ports)]
pub struct EditScene {
    editor: Editor,
    /// The render module's name in the project's config: where its live
    /// settings are, in a `config` text.
    render_module: String,
    /// Deltas back from the renderer, emptied.
    pool: Vec<RenderDelta>,
    greeted: bool,
    /// The view last said (`SceneEvent::Camera`): through, available.
    camera_said: Option<(bool, bool)>,
    /// Play's state: off, playing, or stopping (since when: the stop's
    /// step not back yet).
    play_state: PlayState,
    /// A step asked of the play, not back yet.
    stepping: bool,
    /// The play's steps since the last frame: all go to the renderer with
    /// the next (none is skipped).
    played_frames: Vec<PlayFrame>,
    /// The viewport's pointer as the played game's mouse.
    game_input: GameInput,
    #[input(take, requests = COMMANDS)]
    pub commands: In<Vec<SceneCommand>>,
    #[input(requests = FRAME_DUE)]
    pub frame_due: In<bool>,
    #[inbox(capacity = 64, requests = Scene::LOADED)]
    pub loaded: Inbox<Loaded<Scene>>,
    #[inbox(capacity = 64, requests = Scene::RELEASE)]
    pub released: Inbox<Release<Scene>>,
    #[inbox(provides = DRAWN)]
    pub returned: Inbox<RenderDelta>,
    /// To the network: events for the scene editor.
    #[outbox]
    pub events: Outbox<NetworkMail>,
    #[outbox(requests = FRAME_DELTA)]
    pub delta: Outbox<RenderDelta>,
    /// A click to pick at: to the renderer's `IdPass`, with a frame's delta
    /// (the renderer draws only when one comes).
    #[outbox(requests = PICK)]
    pub pick: Outbox<PickRequest>,
    /// What it picked.
    #[inbox(capacity = 8, requests = PICKED)]
    pub picked: Inbox<Picked>,
    /// The gizmo, drawn by the renderer over everything.
    #[outbox(requests = DEBUG_DRAW)]
    pub debug: Outbox<DebugDraw>,
    /// The project's live render settings, as `config/engine.toml` is
    /// edited (a `config` command): to the renderer's `Frame`.
    #[outbox(requests = RENDER_SETTINGS)]
    pub render_settings: Outbox<LiveRenderSettings>,
    /// To the play workstream (the sim's, paused until Play): start, a
    /// step, stop.
    #[outbox(requests = PLAY)]
    pub play: Outbox<PlayMail>,
    /// Its steps' deltas.
    #[inbox(provides = PLAYED)]
    pub played: Inbox<PlayFrame>,
    /// The played game's input, by the tags a window's has (there's no
    /// window here): the mouse, while the view is the scene's camera.
    #[outbox(provides = POINTER_INPUT)]
    pub pointer_input: Outbox<PointerEvent>,
    /// Its keys, whatever the view.
    #[outbox(provides = KEY_INPUT)]
    pub key_input: Outbox<KeyEvent>,
    /// The viewport's size, as the window's.
    #[outbox(provides = WINDOW_INPUT)]
    pub window_input: Outbox<WindowEvent>,
    /// All of them, in order.
    #[outbox(provides = ALL_INPUT)]
    pub all_input: Outbox<InputEvent>,
    /// The debug visualizers turned on, as a game's connection to VS Code
    /// says them: to the renderer and the play.
    #[outbox(provides = VISUALIZERS)]
    pub visualizers: Outbox<Visualizers>,
}

/// Whether the scene is playing.
#[derive(Debug, Clone, Copy, PartialEq)]
enum PlayState {
    Off,
    On,
    /// Asked to stop at this time: its last step (despawning what it
    /// played) not back yet.
    Stopping(Instant),
}

/// A stop that hasn't come back by then won't (nothing plays): the
/// editor's scene comes back anyway.
const STOP_TIMEOUT: Duration = Duration::from_secs(2);

impl EditScene {
    pub fn new(editor: Editor, render_module: String) -> Self {
        Self {
            editor,
            render_module,
            pool: Vec::new(),
            greeted: false,
            camera_said: None,
            play_state: PlayState::Off,
            stepping: false,
            played_frames: Vec::new(),
            game_input: GameInput::default(),
            commands: In::default(),
            frame_due: In::default(),
            loaded: Inbox::default(),
            released: Inbox::default(),
            returned: Inbox::default(),
            events: Outbox::default(),
            delta: Outbox::default(),
            pick: Outbox::default(),
            picked: Inbox::default(),
            debug: Outbox::default(),
            render_settings: Outbox::default(),
            play: Outbox::default(),
            played: Inbox::default(),
            pointer_input: Outbox::default(),
            key_input: Outbox::default(),
            window_input: Outbox::default(),
            all_input: Outbox::default(),
            visualizers: Outbox::default(),
        }
    }
}

impl Block for EditScene {
    fn process(&mut self, io: &Io) {
        let say = |event: SceneEvent| io.send(self.events, NetworkMail::event(&event));
        let to_game = |event: InputEvent| {
            match &event {
                InputEvent::Pointer(pointer) => io.send(self.pointer_input, *pointer),
                InputEvent::Window(window) => io.send(self.window_input, *window),
                InputEvent::Key(key) => io.send(self.key_input, *key),
                InputEvent::Text(_) => {}
            }
            io.send(self.all_input, event);
        };
        if !std::mem::replace(&mut self.greeted, true) {
            say(SceneEvent::Ready {
                components: crate::components(),
                choices: crate::choices(),
                defaults: crate::defaults(),
                settings: crate::live_settings(&self.render_module),
                behaviour_blocks: crate::behaviour_blocks(),
                tags: okami_ecs::declared_tags(),
                signals: crate::signals(),
            });
        }
        for loaded in io.receive(self.loaded) {
            self.editor.scene_loaded(loaded);
        }
        for release in io.receive(self.released) {
            self.editor.scene_released(release);
        }
        self.pool.extend(io.receive(self.returned));
        for frame in io.receive(self.played) {
            self.stepping = false;
            self.played_frames.push(frame);
        }
        for picked in io.receive(self.picked) {
            if self.play_state != PlayState::Off {
                continue; // the play's entities: nothing of the file's (locked)
            }
            // A drop's pick, or a click's.
            match self.editor.placed(picked.entity) {
                Some((point, entity)) => say(SceneEvent::Placed { point: point.to_array(), entity }),
                None => {
                    let (entity, entities) = self.editor.picked(picked.entity);
                    say(SceneEvent::Picked { entity, entities });
                }
            }
        }
        for command in io.take(self.commands) {
            match command {
                SceneCommand::Scene { text } => match self.editor.scene(&text) {
                    Ok(entities) => say(SceneEvent::Loaded { entities }),
                    Err(message) => say(SceneEvent::Error { message }),
                },
                SceneCommand::Select { entity, entities } => self.editor.select_many(entity, &entities),
                SceneCommand::Gizmo { mode } => self.editor.set_mode(mode),
                SceneCommand::Pointer(pointer) if self.play_state == PlayState::On && self.editor.game_has_mouse() => {
                    self.game_input.pointer(pointer).into_iter().for_each(to_game);
                }
                SceneCommand::Pointer(pointer) => {
                    for event in self.editor.pointer(pointer) {
                        say(event);
                    }
                }
                SceneCommand::Key { key, pressed, repeat } => {
                    if self.play_state == PlayState::On {
                        self.game_input.key(&key, pressed, repeat).into_iter().for_each(to_game);
                    }
                }
                SceneCommand::Resize { width, height } => self.editor.resize(width, height),
                SceneCommand::Home => self.editor.home(),
                SceneCommand::Time { seconds, animation } => self.editor.set_time(seconds, animation),
                SceneCommand::Layers { layers } => self.editor.show_layers(layers),
                SceneCommand::Snap(snap) => self.editor.set_snap(snap),
                SceneCommand::Through { on } => {
                    self.editor.set_through(on);
                    if !self.editor.game_has_mouse() {
                        self.game_input.release().into_iter().for_each(to_game);
                    }
                }
                SceneCommand::Place { x, y } => self.editor.place(x, y),
                // A text that doesn't read (half typed) changes nothing.
                SceneCommand::Config { text } => match crate::live_render_settings(&text, &self.render_module) {
                    Ok(settings) => io.send(self.render_settings, settings),
                    Err(message) => say(SceneEvent::Error { message: format!("config/engine.toml: {message}") }),
                },
                SceneCommand::Visualizers { shown } => {
                    let shown: Visualizers = shown.into_iter().collect();
                    io.send(self.visualizers, shown.clone());
                    self.editor.set_visualizers(shown);
                }
                SceneCommand::Play { on: true } if self.play_state == PlayState::Off => match self.editor.play() {
                    Ok(scene) => {
                        io.send(self.play, PlayMail::Start(scene));
                        self.play_state = PlayState::On;
                        self.stepping = false;
                        // The size is said again: this game hasn't heard it.
                        self.game_input = GameInput::default();
                        self.game_input.resized(self.editor.size()).into_iter().for_each(to_game);
                        say(SceneEvent::Playing { on: true });
                    }
                    Err(message) => {
                        say(SceneEvent::Error { message: format!("can't play: {message}") });
                        say(SceneEvent::Playing { on: false });
                    }
                },
                SceneCommand::Play { on: false } if self.play_state == PlayState::On => {
                    // Before the stop, whose step takes it: the next play starts clean.
                    self.game_input.release().into_iter().for_each(to_game);
                    io.send(self.play, PlayMail::Stop);
                    self.play_state = PlayState::Stopping(Instant::now());
                }
                SceneCommand::Play { .. } => {}
                // AwaitEditor's.
                SceneCommand::Frame | SceneCommand::Quit | SceneCommand::Unknown => {}
            }
        }
        if *io.read(self.frame_due) {
            let mut delta = self.pool.pop().unwrap_or_default();
            // The play's steps first: its time and camera reach the editor
            // (the camera's place in a step of its own, if only it moves).
            let mut stopped = matches!(self.play_state, PlayState::Stopping(at) if at.elapsed() > STOP_TIMEOUT);
            let mut played = Vec::new();
            for mut frame in self.played_frames.drain(..) {
                if let Some(changes) = frame.delta.changes_mut::<Camera>() {
                    // The view is the editor's: the scene's camera is only looked through.
                    if let Some((entity, Some(&camera))) = changes.iter().find(|(_, c)| c.is_some()) {
                        self.editor.play_camera(entity, camera);
                    }
                    changes.clear();
                }
                if let Some(camera) = self.editor.scene_camera()
                    && let Some(changes) = frame.delta.changes_mut::<WorldTransform>()
                    && let Some((_, world)) = changes.iter().find(|&(entity, _)| entity == camera)
                {
                    self.editor.play_camera_at(world.map_or(Mat4::IDENTITY, |w| w.matrix()));
                }
                self.editor.set_play_time(frame.time);
                stopped |= frame.stopped;
                played.push(frame.delta);
            }
            let mut draw = DebugDraw::default();
            self.editor.frame(&mut delta, &mut draw);
            if self.play_state == PlayState::On {
                // A resize counts from this frame.
                self.game_input.resized(self.editor.size()).into_iter().for_each(to_game);
            }
            for mut step in played {
                delta.append(&mut step);
                self.pool.push(step);
            }
            match self.play_state {
                // The play's debug drawing is drawn (it's mailed by its own).
                PlayState::On => {
                    if !self.stepping {
                        io.send(self.play, PlayMail::Step(self.pool.pop()));
                        self.stepping = true;
                    }
                }
                PlayState::Stopping(_) if stopped => {
                    self.play_state = PlayState::Off;
                    self.stepping = false;
                    self.editor.stop();
                    say(SceneEvent::Playing { on: false });
                }
                PlayState::Stopping(_) => {}
                PlayState::Off => io.send(self.debug, draw),
            }
            if self.play_state != PlayState::Off {
                self.editor.take_pick(); // locked while playing
            }
            // Before the delta: the renderer's step this delta wakes takes it
            // if it came before that step began, else the next one does (a
            // waiting Begin raises only its own inbox's budget): a frame
            // later at most, and frames keep coming after a click.
            if let Some(pick) = self.editor.take_pick() {
                io.send(self.pick, pick);
            }
            io.send(self.delta, delta);
        }
        let camera = (self.editor.through(), self.editor.has_camera());
        if self.camera_said.replace(camera) != Some(camera) {
            say(SceneEvent::Camera { through: camera.0, available: camera.1 });
        }
    }
}

/// Sends each frame the renderer drew (the gizmo in it) to be encoded.
#[derive(Ports, Default)]
pub struct SendFrame {
    #[input(take, requests = DRAWN_FRAME)]
    pub frame: In<Option<Image>>,
    /// To the encoder.
    #[outbox]
    pub frames: Outbox<Image>,
}

impl Block for SendFrame {
    fn process(&mut self, io: &Io) {
        if let Some(frame) = io.take(self.frame) {
            io.send(self.frames, frame);
        }
    }
}

/// The editor workstream's Parallel phase: [`EditScene`] and
/// [`SendFrame`].
#[derive(okami_block::BlockDoc)]
pub struct EditorParallel {
    editor: Option<(Editor, String)>,
    pub edit: okami_block::Child<EditScene>,
    pub send: okami_block::Child<SendFrame>,
}

impl EditorParallel {
    pub fn new(editor: Editor, render_module: String) -> Self {
        Self { editor: Some((editor, render_module)), edit: Default::default(), send: Default::default() }
    }
}

impl Ports for EditorParallel {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}

    fn doc(&self) -> &'static str {
        Self::BLOCK_DOC
    }
}

impl Block for EditorParallel {
    fn register(&mut self, r: &mut Registrar) {
        // Registered once per build (the editor moves into its block).
        let Some((editor, render_module)) = self.editor.take() else { return };
        self.edit = r.child("edit scene", EditScene::new(editor, render_module));
        self.send = r.child("send frame", SendFrame::default());
    }
}

/// The editor workstream's root.
pub type EditorRoot = okami_block::Phased<AwaitEditor, EditorParallel, okami_block::Repeat>;

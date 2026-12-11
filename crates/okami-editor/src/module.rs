//! The `editor` engine module: the helper's workstreams, added to the
//! project's engine (after its `content` and paused `sim`) and run by
//! okami-engine's `Runtime`, each on a thread of its own, as a game's are.
//!
//! ```text
//!  stdin    ReadStdin: a line per step ──mail──▶ network            (not joined: see below)
//!  network  commands in, events and snapshots out (okami-preview's)
//!  editor   AwaitEditor → EditScene + SendFrame (crate::blocks)
//!  render   the renderer, offscreen, ending in Readback (okami_preview::viewport)
//!  encode   frames as JPEG ──mail──▶ network (okami-preview's)
//! ```
//!
//! Its [`update`](Module::update), on the main thread, publishes the
//! engine's structure to VS Code (through the network) when it changes, as
//! the runtime does for a game.
//!
//! Reading stdin can't be interrupted on every platform, so the `stdin`
//! workstream isn't the runtime's (which joins its threads when it stops):
//! the module starts it and lets it end with the process (or with stdin).

use std::{
    io::{BufRead, Write},
    sync::{
        Arc, Mutex,
        atomic::AtomicBool,
    },
};

use okami_block::{Phase, Phased, Repeat, Workstream, WorkstreamId};
use okami_engine::{Configure, Context, Module, ModuleError, Schedule};
use okami_preview::{
    encode::add_encoder,
    network::{ReadStdin, Threads, NetworkMail, add_network, add_reader},
};
use okami_protocol::scene::SceneCommand;

use crate::{
    blocks::{AwaitEditor, EditorParallel, EditorRoot},
    editor::Editor,
};
use okami_preview::viewport::{Viewport, add_render};

/// The module's kind, in the helper's config.
pub const KIND: &str = "editor";

/// The first frame's size, until the scene editor says its own.
pub const SIZE: (u32, u32) = (640, 400);
const JPEG_QUALITY: u8 = 85;

/// What the module talks through, and what it tells the helper.
pub struct EditorIo {
    /// Where commands come from (stdin; `None`: nothing reads, for tests
    /// that post to the network themselves).
    pub input: Option<Box<dyn BufRead + Send>>,
    /// Where events, frames and snapshots go (stdout).
    pub output: Box<dyn Write + Send>,
    /// The name VS Code shows.
    pub app: String,
    /// The scene's path in the content folder (`OKAMI_EDITOR`).
    pub scene: String,
    /// The scenes' background (linear RGB): the sim's `clear_color`.
    pub clear_color: [f32; 3],
    /// The project's render module (`[modules.render]`: its name, and its
    /// settings, the shadows).
    pub render: crate::RenderModule,
    /// Set when the scene editor says `quit` (or stdin closes).
    pub quit: Arc<AtomicBool>,
}

/// See the [module docs](self).
pub struct EditorModule {
    io: Option<EditorIo>,
    /// The network's inbox, for snapshots and logged errors.
    mail: Option<okami_block::MailSender<NetworkMail>>,
    published: Option<u64>,
    stdin: Option<WorkstreamId>,
    threads: Threads,
}

impl EditorModule {
    pub fn new(io: EditorIo) -> Self {
        Self { io: Some(io), mail: None, published: None, stdin: None, threads: Threads::default() }
    }

    /// A registry factory for it: `io` is taken by the one module made.
    pub fn factory(io: EditorIo) -> impl Fn(&okami_engine::Settings) -> Result<Box<dyn Module>, ModuleError> + 'static {
        let io = Mutex::new(Some(io));
        move |_| {
            let io = io.lock().unwrap_or_else(|p| p.into_inner()).take().ok_or("only one editor module per helper")?;
            Ok(Box::new(EditorModule::new(io)) as Box<dyn Module>)
        }
    }
}

impl Module for EditorModule {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        let io = self.io.take().ok_or("configured twice")?;
        let viewport = Viewport::new(SIZE)?;
        let mut engine = cx.engine();
        let (render, readback) = add_render(&mut engine, &viewport, &io.render.settings)?;
        let network = add_network::<SceneCommand>(&mut engine, io.output, io.app)?;
        let encoder = add_encoder(&mut engine, JPEG_QUALITY, network.inbox)?;
        if let Some(input) = io.input {
            self.stdin = Some(add_reader(&mut engine, network.inbox, ReadStdin::from(input))?);
        }

        // Content is configured already: the editor loads through it.
        let mut editor = Editor::new(&engine, viewport, io.clear_color);
        editor.set_path(&io.scene);
        let root = Phased::new(AwaitEditor::new(io.quit), EditorParallel::new(editor, io.render.name.clone()), Repeat::default())
            .named(Phase::Begin, "await work")
            .named(Phase::Parallel, "edit");
        let id = engine.add("editor", Workstream::build(root)?);
        engine.set_icon(id, "edit")?;
        let root = engine.root::<EditorRoot>(id)?;
        let begin = engine.get(root.begin)?;
        let (commands, frames, unsent) = (begin.commands, begin.frames, begin.unsent);
        let parallel = engine.get(root.parallel)?;
        let (edit, send) = (parallel.edit, parallel.send);
        let events = engine.get(edit)?.events;
        let drawn = engine.get(send)?.frames;
        engine.connect_mail(network.commands, commands)?;
        engine.connect_mail(readback, frames)?;
        engine.connect_mail(encoder.unsent, unsent)?;
        engine.connect_mail(events, network.inbox)?;
        engine.connect_mail(drawn, encoder.frames)?;

        crate::ERRORS.connect(network.mail.clone());
        self.mail = Some(network.mail);
        let (network, encoder) = (network.id, encoder.id);
        drop(engine);
        for (label, id) in [("network", network), ("encode", encoder), ("render", render), ("editor", id)] {
            cx.schedule(label, id, Schedule::Thread);
        }
        Ok(())
    }

    fn start(&mut self, cx: &mut Context<'_>) -> Result<(), ModuleError> {
        if let Some(stdin) = self.stdin.take() {
            // Not joined when stopping: a read of stdin can't be cancelled.
            self.threads.start(&mut cx.engine(), "okami-editor", stdin, false);
        }
        Ok(())
    }

    fn update(&mut self, cx: &mut Context<'_>) {
        let engine = cx.engine();
        if let Some(mail) = &self.mail
            && self.published != Some(engine.revision())
        {
            self.published = Some(engine.revision());
            mail.send(NetworkMail::Publish(Arc::new(engine.snapshot())));
        }
    }

    fn stop(&mut self) {
        self.threads.stop();
    }
}

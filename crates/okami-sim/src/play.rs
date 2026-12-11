//! **Play** (the scene editor's ▶): the sim's own blocks, stepped when the
//! editor asks, on a scene the editor gives it, its changes mailed back to
//! the editor instead of to the renderer.
//!
//! ```text
//!  editor ──PLAY: start { scene } · step { delta } · stop──▶ play (its own thread)
//!  play   Begin  AwaitPlay: sleeps until told; start puts the scene's data
//!                in the world and says to start it (START_SCENE, as the
//!                game's first step does), stop despawns it; a step (or
//!                stop) is timed as the game's are ── SIM_CLOCK
//!         Parallel  database load, SimParallel (the game's blocks, behaviours,
//!                animations, ...), database store: this step's RenderDelta
//!         End    PlayPublish ──PLAYED: { delta, time, stopped }──▶ editor
//! ```
//!
//! The project's sim module adds it when it's `paused` with `play` (the
//! editor's helper sets both): the game's blocks are made as for a game,
//! but nothing runs until the editor says `start`. The world is the play's
//! own: the editor's scene is never touched, and stopping throws the
//! played one away. Like the sim, deltas circulate: the editor hands each
//! step an emptied one (or none, at first) to be filled.

use std::sync::Arc;

use okami_block::{In, Inbox, Io, Out, Outbox, Phased, Ports, SHOULD_LOOP, Tag, Waited, Workstream};
use okami_ecs::{DynamicDelta, Ecs, EcsParallel, Entity, Scene, SceneBackend};
use okami_visual::{RenderDelta, okami_asset::Resource};

use crate::{EMPTY_RENDER_DELTA, SIM_CLOCK, SIM_STEP, START_SCENE, SimParallel, SimSettings, SimStep, StepClock};

/// What the editor tells the play.
// A step's delta is moved, not copied: its size doesn't matter.
#[allow(clippy::large_enum_variant)]
#[derive(Clone)]
pub enum PlayMail {
    /// Play this scene from the start: whatever played before is thrown
    /// away.
    Start(PlayScene),
    /// Take one step: its delta to fill (emptied, back from the renderer;
    /// `None`: make one).
    Step(Option<RenderDelta>),
    /// Throw the played scene away: one more step says so (its delta
    /// despawns it), `stopped`.
    Stop,
}

/// A scene to play: its front end (made in code, by the editor) and its
/// entities' data, as its importer read it.
#[derive(Clone)]
pub struct PlayScene {
    pub scene: Resource<Scene>,
    pub data: Arc<DynamicDelta>,
}

/// What a step made, for the editor.
#[derive(Clone)]
pub struct PlayFrame {
    /// What changed in the played world (the renderer's components).
    pub delta: RenderDelta,
    /// The scene's time, in seconds, since it started.
    pub time: f64,
    /// The play stopped: this delta despawns what it played.
    pub stopped: bool,
}

/// The label of the play workstream.
pub const WORKSTREAM: &str = "play";

/// The editor's mail to the play.
pub const PLAY: Tag<PlayMail> = Tag::named("okami_sim::play");
/// The play's steps, to the editor.
pub const PLAYED: Tag<PlayFrame> = Tag::named("okami_sim::played");
/// From [`AwaitPlay`] to [`PlayPublish`]: whether this step is to be sent
/// (it ran: not woken to shut down), and whether it's the stop's.
const PLAY_STEP: Tag<PlayStep> = Tag::named("okami_sim::play_step");

#[derive(Debug, Clone, Copy, Default, PartialEq, okami_block::Describe)]
pub struct PlayStep {
    pub send: bool,
    pub stopped: bool,
}

/// The play workstream's root.
pub type PlayRoot = Phased<AwaitPlay, EcsParallel<SimParallel>, PlayPublish>;

/// The play workstream on `ecs` (a world of its own): see the [module
/// docs](self). `parallel` is the sim's, with the game's blocks; made as
/// the game's sim is ([`crate::blocks::build`]), with its own Begin and End.
pub fn play_workstream(settings: &SimSettings, ecs: &Ecs, parallel: SimParallel) -> Result<Workstream, okami_block::BuildError> {
    crate::blocks::build(ecs, AwaitPlay::new(settings, ecs.clone()), "await play", parallel, PlayPublish::default())
}

/// The play's Begin: sleeps until the editor says something. `start`
/// throws away what played before, puts the scene's data into the world
/// (as content's loads are, a [`SceneBackend`]) and says to start it
/// ([`START_SCENE`]: the sim's [`DefaultScene`](crate::DefaultScene)
/// instantiates it, as the game's default scene) on the next step, the
/// clock from 0 ([`StepClock`], the game's); `stop` despawns it all; a
/// `step` (and the stop) runs a step.
#[derive(Ports)]
pub struct AwaitPlay {
    ecs: Ecs,
    max_dt: f32,
    fixed_dt: Option<f32>,
    #[inbox(provides = PLAY)]
    pub mail: Inbox<PlayMail>,
    #[output(provides = SIM_CLOCK)]
    pub step: Out<SimStep>,
    #[output(provides = START_SCENE)]
    pub start: Out<Option<Resource<Scene>>>,
    #[output(provides = EMPTY_RENDER_DELTA)]
    pub empty_render_delta: Out<Option<RenderDelta>>,
    #[output(provides = PLAY_STEP)]
    pub play: Out<PlayStep>,
    /// The scene played (its data held in the world while it plays).
    #[state]
    playing: Option<Resource<Scene>>,
    /// A scene to start on the next step.
    #[state]
    starting: Option<Resource<Scene>>,
    /// Deltas to fill, the editor's.
    #[state]
    pool: Vec<RenderDelta>,
    #[state]
    clock: StepClock,
}

impl AwaitPlay {
    pub fn new(settings: &SimSettings, ecs: Ecs) -> Self {
        Self {
            ecs,
            max_dt: settings.max_dt,
            fixed_dt: settings.fixed_dt,
            mail: Inbox::default(),
            step: Out::default(),
            start: Out::default(),
            empty_render_delta: Out::default(),
            play: Out::default(),
            playing: None,
            starting: None,
            pool: Vec::new(),
            clock: StepClock::default(),
        }
    }

    /// Everything played away: its entities (the world holds nothing
    /// else) and its scene's data.
    fn clear(&mut self) {
        let mut world = self.ecs.world_mut();
        let all: Vec<Entity> = world.entities().collect();
        for entity in all {
            world.despawn(entity);
        }
        if let Some(scene) = self.playing.take() {
            world.remove_asset::<SceneBackend>(scene.key());
        }
    }
}

impl okami_block::Block for AwaitPlay {
    fn process(&mut self, io: &Io) {
        *io.write(self.play) = PlayStep::default();
        *io.write(self.empty_render_delta) = None;
        *io.write(self.start) = None;
        let (mut steps, mut stopped) = (0usize, false);
        while steps == 0 && !stopped {
            if io.wait(self.mail, None) == Waited::Interrupted {
                return; // shutting down: no step to send
            }
            for mail in io.receive(self.mail) {
                match mail {
                    PlayMail::Start(PlayScene { scene, data }) => {
                        self.clear();
                        self.ecs.world_mut().set_asset(scene.key(), SceneBackend::Loaded(data));
                        self.playing = Some(scene.clone());
                        self.starting = Some(scene);
                        self.clock.restart();
                    }
                    PlayMail::Step(delta) => {
                        self.pool.extend(delta);
                        steps += 1;
                    }
                    PlayMail::Stop => {
                        self.clear();
                        self.starting = None;
                        stopped = true;
                    }
                }
            }
        }
        *io.write(self.empty_render_delta) = self.pool.pop();
        *io.write(self.start) = self.starting.take();
        *io.write(self.step) = self.clock.tick(self.max_dt, self.fixed_dt);
        *io.write(self.play) = PlayStep { send: true, stopped };
    }
}

/// The play's End: mails the step's delta (what changed in the played
/// world) to the editor, with the scene's time, giving database store the
/// editor's emptied delta to fill next. Keeps the workstream looping.
#[derive(Ports, Default)]
pub struct PlayPublish {
    /// This step's changes. Unlinked: database store fills it.
    #[input(take)]
    pub render_changes: In<RenderDelta>,
    #[input(take, requests = EMPTY_RENDER_DELTA)]
    pub empty_render_delta: In<Option<RenderDelta>>,
    #[input(requests = PLAY_STEP)]
    pub play: In<PlayStep>,
    #[input(requests = SIM_STEP)]
    pub step: In<SimStep>,
    #[outbox(requests = PLAYED)]
    pub played: Outbox<PlayFrame>,
    #[output(initial = true, provides = SHOULD_LOOP)]
    pub should_loop: Out<bool>,
}

impl okami_block::Block for PlayPublish {
    fn process(&mut self, io: &Io) {
        let play = *io.read(self.play);
        if !play.send {
            return; // woken to shut down
        }
        let delta = match io.take(self.empty_render_delta) {
            Some(empty) => io.replace(self.render_changes, empty),
            None => io.take(self.render_changes),
        };
        let time = io.read(self.step).time;
        io.send(self.played, PlayFrame { delta, time, stopped: play.stopped });
    }
}

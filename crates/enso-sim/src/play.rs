//! **Play** (the scene editor's ▶): the sim's own blocks, stepped when the
//! editor asks, on a scene the editor gives it, its changes mailed back to
//! the editor instead of to the renderer.
//!
//! ```text
//!  editor ──PLAY: start { scene } · step { delta } · stop──▶ play (its own thread)
//!  play   Begin  AwaitPlay: sleeps until told; start spawns the scene into
//!                the world (under an entity of its own: the instance), stop
//!                despawns it; a step (or stop) is timed ── SIM_CLOCK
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

use std::{sync::Arc, time::Instant};

use enso_block::{In, Inbox, Io, Out, Outbox, Phase, Phased, Ports, SHOULD_LOOP, Tag, Waited, Workstream};
use enso_ecs::{DynamicDelta, Ecs, EcsParallel, Entity, Parent};
use enso_visual::RenderDelta;

use crate::{EMPTY_RENDER_DELTA, SIM_CLOCK, SIM_STEP, SimParallel, SimSettings, SimStep};

/// What the editor tells the play.
// A step's delta is moved, not copied: its size doesn't matter.
#[allow(clippy::large_enum_variant)]
#[derive(Clone)]
pub enum PlayMail {
    /// Play this scene (a scene file's data, as its importer read it),
    /// from the start: whatever played before is thrown away.
    Start(Arc<DynamicDelta>),
    /// Take one step: its delta to fill (emptied, back from the renderer;
    /// `None`: make one).
    Step(Option<RenderDelta>),
    /// Throw the played scene away: one more step says so (its delta
    /// despawns it), `stopped`.
    Stop,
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
pub const PLAY: Tag<PlayMail> = Tag::named("enso_sim::play");
/// The play's steps, to the editor.
pub const PLAYED: Tag<PlayFrame> = Tag::named("enso_sim::played");
/// From [`AwaitPlay`] to [`PlayPublish`]: whether this step is to be sent
/// (it ran: not woken to shut down), and whether it's the stop's.
const PLAY_STEP: Tag<PlayStep> = Tag::named("enso_sim::play_step");

#[derive(Debug, Clone, Copy, Default, PartialEq, enso_block::Describe)]
pub struct PlayStep {
    pub send: bool,
    pub stopped: bool,
}

/// The play workstream's root.
pub type PlayRoot = Phased<AwaitPlay, EcsParallel<SimParallel>, PlayPublish>;

/// The play workstream on `ecs` (a world of its own): see the [module
/// docs](self). `parallel` is the sim's, with the game's blocks and no
/// default scene.
pub fn play_workstream(settings: &SimSettings, ecs: &Ecs, parallel: SimParallel) -> Result<Workstream, enso_block::BuildError> {
    let root = enso_ecs::phased(ecs, AwaitPlay::new(settings, ecs.clone()), parallel, PlayPublish::default())
        .named(Phase::Begin, "await play")
        .named(Phase::Parallel, "simulate");
    Workstream::build(root)
}

/// The play's Begin: sleeps until the editor says something. `start` puts
/// the scene into the world (and starts the clock again), `stop` despawns
/// it; a `step` (and the stop) runs a step, timed as the sim's are (at
/// most `max_dt`, or `fixed_dt`).
#[derive(Ports)]
pub struct AwaitPlay {
    ecs: Ecs,
    max_dt: f32,
    fixed_dt: Option<f32>,
    #[inbox(provides = PLAY)]
    pub mail: Inbox<PlayMail>,
    #[output(provides = SIM_CLOCK)]
    pub step: Out<SimStep>,
    #[output(provides = EMPTY_RENDER_DELTA)]
    pub empty_render_delta: Out<Option<RenderDelta>>,
    #[output(provides = PLAY_STEP)]
    pub play: Out<PlayStep>,
    /// The played scene's instance: its entities are its children.
    #[state]
    root: Option<Entity>,
    /// Deltas to fill, the editor's.
    #[state]
    pool: Vec<RenderDelta>,
    #[state]
    last: Option<Instant>,
    #[state]
    next: SimStep,
}

impl AwaitPlay {
    pub fn new(settings: &SimSettings, ecs: Ecs) -> Self {
        Self {
            ecs,
            max_dt: settings.max_dt,
            fixed_dt: settings.fixed_dt,
            mail: Inbox::default(),
            step: Out::default(),
            empty_render_delta: Out::default(),
            play: Out::default(),
            root: None,
            pool: Vec::new(),
            last: None,
            next: SimStep::default(),
        }
    }

    fn despawn(&mut self) {
        if let Some(root) = self.root.take() {
            self.ecs.world_mut().despawn(root);
        }
    }
}

impl enso_block::Block for AwaitPlay {
    fn process(&mut self, io: &Io) {
        *io.write(self.play) = PlayStep::default();
        *io.write(self.empty_render_delta) = None;
        let (mut steps, mut stopped) = (0usize, false);
        while steps == 0 && !stopped {
            if io.wait(self.mail, None) == Waited::Interrupted {
                return; // shutting down: no step to send
            }
            for mail in io.receive(self.mail) {
                match mail {
                    PlayMail::Start(scene) => {
                        self.despawn();
                        let mut world = self.ecs.world_mut();
                        let root = world.spawn();
                        for entity in scene.spawn_into(&mut world) {
                            if world.get::<Parent>(entity).is_none() {
                                world.insert(entity, Parent::new(root));
                            }
                        }
                        drop(world);
                        self.root = Some(root);
                        // The clock from 0 again.
                        self.last = None;
                        self.next = SimStep::default();
                    }
                    PlayMail::Step(delta) => {
                        self.pool.extend(delta);
                        steps += 1;
                    }
                    PlayMail::Stop => {
                        self.despawn();
                        stopped = true;
                    }
                }
            }
        }
        *io.write(self.empty_render_delta) = self.pool.pop();
        let now = Instant::now();
        let dt = match (self.last, self.fixed_dt) {
            (None, _) => 0.0,
            (Some(_), Some(fixed)) => fixed,
            (Some(last), None) => now.duration_since(last).as_secs_f32().min(self.max_dt),
        };
        self.last = Some(now);
        self.next.dt = dt;
        self.next.time += f64::from(dt);
        *io.write(self.step) = self.next;
        self.next.index += 1;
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

impl enso_block::Block for PlayPublish {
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

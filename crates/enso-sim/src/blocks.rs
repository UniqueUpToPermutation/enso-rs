//! The sim workstream's phases: [`SimBegin`], [`SimWork`], [`Publish`].

use std::time::Instant;

use enso_block::{Block, Child, In, Inbox, Io, Out, Outbox, Phased, Ports, Registrar, SHOULD_LOOP, Waited, Workstream};
use enso_ecs::{Ecs, EcsParallel, Query, SceneBridge, Store};
use enso_visual::{
    MaterialValues, RenderDelta, RenderSceneGlobals,
    runtime::{DRAWN, FRAME_DELTA},
};
use glam::Vec4;

use crate::{EMPTY_RENDER_DELTA, SIM_STEP, SimSettings, SimStep};

/// The sim workstream, with an ECS of its own (see
/// [`workstream_with`]).
pub fn workstream(settings: &SimSettings) -> Result<Workstream, enso_block::BuildError> {
    workstream_with(settings, &Ecs::new())
}

/// The sim workstream on `ecs` (the sim's world, holding the scene):
/// [`SimBegin`] waits for a delta and times the step; in Parallel, database load,
/// [`SimParallel`] ([`SimWork`], the clock, and [`SceneBridge`], the
/// loaded scenes) and database store, which makes this step's
/// [`RenderDelta`]; [`Publish`] mails it to the renderer and keeps the
/// workstream looping.
///
/// The scene's entity (with [`RenderSceneGlobals`] and [`MaterialValues`]) is
/// made if `ecs` has none yet, and given the settings' clear colour.
/// Rebuilding with the same ECS keeps the world, and what the renderer
/// was sent.
pub fn workstream_with(settings: &SimSettings, ecs: &Ecs) -> Result<Workstream, enso_block::BuildError> {
    let [r, g, b] = settings.clear_color;
    let clear_color = Vec4::new(r, g, b, 1.0);
    {
        let mut world = ecs.world_mut();
        let existing = world.storage::<RenderSceneGlobals>().and_then(|s| s.entities().first().copied());
        match existing {
            Some(scene) => {
                if let Some(globals) = world.get_mut::<RenderSceneGlobals>(scene)
                    && globals.clear_color != clear_color
                {
                    globals.clear_color = clear_color;
                }
            }
            None => {
                let scene = world.spawn();
                world.insert(scene, RenderSceneGlobals { clear_color, ..RenderSceneGlobals::default() });
                world.insert(scene, MaterialValues::default());
            }
        }
    }
    Workstream::build(enso_ecs::phased(ecs, SimBegin::new(settings), SimParallel::default(), Publish::new(settings)))
}

/// The sim workstream's root.
pub type SimRoot = Phased<SimBegin, EcsParallel<SimParallel>, Publish>;

/// The Parallel phase's blocks: [`SimWork`] (the clock) and
/// [`SceneBridge`] (keeps the scenes content loads, so instances can be
/// made of them). The game's blocks join them here.
#[derive(Default)]
pub struct SimParallel {
    pub work: Child<SimWork>,
    pub scenes: Child<SceneBridge>,
}

impl Ports for SimParallel {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}
}

impl Block for SimParallel {
    fn register(&mut self, r: &mut Registrar) {
        self.work = r.child("work", SimWork::default());
        self.scenes = r.child("scenes", SceneBridge::default());
    }
}

/// The Begin phase: decides when a step starts and provides what it needs.
///
/// - The **first `deltas` steps** start at once, with no delta
///   (`None` on [`EMPTY_RENDER_DELTA`]): [`Publish`] makes each one.
/// - **After that**, a step starts when an applied delta comes back from
///   the renderer ([`DRAWN`]); this parks the sim's thread until one does
///   (or the engine shuts down). The delta is handed on, by tag, for
///   `Publish` to take and fill.
/// - The step's time ([`SIM_STEP`]) is measured **after** the wait, so
///   it counts from when the step really starts.
///
/// The renderer keeps the newest delta it applied until the next comes,
/// and returns the one it held, so at most `deltas − 1` are ever back
/// here, which keeps the sim at most `deltas − 1` steps ahead.
#[derive(Ports)]
pub struct SimBegin {
    deltas: usize,
    max_dt: f32,
    /// Applied deltas, back from the renderer.
    #[inbox(capacity = self.deltas, provides = DRAWN)]
    pub drawn: Inbox<RenderDelta>,
    /// An emptied render delta for End to hand database store (`None`: none yet).
    #[output(provides = EMPTY_RENDER_DELTA)]
    pub empty_render_delta: Out<Option<RenderDelta>>,
    #[output(provides = SIM_STEP)]
    pub step: Out<SimStep>,
    /// Deltas back from the renderer, waiting to be filled. Kept across
    /// rebuilds, like the timing: a delta lost would never come back.
    #[state]
    pool: Vec<RenderDelta>,
    /// When the previous step began.
    #[state]
    last: Option<Instant>,
    #[state]
    next: SimStep,
}

impl SimBegin {
    pub fn new(settings: &SimSettings) -> Self {
        Self {
            deltas: settings.deltas,
            max_dt: settings.max_dt,
            drawn: Inbox::default(),
            empty_render_delta: Out::default(),
            step: Out::default(),
            pool: Vec::with_capacity(settings.deltas),
            last: None,
            next: SimStep::default(),
        }
    }

    fn collect(&mut self, io: &Io) {
        self.pool.extend(io.receive(self.drawn));
    }
}

impl Block for SimBegin {
    fn process(&mut self, io: &Io) {
        self.collect(io);
        let delta = if self.next.index < self.deltas as u64 {
            None
        } else {
            while self.pool.is_empty() {
                if io.wait(self.drawn, None) == Waited::Interrupted {
                    // Shutting down: no step to take (Publish sends nothing).
                    *io.write(self.empty_render_delta) = None;
                    return;
                }
                self.collect(io);
            }
            self.pool.pop()
        };
        *io.write(self.empty_render_delta) = delta;

        let now = Instant::now();
        let dt = self.last.map_or(0.0, |last| now.duration_since(last).as_secs_f32().min(self.max_dt));
        self.last = Some(now);
        self.next.dt = dt;
        self.next.time += f64::from(dt);
        *io.write(self.step) = self.next;
        self.next.index += 1;
    }
}

/// The clock, in the Parallel phase ([`SimParallel`]): the scene's time
/// ([`RenderSceneGlobals::time`]) is the step's.
#[derive(Ports, Default)]
pub struct SimWork {
    #[input(requests = SIM_STEP)]
    pub step: In<SimStep>,
    #[input]
    pub globals: In<Query<(RenderSceneGlobals,)>>,
    /// The globals, with this step's time. Named like the input it
    /// updates (a field can't be: Rust names must differ).
    #[output(name = "globals")]
    pub set_globals: Out<Store<RenderSceneGlobals>>,
}

impl Block for SimWork {
    fn process(&mut self, io: &Io) {
        let time = io.read(self.step).time;
        let globals = io.read(self.globals);
        let mut set = io.write(self.set_globals);
        for (entity, (globals,)) in globals.view().iter() {
            set.set(entity, RenderSceneGlobals { time, ..globals.clone() });
        }
    }
}

/// The End phase: takes this step's delta (what changed in the scene,
/// made by database store) and mails it to the renderer ([`FRAME_DELTA`]),
/// handing database store an emptied delta from Begin to fill next (or, in the
/// first steps, letting it make one). Asks for another step
/// ([`SHOULD_LOOP`]).
#[derive(Ports)]
pub struct Publish {
    deltas: usize,
    /// This step's changes to the scene (`RenderSet`). Unlinked: database store
    /// fills it.
    #[input(take)]
    pub render_changes: In<RenderDelta>,
    /// An emptied render delta back from the renderer, to give database store.
    #[input(take, requests = EMPTY_RENDER_DELTA)]
    pub empty_render_delta: In<Option<RenderDelta>>,
    /// The render delta, mailed to the renderer.
    #[outbox(requests = FRAME_DELTA)]
    pub render_delta: Outbox<RenderDelta>,
    #[output(initial = true, provides = SHOULD_LOOP)]
    pub should_loop: Out<bool>,
    /// How many deltas this sim has made (at most `deltas`).
    #[state]
    made: usize,
}

impl Publish {
    pub fn new(settings: &SimSettings) -> Self {
        Self {
            deltas: settings.deltas,
            render_changes: In::default(),
            empty_render_delta: In::default(),
            render_delta: Outbox::default(),
            should_loop: Out::default(),
            made: 0,
        }
    }
}

impl Block for Publish {
    fn process(&mut self, io: &Io) {
        let full = match io.take(self.empty_render_delta) {
            // Database store fills the returned one next step: no allocation.
            Some(empty) => io.replace(self.render_changes, empty),
            // The first steps: database store makes the deltas that will circulate.
            None if self.made < self.deltas => {
                self.made += 1;
                io.take(self.render_changes)
            }
            // Begin was interrupted (shutting down): nothing to publish.
            None => return,
        };
        io.send(self.render_delta, full);
    }
}

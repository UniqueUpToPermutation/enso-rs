//! The sim workstream's phases: [`SimBegin`], [`SimWork`], [`Publish`].

use std::time::Instant;

use enso_block::{Block, In, Inbox, Io, Out, Outbox, Phased, Ports, SHOULD_LOOP, Waited, Workstream};
use enso_visual::{
    RenderWorld,
    runtime::{DRAWN, WORLD},
};
use glam::Vec4;

use crate::{SIM_STEP, SIM_WORLD, SimSettings, SimStep};

/// The sim workstream: [`SimBegin`] waits for a world and times the
/// step, [`SimWork`] (empty for now) computes, [`Publish`] mails the world
/// to the renderer and keeps the workstream looping.
pub fn workstream(settings: &SimSettings) -> Result<Workstream, enso_block::BuildError> {
    Workstream::build(Phased::new(SimBegin::new(settings), SimWork, Publish::new(settings)))
}

/// The Begin phase: decides when a step starts and provides what it needs.
///
/// - The **first `worlds` steps** start at once, with no world
///   (`None` on [`SIM_WORLD`]): [`Publish`] makes each one.
/// - **After that**, a step starts when a drawn world comes back from the
///   renderer ([`DRAWN`]); this parks the sim's thread until one does (or
///   the engine shuts down). The world is handed on, by tag, for
///   `Publish` to take and fill.
/// - The step's time ([`SIM_STEP`]) is measured **after** the wait, so
///   it counts from when the step really starts.
///
/// The renderer keeps the newest world (to redraw it) and returns only
/// the ones it replaces, so at most `worlds − 1` are ever back here; any
/// more (the render module's own first world) are dropped, which keeps
/// the sim at most `worlds − 1` steps ahead.
#[derive(Ports)]
pub struct SimBegin {
    worlds: usize,
    max_dt: f32,
    /// Drawn worlds, back from the renderer.
    #[inbox(capacity = self.worlds + 1, provides = DRAWN)]
    pub drawn: Inbox<RenderWorld>,
    /// The world to fill this step, for End to take.
    #[output(provides = SIM_WORLD)]
    pub world: Out<Option<RenderWorld>>,
    #[output(provides = SIM_STEP)]
    pub step: Out<SimStep>,
    /// Worlds back from the renderer, waiting to be filled. Kept across
    /// rebuilds, like the timing: a world lost would never come back.
    #[state]
    pool: Vec<RenderWorld>,
    /// When the previous step began.
    #[state]
    last: Option<Instant>,
    #[state]
    next: SimStep,
}

impl SimBegin {
    pub fn new(settings: &SimSettings) -> Self {
        Self {
            worlds: settings.worlds,
            max_dt: settings.max_dt,
            drawn: Inbox::default(),
            world: Out::default(),
            step: Out::default(),
            pool: Vec::with_capacity(settings.worlds),
            last: None,
            next: SimStep::default(),
        }
    }

    fn collect(&mut self, io: &Io) {
        for world in io.receive(self.drawn) {
            if self.pool.len() < self.worlds - 1 {
                self.pool.push(world);
            }
        }
    }
}

impl Block for SimBegin {
    fn process(&mut self, io: &Io) {
        self.collect(io);
        let world = if self.next.index < self.worlds as u64 {
            None
        } else {
            while self.pool.is_empty() {
                if io.wait(self.drawn, None) == Waited::Interrupted {
                    // Shutting down: no step to take (Publish sends nothing).
                    *io.write(self.world) = None;
                    return;
                }
                self.collect(io);
            }
            self.pool.pop()
        };
        *io.write(self.world) = world;

        let now = Instant::now();
        let dt = self.last.map_or(0.0, |last| now.duration_since(last).as_secs_f32().min(self.max_dt));
        self.last = Some(now);
        self.next.dt = dt;
        self.next.time += f64::from(dt);
        *io.write(self.step) = self.next;
        self.next.index += 1;
    }
}

/// The Work phase: empty until the ECS arrives (design/blocks.md §8). Its
/// own type, so `engine.work::<SimWork>(id)` keeps working when it fills.
#[derive(Ports, Default)]
pub struct SimWork;

impl Block for SimWork {}

/// The End phase: takes this step's world from Begin (or makes one in the
/// first steps), clears it, sets the time and clear colour, and mails it
/// to the renderer ([`WORLD`]). Asks for another step ([`SHOULD_LOOP`]).
#[derive(Ports)]
pub struct Publish {
    worlds: usize,
    clear_color: Vec4,
    #[input(take, requests = SIM_WORLD)]
    pub world: In<Option<RenderWorld>>,
    #[input(requests = SIM_STEP)]
    pub step: In<SimStep>,
    #[outbox(requests = WORLD)]
    pub out: Outbox<RenderWorld>,
    #[output(initial = true, provides = SHOULD_LOOP)]
    pub should_loop: Out<bool>,
    /// How many worlds this sim has made (at most `worlds`).
    #[state]
    made: usize,
}

impl Publish {
    pub fn new(settings: &SimSettings) -> Self {
        let [r, g, b] = settings.clear_color;
        Self {
            worlds: settings.worlds,
            clear_color: Vec4::new(r, g, b, 1.0),
            world: In::default(),
            step: In::default(),
            out: Outbox::default(),
            should_loop: Out::default(),
            made: 0,
        }
    }
}

impl Block for Publish {
    fn process(&mut self, io: &Io) {
        let step = *io.read(self.step);
        let mut world = match io.take(self.world) {
            Some(world) => world,
            // The first steps make the worlds that will circulate.
            None if self.made < self.worlds => {
                self.made += 1;
                RenderWorld::default()
            }
            // Begin was interrupted (shutting down): nothing to publish.
            None => return,
        };
        world.clear();
        world.time = step.time;
        world.clear_color = self.clear_color;
        io.send(self.out, world);
    }
}

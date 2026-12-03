//! The **simulation** (design/blocks.md §8, decision 27): the `sim`
//! workstream, on a thread of its own, steps the world (an ECS) and mails
//! a [`RenderDelta`] (what changed in the scene since its previous one) to
//! the render workstream each step. It runs one step ahead of the
//! renderer: sim step N+1 runs while frame N is drawn.
//!
//! ```text
//!  sim thread                                             render thread
//!  Begin  SimBegin: the first n steps go at once; after
//!         that, park until a delta comes back ◀──── DRAWN ──── Begin: AwaitDeltas
//!         measure dt ── SIM_STEP                                   (joins every delta,
//!         the emptied delta (None: none yet) ── EMPTY_RENDER_DELTA keeps the newest,
//!  Parallel   database load: the queries                                     returns the one before)
//!         SimParallel: SimWork, the clock (the scene's time),      Parallel: database load applies them
//!         and SceneBridge, the scenes content loaded
//!         Database store: the step's writes; what changed in                   ▲
//!         the scene (RenderSet), as a RenderDelta                         │
//!  End    Publish: take it (giving database store the emptied                  │
//!         one to fill next) and mail it ── FRAME_DELTA ───────────────────┘
//! ```
//!
//! - **The scene is the sim's ECS:** components of
//!   [`RenderSet`](enso_visual::RenderSet) on its entities. One entity holds
//!   the scene's globals (time, camera, clear colour, sky); the settings'
//!   clear colour starts there. Database store watches the set and sends only
//!   what changed (the first delta: everything); the renderer mirrors it.
//! - **n deltas circulate** (`deltas`, default 2), so the sim runs at most
//!   n − 1 steps ahead of the renderer. Nothing allocates per step once
//!   they all exist (but values that own memory): applied deltas come back
//!   emptied and are refilled.
//! - **Pacing is the return mail:** vsync slows the renderer, which
//!   returns deltas more slowly, which slows the sim. The sim's rate
//!   follows the display's.
//! - **No renderer** (no `render` module): nothing comes back, so after n
//!   steps the sim parks until the engine shuts down (the build warns that
//!   nothing receives `FRAME_DELTA`).
//! - **Nothing moves yet:** the only Parallel block is the clock, so each
//!   delta after the first carries the time.
//!
//! ```toml
//! [modules.sim]
//! deltas = 2                       # deltas in circulation: the sim runs up to deltas − 1 steps ahead
//! max_dt = 0.1                     # longest step, in seconds (a stall doesn't become one huge step)
//! clear_color = [0.02, 0.02, 0.04] # linear RGB behind everything
//! ```

mod blocks;
mod module;

pub use blocks::{Publish, SimBegin, SimParallel, SimRoot, SimWork, workstream, workstream_with};
pub use module::{SimModule, SimSettings};

use enso_block::Tag;
use enso_visual::RenderDelta;

/// The label of the workstream the `sim` module adds.
pub const WORKSTREAM: &str = "sim";

/// One step of the sim: what [`SimBegin`] provides.
#[derive(Debug, Clone, Copy, Default, PartialEq, enso_block::Describe)]
pub struct SimStep {
    /// 0, 1, 2, ...
    pub index: u64,
    /// Seconds since the previous step began (0 for the first step),
    /// measured after waiting for a delta and clamped to `max_dt`.
    pub dt: f32,
    /// Simulation time: the sum of every step's `dt`, in seconds.
    pub time: f64,
}

/// The tag of the current [`SimStep`], provided by the sim's Begin phase.
/// Request it with `#[input(requests = SIM_STEP)] step: In<SimStep>`.
pub const SIM_STEP: Tag<SimStep> = Tag::named("enso_sim::step");

/// An emptied delta, back from the renderer, from the Begin phase to the
/// End phase, which hands it to database store to fill next (`None`: one of the
/// first steps, before any came back).
pub const EMPTY_RENDER_DELTA: Tag<Option<RenderDelta>> = Tag::named("enso_sim::empty_render_delta");

/// Make the `sim` module available to `config/engine.toml`.
pub fn register(registry: &mut enso_engine::Registry) {
    registry.add("sim", |settings| Ok(Box::new(SimModule::new(settings.parse()?)?)));
}

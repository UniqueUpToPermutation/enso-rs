//! The **simulation** (design/blocks.md §8, decision 27): the `sim`
//! workstream, on a thread of its own, steps the world and mails a
//! [`RenderWorld`] to the render workstream each step. It runs one step
//! ahead of the renderer: sim step N+1 runs while frame N is drawn.
//!
//! ```text
//!  sim thread                                             render thread
//!  Begin  SimBegin: the first n steps go at once; after
//!         that, park until a drawn world comes back ◀── DRAWN ── Begin: AwaitMail
//!         measure dt ── SIM_STEP                                   (keeps the newest
//!         the world to fill (None: make one) ── SIM_WORLD           world, returns
//!  Work   SimWork: empty for now (the ECS goes here)                the one it replaces)
//!  End    Publish: take the world (or make one), clear it,                ▲
//!         set time and clear colour ─────────────── WORLD ────────────────┘
//! ```
//!
//! - **n worlds circulate** (`worlds`, default 2), so the sim runs at most
//!   n − 1 steps ahead of the renderer. Nothing allocates per step once
//!   they all exist: drawn worlds come back cleared and are refilled.
//! - **Pacing is the return mail:** vsync slows the renderer, which
//!   returns worlds more slowly, which slows the sim. The sim's rate
//!   follows the display's.
//! - **No renderer** (no `render` module): nothing comes back, so after n
//!   steps the sim parks until the engine shuts down (the build warns that
//!   nothing receives `WORLD`).
//! - **The frame is empty for now:** Work does nothing until the ECS
//!   arrives; each world carries only the time and clear colour.
//!
//! ```toml
//! [modules.sim]
//! worlds = 2                       # RenderWorlds in circulation: the sim runs up to worlds − 1 steps ahead
//! max_dt = 0.1                     # longest step, in seconds (a stall doesn't become one huge step)
//! clear_color = [0.02, 0.02, 0.04] # linear RGB behind everything
//! ```

mod blocks;
mod module;

pub use blocks::{Publish, SimBegin, SimWork, workstream};
pub use module::{SimModule, SimSettings};

use enso_block::Tag;
use enso_visual::RenderWorld;

/// The label of the workstream the `sim` module adds.
pub const WORKSTREAM: &str = "sim";

/// One step of the sim: what [`SimBegin`] provides.
#[derive(Debug, Clone, Copy, Default, PartialEq, enso_block::Describe)]
pub struct SimStep {
    /// 0, 1, 2, ...
    pub index: u64,
    /// Seconds since the previous step began (0 for the first step),
    /// measured after waiting for a world and clamped to `max_dt`.
    pub dt: f32,
    /// Simulation time: the sum of every step's `dt`, in seconds.
    pub time: f64,
}

/// The tag of the current [`SimStep`], provided by the sim's Begin phase.
/// Request it with `#[input(requests = SIM_STEP)] step: In<SimStep>`.
pub const SIM_STEP: Tag<SimStep> = Tag::named("enso_sim::step");

/// The world to fill this step, from the Begin phase to the End phase
/// (`None`: one of the first steps, before any came back; End makes one).
pub const SIM_WORLD: Tag<Option<RenderWorld>> = Tag::named("enso_sim::world");

/// Make the `sim` module available to `config/engine.toml`.
pub fn register(registry: &mut enso_engine::Registry) {
    registry.add("sim", |settings| Ok(Box::new(SimModule::new(settings.parse()?)?)));
}

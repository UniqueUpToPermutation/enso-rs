//! The `sim` engine module: adds the [`workstream`](crate::workstream) on
//! its own thread.

use enso_engine::{Configure, Module, ModuleError, Schedule};
use serde::Deserialize;

use crate::WORKSTREAM;

/// `[modules.sim]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SimSettings {
    /// How many `RenderDelta`s circulate between sim and renderer:
    /// the sim runs at most `deltas − 1` steps ahead. At least 2, because
    /// the renderer keeps one (the newest it applied) until the next comes;
    /// at most the render inbox's capacity, because a delta it dropped would
    /// lose its changes. `worlds`, its old name, still works.
    #[serde(alias = "worlds")]
    pub deltas: usize,
    /// The longest step, in seconds: a stall (a debugger, a slow frame)
    /// doesn't become one huge step.
    pub max_dt: f32,
    /// Linear RGB, behind everything (the scene's starting clear colour).
    pub clear_color: [f32; 3],
}

impl Default for SimSettings {
    fn default() -> Self {
        Self { deltas: 2, max_dt: 0.1, clear_color: [0.0; 3] }
    }
}

impl SimSettings {
    /// Settings that make sense, or why not.
    pub fn check(&self) -> Result<(), String> {
        if self.deltas < 2 {
            return Err(format!(
                "deltas must be at least 2 (the renderer keeps one until the next comes), not {}",
                self.deltas
            ));
        }
        let most = enso_visual::runtime::DELTA_CAPACITY;
        if self.deltas > most {
            return Err(format!("deltas must be at most {most} (the render inbox holds no more), not {}", self.deltas));
        }
        if !(self.max_dt.is_finite() && self.max_dt > 0.0) {
            return Err(format!("max_dt must be a positive number of seconds, not {}", self.max_dt));
        }
        Ok(())
    }
}

/// The `sim` module: see the [crate docs](crate).
pub struct SimModule {
    settings: SimSettings,
}

impl SimModule {
    pub fn new(settings: SimSettings) -> Result<Self, ModuleError> {
        settings.check()?;
        Ok(Self { settings })
    }
}

impl Module for SimModule {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        let id = cx.add_workstream(WORKSTREAM, crate::workstream(&self.settings)?, Schedule::Thread)?;
        cx.engine().set_icon(id, "globe")?;
        Ok(())
    }
}

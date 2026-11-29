//! `pulse`: an example of a project's own module.
//!
//! It adds one workstream, stepped on its own thread `rate` times a
//! second: a slow sine oscillator (`phase`) feeding a block that mails its
//! level out (`level`), where other modules' workstreams can listen. Copy
//! it to start a module of your own.
//!
//! ```toml
//! [modules.pulse]
//! rate = 60   # steps per second
//! hz = 0.5    # oscillator frequency
//! ```

use enso_block::{Block, Child, In, Io, LinkError, Linker, Out, Outbox, Ports, Workstream};
use enso_engine::{Configure, Module, ModuleError, Registry, Schedule, Tick};
use serde::Deserialize;

/// Make `pulse` available to `config/engine.toml`.
pub fn register(registry: &mut Registry) {
    registry.add("pulse", |settings| Ok(Box::new(PulseModule { settings: settings.parse()? })));
}

/// `[modules.pulse]`. `default`: missing fields keep their defaults;
/// `deny_unknown_fields`: typos are errors, not silently ignored.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PulseSettings {
    pub rate: f64,
    pub hz: f32,
}

impl Default for PulseSettings {
    fn default() -> Self {
        Self { rate: 60.0, hz: 0.5 }
    }
}

pub struct PulseModule {
    pub settings: PulseSettings,
}

impl Module for PulseModule {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        let mut workstream = Workstream::build(Pulse::default())?;
        // `hz` is an unconnected input (a knob): set it from the settings.
        let root = workstream.root::<Pulse>().ok_or("pulse: unexpected root")?;
        let hz = workstream.get(root.phase).ok_or("pulse: no phase block")?.hz;
        workstream.set(hz, self.settings.hz)?;
        cx.add_workstream(cx.name(), workstream, Schedule::Thread { rate: self.settings.rate })?;
        Ok(())
    }
}

/// The workstream's root: links its two children.
#[derive(Ports, Default)]
pub struct Pulse {
    #[child]
    pub phase: Child<Phase>,
    #[child]
    pub level: Child<Level>,
}

impl Block for Pulse {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.phase].out, l[self.level].input)
    }
}

/// A sine oscillator, advanced by each step's period.
#[derive(Ports, Default)]
pub struct Phase {
    #[input(default = 0.5)]
    pub hz: In<f32>,
    #[output]
    pub out: Out<f32>,
    /// Survives rebuilds, so the pulse doesn't jump.
    #[state]
    phase: f32,
}

impl Block for Phase {
    fn process(&mut self, io: &Io) {
        let dt = io.context::<Tick>().map_or(0.0, |tick| tick.period.as_secs_f32());
        self.phase = (self.phase + *io.read(self.hz) * dt).fract();
        *io.write(self.out) = (self.phase * std::f32::consts::TAU).sin();
    }
}

/// Mails out how strong the pulse is (0 to 1), every step.
#[derive(Ports, Default)]
pub struct Level {
    #[input]
    pub input: In<f32>,
    #[outbox]
    pub level: Outbox<f32>,
}

impl Block for Level {
    fn process(&mut self, io: &Io) {
        let value = io.read(self.input).abs();
        io.send(self.level, value);
    }
}

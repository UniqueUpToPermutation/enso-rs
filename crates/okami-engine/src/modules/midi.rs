//! The `midi` module: every MIDI input, as the `midi` workstream on a
//! thread of its own (okami-io's [`MidiDevices`]). Its events go to
//! whatever provides [`MIDI_IN`] (the `audio` module's synth), straight
//! from each input's callback; the workstream itself only opens inputs
//! and hot-plugs them.
//!
//! ```toml
//! [modules.midi]
//! only = ""   # only MIDI inputs whose names contain this ("": all)
//! ```
//!
//! [`MIDI_IN`]: okami_io::devices::MIDI_IN

use okami_block::Workstream;
use okami_io::devices::MidiDevices;
use serde::Deserialize;

use crate::{Configure, Module, ModuleError, Schedule};

/// `[modules.midi]`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct MidiSettings {
    pub only: String,
}

pub struct MidiModule {
    settings: MidiSettings,
}

impl MidiModule {
    pub fn new(settings: MidiSettings) -> Self {
        Self { settings }
    }
}

impl Module for MidiModule {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        let devices = MidiDevices::new(cx.clock()).only(&self.settings.only);
        let id = cx.add_workstream(cx.name(), Workstream::build(devices)?, Schedule::Thread)?;
        cx.engine().set_icon(id, "piano")?;
        Ok(())
    }
}

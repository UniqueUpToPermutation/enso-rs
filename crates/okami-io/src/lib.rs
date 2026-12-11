//! okami's connection to the outside world.
//!
//! * [`midi`]: MIDI inputs (timestamped, hot-pluggable) and outputs.
//! * [`devices`]: the MIDI inputs as a block, [`MidiDevices`](devices::MidiDevices),
//!   the root of a `midi` workstream, feeding whatever provides
//!   [`MIDI_IN`](devices::MIDI_IN) (the audio engine).
//!
//! Asset loading (images, samples) is planned here too; see
//! `docs/agents/architecture.md`.

pub mod devices;
pub mod midi;

pub use okami_core;

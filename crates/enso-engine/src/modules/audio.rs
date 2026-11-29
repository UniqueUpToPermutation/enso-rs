//! The `audio` module: a [`BlockAudioEngine`] in the shared block engine,
//! playing on a sound card, fed by every MIDI input.
//!
//! ```toml
//! [modules.audio]
//! device = "default"   # an output whose name contains this; "default"; or "none" (silent)
//! midi = ""            # only MIDI inputs whose names contain this ("": all)
//! patch = "synth"      # "synth": MIDI → test synth → gain → speakers; "empty": nothing
//! gain_db = -6.0      # output level of the "synth" patch, in dB
//! ```
//!
//! Its workstream (labelled with the module's name) is stepped by the
//! sound card's callback, not by a runtime thread: real-time audio runs
//! on the device's own thread.

use std::time::{Duration, Instant};

use enso_audio::{
    AudioConfig, AudioEngine, AudioStream, AudioWorld, BlockAudioEngine, MidiSender, NodeDesc, NodeId, OutputDevice,
};
use enso_io::midi::{MidiInputs, MidiSink};
use serde::Deserialize;

use crate::{Configure, Context, Module, ModuleError};

/// `[modules.audio]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AudioSettings {
    pub device: String,
    pub midi: String,
    pub patch: Patch,
    pub gain_db: f32,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self { device: "default".into(), midi: String::new(), patch: Patch::Synth, gain_db: -6.0 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Patch {
    /// MIDI in (any input) → test synth → gain → speakers.
    Synth,
    /// No nodes: for projects that build their own.
    Empty,
}

/// MIDI inputs → the audio engine. (A named type because every input
/// gets a clone of the sink, and boxed closures can't be cloned.)
#[derive(Clone)]
struct ToAudio(MidiSender);

impl MidiSink for ToAudio {
    fn send(&mut self, event: enso_core::MidiEvent) {
        self.0.send(event);
    }
}

pub struct AudioModule {
    settings: AudioSettings,
    audio: Option<BlockAudioEngine>,
    device: Option<OutputDevice>,
    stream: Option<AudioStream>,
    midi: Option<MidiInputs<ToAudio>>,
    world: AudioWorld,
    last_refresh: Option<Instant>,
}

impl AudioModule {
    pub fn new(settings: AudioSettings) -> Self {
        Self {
            settings,
            audio: None,
            device: None,
            stream: None,
            midi: None,
            world: AudioWorld::new(),
            last_refresh: None,
        }
    }

    /// The audio engine, once configured: create nodes and submit worlds
    /// through the [`AudioEngine`] trait.
    pub fn audio(&mut self) -> Option<&mut BlockAudioEngine> {
        self.audio.as_mut()
    }
}

impl Module for AudioModule {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        let device = match self.settings.device.as_str() {
            "none" => None,
            "default" | "" => Some(OutputDevice::open_default()),
            pattern => Some(OutputDevice::open(pattern)),
        };
        // No device is not fatal: the engine still builds (and shows up when
        // inspecting), silently.
        let device = match device.transpose() {
            Ok(device) => device,
            Err(err) => {
                log::error!("audio: no output device ({err}); running silently");
                None
            }
        };
        let config = device.as_ref().map_or(AudioConfig::new(48_000), OutputDevice::audio_config);
        let mut audio = BlockAudioEngine::in_engine(config, cx.shared_engine(), cx.name());

        if self.settings.patch == Patch::Synth {
            let midi = audio.create_node(&NodeDesc::MidiIn { port: None, channel: None })?;
            let synth = audio.create_node(&NodeDesc::TestSynth)?;
            let gain = audio.create_node(&NodeDesc::Gain)?;
            self.world.connect(midi, synth);
            self.world.connect(synth, gain);
            self.world.connect(gain, NodeId::SPEAKERS);
            let level = audio.param::<f32>(gain, "db")?;
            self.world.set_param(gain, level, self.settings.gain_db);
            audio.submit(&self.world)?;
        }
        self.audio = Some(audio);
        self.device = device;
        Ok(())
    }

    fn start(&mut self, cx: &mut Context<'_>) -> Result<(), ModuleError> {
        let audio = self.audio.as_mut().ok_or("not configured")?;
        if let Some(device) = self.device.take() {
            let stream = audio.start(device, cx.clock())?;
            log::info!("audio: playing on {} at {} Hz", stream.name(), stream.sample_rate());
            self.stream = Some(stream);
        }
        let mut midi = MidiInputs::new(cx.clock(), ToAudio(audio.midi_sender()));
        if !self.settings.midi.is_empty() {
            midi = midi.only(&self.settings.midi);
        }
        self.midi = Some(midi);
        Ok(())
    }

    fn update(&mut self, _cx: &mut Context<'_>) {
        // Hot-plug MIDI every half second (listing ports takes a moment).
        if self.last_refresh.is_none_or(|t| t.elapsed() > Duration::from_millis(500)) {
            self.last_refresh = Some(Instant::now());
            if let Some(midi) = &mut self.midi {
                midi.refresh();
            }
        }
        if let Some(audio) = &mut self.audio {
            // Re-submit: applies anything still pending (e.g. Busy earlier).
            let _ = audio.submit(&self.world);
        }
    }

    fn stop(&mut self) {
        self.midi = None;
        self.stream = None; // sound stops here
    }
}

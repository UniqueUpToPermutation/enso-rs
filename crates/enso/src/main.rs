//! The enso app: a patch editor for the audio engine, playable from MIDI.
//!
//! Run with:   cargo run -p enso
//!             cargo run -p enso -- "audio output name"
//!
//! With the VS Code extension (`tools/enso-vscode`) running, the app
//! connects to it and shows its block graph there. `ENSO_VSCODE=host:port`
//! changes where it looks (default `127.0.0.1:7878`); `ENSO_VSCODE=off`
//! turns it off.
//!
//! Right-click the background to add nodes, right-click a node to remove
//! it, drag between pins to wire (orange squares = MIDI, blue circles =
//! audio). Wiring changes are applied while it plays (nodes keep their
//! state); knob changes are sent straight to the nodes.
//!
//! One block engine holds everything but the window: `audio` (stepped by
//! the sound card), `midi` (every input, on a thread of its own, linked to
//! the synth by tag) and, with VS Code, `vscode-writer` and `vscode-reader`. The UI
//! thread only edits the patch and reads what they mail it.

use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use eframe::egui;
use enso_audio::{AudioConfig, AudioEngine, AudioStream, BlockAudioEngine, OutputDevice, Stats};
use enso_block::{Delivery, Engine, MailReceiver, Workstream, WorkstreamThread};
use enso_core::Clock;
use enso_io::devices::{MidiDevices, MidiInput};
use enso_ui::{MidiPort, PatchEditor};
use enso_vscode::{ClientOptions, Inspection, Status};

fn main() -> eframe::Result {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn,enso=info,enso_io=info"))
        .init();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("enso").with_inner_size([1400.0, 700.0]),
        ..Default::default()
    };
    eframe::run_native("enso", options, Box::new(|_cc| Ok(Box::new(Enso::new()))))
}

struct Enso {
    clock: Clock,
    audio: BlockAudioEngine,
    /// `None` if no audio device could be opened (the editor still works:
    /// the engine is then rendered silently from the UI).
    stream: Option<AudioStream>,
    audio_error: Option<String>,
    /// Scratch for rendering without a device.
    silent: Vec<f32>,
    /// The `midi` workstream's thread (stopped when the app is dropped).
    _midi: Option<WorkstreamThread>,
    /// The open MIDI inputs, as the `midi` workstream mails them.
    midi_inputs: Option<MailReceiver<Vec<MidiInput>>>,
    inputs: Vec<MidiInput>,
    editor: PatchEditor,
    last_poll: Instant,
    stats: Stats,
    /// The VS Code extension, if enabled: its own two workstreams.
    remote: Option<Inspection>,
    /// The engine revision last published to it.
    published: Option<u64>,
}

impl Enso {
    fn new() -> Self {
        let clock = Clock::new();
        let device = match std::env::args().nth(1) {
            Some(pattern) => OutputDevice::open(&pattern),
            None => OutputDevice::open_default(),
        };
        let config = device.as_ref().map_or(AudioConfig::new(48_000), |d| d.audio_config());

        let engine = Arc::new(Mutex::new(Engine::new()));
        let mut audio = BlockAudioEngine::in_engine(config, engine.clone(), "audio");
        let mut editor = PatchEditor::with_starter_patch();
        editor.sync(&mut audio);

        let started = device.map_err(Into::into).and_then(|device| audio.start(device, clock));
        let (stream, audio_error) = match started {
            Ok(stream) => (Some(stream), None),
            Err(err) => {
                log::error!("no audio: {err}");
                (None, Some(err.to_string()))
            }
        };

        let mut guard = engine.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let (midi, midi_inputs) = match start_midi(&mut guard, clock) {
            Ok((thread, inputs)) => (Some(thread), Some(inputs)),
            Err(err) => {
                log::error!("no MIDI: {err}");
                (None, None)
            }
        };
        let remote = enso_vscode::address_from_env().and_then(|address| {
            match Inspection::add(&mut guard, address, ClientOptions::default()) {
                Ok(mut remote) => {
                    remote.run(&mut guard);
                    Some(remote)
                }
                Err(err) => {
                    log::error!("no connection to VS Code: {err}");
                    None
                }
            }
        });
        drop(guard);

        Self {
            clock,
            audio,
            stream,
            audio_error,
            silent: vec![0.0; 2 * config.max_block],
            _midi: midi,
            midi_inputs,
            inputs: Vec::new(),
            editor,
            last_poll: Instant::now(),
            stats: Stats::default(),
            remote,
            published: None,
        }
    }

    /// Send the block graph to VS Code when it changed. Checking is a
    /// number comparison; the snapshot is only built on a change.
    fn publish(&mut self) {
        let Some(remote) = &self.remote else { return };
        let revision = self.audio.revision();
        if self.published != Some(revision) {
            remote.publish(self.audio.snapshot());
            self.published = Some(revision);
        }
    }

    /// What the `midi` workstream said, and a few times a second the audio
    /// stats.
    fn poll(&mut self) {
        if let Some(inputs) = self.midi_inputs.as_ref().and_then(|r| r.drain().last()) {
            self.inputs = inputs;
        }
        if self.last_poll.elapsed() < Duration::from_millis(500) {
            return;
        }
        self.last_poll = Instant::now();
        if self.stream.is_some() {
            self.stats = self.audio.stats();
        }
    }

    fn status_bar(&self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.strong("enso");
            ui.separator();
            match (&self.stream, &self.audio_error) {
                (Some(stream), _) => {
                    let ms = 1000.0 * self.stats.frames as f32 / stream.sample_rate() as f32;
                    ui.label(format!(
                        "🔊 {} · {} Hz · {} frames ({ms:.1} ms)",
                        stream.name(),
                        stream.sample_rate(),
                        self.stats.frames
                    ));
                    ui.separator();
                    ui.label(format!(
                        "load {:.1}% (peak {:.1}%)",
                        self.stats.load * 100.0,
                        self.stats.peak_load * 100.0
                    ));
                }
                (None, Some(err)) => {
                    ui.colored_label(ui.visuals().error_fg_color, format!("no audio: {err}"));
                }
                (None, None) => {}
            }
            ui.separator();
            let names: Vec<_> = self.inputs.iter().map(|i| i.name.as_str()).collect();
            if names.is_empty() {
                ui.label("🎹 no MIDI inputs");
            } else {
                ui.label(format!("🎹 {}", names.join(", ")));
            }
            if self.stats.disabled_blocks > 0 {
                ui.separator();
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    format!("{} node(s) crashed and were switched off", self.stats.disabled_blocks),
                );
            }
            if let Some(remote) = &self.remote {
                ui.separator();
                match remote.status() {
                    Status::Connected => ui.label("VS Code: connected"),
                    Status::Connecting(_) => ui.weak("VS Code: not connected"),
                }
                .on_hover_text(format!("Inspection host at {} (set ENSO_VSCODE to change)", remote.address()));
            }
            if let Some(err) = self.editor.error() {
                ui.separator();
                ui.colored_label(ui.visuals().error_fg_color, err);
            }
        });
    }
}

impl eframe::App for Enso {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll();

        egui::Panel::top("status").show(ui, |ui| self.status_bar(ui));
        egui::Panel::bottom("help").show(ui, |ui| {
            ui.weak(
                "Right-click the background to add a node · right-click a node to remove it · \
                 drag between pins to wire (■ MIDI, ● audio) · scroll to zoom, drag the background to pan",
            );
        });

        let ports: Vec<MidiPort> = self.inputs.iter().map(|i| MidiPort { id: i.port, name: i.name.clone() }).collect();
        egui::CentralPanel::default().show(ui, |ui| self.editor.show(ui, &ports));
        self.editor.sync(&mut self.audio);
        self.publish();

        // Without a device, render here (into nothing) so changes still apply.
        if self.stream.is_none() {
            self.audio.render(&mut self.silent, 2, self.clock.now());
        }

        // Keep the stats moving even when the mouse is still.
        ui.ctx().request_repaint_after(Duration::from_millis(500));
    }
}

/// The `midi` workstream (every input, linked to the synth by tag), on a
/// thread of its own, and where it mails the open inputs.
fn start_midi(engine: &mut Engine, clock: Clock) -> Result<(WorkstreamThread, MailReceiver<Vec<MidiInput>>), String> {
    let id = engine.add("midi", Workstream::build(MidiDevices::new(clock)).map_err(|e| e.to_string())?);
    engine.set_icon(id, "piano").map_err(|e| e.to_string())?;
    engine.check_tags().map_err(|e| e.to_string())?;
    let outbox = engine.root::<MidiDevices>(id).map_err(|e| e.to_string())?.inputs;
    // The UI shows the newest list.
    let inputs = engine.listen(outbox, Delivery::Latest).map_err(|e| e.to_string())?;
    let workstream = engine.take(id).ok_or("the engine doesn't hold it")?;
    let thread = WorkstreamThread::spawn("midi", "enso:midi", workstream).map_err(|e| e.to_string())?;
    Ok((thread, inputs))
}

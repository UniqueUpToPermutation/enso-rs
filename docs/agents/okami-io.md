# okami-core and okami-io

## okami-core: shared plain types

No dependencies, by design: everything depends on it, so it must stay tiny.

- `time.rs`: `Clock` (an `Instant` epoch, `Copy`) and `Timestamp` (u64
  nanoseconds since the epoch). **Create one `Clock` at startup and share
  copies**; the MIDI thread, the audio thread (later) and the simulation
  only agree on time if they share an epoch. `Timestamp` is an integer, not
  an `Instant`, so tests can build "the event at 1.5 s" and values can be
  sent and compared exactly.
- `midi.rs`: `MidiMessage` (channel messages only), `parse(&[u8])` /
  `encode()`. `encode` returns `EncodedMessage` (a `[u8; 3]` plus a length)
  and never allocates, so it's safe on the audio thread. `MidiEvent { time,
  port, message }`, `Channel` (0..=15 stored, 1..=16 displayed), `PortId`,
  `NoteName` (60 = C4), `key_frequency`.
  - A note-on with velocity 0 parses as `NoteOff { velocity: 64 }` (MIDI spec).
  - System messages (SysEx, clock, active sensing) parse to `None`.
- `input.rs`: keyboard, mouse and window events (`InputEvent` = `Pointer`
  | `Key` | `Text` | `Window`), each with its arrival `Timestamp`. Made by
  okami-ui's `winit` module; **never winit's types** (owner). `Key` is a
  position named after `KeyboardEvent.code` (`KeyA` is the key labelled A
  on a US keyboard, Q on a French one); typed characters are
  `TextEvent`s. Pixels are physical; divide by `ScaleFactor` for logical.
  All but `TextEvent` are `Copy`.
- `describe.rs`: `Describe` (a type's fields and variants, as plain data,
  for the graph view) and its impls for std types and every okami-core
  message type; see [okami-block.md](okami-block.md) for the derive.

## okami-io: devices

`devices.rs`: **`MidiDevices`**, the MIDI inputs as a block, the root of
a `midi` workstream (okami-engine's `midi` module; the
`play` example). Owner, 2026-12-05: MIDI "in its own workstream", device
handling there and each input's callback posting straight to audio.

- Its `events` outbox requests `MIDI_IN` (`Tag<MidiEvent>`); the audio
  engine's `MidiSource` inbox provides it, so the engine links them
  across workstreams. Each input's sink is an `okami_block::Forwarder` of
  that outbox (`impl MidiSink for Forwarder<MidiEvent>`): the callback
  posts straight into audio's inbox, no hop through the `midi` thread,
  and the link shows in the graph.
- Each step: `MidiInputs::refresh` (made on the first step, since the
  forwarder comes from `Io`), mail the open inputs (`Vec<MidiInput>`,
  `port` + `name`) to the `inputs` outbox if they changed (and on step
  0), then `Io::sleep(REFRESH)` (0.5 s; `refresh_every`). Interrupted →
  stops asking for steps. `only(pattern)` filters.
- Why not in the audio workstream: listing and opening ports allocates,
  locks and can take milliseconds; audio steps on the sound card's
  callback.

`midi.rs`, on midir 0.10 (WinMM on Windows):

- `MidiSink`: where events go, called **on midir's thread**. Implemented for
  `mpsc::Sender<MidiEvent>` (to the sim), `rtrb::Producer<MidiEvent>`
  (to the audio thread; drops events when full), `(A, B)` (fan-out) and
  `FnSink(closure)`. There's no blanket impl for closures because it would
  conflict with the impl for `Producer` (coherence).
- `MidiIn::open(pattern, port_id, clock, sink)`: one input, by
  case-insensitive substring. It's closed on drop.
- `MidiInputs<S: MidiSink + Clone>`: all inputs (or `.only(pattern)`),
  with hot-plug support. Call `refresh()` about once a second: it opens new
  devices, drops vanished ones, and keeps each device name's `PortId`
  stable across replugging. Failures are logged once, then retried quietly.
  `rtrb::Producer` isn't `Clone` (single producer). For the engine use
  `MidiDevices` (above), which drives one of these. Outside it, the audio
  engine takes MIDI through an `okami_block::MailSender<MidiEvent>` into
  the patch's `MidiSource` inbox; wrap it in a small `Clone` sink or an
  `FnSink` closure. (A plain
  `Arc<ArrayQueue<MidiEvent>>` also implements `MidiSink`.)
- `MidiOut::open(pattern)` / `send(MidiMessage)`: hardware synths, or a
  virtual port (loopMIDI) into a DAW.
- `input_names()` / `output_names()`.

### Facts worth knowing

- **Events are stamped on arrival** (`clock.now()` first thing in the
  callback). midir's own timestamp counts from an arbitrary per-port
  origin, so it can't be compared with our clock.
- **Windows: an input can be open in only one program at a time** (classic
  WinMM). If a DAW holds the keyboard, `MidiInputs` logs a warning and keeps
  retrying. The newer Windows MIDI Services lifts this; midir doesn't use it
  yet.
- `midir::Ignore::All` is set, so SysEx, clock and active sensing never
  reach the callback.
- Tests that touch the real MIDI system (`listing_ports_works_without_devices`)
  must pass with no devices attached.
- **macOS: CoreMIDI's server starts on demand.** `MIDIServer`
  (`/System/Library/Frameworks/CoreMIDI.framework/MIDIServer`) runs only
  while some program uses MIDI: the first client a process makes starts
  it (about 0.6 s; over 4.5 s with every core busy, measured 2026-12-11),
  and it quits within ~10 s of the last client going. Under heavy load
  that first request can fail, and midir reports only `InitError` (it
  drops CoreMIDI's `OSStatus`). So the first `MidiInputs::refresh` may
  take seconds or fail (it logs and tries again next time; the `midi`
  workstream, not the audio thread, waits), and the test first asks the
  service a few times (`midi_service_answers`) and skips, saying so, if it
  never answers. Each midir `MidiInput`/`MidiOutput` is a CoreMIDI client;
  making and dropping thousands is fine (no failures in 7000).

## Examples

- `cargo run -p okami-io --example midi_monitor`: prints every message
  with its timestamp and the delay between arrival and printing.
- (Until 2026-12-03 okami-visual's `notes` example played from MIDI
  inputs, the way described below. It moved to okami-examples as an
  engine project, which doesn't listen to MIDI yet: MIDI should reach
  the engine as a module.)

### Mapping event time to simulation time (as in `notes`)

The simulation has its own clock (`time` in `simulate`). The example fixes
`offset = clock.now() - sim_time` at the first tick, converts each event
to `event.time - offset`, and holds events that are later than the current
tick ("early"): the fixed-timestep loop may run slightly ahead of the wall
clock. Strikes keep their exact time, so ages and animations aren't
quantised to ticks. Expect this to move into `okami-engine` later.

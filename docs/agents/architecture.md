# Architecture

## Planned crates

```
enso/
├── crates/
│   ├── enso-core/    shared plain types: Clock/Timestamp, MIDI messages  ← exists (no deps)
│   ├── enso-io/      MIDI in/out (midir) ← exists; asset loading, file watching planned
│   ├── enso-audio/   AudioEngine trait over a block workstream, cpal output  ← exists
│   ├── enso-plugin/  (planned) VST3 hosting behind a safe API; plugins become audio nodes
│   ├── enso-visual/  wgpu renderer                                  ← exists
│   ├── enso-engine/  modules (audio, ...), projects, runtime threads; hosts the block Engine  ← exists
│   │                 (the ECS, our own per design/blocks.md §8, comes later)
│   ├── enso-ui/      egui panels: PatchEditor (egui-snarl), GraphView  ← exists
│   ├── enso-protocol/ inspection wire types (serde only, builds for wasm)  ← exists
│   ├── enso-vscode/  client: sends Engine snapshots to the VS Code extension over TCP  ← exists
│   ├── enso-webview/ GraphView as a WebAssembly app for the extension's webview  ← exists
│   └── enso/         binary: eframe app, owns the window + main loop, wires everything  ← exists
├── tools/enso-vscode/ VS Code extension (plain JS): projects, inspection (hosts enso-webview)
└── third_party/      vendored crates ported to our egui version
```

Dependencies only point downward: `enso` → `enso-engine`/`enso-ui` →
`enso-audio`/`enso-visual`/`enso-io` → `enso-core`. Lower crates never know
about the ECS.

## Engine and projects

Projects (Cargo workspaces with `config/`, `content/`, `crates/`) run on
`enso-engine`: modules named in `config/engine.toml` configure one shared
block `Engine`; each scheduled workstream gets a thread. See
[design/engine.md](../design/engine.md).

## Threads and data flow

```
MIDI callback thread ──(mpsc channel)──────▶ ECS / simulation (one step per frame, overlapping the render)
        │                                          │                  │
        │ (lock-free ring buffer, lowest latency)  │ commands (rtrb)  │ RenderWorld per tick
        ▼                                          ▼                  ▼
   audio thread (cpal callback)  ◀───────────  enso-audio        render thread (paced by vsync)
   never allocates/locks/blocks   analysis ──▶ (meters, FFT)     Renderer::render(world, world, 1.0)
```

- Notes go straight from MIDI to audio for latency, and are copied to the
  ECS for visuals and logic.
- One `enso_core::Clock` is created at startup and shared by every thread;
  events are stamped on arrival (see [enso-io.md](enso-io.md)).
- Events carry high-resolution timestamps. Don't quantise; the player
  doesn't play to a fixed grid. Rhythm, if needed, is *derived* from what
  they play.
- **Sim and render are pipelined** (decision 27 in
  [blocks.md](../design/blocks.md)): the sim mails each step's
  `RenderWorld` to the render workstream and starts the next step while
  that frame renders; the renderer mails the world back when done (two
  worlds circulate, so the sim is at most a frame ahead). No
  interpolation. Interpolating between two fixed ticks (`prev`, `curr`,
  `alpha`) is the opt-in for a sim too heavy to keep up with the display.

## Asset loading (planned, enso-io)

`enso-io` decodes files into CPU-side data types defined in `enso-core`
(`ImageData`, `SampleData`, `ShaderSource`). The consuming crate uploads them
(`enso-visual` → GPU texture, `enso-audio` → in-memory sample), so `enso-io`
never depends on wgpu or cpal. Loading happens off the main thread. Hot
reload is via `notify`. Feature flags gate formats (`image` with
`default-features = false`).

## Windowing

In an engine, the `winit` module (enso-ui) owns the window and offers it
as an `enso_engine::window::NativeWindowProvider` service; the `render`
module (enso-visual) creates the `wgpu::Surface` from its raw handles and
renders on the `render` workstream's thread. Neither crate depends on the
other. The standalone `enso` app and the examples still own winit and
the surface themselves. Expected later: an output window (projector) plus
a control window (egui), sharing one GPU.

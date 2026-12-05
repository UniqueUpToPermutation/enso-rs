# enso-ui and the enso app

## enso-ui

A node-graph editor (egui-snarl, vendored; see `third_party/README.md`)
for the audio patch, written against the `enso_audio::AudioEngine` trait
only (no blocks: only the `winit` feature uses `enso-block`).

- `patch_editor.rs`: `PatchNode { desc: Option<NodeDesc> (None = an
  "Output" node = `NodeId::SPEAKERS`), id: Option<NodeId>, applied, knobs:
  Vec<(ParamInfo, f32)> }`. Pins, titles and knob ranges come from
  `NodeDesc`.
  - `show(ui, ports)` draws the graph through a `Viewer` (typed pins; only
    same-signal wires connect; add/remove menus; knob sliders and MIDI
    pickers that edit the node's `desc` in place).
  - `sync(&mut impl AudioEngine)`: creates engine nodes for new graph
    nodes, `update_node` when a desc changed (MIDI port/channel), destroys
    engine nodes whose graph node is gone (`created` list), then refills an
    `AudioWorld` (every wire by pin index, every knob value) and submits
    it. The engine diffs: unchanged frames cost a comparison. Errors (a
    cycle) show via `error()`; `Busy` is ignored (transient).
- Rewiring doesn't cut sounding notes or delay tails (nodes keep their
  state). Tests (`patch_editor::tests`) render offline through
  `BlockAudioEngine::render` and check exactly that, plus cycles and knobs.

Adding a node kind: see [enso-audio.md](enso-audio.md#adding-a-node-kind),
then add it to `MENU`.

The patch editor is behind the default feature **`patch-editor`** (it pulls
in enso-audio). Without it, enso-ui is egui + egui-snarl + enso-protocol
and builds for WebAssembly.

- `winit.rs` (feature **`winit`**, default; `enso_ui::register` adds
  the kind): the engine module that opens the window. `configure` makes
  the `EventLoop` (winit panics off the main thread: caught, the module
  fails) and adds the `ui` workstream (root `Ui`, not phased, with a
  `should_loop` output, tag `SHOULD_LOOP`, always `true`: the host loop
  stops stepping it once nothing asks; the UI's parts as children;
  for now `window: WindowInput`: `input` inbox, capacity 1024 →
  `pointer`, `keys`, `text`, `window`, `events` outboxes, floated up); `start` takes the runner; `host_loop` hands the event loop
  to the runtime (see [enso-engine.md](enso-engine.md)). In the loop:
  `window_event` → `translate` (winit → `enso_core::input`, tracking
  modifiers) → `MailSender`; `about_to_wait` steps `ui` if anything
  arrived or `rate` is due, runs `host.update()` at the engine's rate,
  sleeps with `WaitUntil`. Close → step, one last update, stop.
  `find(&engine)` returns the outboxes (by root type) for modules
  configured later. The window reaches other modules through the
  startup workstream: `resumed` opens it into a `OnceLock` slot and then
  calls `host.startup()`, which runs the startup block `OpenWindow` (it
  outputs the window, tag `enso_engine::window::WINDOW`, or fails if
  there's none); `false` → stop and exit the loop. `exiting` calls
  `host.shut_down()`, so the window exists during shutdown.
  `SharedWindow` keeps the size in one `AtomicU64`, updated on
  `Resized`, so the render thread never asks winit. Example: `cargo run -p enso-ui --example
  input_monitor`. `KeyEvent` can't be built outside winit, so the
  keyboard path is tested by hand only.
- `graph_view.rs`: `GraphView`, a read-only view of the block engine's
  compute graph from an `enso_protocol::EngineGraph`. Used by the VS Code
  extension's webview (`enso-webview`); usable in the app too. See
  [enso-vscode.md](enso-vscode.md#the-graph-view-enso-uisrcgraph_viewrs).
- `canvas.rs`: what the graph views share, so their nodes are the same:
  sizes (`TITLE_SIZE`, `SUBTITLE_SIZE`, `PIN_LABEL_SIZE`, `PIN_RADIUS`,
  `NODE_ROUNDING`, `PAD`; `NODE_INSET`, pin centre to label and title
  indent; `TITLE_TOP`, `SUBTITLE_TOP`, `HEADER_HEIGHT`, `ROW_HEIGHT`), the
  box (`paint_node` for a view that lays nodes out itself, `node_frame`
  for one whose nodes egui lays out, snarl's with pins on the edge: no
  shadow, same fill, outline and insets), `NodeHeader { icon, title,
  subtitle }` (`size`, `draw`), `node_stroke`, `CanvasText` (sharp text on a
  zoomed canvas: `new` for an `egui::Scene`, `with_transform` for snarl,
  which hands its viewer the transform in `current_transform`; `label`
  allocates the zoom-1 size and draws it sharp), `draw_curve`, `line`,
  `type_color` (the workstream viewer's hash colour per Rust type).
- `material_graph.rs`: `MaterialGraphView`, a material's or function's
  graph from an `enso_protocol::material::InspectedGraph`, on egui-snarl,
  read-only for now but for positions (nodes drag, a background drag
  selects, `SnarlStyle::drag_select`; wiring is a no-op). Its nodes are drawn
  with `canvas` (`node_frame`, `NodeHeader`; snarl's own header frame,
  drag space and shadow switched off). `set_graph(identity, graph,
  &GraphContext { parameters: &[ParamInfo], errors, marked, functions })`
  keeps a copy and builds the snarl (keeping nodes the user moved, i.e.
  not where the last layout put them, and what's expanded, while
  `identity` is the same; another identity is a new view, fitted);
  expanding or collapsing a call builds it again. `fit()`, `show(ui, &mut
  dyn Textures)` (the app's texture source), `take_events()`
  (`GraphEvent::Open { node }`; `GraphEvent::Moved { layout }` when moved
  nodes are let go: every box's place by its `[layout]` name,
  `ViewNode::save`, read back through `InspectedGraph::layout`;
  `GraphEvent::SetComment` / `RemoveComment` for comments, added and
  edited through right-click menus where `GraphContext::editable`). Pure
  parts, tested without egui:
  `build` (scopes: the graph given and each expanded call's function
  graph, keys prefixed `<call>/`; every source a node:
  `const:<node>.<input>` per use, `param:<name>` and `input:<name>`
  shared, `default:<call>.<input>` for an expanded call's defaulted input;
  a node with a body gets a pin per node around it that the body reads,
  `ports_of`;
  `resolve` wires through expanded calls both ways) and `layout`
  (compound: each scope in columns back from its end, rows level with
  what each member feeds, an expanded call one box in its
  parent's). The frames are painted in `draw_background` from the node
  rects of the last frame (`final_node_rect`); their titles (collapse,
  open) are `egui::Area`s over the canvas, since nothing under the nodes
  can be clicked. Type colours and icons (`type_color`, `draw_type_icon`)
  are here. See
  [enso-vscode.md](enso-vscode.md#the-material-inspector-enso-webviewsrcmaterialrs-materialpaneljs).
- `property_inspector.rs`: `PropertyInspector`, a schema-driven editor
  for *layered* settings. Rows are `Property { schema: &PropertySchema
  (enso_protocol::content), inherited, inherited_from, own }`; `show`
  returns `PropertyChange::{Set, Reset}`. Rows are read-only until
  modified: a pencil toggle first (`modify(property, on)`: on = `Set` to
  the inherited value, off = `Reset`), then the name (bold when modified,
  weak otherwise; tooltip: doc, inherited value and its source, default),
  then the editor by `PropertyEditor` (switch / slider when both ends are
  given, logarithmic for wide int ranges / drag value / text box / combo),
  disabled unless modified. A value of the wrong type (hand-edited file) is shown with a
  warning, not editable; floats accept ints. Changes are reported every
  frame (slider drags): callers debounce. Not tied to files or to
  enso-content, and builds for WebAssembly. No crate was used: egui-probe
  and the like inspect Rust types compiled into the app, and these types
  live in enso-content, which doesn't build for the browser.

## crates/enso: the app

`cargo run -p enso [-- <output name>]`. eframe 0.37 (wgpu backend, the
same wgpu 30 as the renderer). At startup:

1. One shared block engine (`Arc<Mutex<Engine>>`). Open the audio device;
   `BlockAudioEngine::in_engine(device.audio_config(), engine, "audio")`;
   `editor.sync` once; `audio.start(device, clock)`.
2. The `midi` workstream (enso-io's `MidiDevices`) on a `WorkstreamThread`,
   linked to the synth by tag (`check_tags`); the UI listens (`Latest`) to
   its `inputs` outbox for the status bar and the editor's MIDI ports.
3. With VS Code: enso-vscode's `Inspection` (`vscode-writer`, `vscode-reader`) in
   the same engine, so the graph shows all four workstreams.

Each frame: `editor.show`, `editor.sync(&mut audio)`, then publish the
block graph to VS Code if `audio.revision()` moved (`enso-vscode`; status
bar shows "VS Code: connected"; `ENSO_VSCODE` configures it, see
[enso-vscode.md](enso-vscode.md)). With no audio
device, `audio.render` into a scratch buffer applies changes silently. The
status bar shows the device, buffer, load (`audio.stats()`), MIDI inputs, crashed blocks, and editor errors.

Not yet: saving/loading patches (the graph maps to plain `NodeDesc`s and wires), the visual renderer in the window, MIDI learn.

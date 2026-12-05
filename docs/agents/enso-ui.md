# enso-ui and the enso app

## enso-ui

A node-graph editor (egui-snarl, vendored, see `third_party/README.md`;
only the patch editor uses it: the graph views draw on enso-ui's own canvas)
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
in enso-audio and egui-snarl). Without it, enso-ui is egui + enso-protocol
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
- `canvas.rs`: **the one graph renderer**, `GraphCanvas` (design:
  [material-blocks.md](../design/material-blocks.md) §2). Both graph
  views are configurations of it; neither draws nodes or wires itself.
  - **The model:** `show(ui, &mut [CanvasNode], &[CanvasWire], &mut dyn
    CanvasViewer) -> CanvasResponse`. A `CanvasNode` is an id (keeps its
    measured size across frames and rebuilds), a top-left `pos` (dragging
    changes it when `movable`), pin counts, a `min_size` and `selected`. A
    `CanvasWire` runs from an `End` (`Pin { node, pin }`, or `At(pos)`: a
    closed lane's title bar) to another, its stroke given or its output
    pin's colour.
  - **The viewer** (`CanvasViewer`) says what's in each node: `frame`
    (`NodeFrame`: fill, stroke, rounding, `side`/`top`/`bottom` margins;
    `standard` is the shared box), `header`, `input`/`output` (a row's
    content, laid out from the edge inward, returning its `PinLook`:
    circle, square or triangle, filled or hollow, a tooltip), `body`,
    `decorate` (over the node once its box is known), `background` (lanes,
    bands, frames; clickable), `foreground`, and the node and background
    context menus.
  - **A node's layout:** the header, then one row per pin pair (input `i`
    left, output `i` right, `ROW_HEIGHT` or taller), then the body; the
    box fits what they took (at least `min_size`), pins on its edges in
    their rows' middles. Rows lay out from both edges, so the width must
    be known first: the canvas keeps each node's size from the last frame
    and, when it changed, asks egui to discard the frame and lay it out
    again (`request_discard`), so nothing flickers. The node's own click
    and drag area is registered *before* its content, with that kept size,
    so buttons inside it still get their clicks.
  - **Interaction:** pan and zoom are an `egui::Scene` (scroll pans; pinch
    or ctrl+scroll zooms); clicking a node reports it (with shift or
    command: add to the selection); dragging a movable node moves it, and
    every selected one with it if it's selected; `with_drag_select` makes
    a background drag a selection rectangle (`CanvasResponse::selected`,
    `SelectMode`: shift adds, command takes away), the right or middle
    button panning instead. `fit()` / `set_view_rect`. Wires are painted
    into a slot reserved under the nodes, once the pins are placed.
  - **The shared look:** sizes (`TITLE_SIZE`, `SUBTITLE_SIZE`,
    `PIN_LABEL_SIZE`, `PIN_RADIUS`, `NODE_ROUNDING`, `PAD`; `NODE_INSET`,
    pin centre to label and title indent; `TITLE_TOP`, `SUBTITLE_TOP`,
    `HEADER_HEIGHT`, `ROW_HEIGHT`), `NodeHeader { icon, title, subtitle }`,
    `node_stroke`, `CanvasText` (sharp text on the zoomed scene; `label`
    allocates the zoom-1 size and draws it sharp), `draw_curve`, `line`,
    `type_color` (the workstream viewer's hash colour per Rust type).
  - **Gotcha:** text has no width in a headless test context (glyphs
    aren't measured yet), so a test that needs sizes allocates fixed ones.
  - **Seeing it:** `cargo run -p enso-webview --example screenshot` draws
    either webview view in a window and saves a PNG (clicks can be given
    as `x,y`); see [workflow.md](workflow.md).
- `graph_view.rs` on the canvas: `BlockViewer` (header, interface rows,
  lanes and bands in `background`, `host` labels in `foreground`); the
  layout (`GraphLayout`) is unchanged and gives each box as `min_size`,
  so it looks as it did before (checked pixel for pixel).
- `material_graph.rs`: `MaterialGraphView`, a material's or function's
  graph from an `enso_protocol::material::InspectedGraph`, on the canvas
  (its `Viewer` is the material configuration). Nodes drag (their places
  are saved), a click selects (shift adds), a background drag selects with
  a rectangle; wiring is later work. The view keeps `nodes`, `places` and
  `wires` (by index) and makes `CanvasNode`s of them each frame.
  `set_graph(identity, graph, &GraphContext { parameters: &[ParamInfo],
  errors, marked, functions })` keeps a copy and builds the nodes (keeping
  nodes the user moved, i.e. not where the last layout put them, and
  what's expanded, while `identity` is the same; another identity is a new
  view, fitted once drawn); expanding or collapsing a call builds it
  again. `fit()`, `show(ui, &mut dyn Textures)` (the app's texture
  source), `take_events()` (`GraphEvent::Open { node }`;
  `GraphEvent::Moved { layout }` when moved nodes are let go: every box's
  place by its `[layout]` name, `ViewNode::save`, read back through
  `InspectedGraph::layout`; `GraphEvent::SetComment` / `RemoveComment` for
  comments, added and edited through right-click menus where
  `GraphContext::editable`). Pure parts, tested without egui:
  `build` (scopes: the graph given and each expanded call's function
  graph, keys prefixed `<call>/`; every source a node:
  `const:<node>.<input>` per use, `param:<name>` and `input:<name>`
  shared, `default:<call>.<input>` for an expanded call's defaulted input;
  a node with a body gets a pin per node around it that the body reads,
  `ports_of`;
  `resolve` wires through expanded calls both ways) and `layout`
  (compound: each scope in columns back from its end, rows level with
  what each member feeds, an expanded call one box in its
  parent's). The frames, and their clickable titles (collapse, open),
  are drawn in the viewer's `background` from the node boxes of the last
  frame. Type colours and icons (`type_color`, `draw_type_icon`) are
  here. See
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

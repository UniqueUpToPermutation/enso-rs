# okami-editor: the scene editor's helper

Design: [design/scene-editor.md](../design/scene-editor.md). The helper
is **the project's own program** in editor mode: a project's app calls
`okami_editor::main(registry)` (the template does; `okami_examples::run`
calls `run_project`), which runs the project as ever unless
`OKAMI_EDITOR` is set (to the scene's path, shown in VS Code), and then
runs the helper. Being the project's program is what gives it the game's
components (registered by the game's setup in the sim's `configure`).

## The helper as workstreams (`lib.rs`, `module.rs`)

`run_helper(start, registry, scene, out, input, output)` (`run_editor`
passes stdin and stdout) runs the project **through `Runtime`, as a game
runs** (owner, 2026-12-05: "Isn't there a way to bring this into
blocks?"):

- `editor_project`: the project's config with only its `content` and
  `sim` modules (`without_vscode()`: the helper speaks through its
  pipes); content always builds (into `out` if given), the sim's `scene`
  removed (the scene is the editor's) and **`paused = true`, `play =
  true`**: the sim's `configure` runs the game's setup (its components
  registered) and adds only its `play` workstream, which sleeps until the
  scene editor's ▶ (E6; okami-sim.md, *Play*). Its `clear_color` is kept for
  the editor, and so is `[modules.render]` (not run: its settings, the
  shadows, go to the editor's own render workstream, so the view's
  shadows are the game's).
- The `editor` module (`EditorModule`, `module::KIND`) is registered and
  appended to the config. Its `configure` adds the workstreams below and
  links them; the runtime runs each on a thread of its own
  (`Configure::schedule`). Its `update` (the main thread) publishes the
  engine to VS Code through the network when its revision changes.
- The main thread loops `runtime.update()` until `quit` (an `AtomicBool`
  set by `AwaitEditor`) or the runtime finishes, then `shut_down`.

```text
 stdin    ReadStdin: a line per step ──mail──▶ network   (started by the module, not joined)
 network  commands ──▶ AwaitEditor; events, frames, snapshots ──▶ stdout (okami-preview's)
 editor   AwaitEditor → EditScene + SendFrame → Repeat (blocks.rs)
 render   the renderer (offscreen), its End Readback: the frame ──▶ AwaitEditor (okami_preview::viewport)
 encode   SendFrame's frames as JPEG ──▶ network; unsent ──▶ AwaitEditor (okami-preview's)
 content  the project's
```

Reading stdin can't be interrupted on every platform, so the `stdin`
workstream isn't the runtime's (it joins its threads): the module starts
it with okami-preview's `Threads` (`join = false`) and it ends with the
process or with stdin.

**The editor workstream** (`blocks.rs`):

- `AwaitEditor` (Begin) sleeps on its three inboxes at once
  (`Io::wait_any`: commands, frames back from Readback, frames the
  encoder couldn't send) until the next frame is due, and hands the
  commands on and says whether a frame is due. **Paced by change:** 60
  a second for 2 s after any command (what a text names may still be
  loading), then 2 a second; never more than two waiting to be shown
  (the scene editor says `frame` for each). **One frame in the renderer
  at a time**: a frame is asked for only once the last came back (or 2 s
  passed: it couldn't be read), so each frame that returns answers the
  last delta. The render workstream's first step draws a frame nobody
  asked for: dropped.
- `EditScene` (Parallel) owns the `Editor`: says `ready { components,
  choices, defaults, settings }` on its first step (`settings`: the
  project's **live settings**, `okami_editor::live_settings`: sections of
  `PropertySchema`s at `[modules.<module>.<path>]`, render's `shadows`
  and `visibility` now; also printed alone, without running anything, by
  `okami_editor::main` when `OKAMI_DESCRIBE=settings` (`describe`: one
  line `{"type":"settings","settings":[...]}`, for Project Settings with
  no scene open; checked before `OKAMI_EDITOR`); a `config { text }` command, `config/engine.toml` as edited, is
  read by `live_render_settings` and mailed to the renderer's `Frame` on
  `RENDER_SETTINGS`; a text that doesn't read is an `error`, nothing
  changed) (`choices`: per component, the words its
  enum fields take, `okami_ecs::field_choices`; `defaults`: per component
  its fields' defaults, `ComponentRegistry::defaults`, as TOML text,
  numbers as the `f32`s they are: `okami_editor::defaults`), applies the commands
  (events mailed to the network), takes the scenes content loaded
  (`Loaded<Scene>`/`Release<Scene>` by tag: nested prefabs), and when a
  frame is due fills a returned delta (`DRAWN`) and mails it to render
  (`FRAME_DELTA`), the gizmo mailed first as debug drawing
  (`DebugDraw`'s `on_top`, to `DEBUG_DRAW`: the renderer's
  `AwaitDebugDraw`; design/debug-draw.md), so the frame drawing the
  delta draws the gizmo with it.
- `SendFrame` (Parallel) mails the frame that came back to the encoder.
- **Play** (`play { on }`): `EditScene` mails the `play` workstream
  `start` with the text's data (`Editor::play`, which takes the text's
  scene out of its world), then a `step` each frame (one at a time, with a
  delta from its pool), and appends each `PlayFrame`'s delta to the
  frame's, its `Camera` changes cleared (the first kept for `through`:
  `play_camera`, and that entity's `WorldTransform`: `play_camera_at`) and its time set as the scene's (`set_play_time`); no
  gizmo, boxes or picks meanwhile. `AwaitEditor` keeps frames at 60 a
  second while playing. `play { on: false }` mails `stop`; once its frame
  is back (or 2 s passed), `Editor::stop` puts the text back (the latest:
  texts that came while playing were only kept) and `playing { on }` is
  said each way. **The mouse** (`input.rs`, `GameInput`): playing looks
  through the scene's camera (`Editor::play`; `stop` puts the view back as
  it was), and while it does (`game_has_mouse`) the viewport's pointer is
  the game's, not the gizmo's or the view's: `EditScene` provides
  `okami_engine::input`'s `POINTER_INPUT`, `WINDOW_INPUT` (the frames'
  size, at the start and when it changes) and `ALL_INPUT`, as the window
  does in a game. `through` off, or stop, lets go of held buttons and says
  `Left`. Keys aren't sent: `KEY_INPUT` and `TEXT_INPUT` go unanswered in
  the helper. Tested end to end in okami-examples'
  `tests/all/editor_helper.rs` (a behaviour moves the cube: the frames differ).

**`Session`** is the same pieces **stepped by hand**, for tests:
`Session::start` runs the editor project's modules (`Runtime::start`,
not `startup`), adds the render workstream (`viewport::add_render`) and
puts content on a thread; `render()` gives the editor the loaded scenes,
makes its frame (`Editor::frame` → delta + the gizmo's `DebugDraw`,
both mailed), steps render once and takes the frame back.

## Editor (`editor.rs`)

A `World` of its own, owned by `EditScene` (not a sim workstream):
loading a text, moving an entity and reading where things are are
direct changes to it. Each `frame(delta)`: a pending resize applied
(between frames: the renderer isn't drawing), `settle` (expand
prefabs, remove every `Camera` but the editor's, `propagate_transforms`),
Home if pending, the editor's camera written if it changed,
`world.collect` into the delta; returns the `Overlay` (the gizmo as
drawn, and the handle held).

- **A scene from text:** `SceneImporter::load` (the same reading as a
  file; unsaved text never touches disk) through a `LoadContext` whose
  ports are content's (`ContentPort::from_engine` per kind), then
  `DynamicDelta::spawn_into`: the returned entities are in file order,
  so `entities[i]` is the file's `[[entity]]` `i` (how the protocol
  names entities). The roots get a fresh root entity as parent. The new
  instance is made **before** the old one is despawned, so what both use
  isn't released and loaded again. A text that doesn't load returns the
  error; the last one stays drawn. The same text again changes nothing.
- **The playhead** (timeline.md §4): `set_time(seconds, animation)` (the
  `time` command; the Timeline's animation). `settle` applies every
  `Animator` in the world at it (`values_at(time, animation)`: that
  animation's tracks at that time, wrapped when it loops, the others'
  fields at the file's values; none named: every animation; whatever its
  playback), nested scenes' too, but only when due (a new text, a new
  time, a scene loaded): not every frame, so a gizmo drag on an animated
  entity holds until the text comes back. The animator's entity is left
  out of `entities` (and the count `scene` returns): it isn't the file's.
- **A state machine preview** (state-machines.md §5): the `layers`
  command (`ShownLayer { animation, time, weight }`s, sent every frame by
  the State Machines view, which runs the machine) is drawn instead of the
  playhead (`show_layers`; `Animator::values_of`); the next `time` shows
  the playhead again. The helper runs no machine itself.
- **Cameras:** the scene's are removed from the world (the renderer looks
  through the first `Camera` it finds), so only the editor's
  `OrbitCamera` is looked through. The first in the file is kept as
  `scene_camera` (with its entity), taken each `settle` as the tracks
  left it, before it's removed: Home goes there, else frames every
  entity. **Looking through it** (`through { on }`, `set_through`;
  `view()` is the camera drawn and the gizmo's): the scene's camera at
  the playhead, so a camera track plays in the viewport; turning,
  panning or zooming leaves it for the orbit camera from there
  (`OrbitCamera::looking`, turning around a point as far ahead as the middle
  of what the scene draws, `distance_ahead`: a camera doesn't say what it
  looks at). Off when the scene has no camera. The
  orbit camera takes the scene camera's `exposure`, `tonemap` and `gamma`, so
  the viewport is tone mapped as the game is from anywhere.
  Each has an icon (`camera_icons`, as its `Camera` is gone), hidden while
  the view is within 1.5 units of it; no gizmo on one the view is at.
  `EditScene` says `camera { through, available }` whenever either
  changes (the page's button).
- **Pointer** (frame pixels): left on a gizmo handle drags it; otherwise
  left or right turns, middle or Shift pans, the wheel zooms. **A left
  click picks** (design/render-passes.md step 4): a left press (no
  Shift) off the gizmo that moves less than `CLICK_SLOP` (4 px) before
  it's let go doesn't turn the view; on release it's a `PickRequest`
  (`PICK_RADIUS` 3 px around the press) that `EditScene` mails (tag
  `PICK`) just before the next frame's delta (the renderer steps only on
  a delta; its `IdPass` takes the request in that step if it was waiting
  when the step began, else the next: a frame later at most). The
  `Picked` back (inbox, tag `PICKED`) goes to `Editor::picked`: the
  file's entity it is, or holds (up its `Parent`s: a nested scene's
  entity), selected (none: deselected), and said as `picked { entity,
  entities }`. **Several selected** (`select { entity, entities }`,
  `select_many`; `selected` a list, the active one last: `selected()`,
  `selection()`): a Ctrl/Cmd press (`click_toggle`, carried to the pick
  as `pick_toggle`) adds what it picks, as the active one, or takes it
  away (the last left active); picking nothing leaves the selection.
  Moving further than the slop turns the view by everything moved.
  `Session` does the same by hand (`picks`).
  **Dropping** (`place` command, `Editor::place(x, y)`): where an asset
  dropped at that pixel goes: the pointer's ray (`view_proj` inverted)
  on the ground plane (y = 0, when it points down and meets it within
  10⁴), else in front of the camera at the orbit's distance; kept in
  `placing` while a radius-0 `PickRequest` asks what's under it.
  `Editor::placed` turns that pick's answer into `placed { point,
  entity }` (the file's entity there, for a material dropped on it)
  instead of a selection. `Session` keeps them in `placed`. A drag
  changes the entity's `Transform` in the world as it goes (`moving`
  once), always from the transform it had when the drag began, and on
  release says what it changed, relative to the parent, for the scene
  editor to write into the text: `moved { entity, translation }`,
  `{ entity, rotation_degrees }` (Euler XYZ, as the file reads it) or
  `{ entity, scale }`. With several selected, the gizmo is on the active
  one and a drag holds them all (`Drag::held`, a `Held` each: start
  transform, world position, parent space; those under another selected
  entity left out, they go with it; the start position from the
  parent's matrix and the entity's own `Transform`, as its
  `WorldTransform` lags a drag just made until the next frame): moved by
  the same world offset, turned around the active one's start position
  (the others' positions and rotations; its `moved` then has the new
  `translation` too), or scaled
  each in place by the active one's factor; on release a `moved` each,
  all but the last `more` (the extension writes them as one edit).
  **Outlines** (`Editor::outline`, in `frame`, on top, 3 px:
  `OUTLINE_WIDTH`, `DebugLayer::box_lines_width`): a box round each
  selected entity, the active one brighter (`SELECTED_ACTIVE`, the
  others `SELECTED`): one mesh's bounds (`Mesh::min`/`max`, from its
  `MeshDraw`/`SkinnedDraw` once loaded) turned with it; several (a
  group, a nested scene: `drawn_boxes` down its `Children`) one world
  box round them all; nothing drawn (a light, the camera) a `MARKER`
  0.3 box where it is, but not round the eye (the scene's camera seen
  through or from Home: it would cross the whole view).
- **Gizmo mode** (`gizmo { mode }`, `Editor::set_mode`; a drag in
  progress ends):
  - *translate*: the world point on the axis nearest the pointer's ray,
    minus where the drag took hold, through the parent's inverse world
    matrix.
  - *rotate*: the angle the pointer has swept around the gizmo's centre
    on screen (summed move by move, so past a whole turn too; ignored
    within 2 px of the centre), negated when the axis points at the
    camera (screen clockwise vs. right-handed); the world turn is put
    into parent space (`parent⁻¹ · turn · parent · start`).
  - *scale*, along the entity's own axes (its world rotation): a handle
    scales that axis by how far along it the pointer is now over where
    it took hold (at least 0.01×); the middle box scales evenly, doubling
    every 100 px right or up.
  - `Editor::gizmo()` is the gizmo as drawn (tests find handles with it).
- **Snapping** (`snap { on, translate, rotate_degrees, scale }`,
  `Editor::set_snap`; on, 0.25 / 15° / 0.1 by default; `Pointer.ctrl`
  inverts it for the move): translate rounds the distance along the axis
  (a plane handle: each world axis of the offset), rotate the swept
  angle, scale the axis's factor to increments (an even scale: the
  largest axis's new size, the others in proportion).
- **`OffscreenTarget::resize`** (okami-visual): `resize` swaps in a
  texture of another size behind a lock, so GPU backends survive a
  viewport resize (a new render workstream wouldn't get the assets
  already mailed). ColorPass remakes its depth buffer when the size
  changes, as for a window. The `Viewport` (GPU + target, okami-preview's `viewport.rs`, shared
  with the material preview)
  is shared by the editor (resizes it between frames), the renderer and
  `Readback`.

## Gizmo (`gizmo.rs`)

`Gizmo::new(mode, origin, axes, camera, size)`: the same size on screen
whatever the distance (`unit`: world units per pixel at the origin's
depth), drawn by the renderer as debug drawing (`Gizmo::debug(layer,
active)` into the on-top layer: over everything, no depth; colours
given in sRGB, made linear; arrowheads shaped on screen and put back on
the plane through the origin facing the camera, `on_plane(forward, ..)`;
boxes are `DebugLayer::square`s), lines 5 px wide (in the frame's device pixels; the translate
arrows end in filled triangles, 20 px long and 17 wide, straddling the
arrow's end so it stays the point that's hit; the scale handles in
squares 15 px across), the handle under the pointer or dragged in yellow, 7 px wide,
drawn last.

- *translate*: three world-axis arrows, 80 px; hidden when shorter than
  12 px on screen (pointing at the camera). Between each two, a square
  (`plane(axis)`, `Handle::Plane(axis)`: the plane across `axis`, in its
  colour, 45 % over the scene, from the arrows to half their length along each,
  two sides on them, owner 2026-12-05;
  hidden under 60 px², seen edge on), drawn first; and a white box in
  the middle (`Handle::Centre`, 13 px). Dragging a square or the box
  moves in a plane through the origin: the square's, or the box's,
  across the camera's `forward` (the plane facing it). `on_plane(normal,
  pointer)` is where the pointer's ray meets it (none when nearly along
  it); the drag holds the point it met first (`Drag::grab`), so the
  entity stays under the pointer.
- *rotate*: three rings, 70 px radius, around the world's axes (64
  points each, perspective included, so a ring seen edge-on is a line).
- *scale*: three handles along the entity's own axes, and a white box in
  the middle (taken first).

Hit: a middle box first, then a square the pointer is in, then within
10 px of a segment or ring (the nearest wins). `along(direction,
pointer)`: where on the line through the origin the pointer's ray
(unprojected through the inverse view-projection, wgpu depth 0..1) passes
nearest, so the entity stays under the pointer at any angle.

## Tests

- Unit: the orbit camera (looking through a camera keeps it, turning
  keeps the distance), the gizmo (arrows hit at their tips, a point on an
  axis found, rings and the middle box hit, squares hit inside and gone
  edge on, colours drawn), `propagate_transforms`
  (hierarchy, groups, stale ones removed).
- `crates/okami-examples/tests/all/editor.rs`: a `Session` on the
  `static_mesh` project: a scene from text drawn (frames until content
  has loaded it), only the editor's camera, Home at the scene's camera,
  the gizmo's X tip in its colour, a drag along X → `moving`, `moved`
  with x > 0 only; a drag on the XZ square → moved in X and Z, not Y; a
  drag on the middle box → moved across the camera's view, under the
  pointer; an eighth turn on the Z ring → `rotation_degrees`
  ≈ [0, 0, ±45]; a drag out along the X scale handle → scale x > 1 only;
  50 px right on the middle box → √2 evenly; a text with an unknown component refused (the last stays);
  a track on the cube's translation: still 2 entities, x 0 at time 0, 1 at
  1 s, 2 past the end.
- `crates/okami-examples/tests/all/editor_helper.rs`: `run_helper` on a
  thread, its stdin a `std::io::pipe`, its stdout a shared buffer,
  acknowledging frames as VS Code does: `ready`, `hello` and a snapshot
  with content, network, encode, render and editor (no sim), `loaded`
  with 2 entities, a frame the size asked for, no errors, `quit` →
  success.
- By hand: `OKAMI_EDITOR=scenes/main.scene.toml
  target/debug/okami-examples static_mesh`, JSON lines on stdin
  (`{"type":"request_snapshot"}` for its engine, as VS Code asks).

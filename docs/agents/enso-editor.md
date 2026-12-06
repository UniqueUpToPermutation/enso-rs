# enso-editor: the scene editor's helper

Design: [design/scene-editor.md](../design/scene-editor.md). The helper
is **the project's own program** in editor mode: a project's app calls
`enso_editor::main(registry)` (the template does; `enso_examples::run`
calls `run_project`), which runs the project as ever unless
`ENSO_EDITOR` is set (to the scene's path, shown in VS Code), and then
runs the helper. Being the project's program is what gives it the game's
components (registered by the game's setup in the sim's `configure`).

## Session (`lib.rs`)

`Session::start(start, registry, out)`:

- The project's config with only its `content` and `sim` modules
  (`vscode` off: the helper says itself through its network workstream);
  content always builds (into `out` if given), the sim's `scene` removed
  (the scene is the editor's), its `clear_color` kept for the editor.
- `Runtime::start` (not `startup`): the modules are configured, nothing
  steps. The **sim's workstream is taken out and dropped**: its
  `configure` ran the game's setup (components registered), and its
  steps never run (the game is paused, E6). It warns once on stderr that
  nothing provides its frame delta's tag: harmless.
- `Editor::new` adds the render workstream (offscreen), then content
  goes on a thread of its own (`Threads`, enso-preview's).

`run_editor` adds enso-preview's network (`add_network::<SceneCommand>`),
encode and stdin workstreams, says `ready { components, choices }` (`choices`: per component, the
words its enum fields take, `enso_ecs::field_choices`), and loops as
`enso-material-preview` does: commands drained, the engine published to
VS Code when its revision changes, a frame drawn when due and fewer than
two wait to be shown. **Paced by change:** 60 a second for 2 s after any
command (what a text names may still be loading), then 2 a second.

## Editor (`editor.rs`)

A `World` of its own, **on the main thread** (not a sim workstream):
loading a text, moving an entity and reading where things are are
direct changes to it. Each `render`: scenes content loaded
(`Loaded<Scene>`, listened to by tag: nested prefabs) into the asset
section, `settle` (expand prefabs, remove every `Camera` but the
editor's, `propagate_transforms`), Home if pending, the editor's camera
written if it changed, `world.collect` → a `RenderDelta` mailed by
`FRAME_DELTA`, the render workstream stepped, the frame read back, the
gizmo drawn over it.

- **A scene from text:** `SceneImporter::load` (the same reading as a
  file; unsaved text never touches disk) through a `LoadContext` whose
  ports are content's (`ContentPort::from_engine` per kind), then
  `DynamicDelta::spawn_into`: the returned entities are in file order,
  so `entities[i]` is the file's `[[entity]]` `i` (how the protocol
  names entities). The roots get a fresh root entity as parent. The new
  instance is made **before** the old one is despawned, so what both use
  isn't released and loaded again. A text that doesn't load returns the
  error; the last one stays drawn. The same text again changes nothing.
- **Cameras:** the scene's are removed from the world (the renderer looks
  through the first `Camera` it finds), so only the editor's
  `OrbitCamera` is looked through. The first in the file is kept as
  `scene_camera`: Home goes there, else frames every entity.
- **Pointer** (frame pixels): left on a gizmo handle drags it; otherwise
  left or right turns, middle or Shift pans, the wheel zooms. A drag
  changes the entity's `Transform` in the world as it goes (`moving`
  once), always from the transform it had when the drag began, and on
  release says what it changed, relative to the parent, for the scene
  editor to write into the text: `moved { entity, translation }`,
  `{ entity, rotation_degrees }` (Euler XYZ, as the file reads it) or
  `{ entity, scale }`.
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
- **`OffscreenTarget::resize`** (enso-visual): `resize` swaps in a
  texture of another size behind a lock, so GPU backends survive a
  viewport resize (a new render workstream wouldn't get the assets
  already mailed). Compose remakes its depth buffer when the size
  changes, as for a window.

## Gizmo (`gizmo.rs`)

`Gizmo::new(mode, origin, axes, camera, size)`: the same size on screen
whatever the distance (`unit`: world units per pixel at the origin's
depth), drawn into the RGBA pixels on the CPU (over everything: no
depth), lines 5 px wide (in the frame's device pixels; the translate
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
- `crates/enso-examples/tests/editor.rs`: a `Session` on the
  `static_mesh` project: a scene from text drawn (frames until content
  has loaded it), only the editor's camera, Home at the scene's camera,
  the gizmo's X tip in its colour, a drag along X → `moving`, `moved`
  with x > 0 only; a drag on the XZ square → moved in X and Z, not Y; a
  drag on the middle box → moved across the camera's view, under the
  pointer; an eighth turn on the Z ring → `rotation_degrees`
  ≈ [0, 0, ±45]; a drag out along the X scale handle → scale x > 1 only;
  50 px right on the middle box → √2 evenly; a text with an unknown component refused (the last stays).
- By hand: `ENSO_EDITOR=scenes/main.scene.toml
  target/debug/examples/static_mesh`, JSON lines on stdin
  (`{"type":"request_snapshot"}` for its engine, as VS Code asks).

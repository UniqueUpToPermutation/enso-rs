# Design: animation tracks and the timeline

**Status:** decided (2026-12-08); the first step (§8: steps 1–4) built. Owner's decisions are
under *Decisions*; **Proposal** marks the agent's.

## Owner's brief (2026-12-08)

> I want to start building a timeline for scene animation. It should be
> similar to blender, where you can create an animation track for any field
> that is of type float/vec/Transform, etc. A scene will have a collection
> of tracks and tracks can decide to auto-loop or not.
>
> The timeline panel should go in the bottom panel with content.

## Decisions (owner)

T1. **A track animates one field** of one entity's component: any field
    whose value is a number or a vector (2–4 numbers, a colour), the
    parts of a `Transform` included.
T2. **A scene has a collection of tracks**; each track may loop.
T3. **Time is seconds** (answer, 2026-12-08). Tracks play from when the
    scene starts; **game blocks can start, stop, seek and change the speed
    of a track by name** (a MIDI note starting one, say). Beats may come
    later as another clock.
T4. **Tracks are written in the `.scene.toml`**, beside its entities and
    generators.
T5. **The first step is the runtime and the editor's timeline**: the
    format, playback in the sim, and in VS Code a timeline panel (tracks,
    keyframes, a playhead to scrub, play/pause) with a key button beside
    animatable fields in Properties.
T6. **Interpolation per keyframe: constant, linear or bezier** (automatic
    handles, Blender's default). Handle editing in a curve view comes
    later.
T7. **The timeline panel is in the bottom panel, beside Content.**

## 1. The file (Proposal)

```toml
[[track]]
entity = "cube 0"                     # by name, as `parent` is
field = "Transform.rotation_degrees"  # Component.field
name = "spin"                         # optional: what the game calls it (several may share one)
loop = true                           # default false: the last key's value holds
autoplay = true                       # default true; false: waits for the game
length = 4.0                          # optional: the loop's length (default: the last key's time)
keys = [
  { time = 0.0, value = [0, 0, 0] },
  { time = 2.0, value = [0, 180, 0], interpolation = "linear" },
  { time = 4.0, value = [0, 360, 0] },
]
```

- A key's `interpolation` is how the value goes from it to the next key:
  `bezier` (the default), `linear` or `constant`.
- Values are as the file writes the field: a number, or a list of 2–4.
  Every key of a track has the same shape.
- **Rotation is keyed as `rotation_degrees`** and interpolated per axis, as
  Blender's Euler channels are, so 0 → 360 is a whole turn. (Going the short
  way between quaternions would make a spin impossible to key.) Writing
  `rotation_degrees` replaces the base's `rotation` quaternion, if it has one.
- Bezier handles are automatic and clamped (Blender's *Auto Clamped*): a
  key's slope is its neighbours' slope, flat at a local extreme and at the
  first and last key. That is a cubic Hermite curve with those slopes.
  A **closed loop** (looping, a key at 0 and one at the loop's end, the
  same value: `Track::seamless`) runs on through its end: the first and
  last keys' slopes see the keys across the loop, so a circle keyed every
  30° stays round (within 1%) and a bob has no hitch.
- A component whose table names assets (`MeshDraw`'s `mesh` and
  `material`, a `#gen.out`) is made each step where the scene was loaded:
  the `Animator` keeps the scene's `LoadContext` and file
  (`LoadContext::reenter`).
- A track names an entity and a component it has, or one it doesn't have:
  then its other fields are the component's defaults.
- Tracks name only the file's own entities. Entities inside a nested
  `Prefab` aren't addressed yet.

Compiling keeps the tracks, checked: the entity exists, the field is
`Component.field`, there are keys, times aren't negative and are in order,
values are numbers or lists of 2–4 numbers of one shape. Loading also checks
that the component is registered and that the first key's value makes a
valid component, naming the track.

## 2. Evaluation: `enso-animation` (Proposal)

A small crate depending only on serde, so the runtime (enso-ecs, enso-sim),
the editor helper and the WebAssembly timeline share one implementation:
`Track` and `Key` (the file's form), `Interpolation`, `Value` (1–4
numbers), `Track::sample(t)`, `Track::length()` and `Track::local_time(t)`
(wrapped when looping, clamped when not).

## 3. In the world (Proposal)

- **Loading** gives a scene with tracks one more entity, a child of the
  instance: `Animator`, holding the tracks (`Arc`), their targets (the
  scene's entities: mapped to each instance's own by `map_entities`, as a
  `Parent` is), each animated component's base value (its table in the
  file), the function that makes the component from TOML (the registry's),
  and each track's playback (time, playing, speed).
- **Writing components chosen at run time**: a new staged output,
  `DynamicStore` (values made by the registry from TOML, of any registered
  type), applied by database store with the typed stores. `Transform`s are
  written through a typed `Store<Transform>` so `PropagateTransforms` sees
  them the same step.
- **The `Animate` block** (enso-sim, in the sim's Parallel): reads the step
  (`SIM_STEP`), every `Animator`, and the game's track commands; advances
  each track's time by `dt × speed` while playing, then applies the
  commands (a track started this step starts from where it is; one sought
  shows the time asked for); samples each track;
  writes each animated component: the base table with the animated fields
  set, made by the registry. It is the only writer of `Animator`s.
- **The game controls tracks** through `TrackControl`, an output any
  number of game blocks declare (`#[output] tracks: Out<TrackControl>`, no
  tag): `play(name)`, `stop(name)`, `seek(name, seconds)`,
  `set_speed(name, speed)`, for every instance or one (`on(instance)`).
  Applied the step they're written. A late block, `TrackControlLinks`,
  links every unlinked one in the Parallel phase to `Animate`'s input
  (drained), as database store gathers stores: a tag would allow only one
  provider (`AmbiguousTag`), and warn in every game that has none.
- An animated component belongs to its tracks: a game block writing the
  same component is overwritten (no order between them).

## 4. The editor helper (Proposal)

`SceneCommand::Time { seconds }`: the scene is drawn with every track
sampled at that time (looping tracks wrapped), whatever its playback says.
The default is 0.

## 5. VS Code (Proposal, built)

- **The Timeline view** (`enso.timeline`, a webview in a tab of its own
  in the bottom panel, beside Content's; the WebAssembly app `timeline` in enso-webview): the
  active scene editor's tracks, a row per track grouped by entity, keys as
  marks (circle `bezier`, diamond `linear`, square `constant`), a time
  ruler with the playhead (drag to scrub), play/pause (Space; the playhead
  starts again after the longest track's end), loop toggles, delete, and
  the selected key's time, value and interpolation. Keys are dragged in
  time (snapped to 0.05 s; Shift: free), deleted (Delete), added at the
  playhead (*+ Key*) or by double-clicking a row. A track that doesn't
  check shows why on its row.
- **The view only reads** (the text with `toml`, sampled with
  enso-animation). **The extension makes the edits** it asks for by kind
  (`track_edit`, `key`), in sceneText.js (`editTrack`, `keyTrack`), as one
  edit of the document (VS Code's undo and save). Each edit names its
  track's entity and field, so one made against an older text is refused.
  Every scene edit is made there, so keying from Properties and the gizmo
  works with the Timeline closed.
- **The playhead** is per scene editor, kept by the extension: the
  timeline sets it; the helper is sent `time`; playing moves it each frame.
- **Keying from Properties**: every animatable field of the selected
  entity gets a key button (◇; ◆ when the field has a track). It keys the
  shown value at the playhead. Editing a field that has a track, or
  dragging the gizmo on an animated `Transform`, keys the new value at the
  playhead instead of changing the base.
- Renaming an entity renames it in its tracks; deleting an entity or
  removing a component deletes their tracks.
- Properties shows the file's (base) values, not the values at the
  playhead, for now.

## 6. Not yet

Curve view with handle editing; tracks on nested prefabs' entities; beats
as a clock; events/markers; blending several tracks on one field;
animating other types (bools, integers, assets) with `constant` keys.

## 7. Open

- Whether `Properties` should show values at the playhead (Blender does,
  tinted).

## 8. Build order

1. `enso-animation`: the format and evaluation, unit-tested.
2. enso-ecs: tracks in scene files (compile checks, `Animator`),
   `DynamicStore`, the registry making values; enso-sim: `Animate`,
   `TrackControl`; tests in a sim world.
3. enso-editor: `time`.
4. VS Code: the Timeline view, keying from Properties, renames and
   deletes; docs.

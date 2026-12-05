# Design: the scene editor in VS Code

**Status:** decided (2026-12-05), being built (§6). Builds on
[scenes.md](scenes.md) (the scene format, prefabs, the component
registry), [materials.md](materials.md) §9 and
[enso-preview](../agents/enso-preview.md) (an inspector tab with a helper
engine streaming frames), and the block platform.

## Owner's brief (2026-12-05)

> I want to start building a scene editor in vscode. There should be an
> additional panel in the enso extension, called scene that has a tree
> view of the scene. There should be a properties window for entities,
> and I should be able to edit and have the result show up in the scene.
> We should have an engine running in a helper process that connects to
> vscode and allows for editing and WYSIWYG.

## Decisions (owner)

E1. **A Scene panel** in the enso sidebar: the scene's entities as a
    tree (brief).
E2. **Entities edited in the Properties window**, the result shown in the
    scene at once (brief).
E3. **A helper process runs the engine**, connected to VS Code, drawing
    what is being edited (brief).
E4. **The viewport is a tab in VS Code** (2026-12-05): frames streamed
    into a webview, as the material preview's are.
E5. **Edits change the scene file** (2026-12-05): the `.scene.toml` is
    the truth; the helper shows it as edited, unsaved until Ctrl+S, Ctrl+Z
    undoes (as in the material inspector).
E6. **The game is paused while editing** (2026-12-05): the scene as
    authored, the game's blocks not running; *Play* comes later.
E7. **The first slice** (2026-12-05): the tree, properties and viewport;
    adding, removing and reparenting entities; a move gizmo.

## 1. The pieces (Proposal)

```text
 VS Code                                                        helper process
 ───────                                                        ──────────────
 Scene panel (TreeView)  ◀── tree ───┐                          the project's app, editor mode
 Properties tab (webview) ◀─ entity ─┤                          (ENSO_EDITOR=<scene>)
                                     │                          ├─ content   (the project's)
 scene editor tab (webview: viewport,├── scene { text } ──────▶ ├─ sim       (game blocks off)
   the file's text, undo, gizmo      │◀── frame, error ───────  ├─ render    (offscreen)
   input)                            │   pointer, camera ─────▶ ├─ network   (stdin/stdout,
 sceneEditor.js (custom editor of    │                          │             VS Code)
   *.scene.toml; runs the helper)  ──┘                          └─ encode    (JPEG)
```

- **The scene editor tab** is the default editor of `*.scene.toml` (a
  custom editor, `enso.sceneEditor`), as the material inspector is of
  materials. Its webview (enso-webview's `SceneEditor`) holds the file's
  text, parses it (`toml_edit`), and is where every edit is made: a
  property set, an entity added, removed, renamed or reparented, a gizmo
  move. Each edit is one step of its undo history and an unsaved change
  of the document (Ctrl+S saves), exactly as in the material inspector.
- **The Scene panel** is a native tree view in the enso sidebar
  (`enso.scene`), showing the entities of the scene editor tab last
  active: the webview sends the tree (`tree { entities }`) whenever the
  text changes. Selecting there selects in the editor (and the other way
  round). Its context menu adds a child, an entity at the top, deletes;
  dragging an entity onto another reparents it (onto the panel's empty
  space: to the top).
- **The Properties tab** shows the selected entity: its name, each
  component (a section per component, a field editor per value: numbers,
  vectors, colours, text, asset paths, booleans), *Add component* (the
  names the helper's registry knows) and remove. Changes go back to the
  scene editor, which writes them into the text.
- **The helper** is the project's own program (it registers the game's
  components) started in editor mode: `enso_editor::main(registry)`
  replaces `enso_engine::main(registry)` in the app, and runs the editor
  when `ENSO_EDITOR` names a scene. The extension starts it with the
  project's run command (`cargo run -p app`; a project may name another
  in `enso.toml`, as the examples do) and talks JSON lines over its stdin
  and stdout, as with `enso-material-preview`. It shows under
  Workstreams too.

## 2. The helper (Proposal)

The project's `content` and `sim` modules as configured, but no window,
no audio and no MIDI; `render` is an offscreen workstream stepped by the
main thread (as enso-preview and the golden tests do); `network` and
`encode` are enso-preview's, made generic over the commands.

- **The scene from text:** each `scene { text }` is read as the content
  importer reads a file (`SceneImporter`, from memory: unsaved edits are
  never on disk), each entity tagged with its place in the file
  (`EditorIndex`), and inserted as a generated `Scene` asset. An editor
  block in the sim swaps the instance (a root entity with a `Prefab`) for
  one of the new scene. Errors (a component that doesn't read) are
  `error { message, entity }` events, shown on that entity; the last good
  scene stays drawn.
- **Paused:** the sim runs with `game = false` (a new setting: the game's
  setup runs, so its components are registered, but its blocks aren't
  added) and time stands still.
- **The camera** is the editor's, not the scene's: an orbit camera
  (drag with the middle or right button orbits, scroll zooms, shift pans),
  framing the scene at first. The scene's own `Camera` entity is drawn as
  an entity, not looked through.
- **The gizmo** is the helper's: it knows the camera and the world
  transforms. It draws three axis arrows on the selected entity into the
  frame (on the CPU, over the read-back pixels) and hit-tests the
  pointer events the viewport sends. Dragging an arrow moves the entity
  along it in the helper's world at once (`moving` events), and letting
  go reports the new local translation (`moved { entity, translation }`),
  which the scene editor writes into the text: one undo step per drag.
- **Frames:** as enso-preview's (JPEG, at most two in flight, up to 60 a
  second), at the viewport's size (`resize { width, height }`).

## 3. Identity

Entities are named by **their place in the file** (the index of their
`[[entity]]`): names needn't be unique and may be missing. Parents are
by name in the file (`parent = "ring"`), so the editor keeps names
unique when it makes or renames entities, and renames the `parent`
entries that named the old name. Deleting an entity deletes its children
too (as despawn does).

## 4. Protocol (Proposal)

View (scene editor) → helper, through the extension: `scene { text }`,
`select { entity? }`, `pointer { kind, x, y, button, shift }` (down,
move, up, wheel with `delta`), `resize { width, height }`, `frame` (shown:
the next), `home` (frame the scene again), `quit`.

Helper → view: `ready { components }` (every registered component name),
`frame { width, height, jpeg }`, `error { message, entity? }`, `moving {
entity }`, `moved { entity, translation }`, `selected { entity? }` (a
click in the viewport on nothing deselects; picking comes later).

The types are enso-protocol's (`scene` module), shared by both sides.

## 5. Open

- **Play:** run the game from the edited scene, and back.
- **Picking** entities by clicking them in the viewport.
- **Rotate and scale gizmos;** snapping.
- **Schemas for components** (docs, defaults, missing fields): the
  Properties tab edits the values the file has, plus whole components
  added with their defaults.

## 6. Build order

1. Protocol types; enso-preview's network and encode generic; the sim's
   `game = false`; the `enso-editor` crate: a helper that reads the
   scene from text, draws it offscreen with an orbit camera and streams
   frames. Tests: a scene from text drawn; an error named on its entity.
2. The scene editor tab (webview app + custom editor + running the
   helper), the text, undo, save.
3. The Scene panel and the Properties tab: tree, selection, property
   edits, add/remove/rename/reparent.
4. The move gizmo.

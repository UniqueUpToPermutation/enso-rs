# enso-examples

enso's example scenes as **engine projects** (render-blocks.md V3,
scenes.md step 5): `static_mesh`, `sky`, `tentacles`, `text`, `sprites`,
`notes`, and `lights` (materials.md step 4: a sun and three lamps, all
`[entity.Light]`s in the scene file; each lamp an entity with a bulb
`MeshDraw` and a point `Light`, circled by the game; ridged shapes lit
along their tangents). Each is a project folder (content: a scene file, materials,
meshes, skeletons, textures, fonts, material functions) plus a module of
**game blocks** in the sim.

**Every material is a graph** (materials.md step 7): no WGSL. Where
materials of a project share a graph it is a project function
(`lights`: `functions/ridged`, `sprites`: `functions/sprite`, `text`:
`functions/glow_text`), and each material passes **every** input, so
they share one shader: an input left to a function's default is a
constant of the function, part of its code, while a material's own
constants are slots. Each graph computes what its hand-written shader
did, so the golden images didn't change. They replaced enso-visual's six scene examples
(2026-12-03), which now has only one example per pass block.

```sh
cargo run -p enso-examples --example sprites   # the window (winit, content, render, sim)
cargo test -p enso-examples                    # golden images, headless
cargo xtask golden                             # review failures (examples/golden/)
```

## Files

- `src/lib.rs`: `run(name, game)` (the real engine: `Registry::builtin`,
  winit, content, render, sim with `register_with_game`, then
  `enso_engine::run_project(projects/<name>)`), `project_dir`,
  `GameFn` (`fn(&mut Game) -> Result<(), ModuleError>`), helpers for
  game fns: `load::<T>(game, path)` (a resource through content's port,
  to hold what a block changes, e.g. a material's parameters),
  `register_component::<T>(name)`; `Orbit { index }` (a component scene
  files give things in a ring: what game blocks move them by); `hue`.
- `src/headless.rs`: `render(name, game, time, (w, h), out)`: the
  project's own `config/engine.toml`, but modules `content` and `sim`
  only (content built into `out`, `rate` 1e6: no pacing; sim
  `fixed_dt` 1/60, `deltas` 2), `Runtime::start` (never `startup`: no
  threads), a render workstream added to the engine with an offscreen
  `Target`, then the three workstreams taken out and stepped in turn
  (content, sim, render) until the render world's scene time reaches
  `time` (at most 2000 rounds; block failures are errors). Returns RGBA8.
- `src/<scene>.rs`: `game` (registers components, loads what it holds,
  adds its blocks) and its blocks. Blocks request `SIM_STEP` (the
  scene's time), query by component (`Orbit`, `Name`, the draw) and
  write with stores; `notes` spawns its sparks (a `Spark` component, so
  no entity ids are kept across steps: a `Spawn` placeholder is only
  good for its own step) and despawns them.
- `projects/<scene>/`: `enso.toml`, `config/engine.toml` (`modules =
  ["winit", "content", "render", "sim"]`, `[modules.sim] scene =
  "scenes/main.scene.toml"`, clear colour), `content/`. Compiled content
  goes to `projects/<scene>/target` (git-ignored).
- `scripts/textures.py`: writes the procedural textures (checker, tree,
  soft dot, ring) as PNGs, as enso-visual's harness made them in code.
  Standard library only. `textures.toml` sets `mips = false` to match.
- `tests/<scene>.rs` + `tests/common/mod.rs`: one test binary per scene
  (the asset and component registries are global per process), each
  rendering at t = 1.0 s, 640 × 360, compared with
  `examples/golden/<scene>.png` (tolerances as enso-visual's).

## Gotchas

- **Lights are scene entities** too (`[entity.Light]`): placed by their
  entity's transform (a directional one shines along its `-Z`, so
  `rotation_degrees` aims it). An entity can be both a lamp's bulb and
  its light. Only the first 16 reach shaders, directional first.

- **Camera and sky** are scene entities' components (`[entity.Camera]`,
  `[entity.Sky]`): game blocks write `Camera` (keeping the file's
  `target`), never `RenderSceneGlobals` (the sim writes it every step).
- **The images match the old enso-visual examples** (2026-12-03,
  within the tolerance), but `sprites`, 0.1% off: a few overlapping
  translucent dots drawn in another order. Moving things are where the
  step puts them (`PropagateTransforms` is late: no lag); new entities are placed
  at once (`World::place_new`).
- **The scene's time starts when the scene is made** (`SIM_STEP`), after
  content has loaded it and everything it names: write motion against
  `SIM_STEP`, not wall time.
- Not yet: `notes` doesn't listen to MIDI inputs (the enso-visual example
  did, inside its harness); MIDI should reach the engine as a module.
  Shader hot reload is the content workstream's to add.

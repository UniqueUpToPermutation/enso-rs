# Design: the renderer as blocks

**Status:** built (2026-12-03): every step of §7. *Built so far* says
where the build differs from the proposals below, which are kept as
written. The owner's decisions are under
*Decisions*; sections marked **Proposal** are the agent's; **Open** marks
questions for the owner. Continues [assets.md](assets.md) (its step 4,
the renderer's side, becomes this document) and replaces the
`Renderer`-trait parts of [render-delta.md](render-delta.md) §5.

**Owner's brief (2026-12-03):** the renderer and its subrenderers become
**blocks**, and okami-visual's examples test each block **in isolation**.
The code that decodes and compiles content moves into **okami-asset**;
okami-content keeps only the blocks around it. okami-visual depends on
okami-asset, so its examples load textures, shaders and the rest
directly, without the content machinery. Today's example scenes become
**engine examples** in a new crate.

## Decisions (owner)

V1. **The renderer and its subrenderers are blocks** in the render
    workstream.
V2. **okami-visual's examples test one block each**, in isolation (no
    engine, sim or content workstream): their scenes trimmed to that
    block, new golden images.
V3. **Today's example scenes move to `okami-examples`**, a new crate, as
    **engine examples**: the same scenes, run by the real engine (sim,
    render, content modules), each a **golden-image test** too.
V4. **The `Renderer` trait retires**, with its GPU-free fake,
    `create_*`/`destroy_*` and the typed IDs (`TextureId`, `MeshId`, ...).
    The blocks and their ports are the API.
V5. **Loading code moves to okami-asset:** the importers (decoding,
    compiling, KTX2, MSDF font atlases). okami-content keeps the blocks
    around it: the build graph, the manifest, `Load`/`Releases`, the
    module, the builder binary.
V6. **okami-visual depends on okami-asset**, and its examples load assets
    directly.
V7. **Every kind the renderer draws with is an asset** (follows from V4:
    no IDs left): textures and fonts (done), and now shaders, meshes,
    skeletons and materials (assets.md A12, pulled forward).

## Built so far

- **Step 1 (2026-12-03): importers in okami-asset** (`okami_asset::import`):
  `Importer`, `ContentError`, `ktx`, the texture and font importers, and
  `import::<I>()` (compile and load in memory). okami-content re-exports
  them and keeps `ImporterProperties` (editor descriptions) and its
  blocks.
- **Step 2 (2026-12-03): the new kinds** (§3, §4): `Shader` (+
  `ShaderImporter`, kind from TOML), `Mesh`, `Skeleton`, `Material` in
  okami-asset, with `Transform`, the vertex types and primitives, and
  `BlendMode` moved there from okami-visual (which re-exports them under
  their old names until step 3). `ContentPort::direct` and
  `made_in_code`; `import::params_for` (the TOML chain in one call). In
  content: the shader importer is built in, and the made-in-code kinds get
  an `Inserts<T>` loader and a `Releases<T>` block.
- **Step 3 (2026-12-03): okami-visual as blocks** (§1, §2): `Target`,
  `GpuUploader` and the backends, `Frame`, `SkyPass`, `MeshPass`,
  `SkinnedPass`, `SpritePass`, `TextPass`, `Compose`; `RenderBegin` and
  `RenderParallel` (with `Passes`, to leave passes out); the render
  workstream rebuilt on them. `Renderer`, `WgpuRenderer`, the IDs,
  `create_*`, `SceneQueries` and the old descriptors are gone; draw
  components hold `Resource`s. The six examples run on a hand-stepped
  render workstream, their assets mailed to the uploader as content would
  (`ContentPort::direct` for shaders, `made_in_code` for the rest): **all
  six golden images pass unchanged.** Differences from the proposal
  below: the GPU comes from `Target` (its `CONTEXT` output, made when the
  window's surface arrives, or at once offscreen), not a `GPU` tag; and
  `Target` is a Begin block, so the passes and `Compose` read one target
  per frame.
- **Step 4 (2026-12-03): one example per pass** (§5): `sky_pass`,
  `mesh_pass`, `skinned_pass`, `sprite_pass`, `text_pass`, each in a
  render workstream with only its pass (`Example::PASSES`). Named after
  their blocks, beside today's scenes, which move to okami-examples in
  step 5. New golden images, reviewed by the owner.
- **Step 5 (2026-12-03): okami-examples** (§5, scenes.md step 5): the six
  scenes as engine projects (`projects/<name>`: a scene file, materials,
  meshes, a skeleton, textures as PNGs, fonts, shaders) with game blocks
  in the sim; `cargo run -p okami-examples --example <name>`. Golden-tested
  headless: the project's content and sim modules, a render workstream
  drawing offscreen, stepped by hand on one thread at `fixed_dt` 1/60.
  Their images match the old ones (within the tolerance; `sprites` is
  0.1% off, overlapping translucent dots drawn in another order), once
  `PropagateTransforms` lost its step of lag (new golden images, for the
  owner to review). On the way:
  `Camera` and `Sky` became components, draw components read from scene
  files, `SkeletonImporter`, `World::place_new`. Not ported: `notes`'
  live MIDI input, and shader hot reload in the window. okami-visual's six
  scene examples are gone.
- **Step 6 (2026-12-03): docs.** okami-visual.md, okami-asset.md and
  okami-content.md checked against the code (paths, types, the
  `GpuUploader` rename); AGENTS.md's rules already describe the blocks
  (the `Renderer`-trait and private-subrenderer rules went in step 3);
  this document and assets.md marked built; decisions.
- **Since (2026-12-09): kinds split from passes**
  ([render-passes.md](render-passes.md), its step 1): each `*Pass` block
  below became a `*Prep` block listing its draws (`DrawList`, no
  camera, tags `*_DRAWS`), and `Compose` became `MainPass`, which binds
  its camera and replays them. §1's diagram is as first built.

## 1. The render workstream (Proposal)

```
render  (phased, with an ECS)
├─ begin     RenderBegin
│   ├─ await deltas  AwaitDeltas    (as now)                          ──▶ Out<RenderDelta>
│   ├─ target        Target         window surface or texture          ──▶ CONTEXT, TARGET  (as built)
│   └─ gpu uploader    GpuUploader      Loaded<T>, Release<T> per kind     ──▶ Out<DatabaseDelta<Backends>>
├─ parallel  EcsParallel<RenderParallel>
│   ├─ database load      applies both deltas, refreshes queries
│   ├─ frame         Frame          globals, camera, target size      ──▶ Out<FrameInfo>
│   ├─ sky           SkyPass        ┐
│   ├─ meshes        MeshPass       │ each: In<FrameInfo>, its queries, In<Assets<…Backend>>
│   ├─ skinned       SkinnedPass    │ ──▶ Out<Pass>: a recorded wgpu::RenderBundle
│   ├─ sprites       SpritePass     │ (run in parallel on the pool)
│   ├─ texts         TextPass       ┘
│   ├─ compose       Compose        In<Pass> ×5 in draw order → one render pass into
│   │                               the target (window or texture), submit, present
│   └─ database store
└─ end       Repeat
```

- **Passes record, Compose draws.** A pass block uploads what it needs
  (instance buffers) and records its draws into a `wgpu::RenderBundle`,
  which needs no encoder and no pass, so the five run in parallel.
  `Compose` executes them in draw order (sky, meshes, skinned, sprites,
  text) in one render pass: the frame is drawn as it is today.
- **Each pass is a block of its own**, usable alone: an example wires
  `Frame`, one pass and `Compose` (V2).
- **The target:** `Compose` draws into a window surface (as now) or a
  texture (headless, for golden images: okami-visual's examples and the
  engine examples alike).
- **The GPU** (device, queue) comes by mail (`OpenGpu`, tag `GPU`) to
  whoever needs it: `GpuUploader`, the passes, `Compose`. *(As built:
  from `Target`'s `CONTEXT` output instead; see Built so far, step 3.)*

## 2. Backends (Proposal)

`GpuUploader` turns `Loaded<T>` into a backend at the asset's key (the render
world's asset section, assets.md §6) and `Release<T>` into its removal:

| Asset | Backend | Notes |
|---|---|---|
| `Texture` | `TextureBackend { texture, view }` | a failed load: the shared **magenta/black checker** |
| `Font` | `FontBackend { atlas view, metrics }` | failed: no text drawn, logged |
| `Shader` | `ShaderBackend` (pipeline per kind, param layouts) | a compile error: logged, kept on the asset; the previous one keeps running |
| `Mesh`, `Skeleton` | buffers | |
| `Material` | `MaterialBackend` (bind group, uniforms) | made once its shader and textures have backends; remade when one changes |

- **Dependencies:** a material's front end holds `Resource<Shader>` and
  `Resource<Texture>`s, so its textures stay alive while it does. When a
  dependency's backend appears or changes, `GpuUploader` (re)builds the
  materials using it.
- **Draw components hold `Resource`s:** `MeshDraw { mesh: Resource<Mesh>,
  material: Resource<Material>, color }`, `TextDraw { font, material, .. }`,
  `SpriteDraw { material, .. }`, `SkinnedDraw { mesh, skeleton, material }`,
  `RenderSceneGlobals::sky: Option<Resource<Material>>`. `MaterialValues`
  is keyed by the material's `AssetKey`.
- A pass skips a draw whose backends aren't there yet (still loading).

## 3. New asset kinds (V7, Proposal)

In okami-asset, beside `Texture` and `Font`:

- **`Shader`**: front end = its `ShaderKind` (`mesh`, `skinned`, `sky`,
  `sprite`, `text`); data = the WGSL source. Importer: `.wgsl` files
  (`ShaderImporter`, compiled to `<file>.wgsl.shader`: kind and source as
  TOML); the kind from a TOML setting (`kind = "sprite"` in
  `shaders.toml` or `<file>.wgsl.toml`), **required**: no kind, no
  shader. The WGSL is checked by the renderer, not the importer. (A label
  is the path, from `Loaded`.)
- **`Mesh`**: front end = vertex and index counts, `skinned`, bounds
  (`min`, `max`); data = `MeshGeometry` (`Static(MeshData)` or
  `Skinned(SkinnedMeshData)`, with `check`). `Mesh::insert(registry,
  port, "gen:cube", MeshData::cube(1.0))`.
- **`Skeleton`**: front end = parents and rest pose (what animation
  needs; was `SkeletonDesc`), with `chain`, `check`, `model_space`;
  data = `SkeletonData { inverse_bind }`. `skeleton.insert(..)` fails if
  it doesn't check.
- **`Material`**: front end = `Resource<Shader>`, `Resource<Texture>`s,
  `BlendMode`, `double_sided`, defaults (`(name, ParamValue)`); data
  `()`. Made in code (`Material::new(shader).with_..().insert(..)`).
- Meshes, skeletons and materials have **no importer**: the content
  workstream gives each an `Inserts<T>` loader (passes inserts on; a load
  from a file fails) and a `Releases<T>` block.
- **`Transform`** moved to okami-asset (a skeleton's rest pose is made of
  them); okami-ecs implements `Component` for it (the orphan rule allows
  only okami-ecs or okami-asset to, and okami-asset can't depend on
  okami-ecs).

## 4. Loading without content (V5, V6, Proposal)

- **okami-asset gets the importers:** `Importer` (`Params`, `compile`,
  `load`), `TextureImporter`, `FontImporter`, the new `ShaderImporter`,
  `ktx`, `build_atlas`. okami-content re-uses them through the same trait;
  its blocks (`Defaults`, `Override`, `Compile`, `Load`, `Releases`) stay
  generic over it. Editor descriptions (`properties()`, which name
  `okami_protocol` types) stay in okami-content, as an extension trait.
- **A direct port:** `ContentPort::direct::<I>(root, loaded)` loads on the
  caller's thread, inside `registry.load`: the source file at
  `root/<path>`, with its TOML settings (`import::params_for`: the
  importer's defaults, each folder's config from `root` down, the file's
  own), compiled and loaded in memory; the resource is fulfilled (or
  failed) and the `Loaded<T>` handed to `loaded` (any `Fn`, say a
  backend inbox's sender). `ContentPort::made_in_code(loaded)` does the
  same for meshes, skeletons, materials. `registry.load(&port, path)`
  then works the same in an example as in the engine. Releases: the
  example's harness forwards `registry.take_released()` each frame.

## 5. Examples (V2, V3, Proposal)

- **okami-visual:** one example per pass block: `sky`, `static_mesh`,
  `skinned_mesh`, `sprites`, `text`. Each builds a small workstream
  (`GpuUploader`, `Frame`, its pass, `Compose`), loads its assets
  directly, and is golden-tested headless. **New golden images**, to be
  reviewed by the owner.
- **okami-examples:** today's six scenes (`notes`, `sky`, `sprites`,
  `static_mesh`, `tentacles`, `text`), each a small project (`okami.toml`,
  `config/`, `content/` with its textures, fonts, shaders) plus a module
  that fills its sim. Run with `cargo run -p okami-examples --example
  sprites`; golden-tested with the real runtime, a headless render
  target and a **fixed sim step** (a sim setting, so frames are
  reproducible). Their images should match today's examples' images
  closely; differences are reviewed, not assumed.

## 6. Answered (owner, 2026-12-03)

- **A shader's kind is a TOML setting** (`kind = "sprite"`, per file or
  folder), not a file-name convention.
- **No TOML materials yet:** materials are made in code.

## 7. Build order

1. **Importers into okami-asset** (V5): a move, behaviour unchanged;
   okami-content's blocks use them. Tests unchanged.
2. **New asset kinds** (V7): `Shader` (+ importer), `Mesh`, `Skeleton`,
   `Material`; `ContentPort::direct`.
3. **okami-visual as blocks** (V1, V4): backends and `GpuUploader`, `Frame`,
   the five passes, `Compose` (window and headless targets), the render
   workstream rebuilt on them; `Renderer`, IDs and `create_*` removed.
4. **okami-visual's examples** (V2): one per pass, new golden images.
5. **okami-examples** (V3): the six scenes on the engine, golden.
6. Docs: okami-visual.md, okami-asset.md, okami-content.md, AGENTS.md (the
   `Renderer`-trait and private-subrenderer rules rewritten), decisions.
   *(All six done, 2026-12-03.)*

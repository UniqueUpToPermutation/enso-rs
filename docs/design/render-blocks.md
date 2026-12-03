# Design: the renderer as blocks

**Status:** draft (2026-12-03). The owner's decisions are under
*Decisions*; sections marked **Proposal** are the agent's; **Open** marks
questions for the owner. Continues [assets.md](assets.md) (its step 4,
the renderer's side, becomes this document) and replaces the
`Renderer`-trait parts of [render-delta.md](render-delta.md) §5.

**Owner's brief (2026-12-03):** the renderer and its subrenderers become
**blocks**, and enso-visual's examples test each block **in isolation**.
The code that decodes and compiles content moves into **enso-asset**;
enso-content keeps only the blocks around it. enso-visual depends on
enso-asset, so its examples load textures, shaders and the rest
directly, without the content machinery. Today's example scenes become
**engine examples** in a new crate.

## Decisions (owner)

V1. **The renderer and its subrenderers are blocks** in the render
    workstream.
V2. **enso-visual's examples test one block each**, in isolation (no
    engine, sim or content workstream): their scenes trimmed to that
    block, new golden images.
V3. **Today's example scenes move to `enso-examples`**, a new crate, as
    **engine examples**: the same scenes, run by the real engine (sim,
    render, content modules), each a **golden-image test** too.
V4. **The `Renderer` trait retires**, with its GPU-free fake,
    `create_*`/`destroy_*` and the typed IDs (`TextureId`, `MeshId`, ...).
    The blocks and their ports are the API.
V5. **Loading code moves to enso-asset:** the importers (decoding,
    compiling, KTX2, MSDF font atlases). enso-content keeps the blocks
    around it: the build graph, the manifest, `Load`/`Releases`, the
    module, the builder binary.
V6. **enso-visual depends on enso-asset**, and its examples load assets
    directly.
V7. **Every kind the renderer draws with is an asset** (follows from V4:
    no IDs left): textures and fonts (done), and now shaders, meshes,
    skeletons and materials (assets.md A12, pulled forward).

## Built so far

- **Step 1 (2026-12-03): importers in enso-asset** (`enso_asset::import`):
  `Importer`, `ContentError`, `ktx`, the texture and font importers, and
  `import::<I>()` (compile and load in memory). enso-content re-exports
  them and keeps `ImporterProperties` (editor descriptions) and its
  blocks.

## 1. The render workstream (Proposal)

```
render  (phased, with an ECS)
├─ begin     RenderBegin
│   ├─ await deltas  AwaitDeltas    (as now)                          ──▶ Out<RenderDelta>
│   └─ gpu bridge    GpuBridge      Loaded<T>, Release<T> per kind     ──▶ Out<EcsDelta<Backends>>
├─ parallel  EcsParallel<RenderParallel>
│   ├─ ecs load      applies both deltas, refreshes queries
│   ├─ frame         Frame          globals, camera, target size      ──▶ Out<FrameInfo>
│   ├─ sky           SkyPass        ┐
│   ├─ meshes        MeshPass       │ each: In<FrameInfo>, its queries, In<Assets<…Backend>>
│   ├─ skinned       SkinnedPass    │ ──▶ Out<Pass>: a recorded wgpu::RenderBundle
│   ├─ sprites       SpritePass     │ (run in parallel on the pool)
│   ├─ texts         TextPass       ┘
│   ├─ compose       Compose        In<Pass> ×5 in draw order → one render pass into
│   │                               the target (window or texture), submit, present
│   └─ ecs store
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
  texture (headless, for golden images: enso-visual's examples and the
  engine examples alike).
- **The GPU** (device, queue) comes by mail (`OpenGpu`, tag `GPU`) to
  whoever needs it: `GpuBridge`, the passes, `Compose`.

## 2. Backends (Proposal)

`GpuBridge` turns `Loaded<T>` into a backend at the asset's key (the render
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
  dependency's backend appears or changes, `GpuBridge` (re)builds the
  materials using it.
- **Draw components hold `Resource`s:** `MeshDraw { mesh: Resource<Mesh>,
  material: Resource<Material>, color }`, `TextDraw { font, material, .. }`,
  `SpriteDraw { material, .. }`, `SkinnedDraw { mesh, skeleton, material }`,
  `RenderSceneGlobals::sky: Option<Resource<Material>>`. `MaterialValues`
  is keyed by the material's `AssetKey`.
- A pass skips a draw whose backends aren't there yet (still loading).

## 3. New asset kinds (V7, Proposal)

In enso-asset, beside `Texture` and `Font`:

- **`Shader`**: front end = its kind (`mesh`, `skinned`, `sky`, `sprite`,
  `text`) and label; data = the WGSL source. Importer: `.wgsl` files;
  the kind from a TOML setting (`kind = "sprite"`, per file or folder,
  like texture settings).
- **`Mesh`**, **`Skeleton`**: front ends = counts and bounds, joint names
  and rest pose; data = vertices and indices, inverse bind matrices.
  Made in code for now (`gen:cube`, `gen:sphere`); no file importer yet.
- **`Material`**: front end = `Resource<Shader>`, `Resource<Texture>`s,
  blend mode, parameter defaults; no data. Made in code (`insert`).

## 4. Loading without content (V5, V6, Proposal)

- **enso-asset gets the importers:** `Importer` (`Params`, `compile`,
  `load`), `TextureImporter`, `FontImporter`, the new `ShaderImporter`,
  `ktx`, `build_atlas`. enso-content re-uses them through the same trait;
  its blocks (`Defaults`, `Override`, `Compile`, `Load`, `Releases`) stay
  generic over it. Editor descriptions (`properties()`, which name
  `enso_protocol` types) stay in enso-content, as an extension trait.
- **A direct port:** `ContentPort::direct(loaded)` loads on the caller's
  thread (compile and load in memory, from a source file) and mails
  `Loaded<T>` straight to the backends' inbox. `registry.load(&port, path)`
  then works the same in an example as in the engine. Releases: the
  example's harness forwards `registry.take_released()` each frame.

## 5. Examples (V2, V3, Proposal)

- **enso-visual:** one example per pass block: `sky`, `static_mesh`,
  `skinned_mesh`, `sprites`, `text`. Each builds a small workstream
  (`GpuBridge`, `Frame`, its pass, `Compose`), loads its assets
  directly, and is golden-tested headless. **New golden images**, to be
  reviewed by the owner.
- **enso-examples:** today's six scenes (`notes`, `sky`, `sprites`,
  `static_mesh`, `tentacles`, `text`), each a small project (`enso.toml`,
  `config/`, `content/` with its textures, fonts, shaders) plus a module
  that fills its sim. Run with `cargo run -p enso-examples --example
  sprites`; golden-tested with the real runtime, a headless render
  target and a **fixed sim step** (a sim setting, so frames are
  reproducible). Their images should match today's examples' images
  closely; differences are reviewed, not assumed.

## 6. Open

- **A shader's kind:** a TOML setting (proposed), or a file-name
  convention (`water.sprite.wgsl`)?
- **Materials as files:** made in code for now; a TOML material format
  (shader path, texture paths, defaults) would let content describe
  them. Later?

## 7. Build order

1. **Importers into enso-asset** (V5): a move, behaviour unchanged;
   enso-content's blocks use them. Tests unchanged.
2. **New asset kinds** (V7): `Shader` (+ importer), `Mesh`, `Skeleton`,
   `Material`; `ContentPort::direct`.
3. **enso-visual as blocks** (V1, V4): backends and `GpuBridge`, `Frame`,
   the five passes, `Compose` (window and headless targets), the render
   workstream rebuilt on them; `Renderer`, IDs and `create_*` removed.
4. **enso-visual's examples** (V2): one per pass, new golden images.
5. **enso-examples** (V3): the six scenes on the engine, golden.
6. Docs: enso-visual.md, enso-asset.md, enso-content.md, AGENTS.md (the
   `Renderer`-trait and private-subrenderer rules rewritten), decisions.

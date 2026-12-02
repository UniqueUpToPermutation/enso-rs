# enso-visual internals

## Public API shape

`Renderer` is a **trait** (in `lib.rs`); `WgpuRenderer` implements it.
Callers need `use enso_visual::Renderer;` to call the methods. Code that
only builds scenes should take `&mut impl Renderer`; it then runs against
the GPU-free fake in `tests/renderer_trait.rs` too. The trait has an
associated `Target<'a>` (`RenderTarget` for wgpu, `()` for the fake), so
`render` doesn't name wgpu types. `TextureDesc::format` still does (a
`wgpu::TextureFormat`); replace it with an own enum before moving the
trait to `enso-core`.

```rust
let mut renderer = WgpuRenderer::new(gpu, surface_format);   // inherent: new, gpu, color_format

// Resources (trait methods): created up front, referred to by Copy IDs (never reused)
renderer.create_texture(&TextureDesc) -> Result<TextureId>
renderer.create_mesh(&MeshData) -> MeshId
renderer.create_mesh_shader(&ShaderDesc) -> Result<MeshShaderId>
renderer.update_mesh_shader(id, &ShaderDesc) -> Result<()>       // hot reload, same id
renderer.create_skinned_mesh(&SkinnedMeshData) -> SkinnedMeshId
renderer.create_skeleton(&SkeletonDesc) -> Result<SkeletonId>
renderer.create_skinned_shader(&ShaderDesc) -> Result<SkinnedShaderId>
renderer.update_skinned_shader(id, &ShaderDesc) -> Result<()>
renderer.create_material(&MaterialDesc::new(mesh_or_skinned_shader)) -> Result<MaterialId>
    // .with_param("base_color", Vec3::ONE) sets a `struct Material` default
renderer.create_font(&FontDesc::new("Noto Sans", &atlas)) -> Result<FontId>   // uploads a prebuilt MSDF atlas (enso-content)
renderer.create_text_shader(&ShaderDesc) -> Result<TextShaderId>
renderer.create_sprite_shader(&ShaderDesc) -> Result<SpriteShaderId>
renderer.update_sprite_shader(id, &ShaderDesc) -> Result<()>
renderer.update_text_shader(id, &ShaderDesc) -> Result<()>
renderer.create_sky_shader(&SkyShaderDesc) -> Result<SkyShaderId>
renderer.update_sky_shader(id, &SkyShaderDesc) -> Result<()>
renderer.destroy_*(id)

// Named parameters (see "Named parameters" below)
renderer.material_params(material) -> Option<&[ParamInfo]>       // list fields (GUI)
renderer.instance_params(material) -> Option<&[ParamInfo]>
renderer.material_param::<f32>(material, "decay") -> Result<Param<f32>>   // checked handle
renderer.instance_param::<f32>(material, "velocity") -> Result<Param<f32>>

// Per simulation tick: plain data
world.camera / world.time / world.clear_color
world.sky = Some(sky_material)          // a material of a sky shader; kept by clear()
world.draw_mesh(MeshDraw::new(mesh, material, transform)).with(velocity, 0.8).with(age, 0.1)
world.draw_skinned(SkinnedDraw::new(mesh, skeleton, material, transform), &pose).with(..)
world.draw_text(TextDraw::new(font, material, transform).with_size(0.5).with_align(TextAlign::Center), "C#").with(..)
world.draw_sprite(SpriteDraw::new(material, position).with_billboard(Billboard::Upright).with_anchor(Vec2::new(0.5, 0.0))).with(..)
world.set_param(material, decay, 2.5)

// Per display frame
renderer.render(RenderTarget, &world)          // one world per frame, drawn as is
```

Crate-root types shared by subrenderers: `ShaderDesc`, `BlendMode`,
`MaterialDesc`, `MaterialShader`, `MAX_TEXTURES`, `Transform`, `Camera`,
`Param`, `ParamType`, `ParamKind`, `ParamInfo`, `InstanceParams`.
Per-subrenderer contract types live in `static_mesh::`, `skinned_mesh::`, `sky::`.

## Files

| File | Role |
|---|---|
| `src/lib.rs` | Module list + `pub use` re-exports + **`pub trait Renderer`** (the interface, with its docs) |
| `src/renderer.rs` | `WgpuRenderer` (implements `Renderer`): globals, depth buffer, textures, materials, owns subrenderers, `render()`; inherent `new`/`gpu`/`color_format` |
| `src/subrenderer.rs` | `pub(crate)` `SubRenderer` trait (`prepare`, `draw`), `RenderContext`, `FrameData`, `DrawData` |
| `src/world.rs` | `RenderWorld` (material values, packed instance values + poses, `Span`), `InstanceParams` builder |
| `src/ids.rs` | `define_id!` macro: all resource ID types |
| `src/params.rs` | `Param<T>`/`ParamType`/`ParamKind`/`ParamInfo` (public); `ParamName` interning, `ParamValue`, `ParamLayout` (naga reflection, `pack`, `write`), `declares_struct` + tests |
| `src/shader.rs` | `GLOBALS_WGSL`, `ShaderDesc`, `BlendMode`, `compose()`, `compose_mesh()` (placeholder structs), `reflect_params()`, `capture_errors()`, `mesh_pipeline()` |
| `src/material.rs` + `material.wgsl` | `MaterialDesc` (`with_param` defaults)/`MaterialShader` (public), `MaterialStore` (per-material layout, packing, `relayout` on hot reload), group-1 WGSL |
| `src/instancing.rs` | `InstanceBatches`: sort by `BatchKey`, batch, instance vertex buffer + per-shader parameter segments (storage buffer, one bind group per segment) |
| `src/static_mesh/` | `MeshDraw`, `MeshData`/`Vertex`, `PRELUDE` (loc 0-2 vertex, 3-8 instance incl. `param_slot`, group 2 `instances`); private `StaticMeshRenderer` |
| `src/skinned_mesh/mod.rs` | `SkinnedDraw`, `PRELUDE` (loc 0-4 vertex, 5-11 instance, group 2 joints, group 3 `instances`) |
| `src/skinned_mesh/skeleton.rs` | `SkeletonDesc` (public, `chain()`), `Skeleton` (validation, inverse binds, skinning matrices) + tests |
| `src/skinned_mesh/geometry.rs` | `SkinnedVertex`, `SkinnedMeshData::tube` + tests |
| `src/skinned_mesh/renderer.rs` | Private `SkinnedMeshRenderer`: skinning matrices from poses, joint storage buffer, batching |
| `src/sky/` | `SkyShaderDesc`, `PRELUDE` (fixed `sky_vs_main` outputting `SkyIn { view_dir, uv, ndc }`); private `SkyRenderer` (draws `world.sky`'s material) |
| `src/text/mod.rs` | `FontDesc { label, atlas }`, `TextDraw`, `TextAlign`, `PRELUDE`; re-exports `enso_core::{FontAtlas, Glyph}` |
| `src/text/font.rs` | `FontLayout` (glyph metrics + line height, from a `FontAtlas`): `layout()` (lines, alignment, `?` fallback) + tests on a made-up font |
| `src/text/prelude.wgsl` | Text contract: `GlyphIn` (loc 0-8), `glyph_corner()`, `text_screen_distance/coverage/max_reach_px()`, groups 2 (font) and 3 (instances) |
| `src/text/renderer.rs` | Private `TextRenderer`: fonts (atlas texture + bind group), shaders, one instance per glyph, `draw(0..6, ..)` per batch |
| `src/sprite/mod.rs` | `SpriteDraw`, `Billboard { Fixed, Camera, Upright }`, `PRELUDE` |
| `src/sprite/prelude.wgsl` | Sprite contract: `SpriteIn` (loc 0-9), `sprite_corner()` (billboard maths), `camera_right/up/back()`, group 2 `instances` |
| `src/sprite/renderer.rs` | Private `SpriteRenderer`: one instance per sprite, batch key mesh slot `()`, `draw(0..6, ..)` |
| `src/offscreen.rs` | `OffscreenTarget`: render into a texture, `read_pixels` back to the CPU |
| `src/runtime.rs` | The `render` engine module (`register`, `RenderModule`, `RenderSettings`), its startup block `OpenGpu`, the `render` workstream (`workstream()`: Begin `AwaitMail` on tag `WORLD`, Work `Render` with the `surface` inbox, tag `SURFACE`), private `WindowOutput` (renderer + surface + present) |
| `tests/render_module.rs` | The module without a real window: startup fails without a window module or an open window, settings checked |
| `examples/common/mod.rs` | Example harness: `Example` trait, `Setup`, `Simulation`, shader hot reload, helpers |
| `examples/common/window.rs` | Interactive winit window + real-time loop (`common::run`) |
| `examples/common/golden.rs` | Headless golden-image test (`common::assert_golden`, test builds only) |
| `examples/golden/*.png` | Committed golden images, one per example |
| `examples/static_mesh.rs` | Cubes + wobbling sphere at a 20 Hz sim |
| `examples/sky.rs` | Gradient sky with a moving sun behind a ring of cubes |
| `examples/tentacles.rs` | Skinned tubes on joint chains, swaying with travelling waves |
| `examples/notes.rs` | Named parameters: keys struck by a melody (material + instance structs) and sparks (a second shader with a different `Instance` stride) |
| `examples/text.rs` | MSDF text: waving outlined title, subtitle, ring of note names lit by a playhead, over a sky |
| `examples/sprites.rs` | All three sprite modes from above: upright cut-out trees, camera-facing glowing orbs, a fixed ground decal (procedural textures) |
| `examples/fonts/` | Noto Sans Regular + its OFL licence (used by the text example and font tests) |
| `tests/examples_have_golden_tests.rs` | Guard: every example is registered as a golden test |

## The `render` engine module

`src/runtime.rs`; `enso_visual::register(&mut registry)` adds the kind.
Settings: `vsync` (`AutoVsync` / `AutoNoVsync`). No `rate`: it draws
when a world comes. No `clear_color`: that's the sim's (`[modules.sim]`,
see [enso-sim.md](enso-sim.md)), like everything in the world.

- **configure:** builds the workstream (root `Render`, whose `surface`
  inbox provides the `SURFACE` tag) and adds the startup block `OpenGpu`.
- **`OpenGpu` (startup workstream, entry thread, once):** requests the
  `WINDOW` tag (enso-engine's `window.rs`; the `winit` module provides
  it). `None` → `io.fail("no window to draw into ...")`. Otherwise makes
  the surface from the window's raw handles (on the main thread, which
  macOS requires), opens the GPU (`Gpu::new_blocking`, compatible with
  the surface; blocks once; no GPU → `io.fail`), sets
  `on_uncaptured_error` to log (wgpu's default panics), configures the
  surface (sRGB format preferred), and mails a `WindowSurface { gpu,
  surface: Arc, config, window }` through an outbox requesting
  `SURFACE`, then a first, empty (black) `RenderWorld` through
  an outbox requesting `WORLD` (so the window gets one frame without a
  sim).
- **The workstream** (`runtime::workstream()`, render thread,
  started after startup) is `Phased(AwaitMail, Render, Repeat)`:
  - **Begin, `AwaitMail<RenderWorld>`:** waits for a world mailed to tag
    `WORLD` (a sim's outbox requests it), **with no timeout: the thread
    parks until one comes** (owner, 2026-12-01: no redrawing unchanged
    frames; a resize shows the last frame until the next world); provides
    the newest as `LATEST_WORLD`; a
    replaced world is mailed back to whoever provides `DRAWN`, to refill
    (blocks.md decision 27). Interrupted at shutdown.
  - **Work, `Render::process`:** on a `WindowSurface`, builds the
    `WgpuRenderer`. Every step: reconfigure if `window.size()` changed,
    skip if 0×0 (minimised), acquire, `render` the newest world (or an
    nothing until one comes), present.
- `WindowOutput` fields drop surface before window. The window outlives
  the render thread anyway: the startup workstream's `WINDOW` port holds
  it until the runtime is dropped, after the threads are joined.
- Tested headless (`tests/render_module.rs`); drawing into a real window
  is checked by running a project (the template lists `render`) and
  looking at it: the clear colour fills the window.

## Example harness

`examples/common/` is included by each example with `mod common;`.
Cargo doesn't build it as an example because it is neither `examples/*.rs`
nor `examples/*/main.rs`. It owns logging, the winit window/surface, the
per-frame loop (`Simulation::step(time)`: `world.clear(); simulate`, then
render that world; time = wall clock, a stall counts as at most 0.25 s),
quit (Esc), and shader hot reload.

## Adding an example

1. `examples/<name>.rs`: implement `common::Example` (`TITLE`, optional
   `GOLDEN_TIME`, `init(&mut Setup)`, `simulate(time, &mut
   RenderWorld)`), and call `common::run::<MyExample>()` from `main`. Load
   shaders from `examples/shaders/` with `setup.mesh_shader(file, blend)`,
   `setup.skinned_shader(file, blend)` or `setup.sky_shader(file)` to get
   hot reload. Helpers: `checkerboard`, `hue`.
2. At the end of the file:
   ```rust
   #[cfg(test)]
   mod tests {
       #[test]
       fn matches_golden_image() {
           crate::common::assert_golden::<crate::MyExample>();
       }
   }
   ```
3. In `crates/enso-visual/Cargo.toml`: `[[example]] name = "<name>" test = true`.
   This makes `cargo test` build the example as a test binary too.
4. `cargo test -p enso-visual` fails ("no golden image yet") and writes
   `examples/golden/<name>.actual.png`. **Look at it** (agents: read the PNG),
   then `cargo xtask golden accept <name>` and commit the `.png`.

Note: `cargo test` builds the *test* version of an example; to launch the
window, build it with `cargo build -p enso-visual --example <name>` first.

## Golden-image tests

* `assert_golden` initialises the example exactly as the window does,
  simulates frames at `GOLDEN_FPS` (60) from 0 up to `GOLDEN_TIME` (time =
  `frame / GOLDEN_FPS`, exact), renders that last world at 640x360 into an
  `Rgba8UnormSrgb` `OffscreenTarget`, and compares with
  `examples/golden/<name>.png`.
* Tolerance: a pixel differs if any channel is off by more than 3; the
  test fails if more than 0.1% of pixels differ. Constants are at the top
  of `golden.rs`. Goldens were made on an RTX 5080 / Vulkan; another GPU
  may need a looser tolerance or its own goldens.
* On failure it writes `<name>.actual.png` and `<name>.diff.png` (red =
  differs over a dimmed golden; gitignored) and panics with stats. Stale
  outputs are deleted at the start of each run.
* Needs a GPU adapter; there is no skip if none is found.
* Review: `cargo xtask golden` writes `target/golden-report.html` (expected
  / actual / diff / hover-to-compare), opens it, and asks `[y/N/q]` per
  failure when run in a terminal. Non-interactive:
  `cargo xtask golden accept <name>|--all`, `cargo xtask golden clean`.
* Refactors that shouldn't change pixels: run the golden tests *before*
  accepting anything; all existing goldens must still pass.
* `xtask/` is a workspace binary crate; `.cargo/config.toml` defines the
  `cargo xtask` alias. It has no dependencies.

## Shader composition

The final WGSL is `GLOBALS_WGSL` + shared parts + subrenderer `PRELUDE` +
user source (`shader::compose(parts, source)`; mesh-like subrenderers use
`compose_mesh`, which also appends `struct Material { _unused: vec4<f32> }`
/ `struct Instance { .. }` placeholders when the user source doesn't
declare them, since the preludes bind both):

| Subrenderer | Parts | User writes |
|---|---|---|
| static mesh | `MATERIAL_WGSL`, `static_mesh::PRELUDE` | `vs_main(VertexIn, InstanceIn)`, `fs_main`; optional `struct Material`, `struct Instance` |
| skinned mesh | `MATERIAL_WGSL`, `skinned_mesh::PRELUDE` | `vs_main(SkinnedVertexIn, InstanceIn)`, `fs_main`; optional structs |
| sky | `MATERIAL_WGSL`, `sky::PRELUDE` (contains `sky_vs_main`) | `fs_main(SkyIn)`; optional `struct Material` |
| text | `MATERIAL_WGSL`, `text::PRELUDE` | `vs_main(@builtin(vertex_index) u32, GlyphIn)`, `fs_main`; optional structs |
| sprite | `MATERIAL_WGSL`, `sprite::PRELUDE` | `vs_main(@builtin(vertex_index) u32, SpriteIn)`, `fs_main`; optional structs |

Bind groups:

| Group | Static mesh | Skinned mesh | Sky | Text | Sprite |
|---|---|---|---|---|---|
| 0 | globals | globals | globals | globals | globals |
| 1 | material (uniform `Material` + sampler + 4 textures) | material | material | material | material |
| 2 | `instances: array<Instance>` (storage) | joint matrices (storage) | | font atlas + sampler + `FontInfo { px_range }` | `instances` |
| 3 | | `instances: array<Instance>` (storage) | | `instances` | |

Globals: `view_proj`, `inv_view_proj`, `view` (rows = camera right/up/back
in world space), `camera_position`, `resolution`, `time`, `delta_time`.

(Default `max_bind_groups` is 4: a new group needs care.)
Rust ↔ WGSL layouts must match byte for byte: `GlobalsUniform` ↔ `Globals`,
each `InstanceRaw` ↔ its `InstanceIn`, `Vertex`/`SkinnedVertex` ↔ vertex inputs.

Static and skinned shaders share `shader::mesh_pipeline` (triangle list,
CCW front faces, depth `Less`, blending per `BlendMode`, depth write only
when opaque).

Compile error line numbers refer to the *composed* source, offset by the
globals + parts length. Mapping them back to the user file is a known TODO.

## Frame flow (`WgpuRenderer::render`)

1. Camera, time and clear colour from the world; `delta_time` = this
   world's time minus the last rendered one's; write the globals uniform.
2. `MaterialStore::update_params`: per material, start from its default
   bytes, write each value the world set at its reflected offset, upload
   if the bytes changed.
3. `prepare()` on each subrenderer, in draw order:
   - **sky**: pick `world.sky`'s material if its shader is a sky shader
     (its knobs were already uploaded in step 2).
   - **static mesh**: skip draws whose material is missing or not a
     `Mesh` shader; pack the draw's `struct Instance` block
     (`ParamLayout::pack`, by name); push into `InstanceBatches`.
     `upload` sorts by `(blended, shader, material, mesh)`, merges batches,
     assigns each instance a `param_slot` within its shader's segment,
     lays segments out at `min_storage_buffer_offset_alignment`, uploads
     both buffers and creates one bind group per segment.
   - **skinned mesh**: as static, plus for each draw: run
     `Skeleton::skinning_matrices` on its pose (walk parents → model space → times
     inverse bind), append to one frame-wide `Vec<Mat4>`, and store its
     start index as the instance's `joint_offset`. Upload to the storage
     buffer (grows to the next power of two; bind group rebuilt).
4. Colour load op: if `SkyRenderer::covers_target()` (a valid sky is set
   and its shader source has no `discard`), `LoadOp::DontCare` (unsafe
   token; sound because the sky REPLACE-writes every pixel first);
   otherwise `Clear(clear_color)`. Depth is always cleared to 1.0.
   One render pass; `draw()` on each subrenderer in
   order: **sky first** (depth `Always`, no depth write), then static,
   then skinned meshes, then sprites, then **text** (blended, so last). Drawing the sky
   last at depth 1.0 would save overdraw but would paint over blended
   meshes (they don't write depth).
5. Submit. The caller presents.

## Frame semantics

- **No interpolation** (blocks.md decision 27): the sim steps once per
  frame and each frame draws one `RenderWorld` exactly as given. Removed
  2026-11-30 with the old `render(target, prev, curr, alpha)`, draw
  `key`s, and the lerping of draws, poses, parameters and the camera.
- Instance parameters: per field *name*; unset fields are 0.
- Skinned poses: *local* transforms per joint; missing trailing joints use
  the rest pose.
- Material parameters: set this frame → that value; else the default from
  `MaterialDesc::with_param` (or 0). Values are per frame, not
  persistent: set them every frame you want them.
- `world.sky` persists across `RenderWorld::clear()`; switching to another
  sky material is a cut (no crossfade).
- Sky view direction: computed per vertex (far-plane point via
  `inv_view_proj` minus the eye), *unnormalised*, and interpolated across
  the triangle by the GPU (exact for perspective cameras because the
  far-plane point is affine in screen position). Shaders must
  `normalize(in.view_dir)`.

## Named parameters

- A mesh-like shader may declare `struct Material` (per material,
  `material.<field>`) and `struct Instance` (per instance,
  `instance_data(i).<field>` in the vertex stage; pass to the fragment
  stage yourself). Fields: `f32`, `vec2/3/4<f32>`; names starting with `_`
  are padding (any type, never exposed). Anything else is a
  `RenderError::ShaderParams` at compile time.
- At shader creation the composed source is parsed again with
  `wgpu::naga` and the struct bound at group 1 (Material) and the
  instance group is read: names, kinds, byte offsets (naga applies WGSL's
  uniform/storage layout rules, e.g. `vec3` aligns to 16), and the struct
  size, which becomes the uniform buffer size or the storage array stride.
- `Param<T>` is an interned *name* + type marker, not an offset. Hot reload
  re-reflects; `MaterialStore::relayout` rebuilds buffers/bind groups if the
  size changed; handles keep working; values for vanished fields or a
  changed kind are ignored silently.
- `Renderer::material_param` / `instance_param` are provided trait methods
  built on `material_params` / `instance_params` (the field lists), so every
  implementation gets checked handles for free.
- The sky uses the same mechanism: `MaterialShader::Sky`, `struct Material`
  in the sky shader, `world.set_param(sky_material, ..)`.
  `instance_params` of a sky material is an empty list.

## Sprites and billboards

- `SpriteDraw`: transform, `size` (world units, times the transform's
  scale), `anchor` (0..1 pivot; (0.5, 0) for things standing on the
  ground), `spin` (in-plane radians), `uv_rect` (sprite-sheet frame), colour,
  `billboard`.
- `sprite_corner()` in the prelude builds the quad from `vertex_index`:
  - `Fixed` (0): `model * (offset, 0, 1)`: the transform's XY plane.
  - `Camera` (1): `center + camera_right * x + camera_up * y`, from the
    `view` matrix rows: screen-aligned (not "pointing at" the camera
    position, which would distort near the screen edges).
  - `Upright` (2): right = `cross(Y, horizontal direction to the camera)`,
    up = world Y; falls back to the camera's back direction when the camera
    is straight above.
  - Billboards use only the transform's position and per-axis scale
    (column lengths), not its rotation.
- Texture = material `texture0` (Repeat sampler: keep texture borders
  transparent). Cut-outs: `discard` + `BlendMode::Opaque` (depth-correct).
  Soft sprites: Alpha/Additive. **Blended sprites are not depth-sorted**
  (batches sort by shader/material; within a batch, submission order), so
  overlapping alpha sprites can composite out of order. Additive doesn't care.
- One shader file loaded with several blend modes gives several
  `SpriteShaderId`s (blend is per pipeline); the example does this.

## Text (MSDF)

- **The atlas is built ahead of time**, by enso-content's font importer
  (`enso_content::font`, see [enso-content.md](enso-content.md)): a
  `.ttf`/`.otf` in a project's `content/` compiles to a KTX2 atlas, loaded
  as an `enso_core::FontAtlas`. `create_font` only checks it
  (`FontAtlas::check` → `InvalidFont`) and uploads the pixels as
  `Rgba8Unorm` (linear, not sRGB); the renderer keeps the metrics for
  layout. Glyph metrics are in ems; `TextDraw::size` = world units per em.
  The `text` example builds its atlas at startup with
  `enso_content::font::build_atlas` (a dev-dependency), so its golden
  image checks the builder too.
- Encoding: pixel = distance/`range_px` + 0.5 (so `px_range` = full range).
  `text_screen_px_range` converts that to screen pixels via `fwidth(uv)`.
  **Outlines/glows must clamp to `text_max_reach_px(uv)`**: beyond the
  stored range distances saturate, and small or edge-on text would turn
  into solid boxes (this happened in the first render of the example).
- Layout: per frame, per draw, `FontLayout::layout` (lines on `\n`,
  alignment, `index` counts every char incl. spaces/newlines, missing → `?`).
  No kerning, no shaping, no wrapping. cosmic-text would be the upgrade.
- Each glyph is an instance (`GlyphRaw`) with no vertex buffer: 6 vertices
  from `vertex_index`. All glyphs of a draw get the same `Instance` block.
  Text pipelines are forced double-sided.
- Fonts with overlapping contours and debugging atlases: see
  [enso-content.md](enso-content.md#fonts).

## Skinning model

- `SkeletonDesc { parents, rest_pose }`: parents must precede children;
  the rest pose is local transforms. Inverse bind matrices are computed
  from it (`inverse(model_space(rest_pose))`), so drawing the rest pose
  yields identity skinning matrices (tested).
- Vertices: 4 joints (`u16`) + 4 weights (should sum to 1).
- Shader: `instance_model(i) * skin_matrix(v, i) * position`; normals the
  same with w = 0 (fine for rotations and uniform scale).
- A future glTF loader (enso-io) supplies explicit inverse bind matrices.
  `SkeletonDesc` may need an optional override field for them then.

## Adding a subrenderer

1. Create `src/<kind>/` with public contract types in `mod.rs`, a private
   `renderer.rs`, and `prelude.wgsl`.
2. Implement `SubRenderer` for it; bind globals at group 0 in `draw`.
   Mesh-like? Reuse `MATERIAL_WGSL` + `ctx.material_layout` (group 1),
   `shader::mesh_pipeline`, and `InstanceBatches`, and add a variant to
   `MaterialShader` (plus a check in `Renderer::create_material`).
3. Add a field to `WgpuRenderer`, construct it in `WgpuRenderer::new`, and
   add it to **both** subrenderer arrays in `render()` (prepare and draw),
   in draw order.
4. Add its section to `RenderWorld` (plain data, cleared in `clear()` if it
   is per-tick). Declare its `create_*`/`update_*`/`destroy_*` methods (with
   docs) on the `Renderer` trait in `lib.rs`, implement them in
   `impl Renderer for WgpuRenderer`, and add stubs to the fake in
   `tests/renderer_trait.rs`.
5. Add ID types in `ids.rs` and error variants in `error.rs` as needed.
6. Add an example (with golden test) that exercises it.

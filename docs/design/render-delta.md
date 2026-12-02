# Design: render frame deltas and the render ECS

**Status:** draft. The owner's decisions are under *Decisions*; sections
marked **Proposal** are the agent's; **Open** marks questions for the
owner. Changes blocks.md decision 27 (the sim mails a whole `RenderWorld`
each frame) and builds on [ecs.md](ecs.md).

**Owner's brief (2026-12-01):** `RenderWorld` becomes `RenderFrameDelta`,
which records **only what changed since the last frame**. The render
workstream gets an **ECS that stores everything internally**.

## Decisions so far (owner)

R1. **The sim sends `RenderFrameDelta`s**: only what changed since the
    previous frame. `RenderWorld` leaves the interface between sim and
    renderer.
R2. **The renderer keeps everything in an ECS** of its own.
R3. **The sim finds what changed through ECS change tracking**: the ECS
    records which components each step set or removed and which entities
    it despawned (a `Changed<T>` query filter, a list of removals).
R4. **Render applies a delta in its Begin, directly** into its world,
    before anything reads it: the frame drawn includes the delta it just
    received (no extra frame).
R5. **GPU resources travel in deltas as front-end descriptions**: an
    entity and its properties (a texture's width, height, format and
    pixels; a mesh's vertices; a shader's source; a material's shader,
    textures and parameters). The renderer creates the actual wgpu object
    and **keeps it in its ECS**, as a component of that entity. The sim
    never sees wgpu.
R6. **The renderer is retained**: it keeps GPU state per object and updates
    only what changed, instead of rebuilding everything every frame.
R7. **The render ECS is internal** to the renderer for now (2026-12-01):
    the renderer owns its world, so it stays usable and testable outside a
    workstream. Opening it to render blocks (custom passes) can come later.
R8. **Keys are a plain `RenderKey(u64)`** (2026-12-01), `From<Entity>`, so
    enso-visual doesn't depend on enso-ecs's types.
R9. **Errors are logged, kept and mailed out** (2026-12-01): a description
    that fails (a shader that doesn't compile) is logged, kept on its
    entity (the previous version keeps running), and mailed out under a
    tag (`RENDER_ERRORS`) for whoever listens (VS Code, the sim).
R10. **No resync** (2026-12-01; a `RESYNC` request was proposed, then
    dropped as unnecessary): the render workstream's inbox exists from
    the moment it's built, so the sim's first delta (the whole scene)
    waits there whichever starts first; and a rebuild of the render
    workstream **carries its renderer over** (block state), so its world
    is never lost.

## Consequences (not choices)

- **No delta may be skipped.** Today the renderer keeps the newest world
  and hands older ones back unread; with deltas that would lose changes.
  Render's Begin applies **every** delta that has arrived, in order, then
  the frame is drawn once (falling behind, it catches up in one frame).
- **Pacing stays as it is** (decision 27, `worlds`): n delta buffers
  circulate, cleared and returned after they're applied, so nothing
  allocates per frame once warm (big payloads, such as pixels, aside).
- **The first delta is the whole scene.** With change tracking, an entity
  spawned and given components counts as changed, so the sim's first
  frame naturally describes everything, and it's never needed again: it
  waits in the render inbox until applied, and a rebuilt renderer keeps
  its world (R10).
- **The renderer's public API changes**, and with it every example. The
  golden images are the guard: ported examples must produce the same
  pixels.

## 1. The shape

```
 sim workstream                                       render workstream
 ──────────────                                       ─────────────────
 Work: game blocks change the sim ECS
       extraction blocks: Changed<Transform>, ...
       → staged into this frame's delta
 End:  ECS store; Publish mails the delta ─── WORLD ──▶ Begin: every delta that came, in order:
                                                          apply to the render ECS (keys → entities)
                                                          realise resources: new/changed descriptions
                                                          → wgpu objects, as components
                                                          update retained per-object GPU data
            ◀── the delta, cleared ─────────── DRAWN ──┘
                                                        Work: draw from the render ECS
                                                        End:  Repeat
```

**Proposal: GPU work happens in Begin.** Writes from Work blocks to an ECS
are staged and land at End (ecs.md), so a mesh created in Work would be
drawable only next frame. Begin runs alone on the render thread, so it can
apply deltas and create and update GPU objects directly, with no staging.
Work then only reads (encodes the frame), which is what can later go wide
on the pool (one subrenderer's passes per task).

## 2. `RenderFrameDelta`

**Proposal.** Plain data (stays `Send`, no wgpu), keyed by **`RenderKey`**
(R8: a `u64`, made from the sim's `Entity`).

```rust
pub struct RenderFrameDelta {
    // Scene-wide, set only when changed.
    pub time: f64,                       // always: the frame's time
    pub camera: Option<Camera>,
    pub clear_color: Option<Vec4>,
    pub sky: Option<Option<RenderKey>>,  // a material key, or none

    // Resources (R5): descriptions, created/replaced or removed.
    pub textures: Changes<TextureDesc>,  // width, height, format, pixels
    pub meshes: Changes<MeshData>,
    pub skinned_meshes: Changes<SkinnedMeshData>,
    pub skeletons: Changes<SkeletonDesc>,
    pub shaders: Changes<ShaderSource>,  // kind (mesh, skinned, sprite, sky) + WGSL
    pub materials: Changes<MaterialDesc>,// shader key, texture keys, blend
    pub fonts: Changes<FontAtlas>,

    // Objects: components set or removed.
    pub transforms: Changes<Transform>,
    pub meshes_drawn: Changes<MeshInstance>,    // mesh key + material key
    pub skinned_drawn: Changes<SkinnedInstance>,// + skeleton key, pose
    pub sprites: Changes<Sprite>,
    pub texts: Changes<Text>,                   // font key, string, size, align
    pub material_params: Changes<ParamValues>,  // by name: "glow" = 0.5
    pub instance_params: Changes<ParamValues>,

    pub despawned: Vec<RenderKey>,              // everything of these keys
}

pub struct Changes<T> { pub set: Vec<(RenderKey, T)>, pub removed: Vec<RenderKey> }
```

- **Parameters go by name** (Proposal): the sim can't ask the renderer for
  typed `Param<T>` handles (they're resolved against compiled shaders on
  the render thread). The renderer resolves names when it applies the
  change, and only then (a change is rare; drawing is every frame).
- **Big payloads** (pixels, vertices) are owned by the delta. They only
  travel when they change.

## 3. The render ECS

**Proposal.** The renderer owns an `enso_ecs::World` (R7: internal) and a
map `RenderKey → Entity`.

- **Front-end components** (what deltas set): the descriptions and object
  components above, stored as they came.
- **Back-end components** (what the renderer makes from them): a texture
  entity gets `GpuTexture` (the wgpu texture and view), a mesh entity
  `GpuMesh` (vertex and index buffers), a shader entity `GpuShader` (the
  pipeline, or the compile error), a material entity `GpuMaterial` (bind
  group, uniform buffer); a drawn object gets `GpuInstance` (its slot in
  its batch's instance buffer).
- **Retained** (R6): applying a delta marks what changed (R3's tracking,
  in the render world too); realising walks only the changed entities: a
  new texture is created, a changed one rewritten, a removed one dropped;
  an object whose transform or parameters changed rewrites its instance
  slot, nothing else does. Instance buffers are kept per batch (shader +
  material), grown when full, with removed slots reused.
- **Errors never panic** (R9): a shader that doesn't compile keeps its
  previous version (as today); the error is logged, kept on the entity, and
  mailed out (`RENDER_ERRORS`).

## 4. Change tracking in the ECS (R3)

**Proposal** (enso-ecs):

- The world counts **steps** (ECS store increments it when it applies).
  Each component value records the step it was last **set** in.
- **`Changed<T>`**, a query term: matches entities whose `T` was set
  since **this query's previous refresh** (each query value remembers the
  step it last saw; ECS load refreshes it). Added counts as changed.
- **Removals**: the world keeps, per step, the entities whose `T` was
  removed and the entities despawned. A new pin type, **`In<Removed<T>>`**
  (fed by ECS load like a query), lists those since the pin's previous
  refresh. Kept for a few steps, then dropped.

The sim's extraction blocks then read `Query<(Transform, Changed<Transform>)>`
and `Removed<Transform>` and write the delta's `transforms` (a store-like
output that End's Publish collects into the delta).

## 5. The renderer's API

**Proposal.** `Renderer` becomes:

```rust
trait Renderer {
    type Target<'a>;
    /// Apply one frame's changes: front-end components into the render
    /// ECS, GPU objects created/updated for what changed. Errors are kept
    /// (and returned), never panicked on; the rest still applies.
    fn apply(&mut self, delta: &RenderFrameDelta) -> Vec<RenderError>;
    /// Draw the scene as it now is.
    fn render(&mut self, target: Self::Target<'_>);
    /// Introspection kept from today: a material's parameters, etc., by key.
    fn material_params(&self, material: RenderKey) -> Option<&[ParamInfo]>;
}
```

`create_*`/`destroy_*` and `RenderWorld` leave the public API (resources
arrive in deltas). The examples become "build the first delta, then per
frame a delta of what moved"; their golden images must not change.

## 6. Open questions

None blocking. Later: opening the render ECS to blocks (R7); a sim
workstream's extraction blocks for every render component (step 4 starts
with the scene-wide values).

## 7. Build order

1. **enso-ecs: change tracking**: the step counter, per-value change
   stamps, `Changed<T>`, `In<Removed<T>>`, despawn lists. Tests.
2. **enso-visual: the retained renderer**: `RenderFrameDelta`, `RenderKey`,
   the render ECS inside `WgpuRenderer`, `apply` (front-end → back-end,
   only what changed), `render` from the render ECS; the `Renderer` trait
   and its fake; every example ported, **golden images unchanged**.
3. **The render workstream**: Begin applies every delta that arrived, in
   order (a Begin that drains, replacing `AwaitMail`'s newest-only), then
   returns them cleared (`DRAWN`); Work renders, and keeps its renderer
   across rebuilds (R10). Errors mailed out (`RENDER_ERRORS`, R9).
4. **enso-sim**: `Publish` sends a `RenderFrameDelta` (time; clear colour
   once); extraction blocks from sim ECS components with `Changed<T>`.
5. Docs: blocks.md decision 27 updated, enso-visual.md, a decision entry.

Step 2 is the large one: a rewrite of how every subrenderer gets its
instances (from retained batches instead of a per-frame list).

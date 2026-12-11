# Design: assets by path

**Status:** built (2026-12-03): steps 1–3 here, step 4 as
[render-blocks.md](render-blocks.md). The owner's decisions are under
*Decisions*; sections marked **Proposal** are the agent's; **Open** marks
questions for the owner. Replaces R5 of [render-delta.md](render-delta.md)
(resources described on an entity) and builds on [ecs.md](ecs.md).

**Owner's brief (2026-12-02):** assets are identified by a **path**, not
an entity. The ECS gets a second section that maps **path → components**,
the way it maps entity → components.

**Owner's model (2026-12-03):** what the rest of the engine sees of an
asset is a **front-end struct** (a texture's format, width, height, depth,
mips, ...), handed out by a **global content registry**, wrapped in a
reference-counted `Resource<T>`, and loaded in the background. When the
last reference goes, content says so, and whoever keeps a backend for it
(the renderer's `GpuUploader`) unloads it.

## Decisions so far (owner)

A1. **Assets are identified by path**, not by entity (replaces
    render-delta.md R5's "an entity and its properties").
A2. **The world has an asset section**: path → components, next to
    entity → components.
A3. **One namespace for every asset** (2026-12-03): content files by
    their content path (`textures/a.png`), assets made in code under a
    prefix (`gen:cube`).
A4. **A front-end struct per kind of asset** (2026-12-03) holds
    everything public about it: for a texture its format, width, height,
    depth, mips, and so on. Not the data (pixels).
A5. **A global content registry, a singleton** (2026-12-03): any block, at
    any time, loads a resource by giving the registry a path and a **port
    to the importer's loader** in the content workstream. It returns the
    front-end struct wrapped in a **reference-counted `Resource<T>`**,
    straight away; the asset loads later.
A6. **A loaded flag** (2026-12-03): a `Resource` says whether its asset
    has actually loaded yet.
A7. **Content announces releases** (2026-12-03): a block in the content
    workstream sends a **`Release<T>`** message when a resource's last
    reference is gone.
A8. **The renderer keeps backends in its ECS**: a `TextureBackend`
    component (a `FontBackend`, ...) per resource, removed when its
    `Release<T>` comes.
A9. **`GpuUploader`** (2026-12-03), a block of the renderer, receives
    `Loaded<T>` and `Release<T>`, uploads to the GPU, and turns both into
    **ECS changes fed to database load at the beginning of the frame**.
A10. **Audio later**: samples and audio nodes keep their current scheme
    for now.
A11. **The renderer isn't woken for loads** (2026-12-03): a load that
    finishes while no delta comes is picked up by `GpuUploader` on the next
    frame, whenever that is.
A12. **Textures and fonts first** (2026-12-03): meshes, shaders and
    materials are handled later.
A13. **Hot reload later** (2026-12-03).
A14. **Failed loads are announced, never retried** (2026-12-03): a load
    that fails still sends `Loaded<T>`, carrying the error, to the
    interested parties; the renderer decides what to do (e.g. draw a
    default texture). Nothing loads it again.

## Why paths

A path means the same in every world (as an `Entity` now does too: one
allocator, scenes.md §4b), so a `Resource` can travel in a delta and the
renderer can find its backend by it with no map. A content rebuild could
replace an asset under the same path (hot reload), and content already
speaks paths (`LoadRequest { path }`).

## Built so far

- **Step 1 (2026-12-03): `okami-asset`** (see
  [okami-asset.md](../agents/okami-asset.md)): `Asset`, `Resource<T>`,
  `WeakResource<T>`, `AssetKey`, `LoadState`, the registry (`load`,
  `insert`, `get`, `is_alive`, `take_released`), `ContentPort`, the
  messages and their tags, `Texture`/`Font` front ends with their data.
  `ContentPort::from_engine` replaces §4's `okami_content::port`. Load
  requests carry a `WeakResource`. Not wired to content or the renderer
  yet.
- **Step 2 (2026-12-03): the asset section in okami-ecs** (see
  [okami-ecs.md](../agents/okami-ecs.md)): `AssetSet<T>`,
  `World::set_asset`/`asset`/`asset_mut`/`remove_asset`, change tracking
  and delta lists by key, `DatabaseDelta::set_asset`/`remove_asset`, pins
  `In<Assets<T>>` (one type per pin, read by key: §7's
  `AssetQuery<Q>` became this, as nothing needs several asset types
  joined) and `Out<AssetStore<T>>`. A Begin block's
  `Out<DatabaseDelta<S>>` with asset changes is applied before the step reads
  them (tested: GpuUploader's pattern).
- **Step 3 (2026-12-03): content** (see
  [okami-content.md](../agents/okami-content.md)): `Importer::Asset` is the
  front end (`okami_asset::Texture`, `Font`) and `load` gives `(front,
  data)`; the `Load<I>` block fills resources and mails `Loaded<T>`
  (failures included, A14); a `Releases<I>` block per kind mails
  `Release<T>`. Loaders are found by tag (`ContentPort::from_engine`), so
  §4's `okami_content::port` and the old `runtime::find` are gone. Load
  requests can't be lost: mailboxes are lossless (decisions.md,
  2026-12-03).
- **Step 4 (2026-12-03): the renderer's side**, grown into
  [render-blocks.md](render-blocks.md): `GpuUploader` and a backend per
  kind, draw components holding `Resource`s, every kind an asset (meshes,
  shaders and materials too, not only textures and fonts), no IDs or
  `create_*` left. Its docs pass (step 5 here) is render-blocks' step 6.

## 1. The shape

```
 any block (sim, ...)              content workstream                 render workstream
 ────────────────────              ──────────────────                 ─────────────────
 registry().load(&port, "a.png")
   → Resource<Texture> (pending)
   ── LoadRequest { key, path } ──▶ Load<texture>
                                     reads, fills the front end
                                     (flag: loaded)
                                     ── Loaded<Texture> { key, data } ──▶ Begin: GpuUploader
 draw components hold the                                                  uploads → TextureBackend
 Resource; the delta carries it ──────────────────────────────────────────▶ (asset section, at key)
                                                                          Parallel: database load applies
 last reference dropped                                                   the deltas, Render draws
   → registry's release queue ───▶ Release (block)                        (finds backends by key)
                                     ── Release<Texture> { key } ──────▶ GpuUploader removes the
                                                                          TextureBackend
```

## 2. Crates (Proposal)

`okami-visual` doesn't depend on `okami-content` and shouldn't need to.
A small new crate, **`okami-asset`** (depends on okami-block for
`MailSender` and `Tag`), holds what both sides share:

- `Resource<T>`, `AssetKey`, the `Asset` trait, `LoadState`;
- the registry and `registry()`;
- the front-end structs (`Texture`, `Font`) and their data types;
- the messages (`LoadRequest`, `Loaded<T>`, `Release<T>`) and their tags.

`okami-content` (importers, `Load`, `Release`) and `okami-visual`
(`GpuUploader`, backends) both depend on it. They connect **by tag**:
content's outboxes `provide` `LOADED_TEXTURE`, `RELEASE_TEXTURE`, ...;
`GpuUploader`'s inboxes `request` them. Neither names the other.

## 3. Front ends and `Resource<T>` (A4–A6)

```rust
/// A kind of asset: its front end (`Self`) and its data.
pub trait Asset: Send + Sync + 'static {
    /// What loading hands the backend side, once: a texture's pixels.
    type Data: Send + Sync + 'static;
    const KIND: &'static str;
}

/// A texture as everyone sees it. No pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Texture {
    pub format: TextureFormat,
    pub width: u32,
    pub height: u32,
    pub depth: u32,            // 1 for 2D
    pub mips: u32,
    pub dimension: TextureDimension,
}
impl Asset for Texture { type Data = TextureData; const KIND: &'static str = "texture"; }

/// Counted by path. Clone = an atomic increment.
pub struct Resource<T: Asset> { inner: Arc<Inner<T>> }

impl<T: Asset> Resource<T> {
    pub fn path(&self) -> &str;
    pub fn key(&self) -> AssetKey;
    pub fn state(&self) -> LoadState;     // Pending, Loaded, Failed
    pub fn is_loaded(&self) -> bool;
    /// The front end, once loaded.
    pub fn get(&self) -> Option<&T>;
    pub fn error(&self) -> Option<&str>;
}

/// The path alone, not counted: `Copy`. Keys the asset section.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct AssetKey { id: u32, generation: u32 }
```

- **The front end is filled once**, by content's `Load` block, before it
  mails `Loaded`: `Inner` holds a `OnceLock<T>` and an atomic state, so
  any thread may read it without a lock. (Hot reload would need it
  replaceable, see *Open*.)
- **The data isn't kept in the `Resource`.** It travels once, in
  `Loaded<T> { key, result: Result<Arc<T::Data>, Arc<str>> }`, to whoever
  builds a backend; once uploaded, nothing holds the pixels. A failed load
  sends the error instead (A14).
- **Draw components hold `Resource`s:** `SpriteDraw { texture:
  Resource<Texture>, ... }`. They become `Clone`, not `Copy`. They're still
  plain data: the `Arc` points at a path and a front end, not a GPU
  object.
- **Generations:** a path loaded again after its release gets a new
  `AssetKey` (same id, next generation), so a late message about the old
  one never touches the new one.

## 4. The registry (A5)

```rust
pub fn registry() -> &'static Registry;   // a LazyLock

impl Registry {
    /// The resource at `path`: the live one if any (no new request),
    /// else a new pending one, requested through `port`.
    pub fn load<T: Asset>(&self, port: &ContentPort<T>, path: &str) -> Resource<T>;
    /// An asset made in code (`gen:cube`): loaded at once; its data goes
    /// to the backends through the same port.
    pub fn insert<T: Asset>(&self, port: &ContentPort<T>, path: &str, front: T, data: T::Data) -> Resource<T>;
    pub fn is_alive(&self, key: AssetKey) -> bool;
}

/// A port to one importer's loader in the content workstream: a
/// `MailSender<LoadRequest>` (sends from anywhere, never blocks).
#[derive(Clone)]
pub struct ContentPort<T: Asset> { ... }
```

- **The port** comes from the engine (`okami_content::port::<Texture>(&engine)`,
  in `configure`) or, for a block, by tag (`ContentPort` is a
  `MailSender`, which `Engine::sender_tag` gives). The block keeps it and
  loads whenever it likes.
- **Inside:** path → `Weak<Inner>`, behind a mutex. `load` locks it (a
  lookup); cloning and dropping a `Resource` never do. When the last one
  drops, `Inner`'s `Drop` pushes `(kind, key)` onto the registry's
  **release queue** and removes the path's entry (unless it was revived
  meanwhile).
- **One registry, owned by content**, so there's no question of two
  workstreams owning one path.

## 5. Content's side (A7)

```
content  Content
├─ pace       Every
├─ texture    Load<texture>    requests (LoadRequest | Insert) ──▶ loaded: Loaded<Texture>   (tag LOADED_TEXTURE)
├─ font       Load<font>       ...                              ──▶ loaded: Loaded<Font>
└─ release    Release          drains the release queue        ──▶ Release<Texture> (tag RELEASE_TEXTURE), Release<Font>, ...
```

- **`Load<I>`** reads the compiled file, splits it into front end and
  data (`Importer::load(bytes) -> (I::Asset, Data)`), fills the
  resource's front end (flag: loaded), and mails `Loaded`. A failed load
  sets the flag to failed with its message and **still mails `Loaded`**,
  with the error (A14); it's never retried. A request whose resource is
  already released is skipped.
- **`Release`** (new) runs each step, drains the release queue, and mails
  a `Release<T> { key }` per kind (one outbox per importer, like the
  loaders).
- `Importer::Asset` becomes the front end (`Texture` instead of `Rgba8`)
  and gains its data (`TextureData`, the pixels per mip).

## 6. The renderer's side (A8, A9)

```
render  (phased, with an ECS)
├─ begin     RenderBegin
│   ├─ await deltas   AwaitDeltas   (as now)        ──▶ delta: Out<RenderDelta>
│   └─ gpu uploader     GpuUploader     Loaded<T>, Release<T> ──▶ gpu: Out<DatabaseDelta<GpuSet>>
├─ work      EcsWork<Render>
│   ├─ database load     applies both deltas, refreshes queries
│   ├─ Render       draws; In<AssetQuery<TextureBackend>> finds backends by key
│   └─ database store
└─ end       Repeat
```

- **`GpuUploader`** (Begin, the render thread):
  - `Loaded<Texture>`: if the key is still alive (`registry().is_alive`),
    create the wgpu texture, upload the data, and **set** a
    `TextureBackend { texture, view }` at the key in its delta. If the load
    failed, it logs the error and sets a backend sharing the renderer's
    **default texture** (Proposal: a small magenta/black checker, made
    once), so the draw still shows, visibly wrong.
  - `Release<Texture>`: **remove** the `TextureBackend` at the key.
  - The same for fonts (`FontBackend`), and later meshes, shaders,
    materials.
  - Its output is an `Out<DatabaseDelta<GpuSet>>` (`GpuSet = (TextureBackend,
    FontBackend, ...)`), left unlinked: **database load applies it at the
    beginning of the frame's Parallel phase**, before any query is refreshed,
    so a texture uploaded this frame is drawn this frame.
  - **The GPU device:** `OpenGpu` mails a `Gpu` to a new tag (`GPU`) as
    well as the surface. Until it comes, `GpuUploader` keeps `Loaded`
    messages pending (`#[state]`).
- **Backends live in the render world's asset section**, at the
  resource's key. `TextureBackend` holds wgpu handles, which are `Clone`
  (reference counted), so it fits in an `DatabaseDelta`. It never leaves the
  render workstream: the "no GPU handles in the scene" rule is about
  `RenderSet`, which only carries `Resource`s.
- **A draw whose backend isn't there yet** (still loading) is **skipped
  silently**, as missing resources are now. A failed one draws with the
  default (above).
- **Not woken for loads** (A11): Begin still parks only for deltas;
  `GpuUploader` takes whatever `Loaded`/`Release` mail has come each time
  it runs.
- **No backend outlives its use:** `Release` comes only after *every*
  reference is gone, including the render world's copies of the draw
  components (dropped when database load applies the delta that removed the
  last draw). So the renderer can't lose a texture it is still drawing.

## 7. The ECS's asset section (A2, Proposal)

```rust
impl World {
    pub fn set_asset<T: Component>(&mut self, key: AssetKey, value: T);
    pub fn asset<T: Component>(&self, key: AssetKey) -> Option<&T>;
    pub fn remove_asset<T: Component>(&mut self, key: AssetKey) -> Option<T>;
}
```

- Per type an `AssetSet<T>`: a hash index from `AssetKey` into a dense
  `Vec`. Assets are few; lookups happen per draw.
- **No spawn or despawn:** an asset exists while it has a component.
- **Keyed by `AssetKey`, which doesn't count.** If the section held
  `Resource`s, an asset would keep itself alive and never be released.
- **Pins**, picked up by database load and store like the entity ones (E2):
  `In<AssetQuery<Q>>` (the asset section at the start of the step),
  `Out<AssetStore<T>>` (staged set and remove).
- **Deltas:** `Changes<T>` gains an asset list (set or removed, by key);
  applying it needs no map. `DatabaseDelta::set_asset` and `remove_asset` fill
  it by hand (`GpuUploader`); watched sets collect it like the entity lists.
- `AssetKey` lives in okami-asset; okami-ecs depends on it, or takes a
  generic key. (Proposal: depend on it.)

## 8. What it replaces

- render-delta.md **R5** (resources as entity descriptions). **R6**
  (retained GPU state) is unchanged: backends are retained components.
- okami-visual's typed IDs (`TextureId`, `FontId`, ...),
  `Renderer::create_*` and `destroy_*`. The `Renderer` trait keeps
  `render(target, &Scene)`; `Scene` gains the asset queries it needs.
  (Superseded: render-blocks.md V4 retired the trait altogether; built
  2026-12-03.)
- `MaterialValues` moves onto the material, once materials are assets.
- Examples load from content or `insert` generated assets. **Golden
  images must not change.**

## 9. Open

None. Meshes, shaders, materials (A12) and hot reload (A13) come later:
materials will hold `Resource<Texture>`s in their front end, keeping their
textures alive; hot reload will need a replaceable front end (e.g.
`ArcSwap` instead of `OnceLock`).

## 10. Build order

1. **okami-asset:** `Asset`, `Resource<T>`, `AssetKey`, `LoadState`,
   the registry (load, insert, release queue, generations; no retries), `ContentPort`,
   messages and tags, `Texture`/`Font` front ends. Tests: counting,
   release, revival, loading from any thread.
2. **okami-ecs:** the asset section, `AssetQuery`, `AssetStore`, asset
   changes in `DatabaseDelta`. Tests.
3. **okami-content:** importers split front end and data; `Load` fills
   resources and mails `Loaded`; the `Release` block; `port::<T>()`.
4. *(Now [render-blocks.md](render-blocks.md), 2026-12-03: the renderer
   becomes blocks, every kind an asset, importers move to okami-asset.)*
   **okami-visual:** `GpuUploader`, `TextureBackend`/`FontBackend` (and the
   default texture for failed loads), draw components holding `Resource`s,
   typed IDs and `create_*` removed for textures and fonts (meshes,
   shaders, materials keep theirs for now); every example ported, **golden images
   unchanged**.
5. Docs: okami-ecs.md, okami-content.md, okami-visual.md, a decision entry.

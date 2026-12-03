# enso-asset

Implements step 1 of [design/assets.md](../design/assets.md): assets by
path. What the engine sees of an asset is a **front end** (`Texture`,
`Font`) in a reference-counted **`Resource<T>`**, from the global
**`registry()`**. Content (loading) and the renderer (backends) both
depend on this crate and find each other by its tags.

## Files

- `lib.rs`: crate docs, re-exports.
- `key.rs`: `AssetKey { id, generation }` (`Copy`, not counted): `id`
  names the path for the life of the process, `generation` counts its
  resources (a path loaded again after its release is the next one).
- `resource.rs`: `Asset` (front end → `Data`, `KIND`, tags `LOAD`,
  `LOADED`, `RELEASE`), `LoadState`, `Resource<T>` (`Arc<Inner<T>>`:
  key, path, atomic state, `OnceLock` front end and error; `get`,
  `state`, `is_loaded`, `error`; loaders call `fulfil`/`fail`, which
  settle once), `WeakResource<T>`. `Inner`'s `Drop` tells the registry.
- `registry.rs`: `registry()` (a `LazyLock`), `Registry` (`Arc<Shared>`;
  `new()` for tests): `load` (live resource, else a new one and a
  `LoadRequest::Load`), `insert` (generated: fulfilled at once,
  `LoadRequest::Insert` with the data; first wins), `get`, `is_alive`
  (key and generation), `take_released` (for content). One mutex over
  path entries and, per kind (`TypeId` → `Kind<T>`), the live map
  (id → generation + `Weak`) and the release queue.
- `message.rs`: `LoadRequest<T>` (`Load(weak)` / `Insert(weak, data)`),
  `Loaded<T> { key, path, result }` (sent for failures too), `Release<T>
  { key, path }`, `ContentPort<T>` (a `MailSender<LoadRequest<T>>`;
  `from_engine` finds the inbox providing `T::LOAD`; `dropped()`).
- `texture.rs`: `Texture` (format, dimension, width, height, depth,
  mips; `d2`, `level_size`, `level_bytes`), `TextureFormat`
  (`Rgba8Unorm`, `Rgba8UnormSrgb`), `TextureDimension`, `TextureData`
  (a buffer per mip; `check` against the front end).
- `font.rs`: `Font` (atlas size, `px_range`, `line_height`, glyphs;
  `split(FontAtlas)`, `atlas()` as a `Texture`, `check`), `FontData`.
- Tests: `tests/registry.rs` (a fake content loader in a one-block
  engine).

## Gotchas

- **Never drop a `Resource` while holding the registry's lock**: if it's
  the last, its `Drop` takes the lock (deadlock). The registry upgrades
  weak references under the lock only to return them.
- **The last drop happens on any thread** (the render thread, when ECS
  load applies a delta removing the last draw). It takes the registry's
  lock briefly; keep resources off the audio thread (assets.md A10).
- **Load requests are never lost:** mailboxes are lossless (the content
  workstream isn't real-time), so `ContentPort::dropped` stays 0. Don't
  call `load` from the audio thread: sending into a lossless inbox may
  allocate.
- **Equality is identity:** two `Resource`s are equal if they're the same
  resource, so a path released and loaded again is a different one.

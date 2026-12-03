# enso-ecs

Implements [design/ecs.md](../design/ecs.md) (first slice, E5, and the
deltas of E9–E11): any workstream may have an ECS; blocks reach it through
**query** and **store** ports that two blocks built last, **database load** and
**Database store**, connect, both in the **Parallel** phase. Worlds mirror each other
through **`DatabaseDelta<S>`**: what changed in a watched set of components,
made by database store and applied by database load. Rests on enso-block's late
blocks, port marks, order edges and `MergeMode::Drain`
([enso-block.md](enso-block.md#late-blocks-marks-and-drain)).

## Files

- `lib.rs`: crate docs (a full example, run as a doctest), `Component`
  (marker trait: `impl Component for X {}`; implemented here for
  `enso_asset::Transform`, which the orphan rule allows only here or in
  enso-asset), `Ecs` (`Arc<AtomicRefCell<World>>`:
  `world()`, `world_mut()`).
- `entity.rs`: `Entity` (index + generation; generation `u32::MAX` marks a
  **placeholder**, numbered from a process-wide atomic counter so parallel
  Parallel blocks never collide), `Entities` (generations, alive flags, free
  list; despawn bumps the generation, skipping `u32::MAX`).
- `storage.rs`: `SparseSet<T>` (pages of 1024 sparse slots made on first
  use, dense `entities` and `values`, swap-remove keeps them dense),
  `AnyStorage` (the world's type-erased map); `AssetSet<T>` (the asset
  section: `HashMap<AssetKey, slot>` into dense `keys` and `values`).
- **The asset section** ([design/assets.md](../design/assets.md) §7):
  components by `enso_asset::AssetKey` instead of entity.
  `World::{set_asset, asset, asset_mut, remove_asset, asset_storage}`; no
  spawn or despawn (despawning entities never touches it). Watches log
  asset keys per type too (`touch_asset`); `collect` turns them into the
  delta's asset lists; `apply_delta` applies them **before** the
  entity changes of the same type, by key (no map). Pins: `In<Assets<T>>`
  (`view().get(key)`, `iter()`; a `QueryKind` mark, so database load feeds it
  and database store runs after its readers) and `Out<AssetStore<T>>`
  (`set`/`remove` by key; a `StoreKind` mark, stage Write, never
  dropped).
- `world.rs`: `World` (spawn, despawn (removes from every storage), `get_mut` (direct changes),
  insert/remove/get, `storage::<T>()`, `entities()`, `dropped()`). **Change
  tracking**: `watch::<S>()` adds a `Watch` (per type of the set, a log of
  entities set or removed on; despawns of entities that had one of them);
  `insert`, `remove` (if something was removed) and `get_mut` (whether or
  not you change it) log; `collect(&mut DatabaseDelta<S>)` turns the logs into
  a delta (repeats removed, first-change order kept; values cloned as they
  are now) and empties them; a fresh watch's first collect holds every
  value instead. **Mirroring**: `apply_delta(&mut DatabaseDelta<S>)` moves the
  values in (emptying the delta), mapping the sender's entities through an
  `EntityMap` per set kept *in the world* (so a rebuilt workstream keeps
  it); `mirrored::<S>(source)` looks one up.
- `delta.rs`: `ComponentSet` (tuples of 1–12 `Component + Clone`; `Columns`
  = a tuple of `Changes<T>`; hidden erased helpers `collect`/`apply`/...,
  `Logs` = a watch's entity and asset-key logs),
  `Changes<T>` (ordered set/remove lists: entities, and assets by key;
  `len` counts entity changes, `assets_len` asset ones, `is_empty` both),
  `DatabaseDelta::{set_asset, remove_asset}` by hand, `DatabaseDelta<S>` (`changes::<T>()`,
  `set`/`remove`/`despawn` by hand, `append` (later after earlier),
  `clear`, `is_empty`; `Clone`, so it can be mailed). `Merge` supports
  `Single`/`Drain` (drain = append). `Marked` carries `DeltaInfo { port,
  set, watch, collect, apply }`: one mark for both directions.
- `query.rs`: `Term` (a component `T` = required `&T`; `Option<T>`;
  `With<T>`/`Without<T>` filters; possible because `Component` is ours:
  the blanket impls don't overlap), `QueryData` (tuples of 1–8 terms;
  `candidates` = the smallest required set), `Query<Q>` (the pin's value:
  the ECS handle + matching entities, refreshed by database load, or by hand
  with `refresh_from(&ecs)` outside a workstream; capacity kept), `QueryView` (`query.view()` borrows the world: `iter()`, `get()`).
  `Marked for Query<Q>` carries `QueryInfo { port: PortType, refresh }`.
- `store.rs`: `Store<T>` (`set`, `remove`), `Spawn` (`spawn()` → a
  placeholder), `Despawn`; `Merge` supporting only `Single`/`Drain` (copy
  is a no-op: never used). `Marked` carries `StoreInfo { port, stage,
  apply }`; stages Spawn < Write < Despawn. `Resolve` maps this step's
  placeholders to real entities.
- `blocks.rs`: `DatabaseLoad`, `DatabaseStore` (late blocks, scope Tree, filtering
  pins by `Unlinked::phase`), `EcsWork<W>` (children `main`, `database store`,
  `database load`, in that registration order; `r.order(load, store)`),
  `phased(ecs, begin, work, end)` = `Phased<B, EcsWork<W>, E>`.
- Tests: `tests/ecs.rs`.

## How a step goes

1. **Begin** (the workstream's thread): may write an `Out<DatabaseDelta<S>>`
   (e.g. the render workstream joins the deltas it was mailed).
2. **Database load** (Parallel, first of the blocks using the world): its
   `DatabaseDelta` inputs (`Drain`) take every writer's delta; it applies them
   (world borrowed mutably), then `refresh`es each `Query<Q>` output
   (shared borrow). Every block with a query pin runs after it (a link).
3. **Parallel** blocks (on the pool if pooled): read `io.read(query).view()`
   (many threads may hold shared borrows) and write their
   `Store`/`Spawn`/`Despawn` outputs. Blocks with no ECS pin run whenever
   they like, alongside load and store.
4. **Database store** (Parallel, last of the blocks using the world): after every
   writer (links), every query reader and load (**order edges**, no data).
   Its inputs (`Drain`) take every writer's buffer, in the writers'
   execution order. With the world borrowed mutably it applies them by
   stage: spawns (placeholder → entity), writes (`insert` / `remove`; for
   a placeholder not spawned this step, or a dead entity: dropped and
   counted), despawns (last, so a despawned entity's writes vanish with
   it; not counted). Then it `collect`s each `DatabaseDelta<S>` output.
5. **End**: may take the delta (`#[input(take)] In<DatabaseDelta<S>>`) and mail
   it; `Io::replace` hands database store an emptied one to fill next.

**Which pins they pick up** (unlinked only, one port per type):

| Pin | Phase | Block |
|---|---|---|
| `In<Query<Q>>` | Parallel | load (output); store runs after its block |
| `Out<Store<T>>`, `Out<Spawn>`, `Out<Despawn>` | Parallel | store (input, `Drain`) |
| `Out<DatabaseDelta<S>>` | Begin, Parallel | load (input, `Drain`): applied before the queries |
| `In<DatabaseDelta<S>>` | Parallel, End | store (output): what changed this step; store `watch`es `S` when built, and stops watching sets no pin asks for any more |

## Gotchas

- **Database store registers before database load** (children order): late blocks
  see only *still unlinked* pins, and store must see the query pins (to
  order itself after their blocks) before load links them.
- **A cycle:** a Parallel block that both reads a query and takes a delta from
  Database store would have to run before store and after it (`Cycle` at
  build). Consume deltas in End.
- **Changes are logged until collected.** Nobody collecting a watched set
  means its logs grow: collect every step (database store does).
- **Components owning memory** (`Vec`, `String`, `HashMap`) are cloned
  into a delta when they change: an allocation each time. Plain values
  don't allocate once a delta's columns are warm.
- **A delta's entities are the sender's.** Applying spawns a local entity
  the first time a source entity appears; removing every watched
  component keeps it (only a despawn removes it).
- **One port per type** (E6): database load and store group unlinked pins by
  `TypeId`; a port's key is the full type name (stable across builds), its
  label **the names of the pins it's linked to** (owner, 2026-12-02:
  `globals`; `meshes, sprites` when blocks name theirs differently;
  `named_after`), so the graph reads like the blocks. Labels may repeat
  within database load or store; keys don't.
- **Hand-linked or tag-linked pins are left alone** (E8): late blocks only
  see interfaces still unlinked after links and tags.
- **A query pin without an ECS** (no database load in the workstream) keeps its
  default: an empty `Query`.
- **The world can't be borrowed mutably while a `QueryView` lives**
  (`AtomicRefCell` panics). Blocks drop their views when `process` returns;
  don't keep one in block state.
- **Draining** means a store output can't also be read by another block
  (`SharedTake` at build): give the other reader its own query instead.
- `Store<T>` needs no `Clone` (merging only ever moves).

# enso-ecs

Implements [design/ecs.md](../design/ecs.md) (first slice, E5): any
workstream may have an ECS; blocks reach it through **query** and
**store** ports that two blocks built last, **ECS load** and **ECS
store**, connect. Rests on enso-block's late blocks, port marks and
`MergeMode::Drain` ([enso-block.md](enso-block.md#late-blocks-marks-and-drain)).

## Files

- `lib.rs`: crate docs (a full example, run as a doctest), `Component`
  (marker trait: `impl Component for X {}`), `Ecs` (`Arc<AtomicRefCell<World>>`:
  `world()`, `world_mut()`).
- `entity.rs`: `Entity` (index + generation; generation `u32::MAX` marks a
  **placeholder**, numbered from a process-wide atomic counter so parallel
  Work blocks never collide), `Entities` (generations, alive flags, free
  list; despawn bumps the generation, skipping `u32::MAX`).
- `storage.rs`: `SparseSet<T>` (pages of 1024 sparse slots made on first
  use, dense `entities` and `values`, swap-remove keeps them dense),
  `AnyStorage` (the world's type-erased map).
- `world.rs`: `World` (spawn, despawn (removes from every storage),
  insert/remove/get, `storage::<T>()`, `entities()`, `dropped()`).
- `query.rs`: `Term` (a component `T` = required `&T`; `Option<T>`;
  `With<T>`/`Without<T>` filters; possible because `Component` is ours:
  the blanket impls don't overlap), `QueryData` (tuples of 1–8 terms;
  `candidates` = the smallest required set), `Query<Q>` (the pin's value:
  the ECS handle + matching entities, refreshed by ECS load, capacity
  kept), `QueryView` (`query.view()` borrows the world: `iter()`, `get()`).
  `Marked for Query<Q>` carries `QueryInfo { port: PortType, refresh }`.
- `store.rs`: `Store<T>` (`set`, `remove`), `Spawn` (`spawn()` → a
  placeholder), `Despawn`; `Merge` supporting only `Single`/`Drain` (copy
  is a no-op: never used). `Marked` carries `StoreInfo { port, stage,
  apply }`; stages Spawn < Write < Despawn. `Resolve` maps this step's
  placeholders to real entities.
- `blocks.rs`: `EcsLoad`, `EcsStore` (late blocks, scope Work), `EcsBegin<B>`
  (`main` then `ecs load`), `EcsEnd<E>` (`ecs store` then `main`), `phased()`.
- Tests: `tests/ecs.rs`.

## How a step goes

1. **ECS load** (last block of Begin): for each output, `refresh` (erased)
   recomputes its `Query<Q>`'s matches from the world (shared borrow).
2. **Work** (on the pool if pooled): blocks read `io.read(query).view()`
   (many threads may hold shared borrows of the world) and write their
   `Store`/`Spawn`/`Despawn` outputs.
3. **ECS store** (first block of End): its inputs (`MergeMode::Drain`)
   take every writer's buffer, in the writers' execution order, before it
   runs. Then, with the world borrowed mutably (nothing else holds it:
   Work is done), it applies inputs sorted by stage: spawns (placeholder →
   entity), writes (`insert` / `remove`; for a placeholder not spawned this
   step, or a dead entity: dropped and counted), despawns (last, so a
   despawned entity's writes this step vanish with it; not counted).

## Gotchas

- **One port per type** (E6): ECS load groups unlinked query pins by
  `TypeId`; its port key is the full type name (stable across builds), its
  label the short one (`Query<(Position, Velocity)>`).
- **Hand-linked or tag-linked pins are left alone** (E8): late blocks only
  see interfaces still unlinked after links and tags.
- **A query pin without an ECS** (no ECS load in the workstream) keeps its
  default: an empty `Query`.
- **The world can't be borrowed mutably while a `QueryView` lives**
  (`AtomicRefCell` panics). Blocks drop their views when `process` returns;
  don't keep one in block state.
- **Draining** means a store output can't also be read by another block
  (`SharedTake` at build): give the other reader its own query instead.
- `Store<T>` needs no `Clone` (merging only ever moves).

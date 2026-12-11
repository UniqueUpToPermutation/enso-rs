# Design: the ECS

**Status:** first slice implemented (2026-12-01); load and store moved
into Parallel, and deltas between worlds added (2026-12-02, E9–E11): `crates/okami-ecs`, on
okami-block's late blocks (see [okami-ecs.md](../agents/okami-ecs.md)). The
owner's model is recorded under *Decisions*; sections marked **Proposal**
were the agent's, accepted with the build; **Open** marks questions left. Builds on [blocks.md](blocks.md) §8 (decisions 11, 16–21),
which this refines; nothing there is reversed.

**Owner's brief (2026-12-01):** Any workstream can ask for an ECS (many
won't). The ECS works through two special blocks, **database load** and **database
store**. They are built **last**, because they search the Parallel block for
**unlinked pins** of an ECS *query* type or an ECS *store* type: every
unlinked query pin type becomes an **output of database load**, and every
unlinked store pin type becomes an **input of database store**.

## Decisions so far (owner)

E1. **Any workstream may have an ECS**, its own. Most won't.
E2. **Database load and database store** are special blocks, **built after the rest
    of the tree**: they look in the Parallel block for unlinked pins of query
    and store types. Each unlinked **query** pin type becomes an output of
    Database load (linked to those pins); each unlinked **store** pin type
    becomes an input of database store (linked from them).
E3. **Sparse sets** store components (one per component type), behind the
    query API so the storage can change.
E4. **Components are Rust types** (`Send + Sync + 'static`). Their fields
    show in VS Code through `#[derive(Describe)]`, as ports' do.
E5. **First slice: the ECS core only**: entities, components, queries,
    stores, database load/store, tests. Nothing connected to rendering yet.
E6. **One pin per type** (2026-12-01): database load has one output per
    distinct query type, shared by every pin asking for it (refreshed
    once); database store has one input per distinct store type, fanning in
    every writer.
E7. **A workstream asks for an ECS in code** (owner, 2026-12-01; first
    decided as a module setting, `ecs = true`, then changed): the module
    that builds the workstream decides.
E8. **"Built last" means after explicit links and tags** (2026-12-01): a
    query or store pin that something links, by hand or by tag, is left
    alone; database load and store take only what is still unlinked.
E9. **Database load and database store run in the Parallel phase** (owner, 2026-12-02;
    replaces "load at the end of Begin, store at the start of End"):
    either may be heavy, and Parallel runs on the pool. Load runs before every
    block reading a query, store after every block reading or writing the
    world.
E10. **`DatabaseDelta`: a generic delta between worlds** (owner, 2026-12-02;
    replaces the render-specific `RenderFrameDelta`): what changed in a
    watched **set of components**, renderer-agnostic, so the audio
    workstream can reuse it. **Database store outputs** deltas for the sets
    asked for (unlinked `In<DatabaseDelta<S>>` pins).
E11. **Database load has an input for `DatabaseDelta`s**, applied before the queries
    are refreshed (owner, 2026-12-02): the receiving side of E10, in Parallel.

Carried over from blocks.md: blocks read the world **as of the start of
the step** (20); writes are **staged** and merged at the end of the step
(11), **last write wins** (16); entities spawned in a step get
**placeholder IDs** (21); **our own ECS** (17); queries are **declared at
registration** (18), which E2 makes literal: a query *is* a declared pin.

## 1. The shape

```
 workstream root (Phased, with an ECS)
 ├── begin             the workstream's own (pacing, waiting, receiving deltas)
 ├── work (EcsWork)
 │   ├── main          blocks with In<Query<…>> and Out<Store<…>> pins
 │   ├── database store     built last; one input per store type, from every
 │   │                 writer; one output per DatabaseDelta set asked for
 │   └── database load      built last; one input per DatabaseDelta set written;
 │                     one output per query type Parallel asks for
 └── end               the workstream's own (SHOULD_LOOP, publishing, ...)
```

One step: **load** (apply incoming deltas, then refresh the queries from
the world) → the **Parallel** blocks (on the pool, as parallel as the links
allow; every block reads the same unchanged world) → **store** (apply
every staged change, in a fixed order; make outgoing deltas) → the next
step's load sees them. Load and store are Parallel blocks too (E9): links put
load before the query readers; **order edges** (okami-block, no data) put
store after the readers and after load. Blocks that don't touch the ECS
run alongside them.

```rust
#[derive(Ports, Default)]
struct Move {
    #[input(requests = DT)]
    dt: In<f32>,
    /// Every entity with a Position and a Velocity (read-only: the world
    /// as of the start of the step).
    #[input]
    movers: In<Query<(Position, Velocity)>>,
    /// New positions, applied at the end of the step.
    #[output]
    moved: Out<Store<Position>>,
}

impl Block for Move {
    fn process(&mut self, io: &Io) {
        let dt = *io.read(self.dt);
        let movers = io.read(self.movers);
        let mut moved = io.write(self.moved);
        // `view()` borrows the world for reading (any pool thread may).
        for (entity, (position, velocity)) in movers.view().iter() {
            moved.set(entity, Position(position.0 + velocity.0 * dt));
        }
    }
}
```

Nothing is linked by hand: `movers` and `moved` are unlinked, so database
load and database store pick them up. A block may still link a query or store
pin explicitly (e.g. to filter or combine before storing); only unlinked
ones go to the ECS.

## 2. Pins

**Proposal** (built). Queries are **read-only** (decision 20: everyone
reads the start-of-step world), so a query names component *types*, not
`&`/`&mut`. A component is any `Send + Sync + 'static` type marked with
`impl Component for X {}`: the marker is what lets `Option<T>`, `With<T>`
and `Without<T>` sit next to plain types in a query.

| Pin | Value | Use |
|---|---|---|
| `In<Query<Q>>` | the entities matching `Q`, as of the start of the step | `view().iter()` → `(Entity, (&A, &B, ...))`; `view().get(entity)`; `len()`, `entities()` |
| `Out<Store<T>>` | staged writes of component `T` | `set(entity, value)` (add or replace), `remove(entity)` |
| `Out<Spawn>` | staged new entities | `spawn() -> Entity` (a placeholder, usable in any `Store` this step) |
| `Out<Despawn>` | staged removals | `despawn(entity)` |

`Q` is a tuple of component types with optional filters: `(A, B)`,
`(A, Option<B>)`, `(A, With<B>)`, `(A, Without<B>)`. Each distinct `Q` is
a distinct pin type, and so a distinct output of database load.

**Per type, not per pin** (E6): database load gets one output per distinct
query type, fanned out to every pin asking for it (one refresh, shared);
Database store gets one input per distinct store type, fanning in every
writer.

## 3. Building: blocks built last

**Proposal: a generic mechanism in okami-block, the ECS on top of it**
(decision 1: blocks stay domain-agnostic).

- **Late blocks.** A block can be added as *late*: it registers after the
  rest of the tree has registered, linked and resolved its tags, and
  gets a list of the tree's **still-unlinked** interfaces (in a given
  subtree: here Parallel) whose value type carries a given **marker**. It
  declares its ports from that list, and is linked to them. Then the
  tree compiles as usual. (Decision 9 already lets registration depend on
  configuration; this lets it depend on the rest of the tree.)
- **Markers.** A port's value type can carry erased operations, found at
  registration the way `Describe` is today (autoref specialization in the
  derive): `Query<Q>` carries "make an output of my type, and refresh it
  from a world"; `Store<T>` carries "make a merging input of my type, and
  apply it to a world". Database load and store never name `Q` or `T`; they
  use these.
- **Order** (E8). Explicit links, then tags, then late blocks. A query
  pin something links (by hand or tag) is left alone.
- **Errors.** A query or store pin outside Parallel is left unlinked (a
  warning, like an unresolved tag). An ECS on a real-time workstream is a
  build error (load and store allocate).

**Draining fan-in** (*Proposal*, okami-block). A store pin's buffer must be
empty at the start of each step, and copying every writer's buffer into
Database store would waste the work. So database store's inputs **drain** their
sources: the merge takes each writer's buffer (leaving it empty, capacity
kept), in the writers' execution order. That is `Io::take` (decision 32)
generalised to fan-in: a new merge mode, `Drain`, that only the input's
own block may use and that forbids any other reader of those outputs.

## 4. The world

**Proposal.**

- **`Ecs`**: the world, shared by database load and database store of one
  workstream (an `Arc`, made when the workstream is built). Load only
  reads it; store is its only writer and runs when nothing else does (End,
  after Parallel), so a checked borrow (`AtomicRefCell`) is enough: no locks.
- **Entities** are generational indices (`u32` index + `u32` generation),
  so a stale `Entity` is recognised, not confused with a new one.
  **Placeholders** (decision 21) have a flag bit and a per-step number
  from an atomic counter in the `Ecs` (Parallel blocks spawn in parallel).
  A placeholder is in no query (it isn't in the world yet); store maps
  each to a real entity when it applies.
- **Storage** (E3): per component type, a sparse set: a paged sparse
  array (entity index → dense slot) and dense arrays of entities and
  values. Insert, remove and lookup are O(1); a query iterates the
  smallest of its sets and checks the others.
- **Query values.** database load's outputs hold a handle to the world plus
  the list of matching entities, refreshed each step (capacity reused: no
  allocation once warm). Iterating borrows the world's storage for
  reading, from any pool thread.

## 5. Applying staged changes

**Proposal.** database store applies, in this order:

1. **Spawn**: every placeholder becomes a real entity (in spawn order).
2. **Set and remove**, per component type, in the order the writers ran
   (execution order, deterministic for a given graph). Within one writer,
   in the order it staged them. **Last write wins** (decision 16).
3. **Despawn**: last, so a despawned entity's other changes are dropped.

Writes to entities that no longer exist are dropped and counted (shown in
VS Code later), never a panic (nothing on the live path may panic).

## 6. Asking for an ECS

In code (E7), by the module that builds the workstream:

```rust
// The common case: a paced workstream (Every, work, Repeat) with an ECS.
let (id, ecs) = cx.add_paced_with_ecs("life", Life::default(), 60.0)?;
ecs.world_mut().spawn();          // set the world up before it runs

// A workstream built by hand: database load and database store in Parallel, around it.
let ecs = Ecs::new();
let root = okami_ecs::phased(&ecs, begin, work, end);
cx.add_workstream("sim", Workstream::build(root)?, Schedule::Thread)?;
```

Each call makes a separate `Ecs`: every workstream has its own (E1).
**Open:** an ECS on a real-time workstream isn't rejected yet (database load
and store allocate); don't build one with `build_realtime`.

## 6a. Deltas between worlds (E10, E11)

```rust
pub type RenderSet = (Transform, MeshDraw, /* ... */ RenderSceneGlobals);

// Sending: End takes what database store collected this step, and mails it.
#[input(take)] changes: In<DatabaseDelta<RenderSet>>,
// Receiving: Begin hands database load what came; it's applied before the queries.
#[output] delta: Out<DatabaseDelta<RenderSet>>,
```

- **The world tracks changes** for each watched set: `insert`, `remove`
  and `get_mut` log the entity under the component's type, `despawn` logs
  entities that had one of the set's types. `World::collect` turns the
  logs into a delta (each entity once, in first-change order, with its
  value as it is now, or a removal) and empties them. **A new watch's
  first delta holds every value**, so the receiver gets the whole set.
- **Entities keep their ids** (owner, 2026-12-03; scenes.md §4b): one
  allocator serves every world in the process, so the receiver holds the
  sender's entity under the same `Entity` (adopted on its first change);
  a despawn drops it there.
- **Applied in order, deltas mirror the set exactly**, so none may be
  skipped; several are joined with `append` (later after earlier).
- **No allocation once warm** but for values that own memory (they're
  cloned when they change): applying empties a delta, keeping its memory,
  so deltas circulate (mailed, applied, returned, refilled with
  `Io::replace`).
- Changes the receiver makes to mirrored components aren't sent back:
  deltas flow one way per set.

## 7. What it doesn't do yet

- GPU resources described in the sim (render-delta.md R5): later. (The
  render workstream's ECS mirrors the sim's scene through deltas, and its
  `Render` block queries it.)
- Singletons/resources (global data such as a camera): for now, a
  component on a well-known entity.
- Change *queries* (`Changed<T>` as a query term, for blocks): later; the
  world's change tracking serves deltas only. Events, relations: later.
  Hierarchies: built, see [scenes.md](scenes.md) §4.
- Inspecting the world in VS Code (entities and their components): later;
  the ECS's *data flow* already shows, as database load/store's links (order
  edges don't show yet).

## 8. Build order (first slice, E5)

1. **okami-block:** late blocks (register after link and tags, from the
   unlinked interfaces with a marker), port markers in the derive, the
   `Drain` merge mode. Tests with a toy marker.
2. **`okami-ecs`** (new crate, on okami-block): `Entity`, placeholders,
   sparse-set storage, `Query` (with `Option`/`With`/`Without`), `Store`,
   `Spawn`, `Despawn`, `Ecs`, database load and store, and the way a
   workstream asks for one (§6). Tests: queries see the start-of-step
   world; parallel writers merge last-wins in execution order; placeholders
   resolve; despawn drops later sets; buffers drain; a query pin linked by
   hand is left alone.
3. **okami-engine:** `Configure::add_paced_with_ecs` (E7: in code). Test: a
   module asking for one gets database load and store; others don't.
4. Docs: blocks.md §8 points here; a decision-log entry.

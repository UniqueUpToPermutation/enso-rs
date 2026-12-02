# Design: the ECS

**Status:** first slice implemented (2026-12-01): `crates/enso-ecs`, on
enso-block's late blocks (see [enso-ecs.md](../agents/enso-ecs.md)). The
owner's model is recorded under *Decisions*; sections marked **Proposal**
were the agent's, accepted with the build; **Open** marks questions left. Builds on [blocks.md](blocks.md) §8 (decisions 11, 16–21),
which this refines; nothing there is reversed.

**Owner's brief (2026-12-01):** Any workstream can ask for an ECS (many
won't). The ECS works through two special blocks, **ECS load** and **ECS
store**. They are built **last**, because they search the Work block for
**unlinked pins** of an ECS *query* type or an ECS *store* type: every
unlinked query pin type becomes an **output of ECS load**, and every
unlinked store pin type becomes an **input of ECS store**.

## Decisions so far (owner)

E1. **Any workstream may have an ECS**, its own. Most won't.
E2. **ECS load and ECS store** are special blocks, **built after the rest
    of the tree**: they look in the Work block for unlinked pins of query
    and store types. Each unlinked **query** pin type becomes an output of
    ECS load (linked to those pins); each unlinked **store** pin type
    becomes an input of ECS store (linked from them).
E3. **Sparse sets** store components (one per component type), behind the
    query API so the storage can change.
E4. **Components are Rust types** (`Send + Sync + 'static`). Their fields
    show in VS Code through `#[derive(Describe)]`, as ports' do.
E5. **First slice: the ECS core only**: entities, components, queries,
    stores, ECS load/store, tests. Nothing connected to rendering yet.
E6. **One pin per type** (2026-12-01): ECS load has one output per
    distinct query type, shared by every pin asking for it (refreshed
    once); ECS store has one input per distinct store type, fanning in
    every writer.
E7. **A workstream asks for an ECS in code** (owner, 2026-12-01; first
    decided as a module setting, `ecs = true`, then changed): the module
    that builds the workstream decides.
E8. **"Built last" means after explicit links and tags** (2026-12-01): a
    query or store pin that something links, by hand or by tag, is left
    alone; ECS load and store take only what is still unlinked.

Carried over from blocks.md: blocks read the world **as of the start of
the step** (20); writes are **staged** and merged at the end of the step
(11), **last write wins** (16); entities spawned in a step get
**placeholder IDs** (21); **our own ECS** (17); queries are **declared at
registration** (18), which E2 makes literal: a query *is* a declared pin.

## 1. The shape

```
 workstream root (Phased, with an ECS)
 ├── begin
 │   ├── the workstream's own Begin (pacing, waiting, ...)
 │   └── ecs load      built last; one output per query type Work asks for
 ├── work              blocks with In<Query<…>> and Out<Store<…>> pins
 └── end
     ├── ecs store     built last; one input per store type, from every writer
     └── the workstream's own End (SHOULD_LOOP, publishing, ...)
```

One step: **load** (refresh the queries from the world, which hasn't
changed since the last store) → **Work** (on the pool, as parallel as the
links allow; every block reads the same unchanged world) → **store**
(apply every staged change, in a fixed order) → the next step's load sees
them.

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

Nothing is linked by hand: `movers` and `moved` are unlinked, so ECS
load and ECS store pick them up. A block may still link a query or store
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
a distinct pin type, and so a distinct output of ECS load.

**Per type, not per pin** (E6): ECS load gets one output per distinct
query type, fanned out to every pin asking for it (one refresh, shared);
ECS store gets one input per distinct store type, fanning in every
writer.

## 3. Building: blocks built last

**Proposal: a generic mechanism in enso-block, the ECS on top of it**
(decision 1: blocks stay domain-agnostic).

- **Late blocks.** A block can be added as *late*: it registers after the
  rest of the tree has registered, linked and resolved its tags, and
  gets a list of the tree's **still-unlinked** interfaces (in a given
  subtree: here Work) whose value type carries a given **marker**. It
  declares its ports from that list, and is linked to them. Then the
  tree compiles as usual. (Decision 9 already lets registration depend on
  configuration; this lets it depend on the rest of the tree.)
- **Markers.** A port's value type can carry erased operations, found at
  registration the way `Describe` is today (autoref specialization in the
  derive): `Query<Q>` carries "make an output of my type, and refresh it
  from a world"; `Store<T>` carries "make a merging input of my type, and
  apply it to a world". ECS load and store never name `Q` or `T`; they
  use these.
- **Order** (E8). Explicit links, then tags, then late blocks. A query
  pin something links (by hand or tag) is left alone.
- **Errors.** A query or store pin outside Work is left unlinked (a
  warning, like an unresolved tag). An ECS on a real-time workstream is a
  build error (load and store allocate).

**Draining fan-in** (*Proposal*, enso-block). A store pin's buffer must be
empty at the start of each step, and copying every writer's buffer into
ECS store would waste the work. So ECS store's inputs **drain** their
sources: the merge takes each writer's buffer (leaving it empty, capacity
kept), in the writers' execution order. That is `Io::take` (decision 32)
generalised to fan-in: a new merge mode, `Drain`, that only the input's
own block may use and that forbids any other reader of those outputs.

## 4. The world

**Proposal.**

- **`Ecs`**: the world, shared by ECS load and ECS store of one
  workstream (an `Arc`, made when the workstream is built). Load only
  reads it; store is its only writer and runs when nothing else does (End,
  after Work), so a checked borrow (`AtomicRefCell`) is enough: no locks.
- **Entities** are generational indices (`u32` index + `u32` generation),
  so a stale `Entity` is recognised, not confused with a new one.
  **Placeholders** (decision 21) have a flag bit and a per-step number
  from an atomic counter in the `Ecs` (Work blocks spawn in parallel).
  A placeholder is in no query (it isn't in the world yet); store maps
  each to a real entity when it applies.
- **Storage** (E3): per component type, a sparse set: a paged sparse
  array (entity index → dense slot) and dense arrays of entities and
  values. Insert, remove and lookup are O(1); a query iterates the
  smallest of its sets and checks the others.
- **Query values.** ECS load's outputs hold a handle to the world plus
  the list of matching entities, refreshed each step (capacity reused: no
  allocation once warm). Iterating borrows the world's storage for
  reading, from any pool thread.

## 5. Applying staged changes

**Proposal.** ECS store applies, in this order:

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

// A workstream built by hand: ECS load at the end of Begin, ECS store
// at the start of End.
let ecs = Ecs::new();
let root = enso_ecs::phased(&ecs, begin, work, end);
cx.add_workstream("sim", Workstream::build(root)?, Schedule::Thread)?;
```

Each call makes a separate `Ecs`: every workstream has its own (E1).
**Open:** an ECS on a real-time workstream isn't rejected yet (ECS load
and store allocate); don't build one with `build_realtime`.

## 7. What it doesn't do yet

- Rendering extraction (a Work block turning components into the
  `RenderWorld`), and getting GPU resources into the sim: later steps.
- Singletons/resources (global data such as a camera): for now, a
  component on a well-known entity.
- Change detection, events, relations, hierarchies: later.
- Inspecting the world in VS Code (entities and their components): later;
  the ECS's *data flow* already shows, as ECS load/store's links.

## 8. Build order (first slice, E5)

1. **enso-block:** late blocks (register after link and tags, from the
   unlinked interfaces with a marker), port markers in the derive, the
   `Drain` merge mode. Tests with a toy marker.
2. **`enso-ecs`** (new crate, on enso-block): `Entity`, placeholders,
   sparse-set storage, `Query` (with `Option`/`With`/`Without`), `Store`,
   `Spawn`, `Despawn`, `Ecs`, ECS load and store, and the way a
   workstream asks for one (§6). Tests: queries see the start-of-step
   world; parallel writers merge last-wins in execution order; placeholders
   resolve; despawn drops later sets; buffers drain; a query pin linked by
   hand is left alone.
3. **enso-engine:** `Configure::add_paced_with_ecs` (E7: in code). Test: a
   module asking for one gets ECS load and store; others don't.
4. Docs: blocks.md §8 points here; a decision-log entry.

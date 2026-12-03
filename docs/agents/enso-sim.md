# enso-sim

The simulation workstream (design: [blocks.md §8](../design/blocks.md#8-simulation-and-the-ecs),
decision 27, [render-delta.md](../design/render-delta.md),
[ecs.md](../design/ecs.md) E9–E11). It steps the world (an ECS, holding
the scene as `RenderSet` components) and mails a `RenderDelta` (what
changed in the scene since its previous one, made by its database store) to
the render workstream each step, and runs its next step while that one is
drawn. **For now nothing moves:** the only Parallel block is the clock, so
the first delta carries the scene's entity (globals, with the clear
colour, and material values) and every later one only the time.

## Files

- `lib.rs`: crate docs (the pipeline diagram), `WORKSTREAM = "sim"`,
  `SimStep { index, dt, time }` (`Describe`), the tags `SIM_STEP` and
  `EMPTY_RENDER_DELTA` (Begin → End), `register`.
- `lib.rs`'s `EMPTY_RENDER_DELTA` is `Tag<Option<RenderDelta>>`: an emptied delta
  from Begin for End to hand database store.
- `blocks.rs`: `workstream(&SimSettings)` (a new ECS) /
  `workstream_with(&settings, &ecs)` = `enso_ecs::phased(ecs, SimBegin,
  SimParallel, Publish)` (`SimRoot`); `SimParallel` is a container with
  children `work` (`SimWork`) and `scenes` (`enso_ecs::SceneBridge`:
  `Loaded<Scene>`/`Release<Scene>` → `SceneBackend`s in the asset
  section; its tags go unmatched without content, a warning). Makes the scene entity (`RenderSceneGlobals` with the
  settings' clear colour, `MaterialValues`) if the ECS has none, else sets
  its clear colour. The three blocks.
- `module.rs`: `SimSettings` (`deltas`, serde alias `worlds` for old
  configs; `max_dt`, `clear_color`; `check()`: 2 ≤ `deltas` ≤
  `enso_visual::runtime::DELTA_CAPACITY`), `SimModule` (adds the
  workstream on `Schedule::Thread`).
- `tests/sim.rs`: the sim on a thread with the test standing in for the
  renderer (listening on `Publish`'s outbox by handle, returning deltas
  through `engine.sender_tag(DRAWN)`), and one test with the real render
  Begin (`AwaitDeltas`), database load applying into an ECS, and a stand-in
  Parallel querying the scene's time.
  `tests/module.rs`: registration, settings errors, a runtime that starts
  and shuts down.

## How deltas circulate

n = `deltas` (default 2, at least 2) deltas exist; the sim runs at most
n − 1 steps ahead of the renderer.

1. **`SimBegin` (Begin)** owns the `DRAWN` inbox (capacity n) and a
   pool of returned deltas (`#[state]`, so a rebuild loses none).
   - Steps 0..n: no wait; outputs `None` on `empty_render_delta` (tag
     `EMPTY_RENDER_DELTA`).
   - After that: if the pool is empty, `Io::wait(drawn, None)` parks the
     thread until the renderer returns one (or the workstream is
     interrupted: it outputs `None` and returns). Outputs the delta.
   - Then measures `dt` since the previous step's start (**after** the
     wait, so time counts from when the step really starts), clamped to
     `max_dt`; the first step's is 0. `time` is the sum of the `dt`s.
   - **At most n − 1 deltas come back:** the render Begin
     (`AwaitDeltas`) takes every delta that comes but keeps the newest
     until the next arrives, returning the one it held. That's why n = 1
     can't work. (The render module used to send a first delta of its
     own, which came back too and had to be dropped here; since
     2026-12-02 its first step simply doesn't wait.)
2. **Parallel:** database load (queries); `SceneBridge` (scene
   backends); **`SimWork`**, the clock: reads
   `SIM_STEP` and `Query<(RenderSceneGlobals,)>` (`globals`), stores
   `RenderSceneGlobals` with the step's time (output `globals` too: field
   `set_globals`, labelled like the input it updates); database store applies it, then collects what changed in
   `RenderSet` into its output for `Publish` (it watches `RenderSet` from
   the moment it's built; the first delta holds the whole scene).
3. **`Publish` (End):** `#[input(take)] render_changes: In<RenderDelta>`
   (unlinked: database store fills it) and `#[input(take, requests =
   EMPTY_RENDER_DELTA)] empty_render_delta`. With an emptied delta from Begin: **`io.replace(render_changes,
   emptied)`** takes the full one and gives database store the emptied one to
   fill next step (no allocation). `None` while it has made fewer than n:
   `io.take(render_changes)` (database store makes a new one next step; counted,
   `#[state]`). `None` after that: Begin was interrupted, publish nothing.
   Sends it on its `render_delta` outbox (requests `FRAME_DELTA`). Provides `SHOULD_LOOP
   = true`.

## Gotchas

- **Deltas are never skipped or duplicated:** each holds changes no other
  has. The render inbox never drops one (mailboxes are lossless), so
  `deltas` has no upper bound.
- **No renderer, no progress:** without the `render` module nothing
  returns deltas, so after n steps the sim parks until shutdown (the
  build warns that `FRAME_DELTA` has no receiver). Fine for now; a
  headless sim would need a timeout or its own pacing.
- **Outside listeners:** `Engine::listen_tag` finds outboxes that
  *provide* a tag; `Publish`'s outbox *requests* `FRAME_DELTA`, so tests
  and tools listen by handle or ID (`end/render_delta`).
- **The clear colour is the sim's** (`[modules.sim] clear_color`, on the
  scene entity); without a sim, the render module's one frame is black.
- **A returned delta is refilled the step after it comes back:** database
  store fills the delta Publish handed it the step before. Only the
  buffer waits; each step's changes go out in that step.
- **Game blocks go in Parallel, next to `SimWork`** (children of
  `SimParallel`, scenes.md step 4): anything they give a
  `RenderSet` component (with stores) reaches the renderer by itself.
- enso-engine can't host this module (enso-visual depends on it, and the
  sim needs `RenderSet`), hence the crate.

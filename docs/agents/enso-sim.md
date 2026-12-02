# enso-sim

The simulation workstream (design: [blocks.md §8](../design/blocks.md#8-simulation-and-the-ecs),
decision 27). It steps the world and mails a `RenderWorld` to the render
workstream each step, and runs its next step while that one is drawn.
**For now the frame is empty:** Work does nothing until the ECS arrives,
so each world carries only the time and clear colour.

## Files

- `lib.rs`: crate docs (the pipeline diagram), `WORKSTREAM = "sim"`,
  `SimStep { index, dt, time }` (`Describe`), the tags `SIM_STEP` and
  `SIM_WORLD: Tag<Option<RenderWorld>>` (Begin → End), `register`.
- `blocks.rs`: `workstream(&SimSettings)` = `Phased(SimBegin, SimWork,
  Publish)`, and the three blocks.
- `module.rs`: `SimSettings` (`worlds`, `max_dt`, `clear_color`;
  `check()`), `SimModule` (adds the workstream on `Schedule::Thread`).
- `tests/sim.rs`: the sim on a thread with the test standing in for the
  renderer (listening on `Publish`'s outbox by handle, returning worlds
  through `engine.sender_tag(DRAWN)`), and one test with a real
  `AwaitMail(WORLD).returning(DRAWN)` workstream. `tests/module.rs`:
  registration, settings errors, a runtime that starts and shuts down.

## How worlds circulate

n = `worlds` (default 2, at least 2) worlds exist; the sim runs at most
n − 1 steps ahead of the renderer.

1. **`SimBegin` (Begin)** owns the `DRAWN` inbox (capacity n + 1) and a
   pool of returned worlds (`#[state]`, so a rebuild loses none).
   - Steps 0..n: no wait; outputs `None` on `SIM_WORLD`.
   - After that: if the pool is empty, `Io::wait(drawn, None)` parks the
     thread until the renderer returns one (or the workstream is
     interrupted: it outputs `None` and returns). Outputs the world.
   - Then measures `dt` since the previous step's start (**after** the
     wait, so time counts from when the step really starts), clamped to
     `max_dt`; the first step's is 0. `time` is the sum of the `dt`s.
   - **The pool holds at most n − 1 worlds;** extras are dropped (on the
     sim thread). The renderer always keeps the newest world (to redraw
     it) and returns only replaced ones, so n − 1 is all the sim can
     legitimately have. The extra is the render module's own first world,
     which comes back when the sim's first world arrives; keeping it would
     let the sim run a step further ahead. It's also why n = 1 can't work:
     the renderer would hold the only world forever.
2. **`SimWork` (Work):** empty. Its own type so `engine.work::<SimWork>`
   stays valid.
3. **`Publish` (End):** `#[input(take)]` on `SIM_WORLD`, so it **moves**
   the world out (`Io::take`) instead of copying it. `None` while it has
   made fewer than n worlds → a new `RenderWorld` (counted, `#[state]`);
   `None` after that means Begin was interrupted → publishes nothing.
   Otherwise: `clear()` (keeps capacity: nothing allocates per step once
   all n exist), set `time` and `clear_color`, send on the outbox that
   requests `WORLD`. Provides `SHOULD_LOOP = true`.

## Gotchas

- **No renderer, no progress:** without the `render` module nothing
  returns worlds, so after n steps the sim parks until shutdown (the build
  warns that `WORLD` has no receiver). Fine for now; a headless sim would
  need a timeout or its own pacing.
- **Outside listeners:** `Engine::listen_tag` finds outboxes that
  *provide* a tag; `Publish`'s outbox *requests* `WORLD`, so tests and
  tools listen by handle or ID (`end/out`).
- **The clear colour is the sim's** (`[modules.sim] clear_color`); the
  render module's first world is black.
- enso-engine can't host this module (enso-visual depends on it, and the
  sim needs `RenderWorld`), hence the crate. The ECS will live here or
  next to it.

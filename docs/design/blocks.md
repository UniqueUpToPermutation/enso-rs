# Design: blocks

**Status:** agreed. Steps 1–4, 5a, 5b, 6 and the sim workstream of step 5 are
implemented (in `crates/okami-block`, `okami-audio` and `okami-sim`; see
[okami-block.md](../agents/okami-block.md), [okami-sim.md](../agents/okami-sim.md)).
The ECS is next.

**Owner's brief (2026-11-21):** The user defines *blocks*. Blocks have
inputs (`In<T>`) and outputs (`Out<T>`). Attaching inputs to outputs builds
computations. Blocks publish a dictionary of *interfaces*, and children's
interfaces float up to their parents unless a flag says otherwise.
Initialisation has three stages: **registration**, **resource loading** and
**linkage**. A block may have a **core routine**, which is optional for
composites. An execution engine runs the computation.

## Decisions so far (owner)

1. Blocks are **domain-agnostic**: the same system for audio, rendering, the
   game simulation, UI, the content server, and so on.
2. **Terminology:** the **engine** is the overarching structure. It contains
   **workstreams**, one per thread, and each owns its own tree of blocks.
3. **Blocks have no say in how they are executed.** A workstream is given a
   single root block and runs the whole computation from start to end.
   Start **single-threaded**; thread pools come later, inside the workstream.
   *(Done 2026-12-01: decision 33.)*
4. `In`/`Out` are synchronization primitives (execution order within a
   workstream). Blocks in different workstreams talk through **mailboxes**.
   An `In`/`Out` link across workstreams is an **error**.
5. ~~A full mailbox queue **drops the oldest** message.~~ **Mailboxes
   never drop** (owner, 2026-12-03): queues grow as needed. Only
   mailboxes a real-time thread reads or writes are fixed-size, and drop
   their oldest when full, since growing would allocate there.
6. Everything runs **in one process** for now; messages arrive in
   **arrival order**.
7. **The owner of a mailbox is responsible for freeing memory** in the
   messages it receives.
8. **A parent links its children to each other, never to itself.** If a
   parent needs to take part, it creates a child for that job and links the
   child.
9. **Registration may depend on configuration** (e.g. a variable number of
   ports).
10. **Fan-in needs merge semantics:** message streams append; signals (e.g.
    audio) may be summed, depending on configuration.
11. **Blocks encode the simulation side of the ECS.** Each frame, the
    simulation workstream *stages* changes, which are merged into the ECS at
    the end of the update.
12. The **content server is synchronous at first**; later it becomes its own
    workstream.
13. Mailboxes sent **from real-time workstreams carry only non-allocating
    message types**, so evicting the oldest never frees memory on a
    real-time thread.
14. A parent may **link anything its children expose**, including
    interfaces floated up from deeper descendants.
15. **Audio inputs default to the `Single` merge mode**; summing is opt-in
    (or done by mixer blocks).
16. **ECS conflicts are last-wins** for now (to be expanded later).
17. **We write our own ECS.**
18. **Blocks declare their ECS queries at registration.**
19. **`Append` merges sort by timestamp** (stable: equal timestamps keep
    link order).
20. **Blocks read the ECS as of the start of the step.** A same-step
    dependency is always expressed as a port.
21. **Entities spawned in a step get placeholder IDs**, usable within that
    step and resolved when staged changes are merged.
22. **A `RealtimeMessage` marker trait** enforces decision 13 when mailboxes
    are connected.
    *As implemented (agent, pending owner review):* the check uses
    `!std::mem::needs_drop::<M>()`, the exact property decision 13 needs
    (dropping the message runs no code). It's checked for **every** outbox
    of a real-time workstream at build time, connected or not, because
    sending to an unconnected outbox also drops the message on the sender's
    thread. `RealtimeMessage` still exists, implemented for `Copy` messages,
    for typed APIs.
23. **Things are identified by IDs, never by names.** Names stay, as
    optional, non-unique **labels** for display and error messages.
24. **Port keys** identify an interface within its block. By default they're
    derived from the field name; `id = N` pins one so the field can be
    renamed without breaking saved data.
25. **Block instances are identified by full UUIDs.**
26. *(Agent, pending owner review)* **Rebuilding separates configuration from
    state.** A rebuild always runs the *fresh* block instances, so new
    configuration takes effect. State survives only where declared: fields
    marked `#[state]` (moved over by the derive) and an optional
    `Block::carry_over` hook, for blocks with the same `BlockId` and Rust
    type. Knob settings, output values, inbox mailboxes and engine-made
    links carry over automatically; handles stay valid (stable internal
    indices). Why: keeping the old instance (the first implementation)
    also kept its old configuration, so a rebuild's changes didn't apply.
27. *(Changed 2026-12-02: the sim sends only what changed each frame, a
    `RenderDelta` (an `DatabaseDelta`, made by the sim's database store); the render
    workstream applies every delta, in order, to the scene in its ECS (in
    Parallel, by database load), and its blocks query it to draw. Where
    this entry says "world", read "delta"; pacing is unchanged. See
    [render-delta.md](render-delta.md).)*
    **The sim and the renderer are pipelined, one sim step per frame**
    (owner, 2026-11-30). The sim workstream ends each step by mailing its
    `RenderWorld` to the render workstream, and starts its next step at
    once: sim step N+1 runs while frame N renders. Each frame draws the
    newest world as is (no interpolation).
    Why: no interpolation lag (which shows a state up to a tick old), and
    sim and render each get a whole frame's time instead of sharing one.
    Accepted costs: input shows up one frame later than if sim and render
    ran back to back (the price of overlapping them), the sim's rate
    follows the display's, a slow frame slows the sim, and replays aren't
    bit-exact (variable time steps). The renderer's interpolation was
    removed (owner, 2026-11-30): `render(target, &world)`.
28. **Every workstream has three phases: Begin, Parallel and End** (owner,
    2026-12-01; the middle one was called Work until 2026-12-02, when the
    owner renamed it Parallel; and not every workstream: content, ui and
    audio aren't phased). Its root has exactly these three children. Begin and End
    run on the workstream's own thread; Parallel (and all its descendants) is
    farmed out to a thread pool (decision 33). See §3a.
29. **A workstream doesn't loop by default.** It steps again only if
    **any** of its blocks has a `bool` output carrying the well-known tag
    `SHOULD_LOOP` that is `true` after the step (owner, 2026-12-02: any
    block, phased or not; it used to be End's only). Without one, it runs
    once. The **engine shuts down when no workstreams are left.** Audio
    and ui have one too (always `true`), and whoever steps them stops
    when it's `false`.
30. **Tags are the default way to link** (owner, 2026-12-01). Any
    interface (port or mailbox end) may *provide* a tag (a unique, typed
    ID) and may *request* one. After explicit linking, every interface
    that is still unlinked and requests a tag is linked to the **nearest
    enclosing provider** of that tag. A request with no provider keeps its
    default value (a knob) and produces a **warning**. Two providers of one
    tag in the same scope are an **error**. See §5a.
31. **Tags link across workstreams** (owner, 2026-12-01), for mailboxes:
    an outbox in one workstream finds an inbox in another by tag, and
    outside senders (MIDI threads, the host) find inboxes by tag too.
    Ports still never link across workstreams (decision 4).
32. **An input may be taken from** (agent's proposal, accepted by the
    owner with the sim plan, 2026-12-01). `#[input(take)]` lets its block
    move the value out (`Io::take`, leaving `T::default()`) instead of
    reading it, so something that owns memory (a `RenderWorld`) can pass
    from one phase to another without a copy. It must be the **only**
    input linked to its source output (a build error otherwise), so no
    other block finds the value gone. Every other input stays read-only.
33. **One thread pool runs the Parallel phase of every workstream** (owner,
    2026-12-01; rayon chosen by the owner; "as parallel as possible").
    Each step, the workstream's thread runs Begin, hands Parallel to
    **rayon's global pool**, waits, then runs End. **Always** (owner,
    2026-12-02): no setting turns it on (`WorkPool` and `use_pool` are
    gone); `[engine] workers` only sizes the pool. Within Parallel, a block runs as
    soon as every Parallel block it reads from (its port links) has run, so
    independent blocks and branches run at once. Not pooled: real-time
    (audio) workstreams, workstreams without phases, and a Parallel phase with
    at most one block that has ports (nothing to run alongside; the
    hand-off would only add latency). Consequences (agent's, accepted
    with the plan): port values must be `Send + Sync` (two blocks may
    read one at once); slots are `AtomicRefCell`s; blocking in pooled
    Parallel (`Io::wait`, `Io::sleep`) switches the block off; mail sent by
    two Parallel blocks in one step may arrive in either order (decision 6
    only promises arrival order).

## 0. Identity

| Thing | Identified in code by | Identified in data (files, editor) by |
|---|---|---|
| Block instance | `Child<B>` handle | `BlockId` (a UUID) |
| Interface (port, mailbox end) | `In<T>`/`Out<T>`/`Inbox<M>`/`Outbox<M>` handle | `InterfaceId = (BlockId, Key)` |
| Workstream | `WorkstreamId` (from `Engine::add`) | (future: an ID in the show file) |

- **Handles** are small typed indices tagged with the tree they belong to,
  so using a handle from another workstream is detected. The compiler checks
  their types: `Outbox<f32>` can't be connected to `Inbox<String>`.
- **Keys** (`Key`, 64-bit) are unique within a block: by default a stable
  hash of the field name, or `#[input(id = 7)]`.
- **`BlockId`s are deterministic for blocks built from code:** a child's
  UUID is derived (UUID v5) from its parent's UUID and its key, so the same
  tree gets the same IDs on every run and saved references stay valid.
  Children created from data carry the UUIDs stored with them. A root's
  UUID is given when building (`Workstream::build_with_id`), or random.
- **Labels** (`name = "cutoff"`, default: the field name) appear in error
  messages and the UI as paths like `voice/filter/cutoff`. They're never
  looked up and needn't be unique.

The audio engine (`okami-audio`) will be retrofitted first.

Sections marked **Proposal** are the agent's suggestions; **Open** marks
questions for the owner.

---

## 1. Concepts

| Term | Meaning |
|---|---|
| **Block** | A unit of computation: interfaces, maybe children, maybe a core routine. Knows nothing about threads. |
| **Leaf block** | A block with a core routine and its own ports. |
| **Composite block** | A block made of children, which it links to each other. Its outside surface is the interfaces its children float up. |
| **Engine** | The whole runtime in the process: its workstreams and the mailbox links between them. |
| **Workstream** | A thread that owns one root block and runs its whole tree, step after step; its Parallel phase runs on the engine's shared pool (decision 33). |
| **Step** | One run of a workstream's computation: one audio buffer, one frame, one tick. |
| **Port** | `In<T>` / `Out<T>`: synchronous data flow within one workstream and one step. Defines execution order. |
| **Mailbox** | `Inbox<M>` / `Outbox<M>`: asynchronous messages, across steps and workstreams. |
| **Interface** | A named, public item in a block's dictionary: a port or a mailbox. |
| **Path** | A display string built from labels (`voice/filter/cutoff`) for errors and the UI. Never used for identity (§0). |

## 2. Two kinds of connection

|  | **Ports** (`Out<T>` → `In<T>`) | **Mailboxes** (`Outbox<M>` → `Inbox<M>`) |
|---|---|---|
| Where | Same workstream | Anywhere, usually across workstreams |
| When | Same step: producer runs before consumer | Delivered at the receiver's next step |
| Meaning | "B needs A's result **now**": an ordering constraint | "Tell B something": no ordering, no waiting |
| Cost | A buffer the workstream allocates and lends | A bounded lock-free queue or a snapshot slot |
| Blocking | Never (the order is computed in advance) | Never: a full queue drops its oldest message |
| Across workstreams | **Error** | Yes, that's what they're for |
| Examples | Oscillator → filter → mixer; transform → skinning → draw list | MIDI → audio; audio level → visuals; sim → renderer; UI → "load preset" |

Why two mechanisms: within one workstream, waiting for an input is free,
because the workstream sorts its graph once and runs it in order. Across
threads, waiting means blocking. The audio thread must never block, and the
renderer shouldn't stall on the simulation. Making the difference visible in
the types (`In` vs `Inbox`) means the compiler and the reader always know
which is which.

## 3. The engine and its workstreams

```rust
let mut engine = Engine::new();
let audio = engine.add("audio", Workstream::build_realtime(AudioRoot::default())?)?;
let render = engine.add("render", Workstream::build(RenderRoot::default())?)?;

// Handles reach into a built tree like the Linker does (§0):
let meter = engine.get(engine.root::<AudioRoot>(audio)?.meter)?;
let visuals = engine.get(engine.root::<RenderRoot>(render)?.visuals)?;
engine.connect_mail(meter.level, visuals.level)?;   // typed: checked by the compiler
```

- **Cross-workstream wiring is the engine's job.** Workstream roots have no
  common parent, so the engine links their mailboxes: by handle in code,
  or by `InterfaceId` for wiring that comes from data. Both ends must be
  exposed by their roots. A show can therefore be one file of IDs.
- **Each workstream runs its tree, step by step.** Each step: drain
  inboxes → run core routines in port order → publish outboxes. Its Parallel
  phase runs on a thread pool shared by every workstream (decision 33):
  blocks whose inputs are ready run in parallel (port links are exactly
  the dependencies). Blocks don't change.
- **What triggers a step depends on the workstream.** The audio device
  callback steps `audio`, the render loop steps `render` once per frame, a
  fixed tick steps `sim`. The workstream type is the same in each case.
- **The rules come with the thread.** Blocks stepped in the audio callback
  must be real-time safe (no allocation, locks, I/O or blocking). Blocks
  don't declare where they run, so that's the block author's job, as it is
  for today's `Node`. **Open (later):** blocks declare *capabilities*
  ("real-time safe", "does I/O") so a wrong tree fails when compiled.

## 3a. Workstream phases: Begin, Parallel, End

Decisions 28 and 29. A workstream's root is always the same shape:

```
 workstream root
 ├── begin   on the workstream's thread: waits / paces, drains inputs,
 │           provides per-step values by tag (dt, tick, the world to fill)
 ├── work    the computation, on the shared thread pool (blocks whose
 │           inputs are ready run in parallel; port links are the dependencies)
 └── end     on the workstream's thread: publishes results, and may
             provide SHOULD_LOOP: bool to ask for another step
```

- **Order within a step:** begin → parallel → end. Begin, Parallel and End are
  ordinary blocks (usually composites), linked by ports like any others,
  mostly through tags (§5a). Begin's outputs typically provide tags that
  blocks deep inside Parallel request. Nothing in a step flows back from End to
  Begin except through mail or block state (a cycle is still an error).
- **Looping (decision 29):** after the step, the workstream reads every
  output tagged `SHOULD_LOOP`, in any block (owner, 2026-12-02; it used
  to be End's only). Any `true` → step again; `false` or absent → the workstream is finished, and its thread
  exits. A workstream that has finished still holds its inboxes until the
  engine drops it. When **no workstreams are left, the engine shuts
  down.**
- **Pacing belongs to Begin** (implemented). Begin runs on the
  workstream's own thread, not the pool, so it may block: the render
  workstream's Begin waits for a `RenderWorld` to arrive, the sim's
  waits for a drawn world to come back (decision 27; after its first n
  steps), `Every` sleeps until its next tick. `Schedule` shrank to "give this workstream a
  thread", and the loop's pace lives in the graph.
  - `Io::wait(inbox, timeout)`: until the inbox has mail (mail arriving
    during the wait can be taken in this step), the timeout passes, or
    the workstream is **interrupted**. Senders wake the waiting thread
    (`Thread::unpark`, never blocking: `try_lock`, with fences so no
    wake-up is lost). `Io::sleep(duration)` sleeps interruptibly.
  - `Workstream::interrupter()`: wakes every wait for good; the runtime
    interrupts each thread's workstream at shutdown before joining it.
  - `AwaitMail<M>` (Begin): waits for its inbox (tag in), provides the
    newest message on `latest` (tag out; kept across steps, so a timed-out
    step sees the previous one), and mails a replaced message back
    (`returning(tag)`), for two worlds to circulate.
- **Audio is the exception:** the sound card's callback paces it; it isn't
  phased, and as a real-time workstream it never uses the pool (a pool
  can't make real-time guarantees). Its `AudioOut` has a `should_loop`
  output (always `true`); the driver outputs silence once nothing asks.
- **Real-time and blocking rules** (§3) apply per phase: Begin may block
  (except in audio), Parallel must not: it shares the pool with every other
  workstream, so `Io::wait`/`Io::sleep` there switch the block off.
- **The pool** (decision 33): rayon's global one, used by every phased,
  non-real-time workstream's `step` automatically (`[engine] workers`
  sizes it, at the first startup of a process; default: the threads the
  machine runs at once, less one per workstream that declares a
  **compute-heavy thread of its own**, `Engine::set_heavy_thread`: today
  only audio; owner, 2026-12-02). At
  compile time each Parallel block gets the number of Parallel blocks it reads
  from; each step, those with none go to the pool, and whichever block
  finishes another's last dependency hands that one to the pool. The
  workstream's thread waits for the phase, then runs End.

## 4. Mailboxes

```rust
pub struct Inbox<M>  { /* handle */ }
pub struct Outbox<M> { /* handle */ }

fn process(&mut self, io: &mut Io) {
    for note in io.receive(self.notes) { ... }      // drained at step start
    io.send(self.level, self.meter.rms());          // never blocks
}
```

Messages are `Send + 'static` and carry a `Timestamp` from the shared
`Clock`, so receivers can place them precisely (audio to the sample).

| Policy | Semantics | Use | Implementation |
|---|---|---|---|
| **Queue** | Every message, in arrival order, **never dropped** (decision 5, 2026-12-03). Fixed-size only where a real-time thread reads or writes it: then, when full, the oldest is dropped and counted | Notes, commands, requests | Lock-free `crossbeam_queue::SegQueue` that grows; fixed: `ArrayQueue::force_push` replaces the oldest without locking |
| **Latest** | Only the newest value | Meter levels → visuals | Triple buffer / atomic snapshot: never full |
| **Request / reply** | Ask now, answer later | "Load texture X" → content server (once it's a workstream) | A queue there, a reply mailbox back, matched by request ID |

**Freeing memory (decision 7):** once delivered, a message belongs to the
block that owns the inbox, which is responsible for freeing what it holds.
For a block in a real-time workstream this means one of:
- the message type owns no heap memory (`Copy` data, fixed-size arrays),
  so dropping it costs nothing (the common case: MIDI, parameter values);
- or the block keeps it and passes it on for disposal through an outbox to
  a non-real-time workstream (e.g. a sample buffer it replaced).

Proposal: a `Disposal` helper block in the standard library, so this is
one link and not something each block writes.

**Dropped by a full (fixed, real-time) queue:** dropping the oldest happens on the *sender's*
side (`force_push` hands back the evicted message), so the sender frees it.
Decision 13 makes that safe: mailboxes sent *from* real-time workstreams
carry only non-allocating message types (levels, notes, telemetry). It is
enforced by a marker trait, `RealtimeMessage` (decision 22), implemented
for `Copy` types. The engine requires it when it connects an outbox that
belongs to a workstream marked real-time. Messages that aren't
`RealtimeMessage` can still be sent *into* real-time workstreams; the
receiving block then follows the freeing rule above.

## 5. Interfaces, floating up, and linkage

Every block has a dictionary `Path → InterfaceInfo { kind (In / Out / Inbox /
Outbox), type, policy, merge, default, range, docs }`.

- A child's interfaces appear on its parent under the child's name:
  `filter/cutoff` becomes `voice/filter/cutoff`.
- A **private** flag stops an interface floating up.
- **Parents link children to each other, never to themselves
  (decision 8).** A composite therefore needs no ports of its own: its
  surface *is* whatever its children float up. A parent with its own core
  routine still never connects that routine to its children. If it needs
  to take part, that functionality becomes a child.
- Commands are inboxes; telemetry is outboxes with the `Latest` policy. The
  UI can reach any block in any workstream by `InterfaceId`.

```rust
struct Voice {
    osc: Child<Osc>,          // floats up: osc/midi (Inbox), osc/pitch, ...
    filter: Child<LowPass>,   // floats up: filter/cutoff, filter/out, ...
}

impl Block for Voice {
    fn register(&mut self, r: &mut Registrar) {
        self.osc = r.child("osc", Osc::default());
        self.filter = r.child("filter", LowPass::default());
        r.private(self.filter.input());   // wired inside; hide it from outside
    }

    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.osc].out, l[self.filter].input)
    }
    // No core routine. From outside, the voice is played through
    // `voice/osc/midi` and heard at `voice/filter/out`.
}
```

**Proposal: re-export under a nicer name** (`voice/out` →
`voice/filter/out`) as an alias only, with no link and no pass-through. That
keeps decision 8 intact while giving composites a clean surface.

A parent may link **anything its children expose**, including interfaces
floated up from deeper descendants, e.g. `a/env/out` (decision 14). They're
part of the child's public dictionary; `private` is how a child keeps
something internal.

**Proposal: an unconnected `In<T>` is a knob.** It has a default; the
workstream feeds it a constant that can be changed (from the UI, through a
mailbox). Linking something to it turns it into modulation. One mechanism
covers parameters, knobs, MIDI learn and automation.

## 5a. Tags: linking by what something is

Decisions 30 and 31. Explicit links (`Linker::connect`) remain, but most
wiring is meant to happen by tag.

```rust
pub const DT: Tag<f32> = Tag::named("dt");            // typed, ID = stable hash
pub const SHOULD_LOOP: Tag<bool> = Tag::named("should_loop");

#[derive(Ports, Default)]
struct Begin {
    #[output(provides = DT)]
    dt: Out<f32>,
}

#[derive(Ports, Default)]
struct Integrate {
    #[input(requests = DT, default = 1.0 / 60.0)]
    dt: In<f32>,
}
```

- **A tag is a typed ID** (decision 23): `Tag<T>` holds a 64-bit ID (by
  default a hash of its name, like `Key::named`) and its type, so a
  provider and a request of different types can't match and the compiler
  catches typed misuse. The name is a label for errors and the editor.
- **Both directions:** an output may provide a tag that inputs request
  (fan-out), or an input may provide one that outputs request (fan-in,
  using the input's merge mode). The same goes for inboxes and outboxes.
- **When:** tag resolution runs after every block's `link`, before
  compile. It only touches interfaces that are still unlinked: an explicit
  link always wins.
- **Nearest enclosing provider** (decision 30). Scopes follow floating up
  (§5), the same visibility rule as explicit linking: a block *sees* a
  provider if it's in one of its children's dictionaries. A request walks
  up its ancestors (parent, grandparent, ... root); at each one, the
  candidates are the providers that ancestor sees, and the **first
  ancestor with a candidate wins**. So:
  - two `Voice`s may each provide `env` internally; a request inside a
    voice finds its own voice's `env` first;
  - Begin's `DT` floats up to the root, so every block in Parallel finds it,
    however deep the provider sits inside Begin;
  - `private` stops a provider floating further, exactly as it stops
    linking, which limits how far out it can be found.
- **Two candidates at the winning ancestor are a build error** (they
  can't be told apart), e.g. a request at the root's level that sees both
  voices' `env`.
- **No provider:** the interface keeps its default value, i.e. stays a
  knob (§5), and the build reports a **warning**, shown in the snapshot
  (VS Code) and logged off the stepping thread.
- **Across workstreams** (decision 31): above the workstream roots is the
  **engine scope**. Mailbox providers in a root's dictionary are visible
  there (two across workstreams are an error, as within one scope); a mailbox request not resolved inside its
  own workstream is looked up in the engine scope. Port requests never
  leave their workstream (decision 4). The engine re-resolves engine-scope
  requests whenever a workstream is added or rebuilt, so the order in which
  modules add workstreams doesn't matter; still-unresolved requests are
  warned about when the runtime starts.
- **Senders outside the graph** find inboxes the same way:
  `engine.sender(tag)` / `engine.listen(tag)` alongside today's by-handle
  and by-`InterfaceId` variants. That's how a MIDI input thread finds the
  audio workstream's MIDI inbox without knowing its path.
- **Visible in the editor:** tag links are real links once resolved, so
  execution order, merging and the graph view work unchanged; the snapshot
  marks them as "by tag" so the hidden wiring can be seen.

## 6. Configuration and registration

Registration may depend on configuration (decision 9), so configuration
comes first:

1. **Construct** the block with its *structural* configuration (port
   counts, mode, which children), e.g. `Mixer::new(MixerConfig { inputs: 8 })`
   or from a patch file.
2. **Register** declares interfaces and children from that configuration.
3. **Load** resources (files, samples, plugins, buffers).

Changing structural configuration later = re-register and re-load that
block, then relink its parent. Its interfaces (and therefore links) may
change. Knob values aren't structural: they're inputs.

## 7. Merging (fan-in)

Decision 10: several outputs into one input need defined semantics. Each
`In<T>` declares a **merge mode** at registration (possibly from
configuration); each port type says which modes it supports:

| Mode | Meaning | Typical types |
|---|---|---|
| **Single** | At most one link (more is a link error) | Default for values (`f32`, `Vec3`, transforms) **and for audio** (decision 15) |
| **Append** | Concatenate all sources' messages | Message/event streams (MIDI events) |
| **Sum** | Add the signals | Audio, when the input is configured to mix |

`Append` sorts the merged messages **by timestamp, stably** (decision 19):
equal timestamps keep link order. That's what sample-accurate audio needs,
and what today's engine does. (Mailboxes, by contrast, deliver in arrival
order: decision 6.)

## 8. Simulation and the ECS

Decision 11: blocks encode the simulation side of the ECS. **The ECS's
own design (any workstream may have one; database load and database store blocks):
[ecs.md](ecs.md)** (first slice built).

```
 sim step:   read ECS (snapshot) ──▶ blocks compute ──▶ staged changes ──▶ merge into ECS at end of step
                                                                              │
                                                     publish (Latest) ────────┴──▶ render: RenderWorld
```

- During a step, blocks **read** the world as it was at the start of the
  step, and **write** only staged changes (spawn, despawn, set component,
  ...), through an output or a staging interface.
- At the end of the step, the workstream merges the staged changes into the
  ECS. Every block sees the same consistent world, the order of blocks
  doesn't change what they read, and parallel execution later is safe.
- After merging, the sim mails what the renderer needs (a
  `RenderWorld`) to the render workstream, and its next step begins.
- **Pipelined, one step per frame** (decision 27):

```
 sim thread:     │ sim N    │ sim N+1    │ sim N+2    │ ...
                     └─ world N ─┐  └─ world N+1 ─┐
 render thread:                  │ render N   │ render N+1 │ ...  (presents at vsync)
                     world N back (cleared) ◀─────┘
```

  - **Two worlds circulate.** The render workstream mails each world
    back once it has drawn it, cleared but with its memory kept. The sim
    fills whichever world it has. With two, the sim is at most one frame
    ahead: step N+2 can't start before frame N is drawn and its world is
    back. The return mail does the pacing (vsync slows the renderer,
    which slows the sim), and the reuse means nothing allocates per frame.
  - **Both are stepped by mail, not by a clock:** the sim when it has an
    empty world, the renderer when a full one arrives. Their Begin phases
    wait for that mail (`AwaitMail`, `Io::wait`; §3a). The renderer's
    exists (tag `WORLD` in, `DRAWN` back); the sim's (okami-sim,
    `SimBegin`) waits on `DRAWN` once its first n steps are done.
  - **n worlds** (`[modules.sim] worlds`, default 2; owner, 2026-12-01):
    the sim's End makes a new world in each of its first n steps and
    sends it; after that, its Begin waits for one to come back and hands
    it to End (an input End takes from, decision 32). The renderer keeps
    the newest, so the sim runs at most n − 1 steps ahead; the render
    module's own first world, returned too, is dropped. n ≥ 2.
    *(2026-12-02: the render module sends no first world (delta) any
    more: its first step doesn't wait. Nothing extra comes back, so
    nothing is dropped.)*
  - **Time step:** the measured time since the sim's previous step
    (clamped, so a stall doesn't make one huge step), provided by its
    Begin.
  - Without a sim, the renderer draws its startup world (black) once and
    waits.

- **Conflicts are last-wins** (decision 16): if two blocks stage the same
  component in one step, the change from the block that ran later wins.
  "Later" is the workstream's execution order, which is deterministic for a
  given graph. Per-component merge rules can come later.
- **Our own ECS** (decision 17), not bevy_ecs. It only needs what blocks
  use: entities, component storage, queries, and applying staged changes.
- **Queries are declared at registration** (decision 18), like ports:

```rust
fn register(&mut self, r: &mut Registrar) {
    self.movers = r.query::<(&Position, &Velocity)>();   // reads
    self.writes = r.stage::<Position>();                  // staged writes
}

fn process(&mut self, io: &mut Io) {
    for (entity, (pos, vel)) in io.query(self.movers) {
        io.stage(self.writes, entity, Position(pos.0 + vel.0 * io.dt()));
    }
}
```

  The workstream then knows, before running anything, which components
  each block reads and writes. That allows checking ("nobody writes
  `Health`, but three blocks read it" is fine; flagging two writers is
  possible), visualising data flow in the editor, and, later, scheduling
  non-overlapping blocks in parallel.

- **The ECS is always the start-of-step snapshot** (decision 20). If B
  needs what A computed this step, A sends it through a port to B. That's
  one rule with no hidden ordering, and it's what makes block order
  irrelevant to ECS reads.
- **Spawning returns a placeholder ID** (decision 21) that the block can use
  in further staged changes (add components, link to other entities) and
  pass through ports within the same step. When the staged changes are
  merged, placeholders are replaced by real entity IDs. A placeholder
  can't be queried before the merge: it isn't in the snapshot.

## 9. Lifecycle

```
 construct ─▶ register ─▶ load ─▶ link ─▶ compile ─────▶ workstream: swap in, step, step, ...
 (structural   (interfaces, (resources) (siblings  (flatten aliases, order,
  config)       children)               wired)      allocate; engine: mailboxes)
◀──────────── off the stepping thread: may allocate, may be slow ────────────▶
```

- **Load** is synchronous for now (decision 12). Proposal: once the content
  server is its own workstream, loading becomes a request/reply. A block then
  joins its workstream's graph when its resources arrive, so a heavy plugin
  never interrupts audio.
- **Compile:** resolve aliases; check types and merge modes; order
  topologically (cycles only through blocks marked as a delay); allocate port
  buffers. The engine creates cross-workstream mailboxes.
- **Swap:** between two steps the workstream swaps in the newly compiled
  graph, and blocks that survive keep their state. Workstreams swap
  independently, so messages for a block that's gone are dropped (and
  freed off-thread).

## 10. Retrofitting okami-audio

| Today | Becomes |
|---|---|
| `Processor` + `Schedule` | The `audio` workstream, stepped by the device callback |
| `AudioEngine` (control side) + command/garbage queues | The engine's control API (relink, compile, swap), shared by all workstreams |
| `Node::process(Process)` | Leaf `Block` with a core routine |
| `Process { input, output }` | `In<Audio>` / `Out<Audio>` (merge: `Sum` where configured) |
| `events` / `events_out` | `In<Events>` (merge: `Append`) / `Out<Events>` |
| `MidiQueue` | An `Inbox<MidiEvent>`, `Queue` policy (MIDI events are `Copy`: nothing to free) |
| `SharedParam` knobs | Unconnected `In<f32>`, set through a mailbox |
| `Stats` atomics | Telemetry outboxes (`Latest`) |
| `Patch` / `patch.output(..)` | A data-defined composite linking siblings; output is a sink block |
| `PatchEditor` | Editor for data-defined composites, showing interfaces (by `InterfaceId`, labelled with their paths) |
| (future) VST3 plugin | A leaf whose ports come from the plugin at register (decision 9); loaded in load |

Proposal: a new `okami-block` crate (block traits, registrar, linker,
compiler, mailboxes, single-threaded workstream, engine). Then `okami-audio`
moves onto it piece by piece, with its tests (offline rendering, no-alloc)
green throughout.

## 11. Open questions

No blocking questions remain for a first implementation. Deferred:

1. Block capabilities ("real-time safe", "does I/O") checked at compile
   time (§3).
2. Per-component ECS merge rules beyond last-wins (§8).
3. Asynchronous loading through a content-server workstream (§9).
4. ~~Thread pools inside workstreams~~ Done (2026-12-01): one pool for
   every workstream's Parallel phase (decision 33, §3a).
5. Timestamp-ordered mailbox delivery, e.g. for deterministic replay.
6. ~~Stepping a workstream when mail arrives~~ Done (2026-12-01): Begin
   waits with `Io::wait(inbox, timeout)` (park/unpark, woken by senders),
   or uses `AwaitMail`; see §3a.

## 12. Suggested build order

1. ✅ **`okami-block` core:** `Block` trait, `Registrar`, `Linker`,
   `In`/`Out` handles, the interface dictionary with floating up and
   `private`, aliases, merge modes. Compile a tree into a flat ordered
   graph. Single-threaded `Workstream::step`. Tests with small
   arithmetic blocks.
   ✅ Plus `#[derive(Ports)]` (owner's request): ports and children
   declared as annotated fields; `Block::register` became optional and
   runs after the derived part.
2. ✅ **Mailboxes and the engine:** `Inbox`/`Outbox`, Queue (drop-oldest) and
   Latest policies, `RealtimeMessage`, `Engine` with several workstreams and
   `connect_mail` (by handle; by `InterfaceId` after decision 23).
3. ✅ **Swap while running:** relink → compile → swap between steps, keeping
   block state. That's the existing `okami-audio` command/garbage mechanism,
   generalised (decision 26).
4. ✅ **Retrofit `okami-audio`** onto it (§10). The offline-rendering and
   no-alloc tests must pass at every step.
5. **The ECS and the sim workstream** (§8), pipelined with the renderer:
   it mails each `RenderWorld` to the render workstream, which mails it
   back after drawing (decision 27).
   ✅ The sim workstream (`okami-sim`, 2026-12-01): Begin/Parallel/End, n
   worlds circulating, `Io::take` (decision 32); Parallel is empty.
   ✅ The ECS (`okami-ecs`, 2026-12-01; design: [ecs.md](ecs.md)): any
   workstream's, through database load/store blocks built last.
   Next: ECS blocks in the sim's Parallel, and extracting the `RenderWorld`.
5a. ✅ **Tags** (§5a, decisions 30–31): `Tag<T>`, `provides`/`requests` in
   the derive and `Registrar`, resolution after `link` (nearest
   enclosing provider, warnings, ambiguity errors), engine-scope mailbox
   resolution, `engine.sender(tag)`/`listen(tag)`, "by tag" in the
   snapshot. Needs nothing else first.
5b. ✅ **Begin/Parallel/End** (§3a, decisions 28–29): `Phased` roots,
   `SHOULD_LOOP`, workstreams finishing, the engine shutting down when none
   are left, Begin pacing (`Every`, replacing `Schedule::Thread { rate }`).
   render, content and pulse use it. ✅ Begin waits for mail (`Io::wait`,
   `AwaitMail`); render's Begin waits for worlds. Not yet: phases for the
   `ui` and audio workstreams.
5c. ✅ The thread pool for Parallel (open question 4, decision 33):
   rayon's global pool, always used (`WorkPool`/`use_pool` removed
   2026-12-02), sized by `[engine] workers`.
6. ✅ The patch editor becomes a block-tree editor (a data-defined `Patch`, under the empty `Audio` root; done with step 4).

# enso-preview

**The material preview** (owner, 2026-12-04: "a material preview window …
run the engine inside of it … the material ball for static mesh and other
defaults for other subrenderers … modify the material's parameters in
bindings … hot reload a shader if its structure changes"). A material
drawn by the real renderer, offscreen, on a stand-in scene for its domain,
streamed to the VS Code Properties tab while it follows a material inspector. A **texture
graph** (`.texture.toml`, design/asset-graphs.md) is previewed too: baked,
a card per output (albedo, normal, roughness ...).

Why a process of its own: the inspector is a webview (enso-webview,
WebAssembly drawing with WebGL2 through glow), and the renderer needs
wgpu's native backends (wgpu 30 here has no WebGL backend) and threads
(rayon). So the extension runs `enso-material-preview` through the
project's cargo, like `enso-content-builder`, and the webview shows its
frames (decision log, 2026-12-04).

```sh
cargo run -p enso-preview --bin enso-material-preview -- <content folder> <material, content-relative>
cargo test -p enso-preview                 # every domain's scene, values, hot reload, the program end to end (needs a GPU adapter)
ENSO_PREVIEW_OUT=/some/dir cargo test -p enso-preview   # and save each frame as a PNG, to look at
```

## The protocol (JSON lines)

- **stdin, commands** (`Command`): `frame` (the last frame was shown:
  draw the next), `set { name, value }` (1–4 numbers), `reset { name? }`
  (one, or all, back to the file's), `orbit { yaw, pitch }` (radians,
  added), `home`, `show { output?, node? }` (a texture graph's output
  alone, filling the frame; or **a node's value**: a material compiled
  again with the node as its colour (`graph::view_node`, through
  `import::material::load_graph`; `Preview::viewing`, done by
  `bake_if_asked`), a texture graph's node baked on its own then, a card
  per output of it (`Assets::bake_node`: `BakePlan::bake_node` bakes the
  node and what it reads, nothing else; `Assets::node_texture`), also by
  `bake_if_asked`, and again when a value is set; a node with no texture
  of its own is an `error`, the last bake staying; a node inside a
  function is `call/node`, as that call computes it (`graph::inline_call`
  replaces the call by the function's nodes, `call__node`: `view_node`
  does it for a material, `assets::plan` before a texture graph's bake);
  none: the material, every output), `quit` (the
  network workstream says it when stdin
  closes; also accepted on stdin).
- **stdout, events** (`Event`): `loaded { domain, outputs? }` (at the
  start and after each reload; `outputs`: a texture graph's output names), `frame { width, height, jpeg }` (base64), `error {
  message }`, `working` (a bake or compile begins: a node to show, a
  texture graph's values, a changed file, the first load; sent before
  it, and mail goes out at once, so the inspector shows a spinner while
  it runs) and `done` (what `working` began is shown; else `loaded` or
  `error` end it).
- **Backpressure:** at most two frames are in flight (sent, or being
  encoded, and not yet acknowledged with `frame`): with one, each frame
  would wait out the round trip to the view. At most 60 a second, on a
  fixed clock (a late frame doesn't push the next ones later), 512²,
  JPEG quality 85, about 20 KB each (the extension holds a hidden
  tab's frames, so the preview pauses). A hidden or slow view isn't
  flooded, and a view that stops acknowledging stops the drawing.
- **Speed** (2026-12-04, owner: "can we increase the framerate?"): the
  frame is drawn in under 1 ms; encoding it took 21 ms, in the dev
  build the extension runs, because the RGBA → RGB pass and the image
  crate's (generic, so compiled here) JPEG encoder ran unoptimised. So
  `[profile.dev.package.enso-preview] opt-level = 3` (uncapped it then
  makes ~580 frames a second), and encoding runs in a workstream on a
  thread of its own (`encode`), overlapping the next frame's drawing.
- It runs until stdin closes. Warnings go to stderr (the extension's
  log); `log::error!`s (the renderer's: a shader that doesn't build) are
  mailed to the network workstream as `error` events by `ErrorLog`
  (`network.rs`; to stderr before it's up).

## Workstreams

The process is one block engine with five workstreams, **each on a
thread of its own, nothing linked to outside the engine** (owner,
2026-12-05: "move everything related to networking into a networking
workstream with blocks … your jpeg encoder should be visible as a block
in its own workstream too"; then "I want everything to be in blocks
where I can verify the structure of your code"), all shown under VS
Code's Workstreams (`src/app.rs`):

```text
 preview  (its own thread, src/blocks.rs)
 ├─ begin     AwaitPreview "await work": commands, frames back, unsent; paces;
 │            frames ──mail──▶ encode
 ├─ parallel  PreviewMaterial "preview material": the Preview; events ──mail──▶ network;
 │            assets ──by tag──▶ render's uploader; RenderDelta ──FRAME_DELTA──▶ render
 └─ end       Repeat
 render   (its own thread, src/viewport.rs): the renderer, offscreen, its End
          Readback ──mail──▶ preview; emptied deltas ──DRAWN──▶ PreviewMaterial
 network  (its own thread)
 ├─ begin     AwaitMessages: waits on its one inbox, sorts what came
 ├─ parallel  HandleMessages
 │  ├─ parse commands   ParseCommands ──mail──▶ preview
 │  ├─ describe engine  DescribeEngine (hello, snapshots, once asked)
 │  └─ write stdout     WriteStdout (events, errors, those lines)
 └─ end       Repeat
 encode   (its own thread)
 ├─ begin     AwaitFrames
 ├─ parallel  JpegEncoder ──mail──▶ network
 └─ end       Repeat
 stdin    (its own thread)  ReadStdin ──mail──▶ network
```

Every thread but the main one is a workstream's (owner, 2026-12-05:
"It is fine if main is not part of the blocks system, but everything else
should be"; reader workstreams chosen over one thread waiting on
everything, which stdin can't do portably).

- **Shared with the scene editor's helper** (enso-editor, 2026-12-05):
  the network, stdin and encode workstreams, `Threads` and `ErrorLog`.
  Only the command reader is generic (`ParseCommands<C: Commands>`,
  `add_network::<C>`; `Commands::quit` is what stdin closing says);
  events travel as JSON lines already made (`NetworkMail::Send(String)`,
  `NetworkMail::event(&e)`, `NetworkMail::error(message)`), and the encoder
  writes `frame` events itself: both programs' `frame` and `error`
  events have the same shape.
- **network** (`src/network.rs`): everything to and from the outside.
  One inbox, `NetworkMail`: a block waits on one inbox at a time
  (`Io::wait`), so lines read from stdin, events to write (the
  encoder's frames, the preview's `loaded` and errors) and engine
  snapshots to publish, all come in there. Begin
  waits for mail with no time limit, so the thread sleeps until there's
  work (owner, 2026-12-05: "I don't want the thread to idle"), and sorts
  it onto tagged outputs the Parallel blocks take.
  `ParseCommands` mails commands through its outbox, `NetworkHandles::commands`:
  linked to the preview's `AwaitPreview` (the scene editor's helper: its
  `AwaitEditor`; tests `NetworkHandles::listen`);
  a line it can't read goes to `WriteStdout` (linked by `HandleMessages`) as an
  `error`; `request_snapshot` isn't a command: it sets `asked` for
  `DescribeEngine`.
- **stdin** (`ReadStdin`, `add_reader`: the process's stdin, or any
  `BufRead` through `ReadStdin::from(source)`, as the tests' pipes): one line per step, blocked until it
  comes, mailed as `NetworkMail::Line`; at the end `Closed`, and it stops
  asking for steps. A read of stdin can't be cancelled portably, so
  stopping doesn't wait for this thread (`Threads::start(.., join:
  false)`): it ends with the process.
- **encode** (`src/encode.rs`): `AwaitFrames` hands on **every** frame
  (not `AwaitMail`, which keeps only the newest: a frame skipped would
  never be acknowledged, and the preview would stall with it in flight).
  `JpegEncoder` mails each as a `frame` event to the network's inbox
  (`engine.connect_mail`); one that fails is an `error` and goes back
  as `unsent`, which `AwaitPreview` counts as acknowledged.
  `EncodeHandles` gives its `frames` inbox and `unsent` outbox, linked
  to blocks (`sender`, `listen_unsent`: from outside, for tests).
- **preview** (`src/blocks.rs`): `AwaitPreview` sleeps on its three
  inboxes at once (`Io::wait_any`) until the next frame or file check is
  due; it decides when a frame is due (one in the renderer at a time, at
  most 60 a second, fewer than two drawn and not yet shown), passes each
  frame that comes back to the encoder (the renderer's first, unasked
  frame dropped) and every 250 ms says to look at the files.
  `PreviewMaterial` makes the `Preview` on its first step: its twelve
  asset outboxes (`Loaded<T>`/`Release<T>` per kind, providing the
  tags the uploader requests) as `Forwarder`s (`Io::forward`), so the
  importers can mail from inside a compile (`AssetMail`). It applies
  the commands, reloads when the files changed, and when a frame is due
  mails the delta (filled from the ones render returns). A material that
  doesn't load is said (`error`) and tried again when its files change;
  until then nothing is drawn (the frame asked for times out after 2 s).
- **render** (`src/viewport.rs`, shared with the scene editor's
  helper): `Viewport` (the GPU and an `OffscreenTarget`), `add_render`
  (enso-visual's `root_with_end` ending in `Readback`, which reads each
  frame back and mails it).
- **The main thread** (`App::run`) only starts the workstreams on
  `WorkstreamThread`s (`Threads`) and mails the engine's snapshot when
  `revision()` changes, until `quit` (set by `AwaitPreview`); then it
  halts every thread (waking waits) and joins all but stdin's.
- Tests: `network::tests` (lines → commands, a bad line → an error
  line, closed → `quit` once; the engine on stdout: nothing until
  `request_snapshot`, then `hello` and the snapshot, a new snapshot at
  once, again when asked, no second `hello`), `encode::tests` (every
  frame encoded and written by the network), `tests/app.rs` (the
  program built by `app::build` and run, its stdin a pipe: `hello`, a
  snapshot with the five workstreams and **no mail link to outside the
  engine**, `loaded`, 512² frames while acknowledged, no errors, `quit`
  ends it).
- **VS Code, through the same pipes** (owner, 2026-12-05: "What about
  communication with vscode? That should also be handled in the network
  workstream"; then "Could we do stuff through stdin/stdout?", over a
  socket of its own): **`DescribeEngine`** in the network's Parallel
  phase. Quiet until the first `request_snapshot` on stdin (the
  extension writes it when it starts the program, so one run by hand
  prints no snapshots); then `hello` (enso-protocol's `ClientMessage`,
  app name from `add_network(.., app)`) and the newest snapshot
  (`enso_vscode::graph`), a new one whenever the main thread publishes
  one, and the newest again on each `request_snapshot`. Its lines go out
  through `WriteStdout`, among the events. No socket, no reader
  workstream, no address: the extension routes these lines to a session
  of its own (enso-vscode.md, "Piped sessions").

## Under Workstreams

The binary publishes its block engine (all its workstreams) when it
changes (owner, 2026-12-04: "have the engine of this helper process
displayed under workstreams"), on its stdout once the extension asks
(`DescribeEngine`, above): no socket, so `ENSO_VSCODE` means nothing
to it (the extension doesn't pass it on). Its app name is `material
preview · <material>`; its session goes when it stops.

## Files

- `src/lib.rs`: `Preview` (`new(mail, content, path)`, `command`,
  `reload_if_changed`, `reload`, `frame(time, &mut delta)`: the scene in
  a sim `World`, each frame the `RenderDelta` of what changed),
  `watch(content, path)`, `Command`, `Event`, `Image::jpeg`.
- `src/app.rs`: `build` (the engine, its workstreams added and linked)
  and `App::run`; `src/blocks.rs`, `src/viewport.rs`: above.
- `src/assets.rs`: `Assets`: what content would do. The previewed
  material is compiled with `load_file::<MaterialImporter>` from the
  project's content folder (its functions, its textures through
  `ContentPort::direct_in`), the preview's own materials and font from
  `content/` here, meshes and the skeleton made in code; each `Loaded`
  mailed straight to the render workstream's `GpuUploader`, each dropped
  `Resource`'s `Release` too, through an `AssetMail` (a send function
  per kind: the block's forwarders, or `AssetMail::to_uploader`'s
  senders in the hand-stepped tests).
- `src/stage.rs`: the scenes (`Stage`) and the camera (`Orbit`):
  - **mesh:** our own material ball (a lathe: a base, a stem, a sphere;
    not Blender's asset, which isn't ours to ship) on a checker floor;
  - **skinned:** a tube on a ten-joint chain, swaying;
  - **sprite:** a big camera-facing sprite and three small tinted ones,
    no floor (an additive sprite on a light floor washes out);
  - **text:** two lines of Noto Sans;
  - **sky:** the material is the sky, the camera looks out (and turns)
    from the origin;
  - **texture:** a camera-facing sprite per output, a card
    (`content/materials/texture_card`: the texture sampled, unlit; `raw`
    1 for a data texture, so its stored numbers show), sized to the
    texture's shape (`card_size`), in a square grid as big as one card
    alone (`CARDS` across: the camera just far enough that it fills the
    frame, owner: "have the texture occupy the full preview window"), or
    the one output `show` names, each named under it when there are several (Noto Sans,
    `content/materials/label`); the camera straight on, not turned. The
    cards are the preview's, not the stage's (`Cards` in lib.rs: made,
    changed or taken away by `Cards::show` after each bake, a material
    resource per card replaced in place).
  Every other scene has the studio sky (`content/materials/studio`), a
  key and a fill light. `Orbit::home(domain)` is each domain's start
  (the stage is by `enso_asset::graph::Domain`).
- `src/network.rs`, `src/encode.rs`: the workstreams (above).
- `src/bin/enso-material-preview.rs`: the arguments, the logger,
  `app::build(..).run()`.
- `tests/preview.rs` (the `Preview` with a render workstream stepped by
  hand): each example project's material per domain draws
  something; a texture graph is drawn the right way up and shape, and
  baked again for a value; the static_mesh project's texture graphs
  draw; a `set` changes the frame and `reset` restores it; a file
  changed to another structure (a parameter: another shader), broken
  (an `error`, the last good one kept) and to another domain (another
  scene) is drawn again.

## Hot reload

Every 250 ms `PreviewMaterial` compares the modified times of the material and
of every `*.function.toml` in the content folder (which functions it reads
is the compiler's to say; they're few). A change compiles it again and
mails the new `Loaded<Material>` under the **same key**
(`Assets::replace_material`): the uploader rebuilds the backend, so the
same `Resource` on the scene now draws the new shader. A new domain
removes the stage and builds the other one (and the camera goes home). A
compile error is sent and the last good material stays.

## Parameter values

Kept by name in `Preview::values` and given to the renderer each frame:
a material parameter on the scene's `MaterialValues`
(`set(&material, Param::<T>::new(name), v)`), a per-instance one (its
field starts with `i`, or it's in `instance_defaults`) on the drawn
entities' `InstanceValues`. They're the preview's only: nothing is
written to the file. They survive a reload; the inspector drops those
whose parameter is gone or changed type.

A texture graph's values aren't the renderer's: they're baked in. A `set`
or `reset` marks it (`Subject::Texture { rebake }`), and `PreviewMaterial`
bakes it again in the same step (`Preview::bake_if_asked`, through
`Assets::bake`: `plan_texture_graph` with the values and the content
folder's pictures, `bake_plan`), as new textures
(`gen:preview/texture-<n>-<output>`), mailed with each card's material
again; the old ones are released when dropped. Its file and the function files reload it as a material's do.

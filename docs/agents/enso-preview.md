# enso-preview

**The material preview** (owner, 2026-12-04: "a material preview window …
run the engine inside of it … the material ball for static mesh and other
defaults for other subrenderers … modify the material's parameters in
bindings … hot reload a shader if its structure changes"). A material
drawn by the real renderer, offscreen, on a stand-in scene for its domain,
streamed to the VS Code material inspector's Preview panel.

Why a process of its own: the inspector is a webview (enso-webview,
WebAssembly drawing with WebGL2 through glow), and the renderer needs
wgpu's native backends (wgpu 30 here has no WebGL backend) and threads
(rayon). So the extension runs `enso-material-preview` through the
project's cargo, like `enso-content-builder`, and the webview shows its
frames (decision log, 2026-12-04).

```sh
cargo run -p enso-preview --bin enso-material-preview -- <content folder> <material, content-relative>
cargo test -p enso-preview                 # every domain's scene, values, hot reload (needs a GPU adapter)
ENSO_PREVIEW_OUT=/some/dir cargo test -p enso-preview   # and save each frame as a PNG, to look at
```

## The protocol (JSON lines)

- **stdin, commands** (`Command`): `frame` (the last frame was shown:
  draw the next), `set { name, value }` (1–4 numbers), `reset { name? }`
  (one, or all, back to the file's), `orbit { yaw, pitch }` (radians,
  added), `home`, `quit` (the network workstream says it to the main
  thread when stdin closes; also accepted on stdin).
- **stdout, events** (`Event`): `loaded { domain }` (at the start and
  after each reload), `frame { width, height, jpeg }` (base64), `error {
  message }`.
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

The process is one block engine with five workstreams (owner,
2026-12-05: "move everything related to networking into a networking
workstream with blocks … your jpeg encoder should be visible as a block
in its own workstream too"), all shown under VS Code's Workstreams:

```text
 render   (main thread, stepped once per frame by `Preview::render`)
 network  (its own thread)
 ├─ begin     AwaitMessages: waits on its one inbox, sorts what came
 ├─ parallel  HandleMessages
 │  ├─ parse commands   ParseCommands ──mail──▶ main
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
  encoder's frames, the main thread's `loaded` and errors) and engine
  snapshots to publish, all come in there. Begin
  waits for mail with no time limit, so the thread sleeps until there's
  work (owner, 2026-12-05: "I don't want the thread to idle"), and sorts
  it onto tagged outputs the Parallel blocks take.
  `ParseCommands` mails commands through its outbox, `NetworkHandles::commands`:
  the preview's main thread listens to it (`NetworkHandles::listen`),
  the scene editor's helper links it to its editor workstream;
  a line it can't read goes to `WriteStdout` (linked by `HandleMessages`) as an
  `error`; `request_snapshot` isn't a command: it sets `asked` for
  `DescribeEngine`.
- **stdin** (`ReadStdin`, `add_stdin`, only the binary adds it: stepping
  it reads the process's stdin; `ReadStdin::from(source)` and
  `add_reader` read any `BufRead` instead, as the helper's test does): one line per step, blocked until it
  comes, mailed as `NetworkMail::Line`; at the end `Closed`, and it stops
  asking for steps. A read of stdin can't be cancelled portably, so
  stopping doesn't wait for this thread (`Threads::start(.., join:
  false)`): it ends with the process.
- **encode** (`src/encode.rs`): `AwaitFrames` hands on **every** frame
  (not `AwaitMail`, which keeps only the newest: a frame skipped would
  never be acknowledged, and the preview would stall with it in flight).
  `JpegEncoder` mails each as a `frame` event to the network's inbox
  (`engine.connect_mail`); one that fails is an `error` and goes back
  as `unsent`, which the main thread counts as acknowledged.
  `EncodeHandles` gives its `frames` inbox and `unsent` outbox, to link
  to blocks (the helper does) or to post and listen from a main thread
  (`sender`, `listen_unsent`: the preview does).
- **The main thread** owns the engine: adds the network, encode and
  stdin workstreams, starts each on a
  `WorkstreamThread` (`Threads`), then lets
  `Preview::new` add render. Its loop drains the commands, watches the
  files, mails the engine's snapshot when `revision()` changes, and
  draws when a frame is due and fewer than two are in flight (sleeping
  until then; 1 ms polls while waiting for an acknowledgement, since a
  `MailReceiver` can't be waited on). `quit` halts every thread (waking
  waits) and joins all but stdin's: it ends
  ~10 ms after stdin closes, or after a `quit` with stdin still open.
- Tests: `network::tests` (lines → commands, a bad line → an error
  line, closed → `quit` once; the engine on stdout: nothing until
  `request_snapshot`, then `hello` and the snapshot, a new snapshot at
  once, again when asked, no second `hello`), `encode::tests` (every
  frame encoded and written by the network).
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

- `src/lib.rs`: `Preview` (`new(engine, content, path, size)`,
  `command`, `reload_if_changed`, `reload`, `render(engine, time) ->
  Image`), `Command`, `Event`, `Image::jpeg`. Built like enso-visual's
  example harness: a `Gpu`, an `OffscreenTarget`, `runtime::root(…,
  Target::offscreen, Passes::ALL)` as a workstream added to the engine
  it's given, and stepped by hand (only that one); the scene in a sim
  `World`, sent each frame as the `RenderDelta` of what changed.
- `src/assets.rs`: `Assets`: what content would do. The previewed
  material is compiled with `load_file::<MaterialImporter>` from the
  project's content folder (its functions, its textures through
  `ContentPort::direct_in`), the preview's own materials and font from
  `content/` here, meshes and the skeleton made in code; each `Loaded`
  mailed straight to the render workstream's `GpuUploader`, each dropped
  `Resource`'s `Release` too.
- `src/stage.rs`: the scenes (`Stage`) and the camera (`Orbit`):
  - **mesh:** our own material ball (a lathe: a base, a stem, a sphere;
    not Blender's asset, which isn't ours to ship) on a checker floor;
  - **skinned:** a tube on a ten-joint chain, swaying;
  - **sprite:** a big camera-facing sprite and three small tinted ones,
    no floor (an additive sprite on a light floor washes out);
  - **text:** two lines of Noto Sans;
  - **sky:** the material is the sky, the camera looks out (and turns)
    from the origin.
  Every other scene has the studio sky (`content/materials/studio`), a
  key and a fill light. `Orbit::home(kind)` is each domain's start.
- `src/network.rs`, `src/encode.rs`: the workstreams (above).
- `src/bin/enso-material-preview.rs`: the main thread (above), the
  workstream threads (`Running`), the logger.
- `tests/preview.rs`: each example project's material per domain draws
  something; a `set` changes the frame and `reset` restores it; a file
  changed to another structure (a parameter: another shader), broken
  (an `error`, the last good one kept) and to another domain (another
  scene) is drawn again.

## Hot reload

Every 250 ms the binary compares the modified times of the material and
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

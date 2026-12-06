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
  JPEG quality 85, about 20 KB each. A hidden or slow view isn't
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
 network  (its own thread)                    encode (its own thread)
 ├─ begin     AwaitTraffic                    ├─ begin     AwaitFrames
 ├─ parallel  Network                         ├─ parallel  JpegEncoder ──mail──▶ network
 │  ├─ commands  ReadCommands ──mail──▶ main  └─ end       Repeat
 │  ├─ events    WriteEvents  (stdout)
 │  └─ vscode writer  WriteVsCode (enso-vscode)
 └─ end       Repeat
 stdin          (its own thread)  ReadStdin ──mail──▶ network
 vscode-reader  (its own thread)  ReadVsCode<Traffic> (enso-vscode) ──mail──▶ network
```

Every thread but the main one is a workstream's (owner, 2026-12-05:
"It is fine if main is not part of the blocks system, but everything else
should be"; reader workstreams chosen over one thread waiting on
everything, which stdin can't do portably).

- **Shared with the scene editor's helper** (enso-editor, 2026-12-05):
  the network, stdin and encode workstreams, `Threads` and `ErrorLog`.
  Only the command reader is generic (`ReadCommands<C: Commands>`,
  `add_network::<C>`; `Commands::quit` is what stdin closing says);
  events travel as JSON lines already made (`Traffic::Send(String)`,
  `Traffic::event(&e)`, `Traffic::error(message)`), and the encoder
  writes `frame` events itself: both programs' `frame` and `error`
  events have the same shape.
- **network** (`src/network.rs`): everything to and from the outside.
  One inbox, `Traffic`: a block waits on one inbox at a time
  (`Io::wait`), so lines read from stdin, events to write (the
  encoder's frames, the main thread's `loaded` and errors) and engine
  snapshots to publish, and what VS Code said, all come in there. Begin
  waits for mail with no time limit, so the thread sleeps until there's
  work (owner, 2026-12-05: "I don't want the thread to idle"), and sorts
  it onto tagged outputs the Parallel blocks take.
  `ReadCommands` mails commands to the main thread (`engine.listen`);
  a line it can't read goes to `WriteEvents` (linked by `Network`) as an
  `error`.
- **stdin** (`ReadStdin`, `add_stdin`, only the binary adds it: stepping
  it reads the process's stdin): one line per step, blocked until it
  comes, mailed as `Traffic::Line`; at the end `Closed`, and it stops
  asking for steps. A read of stdin can't be cancelled portably, so
  stopping doesn't wait for this thread (`Threads::start(.., join:
  false)`): it ends with the process.
- **encode** (`src/encode.rs`): `AwaitFrames` hands on **every** frame
  (not `AwaitMail`, which keeps only the newest: a frame skipped would
  never be acknowledged, and the preview would stall with it in flight).
  `JpegEncoder` mails each as a `frame` event to the network's inbox
  (`engine.connect_mail`); one that fails is an `error` and goes back
  as `unsent`, which the main thread counts as acknowledged.
- **The main thread** owns the engine: adds the network (with its
  `vscode-reader`), encode and stdin workstreams, starts each on a
  `WorkstreamThread` (`Threads`), then lets
  `Preview::new` add render. Its loop drains the commands, watches the
  files, mails the engine's snapshot when `revision()` changes, and
  draws when a frame is due and fewer than two are in flight (sleeping
  until then; 1 ms polls while waiting for an acknowledgement, since a
  `MailReceiver` can't be waited on). `quit` halts every thread (waking
  waits, shutting the reader's socket) and joins all but stdin's: it ends
  ~10 ms after stdin closes, or after a `quit` with stdin still open.
- Tests: `network::tests` (lines → commands, a bad line → an error
  line, closed → `quit` once), `encode::tests` (every frame encoded and
  written by the network), and in `network::tests` against a
  `TcpListener`: `hello`, the snapshot, `request_snapshot` answered, the
  host's going noticed (the network and `vscode-reader` stepped by hand,
  the network only once mail is on its way, since its Begin waits for it
  with no time limit).
- **VS Code** (owner, 2026-12-05: "What about communication with vscode?
  That should also be handled in the network workstream"; "It is fine if
  the networking workflow blocks"): enso-vscode's blocks, arranged here.
  - **`vscode-reader`** (`ReadVsCode<Traffic>`, added by `add_network` when
    there's an address): connects (up to 1 s, again 2 s after failing or
    losing it), reads the host's lines blocked until one comes, and mails
    each as `Traffic::Host`: `Connected(socket)`, `Heard(message)` or
    `Lost`. A read blocks where mail can't wake it, hence its own
    workstream; stopping shuts its socket (`Io::blocking`).
  - **`WriteVsCode`** in the network's Parallel phase does the writing, with
    plain blocking writes (2 s at most). Connected: `hello`, then the
    newest snapshot. A new snapshot or `request_snapshot`: the newest
    again. A write that fails shuts the socket, so the reader says `Lost`
    and reconnects.

  The protocol is enso-protocol's, so the extension sees no difference.
  With VS Code not listening it still draws 60 frames a second.

## Under Workstreams

Like a running engine (and `enso-content-builder`), the binary connects
to the VS Code extension (the network workstream's `WriteVsCode` block,
above) and publishes
its block engine (all its workstreams) when it changes (owner,
2026-12-04: "have the engine of this helper process displayed under
workstreams"). The extension starts it with `ENSO_VSCODE` set to where
its window listens (`enso.host`, `enso.port`); run by hand, the default
address; `ENSO_VSCODE=off` doesn't connect. Its app name is `material
preview · <material>`, so a preview restarted (its tab hidden and shown)
replaces its disconnected predecessor in the list.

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

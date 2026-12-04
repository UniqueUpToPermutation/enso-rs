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
  added), `home`.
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
  makes ~580 frames a second), and encoding runs on a thread of its own
  (`encode_frames`), overlapping the next frame's drawing.
- It runs until stdin closes. Warnings go to stderr (the extension's
  log); `log::error!`s (the renderer's: a shader that doesn't build) are
  sent as `error` events by the binary's logger.

## Under Workstreams

Like a running engine (and `enso-content-builder`), the binary connects
to the VS Code extension with enso-vscode's `RemoteClient` and publishes
its block engine (the render workstream) when it changes (owner,
2026-12-04: "have the engine of this helper process displayed under
workstreams"). The extension starts it with `ENSO_VSCODE` set to where
its window listens (`enso.host`, `enso.port`); run by hand, the default
address; `ENSO_VSCODE=off` doesn't connect. Its app name is `material
preview · <material>`, so a preview restarted (its tab hidden and shown)
replaces its disconnected predecessor in the list.

## Files

- `src/lib.rs`: `Preview` (`new(content, path, size)`, `command`,
  `reload_if_changed`, `reload`, `render(time) -> Image`), `Command`,
  `Event`, `Image::jpeg`. Built like enso-visual's example harness: a
  `Gpu`, an `OffscreenTarget`, `runtime::root(…, Target::offscreen,
  Passes::ALL)` as a workstream stepped by hand; the scene in a sim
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
- `src/bin/enso-material-preview.rs`: the loop (commands on a reader
  thread through a channel; `recv_timeout` paces it), the encoder
  thread (frames in flight counted in an `AtomicU32` the two threads
  share), the logger.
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

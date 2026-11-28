# enso-remote, enso-protocol, enso-inspector, the VS Code extension

Inspecting a running enso from VS Code. Four pieces:

| Piece | Where | Role |
|---|---|---|
| `enso-protocol` | `crates/enso-protocol` | The wire types (serde only, so it builds for WebAssembly) |
| `enso-remote` | `crates/enso-remote` | `RemoteClient`: connects the app to the host, sends snapshots; `graph()` converts `EngineSnapshot` → `EngineGraph` |
| `enso-inspector` | `crates/enso-inspector` | The graph viewer for the webview: `enso_ui::GraphView` in an eframe web app (WebAssembly) |
| extension | `tools/vscode-enso` | Plain JS: socket server, sidebar tree, webview hosting `enso-inspector` |

```
enso app                        VS Code extension host (Node)          webview (Chromium)
────────                        ─────────────────────────────          ──────────────────
Engine::snapshot ─▶ RemoteClient ──TCP──▶ sessions.js ──postMessage──▶ main.js ─▶ WebInspector (wasm)
   (on revision change)  thread          extension.js  ◀─postMessage── request_snapshot
```

## Who listens

The **extension listens** (`127.0.0.1:7878`, setting `enso.port`) and
**enso connects** (`ENSO_REMOTE`: unset = default address, `off` = never).
So enso can start before or after VS Code and either can restart; the
client retries every 2 s. Several enso processes can connect at once
(sessions). Loopback by default: the engine's structure isn't offered to
the network.

## Protocol (version 1)

Newline-delimited JSON over TCP: one UTF-8 object per line, each with a
`type`. **Unknown types and unknown fields are ignored** by both sides, so
either can add messages without breaking the other; only an incompatible
change bumps `PROTOCOL_VERSION` (`enso-protocol`).

enso → host:

```json
{"type":"hello","protocol":1,"app":"enso","pid":4242}
{"type":"snapshot","engine":{ "revision": 7, "workstreams": [...], "mail_links": [...] }}
```

- `hello` first on every connection; then the latest `snapshot` (if any),
  then a snapshot whenever the engine's revision changes or the host asks.
- `engine` is `EngineGraph`: `workstreams[]` each with `id`, `label`,
  `realtime`, `root`, `blocks[]` (root first, parents before children;
  `id`, `label`, `path`, `type_name`, `parent`, `children`, `order` =
  position in execution order, `interfaces[]`), `links[]` (port links,
  `{from, to}` interface IDs) and `mail_links[]` (in-tree mailbox links);
  plus top-level `mail_links[]` made by the engine (`to: null` = a listener
  outside any block).
- Interfaces: `id`, `label`, `path`, `kind` (`in`/`out`/`inbox`/`outbox`),
  `type_name`, `merge` (`single`/`append`/`sum`), `exposed`, `knob`.
- **IDs are strings.** Blocks: UUIDs. Interfaces: `"<uuid>:<key as 16 hex
  digits>"`. Keys are 64-bit, which JavaScript numbers would round.

host → enso:

```json
{"type":"request_snapshot"}
```

The webview speaks the same messages (the extension forwards `hello` and
`snapshot` unchanged), plus view-only ones: `disconnected`, `select`
(`{"block": id}`, from the sidebar), and from the view `ready` and `error`.

## The client (`enso-remote/src/client.rs`)

- A writer thread (connect, `hello`, then sleep on a condvar until there's
  something to send) and a reader thread per connection.
- The app thread only swaps an `Arc` under a mutex in `publish` and
  notifies: it never touches the socket. The app checks
  `Engine::revision()` (a counter) every frame and builds a snapshot only
  when it moved.
- Write timeout 2 s: a stuck host drops the connection, it can't stall
  anything. Mutex poisoning is tolerated (`into_inner`). Connections are
  numbered so a late reader of an old one can't close the new one.
- Logs only on connect/disconnect (`info`), failures at `debug`.

## The snapshot (`enso-block/src/snapshot.rs`)

`Engine::snapshot()` is built from each workstream's control-side
`Layout`, which now also keeps the tree (`parent`, `children`, labels,
type names), `links`, `mail_links` and execution order. So it works while
the runner is on the audio thread. Engine-made links are recovered from
`Control::external` by matching mailbox pointers to inboxes
(`Arc::as_ptr`; inboxes keep their mailbox for life). Block type names
are recorded at registration (`type_name::<B>()`; the root's is passed
through `build_with`/`rebuild`, which are generic over `R: Block`).

`BlockAudioEngine::snapshot()` / `revision()` expose it (re-exported as
`enso_audio::EngineSnapshot`, plain data). Deliberately not on the
`AudioEngine` trait.

## The graph view (`enso-ui/src/graph_view.rs`)

`GraphView::set_graph`, `show` (canvas), `show_tree`, `show_details`.
Read-only. Layout is pure (unit-tested): one lane per workstream; blocks
drawn are those with interfaces of their own or leaves (pure composites
appear only in the tree); column = depth along port links (one pass in
execution order); rows by execution order. Drawing in an `egui::Scene`
(pan/zoom). Edge colours hash the type name, so equal types look alike.

`enso-ui` has a default feature `patch-editor` (egui-snarl + audio);
`enso-inspector` turns it off, which is what keeps cpal and midir out of
the WebAssembly build.

## The WebAssembly build

`cargo xtask inspector`:
1. `cargo build -p enso-inspector --lib --target wasm32-unknown-unknown --profile wasm`
   (profile `wasm`: release, no debug info, `opt-level = "s"`, LTO);
2. `wasm-bindgen --target web` into `tools/vscode-enso/media/inspector/`
   (git-ignored).

- `wasm-bindgen` (crate) is pinned with `=` in the workspace: the CLI
  must be **exactly** the same version. The xtask checks and prints the
  install command.
- eframe on the web renders with **glow (WebGL2)**: `enso-inspector` adds
  the `glow` feature for wasm32 and picks `Renderer::Glow`. wgpu 30 here
  has no WebGL fallback and webviews may lack WebGPU. eframe's default
  `wgpu` feature is still compiled in (workspace default features); turning
  workspace eframe defaults off would shrink the bundle.
- The webview CSP allows `'wasm-unsafe-eval'` (compiling WebAssembly) and
  `connect-src` to the extension's resources (the loader fetches the
  `.wasm`), nothing more. `retainContextWhenHidden` keeps the view's state
  across tab switches.
- Messages cross into Rust as JSON strings (`WebInspector::receive`) and
  out through a JS callback (`post`), so the only schema is the protocol's.

## Testing

- `cargo test -p enso-block` (`tests/snapshot.rs`), `-p enso-protocol`
  (wire shape), `-p enso-remote` (client vs. a fake host: hello, snapshots,
  garbage input, reconnecting), `-p enso-ui` (layout), `-p enso-inspector`
  (messages; draws headless).
- `npm test` in `tools/vscode-enso` (session server vs. a fake enso).
- Not automated: the webview itself. Run the extension (F5 in
  `tools/vscode-enso`) with `cargo run -p enso-remote --example demo`.

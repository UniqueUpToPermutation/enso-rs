# enso-vscode, enso-protocol, enso-webview, the VS Code extension

The VS Code extension (`tools/enso-vscode`) does two things:

- **Projects:** the projects page (*enso: Show Projects*: new-project form
  plus the projects in `enso.projectsFolder` and recently opened ones),
  the Projects view, *enso: New/Open/Run Project*, *enso: Build Content*
  (a terminal in the project running `projects.buildContentCommand()`:
  `cargo run --manifest-path .enso/Cargo.toml -p enso-content --bin
  enso-content-builder`; unlinked → offers *Link*). `projects.js` (no
  `vscode` import, tested) finds and describes projects (reading
  `enso.toml`/`engine.toml` loosely, display only) and creates them by
  running `enso-project new` in the enso source folder (`enso.sourceFolder`,
  else an open workspace folder that is enso, else it asks). Recents live
  in `globalState`. See [design/engine.md](../design/engine.md).
  **Opening adds the project to the current workspace**
  (`updateWorkspaceFolders`, appended: changing the *first* folder would
  restart the extension host); already there → `revealInExplorer`. "Open
  in New Window" (opens the project's `enso.code-workspace`) and "Remove
  from Workspace" also exist.
- **No machine paths in projects (owner's rule).** A project reaches enso
  through `.enso`, a git-ignored link (symlink; junction on Windows,
  `fs.symlinkSync(.., "junction")`) to this machine's enso source.
  `projects.ensoSourceOf(dir)` resolves it; `linkEnso` makes it (never
  replacing a real folder). When a project is in or *added* to the
  workspace (not on every change, so removing enso sticks), an unlinked
  project is linked (`enso.sourceFolder` / an open enso folder / ask) and
  its enso is appended as a folder named `enso` (setting
  `enso.addSourceToWorkspace`). Command *enso: Link Project to enso on
  This Machine…*; the page shows unlinked projects with a Link button.
- **Installing per folder:** VS Code has no per-folder installs; a profile
  (`enso`) associated with the repository does it. `code --profile enso
  --install-extension <vsix>` installs into that profile only, but the
  profile must already exist (the CLI answers "Profile 'enso' not found"
  rather than creating it). Task: *enso: install extension (enso
  profile)*.
- **Inspection**, below.

Renamed 2026-11-28 (owner): extension `vscode-enso` → `enso-vscode`,
crate `enso-remote` → `enso-vscode`, `ENSO_REMOTE` → `ENSO_VSCODE`; then the viewer crate `enso-inspector` → `enso-webview` (`cargo xtask webview`, JS class `EnsoView`), the Rust UI shown in VS Code webviews.

Inspecting a running enso from VS Code. Four pieces:

| Piece | Where | Role |
|---|---|---|
| `enso-protocol` | `crates/enso-protocol` | The wire types (serde only, so it builds for WebAssembly) |
| `enso-vscode` | `crates/enso-vscode` | `RemoteClient`: connects the app to the host, sends snapshots; `graph()` converts `EngineSnapshot` → `EngineGraph` |
| `enso-webview` | `crates/enso-webview` | The graph viewer for the webview: `enso_ui::GraphView` in an eframe web app (WebAssembly) |
| extension | `tools/enso-vscode` | Plain JS: socket server, sidebar tree, webview hosting `enso-webview` |

```
enso app                        VS Code extension host (Node)          webview (Chromium)
────────                        ─────────────────────────────          ──────────────────
Engine::snapshot ─▶ RemoteClient ──TCP──▶ sessions.js ──postMessage──▶ main.js ─▶ EnsoView (wasm)
   (on revision change)  thread          extension.js  ◀─postMessage── request_snapshot
```

## Who listens

The **extension listens** (`127.0.0.1:7878`, setting `enso.port`) and
**enso connects** (`ENSO_VSCODE`: unset = default address, `off` = never).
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

- **A workstream is shown as its root block**: the root's `label` is the
  workstream's (`audio`, `pulse`, `ui`; set by `Engine::add`), so the
  graph view's tree and the sidebar show one row (`pulse  Pulse`), not a
  workstream row over a "(root)" row. Roots from older engines have an
  empty label; the view then shows the type.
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
  `type_name`, `merge` (`single`/`append`/`sum`), `exposed`, `knob`,
  and `schema` if the type implements `Describe` (omitted otherwise, and
  from older engines): `{name, kind: value|struct|enum|list|unknown,
  fields?: [{name, type}], variants?: [{name, fields?}], item?}`, empty
  parts left out. Converted from `enso_core::describe::TypeDesc` by
  `enso_vscode::schema`.
- **IDs are strings.** Blocks: UUIDs. Interfaces: `"<uuid>:<key as 16 hex
  digits>"`. Keys are 64-bit, which JavaScript numbers would round.

host → enso:

```json
{"type":"request_snapshot"}
```

The webview speaks the same messages (the extension forwards `hello` and
`snapshot` unchanged), plus view-only ones: `disconnected`, `select`
(`{"block": id}`, from the sidebar), and from the view `ready` and `error`.

## The client (`enso-vscode/src/client.rs`)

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
- `flush(timeout)`: for short-lived programs (the content builder): waits
  on the condvar until `sent` (set by the writer after each snapshot)
  catches up with `generation`, or the last connect attempt failed
  (`Connecting(Some(_))`: no host, return at once), or the timeout.
  `set_status` notifies, so a failed attempt wakes it.
- **Who connects:** a project's app (the `Runtime`, session = project
  name) and `enso-content-builder` (session = `<project> · content`; its
  graph is the `build` workstream it ran, or nothing if nothing changed).
  Both find the address with `Project::vscode_address()` (`ENSO_VSCODE`,
  else `[vscode] address`). A finished build stays in the sidebar
  (disconnected) until the next build with the same name replaces it.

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
**Icons** are VS Code's own (Codicons, `enso_ui::icons`, font vendored in
`third_party/codicons`, CC BY 4.0): workstream `server-process` / `pulse`
(real-time), composite `symbol-namespace`, leaf `symbol-class` (as the
sidebar), ports `sign-in` / `sign-out`, mailboxes `mail` / `send`. The
font is a lowest-priority fallback of the normal families (its glyphs are
in the private use area), installed by every `show*` call (egui skips a
font it has), so icons are just characters in strings.
`show_details`: identity grid, then **Input Interfaces** and **Output
Interfaces** (split by `is_input`), then **Input Links** (ending at this
block) and **Output Links** (leaving it; a self-link counts as output),
one line each:
`<from> ──▶ <to>`, where the selected block's own end is just its pin's
name and the other end its full place as boxes (workstream › blocks ›
**interface**); a drawn arrow (solid = port, dashed = mailbox; colour as
on the canvas: type for ports, weak for mail, accent between
workstreams). An interface with a `schema` that has parts is a
collapsible row (closed by default): struct fields as `name Type`, list
items as `each`, enum variants (`Key(KeyEvent)` opens straight into the
type; all-unit enums, like `Key`, are one wrapped line), each opening
further. `Type ?` marks a field type without `Describe`. To click headers
open in a preview window from a script, set `animation_time = 0` and
leave ~1 s between clicks, or the clicks land mid-animation. To
look at it without VS Code, a throwaway eframe example that calls
`show_tree`/`show_details` on `enso_vscode::graph(audio.snapshot())`
works (in eframe 0.37 it's `run_ui_native`, which paints no panel:
wrap it in `Frame::central_panel` or the colours mislead).

**Docking.** `enso-webview`'s `Inspector` puts the three views in
dockable tabs (`egui_dock` 0.22, which targets egui 0.37 so it isn't
vendored): `Pane::{Workstreams, Graph, Details}`, a `TabViewer` (`Panes`)
that borrows the `GraphView` per frame, default layout tree | graph |
details (`default_layout`; a split's `fraction` is the share the *old*
node keeps). Panes can't be closed (nothing would bring them back), only
moved, stacked or floated (floating windows stay inside the webview's
canvas); the toolbar's "Reset layout" restores the default. The layout is
not saved between sessions yet (`egui_dock`'s `serde` feature would allow
it). The graph pane has no scroll bars (it pans itself). The panel
behind the dock needs a fill (`panel_fill`), not `Frame::NONE`: on the
web the canvas clears to black, which shows through the tabs' rounded
corners.

`enso-ui` has a default feature `patch-editor` (egui-snarl + audio);
`enso-webview` turns it off, which is what keeps cpal and midir out of
the WebAssembly build.

## The content browser (`enso-webview/src/content.rs`, `contentPanel.js`)

A webview per content folder. The Projects view lists each project's
content folders as its children (`projects.contentFolders`: `content/`,
then every folder named `content` inside a crate = a folder under
`crates/`, up to two levels deep, with a `Cargo.toml`; searched to depth
6, skipping hidden, `target`, `node_modules` and the inside of content
folders; a `**/content` watcher refreshes the tree, workspace only).
Click → `enso.openContent` (hidden from the palette) →
`contentPanel.showContent(ctx, project, log, rel)`; inline **Build** →
`enso.buildContent` with `{ project, content: rel }` →
`buildContentCommand(rel)`: `content` runs the builder with no folders
(→ `target/content`), others pass `"<rel>" "target/<rel>"` (owner's
choice, 2026-11-30: output mirrors the source path). Crate content isn't
loaded by the `content` module yet. The schema is cached per project,
panels per folder. Same wasm module, `<body data-app="content">` →
`EnsoView.start(canvas, post, "content")` → `enso_webview::app`). Docked
panes **Assets | Properties** (egui_dock, as the graph view). The
folder tree is in the **Projects view** instead (owner's choice), under
each content folder: `contentFolder` items (collapsed if they have
folders or files, else leaves) with `contentSubfolder` children
(`content.subfolders`, hidden left out) and then `contentFile` children
(`content.contentFiles`: not hidden, Markdown or `.toml`; icons from the
file icon theme via `resourceUri`), all carrying `{ project, content,
folder, file? }` (`folder` `""` for the content folder, a file's own
folder for a file). Click → `showContent(…, folder, file)`, which sends
the browser `navigate { folder, select? }` (on `ready` for a new panel).
Context menu: New Folder… (folders; also inline on the content folder),
Rename… and Delete (folders and files; a file's `.toml` goes along); names checked by `content.nameProblem` (the
browser's rules, in JS). With the browser open these go to it
(`tellBrowser`: `tree_new_folder` / `tree_rename` / `tree_delete`) so its
Undo covers them; otherwise the extension does them (Delete asks first,
modal: nothing could undo it). Drops on any of these items:
`importInto(…, folder)`. The tree refreshes on `contentPanel.onDidChangeFiles`
(fired after every browser file operation) and on `**/content` /
`**/content/**` create/delete (workspace only, 200 ms debounce).

- **Files stay on the extension side** (webviews can't read them).
  `content.js` (plain Node, tested): `scanContent` (like the build's scan:
  sorted, `/` paths, hidden skipped; Markdown (`.md`, `.markdown`) left
  out: notes, not content (owner's choice); `.toml` files carry their `text`),
  `readPreview` (base64, ≤ 32 MB), `resolveInside` (refuses `..`,
  absolute, backslash, hidden parts; writes must be `.toml`), `describe`.
  `contentPanel.js` sends `content` on open and on every change (a
  `FileSystemWatcher` on `content/**`, 150 ms debounce), answers `read`,
  does `write`/`delete`/`create_folder`/`trash`/`stash`/`restore`/
  `rename`/`import`/`open`/`reveal`/`build`/`describe` (file operations:
  `content.js` `fileOps(root, stashDir, trashFn)`, tested in Node with a
  fake trash). Message list:
  the doc comment at the top of `content.rs`.
- **The schema comes from Rust:** `enso-content-builder --describe`
  prints `enso_protocol::content::ContentSchema` (kinds, config file
  names, extensions, properties with docs, defaults and editors), run
  through the project's `.enso` link (first time: compiles the builder;
  cached per project for the session, "Try again" re-runs it). Not linked
  → a `schema_error` saying so.
- **Layers** as the build's plan: defaults → `<kind config>` in each
  folder from the top down → `<file>.toml`. A selected file edits its own
  TOML; nothing selected (click the background) edits the current
  folder's, one collapsible section per kind. `resolve` gives inherited
  values + their source file per property; a file above that won't parse
  is skipped with a warning; the edited file not parsing disables the
  editor (writing would lose it).
- **Read-only until modified** (owner's choice): each row has a pencil
  toggle; "modified" == "key present in this layer's TOML". On →
  `Set` with the inherited value (writes the key, creating the file);
  off → `Reset` (removes the key). Unmodified editors are disabled and
  show the inherited value. No separate reset button.
- **Writing:** `edit_toml` with `toml_edit` (keeps comments, layout, a
  value's trailing comment; a removed key's leading comment moves to the
  next key or the end). Floats are rounded to 4 decimals. Edits wait in
  `pending` until 0.4 s without changes, then `write`, or `delete` once
  the file has **no keys** left (comments alone don't keep it); the UI
  reads through `pending` so it never jumps back.
- **Undo/redo** (`enso-webview/src/history.rs`): `History` of `Action`s
  (plain data), each knowing the `FileRequest`s that undo/redo it.
  `Settings { path, before, after }` is recorded at `flush` (a run of
  edits = one step: `Pending.before` is the text when the run started;
  a run that ends where it began records nothing); undo/redo first flush.
  `Created` (new folder, drops: `imported`) undoes by `stash` (move into
  the panel's stash) and redoes by `restore`. `Deleted` = `trash`
  (copy into the stash, then `vscode.workspace.fs.delete(useTrash)`):
  VS Code can't restore from the OS trash, so undo `restore`s the stash
  copy. `Renamed { pairs }` reverses the pairs. Stash names `s1`, `s2`, …
  per panel; the stash is a temp folder the panel deletes when closed
  (with the history). Requests are applied to the view at once
  (`apply_locally`; `restore` waits for the listing the extension sends
  after every op). Shortcuts (not while a text box has focus):
  Ctrl/Cmd+Z, Ctrl/Cmd+Shift+Z or Ctrl+Y, Delete or Cmd+Backspace,
  F2; plus Undo/Redo toolbar buttons naming the step. A failed op
  comes back as `op_error` (shown in the toolbar, logged).
- **Delete / rename** (context menus on tiles, and on folders in the Projects view; not the
  top folder): a file takes its `<file>.toml` along (deleted together,
  renamed together). Rename uses the new-folder name rules (case-only
  changes allowed), selects the stem, and moves the view's paths
  (`move_locally`), so the current folder and selection follow.
- **Drag and drop** (page JS, `media/main.js` `acceptDrops`, capture
  listeners so eframe's own canvas handlers don't run): `drag_hover(x, y)`
  / `drag_end()` tell the app where the pointer is (CSS px from the
  canvas = egui points); `drop_target(x, y)` = first of last frame's
  `drop_zones` containing it: folder tiles, then the assets
  pane (→ the folder shown). Explorer drags carry
  `application/vnd.code.uri-list` / `text/uri-list` → `import { target,
  uris }` (the extension copies with `fs.cp`); OS drags are read with
  `webkitGetAsEntry` (folders recursively, hidden skipped, ≤ 512 MB) →
  `import { target, files: [{path, data | dir}] }`. Taken top-level names
  get ` (2)` (`uniqueName`, before the extension). The extension answers
  `imported { paths }`, which the view records as `Created`.
  **VS Code opens files dropped on any editor tab, webviews included,
  unless Shift is held**, and webviews can't opt out. So there are two
  Shift-free ways in: the **Import** menu (Files… / Folders…:
  `import_dialog { target, folders }` → `showOpenDialog`; Windows and
  Linux pickers can't take both at once) and **dropping on a content
  folder (or a folder in it) in the Projects view** (`createTreeView`
  with a `dragAndDropController`, `text/uri-list`; trees take drops
  directly) → `contentPanel.importInto`, through the open browser's `importers`
  entry when there is one (so it's undoable there), else a plain copy.
  The browser shows the Shift hint (`DROP_HINT`) in the Import menu, the
  background menu and empty folders.
- **New folders:** "New Folder" in the Assets toolbar, or right-click the
  background or a folder in the tree → a name row (Enter creates, Escape
  cancels). `new_folder_path` refuses empty names, leading dots (hidden:
  the build skips them), a trailing dot, `/ \ < > : " | ? *` and control
  characters (what Windows forbids, so projects stay portable) and names
  taken by a folder or file *ignoring case* (Windows and macOS). The view
  adds it at once and sends `create_folder`; the extension `mkdir`s it
  (not recursive) and resends the listing.
- **Previews:** requested per visible tile (again when `mtime` changes),
  decoded one per frame: png/jpg via `image` (thumbnail ≤ 256 px, size
  kept for the facts line); ttf/otf added as an egui font family of their
  own (`content:<path>@<mtime>`, after a magic-number check; egui skips a
  font it can't parse) and drawn as "Aa". Settings files aren't tiles: a
  dot on a tile means it has its own `.toml`. Double-click opens a file,
  right-click: Open / Reveal / open its settings file.
- Tests: `cargo test -p enso-webview` (layers, edits and comments,
  debounce, listing filter, previews incl. broken input, drawing headless),
  `npm test` (`test/content.test.js`).

## The WebAssembly build

`cargo xtask webview`:
1. `cargo build -p enso-webview --lib --target wasm32-unknown-unknown --profile wasm`
   (profile `wasm`: release, no debug info, `opt-level = "s"`, LTO);
2. `wasm-bindgen --target web` into `tools/enso-vscode/media/webview/`
   (git-ignored).

- `wasm-bindgen` (crate) is pinned with `=` in the workspace: the CLI
  must be **exactly** the same version. The xtask checks and prints the
  install command.
- eframe on the web renders with **glow (WebGL2)**: `enso-webview` adds
  the `glow` feature for wasm32 and picks `Renderer::Glow`. wgpu 30 here
  has no WebGL fallback and webviews may lack WebGPU. eframe's default
  `wgpu` feature is still compiled in (workspace default features); turning
  workspace eframe defaults off would shrink the bundle.
- The webview CSP allows `'wasm-unsafe-eval'` (compiling WebAssembly) and
  `connect-src` to the extension's resources (the loader fetches the
  `.wasm`), nothing more. `retainContextWhenHidden` keeps the view's state
  across tab switches.
- Messages cross into Rust as JSON strings (`EnsoView::receive`) and
  out through a JS callback (`post`), so the only schema is the protocol's.

## Testing

- `cargo test -p enso-block` (`tests/snapshot.rs`), `-p enso-protocol`
  (wire shape), `-p enso-vscode` (client vs. a fake host: hello, snapshots,
  garbage input, reconnecting), `-p enso-ui` (layout), `-p enso-webview`
  (messages; draws headless).
- `npm test` in `tools/enso-vscode` (session server vs. a fake enso).
- Not automated: the webview itself. Run the extension (F5 in
  `tools/enso-vscode`) with `cargo run -p enso-vscode --example demo`.

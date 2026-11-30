# enso for VS Code

- **Projects:** see your enso projects and create new ones (*enso: Show
  Projects*, the **Projects** view in the enso sidebar, or *File → New
  File… → enso Project*). Open or run them from there.
- **Inspection:** a running enso shows every workstream, its block tree,
  and the compute graph (blocks, port links, mailbox links, execution
  order).

## Projects

An enso project is a folder (and Cargo workspace):

```
my-show/
├── enso.toml          the project's name
├── config/engine.toml which modules the engine creates, and their settings
├── content/           textures, sounds, ...
└── crates/            the project's code: app (the binary), pulse (an example module)
```

Creating one runs enso's own tool from the enso source folder (setting
`enso.sourceFolder`; if it's not set and no open folder is enso, you're
asked once). The first time, that compiles the tool, so it takes a minute.
New projects go in `enso.projectsFolder` (default `~/source/repos/enso-projects` if `~/source/repos` exists, else `~/enso-projects`),
which the page also lists, along with projects opened recently.

**Opening a project adds it to the current workspace** (*Add to
Workspace*), next to enso itself, so the extension, its inspection server
and your profile stay with you. A single-folder window becomes an untitled
multi-root workspace; *File → Save Workspace As…* keeps that set of
folders. *Open in New Window* is still there, and *Remove from Workspace*
takes a project out again (nothing is deleted).

**No project names a path on your machine.** A project reaches enso
through `.enso`, a git-ignored link inside it to this machine's enso
source folder. When a project joins the workspace (or a window starts
with one) and its link is missing or broken (a fresh clone, another
machine, a moved checkout), the extension makes it, from
`enso.sourceFolder` or an open enso folder, or asks you. *enso: Link
Project to enso on This Machine…* (and **Link to enso…** on the page,
shown for unlinked projects) does it by hand.

**enso comes along.** The enso a project is linked to is also added to
the workspace, as a folder named `enso`, unless it's already there
(setting `enso.addSourceToWorkspace`). Removing it again sticks until the
next project is added. *Open in New Window* opens the project's
`enso.code-workspace` (the project and `.enso`, both relative), which
works even where this extension isn't installed.

Run a project with **Run** on the page, the inline ▶ in the Projects view,
or `cargo run -p app` in the project. It connects here, and its graph
opens.

**Build Content** (on the page, or the inline 📦 in the Projects view)
compiles what changed in the project's `content/` into `target/content/`
in a terminal (`enso-content-builder`, run through the project's `.enso`
link). Running the project does this too, when it starts.

```
enso app ──TCP, JSON lines──▶ this extension (listens on 127.0.0.1:7878)
                                 ├─ sidebar: sessions → workstreams → blocks
                                 └─ webview: the graph viewer, Rust compiled to WebAssembly
```

The extension **listens** and enso **connects**, so start them in any order;
either side can restart and they find each other again (enso retries every
2 s).

## Setup

```sh
# once: the WebAssembly target and the matching wasm-bindgen
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked

# build the graph viewer into media/webview/ (again after changing it)
cargo xtask webview
```

Then load the extension, either:

- **For development:** open `tools/enso-vscode` in VS Code and press F5. A
  second window opens with the extension loaded (on the enso repository).
- **Installed, only for enso (recommended):** VS Code can't install an
  extension into a folder, but a **profile** does the same job: it has its
  own extensions, and VS Code remembers which profile each folder uses.
  1. With the enso repository open: *Profiles: New Profile…*, name it
     `enso`, **Copy from: Default** (so rust-analyzer and your other
     extensions come along), and use it for this window.
  2. Run the task **enso: install extension (enso profile)** (it builds,
     packages and runs `code --profile enso --install-extension
     enso-vscode.vsix`), then *Developer: Reload Window*.
  3. If you installed it everywhere before: `code --uninstall-extension
     enso.enso-vscode` removes it from the Default profile.

  The extension is then only in windows using the `enso` profile; this
  folder reopens with it. (Installing into a profile needs the profile to
  exist: the CLI won't create one.)
- **Installed everywhere:** `npm run package` in this folder makes
  `enso-vscode.vsix`; install it with *Extensions → … → Install from VSIX*,
  or the task **enso: install extension (all windows)**.

From the repository root in VS Code, the same steps are tasks (*Tasks: Run
Task*): `enso: build webview (wasm)`, `enso: package extension (.vsix)`,
`enso: install extension`, `enso: run remote demo`, `enso: run app`; and
the launch configuration **Run enso extension** (F5) builds the viewer and
opens the development window. `vsce` is pinned (3.2.2) because newer
releases need Node ≥ 20.19.

## Use

1. Run enso: `cargo run -p enso`, or `cargo run -p enso-vscode --example demo`
   for a small made-up engine that rebuilds itself every 3 s.
2. The graph opens when enso connects (setting `enso.openGraphOnConnect`).
   Otherwise use the enso icon in the activity bar, the `enso` status bar
   item, or *enso: Show Compute Graph*.

In the graph: drag to pan, scroll or pinch to zoom, click a block for its
details, hover a pin for its type and ID. **Fit** shows everything;
**Refresh** asks enso for a fresh snapshot. Clicking a block in the sidebar
selects it in the graph.

What you see:

- one **lane per workstream**, each block a box in a column by its depth
  along port links, ordered top to bottom by execution order (`#n`);
- **solid curves:** port links (same step), coloured by the type they carry;
- **dashed grey:** mailbox links inside a workstream;
- **dashed accent:** mailbox links the engine made, usually between
  workstreams; one ending in "host" goes to a listener outside the engine;
- pins: ● port, ■ mailbox, ○ knob (an unconnected input).

## Settings

| Setting | Default | |
|---|---|---|
| `enso.port` | `7878` | Where to listen. Tell enso with `ENSO_VSCODE=127.0.0.1:<port>`. |
| `enso.host` | `127.0.0.1` | Loopback only by default. |
| `enso.openGraphOnConnect` | `true` | Open the graph when enso connects. |
| `enso.projectsFolder` | `~/source/repos/enso-projects` (if `~/source/repos` exists), else `~/enso-projects` | Where new projects go, and where the page looks. |
| `enso.sourceFolder` | (detected) | The enso repository new projects link against. |

`ENSO_VSCODE=off` stops enso connecting at all.

## Code

- `extension.js`: VS Code glue for inspection (tree, status bar, graph panels).
- `projectsPage.js`: the projects page, the Projects view, new/open/run.
- `projects.js`: finding, describing and creating projects, no `vscode`
  import; tested by `npm test` (`ENSO_TEST_CREATE=1` also creates one for real).
- `media/projects.js`: the projects page's script.
- `sessions.js`: the socket server and sessions, no `vscode` import;
  tested by `npm test`.
- `media/main.js`: runs in the webview, loads the WebAssembly viewer
  (`crates/enso-webview`) and relays messages.
- Protocol: `docs/agents/enso-vscode.md`.

Plain JavaScript with `// @ts-check` (VS Code type-checks it as you edit),
so there's no build step for the extension itself.

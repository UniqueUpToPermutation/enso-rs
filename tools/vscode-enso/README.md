# enso for VS Code

Inspect a running enso from VS Code: every workstream, its block tree, and
the compute graph (blocks, port links, mailbox links, execution order).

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

# build the graph viewer into media/inspector/ (again after changing it)
cargo xtask inspector
```

Then load the extension, either:

- **For development:** open `tools/vscode-enso` in VS Code and press F5. A
  second window opens with the extension loaded (on the enso repository).
- **Installed:** `npm run package` in this folder makes `vscode-enso.vsix`;
  install it with *Extensions → … → Install from VSIX*.

From the repository root in VS Code, the same steps are tasks (*Tasks: Run
Task*): `enso: build inspector (wasm)`, `enso: package extension (.vsix)`,
`enso: install extension`, `enso: run remote demo`, `enso: run app`; and
the launch configuration **Run enso extension** (F5) builds the viewer and
opens the development window. `vsce` is pinned (3.2.2) because newer
releases need Node ≥ 20.19.

## Use

1. Run enso: `cargo run -p enso`, or `cargo run -p enso-remote --example demo`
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
| `enso.port` | `7878` | Where to listen. Tell enso with `ENSO_REMOTE=127.0.0.1:<port>`. |
| `enso.host` | `127.0.0.1` | Loopback only by default. |
| `enso.openGraphOnConnect` | `true` | Open the graph when enso connects. |

`ENSO_REMOTE=off` stops enso connecting at all.

## Code

- `extension.js`: VS Code glue (tree, status bar, webview panels).
- `sessions.js`: the socket server and sessions, no `vscode` import;
  tested by `npm test`.
- `media/main.js`: runs in the webview, loads the WebAssembly viewer
  (`crates/enso-inspector`) and relays messages.
- Protocol: `docs/agents/enso-remote.md`.

Plain JavaScript with `// @ts-check` (VS Code type-checks it as you edit),
so there's no build step for the extension itself.

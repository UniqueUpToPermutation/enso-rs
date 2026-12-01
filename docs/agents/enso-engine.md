# enso-engine

Implements [design/engine.md](../design/engine.md): projects, modules, the
runtime and its threads, the project template.

## Files

- `project.rs`: `Project` (`load(root)`, `vscode_address()` (`ENSO_VSCODE`, else `[vscode] address`; shared by the runtime and the content builder), `find(start)` walks up to
  `enso.toml`, `in_memory` for tests), `EngineConfig::parse` (checks
  `engine.toml`; `deny_unknown_fields` on enso's own sections), `Settings`
  (a module's table minus `kind`; `parse::<T>()` via serde).
- `module.rs`: `Module`, `Configure` (derefs to `Context`;
  `add_workstream`), `Context` (`name`, `project`, `content_dir`, `clock`,
  `engine()` lock guard, `shared_engine()`), `Schedule`, `Registry`.
- `services.rs`: `Services`, what modules offer each other by interface
  (`provide::<dyn T>(name, Arc)` / `query::<dyn T>()`, keyed by
  `TypeId::of::<dyn T>()`, stored as `Box<Arc<T>>` in a `dyn Any`). On
  the context: `Configure::provide`, `Context::query`/`provider`. A
  `RefCell` in the `Runtime` (modules are single-threaded); dropped
  after the workstream threads are joined, so services outlive them.
  First provider of an interface wins (`AlreadyProvided`).
- `window.rs`: the window interface between modules: `NativeWindow`
  (raw-window-handle traits + `size()`), `NativeWindowProvider`
  (`window()`: `None` until open). Provided by enso-ui's `winit`, used
  by enso-visual's `render`. Re-exports `raw_window_handle`.
- `runtime.rs`: `Runtime::start` (create → configure → threads → start →
  VS Code client), `update` (module updates, `collect_garbage`, publish on
  revision change), `run` (update at `engine.update_rate` until the
  `StopHandle`), `Drop` (halt + join threads, stop modules in reverse).
  `Tick` is every thread-stepped workstream's step context.
- **Host loop:** `Module::host_loop()` (asked once after `start`) may
  return a `HostLoop`; `Runtime::run` then runs it instead of its sleep
  loop, handing it a `Host` (`update`, `update_period`, `is_stopped`,
  `stop`). One per runtime: a second module asking is a failure (stopped,
  left out). enso-ui's `winit` module uses it (winit's event loop must
  own the main thread on some platforms).
- `modules/audio.rs`: `AudioModule` (`device`, `midi`, `patch`,
  `gain_db`): `BlockAudioEngine::in_engine` with the shared engine; opens
  the device in `configure` (for its sample rate) and plays in `start`;
  `MidiInputs` refreshed every 0.5 s in `update`. No device → silent, not
  a failure.
- `template.rs` + `template/`: `create_project(dir, name, enso)`.
  `{{name}}` substituted; `*.toml.in` → `*.toml`; copies enso's
  `Cargo.lock` (no paths in it). **No file in a project names a path on
  the machine** (owner's rule; `tests/template.rs` scans every generated
  file for the enso and home folders). enso is reached through `.enso`,
  a git-ignored link: `link_enso` (symlink; on Windows `symlink_dir`,
  falling back to a junction via `mklink /J`, which needs no rights;
  give it backslash paths: cmd reads `C:/x` as a switch),
  `linked_enso`. Where enso is comes from `find_enso_source()` at run
  time: `ENSO_SOURCE`, else above the running program, else above the
  current folder. Never `env!("CARGO_MANIFEST_DIR")`: that would bake
  this machine's path into the tool and from there into projects.
- **`exclude = [".enso"]` in the project's workspace is required.** Cargo
  makes path dependencies *inside* a workspace's folder members of that
  workspace, so without it enso's crates are adopted by the project and
  fail to inherit `license.workspace` etc. With it, Cargo walks up from
  `.enso/crates/enso-engine` to `.enso/Cargo.toml` (enso's root, through
  the link). Tried and rejected: a git dependency patched to the local
  checkout in `.cargo/config.toml` (Cargo still fetches the git source,
  even `--offline` fails).
- The template includes `enso.code-workspace` (`.` and `.enso`, both
  relative), which the extension opens for "Open in New Window".
- `bin/enso-project.rs`: `new <folder> [--name] [--enso]`, `link
  <folder> [--enso]` (a fresh clone, another machine, a moved checkout),
  `check <folder>` (also reports the link). The extension runs `cargo run -q -p enso-engine --bin
  enso-project -- new ...` from the enso source folder.
- `lib.rs`: `main(registry)`: a project app's main. Project = first arg,
  else `ENSO_PROJECT`, else found from the current directory.

## Rules and gotchas

- **Module trait isn't `Send`:** modules live on the host thread (audio
  keeps a cpal stream, which isn't `Send` everywhere).
- **Get handles in `configure`:** after it, scheduled runners move to
  their threads and `engine.root::<R>(id)` returns `Taken`. Later, use
  IDs (`listen_id`, `set_id`), e.g. from a snapshot.
- **`Context::name()` returns `&'a str`** (borrowed from the config, not
  from `cx`) so `cx.add_workstream(cx.name(), ...)` compiles.
- **Don't hold an engine guard across a `match` on its result** (the
  guard lives for the whole match); bind the result first. Bit
  `BlockAudioEngine::apply_wiring`.
- **`BlockAudioEngine`** now holds `Arc<Mutex<Engine>>` (`new` makes its
  own; `in_engine(config, engine, label)` joins a shared one). It locks
  only on control threads. This puts `enso_block::Engine` in enso-audio's
  public API (decision 2026-11-28).
- A module whose `configure` fails may leave workstreams in the engine
  (there's no remove yet); they're never stepped.
- The template's `pulse` source is compiled by `tests/template.rs`
  (`#[path]`). Its manifests aren't: check a generated project builds
  standalone after changing them (below).

## Testing

- `cargo test -p enso-engine`: config parsing, runtime (threads tick at
  their rate, ticks in order, shutdown joins, failures isolated, audio
  joins the shared engine with `device = "none"`, services found by
  interface in list order, a second provider fails), template (creates,
  loads, finds from a subfolder, runs `pulse` and reads its outbox by ID).
- A generated project builds on its own (not automated; slow):

  ```sh
  cargo run -p enso-engine --bin enso-project -- new <scratch>/show --name Show
  cd <scratch>/show && CARGO_TARGET_DIR=<enso>/target cargo build --offline -p app
  ```

  Sharing enso's target dir reuses its compiled dependencies (~45 s).

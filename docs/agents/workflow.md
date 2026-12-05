# Workflow

## Environment

Windows 11, NVIDIA RTX 5080 (wgpu picks Vulkan), Rust stable (1.99 as of
2026-11), edition 2024, resolver 3. Both PowerShell and Git Bash are
available.

## Verifying a change

1. `cargo clippy --workspace --all-targets`: no warnings.
   **Known failure (2026-12-01, clippy 0.1.100):** clippy reports an
   error (`needless_range_loop`: "the loop variable `i` is only used to
   index `aawire.segments`") in vendored `third_party/egui-snarl/src/ui/wire.rs`,
   which stops the workspace run. It isn't caused by your change. Lint
   our own crates with
   `cargo clippy --workspace --all-targets --exclude egui-snarl --no-deps`
   (`--no-deps` stops clippy linting egui-snarl as a dependency of
   `enso-ui`). Fixing it means changing vendored code; see
   `third_party/README.md` first. The manifest warning "unused workspace
   dependency `enso-visual`" is also known and unrelated.
2. `cargo test --workspace`. This includes the golden-image tests. If a
   change is *meant* to alter the picture, read the `.actual.png` and
   `.diff.png` to confirm the change is what you intended, then accept
   with `cargo xtask golden accept <name>` and say so in your report. If it
   wasn't meant to, it's a regression: fix it.
3. For renderer changes, also launch the example for a few seconds and check
   stderr for wgpu validation errors or panics (PowerShell):

   ```powershell
   cargo build -p enso-examples --example static_mesh
   $p = Start-Process target\debug\examples\static_mesh.exe -PassThru -RedirectStandardError "$env:TEMP\enso_err.txt"
   Start-Sleep 5; if (-not $p.HasExited) { Stop-Process -Id $p.Id }
   Get-Content "$env:TEMP\enso_err.txt"
   ```

   To test shader hot reload, edit a file in `examples/shaders/` while it
   runs. Expect an `ERROR … failed to compile` line, then `reloaded …` after
   restoring it.
4. You can't see the window. Say so, and ask the owner to check visuals
   (e.g. smooth motion).
5. **The graph views** (the workstream viewer, the material graph, the
   canvas under both) *can* be looked at: the `screenshot` example draws
   either webview view natively and saves a PNG, which you can read.

   ```sh
   enso-content-builder --inspect materials/cube.material.toml <content> <out> > inspection.json
   cargo run -p enso-webview --example screenshot -- material inspection.json shot.png [x,y …]
   cargo run -p enso-webview --example screenshot -- graph engine.json shot.png [workstream ids] [x,y …]
   ```

   `x,y` (logical pixels, half a Retina PNG's) are clicked first, one
   every ten frames (expand a call, open a lane). `engine.json` is an
   `EngineGraph` (`serde_json::to_string(&enso_vscode::graph(&engine.snapshot()))`;
   don't step an engine with an `Inspection` in it to get one: its
   reader waits for VS Code). For a change meant to look the same, shoot
   before (a `git worktree` of the base commit, same target dir) and
   after, and compare the bytes: GraphView's move onto the canvas was
   checked so.

## Shell quirks

- Multi-line commit messages: write the message to a file in the scratchpad
  directory with the Write tool, then run `git commit -F <that file>`.
  PowerShell here-string piping into `-F -` does **not** work, and Bash
  heredocs trigger permission prompts even though `Bash(git:*)` is allowed.
- Run one command per tool call. Chaining with `&&` / `;`, `cd …` prefixes
  and heredocs can't be matched against simple allow rules, so they
  trigger permission prompts.
- Permission allow rules are per tool: `Bash(git:*)` doesn't cover the
  PowerShell tool.

## Cargo conventions

- Add a dependency: first add it to root `[workspace.dependencies]` by hand
  (Cargo has no command for that), then `cargo add -p <crate> <dep>`, which
  writes `dep.workspace = true`.
- Dev-only deps (winit, env_logger) go in `[dev-dependencies]`.
- `[profile.dev.package."*"] opt-level = 3` keeps dependencies fast in debug
  builds. Don't remove it.

## Git

### Branches

`main` is the owner's branch. Agents work on their own branches:

1. At the start of a task, check `git status` and `git branch --show-current`.
   - On `main` with a clean tree: `git switch -c <type>/<short-topic>`.
   - Already on a task branch the owner pointed you to: continue there.
   - Uncommitted changes you didn't make: stop and ask before touching them.
2. One branch per task. Branch names: `<type>/<short-topic>` in kebab-case.
   Types: `feat` (new capability), `fix` (bug), `refactor`, `docs`, `chore`
   (tooling, deps, config), `experiment` (throwaway exploration).
3. Commit only when asked (or when the owner has said to commit as you go).
4. When done, report the branch name and what's on it. **Don't** merge into
   `main`, rebase, force-push, push to a remote or delete branches unless
   the owner asks for that specific action.

### Other conventions
- `Cargo.lock` is committed (application workspace).
- `.claude/settings.json` (shared permissions) is committed; personal
  overrides go in `.claude/settings.local.json`.

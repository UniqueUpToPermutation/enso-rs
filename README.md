# Enso: A Platform for Creating Visual and Audio Experiences

enso is a Rust toolkit for live musical improvisation with visuals: you
play a MIDI keyboard, and enso turns it into sound and graphics in real
time. It comes with a VS Code extension for creating enso projects and
looking inside a running engine (its workstreams and compute graph).

## Installing enso and its VS Code extension

The extension is installed into a VS Code **profile** called `enso`, so it
appears only when you work on enso and its projects, not in every window.
(VS Code can't install an extension into a folder; a profile has its own
extensions, and VS Code remembers which profile each folder uses.)

### 1. What you need

- **Rust** (stable), from [rustup.rs](https://rustup.rs).
- **Node.js** 20 or newer, from [nodejs.org](https://nodejs.org) (to
  package the extension; it has no npm dependencies of its own).
- **VS Code** 1.90 or newer, with the `code` command on your `PATH`: in
  VS Code, run *Shell Command: Install 'code' command in PATH* from the
  Command Palette (on Windows, the installer does this).
- **git**.
- **Linux only:** the ALSA development files for audio and MIDI, e.g.
  `sudo apt install libasound2-dev pkg-config`.

### 2. Download enso

```sh
git clone https://github.com/UniqueUpToPermutation/enso-rs.git
cd enso-rs
cargo build
```

The first build takes a while (it compiles the audio and graphics
libraries); later ones are quick.

### 3. Install the WebAssembly tools (once)

The extension's graph view is Rust compiled to WebAssembly. Add the
target, and the `wasm-bindgen` tool at **exactly** the version in
`Cargo.lock` (they must match):

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
```

If the version in `Cargo.lock` has moved on, `cargo xtask webview`
(below) says so and prints the right command.

### 4. Create the `enso` profile (once)

Open the `enso-rs` folder in VS Code (`code .`), then:

1. Command Palette (Ctrl+Shift+P, or ⇧⌘P on macOS) → **Profiles: New
   Profile…**
2. **Name:** `enso` (lowercase: the install step looks for exactly this).
3. **Copy from:** *Default Profile*, so your other extensions
   (rust-analyzer and the like) come along. An empty profile would have
   none of them.
4. **Create**, then **Use for Current Window**. The window reloads in the
   `enso` profile, and VS Code remembers that profile for `enso-rs`.

### 5. Build and install the extension

In the `enso-rs` window: Command Palette → **Tasks: Run Task** → **enso:
install extension (enso profile)**. It builds the graph view, packages
the extension and installs it into the `enso` profile. Then run
**Developer: Reload Window** (or run **enso: install extension (enso
profile) and reload window**, which reloads for you once the install
succeeds).

The same from a terminal, in `enso-rs` (works in any shell):

```sh
cargo xtask webview
npm --prefix tools/enso-vscode run package
node tools/enso-vscode/scripts/install.js enso
```

### 6. Check that it works

- An **enso** icon appears in the activity bar, and `enso` in the status
  bar.
- Run a small demo engine: **Tasks: Run Task** → **enso: run remote
  demo** (or `cargo run -p enso-vscode --example demo`). Its compute graph
  opens in a tab within a few seconds.

### 7. Make your first project

Command Palette → **enso: New Project…** (or **enso: Show Projects** for
the projects page, or *File → New File… → enso Project*). The first
project takes a minute: it compiles enso's project tool. New projects go
in `~/source/repos/enso-projects` if `~/source/repos` exists, else
`~/enso-projects` (setting `enso.projectsFolder`).

A project opens as a folder of your current workspace, with enso next to
it. Run it with **Run** on the projects page, or `cargo run -p app` in the
project. A project never contains paths to your machine: it reaches enso
through `.enso`, a git-ignored link the extension makes on each machine.

### Updating

```sh
git pull
```

Then run the task **enso: install extension (enso profile) and reload
window**.

### Uninstalling

In a window using the `enso` profile: Extensions view → **enso** →
*Uninstall*. To remove the profile itself: Command Palette → **Profiles:
Delete Profile…**

### If something goes wrong

- **"Profile 'enso' not found"**: step 4 hasn't been done, or the profile
  has another name (it must be exactly `enso`).
- **"`code` isn't recognised"**: see step 1 (*Install 'code' command in
  PATH*), then open a new terminal.
- **The graph tab says the viewer isn't built**: run `cargo xtask webview`,
  then close and reopen the tab.
- **"can't listen on 127.0.0.1:7878"**: another VS Code window already
  has the extension listening. Close it, or change the setting
  `enso.port` and start enso with `ENSO_VSCODE=127.0.0.1:<port>`.
- **The extension isn't in a new window**: that window uses another
  profile. Switch it with *Profiles: Switch Profile*, or open projects
  from the `enso-rs` window, which adds them to its workspace.

More detail: [tools/enso-vscode/README.md](tools/enso-vscode/README.md).

## Running the examples

```sh
cargo run -p enso-visual --example [NAME]   # e.g. static_mesh, notes
cargo run -p enso-examples --example [NAME]  # an engine project in a window, e.g. static_mesh, notes
```

`AGENTS.md` lists the other commands, and `docs/` has the design.

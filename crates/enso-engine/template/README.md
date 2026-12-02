# {{name}}

An enso project.

- `config/engine.toml`: which modules the engine creates, and their settings.
- `content/`: textures, sounds and other assets.
- `crates/`: this project's code. `app` is the binary; add module crates
  next to it and register them in `app/src/main.rs`.

`.enso` is a link to this machine's enso source folder (git-ignored). If
it's missing (a fresh clone, another machine), the enso VS Code extension
makes it when you open the project, or run, from the enso repository:
`cargo run -p enso-engine --bin enso-project -- link <this folder>`.

Open `enso.code-workspace` to get this project and enso in one VS Code
window.

Run it with `cargo run -p app` (or the VS Code task "enso: run project").
With the enso VS Code extension open, the engine's workstreams and compute
graph show up there.

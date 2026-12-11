# {{name}}

An okami project.

- `config/engine.toml`: which modules the engine creates, and their settings.
- `content/`: textures, sounds and other assets.
- `crates/`: this project's code. `app` is the binary; add module crates
  next to it and register them in `app/src/main.rs`.

`.okami` is a link to this machine's okami source folder (git-ignored). If
it's missing (a fresh clone, another machine), the okami VS Code extension
makes it when you open the project, or run, from the okami repository:
`cargo run -p okami-engine --bin okami-project -- link <this folder>`.

Open `okami.code-workspace` to get this project and okami in one VS Code
window.

Run it with `cargo run -p app` (or the VS Code task "okami: run project").
With the okami VS Code extension open, the engine's workstreams and compute
graph show up there.

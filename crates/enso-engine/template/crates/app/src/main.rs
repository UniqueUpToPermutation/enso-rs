//! The project's binary. `cargo run -p app` (from anywhere in the project)
//! starts the engine with the modules listed in `config/engine.toml`.
//!
//! The registry is what config can ask for: enso's built-in modules (the
//! engine's `audio`, enso-ui's `winit` window, enso-content's `content`,
//! enso-visual's `render`, enso-sim's `sim`) plus this project's own. Add
//! a module crate to the workspace (`crates/`), depend on it here, and
//! register it.

fn main() -> std::process::ExitCode {
    let mut registry = enso_engine::Registry::builtin();
    enso_ui::register(&mut registry);
    enso_content::register(&mut registry);
    enso_visual::register(&mut registry);
    enso_sim::register(&mut registry);
    enso_engine::main(registry)
}

//! okami's example scenes as **engine projects** (render-blocks.md V3,
//! scenes.md step 5): each is a folder in `projects/` (`okami.toml`,
//! `config/engine.toml`, `content/` with its scene, graph materials,
//! functions, meshes and textures) and a module here with its **game blocks**, the
//! code that moves it.
//!
//! ```text
//! cargo run -p okami-examples --example static_mesh    the window
//! cargo test -p okami-examples                         golden images
//! ```
//!
//! An example runs the real engine ([`run`]): winit, content, render and
//! sim modules, the game's blocks in the sim. The golden tests run the same
//! content and sim modules with an offscreen renderer, stepped by hand on
//! one thread at a fixed step ([`headless`]).

use std::{path::PathBuf, process::ExitCode};

use okami_engine::ModuleError;
use okami_sim::Game;
use glam::Vec4;

pub mod headless;
pub mod chess;
pub mod lights;
pub mod notes;
pub mod signals;
pub mod sky;
pub mod sprites;
pub mod static_mesh;
pub mod tentacles;
pub mod text;

/// What a scene's module gives the sim: its game blocks (and the
/// components its scene file uses).
pub type GameFn = fn(&mut Game<'_>) -> Result<(), ModuleError>;

/// The folder of the project named `name` (`projects/<name>`).
pub fn project_dir(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("projects").join(name)
}

/// Run the project `name` in a window, with `game`'s blocks in its sim,
/// until the window closes; or, started by VS Code's scene editor
/// (`OKAMI_EDITOR`), as its helper (okami-editor).
pub fn run(name: &str, game: GameFn) -> ExitCode {
    let mut registry = okami_engine::Registry::builtin();
    okami_ui::register(&mut registry);
    okami_content::register(&mut registry);
    okami_visual::register(&mut registry);
    okami_sim::register_with_game(&mut registry, game);
    okami_editor::run_project(&project_dir(name), registry)
}

/// A thing's place in a ring of them (`0..` the ring's size, which the
/// game knows): what a game block moves it by.
///
/// In a scene file: `[entity.Orbit] index = 3`.
#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Orbit {
    pub index: u32,
}

impl okami_ecs::Component for Orbit {}

/// Fully saturated colour from a hue in 0..1 (wraps).
pub fn hue(h: f32) -> Vec4 {
    let h = h.rem_euclid(1.0) * 6.0;
    let channel = |offset: f32| (((h + offset) % 6.0 - 3.0).abs() - 1.0).clamp(0.0, 1.0);
    Vec4::new(channel(0.0), channel(4.0), channel(2.0), 1.0)
}

/// The resource at `path` of kind `T`, through content (which must come
/// before the sim): for a game's blocks to hold what they change (a
/// material's parameters).
pub fn load<T: okami_visual::okami_asset::Asset>(
    game: &Game<'_>,
    path: &str,
) -> Result<okami_visual::okami_asset::Resource<T>, ModuleError> {
    let port = okami_visual::okami_asset::ContentPort::<T>::from_engine(&game.context().engine())
        .map_err(|err| -> ModuleError { format!("{path}: nothing loads a {} ({err})", T::KIND).into() })?;
    Ok(okami_visual::okami_asset::registry().load(&port, path))
}

/// Register `T` as a component scene files can hold, named `name`.
pub fn register_component<T>(name: &str) -> Result<(), ModuleError>
where
    T: okami_ecs::Component + Clone + serde::de::DeserializeOwned,
{
    let mut registry = okami_ecs::ComponentRegistry::global().write().unwrap_or_else(|p| p.into_inner());
    registry.add::<T>(name).map_err(|err| -> ModuleError { err.to_string().into() })
}

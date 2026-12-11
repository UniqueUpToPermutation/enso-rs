//! A sun and three coloured lamps over ridged shapes (`projects/lights`,
//! materials.md §6, §8). The scene file holds everything, the lights
//! included: each lamp is one entity with a bulb (`MeshDraw`) and a
//! `Light`. Its tracks move them (docs/design/timeline.md): the lamps'
//! parent turns, each lamp rises and sinks, the cube turns; the renderer
//! takes each light from where its entity is. No game blocks.

use okami_engine::ModuleError;
use okami_sim::Game;

/// The game: nothing; the scene's tracks do the moving.
pub fn game(_game: &mut Game<'_>) -> Result<(), ModuleError> {
    Ok(())
}

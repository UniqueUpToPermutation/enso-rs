//! Sprites: trees standing in a ring, glowing orbs, a spinning decal
//! (`projects/sprites`). The scene file holds them all and animates them
//! with tracks (docs/design/timeline.md): the decal's parent turns, the
//! orbs' parent turns while each orb floats and pulses (its scale), the
//! camera circles. No game blocks.

use enso_engine::ModuleError;
use enso_sim::Game;

/// The game: nothing; the scene's tracks do the moving.
pub fn game(_game: &mut Game<'_>) -> Result<(), ModuleError> {
    Ok(())
}

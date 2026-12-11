//! A conductor's beat running along a row of cubes (`projects/signals`):
//! everything is done by the scene's behaviours (docs/design/behaviours.md),
//! run by the sim's `RunBehaviours`: the conductor signals `beat` every
//! tick, each cube lights up when the beat is its own, the ball spins
//! between beats 0 and 3. No game blocks.

use okami_engine::ModuleError;
use okami_sim::Game;

/// The game: nothing; the scene's behaviours do it all.
pub fn game(_game: &mut Game<'_>) -> Result<(), ModuleError> {
    Ok(())
}

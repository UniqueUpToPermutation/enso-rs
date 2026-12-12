//! A conductor's beat running along a row of cubes (`projects/signals`):
//! everything is done by the scene's behaviours (docs/design/behaviours.md),
//! run by the sim's `RunBehaviours`: the conductor signals `beat` every
//! tick, each cube lights up when the beat is its own, the ball spins
//! between beats 0 and 3. No game blocks; only its
//! signal, defined here.

use okami_engine::ModuleError;
use okami_sim::{BehaviourEnum, Game};

/// The game's signals: all its scenes' behaviours can name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, BehaviourEnum)]
pub enum Signal {
    /// The beat moved on; its value: the cube it's on, from 0.
    Beat,
}

/// The game: its signals; the scene's behaviours do the rest.
pub fn game(game: &mut Game<'_>) -> Result<(), ModuleError> {
    game.signals::<Signal>();
    Ok(())
}

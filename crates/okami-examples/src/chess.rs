//! `projects/chess`: a glTF scene placed as a prefab. No game blocks.

use okami_engine::ModuleError;
use okami_sim::Game;

/// Nothing of its own: the scene file says it all.
pub fn game(_game: &mut Game<'_>) -> Result<(), ModuleError> {
    Ok(())
}

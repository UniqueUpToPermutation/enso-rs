//! `cargo xtask env-brdf`: bakes the environment BRDF table into
//! `crates/okami-asset/src/env_brdf/env_brdf.rg16f` (docs/design/ambient.md).
//!
//! The bake is okami-asset's own file, included here by path: one copy of
//! the maths, and xtask stays free of dependencies (it would otherwise
//! build okami-asset and everything under it).

use std::path::Path;

// Reading the table back (`f16_value`) is okami-asset's, not ours.
#[allow(dead_code)]
#[path = "../../crates/okami-asset/src/env_brdf/bake.rs"]
mod bake;

pub fn write() -> Result<(), String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().ok_or("no workspace folder")?;
    let path = root.join("crates/okami-asset/src/env_brdf/env_brdf.rg16f");
    let started = std::time::Instant::now();
    let bytes = bake::bake();
    std::fs::write(&path, &bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    println!(
        "wrote {} ({}x{} texels, {} samples each, {:.1} s)",
        path.strip_prefix(root).unwrap_or(&path).display(),
        bake::SIZE,
        bake::SIZE,
        bake::SAMPLES,
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

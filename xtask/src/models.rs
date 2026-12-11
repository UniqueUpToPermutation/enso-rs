//! `cargo xtask models`: the example projects' models that aren't in the
//! repository (too big to keep in git), downloaded into their content
//! folders (git-ignored). Credits are in each folder's `CREDITS.md`.
//!
//! Downloads with `curl`, which macOS, Linux and Windows 10+ come with.

use std::{path::Path, process::Command};

/// (where in the workspace, from where, at least how many bytes).
const MODELS: &[(&str, &str, u64)] = &[(
    "crates/okami-examples/projects/chess/content/models/ABeautifulGame.glb",
    "https://raw.githubusercontent.com/KhronosGroup/glTF-Sample-Assets/main/Models/ABeautifulGame/glTF-Binary/ABeautifulGame.glb",
    40_000_000,
)];

pub fn fetch() -> Result<(), String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().ok_or("no workspace folder")?;
    for (path, url, at_least) in MODELS {
        let target = root.join(path);
        if std::fs::metadata(&target).is_ok_and(|m| m.len() >= *at_least) {
            println!("{path}: there already");
            continue;
        }
        println!("{path}: downloading {url}");
        let partial = target.with_extension("part");
        let status = Command::new("curl")
            .args(["--fail", "--location", "--silent", "--show-error", "--output"])
            .arg(&partial)
            .arg(url)
            .status()
            .map_err(|err| format!("couldn't run curl: {err}"))?;
        if !status.success() {
            let _ = std::fs::remove_file(&partial);
            return Err(format!("downloading {url} failed"));
        }
        let bytes = std::fs::read(&partial).map_err(|err| err.to_string())?;
        if bytes.len() < *at_least as usize || !bytes.starts_with(b"glTF") {
            let _ = std::fs::remove_file(&partial);
            return Err(format!("{url}: not the .glb expected ({} bytes)", bytes.len()));
        }
        std::fs::rename(&partial, &target).map_err(|err| err.to_string())?;
        println!("{path}: {} MB", bytes.len() / 1_000_000);
    }
    Ok(())
}

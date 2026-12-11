//! `cargo xtask webview`: build the graph viewer (crate `okami-webview`)
//! to WebAssembly for the VS Code extension.
//!
//! 1. `cargo build -p okami-webview --target wasm32-unknown-unknown --profile wasm`
//! 2. `wasm-bindgen --target web` turns the raw `.wasm` into a module plus
//!    the JavaScript glue that loads it, written to
//!    `tools/okami-vscode/media/webview/` (git-ignored: a build output).

use std::{
    path::{Path, PathBuf},
    process::Command,
};

const TARGET: &str = "wasm32-unknown-unknown";
const PROFILE: &str = "wasm";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

pub fn build() -> Result<(), String> {
    let root = root();
    check_tools(&root)?;

    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    println!("building okami-webview for {TARGET}…");
    let status = Command::new(cargo)
        .current_dir(&root)
        .args(["build", "-p", "okami-webview", "--lib", "--target", TARGET, "--profile", PROFILE])
        .status()
        .map_err(|e| format!("running cargo: {e}"))?;
    if !status.success() {
        return Err("cargo build failed".into());
    }

    let wasm = root.join("target").join(TARGET).join(PROFILE).join("okami_webview.wasm");
    let out = root.join("tools/okami-vscode/media/webview");
    println!("wasm-bindgen → {}", out.display());
    let status = Command::new("wasm-bindgen")
        .arg(&wasm)
        .arg("--out-dir")
        .arg(&out)
        .args(["--target", "web", "--no-typescript"])
        .status()
        .map_err(|e| format!("running wasm-bindgen: {e}"))?;
    if !status.success() {
        return Err("wasm-bindgen failed".into());
    }
    let size = std::fs::metadata(out.join("okami_webview_bg.wasm")).map(|m| m.len()).unwrap_or(0);
    println!("done: {:.1} MB", size as f64 / 1e6);
    Ok(())
}

/// The wasm target and a `wasm-bindgen` matching the crate version in
/// Cargo.lock (they must be identical), with instructions if not.
fn check_tools(root: &Path) -> Result<(), String> {
    let lock = std::fs::read_to_string(root.join("Cargo.lock")).map_err(|e| format!("reading Cargo.lock: {e}"))?;
    let wanted = lock
        .split("[[package]]")
        // Compare whole lines: `lines()` strips `\r` too, and git may check
        // Cargo.lock out with CRLF endings (core.autocrlf on Windows).
        .find(|p| p.lines().any(|l| l == "name = \"wasm-bindgen\""))
        .and_then(|p| p.lines().find_map(|l| l.strip_prefix("version = \"")?.strip_suffix('"')))
        .ok_or("wasm-bindgen isn't in Cargo.lock")?
        .to_owned();
    let install = format!("cargo install wasm-bindgen-cli --version {wanted} --locked");
    let output = Command::new("wasm-bindgen")
        .arg("--version")
        .output()
        .map_err(|_| format!("wasm-bindgen isn't installed; run:\n  {install}"))?;
    let have = String::from_utf8_lossy(&output.stdout);
    if have.split_whitespace().nth(1) != Some(wanted.as_str()) {
        return Err(format!("wasm-bindgen is {}, the project needs {wanted}; run:\n  {install}", have.trim()));
    }
    let targets = Command::new("rustup").args(["target", "list", "--installed"]).output();
    if let Ok(targets) = targets
        && !String::from_utf8_lossy(&targets.stdout).lines().any(|t| t == TARGET)
    {
        return Err(format!("the {TARGET} target isn't installed; run:\n  rustup target add {TARGET}"));
    }
    Ok(())
}

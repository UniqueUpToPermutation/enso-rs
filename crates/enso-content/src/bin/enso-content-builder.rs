//! `enso-content-builder`: compile a content folder (see `enso_content`).
//!
//! ```text
//! enso-content-builder                      # in a project: content/ → target/content/
//! enso-content-builder <content> <out>      # any folders
//! enso-content-builder --force ...          # rebuild everything
//! ```
//!
//! Exits with 1 if any file failed (the others are still built).

use std::{path::PathBuf, process::ExitCode};

use enso_content::{BuildOptions, Importers, build};

const USAGE: &str = "usage: enso-content-builder [--force] [<content folder> <output folder>]";

fn main() -> ExitCode {
    let mut force = false;
    let mut folders = Vec::new();
    for arg in std::env::args_os().skip(1) {
        match arg.to_str() {
            Some("--force") => force = true,
            Some("-h" | "--help") => {
                println!("{USAGE}\n\nWithout folders, builds the project around the current directory:\ncontent/ into target/content/.");
                return ExitCode::SUCCESS;
            }
            Some(flag) if flag.starts_with('-') => {
                eprintln!("unknown option {flag}\n{USAGE}");
                return ExitCode::FAILURE;
            }
            _ => folders.push(PathBuf::from(arg)),
        }
    }
    let (content, out) = match folders.as_slice() {
        [content, out] => (content.clone(), out.clone()),
        [] => match find_project() {
            Some(root) => (root.join("content"), root.join("target").join("content")),
            None => {
                eprintln!("error: not in an enso project (no enso.toml here or above); give the folders\n{USAGE}");
                return ExitCode::FAILURE;
            }
        },
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::FAILURE;
        }
    };

    println!("{} → {}", content.display(), out.display());
    let report = match build(&content, &out, &Importers::builtin(), BuildOptions { force }) {
        Ok(report) => report,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };
    for warning in &report.warnings {
        eprintln!("warning: {warning}");
    }
    for file in &report.compiled {
        println!("  compiled {file}");
    }
    for file in &report.removed {
        println!("  removed  {file}");
    }
    for (file, why) in &report.failed {
        eprintln!("  FAILED   {file}: {why}");
    }
    println!(
        "{} compiled, {} up to date, {} removed, {} failed",
        report.compiled.len(),
        report.up_to_date,
        report.removed.len(),
        report.failed.len()
    );
    if report.failed.is_empty() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

/// The folder with `enso.toml` at or above the current one.
fn find_project() -> Option<PathBuf> {
    let here = std::env::current_dir().ok()?;
    here.ancestors().find(|dir| dir.join("enso.toml").is_file()).map(PathBuf::from)
}

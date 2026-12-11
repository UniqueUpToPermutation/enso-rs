//! Project tool (used by the VS Code extension):
//!
//! ```text
//! okami-project new <folder> [--name <name>] [--repository <okami repository>]
//! okami-project check <folder>
//! ```
//!
//! `new` creates a project from the template: a git repository with okami
//! as the submodule `.okami` (from `--repository`, a URL or a folder;
//! okami's GitHub repository by default), staged for a first commit.
//! `check` loads a project, lists its modules and says which okami commit
//! it builds against (or how to fetch it). Errors go to stderr with exit
//! code 1.

use std::{path::Path, process::ExitCode};

const USAGE: &str = "\
usage: okami-project new <folder> [--name <name>] [--repository <okami repository>]
       okami-project check <folder>
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("new") => new(&args[1..]),
        Some("check") if args.len() == 2 => check(&args[1]),
        _ => Err(USAGE.trim_end().to_owned()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

fn new(args: &[String]) -> Result<(), String> {
    let mut folder = None;
    let mut name = None;
    let mut repository = okami_engine::OKAMI_REPOSITORY.to_owned();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--name" => name = Some(args.next().ok_or("--name needs a value")?.clone()),
            "--repository" => repository = args.next().ok_or("--repository needs a value")?.clone(),
            other if folder.is_none() && !other.starts_with("--") => folder = Some(Path::new(other).to_owned()),
            other => return Err(format!("unexpected argument {other:?}\n{USAGE}")),
        }
    }
    let folder = folder.ok_or(USAGE.trim_end())?;
    let name = name.unwrap_or_else(|| {
        folder.file_name().map_or_else(|| "okami project".to_owned(), |n| n.to_string_lossy().into_owned())
    });
    okami_engine::create_project(&folder, &name, &repository).map_err(|e| e.to_string())?;
    println!("created {name:?} in {} (okami from {repository}), staged for a first commit", folder.display());
    Ok(())
}

fn check(folder: &str) -> Result<(), String> {
    let project = okami_engine::Project::load(folder).map_err(|e| e.to_string())?;
    println!("{}: {} module(s)", project.name(), project.engine().modules.len());
    for module in &project.engine().modules {
        println!("  {} (kind {})", module.name, module.kind);
    }
    match okami_engine::okami_commit(project.root()) {
        Some(commit) => println!("  okami: {} at {commit}", okami_engine::OKAMI_FOLDER),
        None if project.root().join(".gitmodules").is_file() => {
            println!("  okami: not checked out (run `git submodule update --init` in {folder})")
        }
        None => println!(
            "  okami: no submodule (run `git submodule add {} {}` in {folder})",
            okami_engine::OKAMI_REPOSITORY,
            okami_engine::OKAMI_FOLDER
        ),
    }
    Ok(())
}

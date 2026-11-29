//! Project tool (used by the VS Code extension):
//!
//! ```text
//! enso-project new <folder> [--name <name>] [--enso <enso source folder>]
//! enso-project link <folder> [--enso <enso source folder>]
//! enso-project check <folder>
//! ```
//!
//! `new` creates a project from the template; `link` points a project's
//! `.enso` link at an enso source folder (a fresh clone, another machine,
//! a moved checkout); `check` loads a project and lists its modules.
//!
//! The enso source folder is `--enso`, else `ENSO_SOURCE`, else found from
//! where this tool runs (`cargo run -p enso-engine --bin enso-project`
//! runs it from enso's `target/`). Errors go to stderr with exit code 1.

use std::{path::PathBuf, process::ExitCode};

const USAGE: &str = "\
usage: enso-project new <folder> [--name <name>] [--enso <enso source folder>]
       enso-project link <folder> [--enso <enso source folder>]
       enso-project check <folder>
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("new") => new(&args[1..]),
        Some("link") => link(&args[1..]),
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

/// `<folder>` plus `--name` and `--enso` options.
struct Args {
    folder: PathBuf,
    name: Option<String>,
    enso: PathBuf,
}

fn parse(args: &[String], allow_name: bool) -> Result<Args, String> {
    let mut folder = None;
    let mut name = None;
    let mut enso = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--name" if allow_name => name = Some(args.next().ok_or("--name needs a value")?.clone()),
            "--enso" => enso = Some(PathBuf::from(args.next().ok_or("--enso needs a value")?)),
            other if folder.is_none() && !other.starts_with("--") => folder = Some(PathBuf::from(other)),
            other => return Err(format!("unexpected argument {other:?}\n{USAGE}")),
        }
    }
    let enso = enso.or_else(enso_engine::find_enso_source).ok_or_else(|| {
        format!("can't find the enso source folder: pass --enso <folder> or set {}", enso_engine::SOURCE_VAR)
    })?;
    Ok(Args { folder: folder.ok_or(USAGE.trim_end())?, name, enso })
}

fn new(args: &[String]) -> Result<(), String> {
    let args = parse(args, true)?;
    let name = args.name.unwrap_or_else(|| {
        args.folder.file_name().map_or_else(|| "enso project".to_owned(), |n| n.to_string_lossy().into_owned())
    });
    enso_engine::create_project(&args.folder, &name, &args.enso).map_err(|e| e.to_string())?;
    println!("created {name:?} in {}, linked to {}", args.folder.display(), args.enso.display());
    Ok(())
}

fn link(args: &[String]) -> Result<(), String> {
    let args = parse(args, false)?;
    enso_engine::link_enso(&args.folder, &args.enso).map_err(|e| e.to_string())?;
    println!("{}: {} → {}", args.folder.display(), enso_engine::ENSO_LINK, args.enso.display());
    Ok(())
}

fn check(folder: &str) -> Result<(), String> {
    let project = enso_engine::Project::load(folder).map_err(|e| e.to_string())?;
    println!("{}: {} module(s)", project.name(), project.engine().modules.len());
    for module in &project.engine().modules {
        println!("  {} (kind {})", module.name, module.kind);
    }
    match enso_engine::linked_enso(project.root()) {
        Some(enso) => println!("  enso: {}", enso.display()),
        None => println!("  enso: not linked (run `enso-project link {folder}`)"),
    }
    Ok(())
}

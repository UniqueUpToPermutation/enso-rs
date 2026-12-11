//! Project tool (used by the VS Code extension):
//!
//! ```text
//! okami-project new <folder> [--name <name>] [--okami <okami source folder>]
//! okami-project link <folder> [--okami <okami source folder>]
//! okami-project check <folder>
//! ```
//!
//! `new` creates a project from the template; `link` points a project's
//! `.okami` link at an okami source folder (a fresh clone, another machine,
//! a moved checkout); `check` loads a project and lists its modules.
//!
//! The okami source folder is `--okami`, else `OKAMI_SOURCE`, else found from
//! where this tool runs (`cargo run -p okami-engine --bin okami-project`
//! runs it from okami's `target/`). Errors go to stderr with exit code 1.

use std::{path::PathBuf, process::ExitCode};

const USAGE: &str = "\
usage: okami-project new <folder> [--name <name>] [--okami <okami source folder>]
       okami-project link <folder> [--okami <okami source folder>]
       okami-project check <folder>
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

/// `<folder>` plus `--name` and `--okami` options.
struct Args {
    folder: PathBuf,
    name: Option<String>,
    okami: PathBuf,
}

fn parse(args: &[String], allow_name: bool) -> Result<Args, String> {
    let mut folder = None;
    let mut name = None;
    let mut okami = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--name" if allow_name => name = Some(args.next().ok_or("--name needs a value")?.clone()),
            "--okami" => okami = Some(PathBuf::from(args.next().ok_or("--okami needs a value")?)),
            other if folder.is_none() && !other.starts_with("--") => folder = Some(PathBuf::from(other)),
            other => return Err(format!("unexpected argument {other:?}\n{USAGE}")),
        }
    }
    let okami = okami.or_else(okami_engine::find_okami_source).ok_or_else(|| {
        format!("can't find the okami source folder: pass --okami <folder> or set {}", okami_engine::SOURCE_VAR)
    })?;
    Ok(Args { folder: folder.ok_or(USAGE.trim_end())?, name, okami })
}

fn new(args: &[String]) -> Result<(), String> {
    let args = parse(args, true)?;
    let name = args.name.unwrap_or_else(|| {
        args.folder.file_name().map_or_else(|| "okami project".to_owned(), |n| n.to_string_lossy().into_owned())
    });
    okami_engine::create_project(&args.folder, &name, &args.okami).map_err(|e| e.to_string())?;
    println!("created {name:?} in {}, linked to {}", args.folder.display(), args.okami.display());
    Ok(())
}

fn link(args: &[String]) -> Result<(), String> {
    let args = parse(args, false)?;
    okami_engine::link_okami(&args.folder, &args.okami).map_err(|e| e.to_string())?;
    println!("{}: {} → {}", args.folder.display(), okami_engine::OKAMI_LINK, args.okami.display());
    Ok(())
}

fn check(folder: &str) -> Result<(), String> {
    let project = okami_engine::Project::load(folder).map_err(|e| e.to_string())?;
    println!("{}: {} module(s)", project.name(), project.engine().modules.len());
    for module in &project.engine().modules {
        println!("  {} (kind {})", module.name, module.kind);
    }
    match okami_engine::linked_okami(project.root()) {
        Some(okami) => println!("  okami: {}", okami.display()),
        None => println!("  okami: not linked (run `okami-project link {folder}`)"),
    }
    Ok(())
}

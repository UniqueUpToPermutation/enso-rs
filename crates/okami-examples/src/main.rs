//! Runs an example by name, in a window (or as the scene editor's helper):
//!
//!     cargo run -p okami-examples -- static_mesh
//!
//! Without a name, lists them.

use std::process::ExitCode;

use okami_examples::EXAMPLES;

fn main() -> ExitCode {
    let name = std::env::args().nth(1);
    if let Some(example) = EXAMPLES.iter().find(|e| Some(e.name) == name.as_deref()) {
        return okami_examples::run(example.name, example.game);
    }
    if let Some(name) = name {
        eprintln!("no example named {name:?}");
    }
    eprintln!("usage: cargo run -p okami-examples -- <name>\n");
    for example in EXAMPLES {
        eprintln!("  {:<12} {}", example.name, example.about);
    }
    ExitCode::FAILURE
}

//! Skinned tentacles swaying under a dusk sky: `projects/tentacles`.
//!
//! Run with:   cargo run -p okami-examples --example tentacles

fn main() -> std::process::ExitCode {
    okami_examples::run("tentacles", okami_examples::tentacles::game)
}

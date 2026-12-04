//! Skinned tentacles swaying under a dusk sky: `projects/tentacles`.
//!
//! Run with:   cargo run -p enso-examples --example tentacles

fn main() -> std::process::ExitCode {
    enso_examples::run("tentacles", enso_examples::tentacles::game)
}

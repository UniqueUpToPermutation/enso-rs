//! A sun and three coloured lamps over ridged shapes: `projects/lights`.
//!
//! Run with:   cargo run -p enso-examples --example lights

fn main() -> std::process::ExitCode {
    enso_examples::run("lights", enso_examples::lights::game)
}

//! A sun and three coloured lamps over ridged shapes: `projects/lights`.
//!
//! Run with:   cargo run -p okami-examples --example lights

fn main() -> std::process::ExitCode {
    okami_examples::run("lights", okami_examples::lights::game)
}

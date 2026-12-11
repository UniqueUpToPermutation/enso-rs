//! A conductor's beat running along a row of cubes, all behaviours: `projects/signals`.
//!
//! Run with:   cargo run -p okami-examples --example signals

fn main() -> std::process::ExitCode {
    okami_examples::run("signals", okami_examples::signals::game)
}

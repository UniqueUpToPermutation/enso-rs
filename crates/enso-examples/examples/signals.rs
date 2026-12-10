//! A conductor's beat running along a row of cubes, all behaviours: `projects/signals`.
//!
//! Run with:   cargo run -p enso-examples --example signals

fn main() -> std::process::ExitCode {
    enso_examples::run("signals", enso_examples::signals::game)
}

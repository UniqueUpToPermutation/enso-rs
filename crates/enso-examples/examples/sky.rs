//! A procedural sky, its sun circling, over a ring of cubes: `projects/sky`.
//!
//! Run with:   cargo run -p enso-examples --example sky

fn main() -> std::process::ExitCode {
    enso_examples::run("sky", enso_examples::sky::game)
}

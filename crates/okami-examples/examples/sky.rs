//! A procedural sky, its sun circling, over a ring of cubes: `projects/sky`.
//!
//! Run with:   cargo run -p okami-examples --example sky

fn main() -> std::process::ExitCode {
    okami_examples::run("sky", okami_examples::sky::game)
}

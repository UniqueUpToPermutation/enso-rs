//! Sprites: trees standing in a ring, glowing orbs, a spinning decal: `projects/sprites`.
//!
//! Run with:   cargo run -p okami-examples --example sprites

fn main() -> std::process::ExitCode {
    okami_examples::run("sprites", okami_examples::sprites::game)
}

//! Sprites: trees standing in a ring, glowing orbs, a spinning decal: `projects/sprites`.
//!
//! Run with:   cargo run -p enso-examples --example sprites

fn main() -> std::process::ExitCode {
    enso_examples::run("sprites", enso_examples::sprites::game)
}

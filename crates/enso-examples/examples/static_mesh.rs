//! A ring of textured cubes around a breathing sphere: `projects/static_mesh`.
//!
//! Run with:   cargo run -p enso-examples --example static_mesh

fn main() -> std::process::ExitCode {
    enso_examples::run("static_mesh", enso_examples::static_mesh::game)
}

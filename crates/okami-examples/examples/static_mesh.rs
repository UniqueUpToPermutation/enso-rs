//! A ring of textured cubes around a breathing sphere: `projects/static_mesh`.
//!
//! Run with:   cargo run -p okami-examples --example static_mesh

fn main() -> std::process::ExitCode {
    okami_examples::run("static_mesh", okami_examples::static_mesh::game)
}

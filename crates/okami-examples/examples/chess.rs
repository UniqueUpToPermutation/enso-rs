//! A chess set imported from glTF, under a low sun: `projects/chess`.
//! Its model is downloaded by `cargo xtask models` (not in the repository).
//!
//! Run with:   cargo run -p okami-examples --example chess

fn main() -> std::process::ExitCode {
    okami_examples::run("chess", okami_examples::chess::game)
}

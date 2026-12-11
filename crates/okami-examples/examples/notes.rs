//! A twelve-key keyboard playing a melody: `projects/notes`.
//!
//! Run with:   cargo run -p okami-examples --example notes

fn main() -> std::process::ExitCode {
    okami_examples::run("notes", okami_examples::notes::game)
}

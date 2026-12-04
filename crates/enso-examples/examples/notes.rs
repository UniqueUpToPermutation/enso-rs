//! A twelve-key keyboard playing a melody: `projects/notes`.
//!
//! Run with:   cargo run -p enso-examples --example notes

fn main() -> std::process::ExitCode {
    enso_examples::run("notes", enso_examples::notes::game)
}

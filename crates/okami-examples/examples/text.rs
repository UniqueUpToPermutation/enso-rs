//! MSDF text under a violet sky: `projects/text`.
//!
//! Run with:   cargo run -p okami-examples --example text

fn main() -> std::process::ExitCode {
    okami_examples::run("text", okami_examples::text::game)
}

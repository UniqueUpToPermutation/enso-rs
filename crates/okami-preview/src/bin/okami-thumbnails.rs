//! `okami-thumbnails <content folder> <output folder>`: a small picture of
//! every asset of a built content folder, into `<out>/@thumbnails/`
//! ([`okami_preview::thumbnails`]); run by VS Code's content browser when
//! they're older than the build. Only what changed is drawn again.

use std::path::PathBuf;

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(content), Some(out)) = (args.next(), args.next()) else {
        eprintln!("usage: okami-thumbnails <content folder> <output folder (built)>");
        std::process::exit(2);
    };
    match okami_preview::thumbnails::run(&PathBuf::from(content), &PathBuf::from(out)) {
        Ok(report) => {
            for path in &report.drawn {
                println!("  drew     {path}");
            }
            for (path, why) in &report.failed {
                eprintln!("  failed   {path}: {why}");
            }
            println!(
                "{} drawn, {} up to date, {} removed, {} failed",
                report.drawn.len(),
                report.kept,
                report.removed,
                report.failed.len()
            );
        }
        Err(message) => {
            eprintln!("error: {message}");
            std::process::exit(1);
        }
    }
}

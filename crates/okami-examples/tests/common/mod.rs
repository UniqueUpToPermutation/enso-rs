//! Golden-image tests: a project rendered headless (`okami_examples::headless`)
//! and compared with `examples/golden/<name>.png`. On a mismatch it writes
//! `<name>.actual.png` and `<name>.diff.png` beside it and fails, pointing
//! at `cargo xtask golden` to review and accept.
//!
//! Each project's test is a file of its own (a process of its own): the
//! asset and component registries are global.

use std::path::PathBuf;

use okami_examples::{GameFn, headless};
use image::{Rgba, RgbaImage};

const WIDTH: u32 = 640;
const HEIGHT: u32 = 360;
/// The scene's time when the image is taken, as the okami-visual examples'.
const TIME: f64 = 1.0;

/// A pixel counts as different if any channel differs by more than this.
const CHANNEL_TOLERANCE: u8 = 3;
/// The test fails if more than this fraction of pixels differ.
const MAX_DIFFERENT_FRACTION: f64 = 0.001;

pub fn assert_golden(name: &str, game: GameFn) {
    // What went wrong loading (content's errors): seen with --nocapture.
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).is_test(true).try_init();
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/golden");
    let golden_path = dir.join(format!("{name}.png"));
    let actual_path = dir.join(format!("{name}.actual.png"));
    let diff_path = dir.join(format!("{name}.diff.png"));
    let _ = std::fs::remove_file(&actual_path);
    let _ = std::fs::remove_file(&diff_path);

    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("content").join(name);
    let image = headless::render(name, game, TIME, (WIDTH, HEIGHT), &out).unwrap_or_else(|err| panic!("{name}: {err}"));
    let actual = RgbaImage::from_raw(image.width, image.height, image.pixels).expect("pixel buffer has the wrong size");
    let review = "Review and accept with:  cargo xtask golden";

    if !golden_path.exists() {
        std::fs::create_dir_all(&dir).unwrap();
        actual.save(&actual_path).unwrap();
        panic!("no golden image for `{name}` yet.\n  rendered: {}\n  {review}", actual_path.display());
    }
    let golden = image::open(&golden_path).unwrap().to_rgba8();
    if golden.dimensions() != actual.dimensions() {
        actual.save(&actual_path).unwrap();
        panic!("`{name}` is {:?}, its golden image {:?}.\n  {review}", actual.dimensions(), golden.dimensions());
    }

    let mut different = 0u64;
    let mut max_difference = 0u8;
    let mut diff = RgbaImage::new(WIDTH, HEIGHT);
    for ((g, a), d) in golden.pixels().zip(actual.pixels()).zip(diff.pixels_mut()) {
        let difference = g.0.iter().zip(a.0).map(|(x, y)| x.abs_diff(y)).max().unwrap_or(0);
        max_difference = max_difference.max(difference);
        *d = if difference > CHANNEL_TOLERANCE {
            different += 1;
            Rgba([255, 0, 0, 255])
        } else {
            let luma = (u16::from(g[0]) * 3 + u16::from(g[1]) * 6 + u16::from(g[2])) / 10;
            let dim = (luma / 3) as u8;
            Rgba([dim, dim, dim, 255])
        };
    }
    let total = u64::from(WIDTH) * u64::from(HEIGHT);
    let fraction = different as f64 / total as f64;
    if fraction > MAX_DIFFERENT_FRACTION {
        actual.save(&actual_path).unwrap();
        diff.save(&diff_path).unwrap();
        panic!(
            "`{name}` differs from its golden image: {different} of {total} pixels ({:.3}%), max channel \
             difference {max_difference}.\n  rendered: {}\n  diff:     {}\n  {review}",
            fraction * 100.0,
            actual_path.display(),
            diff_path.display()
        );
    }
}

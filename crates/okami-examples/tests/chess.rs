mod common;

/// The model isn't in the repository: without it (`cargo xtask models`
/// not run) there's nothing to compare, and the test says so.
#[test]
fn matches_golden_image() {
    let model = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("projects/chess/content/models/ABeautifulGame.glb");
    if !model.exists() {
        eprintln!("chess: skipped, {} isn't downloaded (cargo xtask models)", model.display());
        return;
    }
    common::assert_golden("chess", okami_examples::chess::game);
}


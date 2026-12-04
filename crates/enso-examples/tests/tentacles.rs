mod common;

#[test]
fn matches_golden_image() {
    common::assert_golden("tentacles", enso_examples::tentacles::game);
}

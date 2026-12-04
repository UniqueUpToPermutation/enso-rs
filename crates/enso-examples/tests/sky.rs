mod common;

#[test]
fn matches_golden_image() {
    common::assert_golden("sky", enso_examples::sky::game);
}

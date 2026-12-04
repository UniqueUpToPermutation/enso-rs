mod common;

#[test]
fn matches_golden_image() {
    common::assert_golden("lights", enso_examples::lights::game);
}

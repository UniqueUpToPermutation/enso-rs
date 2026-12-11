mod common;

#[test]
fn matches_golden_image() {
    common::assert_golden("lights", okami_examples::lights::game);
}

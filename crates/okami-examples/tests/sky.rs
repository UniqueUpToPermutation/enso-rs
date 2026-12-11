mod common;

#[test]
fn matches_golden_image() {
    common::assert_golden("sky", okami_examples::sky::game);
}

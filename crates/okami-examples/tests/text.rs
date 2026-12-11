mod common;

#[test]
fn matches_golden_image() {
    common::assert_golden("text", okami_examples::text::game);
}

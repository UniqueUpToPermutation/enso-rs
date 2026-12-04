mod common;

#[test]
fn matches_golden_image() {
    common::assert_golden("text", enso_examples::text::game);
}

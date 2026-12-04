mod common;

#[test]
fn matches_golden_image() {
    common::assert_golden("notes", enso_examples::notes::game);
}

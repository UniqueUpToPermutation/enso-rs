mod common;

#[test]
fn matches_golden_image() {
    common::assert_golden("notes", okami_examples::notes::game);
}

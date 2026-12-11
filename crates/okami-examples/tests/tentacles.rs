mod common;

#[test]
fn matches_golden_image() {
    common::assert_golden("tentacles", okami_examples::tentacles::game);
}

mod common;

#[test]
fn matches_golden_image() {
    common::assert_golden("sprites", okami_examples::sprites::game);
}

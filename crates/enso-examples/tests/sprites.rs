mod common;

#[test]
fn matches_golden_image() {
    common::assert_golden("sprites", enso_examples::sprites::game);
}

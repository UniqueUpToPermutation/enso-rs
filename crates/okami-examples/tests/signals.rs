mod common;

#[test]
fn matches_golden_image() {
    common::assert_golden("signals", okami_examples::signals::game);
}

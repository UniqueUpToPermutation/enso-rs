mod common;

#[test]
fn matches_golden_image() {
    common::assert_golden("signals", enso_examples::signals::game);
}

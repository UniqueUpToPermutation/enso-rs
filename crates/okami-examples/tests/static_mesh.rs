mod common;

#[test]
fn matches_golden_image() {
    common::assert_golden("static_mesh", okami_examples::static_mesh::game);
}

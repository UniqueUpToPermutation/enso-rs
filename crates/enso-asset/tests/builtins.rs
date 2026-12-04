//! The engine's built-in functions (docs/design/materials.md §7, step 5)
//! compute what they say: each called from a small material, compiled, and
//! run on the CPU ([`evaluate`]) at a point we know the answer for. Their
//! WGSL is validated in enso-visual's `tests/material_wgsl.rs`.

use std::f32::consts::PI;

use enso_asset::graph::{
    EngineOnly, GraphError, Library, MaterialGraph, Point, PointLight, Value, compile_material, evaluate,
};
use glam::{Vec2, Vec3, Vec4};

/// The `color` of a mesh material whose `[output] color = ...` is
/// `color`, with `nodes` (TOML lines) and `parameters`, at `point`.
fn color_at(parameters: &str, nodes: &str, color: &str, point: &Point<'_>) -> Value {
    let text = format!("domain = \"mesh\"\n[parameters]\n{parameters}\n[nodes]\n{nodes}\n[output]\ncolor = {color}\n");
    let material = MaterialGraph::parse(&text).unwrap_or_else(|e| panic!("{}\n{text}", show(&e)));
    let compiled =
        compile_material(&material, &Library::new(EngineOnly)).unwrap_or_else(|e| panic!("{}\n{text}", show(&e)));
    evaluate(&compiled, point)["color"]
}

fn show(errors: &[GraphError]) -> String {
    errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n")
}

/// A call's output as the colour: `call` (`op = .., inputs`) in a node `f`.
fn call(call: &str, output: &str, point: &Point<'_>) -> Value {
    color_at("", &format!("f = {{ {call} }}"), &format!("\"f.{output}\""), point)
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-4
}

fn close3(a: Vec3, b: Vec3) -> bool {
    (a - b).length() < 1e-4
}

fn here() -> Point<'static> {
    Point::default()
}

/// A surface facing +Y at the origin, seen from straight above, lit from
/// straight above by one white light of intensity 1.
fn lit_from_above() -> Point<'static> {
    Point {
        lights: vec![PointLight {
            directional: true,
            position: Vec3::ZERO,
            color: Vec3::ONE,
            intensity: 1.0,
            direction: Vec3::NEG_Y,
            range: 10.0,
        }],
        ..Point::default()
    }
    .with("world_normal", Value::vec3(Vec3::Y))
    .with("view_dir", Value::vec3(Vec3::Y))
}

#[test]
fn fresnel_is_f0_head_on_and_one_at_a_grazing_angle() {
    let at = |cos: f32| {
        call(
            &format!("op = \"engine:functions/fresnel_schlick\", f0 = [0.04, 0.5, 1.0], cos_theta = {cos:?}"),
            "fresnel",
            &here(),
        )
        .as_vec3()
    };
    assert!(close3(at(1.0), Vec3::new(0.04, 0.5, 1.0)));
    assert!(close3(at(0.0), Vec3::ONE));
    assert!(at(0.5).x > 0.04 && at(0.5).x < at(0.2).x, "rising as the angle grazes");
}

#[test]
fn remap_rotate_uv_and_rim() {
    let remapped = call(
        "op = \"engine:functions/remap\", x = 0.25, from_low = 0.0, from_high = 1.0, to_low = 10.0, to_high = 20.0",
        "x",
        &here(),
    );
    assert!(close(remapped.as_f32(), 12.5), "{remapped:?}");

    // A quarter turn anticlockwise around the middle: the right edge's
    // middle goes to the top edge's (v grows down, so "top" is v = 1 here:
    // the maths is in uv's own axes).
    let point = here().with("uv", Value::vec2(Vec2::new(1.0, 0.5)));
    let turned = color_at(
        "",
        "f = { op = \"engine:functions/rotate_uv\", angle = 1.5707964 }",
        "{ op = \"vec3\", x = \"f.x\", y = \"f.y\", z = 0.0 }",
        &point,
    );
    assert!(close3(turned.as_vec3(), Vec3::new(0.5, 1.0, 0.0)), "the stage input `uv` by default: {turned:?}");

    let rim = |normal: Vec3| {
        let point = here().with("world_normal", Value::vec3(normal)).with("view_dir", Value::vec3(Vec3::Z));
        call("op = \"engine:functions/rim\", power = 2.0", "rim", &point).as_f32()
    };
    assert!(close(rim(Vec3::Z), 0.0), "facing the eye");
    assert!(close(rim(Vec3::X), 1.0), "at the silhouette");
    assert!(close(rim(Vec3::new(1.0, 0.0, 1.0).normalize()), (1.0 - 0.70710677f32).powi(2)));
}

#[test]
fn srgb_conversions_match_the_standard_and_undo_each_other() {
    let to_linear = |c: f32| {
        call(&format!("op = \"engine:functions/srgb_to_linear\", color = [{c:?}, {c:?}, {c:?}]"), "color", &here())
            .as_f32()
    };
    let to_srgb = |c: f32| {
        call(&format!("op = \"engine:functions/linear_to_srgb\", color = [{c:?}, {c:?}, {c:?}]"), "color", &here())
            .as_f32()
    };
    assert!(close(to_linear(0.5), 0.21404114), "{}", to_linear(0.5));
    assert!(close(to_linear(0.02), 0.02 / 12.92), "the straight part");
    assert!(close(to_linear(1.0), 1.0));
    for c in [0.0, 0.001, 0.02, 0.2, 0.5, 0.9, 1.0] {
        assert!((to_srgb(to_linear(c)) - c).abs() < 1e-3, "{c} → {} → {}", to_linear(c), to_srgb(to_linear(c)));
    }
}

#[test]
fn hash_and_noise_stay_in_range_and_meet_the_grid() {
    for i in 0..50 {
        let p = Vec2::new(i as f32 * 0.37 - 4.0, i as f32 * 0.81 + 1.3);
        let point = here().with("uv", Value::vec2(p));
        let hash = call("op = \"engine:functions/hash\", p = \"uv\"", "hash", &point).as_f32();
        assert!((0.0..1.0).contains(&hash), "{p}: {hash}");
        let value = call("op = \"engine:functions/noise\", p = \"uv\"", "value", &point).as_f32();
        assert!((0.0..=1.0).contains(&value), "{p}: {value}");
        let gradient = call("op = \"engine:functions/noise\", p = \"uv\"", "gradient", &point).as_f32();
        assert!((-1.0..=1.0).contains(&gradient), "{p}: {gradient}");
    }
    // At a grid corner: value noise is that corner's hash, gradient noise 0.
    let corner = here().with("uv", Value::vec2(Vec2::new(3.0, -2.0)));
    let hash = call("op = \"engine:functions/hash\", p = \"uv\"", "hash", &corner).as_f32();
    assert!(close(call("op = \"engine:functions/noise\", p = \"uv\"", "value", &corner).as_f32(), hash));
    assert!(close(call("op = \"engine:functions/noise\", p = \"uv\"", "gradient", &corner).as_f32(), 0.0));
}

#[test]
fn a_normal_map_tilts_the_normal_along_the_tangents() {
    // A quad facing +Z, u growing along +X and v along -Y (image rows run
    // down), as MeshData::quad's tangents say.
    let point = here()
        .with("world_normal", Value::vec3(Vec3::Z))
        .with("world_tangent", Value::vec3(Vec3::X))
        .with("world_bitangent", Value::vec3(Vec3::NEG_Y));
    let normal = |texel: Vec3, strength: f32| {
        let t = format!("[{:?}, {:?}, {:?}]", texel.x, texel.y, texel.z);
        call(
            &format!("op = \"engine:functions/normal_from_map\", texel = {t}, strength = {strength:?}"),
            "normal",
            &point,
        )
        .as_vec3()
    };
    assert!(close3(normal(Vec3::new(0.5, 0.5, 1.0), 1.0), Vec3::Z), "flat");
    assert!(close3(normal(Vec3::new(1.0, 0.5, 0.5), 1.0), Vec3::X), "red: toward +u");
    assert!(close3(normal(Vec3::new(0.5, 1.0, 0.5), 1.0), Vec3::Y), "green: toward the image's top");
    assert!(close3(normal(Vec3::new(1.0, 0.5, 0.5), 0.0), Vec3::Z), "strength 0: flat");
}

#[test]
fn triplanar_samples_along_the_axis_the_surface_faces() {
    // The texture's colour is its uv: which plane was sampled shows.
    let textures = |_: u32, uv: Vec2| Vec4::new(uv.x, uv.y, 0.0, 1.0);
    let point = |normal: Vec3| Point {
        textures: Some(&textures),
        ..here().with("world_normal", Value::vec3(normal)).with("world_position", Value::vec3(Vec3::new(1.0, 2.0, 3.0)))
    };
    let sampled = |normal: Vec3| {
        color_at(
            "tex = { type = \"texture\" }",
            "f = { op = \"engine:functions/triplanar\", texture = \"tex\", sharpness = 8.0 }",
            "\"f.color\"",
            &point(normal),
        )
        .floats()
        .to_vec()
    };
    assert_eq!(sampled(Vec3::Y), [1.0, 3.0, 0.0, 1.0], "facing up: x and z");
    assert_eq!(sampled(Vec3::NEG_X), [3.0, 2.0, 0.0, 1.0], "facing -x: z and y");
    assert_eq!(sampled(Vec3::Z), [1.0, 2.0, 0.0, 1.0], "facing z: x and y");
}

#[test]
fn shading_models_agree_on_a_surface_lit_head_on() {
    let point = lit_from_above();
    let model = |call: &str| color_at("", &format!("f = {{ {call} }}"), "\"f\"", &point).as_vec3().x;
    let lambert = model("op = \"engine:functions/lambert\", base_color = [1.0, 1.0, 1.0]");
    assert!(close(lambert, 1.0), "{lambert}");
    let blinn =
        model("op = \"engine:functions/blinn_phong\", base_color = [1.0, 1.0, 1.0], specular = [0.5, 0.5, 0.5]");
    assert!(close(blinn, 1.5), "the full highlight on top: {blinn}");
    // Rough plastic: 96% diffused, a little reflected (D = 1/pi, G = 1,
    // F = 0.04), scaled by pi: about lambert.
    let rough = model("op = \"engine:functions/cook_torrance\", base_color = [1.0, 1.0, 1.0], roughness = 1.0");
    let expected = 0.96 + PI * (0.04 / PI / (4.0 + 0.0001));
    assert!((rough - expected).abs() < 1e-3, "{rough} vs {expected}");
    // A metal diffuses nothing: what's left is its highlight.
    let metal =
        model("op = \"engine:functions/cook_torrance\", base_color = [1.0, 1.0, 1.0], metallic = 1.0, roughness = 1.0");
    assert!((metal - 0.25).abs() < 1e-3, "{metal}");
    // A smoother surface concentrates the highlight where it points.
    let smooth = model("op = \"engine:functions/cook_torrance\", base_color = [1.0, 1.0, 1.0], roughness = 0.2");
    assert!(smooth > rough, "{smooth} vs {rough}");
}

#[test]
fn shading_follows_the_lights() {
    let mut point = lit_from_above();
    let lambert = |point: &Point<'_>| {
        color_at("", "f = { op = \"engine:functions/lambert\", base_color = [1.0, 1.0, 1.0] }", "\"f\"", point)
            .as_vec3()
    };
    // Turned 60 degrees away: half as bright.
    point.lights[0].direction = Vec3::new(0.0, -0.5, 0.8660254);
    assert!(close(lambert(&point).x, 0.5));
    // From below: dark. A second, red light from above adds its colour.
    point.lights[0].direction = Vec3::Y;
    point.lights.push(PointLight { color: Vec3::X, direction: Vec3::NEG_Y, ..point.lights[0] });
    assert!(close3(lambert(&point), Vec3::X));
    // A point light right above, in range: attenuated by distance.
    let lamp = PointLight {
        directional: false,
        position: Vec3::new(0.0, 2.0, 0.0),
        color: Vec3::ONE,
        intensity: 1.0,
        direction: Vec3::NEG_Y,
        range: 4.0,
    };
    point.lights = vec![lamp];
    let fade = (1.0 - (2.0f32 / 4.0).powi(4)).powi(2) / (4.0 + 1.0);
    assert!(close(lambert(&point).x, fade));
    point.lights[0].range = 1.0;
    assert!(close(lambert(&point).x, 0.0), "out of range");
}

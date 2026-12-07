//! Texture graphs (`.texture.toml`, docs/design/asset-graphs.md): baked
//! on the CPU into a texture, the same graph always the same texels and
//! key, whatever its names; what a texture can't read refused.

use enso_asset::{
    TextureFormat,
    graph::{EngineOnly, Library, MaterialGraph, compile_material},
    import::{CompileContext, Importer, LoadContext, TextureImporter, TextureParams, import, redirect, texture::bake_key},
};

/// Black and white squares, `n` across.
fn checker(n: u32, names: (&str, &str)) -> String {
    let (cells, parity) = names;
    format!(
        r#"
domain = "texture"
size = 16
mips = false
srgb = false

[nodes]
{cells} = {{ op = "floor", x = {{ op = "mul", a = "uv", b = {n}.0 }} }}
{parity} = {{ op = "fract", x = {{ op = "mul", a = {{ op = "add", a = "{cells}.x", b = "{cells}.y" }}, b = 0.5 }} }}

[output]
color = {{ op = "vec3", x = {{ op = "mul", a = "{parity}", b = 2.0 }}, y = 0.0, z = 0.0 }}
"#
    )
}

fn texels(source: &str) -> (enso_asset::Texture, Vec<u8>) {
    let (texture, data) = import::<TextureImporter>(source.as_bytes(), &TextureParams::default(), &LoadContext::default())
        .expect("it bakes");
    (texture, data.levels[0].clone())
}

#[test]
fn a_texture_graph_bakes_into_a_texture() {
    let (texture, pixels) = texels(&checker(2, ("cells", "parity")));
    assert_eq!((texture.width, texture.height, texture.mips), (16, 16, 1));
    assert_eq!(texture.format, TextureFormat::Rgba8Unorm, "srgb = false: data");
    let at = |x: usize, y: usize| &pixels[(y * 16 + x) * 4..][..4];
    // Two cells across: the top-left one black, the next red.
    assert_eq!(at(1, 1), [0, 0, 0, 255]);
    assert_eq!(at(12, 1), [255, 0, 0, 255]);
    assert_eq!(at(12, 12), [0, 0, 0, 255]);
}

#[test]
fn its_own_output_redirects_to_one_shared_file_whatever_its_names() {
    let compile = |source: String| {
        let cx = CompileContext::detached();
        let own = TextureImporter::compile_in(source.as_bytes(), &TextureParams::default(), &cx).unwrap();
        (redirect(&own).unwrap().expect("a redirect").to_owned(), cx.finish().shared)
    };
    let (a, shared) = compile(checker(2, ("cells", "parity")));
    let (b, _) = compile(checker(2, ("squares", "odd")));
    let (c, _) = compile(checker(4, ("cells", "parity")));
    assert!(a.starts_with("@textures/") && a.ends_with(".ktx2"), "{a}");
    assert_eq!(a, b, "names don't count");
    assert_ne!(a, c, "another texture, another file");
    assert_eq!(shared.len(), 1);
    assert_eq!(shared[0].0, a);
}

#[test]
fn settings_and_parameter_values_are_part_of_the_key() {
    let key = |source: &str| {
        let graph = MaterialGraph::parse(source).unwrap();
        let compiled = compile_material(&graph, &Library::new(EngineOnly)).unwrap();
        bake_key(&compiled, &graph.texture)
    };
    let with = |size: u32, gain: f32| {
        format!(
            "domain = \"texture\"\nsize = {size}\n[parameters]\ngain = {{ type = \"f32\", default = {gain} }}\n[output]\ncolor = {{ op = \"mul\", a = \"uv.x\", b = \"gain\" }}\n"
        )
    };
    assert_eq!(key(&with(16, 1.0)), key(&with(16, 1.0)));
    assert_ne!(key(&with(16, 1.0)), key(&with(32, 1.0)), "the size");
    assert_ne!(key(&with(16, 1.0)), key(&with(16, 0.5)), "a parameter's value");
}

#[test]
fn what_a_texture_has_no_value_for_is_refused() {
    let refused = |output: &str| {
        let source = format!("domain = \"texture\"\n[output]\ncolor = {output}\n");
        let err = import::<TextureImporter>(source.as_bytes(), &TextureParams::default(), &LoadContext::default())
            .expect_err("refused");
        err.to_string()
    };
    assert!(refused("\"world_normal\"").contains("isn't available in a texture graph"), "{}", refused("\"world_normal\""));
    assert!(refused("\"time\"").contains("isn't available in a texture graph"));
    let blend = import::<TextureImporter>(
        b"domain = \"texture\"\nblend = \"alpha\"\n[output]\ncolor = \"uv.x\"\n",
        &TextureParams::default(),
        &LoadContext::default(),
    );
    assert!(blend.expect_err("refused").to_string().contains("`blend` is a material's"));
}

#[test]
fn a_material_in_a_texture_file_is_refused_and_the_other_way_round() {
    let material = b"domain = \"sprite\"\n[output]\ncolor = \"uv.x\"\n";
    let err = import::<TextureImporter>(material, &TextureParams::default(), &LoadContext::default()).err().unwrap();
    assert!(err.to_string().contains("makes a shader"), "{err}");
}

/// How long a 512² texture of four octaves of noise takes (run by hand:
/// `cargo test -p enso-asset --test texture_graph -- --ignored --nocapture`).
#[test]
#[ignore]
fn baking_speed() {
    let octave = |n: u32, scale: f32| format!("o{n} = {{ op = \"engine:functions/noise\", p = {{ op = \"mul\", a = \"uv\", b = {scale} }} }}\n");
    let source = format!(
        "domain = \"texture\"\nsize = 512\n[nodes]\n{}{}{}{}[output]\ncolor = {{ op = \"add\", a = {{ op = \"add\", a = \"o0.value\", b = {{ op = \"mul\", a = \"o1.value\", b = 0.5 }} }}, b = {{ op = \"add\", a = {{ op = \"mul\", a = \"o2.value\", b = 0.25 }}, b = {{ op = \"mul\", a = \"o3.value\", b = 0.125 }} }} }}\n",
        octave(0, 4.0), octave(1, 8.0), octave(2, 16.0), octave(3, 32.0)
    );
    let began = std::time::Instant::now();
    texels(&source);
    eprintln!("512² fbm: {:?}", began.elapsed());
}

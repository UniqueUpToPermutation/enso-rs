//! Loading without content: `ContentPort::direct` (source files, their
//! TOML settings, on the caller's thread) and `ContentPort::made_in_code`;
//! and the kinds made in code (meshes, skeletons, materials).

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use enso_asset::{
    Asset, BlendMode, ContentPort, Loaded, Material, Mesh, MeshGeometry, ParamValue, Registry, Shader, ShaderKind,
    Skeleton, Texture,
    glam::Vec3,
    import::{LoadContext, MaterialImporter, MeshImporter, ShaderImporter, TextureImporter},
    mesh::{MeshData, SkinnedMeshData},
};

/// A fresh folder for one test, under Cargo's scratch folder for tests.
fn folder(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("direct").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(root: &Path, path: &str, text: &str) {
    let file = root.join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
}

/// A port of kind `T` whose `Loaded` messages are kept.
type Inbox<T> = Arc<Mutex<Vec<Loaded<T>>>>;

fn keep<T: Asset>() -> (Inbox<T>, impl Fn(Loaded<T>) + Send + Sync + 'static) {
    let inbox: Inbox<T> = Arc::default();
    let sink = inbox.clone();
    (inbox, move |loaded| sink.lock().unwrap().push(loaded))
}

const WGSL: &str = "// a shader\n";

#[test]
fn a_shader_s_kind_comes_from_its_folder_or_its_own_toml() {
    let root = folder("kinds");
    write(&root, "shaders.toml", "kind = \"mesh\"");
    write(&root, "a.wgsl", WGSL);
    write(&root, "sprites/shaders.toml", "kind = \"sprite\"");
    write(&root, "sprites/b.wgsl", WGSL);
    write(&root, "sprites/c.wgsl", WGSL);
    write(&root, "sprites/c.wgsl.toml", "kind = \"text\"");

    let registry = Registry::new();
    let (inbox, sink) = keep::<Shader>();
    let port = ContentPort::direct::<ShaderImporter>(&root, sink);
    let kind = |path| registry.load(&port, path).get().map(|shader: &Shader| shader.kind);
    assert_eq!(kind("a.wgsl"), Some(ShaderKind::Mesh));
    assert_eq!(kind("sprites/b.wgsl"), Some(ShaderKind::Sprite));
    assert_eq!(kind("sprites/c.wgsl"), Some(ShaderKind::Text));

    let inbox = inbox.lock().unwrap();
    assert_eq!(inbox.len(), 3, "one Loaded per load, at once");
    assert_eq!(inbox[0].result.as_ref().unwrap().data.source, WGSL);
}

#[test]
fn a_shader_without_a_kind_fails_and_says_so() {
    let root = folder("no_kind");
    write(&root, "a.wgsl", WGSL);
    let registry = Registry::new();
    let (inbox, sink) = keep::<Shader>();
    let port = ContentPort::direct::<ShaderImporter>(&root, sink);

    let shader = registry.load(&port, "a.wgsl");
    assert!(shader.is_failed());
    assert!(shader.error().unwrap().contains("no shader kind"), "{:?}", shader.error());
    let error = inbox.lock().unwrap()[0].result.as_ref().err().cloned().unwrap();
    assert!(error.contains("no shader kind"), "announced too: {error}");
}

#[test]
fn missing_files_broken_toml_and_bad_paths_fail() {
    let root = folder("failures");
    write(&root, "broken/shaders.toml", "kind = ");
    write(&root, "broken/a.wgsl", WGSL);
    let registry = Registry::new();
    let (inbox, sink) = keep::<Shader>();
    let port = ContentPort::direct::<ShaderImporter>(&root, sink);

    let missing = registry.load(&port, "missing.wgsl");
    let broken = registry.load(&port, "broken/a.wgsl");
    let escaping = registry.load(&port, "../a.wgsl");
    assert!(missing.is_failed() && broken.is_failed() && escaping.is_failed());
    assert!(broken.error().unwrap().contains("shaders.toml"), "names the file: {:?}", broken.error());
    assert_eq!(inbox.lock().unwrap().len(), 3);
}

#[test]
fn textures_load_directly_from_their_source() {
    let root = folder("textures");
    let image = image::RgbaImage::from_pixel(4, 2, image::Rgba([255, 0, 0, 255]));
    image.save(root.join("red.png")).unwrap();
    write(&root, "red.png.toml", "mips = false");

    let registry = Registry::new();
    let (_, sink) = keep::<Texture>();
    let texture = registry.load(&ContentPort::direct::<TextureImporter>(&root, sink), "red.png");
    let texture = texture.get().expect("loaded on the caller's thread");
    assert_eq!((texture.width, texture.height, texture.mips), (4, 2, 1));
}

#[test]
fn meshes_and_skeletons_are_made_in_code() {
    let registry = Registry::new();
    let (meshes, sink) = keep::<Mesh>();
    let mesh_port = ContentPort::made_in_code(sink);
    let cube = Mesh::insert(&registry, &mesh_port, "gen:cube", MeshData::cube(1.0));
    assert_eq!(cube.get().unwrap().indices, 36);
    let tube = Mesh::insert(&registry, &mesh_port, "gen:tube", SkinnedMeshData::tube(0.2, 2.0, 8, 4, 3));
    assert!(tube.get().unwrap().skinned);
    assert_eq!(meshes.lock().unwrap().len(), 2);

    let from_file = registry.load(&mesh_port, "meshes/a.obj");
    assert!(from_file.error().unwrap().contains("made in code"));

    let (skeletons, sink) = keep::<Skeleton>();
    let skeleton_port = ContentPort::made_in_code(sink);
    let chain = Skeleton::chain(3, 2.0).insert(&registry, &skeleton_port, "gen:chain").unwrap();
    assert_eq!(chain.get().unwrap().joint_count(), 3);
    assert_eq!(skeletons.lock().unwrap()[0].result.as_ref().unwrap().data.inverse_bind.len(), 3);
    let broken = Skeleton { parents: vec![], rest_pose: vec![] };
    assert!(broken.insert(&registry, &skeleton_port, "gen:none").is_err());
}

#[test]
fn a_material_keeps_its_shader_alive() {
    let root = folder("material");
    write(&root, "water.wgsl", WGSL);
    write(&root, "water.wgsl.toml", "kind = \"mesh\"");
    let registry = Registry::new();
    let shader_port = ContentPort::direct::<ShaderImporter>(&root, |_| {});
    let (materials, sink) = keep::<Material>();
    let material_port = ContentPort::made_in_code(sink);

    let water = Material::new(registry.load(&shader_port, "water.wgsl"))
        .with_blend(BlendMode::Alpha)
        .with_param("tint", Vec3::new(0.2, 0.5, 0.9))
        .with_param("tint", 1.0)
        .insert(&registry, &material_port, "gen:water");
    assert_eq!(water.get().unwrap().defaults, vec![("tint".to_owned(), ParamValue::F32(1.0))], "replaced");
    assert_eq!(materials.lock().unwrap().len(), 1);

    assert!(registry.get::<Shader>("water.wgsl").is_some(), "held by the material");
    materials.lock().unwrap().clear(); // its `Loaded` holds a copy of the front end, so the shader too
    drop(water);
    assert!(registry.get::<Shader>("water.wgsl").is_none(), "released with it");
    let released: Vec<_> = registry.take_released::<Shader>().into_iter().map(|r| r.path).collect();
    assert_eq!(released, vec!["water.wgsl".into()]);
}

#[test]
fn a_material_file_loads_the_assets_it_names() {
    let root = folder("material_file");
    write(&root, "shaders/lit.wgsl", WGSL);
    write(&root, "shaders/shaders.toml", "kind = \"mesh\"");
    image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 255, 0, 255])).save(root.join("green.png")).unwrap();
    write(
        &root,
        "materials/lit.material.toml",
        "shader = \"shaders/lit.wgsl\"\ntextures = [\"green.png\"]\nblend = \"additive\"\n[defaults]\nglow = [0.1, 0.2, 0.3]",
    );

    let registry = Registry::new();
    let cx = LoadContext::new(registry.clone());
    cx.set_port(ContentPort::direct_in::<ShaderImporter>(&root, &cx, |_| {}));
    cx.set_port(ContentPort::direct_in::<TextureImporter>(&root, &cx, |_| {}));
    let (materials, sink) = keep::<Material>();
    cx.set_port(ContentPort::direct_in::<MaterialImporter>(&root, &cx, sink));

    let lit = cx.load::<Material>("materials/lit.material.toml").unwrap();
    let material = lit.get().expect("loaded, with what it names");
    assert_eq!(material.shader.path(), "shaders/lit.wgsl");
    assert_eq!(material.shader.get().unwrap().kind, ShaderKind::Mesh);
    assert!(material.textures[0].is_loaded());
    assert_eq!(material.blend, BlendMode::Additive);
    assert_eq!(material.defaults, vec![("glow".to_owned(), ParamValue::Vec3(Vec3::new(0.1, 0.2, 0.3)))]);
    let data = materials.lock().unwrap()[0].result.as_ref().unwrap().data.clone();
    assert_eq!(data.shader, material.shader.key(), "the backends get the keys");

    // Without a port for its shader's kind, a material fails, saying why.
    let bare = LoadContext::new(Registry::new());
    bare.set_port(ContentPort::direct_in::<MaterialImporter>(&root, &bare, |_| {}));
    let failed = bare.load::<Material>("materials/lit.material.toml").unwrap();
    assert!(failed.error().unwrap().contains("nothing loads a shader"), "{:?}", failed.error());
}

#[test]
fn a_mesh_file_loads_like_one_made_in_code() {
    let root = folder("mesh_file");
    write(&root, "crate.mesh.toml", "primitive = \"cube\"\nsize = 0.5");
    let registry = Registry::new();
    let port = ContentPort::direct::<MeshImporter>(&root, |_| {});
    let mesh = registry.load(&port, "crate.mesh.toml");
    assert_eq!(*mesh.get().unwrap(), MeshGeometry::from(MeshData::cube(0.5)).front());
}

#[test]
fn a_resource_reads_from_a_path_through_the_current_context() {
    #[derive(serde::Deserialize)]
    struct Draw {
        mesh: enso_asset::Resource<Mesh>,
    }
    let root = folder("serde");
    write(&root, "box.mesh.toml", "primitive = \"cube\"\nsize = 1.0");
    let cx = LoadContext::new(Registry::new());
    cx.set_port(ContentPort::direct_in::<MeshImporter>(&root, &cx, |_| {}));

    assert!(toml::from_str::<Draw>("mesh = \"box.mesh.toml\"").is_err(), "no context entered");
    let draw: Draw = cx.enter(|| toml::from_str("mesh = \"box.mesh.toml\"")).unwrap();
    assert_eq!(draw.mesh.get().unwrap().indices, 36);
    assert!(LoadContext::current().is_none(), "left again");
    let err = cx.enter(|| toml::from_str::<Draw>("mesh = \"../x\"")).err().unwrap();
    assert!(err.to_string().contains("content folder"), "{err}");
}

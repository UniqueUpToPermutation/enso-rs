//! Thumbnails of a built example project (a GPU adapter is needed, as for
//! the golden tests): every asset gets one, the scene drawn with the
//! engine's components only, and a second run draws nothing again.

use std::path::{Path, PathBuf};

use okami_content::{BuildOptions, Importers, build};
use okami_preview::thumbnails::{FOLDER, SIZE, read_index, run};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("okami-thumbnails-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn content(project: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../okami-examples/projects").join(project).join("content")
}

#[test]
fn every_asset_gets_a_thumbnail_once() {
    let content = content("static_mesh");
    let out = scratch("static_mesh");
    build(&content, &out, &Importers::builtin(), &BuildOptions::default()).unwrap();

    let first = run(&content, &out).unwrap();
    assert!(first.failed.is_empty(), "{:?}", first.failed);
    let index = read_index(&out);
    let kinds: Vec<(&str, &str)> = index.items.iter().map(|(p, i)| (p.as_str(), i.kind.as_str())).collect();
    for expected in [
        ("scenes/main.scene.toml", "scene"),
        ("scenes/main.scene.toml#blob.material", "material"),
        ("scenes/main.scene.toml#sphere.mesh", "mesh"),
        ("textures.gen.toml#rock.albedo", "texture"),
        ("textures/checker.png", "picture"),
    ] {
        assert!(kinds.contains(&expected), "{expected:?} in {kinds:?}");
    }
    for item in index.items.values() {
        let picture = image::open(out.join(FOLDER).join(&item.file)).unwrap();
        assert_eq!((picture.width(), picture.height()), (SIZE, SIZE), "{}", item.file);
    }
    // The scene is drawn (its blob, in the middle), not just its background.
    let scene = image::open(out.join(FOLDER).join(&index.items["scenes/main.scene.toml"].file)).unwrap().to_rgba8();
    let (middle, corner) = (scene.get_pixel(SIZE / 2, SIZE / 2), scene.get_pixel(2, 2));
    assert!(middle.0[..3].iter().zip(&corner.0[..3]).any(|(a, b)| a.abs_diff(*b) > 30), "{middle:?} vs {corner:?}");

    let again = run(&content, &out).unwrap();
    assert!(again.drawn.is_empty(), "nothing changed: {:?}", again.drawn);
    assert_eq!((again.kept, again.removed), (index.items.len(), 0));
    let _ = std::fs::remove_dir_all(&out);
}

//! The preview drawing the example projects' materials, one per domain,
//! offscreen (a GPU adapter is needed, as for the golden tests); hot
//! reload, parameter values, and another domain after a reload.
//!
//! `ENSO_PREVIEW_OUT=<dir>` saves each frame there as a PNG, to look at.

use std::path::{Path, PathBuf};

use enso_block::{Engine, MailReceiver, MailSender, WorkstreamId};
use enso_preview::{AssetMail, Command, Image, Preview, domain_name, viewport::{Viewport, add_render}};
use enso_visual::{RenderDelta, runtime::FRAME_DELTA};

const SIZE: (u32, u32) = (256, 256);

fn content(project: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../enso-examples/projects").join(project).join("content")
}

fn save(name: &str, image: &Image) {
    let Some(dir) = std::env::var_os("ENSO_PREVIEW_OUT") else { return };
    let path = Path::new(&dir).join(format!("{name}.png"));
    image::save_buffer(&path, &image.pixels, image.width, image.height, image::ExtendedColorType::Rgba8).unwrap();
}

/// A preview and the render workstream it draws with, **stepped by
/// hand** (the program runs the same pieces as blocks: `enso_preview::app`,
/// tested in `app.rs`).
struct Previewing {
    engine: Engine,
    render: WorkstreamId,
    deltas: MailSender<RenderDelta>,
    frames: MailReceiver<Image>,
    preview: Preview,
}

impl Previewing {
    /// The scene at `time`, drawn: one render step, the frame read back.
    fn render(&mut self, time: f64) -> Image {
        let mut delta = RenderDelta::default();
        self.preview.frame(time, &mut delta);
        self.deltas.send(delta);
        self.engine.workstream_mut(self.render).unwrap().step();
        self.engine.collect_garbage();
        self.frames.drain().last().expect("a frame back")
    }
}

fn preview(content: &Path, material: &str) -> Result<Previewing, String> {
    let mut engine = Engine::new();
    let viewport = Viewport::new(SIZE)?;
    let (render, readback) = add_render(&mut engine, &viewport)?;
    let deltas = engine.sender_tag(FRAME_DELTA).map_err(|err| err.to_string())?;
    let frames = engine.listen(readback, enso_block::Delivery::default()).map_err(|err| err.to_string())?;
    let preview = Preview::new(AssetMail::to_uploader(&engine, render)?, content, material)?;
    Ok(Previewing { engine, render, deltas, frames, preview })
}

/// A few frames in (backends are built on the first steps).
fn settle(p: &mut Previewing) -> Image {
    let mut image = None;
    for k in 0..4 {
        image = Some(p.render(1.0 + k as f64 / 30.0));
    }
    image.unwrap()
}

/// The pixel at (x, y), 0..1 across and down.
fn at(image: &Image, x: f32, y: f32) -> [u8; 3] {
    let (px, py) = ((x * image.width as f32) as u32, (y * image.height as f32) as u32);
    let i = ((py * image.width + px) * 4) as usize;
    [image.pixels[i], image.pixels[i + 1], image.pixels[i + 2]]
}

/// How much of the frame's upper part (above the floor's horizon) isn't
/// backdrop: differs from its row's left end.
fn drawn_above_the_horizon(image: &Image) -> f32 {
    let (mut drawn, mut all) = (0, 0);
    for row in 1..30 {
        let y = row as f32 / 100.0;
        let backdrop = at(image, 0.01, y);
        for column in 0..100 {
            all += 1;
            drawn += usize::from(differs(at(image, column as f32 / 100.0, y), backdrop) > 30);
        }
    }
    drawn as f32 / all as f32
}

fn differs(a: [u8; 3], b: [u8; 3]) -> u32 {
    a.iter().zip(b).map(|(x, y)| x.abs_diff(y) as u32).sum()
}

#[test]
fn each_domain_draws_its_stand_in_scene() {
    for (name, project, material, domain) in [
        ("mesh", "static_mesh", "materials/blob.material.toml", "mesh"),
        ("lit_mesh", "lights", "materials/ridged.material.toml", "mesh"),
        ("skinned", "tentacles", "materials/tentacle.material.toml", "skinned"),
        ("sprite", "sprites", "materials/orb.material.toml", "sprite"),
        ("text", "text", "materials/title.material.toml", "text"),
        ("sky", "sky", "materials/sky.material.toml", "sky"),
    ] {
        let mut p = preview(&content(project), material).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(domain_name(p.preview.domain()), domain);
        let image = settle(&mut p);
        save(name, &image);
        if domain == "sky" {
            // The sky fills it all: it differs from top to bottom.
            let seen = differs(at(&image, 0.5, 0.1), at(&image, 0.5, 0.9));
            assert!(seen > 30, "{name}: the same colour top and bottom?");
        } else {
            // Above the horizon a row of backdrop is one colour: what
            // differs from its row's left end was drawn.
            let drawn = drawn_above_the_horizon(&image);
            assert!(drawn > 0.01, "{name}: nothing drawn? ({:.3} of the upper frame)", drawn);
        }
    }
}

#[test]
fn values_set_in_the_inspector_change_the_frame() {
    // The blob's glow colour: green.
    let mut p = preview(&content("static_mesh"), "materials/blob.material.toml").unwrap();
    let before = settle(&mut p);
    p.preview.command(Command::Set { name: "glow_color".into(), value: vec![0.0, 1.0, 0.0] });
    let after = settle(&mut p);
    save("mesh_green", &after);
    let changed = before.pixels.chunks(4).zip(after.pixels.chunks(4)).filter(|(a, b)| a != b).count();
    assert!(changed > 100, "{changed} pixels changed");
    // Back to the file's.
    p.preview.command(Command::Reset { name: None });
    let reset = settle(&mut p);
    let left = before.pixels.chunks(4).zip(reset.pixels.chunks(4)).filter(|(a, b)| a != b).count();
    assert!(left < changed / 10, "{left} pixels still differ");
}

#[test]
fn a_changed_file_is_drawn_again_even_as_another_domain() {
    let dir = std::env::temp_dir().join(format!("enso-preview-{}", std::process::id()));
    let materials = dir.join("materials");
    std::fs::create_dir_all(&materials).unwrap();
    let file = materials.join("m.material.toml");
    let mesh = |color: &str| format!("domain = \"mesh\"\n[output]\ncolor = {color}\n");
    std::fs::write(&file, mesh("[1.0, 0.0, 0.0]")).unwrap();

    let mut p = preview(&dir, "materials/m.material.toml").unwrap();
    assert_eq!(p.preview.reload_if_changed(), None, "nothing changed yet");
    let red = settle(&mut p);
    save("reload_red", &red);
    // The ball's middle: red.
    let [r, g, _] = at(&red, 0.5, 0.45);
    assert!(r > 150 && g < 60, "{:?}", at(&red, 0.5, 0.45));

    // Another structure (a parameter: another shader), saved.
    std::thread::sleep(std::time::Duration::from_millis(20));
    let param = "domain = \"mesh\"\n[parameters]\ntint = { type = \"vec3\", default = [0.0, 0.0, 1.0] }\n[output]\ncolor = \"tint\"\n";
    std::fs::write(&file, param).unwrap();
    touch_later(&file);
    assert_eq!(p.preview.reload_if_changed(), Some(Ok(())));
    let blue = settle(&mut p);
    save("reload_blue", &blue);
    let [r, _, b] = at(&blue, 0.5, 0.45);
    assert!(b > 150 && r < 60, "{:?}", at(&blue, 0.5, 0.45));

    // Broken: an error, the last good one still drawn.
    std::fs::write(&file, "domain = \"mesh\"\n[output]\ncolor = \"nowhere\"\n").unwrap();
    touch_later(&file);
    assert!(matches!(p.preview.reload_if_changed(), Some(Err(_))));
    assert_eq!(at(&settle(&mut p), 0.5, 0.45), at(&blue, 0.5, 0.45));

    // Another domain: the sky's scene.
    std::fs::write(&file, "domain = \"sky\"\n[output]\ncolor = [0.0, 1.0, 0.0]\n").unwrap();
    touch_later(&file);
    assert_eq!(p.preview.reload_if_changed(), Some(Ok(())));
    assert_eq!(domain_name(p.preview.domain()), "sky");
    let sky = settle(&mut p);
    save("reload_sky", &sky);
    let [r, g, b] = at(&sky, 0.1, 0.1);
    assert!(g > 150 && r < 60 && b < 60, "{:?}", at(&sky, 0.1, 0.1));
    std::fs::remove_dir_all(&dir).ok();
}

/// A modified time later than the last one seen (file systems may keep
/// only coarse times).
fn touch_later(file: &Path) {
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(2);
    std::fs::File::options().write(true).open(file).unwrap().set_modified(later).unwrap();
}

#[test]
fn a_texture_graph_is_baked_onto_a_card_and_baked_again_for_its_values() {
    let dir = std::env::temp_dir().join(format!("enso-preview-texture-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("textures")).unwrap();
    // The top half `top`, the bottom green: which way up it's drawn shows.
    std::fs::write(
        dir.join("textures/halves.texture.toml"),
        r#"
domain = "texture"
size = [64, 32]

[parameters]
top = { type = "vec3", default = [1.0, 0.0, 0.0] }

[output]
color = { op = "select", if = { op = "lt", a = "uv.y", b = 0.5 }, then = "top", else = [0.0, 1.0, 0.0] }
"#,
    )
    .unwrap();
    let mut p = preview(&dir, "textures/halves.texture.toml").unwrap();
    assert_eq!(domain_name(p.preview.domain()), "texture");
    let image = settle(&mut p);
    save("texture", &image);
    // The card: 2:1, centred; its top half above the middle.
    let [r, g, b] = at(&image, 0.5, 0.42);
    assert!(r > 200 && g < 40 && b < 40, "red on top: {:?}", [r, g, b]);
    let [r, g, b] = at(&image, 0.5, 0.58);
    assert!(g > 200 && r < 40 && b < 40, "green below: {:?}", [r, g, b]);
    assert!(differs(at(&image, 0.5, 0.25), at(&image, 0.01, 0.25)) < 10, "2:1: backdrop above the card");

    // A value set in Bindings: baked again, at once.
    p.preview.command(Command::Set { name: "top".into(), value: vec![0.0, 0.0, 1.0] });
    assert_eq!(p.preview.bake_if_asked(), Some(Ok(())));
    assert_eq!(p.preview.bake_if_asked(), None, "once");
    let image = settle(&mut p);
    save("texture_blue", &image);
    let [r, g, b] = at(&image, 0.5, 0.42);
    assert!(b > 200 && r < 40 && g < 40, "blue on top now: {:?}", [r, g, b]);
}

/// The example projects' texture graphs bake and are drawn (look at them
/// with `ENSO_PREVIEW_OUT`).
#[test]
fn the_example_texture_graphs_draw() {
    for name in ["cobbles", "bricks", "clouds", "rock"] {
        let mut p = preview(&content("static_mesh"), &format!("textures/{name}.texture.toml")).unwrap_or_else(|e| panic!("{name}: {e}"));
        let image = settle(&mut p);
        save(&format!("texture_{name}"), &image);
        // Somewhere on the card (a grid over it) isn't the backdrop.
        let backdrop = at(&image, 0.01, 0.5);
        let grid = (0..64).map(|k| (0.2 + (k % 8) as f32 * 0.08, 0.2 + (k / 8) as f32 * 0.08));
        assert!(grid.map(|(x, y)| differs(at(&image, x, y), backdrop)).max() > Some(60), "{name}: the card is drawn");
    }
}

/// A texture graph's outputs: each on a card, or one alone (`show`).
#[test]
fn one_output_of_a_texture_graph_can_be_shown_alone() {
    let mut p = preview(&content("static_mesh"), "textures/rock.texture.toml").unwrap();
    assert_eq!(p.preview.outputs(), ["albedo", "normal", "roughness"]);
    settle(&mut p);
    p.preview.command(Command::Show { output: Some("normal".into()), node: None });
    let image = settle(&mut p);
    save("texture_rock_normal", &image);
    // The normal map fills the middle: blue (straight up) on the whole.
    let grid = (0..64).map(|k| at(&image, 0.3 + (k % 8) as f32 * 0.05, 0.3 + (k / 8) as f32 * 0.05));
    let [r, g, b] = grid.fold([0u32; 3], |sum, p| [sum[0] + p[0] as u32, sum[1] + p[1] as u32, sum[2] + p[2] as u32]).map(|s| s / 64);
    assert!(b > 180 && b > r && b > g, "the normal map, big: {:?}", [r, g, b]);
    p.preview.command(Command::Show { output: None, node: None });
    let all = settle(&mut p);
    save("texture_rock_all", &all);
    let [r, g, b] = at(&all, 0.5, 0.5);
    assert!(differs([r, g, b], [0, 0, 255]) > 0, "between the cards again");
}

/// A texture graph's node: baked on its own when asked, a card per output
/// of it; one making no texture is said, and the last bake stays.
#[test]
fn a_texture_graphs_node_is_seen() {
    let mut p = preview(&content("static_mesh"), "textures/rock.texture.toml").unwrap();
    let all = settle(&mut p);
    p.preview.command(Command::Show { output: None, node: Some("cells".into()) });
    assert_eq!(p.preview.bake_if_asked(), Some(Ok(())), "baked on the fly");
    let image = settle(&mut p);
    save("texture_rock_node_cells", &image);
    assert!(image.pixels != all.pixels, "the node's cards, not the outputs'");
    p.preview.command(Command::Show { output: None, node: Some("cells".into()) });
    assert_eq!(p.preview.bake_if_asked(), None, "the same node: not again");
    p.preview.command(Command::Show { output: None, node: Some("stone".into()) });
    let err = p.preview.bake_if_asked().unwrap().unwrap_err();
    assert!(err.contains("makes no texture of its own"), "a parameter: {err}");
    // Inside a function (`call/node`): baked as that call makes it.
    p.preview.command(Command::Show { output: None, node: Some("cells/cell".into()) });
    assert_eq!(p.preview.bake_if_asked(), Some(Ok(())), "a node inside voronoi");
    let inside = settle(&mut p);
    save("texture_rock_node_cells_cell", &inside);
    assert!(inside.pixels != image.pixels, "not the call's own textures");
    p.preview.command(Command::Show { output: None, node: Some("cells/nope".into()) });
    let err = p.preview.bake_if_asked().unwrap().unwrap_err();
    assert!(err.contains("has no node `nope`"), "{err}");
    p.preview.command(Command::Show { output: None, node: None });
    assert_eq!(p.preview.bake_if_asked(), Some(Ok(())), "the outputs again");
}

/// A material's node: the material drawn with it as its colour.
#[test]
fn a_materials_node_is_seen() {
    let root = std::env::temp_dir().join(format!("enso-preview-view-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("materials")).unwrap();
    std::fs::write(
        root.join("materials/view.material.toml"),
        "domain = \"mesh\"\n[nodes]\npaint = { op = \"vec3\", x = 0.0, y = 0.0, z = 1.0 }\ndim = { op = \"mul\", a = \"paint\", b = 0.05 }\n[output]\ncolor = \"dim\"\n",
    )
    .unwrap();
    let mut p = preview(&root, "materials/view.material.toml").unwrap();
    let dim = settle(&mut p);
    let ball = |image: &Image| at(image, 0.5, 0.45);
    assert!(ball(&dim)[2] < 120, "dim: {:?}", ball(&dim));
    p.preview.command(Command::Show { output: None, node: Some("paint".into()) });
    assert_eq!(p.preview.bake_if_asked(), Some(Ok(())));
    let seen = settle(&mut p);
    save("material_node_paint", &seen);
    assert!(ball(&seen)[2] > 240 && ball(&seen)[0] < 20, "the node's blue: {:?}", ball(&seen));
    p.preview.command(Command::Show { output: None, node: Some("nope".into()) });
    let err = p.preview.bake_if_asked().unwrap().unwrap_err();
    assert!(err.contains("no node `nope`"), "{err}");
    // Back to the material.
    p.preview.command(Command::Show { output: None, node: None });
    assert_eq!(p.preview.bake_if_asked(), Some(Ok(())));
    assert!(ball(&settle(&mut p))[2] < 120);
    let _ = std::fs::remove_dir_all(&root);
}

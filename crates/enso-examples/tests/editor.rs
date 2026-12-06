//! The scene editor's helper (enso-editor) on a real project: a scene from
//! text, drawn offscreen through the editor's camera, an entity moved with
//! the gizmo, a text that doesn't load refused. A process of its own (the
//! asset and component registries are global).

use std::{path::PathBuf, thread, time::Duration};

use enso_editor::{Gizmo, Image, Session};
use enso_protocol::scene::{Pointer, PointerButton, PointerKind, SceneEvent};
use enso_visual::{Camera, glam::Vec2};

const WIDTH: u32 = 200;
const HEIGHT: u32 = 150;

/// A camera, and a red cube at the origin (with the game's component).
const SCENE: &str = r#"
[[entity]]
name = "camera"
[entity.Camera]
eye = [0, 1.5, 4]

[[entity]]
name = "cube"
[entity.Transform]
translation = [0, 0, 0]
[entity.MeshDraw]
mesh = "meshes/cube.mesh.toml"
material = "materials/cube.material.toml"
color = [1, 0, 0, 1]
[entity.Orbit]
index = 0
"#;

fn session() -> Session {
    let mut registry = enso_engine::Registry::new();
    enso_content::register(&mut registry);
    enso_visual::register(&mut registry);
    enso_sim::register_with_game(&mut registry, enso_examples::static_mesh::game);
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("content").join("editor");
    let mut session =
        Session::start(&enso_examples::project_dir("static_mesh"), &registry, Some(&out)).expect("the helper starts");
    session.editor.resize(WIDTH, HEIGHT);
    session
}

fn pixel(image: &Image, at: Vec2) -> [u8; 3] {
    let i = ((at.y.round() as u32 * image.width + at.x.round() as u32) * 4) as usize;
    [image.pixels[i], image.pixels[i + 1], image.pixels[i + 2]]
}

/// Frames until the centre is drawn on (what the scene names is loaded
/// by content, on its own thread).
fn render_until_drawn(session: &mut Session) -> Image {
    let centre = Vec2::new(WIDTH as f32 / 2.0, HEIGHT as f32 / 2.0);
    for _ in 0..500 {
        let image = session.render().expect("a frame");
        assert_eq!((image.width, image.height), (WIDTH, HEIGHT));
        if pixel(&image, centre).iter().any(|&c| c > 40) {
            return image;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("the cube was never drawn");
}

fn pointer(kind: PointerKind, at: Vec2) -> Pointer {
    Pointer { kind, x: at.x, y: at.y, button: PointerButton::Left, shift: false, delta: 0.0 }
}

#[test]
fn a_scene_from_text_is_drawn_and_its_entities_moved_with_the_gizmo() {
    let mut session = session();
    assert!(enso_editor::components().iter().any(|c| c == "Orbit"), "the game's components are registered");
    assert_eq!(session.editor.scene(SCENE), Ok(2));
    render_until_drawn(&mut session);
    let world = session.editor.world();
    assert_eq!(world.storage::<Camera>().map(|s| s.len()), Some(1), "only the editor's camera is looked through");
    let home = session.editor.orbit().camera();
    assert!(home.eye.distance(enso_visual::glam::Vec3::new(0.0, 1.5, 4.0)) < 1e-3, "home: the scene's camera");

    // Selected: the gizmo is drawn on it.
    session.editor.select(Some(1));
    let image = session.render().unwrap();
    let size = Vec2::new(WIDTH as f32, HEIGHT as f32);
    let gizmo = Gizmo::new(enso_visual::glam::Vec3::ZERO, session.editor.orbit().view_proj(size), size);
    let (_, tip) = gizmo.arrows()[0].expect("the X arrow is seen");
    assert_eq!(pixel(&image, tip), [230, 70, 70], "the X arrow's tip");

    // Dragged along X: moved there, then said where to.
    let (from, to) = gizmo.arrows()[0].unwrap();
    let further = tip + (to - from).normalize() * 30.0;
    assert!(session.editor.pointer(pointer(PointerKind::Down, tip)).is_empty());
    assert_eq!(session.editor.pointer(pointer(PointerKind::Move, further)), [SceneEvent::Moving { entity: 1 }]);
    let events = session.editor.pointer(pointer(PointerKind::Up, further));
    let [SceneEvent::Moved { entity: 1, translation: [x, y, z] }] = events[..] else { panic!("{events:?}") };
    assert!(x > 0.1 && y.abs() < 1e-4 && z.abs() < 1e-4, "moved along X: {:?}", [x, y, z]);

    // A text that doesn't load: refused, the last one stays.
    let error = session.editor.scene("[[entity]]\n[entity.Nope]\n").unwrap_err();
    assert!(error.contains("Nope"), "{error}");
    assert_eq!(session.editor.len(), 2);
    session.stop();
}

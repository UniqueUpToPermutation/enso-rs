//! The project template: creating a project, loading it, and running it
//! with its settings.

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use okami_block::{Delivery, InterfaceKind};
use okami_engine::{OKAMI_LINK, Project, Registry, Runtime, create_project, find_okami_source, link_okami, linked_okami};

/// This checkout, found at run time (the test runs inside it).
fn okami() -> PathBuf {
    find_okami_source().expect("tests run inside the okami repository").canonicalize().unwrap()
}

/// Every file under `dir`, not following links (so not into `.okami`).
fn files(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() && !kind.is_symlink() && entry.file_name() != OKAMI_LINK {
            out.extend(files(&entry.path()));
        } else if kind.is_file() {
            out.push(entry.path());
        }
    }
    out
}

fn scratch(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    std::env::temp_dir().join(format!("okami-{name}-{}-{nanos}", std::process::id()))
}

#[test]
fn creates_a_loadable_project() {
    let dir = scratch("project");
    create_project(&dir, "My Show", &okami()).unwrap();

    for file in [
        "okami.toml",
        "Cargo.toml",
        "Cargo.lock",
        "config/engine.toml",
        "content/README.md",
        "crates/app/Cargo.toml",
        "crates/app/src/main.rs",
        ".vscode/tasks.json",
        "okami.code-workspace",
    ] {
        assert!(dir.join(file).is_file(), "{file} missing");
    }
    assert!(!dir.join("Cargo.toml.in").exists());
    // okami is reached through the .okami link, by a relative path...
    let cargo = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap();
    assert!(cargo.contains(r#"path = ".okami/crates/okami-engine""#), "{cargo}");
    assert!(cargo.contains(r#"exclude = [".okami"]"#), "okami's crates must keep their own workspace: {cargo}");
    assert_eq!(linked_okami(&dir), Some(okami()));
    // ...and no file names this machine's folders (Cargo.lock is okami's own,
    // copied; it holds no paths either).
    let here = okami().to_string_lossy().into_owned();
    let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default();
    for file in files(&dir) {
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains(&here), "{} names the okami folder", file.display());
        assert!(home.is_empty() || !text.contains(&home), "{} names the home folder", file.display());
        assert!(!text.contains("{{"), "{} has a placeholder left", file.display());
    }
    assert!(std::fs::read_to_string(dir.join(".gitignore")).unwrap().contains("/.okami"));

    let project = Project::load(&dir).unwrap();
    assert_eq!(project.name(), "My Show");
    let modules: Vec<&str> = project.engine().modules.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(modules, ["winit", "content", "render", "audio", "midi", "sim"]);
    // Found from inside, too (what `cargo run -p app` relies on).
    assert_eq!(Project::find(&dir.join("crates/app/src")).unwrap().name(), "My Show");

    // Not over an existing project.
    assert!(create_project(&dir, "Again", &okami()).unwrap_err().to_string().contains("isn't empty"));
    assert!(create_project(&scratch("bad"), "a\"b", &okami()).is_err());

    // A fresh clone has no link; linking makes it (and relinking replaces it).
    std::fs::remove_file(dir.join(OKAMI_LINK)).or_else(|_| std::fs::remove_dir(dir.join(OKAMI_LINK))).unwrap();
    assert_eq!(linked_okami(&dir), None);
    link_okami(&dir, &okami()).unwrap();
    link_okami(&dir, &okami()).unwrap();
    assert_eq!(linked_okami(&dir), Some(okami()));
    assert!(link_okami(&dir, &dir).is_err(), "only an okami source folder can be linked");

    // Cleaning up removes the link, not what it points at.
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(okami().join("crates/okami-engine/Cargo.toml").is_file());
}

#[test]
fn the_template_sim_runs() {
    let dir = scratch("sim");
    create_project(&dir, "Sim test", &okami()).unwrap();
    // Only the sim (no sound card or window in tests), no VS Code.
    let config = std::fs::read_to_string(dir.join("config/engine.toml"))
        .unwrap()
        .replace(r#"modules = ["winit", "content", "render", "audio", "midi", "sim"]"#, r#"modules = ["sim"]"#)
        .replace(r#"address = "127.0.0.1:7878""#, r#"address = "off""#);
    std::fs::write(dir.join("config/engine.toml"), config).unwrap();

    let mut registry = Registry::builtin();
    okami_sim::register(&mut registry);
    let mut runtime = Runtime::start(Project::load(&dir).unwrap(), &registry);
    assert!(runtime.failed().is_empty(), "{:?}", runtime.failed());

    // Listen to the deltas it publishes, by ID, as a tool would (once
    // started, the runner is on its thread, so not by handle).
    let receiver = {
        let mut engine = runtime.engine().lock().unwrap();
        let snapshot = engine.snapshot();
        let out = snapshot.workstreams[0]
            .blocks
            .iter()
            .flat_map(|b| &b.interfaces)
            .find(|i| i.kind == InterfaceKind::Outbox && i.path == "publish/render_delta")
            .expect("the delta outbox")
            .id;
        engine.listen_id::<okami_visual::RenderDelta>(out, Delivery::Queue(16)).unwrap()
    };
    assert!(runtime.startup());
    assert_eq!(runtime.threads().collect::<Vec<_>>(), ["sim"]);

    // No renderer hands deltas back: the template's two are published, then
    // the sim waits (until shutdown wakes it).
    let start = Instant::now();
    let mut deltas = Vec::new();
    while deltas.len() < 2 && start.elapsed() < Duration::from_secs(5) {
        deltas.extend(receiver.drain());
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(50));
    deltas.extend(receiver.drain());
    assert_eq!(deltas.len(), 2);
    let globals = deltas[0].changes::<okami_visual::RenderSceneGlobals>().and_then(|c| c.iter().next()).and_then(|(_, g)| g.cloned());
    let clear_color = globals.map(|g| g.clear_color.to_array());
    assert_eq!(clear_color, Some([0.02, 0.02, 0.04, 1.0]), "the template's clear colour, in the first delta");
    drop(runtime);
    std::fs::remove_dir_all(&dir).unwrap();
}

//! The project template: creating a project, loading it, and running the
//! template's example module (its source is compiled right here).

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use enso_block::{Delivery, InterfaceKind};
use enso_engine::{ENSO_LINK, Project, Registry, Runtime, create_project, find_enso_source, link_enso, linked_enso};

/// The template's `crates/pulse/src/lib.rs`, compiled as a module of this
/// test: if the template stops building, this test does.
#[path = "../template/crates/pulse/src/lib.rs"]
mod pulse;

/// This checkout, found at run time (the test runs inside it).
fn enso() -> PathBuf {
    find_enso_source().expect("tests run inside the enso repository").canonicalize().unwrap()
}

/// Every file under `dir`, not following links (so not into `.enso`).
fn files(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() && !kind.is_symlink() && entry.file_name() != ENSO_LINK {
            out.extend(files(&entry.path()));
        } else if kind.is_file() {
            out.push(entry.path());
        }
    }
    out
}

fn scratch(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    std::env::temp_dir().join(format!("enso-{name}-{}-{nanos}", std::process::id()))
}

#[test]
fn creates_a_loadable_project() {
    let dir = scratch("project");
    create_project(&dir, "My Show", &enso()).unwrap();

    for file in [
        "enso.toml",
        "Cargo.toml",
        "Cargo.lock",
        "config/engine.toml",
        "content/README.md",
        "crates/app/Cargo.toml",
        "crates/app/src/main.rs",
        "crates/pulse/Cargo.toml",
        "crates/pulse/src/lib.rs",
        ".vscode/tasks.json",
        "enso.code-workspace",
    ] {
        assert!(dir.join(file).is_file(), "{file} missing");
    }
    assert!(!dir.join("Cargo.toml.in").exists());
    // enso is reached through the .enso link, by a relative path...
    let cargo = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap();
    assert!(cargo.contains(r#"path = ".enso/crates/enso-engine""#), "{cargo}");
    assert!(cargo.contains(r#"exclude = [".enso"]"#), "enso's crates must keep their own workspace: {cargo}");
    assert_eq!(linked_enso(&dir), Some(enso()));
    // ...and no file names this machine's folders (Cargo.lock is enso's own,
    // copied; it holds no paths either).
    let here = enso().to_string_lossy().into_owned();
    let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default();
    for file in files(&dir) {
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains(&here), "{} names the enso folder", file.display());
        assert!(home.is_empty() || !text.contains(&home), "{} names the home folder", file.display());
        assert!(!text.contains("{{"), "{} has a placeholder left", file.display());
    }
    assert!(std::fs::read_to_string(dir.join(".gitignore")).unwrap().contains("/.enso"));

    let project = Project::load(&dir).unwrap();
    assert_eq!(project.name(), "My Show");
    let modules: Vec<&str> = project.engine().modules.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(modules, ["winit", "content", "render", "audio", "pulse"]);
    // Found from inside, too (what `cargo run -p app` relies on).
    assert_eq!(Project::find(&dir.join("crates/app/src")).unwrap().name(), "My Show");

    // Not over an existing project.
    assert!(create_project(&dir, "Again", &enso()).unwrap_err().to_string().contains("isn't empty"));
    assert!(create_project(&scratch("bad"), "a\"b", &enso()).is_err());

    // A fresh clone has no link; linking makes it (and relinking replaces it).
    std::fs::remove_file(dir.join(ENSO_LINK)).or_else(|_| std::fs::remove_dir(dir.join(ENSO_LINK))).unwrap();
    assert_eq!(linked_enso(&dir), None);
    link_enso(&dir, &enso()).unwrap();
    link_enso(&dir, &enso()).unwrap();
    assert_eq!(linked_enso(&dir), Some(enso()));
    assert!(link_enso(&dir, &dir).is_err(), "only an enso source folder can be linked");

    // Cleaning up removes the link, not what it points at.
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(enso().join("crates/enso-engine/Cargo.toml").is_file());
}

#[test]
fn the_template_module_runs() {
    let dir = scratch("pulse");
    create_project(&dir, "Pulse test", &enso()).unwrap();
    // Only the pulse module (no sound card or window in tests), no VS Code.
    let config = std::fs::read_to_string(dir.join("config/engine.toml"))
        .unwrap()
        .replace(r#"modules = ["winit", "content", "render", "audio", "pulse"]"#, r#"modules = ["pulse"]"#)
        .replace(r#"address = "127.0.0.1:7878""#, r#"address = "off""#)
        .replace("rate = 60 ", "rate = 500 ");
    std::fs::write(dir.join("config/engine.toml"), config).unwrap();

    let mut registry = Registry::builtin();
    pulse::register(&mut registry);
    let mut runtime = Runtime::start(Project::load(&dir).unwrap(), &registry);
    assert!(runtime.failed().is_empty(), "{:?}", runtime.failed());
    assert!(runtime.startup());
    assert_eq!(runtime.threads().collect::<Vec<_>>(), ["pulse"]);

    // Listen to its level outbox by ID, as a tool would (the runner is on
    // its thread now, so not by handle).
    let receiver = {
        let mut engine = runtime.engine().lock().unwrap();
        let snapshot = engine.snapshot();
        let level = snapshot.workstreams[0]
            .blocks
            .iter()
            .flat_map(|b| &b.interfaces)
            .find(|i| i.kind == InterfaceKind::Outbox && i.path == "work/level/level")
            .expect("the level outbox")
            .id;
        engine.listen_id::<f32>(level, Delivery::Queue(1000)).unwrap()
    };
    let start = Instant::now();
    let mut levels = Vec::new();
    while levels.len() < 50 && start.elapsed() < Duration::from_secs(5) {
        levels.extend(receiver.drain());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(levels.len() >= 50, "only {} levels", levels.len());
    assert!(levels.iter().all(|l| (0.0..=1.0).contains(l)));
    assert!(levels.windows(2).any(|w| w[0] != w[1]), "the pulse should move");
    drop(runtime);
    std::fs::remove_dir_all(&dir).unwrap();
}

//! Creating a project from the template in `crates/enso-engine/template/`
//! (see [`crate::project`] for the layout), and linking it to enso.
//!
//! **No project file names a machine's paths.** A project reaches enso
//! through `.enso`, a link inside the project to the enso source folder
//! (a symlink; on Windows a directory junction, which needs no special
//! rights). The link is git-ignored and made per machine ([`link_enso`]),
//! so the same project builds wherever it's cloned, against whichever
//! enso checkout that machine has. Cargo can't take a dependency path from
//! a variable, so this is how the location stays out of `Cargo.toml`.
//!
//! The template's files are compiled into this crate (`include_str!`).
//! `{{name}}` is replaced; `.in` suffixes (which keep Cargo from treating
//! template manifests as real ones) are dropped. The example module's
//! source is also compiled by `tests/template.rs`, so the template can't
//! silently stop building.

use std::path::{Path, PathBuf};

const FILES: &[(&str, &str)] = &[
    ("enso.toml", include_str!("../template/enso.toml")),
    ("Cargo.toml.in", include_str!("../template/Cargo.toml.in")),
    ("README.md", include_str!("../template/README.md")),
    ("enso.code-workspace", include_str!("../template/enso.code-workspace")),
    (".gitignore", include_str!("../template/.gitignore")),
    (".vscode/tasks.json", include_str!("../template/.vscode/tasks.json")),
    ("config/engine.toml", include_str!("../template/config/engine.toml")),
    ("content/README.md", include_str!("../template/content/README.md")),
    ("crates/app/Cargo.toml.in", include_str!("../template/crates/app/Cargo.toml.in")),
    ("crates/app/src/main.rs", include_str!("../template/crates/app/src/main.rs")),
    ("crates/pulse/Cargo.toml.in", include_str!("../template/crates/pulse/Cargo.toml.in")),
    ("crates/pulse/src/lib.rs", include_str!("../template/crates/pulse/src/lib.rs")),
];

/// The link inside a project to the enso source folder.
pub const ENSO_LINK: &str = ".enso";

/// The environment variable naming the enso source folder.
pub const SOURCE_VAR: &str = "ENSO_SOURCE";

#[derive(Debug, thiserror::Error)]
pub enum CreateError {
    #[error("{0} already exists and isn't empty")]
    NotEmpty(PathBuf),
    #[error("a project name can't be empty, or contain quotes, backslashes or line breaks")]
    BadName,
    #[error("{0} doesn't look like the enso source folder (no crates/enso-engine)")]
    NotEnso(PathBuf),
    #[error("{0} isn't an enso project (no enso.toml)")]
    NotProject(PathBuf),
    #[error("{path}: {source}")]
    Io { path: PathBuf, source: std::io::Error },
}

/// Whether `dir` is the enso source folder.
pub fn is_enso_source(dir: &Path) -> bool {
    dir.join("crates/enso-engine/Cargo.toml").is_file()
}

/// Find the enso source folder at run time (never a path built in): the
/// `ENSO_SOURCE` variable, else a folder above this program (tools run
/// from enso's `target/`), else a folder at or above the current one.
pub fn find_enso_source() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(SOURCE_VAR).map(PathBuf::from) {
        return is_enso_source(&dir).then_some(dir);
    }
    let exe = std::env::current_exe().ok();
    let cwd = std::env::current_dir().ok();
    [exe, cwd]
        .into_iter()
        .flatten()
        .find_map(|start| start.ancestors().find(|dir| is_enso_source(dir)).map(Path::to_path_buf))
}

/// The enso source folder `project` is linked to, if its `.enso` link
/// exists and leads to one.
pub fn linked_enso(project: &Path) -> Option<PathBuf> {
    let target = project.join(ENSO_LINK).canonicalize().ok()?;
    is_enso_source(&target).then_some(target)
}

/// Point `project`'s `.enso` link at `enso` (replacing an old link; never
/// a real folder).
pub fn link_enso(project: &Path, enso: &Path) -> Result<(), CreateError> {
    if !is_enso_source(enso) {
        return Err(CreateError::NotEnso(enso.to_owned()));
    }
    if !project.join(crate::MANIFEST).is_file() {
        return Err(CreateError::NotProject(project.to_owned()));
    }
    let link = project.join(ENSO_LINK);
    let io = |source| CreateError::Io { path: link.clone(), source };
    if let Ok(meta) = std::fs::symlink_metadata(&link) {
        if meta.file_type().is_dir() {
            // A real folder (or a Windows junction, which also reports as a
            // directory here): only a junction may be replaced.
            if linked_enso(project).is_none() && link.read_dir().map(|mut d| d.next().is_some()).unwrap_or(false) {
                return Err(io(std::io::Error::other(".enso is a real folder, not a link; move it away first")));
            }
            std::fs::remove_dir(&link).map_err(io)?;
        } else {
            remove_link(&link).map_err(io)?;
        }
    }
    let target = enso.canonicalize().unwrap_or_else(|_| enso.to_owned());
    make_dir_link(&target, &link).map_err(io)
}

#[cfg(unix)]
fn make_dir_link(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

/// A directory symlink needs Developer Mode or admin rights on Windows; a
/// junction needs neither, so fall back to one (`mklink /J`, which the
/// standard library can't make).
#[cfg(windows)]
fn make_dir_link(target: &Path, link: &Path) -> std::io::Result<()> {
    if std::os::windows::fs::symlink_dir(target, link).is_ok() {
        return Ok(());
    }
    let status = std::process::Command::new("cmd").arg("/C").arg("mklink").arg("/J").arg(link).arg(target).status()?;
    if status.success() { Ok(()) } else { Err(std::io::Error::other("mklink /J failed")) }
}

#[cfg(unix)]
fn remove_link(link: &Path) -> std::io::Result<()> {
    std::fs::remove_file(link)
}

#[cfg(windows)]
fn remove_link(link: &Path) -> std::io::Result<()> {
    std::fs::remove_dir(link).or_else(|_| std::fs::remove_file(link))
}

/// Create a project called `name` in `dir` (created if missing; must be
/// empty if it exists) and link it to `enso` (the enso source folder).
/// Copies enso's `Cargo.lock`, so the project starts on the same dependency
/// versions enso is tested with.
pub fn create_project(dir: &Path, name: &str, enso: &Path) -> Result<(), CreateError> {
    if name.trim().is_empty() || name.contains(['"', '\\', '\n', '\r']) {
        return Err(CreateError::BadName);
    }
    if !is_enso_source(enso) {
        return Err(CreateError::NotEnso(enso.to_owned()));
    }
    let io = |path: &Path| {
        let path = path.to_owned();
        move |source| CreateError::Io { path, source }
    };
    if dir.exists() && std::fs::read_dir(dir).map_err(io(dir))?.next().is_some() {
        return Err(CreateError::NotEmpty(dir.to_owned()));
    }
    for (relative, text) in FILES {
        let path = dir.join(relative.strip_suffix(".in").unwrap_or(relative));
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(io(parent))?;
        }
        std::fs::write(&path, text.replace("{{name}}", name.trim())).map_err(io(&path))?;
    }
    let lock = enso.join("Cargo.lock");
    if lock.is_file() {
        std::fs::copy(&lock, dir.join("Cargo.lock")).map_err(io(&lock))?;
    }
    link_enso(dir, enso)
}

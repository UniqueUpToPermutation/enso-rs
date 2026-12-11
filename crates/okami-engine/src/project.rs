//! An okami **project**: a folder (and Cargo workspace) holding
//!
//! ```text
//! my-show/
//! ├── okami.toml          marks the folder as a project: [project] name = "..."
//! ├── Cargo.toml         a Cargo workspace over crates/*
//! ├── config/
//! │   └── engine.toml    which modules to create, and their settings
//! ├── content/           textures, sounds, fonts, ... (read by modules)
//! └── crates/
//!     ├── app/           the binary: okami_editor::main(registry) (the project, or the scene editor's helper)
//!     └── ...            the project's own modules
//! ```
//!
//! `config/engine.toml`:
//!
//! ```toml
//! [engine]
//! modules = ["audio", "pulse"]   # created and configured in this order
//!
//! [modules.audio]                # settings of the module instance "audio";
//! device = "default"             # its kind is the name unless `kind = ...`
//!
//! [modules.pulse]
//! rate = 60
//!
//! [vscode]
//! address = "127.0.0.1:7878"     # the VS Code extension; "off" to disable
//! ```

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use serde::{Deserialize, de::DeserializeOwned};

/// The file that marks a folder as an okami project.
pub const MANIFEST: &str = "okami.toml";
/// The engine configuration, relative to the project folder.
pub const ENGINE_CONFIG: &str = "config/engine.toml";

/// Loading a project failed. Messages name the file.
#[derive(Debug, thiserror::Error)]
pub enum ProjectError {
    #[error("no okami project ({MANIFEST}) in {0} or any folder above it")]
    NotFound(PathBuf),
    #[error("{path}: {source}")]
    Read { path: PathBuf, source: std::io::Error },
    #[error("{path}: {message}")]
    Parse { path: PathBuf, message: String },
    #[error("{path}: {message}")]
    Invalid { path: PathBuf, message: String },
}

/// A loaded project: where it is, its manifest, and its engine config.
#[derive(Debug, Clone)]
pub struct Project {
    root: PathBuf,
    name: String,
    engine: EngineConfig,
    /// Never connect to VS Code ([`without_vscode`](Self::without_vscode)).
    no_vscode: bool,
}

/// `config/engine.toml`, checked.
#[derive(Debug, Clone, PartialEq)]
pub struct EngineConfig {
    /// In creation order.
    pub modules: Vec<ModuleConfig>,
    /// Where the VS Code extension listens (`None`: don't connect). The
    /// `OKAMI_VSCODE` environment variable overrides it.
    pub vscode: Option<String>,
    /// How often the host thread runs module updates, in Hz.
    pub update_rate: f64,
    /// Threads in the pool that runs every workstream's Parallel phase
    /// (`None`: the threads the machine runs at once, less one per
    /// workstream with a compute-heavy thread of its own, e.g. audio).
    /// Only a size: the pool is always used.
    pub workers: Option<usize>,
}

/// One module instance to create.
#[derive(Debug, Clone, PartialEq)]
pub struct ModuleConfig {
    /// The instance's name (its key in `[modules]`, and in `engine.modules`).
    pub name: String,
    /// Which registered module to create: `kind = ...`, or the name.
    pub kind: String,
    pub settings: Settings,
}

/// A module's settings: its `[modules.<name>]` table, minus `kind`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Settings(toml::Table);

impl Settings {
    pub fn new(table: toml::Table) -> Self {
        Self(table)
    }

    /// The settings as a module's own type (serde). Unknown or missing
    /// fields are up to `T`'s serde attributes (`#[serde(default)]`,
    /// `#[serde(deny_unknown_fields)]`).
    pub fn parse<T: DeserializeOwned>(&self) -> Result<T, toml::de::Error> {
        toml::Value::Table(self.0.clone()).try_into()
    }

    pub fn table(&self) -> &toml::Table {
        &self.0
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestFile {
    project: ProjectSection,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectSection {
    name: String,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct EngineFile {
    #[serde(default)]
    engine: EngineSection,
    #[serde(default)]
    modules: BTreeMap<String, toml::Table>,
    #[serde(default)]
    vscode: VscodeSection,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, default)]
struct EngineSection {
    modules: Vec<String>,
    update_rate: f64,
    workers: Option<usize>,
}

impl Default for EngineSection {
    fn default() -> Self {
        Self { modules: Vec::new(), update_rate: 30.0, workers: None }
    }
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct VscodeSection {
    address: Option<String>,
}

impl Project {
    /// Load the project in `root` (the folder holding `okami.toml`).
    pub fn load(root: impl Into<PathBuf>) -> Result<Self, ProjectError> {
        let root = root.into();
        let manifest: ManifestFile = read_toml(&root.join(MANIFEST))?;
        let engine = EngineConfig::parse(&read(&root.join(ENGINE_CONFIG))?)
            .map_err(|message| ProjectError::Invalid { path: root.join(ENGINE_CONFIG), message })?;
        Ok(Self { root, name: manifest.project.name, engine, no_vscode: false })
    }

    /// Load the project containing `start`: the nearest folder at or above
    /// it holding `okami.toml`.
    pub fn find(start: &Path) -> Result<Self, ProjectError> {
        let start = start.canonicalize().unwrap_or_else(|_| start.to_owned());
        let root =
            start.ancestors().find(|dir| dir.join(MANIFEST).is_file()).ok_or(ProjectError::NotFound(start.clone()))?;
        Self::load(root)
    }

    /// A project from parts, without files (tests, tools).
    pub fn in_memory(root: impl Into<PathBuf>, name: &str, engine: EngineConfig) -> Self {
        Self { root: root.into(), name: name.to_owned(), engine, no_vscode: false }
    }

    /// This project, never connecting to VS Code, whatever `OKAMI_VSCODE`
    /// or its config say: for a program that talks to VS Code its own way
    /// (the scene editor's helper, through its stdin and stdout).
    pub fn without_vscode(mut self) -> Self {
        self.no_vscode = true;
        self
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn engine(&self) -> &EngineConfig {
        &self.engine
    }

    /// `content/`: where textures, sounds and the like live.
    pub fn content_dir(&self) -> PathBuf {
        self.root.join("content")
    }

    /// Where this project's programs (its app, the content builder) find
    /// the VS Code extension: `OKAMI_VSCODE` if set, else `[vscode] address`
    /// in `config/engine.toml`. `None`: don't connect (always, made
    /// [`without_vscode`](Self::without_vscode)).
    pub fn vscode_address(&self) -> Option<String> {
        if self.no_vscode {
            return None;
        }
        match std::env::var_os(okami_vscode::ADDRESS_VAR) {
            Some(_) => okami_vscode::address_from_env(),
            None => self.engine().vscode.clone(),
        }
    }

    pub fn config_dir(&self) -> PathBuf {
        self.root.join("config")
    }
}

impl EngineConfig {
    /// Parse the text of `config/engine.toml`. Errors are messages for
    /// people (they're shown with the file name).
    pub fn parse(text: &str) -> Result<Self, String> {
        let file: EngineFile = toml::from_str(text).map_err(|e| e.to_string())?;
        if !(file.engine.update_rate.is_finite() && file.engine.update_rate > 0.0) {
            return Err(format!("engine.update_rate must be a positive number, not {}", file.engine.update_rate));
        }
        if file.engine.workers == Some(0) {
            return Err("engine.workers must be at least 1 (leave it out for the default: one per core, less one per compute-heavy workstream thread)".to_owned());
        }
        let mut modules = Vec::new();
        for name in &file.engine.modules {
            if modules.iter().any(|m: &ModuleConfig| &m.name == name) {
                return Err(format!("module {name:?} is listed twice in engine.modules"));
            }
            let mut table = file.modules.get(name).cloned().unwrap_or_default();
            let kind = match table.remove("kind") {
                None => name.clone(),
                Some(toml::Value::String(kind)) => kind,
                Some(other) => return Err(format!("modules.{name}.kind must be a string, not {other}")),
            };
            modules.push(ModuleConfig { name: name.clone(), kind, settings: Settings(table) });
        }
        for name in file.modules.keys().filter(|n| !file.engine.modules.contains(n)) {
            log::warn!("[modules.{name}] isn't listed in engine.modules, so it isn't created");
        }
        let vscode = match file.vscode.address.as_deref().map(str::trim) {
            None => Some(okami_vscode::DEFAULT_ADDRESS.to_owned()),
            Some("" | "off") => None,
            Some(address) => Some(address.to_owned()),
        };
        Ok(Self { modules, vscode, update_rate: file.engine.update_rate, workers: file.engine.workers })
    }
}

fn read(path: &Path) -> Result<String, ProjectError> {
    std::fs::read_to_string(path).map_err(|source| ProjectError::Read { path: path.to_owned(), source })
}

fn read_toml<T: DeserializeOwned>(path: &Path) -> Result<T, ProjectError> {
    toml::from_str(&read(path)?).map_err(|e| ProjectError::Parse { path: path.to_owned(), message: e.to_string() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_modules_in_order_with_kinds_and_settings() {
        let config = EngineConfig::parse(
            r#"
            [engine]
            modules = ["synth", "pulse"]

            [modules.synth]
            kind = "audio"
            device = "none"

            [modules.pulse]
            rate = 60

            [modules.unused]
            x = 1
            "#,
        )
        .unwrap();
        let names: Vec<(&str, &str)> = config.modules.iter().map(|m| (m.name.as_str(), m.kind.as_str())).collect();
        assert_eq!(names, [("synth", "audio"), ("pulse", "pulse")]);
        assert_eq!(config.modules[0].settings.table().get("device").and_then(|v| v.as_str()), Some("none"));
        assert!(config.modules[0].settings.table().get("kind").is_none());
        assert_eq!(config.vscode.as_deref(), Some(okami_vscode::DEFAULT_ADDRESS));
        assert_eq!(config.update_rate, 30.0);
    }

    #[test]
    fn reports_mistakes() {
        assert!(EngineConfig::parse("[engine]\nmodulez = []").unwrap_err().contains("modulez"));
        assert!(EngineConfig::parse("[engine]\nmodules = [\"a\", \"a\"]").unwrap_err().contains("twice"));
        assert!(EngineConfig::parse("[engine]\nupdate_rate = 0").unwrap_err().contains("positive"));
        assert_eq!(EngineConfig::parse("[vscode]\naddress = \"off\"").unwrap().vscode, None);
        assert!(EngineConfig::parse("").unwrap().modules.is_empty());
        assert!(EngineConfig::parse("[engine]\nworkers = 0").unwrap_err().contains("at least 1"));
    }

    #[test]
    fn a_project_without_vscode_never_connects() {
        let config = EngineConfig::parse("[vscode]\naddress = \"127.0.0.1:9\"").unwrap();
        let project = Project::in_memory(".", "test", config);
        // Whatever OKAMI_VSCODE says where the tests run.
        assert_eq!(project.without_vscode().vscode_address(), None);
    }

    #[test]
    fn workers_default_to_automatic() {
        assert_eq!(EngineConfig::parse("").unwrap().workers, None);
        assert_eq!(EngineConfig::parse("[engine]\nworkers = 3").unwrap().workers, Some(3));
    }
}

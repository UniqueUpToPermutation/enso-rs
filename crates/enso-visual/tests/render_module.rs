//! The `render` engine module, without a real window: its startup block
//! needs one, so without it startup fails and the engine never runs.
//! (Drawing into a window is checked by running a project; see
//! docs/agents/enso-visual.md.)

use enso_block::{Block, Io, Out, Ports};
use enso_engine::{
    Configure, EngineConfig, Module, ModuleConfig, ModuleError, Project, Registry, Runtime, Settings,
    window::{WINDOW, WindowPort},
};

/// A window module whose window couldn't be opened: its startup block
/// provides `WINDOW` but leaves it `None` (without failing itself).
struct NoWindow;

#[derive(Ports, Default)]
struct EmptyWindow {
    #[output(provides = WINDOW)]
    window: Out<WindowPort>,
}

impl Block for EmptyWindow {
    fn process(&mut self, _io: &Io) {}
}

impl Module for NoWindow {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        cx.add_startup(EmptyWindow::default());
        Ok(())
    }
}

fn project(modules: &[(&str, &str)]) -> Project {
    let modules = modules
        .iter()
        .map(|(name, settings)| ModuleConfig {
            name: (*name).into(),
            kind: (*name).into(),
            settings: Settings::new(toml::from_str(settings).unwrap()),
        })
        .collect();
    let config = EngineConfig { modules, vscode: None, update_rate: 100.0 };
    Project::in_memory(std::env::temp_dir(), "test", config)
}

fn registry() -> Registry {
    let mut registry = Registry::new();
    enso_visual::register(&mut registry);
    registry.add("window", |_| Ok(Box::new(NoWindow)));
    registry
}

#[test]
fn registered_as_render() {
    let mut registry = Registry::new();
    enso_visual::register(&mut registry);
    assert_eq!(registry.kinds().collect::<Vec<_>>(), ["render"]);
}

fn assert_no_window(runtime: &mut Runtime) {
    assert!(runtime.failed().is_empty(), "{:?}", runtime.failed());
    assert!(!runtime.startup(), "startup should fail without a window");
    assert_eq!(runtime.failed().len(), 1, "{:?}", runtime.failed());
    assert_eq!(runtime.failed()[0].module, "render");
    assert!(runtime.failed()[0].error.contains("no window to draw into"), "{:?}", runtime.failed());
    // The render thread never started.
    assert_eq!(runtime.threads().count(), 0);
}

#[test]
fn without_a_window_module_startup_fails() {
    // Order doesn't matter any more: the tag links whatever is listed.
    let mut runtime = Runtime::start(project(&[("render", "")]), &registry());
    assert_no_window(&mut runtime);
}

#[test]
fn without_an_open_window_startup_fails() {
    let mut runtime = Runtime::start(project(&[("render", ""), ("window", "")]), &registry());
    assert_no_window(&mut runtime);
}

#[test]
fn settings_are_checked() {
    let runtime = Runtime::start(project(&[("window", ""), ("render", "vsinc = false")]), &registry());
    assert_eq!(runtime.failed().len(), 1);
    assert!(runtime.failed()[0].error.contains("vsinc"), "{:?}", runtime.failed());
}

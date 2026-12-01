//! The `render` engine module, without a real window: it needs a window
//! service, and idles until a window opens. (Drawing into a window is
//! checked by running a project; see docs/agents/enso-visual.md.)

use std::{sync::Arc, time::Duration};

use enso_engine::{
    Configure, EngineConfig, Module, ModuleConfig, ModuleError, Project, Registry, Runtime, Settings,
    window::{NativeWindow, NativeWindowProvider},
};

/// A window module whose window never opens.
struct NoWindowYet;

impl NativeWindowProvider for NoWindowYet {
    fn window(&self) -> Option<Arc<dyn NativeWindow>> {
        None
    }
}

impl Module for NoWindowYet {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        cx.provide::<dyn NativeWindowProvider>(Arc::new(NoWindowYet))?;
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
    registry.add("window", |_| Ok(Box::new(NoWindowYet)));
    registry
}

#[test]
fn registered_as_render() {
    let mut registry = Registry::new();
    enso_visual::register(&mut registry);
    assert_eq!(registry.kinds().collect::<Vec<_>>(), ["render"]);
}

#[test]
fn without_a_window_module_render_is_left_out() {
    // Listed before the window: in configure it can't see it yet.
    let runtime = Runtime::start(project(&[("render", ""), ("window", "")]), &registry());
    assert_eq!(runtime.failed().len(), 1, "{:?}", runtime.failed());
    assert_eq!(runtime.failed()[0].module, "render");
    assert!(runtime.failed()[0].error.contains("no window to draw into"), "{:?}", runtime.failed());
    assert_eq!(runtime.modules().collect::<Vec<_>>(), ["window"]);
}

#[test]
fn idles_until_the_window_opens() {
    let mut runtime = Runtime::start(project(&[("window", ""), ("render", "rate = 200.0")]), &registry());
    assert!(runtime.failed().is_empty(), "{:?}", runtime.failed());
    assert_eq!(runtime.threads().collect::<Vec<_>>(), ["render"]);
    // Host updates ask for the window; steps run with nothing to draw into.
    for _ in 0..5 {
        runtime.update();
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(runtime); // joins the render thread: it didn't panic
}

#[test]
fn settings_are_checked() {
    let runtime = Runtime::start(project(&[("window", ""), ("render", "vsinc = false")]), &registry());
    assert_eq!(runtime.failed().len(), 1);
    assert!(runtime.failed()[0].error.contains("vsinc"), "{:?}", runtime.failed());
}

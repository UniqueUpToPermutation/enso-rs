//! The `render` engine module, without a real window: its startup block
//! needs one, so without it startup fails and the engine never runs.
//! (Drawing into a window is checked by running a project; see
//! docs/agents/enso-visual.md.)

use enso_block::{Block, Engine, Inbox, Io, Out, Ports, Workstream};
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

/// A stand-in sim: takes drawn worlds back (tag `DRAWN`), counting them
/// and keeping the last one's clear colour.
#[derive(Ports, Default)]
struct Sim {
    #[inbox(provides = enso_visual::runtime::DRAWN)]
    drawn: Inbox<enso_visual::RenderWorld>,
    #[output]
    returned: Out<u32>,
    #[output]
    last: Out<f32>,
}

impl Block for Sim {
    fn process(&mut self, io: &Io) {
        for world in io.receive(self.drawn) {
            *io.write(self.returned) += 1;
            *io.write(self.last) = world.clear_color.x;
        }
    }
}

#[test]
fn the_render_workstream_takes_worlds_by_tag_and_hands_them_back() {
    use enso_visual::runtime::{Render, WORLD, workstream};
    let settings = enso_visual::runtime::RenderSettings { rate: 1000.0, ..Default::default() };
    let mut engine = Engine::new();
    let render = engine.add("render", workstream(&settings).unwrap());
    let sim = engine.add("sim", Workstream::build(Sim::default()).unwrap());
    engine.check_tags().unwrap();
    assert!(engine.unresolved_tags().is_empty(), "{:?}", engine.unresolved_tags());

    let world = engine.work::<Render>(render).unwrap().world;
    let sim_root = engine.root::<Sim>(sim).unwrap();
    let (returned, last) = (sim_root.returned, sim_root.last);
    let shade = |x: f32| {
        let mut w = enso_visual::RenderWorld::default();
        w.clear_color.x = x;
        w
    };
    let sender = engine.sender_tag(WORLD).unwrap();

    // No world yet: the step times out (one frame) and draws the empty one.
    engine.step_all();
    assert!(engine.workstream(render).unwrap().read(world).unwrap().is_none());

    sender.send(shade(0.25));
    engine.step_all();
    assert_eq!(engine.workstream(render).unwrap().read(world).unwrap().as_ref().unwrap().clear_color.x, 0.25);
    assert_eq!(*engine.workstream(sim).unwrap().read(returned).unwrap(), 0);

    // A newer world replaces it; the old one goes back to the sim.
    sender.send(shade(0.5));
    engine.step_all();
    assert_eq!(engine.workstream(render).unwrap().read(world).unwrap().as_ref().unwrap().clear_color.x, 0.5);
    assert_eq!(*engine.workstream(sim).unwrap().read(returned).unwrap(), 1);
    assert_eq!(*engine.workstream(sim).unwrap().read(last).unwrap(), 0.25);
}

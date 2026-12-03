//! Shared harness for the enso-visual examples.
//!
//! Cargo builds every `examples/*.rs` and `examples/*/main.rs` as an example.
//! This directory has neither, so it is not an example itself; each example
//! includes it with `mod common;`.
//!
//! An example implements [`Example`] and gets, for free:
//! * a window that simulates and renders once per frame ([`run`]): the
//!   example keeps its scene in a sim ECS world, as a sim workstream
//!   would; each frame, what changed in it ([`RenderDelta`]) is applied to
//!   a second ECS (the render ECS), which is then drawn through its queries;
//!   **Esc** quits;
//! * shader hot reload via [`Setup::mesh_shader`];
//! * a headless golden-image test ([`assert_golden`], test builds only).

// Each example uses a different subset of this module; don't warn about the rest.
#![allow(dead_code)]

#[cfg(test)]
mod golden;
mod window;

use std::{
    path::PathBuf,
    time::{Duration, Instant, SystemTime},
};

use enso_ecs::{Component, Ecs, Entity, World};
use enso_visual::{
    BlendMode, MaterialValues, MeshShaderId, RenderDelta, RenderError, RenderTarget, Renderer, RenderSceneGlobals,
    SceneQueries, ShaderDesc, SkinnedShaderId, SkyShaderId, SpriteShaderId, TextShaderId, WgpuRenderer,
    glam::Vec4,
    sky::SkyShaderDesc,
};

#[cfg(test)]
pub use golden::assert_golden;
pub use window::run;

// ---- what an example implements ---------------------------------------------

pub trait Example: 'static {
    /// Shown in the window title.
    const TITLE: &'static str;

    /// Simulation time (seconds) captured by the golden-image test, which
    /// simulates frames at a steady [`GOLDEN_FPS`] up to it.
    const GOLDEN_TIME: f64 = 1.0;

    /// Create GPU resources, and put in [`Setup::sim`] what the scene
    /// starts with. Called once, after the GPU exists.
    fn init(setup: &mut Setup<'_>) -> Self;

    /// Change the scene for `time` (seconds). Called once per frame. Only
    /// what changes needs touching: the scene keeps everything else.
    fn simulate(&mut self, time: f64, sim: &mut Sim<'_>);
}

/// Handed to [`Example::init`].
pub struct Setup<'a> {
    pub renderer: &'a mut WgpuRenderer,
    /// The scene, to fill.
    pub sim: Sim<'a>,
    shaders: &'a mut ShaderWatcher,
}

/// The example's scene: its sim ECS world (changed directly: no sim
/// workstream here), and the entity holding what belongs to the whole
/// scene.
pub struct Sim<'a> {
    pub world: &'a mut World,
    scene: Entity,
}

impl Sim<'_> {
    /// A new object.
    pub fn spawn(&mut self) -> Entity {
        self.world.spawn()
    }

    /// Give `entity` a component (or replace it).
    pub fn set<T: Component>(&mut self, entity: Entity, value: T) {
        self.world.insert(entity, value);
    }

    /// `entity`'s component, to change in place.
    pub fn get_mut<T: Component>(&mut self, entity: Entity) -> &mut T {
        self.world.get_mut::<T>(entity).expect("the example set it")
    }

    pub fn despawn(&mut self, entity: Entity) {
        self.world.despawn(entity);
    }

    /// Time, camera, clear colour, sky.
    pub fn globals(&mut self) -> &mut RenderSceneGlobals {
        self.get_mut(self.scene)
    }

    /// Material parameters.
    pub fn materials(&mut self) -> &mut MaterialValues {
        self.get_mut(self.scene)
    }
}

impl Setup<'_> {
    /// Load `examples/shaders/<file>` as a static mesh shader. In the window
    /// it is recompiled whenever the file is saved; a broken edit logs the
    /// error and keeps the previous version running.
    pub fn mesh_shader(&mut self, file: &str, blend: BlendMode) -> MeshShaderId {
        let source = ShaderWatcher::read(file);
        let id = self
            .renderer
            .create_mesh_shader(&ShaderDesc::new(file, &source).blend(blend))
            .unwrap_or_else(|err| panic!("initial shader must compile: {err}"));
        self.shaders.watch(file, ShaderKind::Mesh { id, blend });
        id
    }

    /// Load `examples/shaders/<file>` as a skinned mesh shader, with the
    /// same hot reload behaviour as [`mesh_shader`](Self::mesh_shader).
    pub fn skinned_shader(&mut self, file: &str, blend: BlendMode) -> SkinnedShaderId {
        let source = ShaderWatcher::read(file);
        let id = self
            .renderer
            .create_skinned_shader(&ShaderDesc::new(file, &source).blend(blend))
            .unwrap_or_else(|err| panic!("initial shader must compile: {err}"));
        self.shaders.watch(file, ShaderKind::Skinned { id, blend });
        id
    }

    /// Load `examples/shaders/<file>` as a sprite shader, with the same hot
    /// reload behaviour as [`mesh_shader`](Self::mesh_shader).
    pub fn sprite_shader(&mut self, file: &str, blend: BlendMode) -> SpriteShaderId {
        let source = ShaderWatcher::read(file);
        let id = self
            .renderer
            .create_sprite_shader(&ShaderDesc::new(file, &source).blend(blend))
            .unwrap_or_else(|err| panic!("initial shader must compile: {err}"));
        self.shaders.watch(file, ShaderKind::Sprite { id, blend });
        id
    }

    /// Load `examples/shaders/<file>` as a text shader, with the same hot
    /// reload behaviour as [`mesh_shader`](Self::mesh_shader).
    pub fn text_shader(&mut self, file: &str, blend: BlendMode) -> TextShaderId {
        let source = ShaderWatcher::read(file);
        let id = self
            .renderer
            .create_text_shader(&ShaderDesc::new(file, &source).blend(blend))
            .unwrap_or_else(|err| panic!("initial shader must compile: {err}"));
        self.shaders.watch(file, ShaderKind::Text { id, blend });
        id
    }

    /// Load `examples/shaders/<file>` as a sky shader, with the same hot
    /// reload behaviour as [`mesh_shader`](Self::mesh_shader).
    pub fn sky_shader(&mut self, file: &str) -> SkyShaderId {
        let source = ShaderWatcher::read(file);
        let id = self
            .renderer
            .create_sky_shader(&SkyShaderDesc::new(file, &source))
            .unwrap_or_else(|err| panic!("initial shader must compile: {err}"));
        self.shaders.watch(file, ShaderKind::Sky { id });
        id
    }
}

// ---- one sim step per frame (shared by window and golden test) ------------

/// Frames per second the golden-image test simulates at.
pub const GOLDEN_FPS: f64 = 60.0;

/// An example, its scene (the sim ECS) and the render ECS that mirrors it
/// through deltas (as the render workstream does, but driven by hand).
struct Simulation<E> {
    example: E,
    sim: Ecs,
    /// The sim's entity with `RenderSceneGlobals` and `MaterialValues`.
    scene: Entity,
    delta: RenderDelta,
    render: Ecs,
    queries: SceneQueries,
}

impl<E: Example> Simulation<E> {
    /// The example, set up by `init`.
    fn new(renderer: &mut WgpuRenderer, shaders: &mut ShaderWatcher) -> Self {
        let sim = Ecs::new();
        let (example, scene) = {
            let mut world = sim.world_mut();
            let scene = world.spawn();
            world.insert(scene, RenderSceneGlobals::default());
            world.insert(scene, MaterialValues::default());
            let setup = &mut Setup { renderer, sim: Sim { world: &mut world, scene }, shaders };
            (E::init(setup), scene)
        };
        Self { example, sim, scene, delta: RenderDelta::default(), render: Ecs::new(), queries: SceneQueries::default() }
    }

    /// Step to `time` (seconds): the example changes its scene, and what
    /// changed goes to the render ECS (a sim's database store and the render
    /// workstream's database load do this in an engine). The first delta holds
    /// the whole scene. The delta is reused, so it doesn't allocate.
    fn step(&mut self, time: f64) {
        let mut world = self.sim.world_mut();
        let mut sim = Sim { world: &mut world, scene: self.scene };
        self.example.simulate(time, &mut sim);
        sim.globals().time = time;
        world.collect(&mut self.delta);
        self.render.world_mut().apply_delta(&mut self.delta);
    }

    /// Draw the scene as the deltas so far left it.
    fn render(&mut self, renderer: &mut WgpuRenderer, target: RenderTarget<'_>) {
        self.queries.refresh(&self.render);
        renderer.render(target, &self.queries.scene());
    }
}

// ---- shader hot reload ------------------------------------------------------------

#[derive(Default)]
struct ShaderWatcher {
    shaders: Vec<WatchedShader>,
    last_check: Option<Instant>,
}

struct WatchedShader {
    kind: ShaderKind,
    path: PathBuf,
    modified: Option<SystemTime>,
}

/// Which renderer entry point recompiles this shader.
enum ShaderKind {
    Mesh { id: MeshShaderId, blend: BlendMode },
    Skinned { id: SkinnedShaderId, blend: BlendMode },
    Sky { id: SkyShaderId },
    Text { id: TextShaderId, blend: BlendMode },
    Sprite { id: SpriteShaderId, blend: BlendMode },
}

impl ShaderKind {
    /// Written against the `Renderer` trait: it works with any implementation.
    fn update(&self, renderer: &mut impl Renderer, label: &str, source: &str) -> Result<(), RenderError> {
        match *self {
            Self::Mesh { id, blend } => renderer.update_mesh_shader(id, &ShaderDesc::new(label, source).blend(blend)),
            Self::Skinned { id, blend } => {
                renderer.update_skinned_shader(id, &ShaderDesc::new(label, source).blend(blend))
            }
            Self::Sky { id } => renderer.update_sky_shader(id, &SkyShaderDesc::new(label, source)),
            Self::Text { id, blend } => renderer.update_text_shader(id, &ShaderDesc::new(label, source).blend(blend)),
            Self::Sprite { id, blend } => {
                renderer.update_sprite_shader(id, &ShaderDesc::new(label, source).blend(blend))
            }
        }
    }
}

impl ShaderWatcher {
    fn path(file: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/shaders").join(file)
    }

    /// Read `examples/shaders/<file>`, panicking if it's missing (setup only).
    fn read(file: &str) -> String {
        let path = Self::path(file);
        std::fs::read_to_string(&path).unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()))
    }

    fn watch(&mut self, file: &str, kind: ShaderKind) {
        let path = Self::path(file);
        self.shaders.push(WatchedShader { kind, modified: modified_time(&path), path });
    }

    /// Check (at most 4 times a second) for edited shader files.
    fn reload_changed(&mut self, renderer: &mut impl Renderer) {
        if self.last_check.is_some_and(|t| t.elapsed() < Duration::from_millis(250)) {
            return;
        }
        self.last_check = Some(Instant::now());

        for shader in &mut self.shaders {
            let modified = modified_time(&shader.path);
            if modified == shader.modified {
                continue;
            }
            shader.modified = modified;

            let label = shader.path.file_name().unwrap().to_string_lossy();
            let source = match std::fs::read_to_string(&shader.path) {
                Ok(source) => source,
                Err(err) => {
                    log::error!("{label}: {err}");
                    continue;
                }
            };
            match shader.kind.update(renderer, &label, &source) {
                Ok(()) => log::info!("reloaded {label}"),
                Err(err) => log::error!("{err}\n(keeping the previous shader)"),
            }
        }
    }
}

fn modified_time(path: &PathBuf) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

// ---- small helpers for scenes ---------------------------------------------------

/// RGBA pixels of a procedural checkerboard (image loading will live in enso-io).
pub fn checkerboard(size: u32, cells: u32) -> Vec<u8> {
    let cell = size / cells;
    (0..size * size)
        .flat_map(|i| {
            let (x, y) = (i % size, i / size);
            let v = if (x / cell + y / cell).is_multiple_of(2) { 255 } else { 60 };
            [v, v, v, 255]
        })
        .collect()
}

/// Fully saturated colour from a hue in 0..1 (wraps).
pub fn hue(h: f32) -> Vec4 {
    let h = h.rem_euclid(1.0) * 6.0;
    let channel = |offset: f32| (((h + offset) % 6.0 - 3.0).abs() - 1.0).clamp(0.0, 1.0);
    Vec4::new(channel(0.0), channel(4.0), channel(2.0), 1.0)
}

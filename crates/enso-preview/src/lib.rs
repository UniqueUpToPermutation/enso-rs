//! **The material preview** (owner, 2026-12-04): a material drawn by the
//! real renderer on a stand-in scene for its domain, for the VS Code
//! material inspector. The extension runs `enso-material-preview` (this
//! crate's binary) per inspector; it draws offscreen and streams frames
//! (JPEG) as JSON lines on stdout, and takes commands as JSON lines on
//! stdin ([`Command`], [`Event`]).
//!
//! The renderer's blocks run in a render workstream stepped by hand, as
//! enso-visual's examples and enso-examples' golden tests do: the scene is
//! kept here in a sim ECS world, and what changes in it each frame is
//! mailed as a `RenderDelta`. The material is compiled from the project's
//! content folder (with its functions and textures) and mailed again when
//! its file, or any function file, changes: **hot reload**, a new shader
//! too when its structure changed (another domain: another scene).
//!
//! Parameter values set in the inspector's Bindings ([`Command::Set`]) are
//! the preview's only: a material's on the scene's `MaterialValues`, a
//! per-instance one on the drawn things' `InstanceValues`. Nothing is
//! written to the file.

mod assets;
pub mod encode;
pub mod network;
mod stage;
pub mod vscode;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use enso_block::{Engine, MailSender, Workstream, WorkstreamId};
use enso_ecs::{Ecs, Entity, World, WorldTransform};
use enso_visual::{
    Gpu, InstanceValues, MaterialValues, OffscreenTarget, Param, Passes, RenderDelta, RenderSceneGlobals, Target,
    Transform,
    enso_asset::{Material, Resource, ShaderKind},
    glam::{Vec2, Vec3, Vec4},
    runtime::FRAME_DELTA,
    wgpu,
};
use serde::{Deserialize, Serialize};

use assets::Assets;
pub use stage::Orbit;
use stage::{Props, Stage};

/// The preview's own content: its backdrop and floor materials, its font.
pub fn own_content() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("content")
}

/// What the inspector asks (stdin, one JSON object per line).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    /// The last frame was shown: send the next.
    Frame,
    /// Preview parameter `name` with `value` (1 to 4 numbers).
    Set { name: String, value: Vec<f32> },
    /// Back to the file's value: parameter `name`, or every one.
    Reset {
        #[serde(default)]
        name: Option<String>,
    },
    /// Turn the camera (radians: around the vertical, up).
    Orbit { yaw: f32, pitch: f32 },
    /// The camera back where it started.
    Home,
    /// Stop (the network workstream says it when stdin closes).
    Quit,
    #[serde(other)]
    Unknown,
}

/// What the preview says (stdout, one JSON object per line).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// The material was (re)loaded: drawn as `domain`.
    Loaded { domain: String },
    /// A frame: `jpeg`, base64.
    Frame { width: u32, height: u32, jpeg: String },
    /// Something went wrong; the last good version keeps being drawn.
    Error { message: String },
}

/// Rendered pixels: RGBA8, sRGB, rows top-down.
#[derive(Debug, Clone)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl Image {
    /// As a JPEG (no alpha).
    pub fn jpeg(&self, quality: u8) -> Result<Vec<u8>, String> {
        let rgb: Vec<u8> = self.pixels.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, quality)
            .encode(&rgb, self.width, self.height, image::ExtendedColorType::Rgb8)
            .map_err(|err| err.to_string())?;
        Ok(bytes)
    }
}

/// The preview of one material.
pub struct Preview {
    content: PathBuf,
    path: String,
    /// Its workstream in the engine it was given.
    render: WorkstreamId,
    frames: MailSender<RenderDelta>,
    assets: Assets,
    gpu: Gpu,
    offscreen: Arc<OffscreenTarget>,
    size: (u32, u32),
    sim: Ecs,
    /// The entity with what belongs to the whole scene.
    scene: Entity,
    props: Props,
    material: Resource<Material>,
    /// The material as last compiled (holds its shader and textures; the
    /// resource keeps the first).
    current: Material,
    stage: Stage,
    orbit: Orbit,
    /// Values set in the inspector, by parameter name.
    values: BTreeMap<String, Vec<f32>>,
    /// The files whose change reloads the material, as last seen.
    watched: Vec<(PathBuf, Option<SystemTime>)>,
}

impl Preview {
    /// Preview the material `path` of the content folder `content`,
    /// drawing `width` × `height`, with a render workstream added to
    /// `engine` (which [`Self::render`] steps; the engine's others are
    /// its owner's).
    pub fn new(engine: &mut Engine, content: &Path, path: &str, (width, height): (u32, u32)) -> Result<Self, String> {
        let gpu = Gpu::new_blocking(Gpu::create_instance(), None).map_err(|err| format!("no GPU adapter: {err}"))?;
        let offscreen = Arc::new(OffscreenTarget::new(&gpu, width, height, wgpu::TextureFormat::Rgba8UnormSrgb));
        let root =
            enso_visual::runtime::root(&Ecs::new(), Target::offscreen(gpu.clone(), offscreen.clone()), Passes::ALL);
        let render = engine.add("render", Workstream::build(root).map_err(|err| err.to_string())?);
        engine.set_icon(render, "device-camera").map_err(|err| err.to_string())?;
        let frames = engine.sender_tag(FRAME_DELTA).map_err(|err| err.to_string())?;
        let assets = Assets::new(engine, render, content, &own_content())?;
        let props = Props::new(&assets, &own_content())?;
        let current = assets.compile(content, path)?;
        let kind = kind_of(&current)?;
        let material = assets.insert_material("material", current.clone());

        let sim = Ecs::new();
        let (scene, stage) = {
            let mut world = sim.world_mut();
            let scene = world.spawn();
            world.insert(scene, RenderSceneGlobals::default());
            world.insert(scene, MaterialValues::default());
            let stage = Stage::new(kind, &material, &props, &assets, &mut world, scene)?;
            (scene, stage)
        };
        let mut preview = Self {
            content: content.to_owned(),
            path: path.to_owned(),
            render,
            frames,
            assets,
            gpu,
            offscreen,
            size: (width, height),
            sim,
            scene,
            props,
            material,
            current,
            stage,
            orbit: Orbit::home(kind),
            values: BTreeMap::new(),
            watched: Vec::new(),
        };
        preview.watched = preview.watch();
        Ok(preview)
    }

    /// The domain it's drawn as.
    pub fn domain(&self) -> ShaderKind {
        self.stage.kind
    }

    pub fn orbit(&self) -> Orbit {
        self.orbit
    }

    /// Do what the inspector asked (not [`Command::Frame`]: the caller's).
    pub fn command(&mut self, command: Command) {
        match command {
            Command::Set { name, value } if (1..=4).contains(&value.len()) => {
                self.values.insert(name, value);
            }
            Command::Reset { name: Some(name) } => {
                self.values.remove(&name);
            }
            Command::Reset { name: None } => self.values.clear(),
            Command::Orbit { yaw, pitch } => self.orbit.turn(yaw, pitch),
            Command::Home => self.orbit = Orbit::home(self.stage.kind),
            Command::Set { .. } | Command::Frame | Command::Quit | Command::Unknown => {}
        }
    }

    /// If the material's file or a function file changed since last
    /// asked: compiled again and mailed (a scene of another domain if it
    /// changed domain). `None`: nothing changed.
    pub fn reload_if_changed(&mut self) -> Option<Result<(), String>> {
        let now = self.watch();
        if now == self.watched {
            return None;
        }
        self.watched = now;
        Some(self.reload())
    }

    /// The material compiled again, and drawn (a broken one isn't: the
    /// last good one stays).
    pub fn reload(&mut self) -> Result<(), String> {
        let material = self.assets.compile(&self.content, &self.path)?;
        let kind = kind_of(&material)?;
        self.assets.replace_material(&self.material, &material);
        self.current = material;
        if kind != self.stage.kind {
            let mut world = self.sim.world_mut();
            let stage = Stage::new(kind, &self.material, &self.props, &self.assets, &mut world, self.scene)?;
            std::mem::replace(&mut self.stage, stage).remove(&mut world);
            self.orbit = Orbit::home(kind);
        }
        Ok(())
    }

    /// Draw the scene at `time` (seconds) and read it back: one step of
    /// its render workstream in `engine` (the one it was made with).
    pub fn render(&mut self, engine: &mut Engine, time: f64) -> Result<Image, String> {
        {
            let mut world = self.sim.world_mut();
            let (material_values, instance_values) = self.values();
            if world.get::<MaterialValues>(self.scene) != Some(&material_values) {
                world.insert(self.scene, material_values);
            }
            self.stage.update(&mut world, self.scene, time, self.orbit, &instance_values);
            world.get_mut::<RenderSceneGlobals>(self.scene).expect("made with it").time = time;
            world_transforms(&mut world);
            let mut delta = RenderDelta::default();
            world.collect(&mut delta);
            self.frames.send(delta);
        }
        self.assets.release_dropped();
        engine.workstream_mut(self.render).ok_or("the render workstream was taken out of the engine")?.step();
        engine.collect_garbage();
        let pixels = self.offscreen.read_pixels(&self.gpu).map_err(|err| format!("reading the frame back: {err}"))?;
        let (width, height) = self.size;
        Ok(Image { width, height, pixels })
    }

    /// The values set in the inspector, as the renderer takes them: the
    /// material's (`MaterialValues`), and the per-instance ones for what
    /// draws it (a parameter whose field is `i..`).
    fn values(&self) -> (MaterialValues, InstanceValues) {
        let mut material = MaterialValues::new();
        let mut instance = InstanceValues::new();
        for (name, value) in &self.values {
            let per_instance = self.current.parameters.iter().any(|(p, field)| p == name && field.starts_with('i'))
                || self.current.instance_defaults.iter().any(|(p, _)| p == name);
            match (value.as_slice(), per_instance) {
                (&[x], false) => material.set(&self.material, Param::<f32>::new(name), x),
                (&[x, y], false) => material.set(&self.material, Param::<Vec2>::new(name), Vec2::new(x, y)),
                (&[x, y, z], false) => material.set(&self.material, Param::<Vec3>::new(name), Vec3::new(x, y, z)),
                (&[x, y, z, w], false) => material.set(&self.material, Param::<Vec4>::new(name), Vec4::new(x, y, z, w)),
                (&[x], true) => instance.set(Param::<f32>::new(name), x),
                (&[x, y], true) => instance.set(Param::<Vec2>::new(name), Vec2::new(x, y)),
                (&[x, y, z], true) => instance.set(Param::<Vec3>::new(name), Vec3::new(x, y, z)),
                (&[x, y, z, w], true) => instance.set(Param::<Vec4>::new(name), Vec4::new(x, y, z, w)),
                _ => {}
            }
        }
        (material, instance)
    }

    /// The files whose change reloads it, and when each last changed: the
    /// material's, and every function file of the content folder (which it
    /// calls is the compiler's to know; they're few and small).
    fn watch(&self) -> Vec<(PathBuf, Option<SystemTime>)> {
        let mut files = vec![self.content.join(&self.path)];
        function_files(&self.content, &mut files);
        files.sort();
        files.into_iter().map(|file| (file.clone(), modified(&file))).collect()
    }
}

/// Which pass draws `material`: its shader's kind.
fn kind_of(material: &Material) -> Result<ShaderKind, String> {
    material.shader.get().map(|s| s.kind).ok_or_else(|| "its shader didn't load".to_owned())
}

fn function_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            function_files(&path, out);
        } else if path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(".function.toml")) {
            out.push(path);
        }
    }
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// What a sim's `PropagateTransforms` does, for a scene without a
/// hierarchy: each `Transform` as a `WorldTransform`, written only when it
/// changed, so deltas carry only what moved.
fn world_transforms(world: &mut World) {
    let Some(transforms) = world.storage::<Transform>() else { return };
    let moved: Vec<_> = transforms
        .iter()
        .map(|(e, t)| (e, t.to_matrix()))
        .filter(|&(e, m)| world.get::<WorldTransform>(e).map(|w| w.matrix()) != Some(m))
        .collect();
    for (entity, matrix) in moved {
        world.insert(entity, WorldTransform(matrix));
    }
}

/// The name of a domain, as material files write it.
pub fn domain_name(kind: ShaderKind) -> String {
    format!("{kind:?}").to_lowercase()
}

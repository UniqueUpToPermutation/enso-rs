//! **The material preview** (owner, 2026-12-04): a material drawn by the
//! real renderer on a stand-in scene for its domain, for the VS Code
//! material inspector. The extension runs `enso-material-preview` (this
//! crate's binary) per inspector; it draws offscreen and streams frames
//! (JPEG) as JSON lines on stdout, and takes commands as JSON lines on
//! stdin ([`Command`], [`Event`]).
//!
//! Everything runs as blocks ([`blocks`], [`app`]): the scene is kept in a
//! sim ECS world by the `preview` workstream's [`PreviewMaterial`]
//! block, and what changes in it each frame is mailed as a `RenderDelta`
//! to a `render` workstream of its own, drawing offscreen
//! ([`viewport`]). The material is compiled from the project's
//! content folder (with its functions and textures) and mailed again when
//! its file, or any function file, changes: **hot reload**, a new shader
//! too when its structure changed (another domain: another scene).
//!
//! Parameter values set in the inspector's Bindings ([`Command::Set`]) are
//! the preview's only: a material's on the scene's `MaterialValues`, a
//! per-instance one on the drawn things' `InstanceValues`. Nothing is
//! written to the file.

pub mod app;
mod assets;
pub mod blocks;
pub mod encode;
pub mod network;
mod stage;
pub mod viewport;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::SystemTime,
};

use enso_ecs::{Ecs, Entity, World, WorldTransform};
use enso_visual::{
    InstanceValues, MaterialValues, Param, RenderDelta, RenderSceneGlobals, Transform,
    enso_asset::{Material, Resource, ShaderKind},
    glam::{Vec2, Vec3, Vec4},
};
use serde::{Deserialize, Serialize};

use assets::Assets;
pub use assets::{AssetMail, Mail, Post, mail};
pub use blocks::{AwaitPreview, PreviewMaterial};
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

/// The preview of one material: its stand-in scene, in a world of its
/// own, and what the inspector set. Each [`frame`](Self::frame) is what
/// changed in it, for the renderer. Owned by [`PreviewMaterial`].
pub struct Preview {
    content: PathBuf,
    path: String,
    assets: Assets,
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
    /// Preview the material `path` of the content folder `content`, its
    /// assets mailed to the renderer through `mail`.
    pub fn new(mail: AssetMail, content: &Path, path: &str) -> Result<Self, String> {
        let assets = Assets::new(mail, content, &own_content());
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
            assets,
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
        preview.watched = watch(content, path);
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
        let now = watch(&self.content, &self.path);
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

    /// The scene at `time` (seconds): what changed in it since the last
    /// frame, into `delta` (for the renderer), and what was dropped
    /// released.
    pub fn frame(&mut self, time: f64, delta: &mut RenderDelta) {
        {
            let mut world = self.sim.world_mut();
            let (material_values, instance_values) = self.values();
            if world.get::<MaterialValues>(self.scene) != Some(&material_values) {
                world.insert(self.scene, material_values);
            }
            self.stage.update(&mut world, self.scene, time, self.orbit, &instance_values);
            world.get_mut::<RenderSceneGlobals>(self.scene).expect("made with it").time = time;
            world_transforms(&mut world);
            world.collect(delta);
        }
        self.assets.release_dropped();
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

}

/// The files whose change reloads the material `path` of `content`, and
/// when each last changed: the material's, and every function file of the
/// content folder (which it calls is the compiler's to know; they're few
/// and small).
pub fn watch(content: &Path, path: &str) -> Vec<(PathBuf, Option<SystemTime>)> {
    let mut files = vec![content.join(path)];
    function_files(content, &mut files);
    files.sort();
    files.into_iter().map(|file| (file.clone(), modified(&file))).collect()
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

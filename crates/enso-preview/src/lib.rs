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
//! A **texture graph** (`.texture.toml`) is baked (as content would) and
//! shown on a card facing the camera; the values set in Bindings bake it
//! again, at once.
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
    enso_asset::{Material, Resource, ShaderKind, graph::{Domain, TextureSettings}},
    sprite::SpriteDraw,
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

/// What's previewed: a material, drawn as it is, or a texture graph, baked
/// and drawn on a card.
enum Subject {
    Material,
    Texture {
        /// The card's material, without the texture.
        card: Material,
        /// How many times it was baked (each bake is a texture of its own).
        bakes: u32,
        /// As last baked.
        settings: TextureSettings,
        /// Values were set since: bake again.
        rebake: bool,
    },
}

impl Subject {
    /// A texture graph for a `.texture.toml`, its card compiled.
    fn of(path: &str, assets: &Assets) -> Result<Self, String> {
        if !path.to_ascii_lowercase().ends_with(".texture.toml") {
            return Ok(Self::Material);
        }
        let card = assets
            .compile(&own_content(), "materials/texture_card.material.toml")
            .map_err(|err| format!("the preview's texture card: {err}"))?;
        Ok(Self::Texture { card, bakes: 0, settings: TextureSettings::default(), rebake: false })
    }
}

/// The preview of one material: its stand-in scene, in a world of its
/// own, and what the inspector set. Each [`frame`](Self::frame) is what
/// changed in it, for the renderer. Owned by [`PreviewMaterial`].
pub struct Preview {
    content: PathBuf,
    path: String,
    subject: Subject,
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
        let mut subject = Subject::of(path, &assets)?;
        let (current, kind) = drawn(&assets, content, path, &mut subject, &BTreeMap::new())?;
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
            subject,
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

    /// What it is: the domain it's drawn as, or a texture.
    pub fn domain(&self) -> Domain {
        self.stage.domain
    }

    pub fn orbit(&self) -> Orbit {
        self.orbit
    }

    /// Do what the inspector asked (not [`Command::Frame`]: the caller's).
    pub fn command(&mut self, command: Command) {
        if let (Command::Set { .. } | Command::Reset { .. }, Subject::Texture { rebake, .. }) = (&command, &mut self.subject) {
            *rebake = true;
        }
        match command {
            Command::Set { name, value } if (1..=4).contains(&value.len()) => {
                self.values.insert(name, value);
            }
            Command::Reset { name: Some(name) } => {
                self.values.remove(&name);
            }
            Command::Reset { name: None } => self.values.clear(),
            Command::Orbit { yaw, pitch } => self.orbit.turn(yaw, pitch),
            Command::Home => self.orbit = Orbit::home(self.stage.domain),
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

    /// A texture graph whose values were set since it was baked: baked
    /// again (`None`: nothing to do).
    pub fn bake_if_asked(&mut self) -> Option<Result<(), String>> {
        match &mut self.subject {
            Subject::Texture { rebake: rebake @ true, .. } => {
                *rebake = false;
                Some(self.reload())
            }
            _ => None,
        }
    }

    /// The material compiled again (a texture graph baked again), and
    /// drawn (a broken one isn't: the last good one stays).
    pub fn reload(&mut self) -> Result<(), String> {
        let (material, kind) = drawn(&self.assets, &self.content, &self.path, &mut self.subject, &self.values)?;
        self.assets.replace_material(&self.material, &material);
        self.current = material;
        if kind != self.stage.domain {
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
            if let Subject::Texture { settings, .. } = &self.subject {
                let size = stage::card_size(settings.width, settings.height);
                for &card in &self.stage.drawn {
                    if let Some(draw) = world.get::<SpriteDraw>(card).filter(|d| d.size != size).cloned() {
                        world.insert(card, SpriteDraw { size, ..draw });
                    }
                }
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
        if let Subject::Texture { settings, .. } = &self.subject {
            // The values went into the bake; the card shows data as it is.
            material.set(&self.material, Param::<f32>::new("raw"), if settings.srgb { 0.0 } else { 1.0 });
            return (material, instance);
        }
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

/// What's drawn for `path` and as what: the material compiled, or the
/// texture graph baked (with `values`) and put on its card.
fn drawn(
    assets: &Assets,
    content: &Path,
    path: &str,
    subject: &mut Subject,
    values: &BTreeMap<String, Vec<f32>>,
) -> Result<(Material, Domain), String> {
    match subject {
        Subject::Material => {
            let material = assets.compile(content, path)?;
            let kind = kind_of(&material)?;
            Ok((material, kind.into()))
        }
        Subject::Texture { card, bakes, settings, .. } => {
            *bakes += 1;
            let (texture, baked) = assets.bake(content, path, values, &format!("texture-{bakes}"))?;
            *settings = baked;
            Ok((card.clone().with_texture_named("image", texture), Domain::Texture))
        }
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

/// The name of a domain, as graph files write it.
pub fn domain_name(domain: Domain) -> String {
    domain.name().to_owned()
}

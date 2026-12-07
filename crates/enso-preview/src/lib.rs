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
    TextString,
    enso_asset::{Font, Material, Resource, ShaderKind, graph::{BakedNode, Domain}},
    sprite::SpriteDraw,
    text::{TextAlign, TextDraw},
    glam::{Vec2, Vec3, Vec4},
};
use serde::{Deserialize, Serialize};

use assets::{Assets, NamedTexture};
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
    /// What to show: node `node`'s value (a material drawn with it as its
    /// colour; a texture graph's node's textures, a card each), or a
    /// texture graph's output `output` alone; neither: the material, or
    /// every output.
    Show {
        #[serde(default)]
        output: Option<String>,
        #[serde(default)]
        node: Option<String>,
    },
    /// Stop (the network workstream says it when stdin closes).
    Quit,
    #[serde(other)]
    Unknown,
}

/// What the preview says (stdout, one JSON object per line).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// The material was (re)loaded: drawn as `domain`; a texture graph's
    /// `outputs` (their names, as `[output]` orders them).
    Loaded {
        domain: String,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        outputs: Vec<String>,
    },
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
/// and drawn on cards, one per output.
enum Subject {
    Material,
    // Boxed: a material's subject is nothing (clippy: variants' sizes).
    Texture(Box<Cards>),
}

impl Subject {
    /// A texture graph for a `.texture.toml`, its card compiled.
    fn of(path: &str, assets: &Assets) -> Result<Self, String> {
        if !path.to_ascii_lowercase().ends_with(".texture.toml") {
            return Ok(Self::Material);
        }
        let compile = |file: &str| {
            assets.compile(&own_content(), &format!("materials/{file}")).map_err(|err| format!("the preview's {file}: {err}"))
        };
        Ok(Self::Texture(Box::new(Cards {
            card: compile("texture_card.material.toml")?,
            label: assets.insert_material("label", compile("label.material.toml")?),
            font: assets.font("NotoSans-Regular.ttf"),
            bakes: 0,
            shows: 0,
            output: None,
            node: None,
            baked: Vec::new(),
            nodes: Vec::new(),
            changed: false,
            shown: Vec::new(),
        })))
    }
}

/// A texture graph's outputs, each on a card of its own (its name under
/// it when there are several), in a grid facing the camera; or one output;
/// or one node's textures (`Command::Show`).
struct Cards {
    /// The card's material, without the texture.
    card: Material,
    /// The names' material, and font.
    label: Resource<Material>,
    font: Resource<Font>,
    /// How many times it was baked (each bake is textures of its own), and
    /// shown (a node's textures are made when it's shown).
    bakes: u32,
    shows: u32,
    /// The one output shown (`Command::Show`), if it's one of them;
    /// `None`: every one.
    output: Option<String>,
    /// The node whose textures are shown instead (`Command::Show`).
    node: Option<String>,
    /// As last baked: each output's name, texture, settings; what every
    /// node made.
    baked: Vec<NamedTexture>,
    nodes: Vec<BakedNode>,
    /// Baked since the cards were last put in the world.
    changed: bool,
    shown: Vec<Card>,
}

/// One output's card in the world.
struct Card {
    material: Resource<Material>,
    srgb: bool,
    card: Entity,
    label: Entity,
}

impl Cards {
    /// The cards in `world` as last baked and asked for: made, changed or
    /// taken away. A node that made no texture is said (`Err`), and every
    /// output shown.
    fn show(&mut self, assets: &Assets, world: &mut World) -> Result<(), String> {
        if !std::mem::take(&mut self.changed) {
            return Ok(());
        }
        let mut said = Ok(());
        let node = self.node.as_deref().and_then(|id| {
            let found = self.nodes.iter().find(|n| n.id == id);
            if found.is_none() {
                said = Err(format!(
                    "`{id}` made no texture of its own (a number, a parameter or a swizzle, or no output reads it)"
                ));
            }
            found
        });
        let chosen: Vec<NamedTexture> = match node {
            Some(node) => {
                self.shows += 1;
                let one = node.outputs.len() == 1;
                node.outputs
                    .iter()
                    .map(|(out, field)| {
                        let (texture, settings) =
                            assets.node_texture(&format!("node-{}-{}-{}-{out}", self.bakes, self.shows, node.id), field);
                        (if one { node.id.clone() } else { format!("{}.{out}", node.id) }, texture, settings)
                    })
                    .collect()
            }
            None => {
                let only = self.output.as_deref().filter(|name| self.baked.iter().any(|(n, _, _)| n == name));
                self.baked.iter().filter(|(n, _, _)| only.is_none_or(|name| n == name)).cloned().collect()
            }
        };
        while self.shown.len() > chosen.len() {
            let gone = self.shown.pop().expect("more shown than baked");
            world.despawn(gone.card);
            world.despawn(gone.label);
        }
        let n = chosen.len();
        let cols = (n as f32).sqrt().ceil().max(1.0) as usize;
        let rows = n.div_ceil(cols).max(1);
        // Every card in a square cell; the grid as big as one card alone.
        let cell = stage::CARDS / cols.max(rows) as f32;
        for (k, (name, texture, settings)) in chosen.iter().enumerate() {
            let material = self.card.clone().with_texture_named("image", texture.clone());
            let (col, row) = ((k % cols) as f32, (k / cols) as f32);
            let centre = Vec3::new(
                (col - (cols - 1) as f32 / 2.0) * cell,
                0.75 + ((rows - 1) as f32 / 2.0 - row) * cell,
                0.0,
            );
            // Room for the name under it when there are several.
            let (scale, lift) = if n > 1 { (0.8, 0.07) } else { (1.0, 0.0) };
            let size = stage::card_size(settings.width, settings.height) * cell / stage::CARDS * scale;
            if k == self.shown.len() {
                let material = assets.insert_material(&format!("card-{}-{k}", self.bakes), material);
                let card = world.spawn();
                world.insert(card, stage::sprite(&material, 1.0, Vec4::ONE));
                let label = world.spawn();
                let draw = TextDraw::new(self.font.clone(), self.label.clone())
                    .with_color(Vec4::new(0.85, 0.87, 0.9, 1.0))
                    .with_align(TextAlign::Center);
                world.insert(label, draw);
                self.shown.push(Card { material, srgb: settings.srgb, card, label });
            } else {
                assets.replace_material(&self.shown[k].material, &material);
            }
            let shown = &mut self.shown[k];
            shown.srgb = settings.srgb;
            world.insert(shown.card, Transform::from_translation(centre + Vec3::Y * lift * cell));
            if let Some(draw) = world.get::<SpriteDraw>(shown.card).cloned() {
                world.insert(shown.card, SpriteDraw { size, ..draw });
            }
            world.insert(shown.label, Transform::from_translation(centre - Vec3::Y * 0.47 * cell));
            world.insert(shown.label, TextString::new(if n > 1 { name.as_str() } else { "" }));
            if let Some(draw) = world.get::<TextDraw>(shown.label).cloned() {
                world.insert(shown.label, draw.with_size(0.1 * cell));
            }
        }
        said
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
    /// A material's node drawn as its colour (`Command::Show`), if one is.
    viewing: Option<String>,
    /// Asked to draw it again (values baked in, a node to view): done by
    /// [`bake_if_asked`](Self::bake_if_asked).
    again: bool,
    /// What went wrong showing it, not yet said ([`take_notes`](Self::take_notes)).
    notes: Vec<String>,
}

impl Preview {
    /// Preview the material `path` of the content folder `content`, its
    /// assets mailed to the renderer through `mail`.
    pub fn new(mail: AssetMail, content: &Path, path: &str) -> Result<Self, String> {
        let assets = Assets::new(mail, content, &own_content());
        let props = Props::new(&assets, &own_content())?;
        let mut subject = Subject::of(path, &assets)?;
        let (current, kind) = drawn(&assets, content, path, &mut subject, &BTreeMap::new(), None)?;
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
            viewing: None,
            again: false,
            notes: Vec::new(),
        };
        preview.watched = watch(content, path);
        Ok(preview)
    }

    /// What went wrong showing it since the last call (a node with no
    /// texture of its own), to say.
    pub fn take_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notes)
    }

    /// A texture graph's outputs, as last baked (none for a material).
    pub fn outputs(&self) -> Vec<String> {
        match &self.subject {
            Subject::Texture(cards) => cards.baked.iter().map(|(name, _, _)| name.clone()).collect(),
            Subject::Material => Vec::new(),
        }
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
        // A texture graph's values are baked in: bake again.
        if let (Command::Set { .. } | Command::Reset { .. }, Subject::Texture(_)) = (&command, &self.subject) {
            self.again = true;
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
            Command::Show { output, node } => match &mut self.subject {
                // Its textures are made: shown at the next frame.
                Subject::Texture(cards) => {
                    (cards.output, cards.node) = (output, node);
                    cards.changed = true;
                }
                // Compiled again, drawing the node (or not).
                Subject::Material if self.viewing != node => {
                    self.viewing = node;
                    self.again = true;
                }
                Subject::Material => {}
            },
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
        // (A material's node to view, too: compiled again.)
        if !std::mem::take(&mut self.again) {
            return None;
        }
        Some(self.reload())
    }

    /// The material compiled again (a texture graph baked again), and
    /// drawn (a broken one isn't: the last good one stays).
    pub fn reload(&mut self) -> Result<(), String> {
        let (material, kind) =
            drawn(&self.assets, &self.content, &self.path, &mut self.subject, &self.values, self.viewing.as_deref())?;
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
            if let Subject::Texture(cards) = &mut self.subject
                && let Err(message) = cards.show(&self.assets, &mut world)
            {
                self.notes.push(message);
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
        if let Subject::Texture(cards) = &self.subject {
            // The values went into the bake; a card shows data as it is.
            for card in &cards.shown {
                material.set(&card.material, Param::<f32>::new("raw"), if card.srgb { 0.0 } else { 1.0 });
            }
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
/// texture graph baked (with `values`) for its cards (the material: the
/// card, bare; the cards are [`Cards::show`]'s).
fn drawn(
    assets: &Assets,
    content: &Path,
    path: &str,
    subject: &mut Subject,
    values: &BTreeMap<String, Vec<f32>>,
    viewing: Option<&str>,
) -> Result<(Material, Domain), String> {
    match subject {
        Subject::Material => {
            let material = match viewing {
                Some(node) => assets.compile_view(content, path, node)?,
                None => assets.compile(content, path)?,
            };
            let kind = kind_of(&material)?;
            Ok((material, kind.into()))
        }
        Subject::Texture(cards) => {
            cards.bakes += 1;
            (cards.baked, cards.nodes) = assets.bake(content, path, values, &format!("texture-{}", cards.bakes))?;
            cards.changed = true;
            Ok((cards.card.clone(), Domain::Texture))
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

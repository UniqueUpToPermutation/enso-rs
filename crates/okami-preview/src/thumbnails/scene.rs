//! A scene drawn for its thumbnail: its entities with the engine's
//! components only (a game's are skipped: this program doesn't know
//! them), loaded from the **compiled** content as a running game would,
//! in a world of its own, seen through its own camera (or, without one,
//! from a three-quarter view taking everything in).

use std::path::{Path, PathBuf};

use okami_ecs::{Entity, SceneImporter, World, WorldTransform, propagate_transforms};
use okami_visual::{
    Camera, RenderDelta, RenderSceneGlobals,
    okami_asset::{
        ContentPort, Loaded, Registry,
        import::{
            ContentError, FontImporter, Importer, LoadContext, MaterialImporter, MeshImporter, ShaderImporter,
            SkeletonImporter, TextureImporter,
        },
    },
    glam::{Vec3, Vec4},
};

use crate::assets::{AssetMail, Mail, release_dropped};

/// A scene in a world, ready to draw.
pub(crate) struct SceneView {
    world: World,
    globals: Entity,
    registry: Registry,
    mail: AssetMail,
    /// Holds the ports (what the scene names loads through them).
    _load: LoadContext,
}

/// A port for `I` loading from the compiled content `out`, each `Loaded`
/// handed to `mail` (`None`: kept to itself, for kinds the renderer
/// doesn't take).
fn port<I: Importer>(cx: &LoadContext, out: &Path, mail: Option<Mail<Loaded<I::Asset>>>) -> ContentPort<I::Asset> {
    let out: PathBuf = out.to_owned();
    ContentPort::loading_in(
        cx,
        move |path, cx| okami_content::load::<I>(&out, path, cx),
        move |loaded| {
            if let Some(mail) = &mail {
                mail(loaded);
            }
        },
    )
}

impl SceneView {
    /// The scene `path` of the compiled content `out`, its assets in
    /// `registry` and mailed through `mail`, its background `clear`.
    pub fn new(registry: &Registry, mail: &AssetMail, out: &Path, path: &str, clear: Vec4) -> Result<Self, String> {
        let load = LoadContext::new(registry.clone());
        load.set_port(port::<TextureImporter>(&load, out, Some(mail.textures.clone())));
        load.set_port(port::<FontImporter>(&load, out, Some(mail.fonts.clone())));
        load.set_port(port::<ShaderImporter>(&load, out, Some(mail.shaders.clone())));
        load.set_port(port::<MeshImporter>(&load, out, Some(mail.meshes.clone())));
        load.set_port(port::<SkeletonImporter>(&load, out, Some(mail.skeletons.clone())));
        load.set_port(port::<MaterialImporter>(&load, out, Some(mail.materials.clone())));
        // Nested scenes (`Prefab`) load, but aren't drawn: their entities
        // would come through the sim (thumbnails show the file's own).
        load.set_port(port::<SceneImporter>(&load, out, None));

        let compiled = okami_content::compiled_path(out, path, SceneImporter::OUTPUT);
        let bytes = std::fs::read(&compiled).map_err(|err| ContentError::io(&compiled)(err).to_string())?;
        // A game's components (this program doesn't know them) skipped.
        let (_, data, _skipped) =
            load.within(path, || SceneImporter::load_known(&bytes, &load)).map_err(|err| err.to_string())?;

        let mut world = World::new();
        let globals = world.spawn();
        world.insert(globals, RenderSceneGlobals { time: 0.0, clear_color: clear });
        let entities = data.spawn_into(&mut world);
        propagate_transforms(&mut world);
        let cameras = world.storage::<Camera>().map_or(0, |s| s.iter().count());
        if cameras == 0 {
            let camera = world.spawn();
            world.insert(camera, framing(&world, &entities));
        }
        Ok(Self { world, globals, registry: registry.clone(), mail: mail.clone(), _load: load })
    }

    /// Everything it put in the scene taken away, into `delta`.
    pub fn clear(&mut self, delta: &mut RenderDelta) {
        crate::clear_world(&mut self.world, delta);
    }

    /// The scene at `time` (seconds): what changed since the last frame,
    /// into `delta`; what was dropped, released.
    pub fn frame(&mut self, time: f64, delta: &mut RenderDelta) {
        if let Some(globals) = self.world.get_mut::<RenderSceneGlobals>(self.globals) {
            globals.time = time;
        }
        self.world.collect(delta);
        release_dropped(&self.registry, &self.mail);
    }
}

/// A camera from above and in front, with every entity in view.
fn framing(world: &World, entities: &[Entity]) -> Camera {
    let points: Vec<Vec3> = entities
        .iter()
        .filter_map(|&e| world.get::<WorldTransform>(e))
        .map(|w| w.matrix().w_axis.truncate())
        .collect();
    let (centre, radius) = if points.is_empty() {
        (Vec3::ZERO, 1.0)
    } else {
        let centre = points.iter().sum::<Vec3>() / points.len() as f32;
        (centre, points.iter().map(|p| p.distance(centre)).fold(0.0, f32::max) + 1.0)
    };
    let camera = Camera::default();
    let distance = radius / (camera.fov_y * 0.5).tan();
    Camera {
        eye: centre + Vec3::new(0.6, 0.45, 1.0).normalize() * distance,
        target: centre,
        far: (distance + radius) * 4.0,
        ..camera
    }
}


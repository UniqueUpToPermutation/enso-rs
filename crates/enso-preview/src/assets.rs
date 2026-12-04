//! What content would do in an engine, for the preview: assets compiled
//! from files (the previewed material from the project's content folder,
//! the preview's own materials and font from this crate's `content/`) or
//! made in code (the preview's meshes, its skeleton), each `Loaded` mailed
//! straight to the render workstream's `GpuUploader`, each `Release` once
//! dropped. As enso-visual's example harness does.

use std::{path::Path, sync::Arc};

use enso_block::{Engine, MailSender, WorkstreamId};
use enso_visual::{
    enso_asset::{
        Asset, ContentPort, Contents, Font, Loaded, Material, Mesh, Registry, Release, Resource, Shader, Skeleton,
        Texture,
        import::{FontImporter, LoadContext, MaterialImporter, ShaderImporter, TextureImporter, load_file},
        mesh::MeshGeometry,
    },
    runtime::RenderRoot,
};

pub(crate) struct Assets {
    pub registry: Registry,
    /// Loads material graphs: their generated shaders, their textures
    /// (from the project's content folder).
    load: LoadContext,
    fonts: ContentPort<Font>,
    meshes: ContentPort<Mesh>,
    skeletons: ContentPort<Skeleton>,
    materials: ContentPort<Material>,
    /// A material compiled again, mailed under its first key.
    material_mail: MailSender<Loaded<Material>>,
    releases: Releases,
}

struct Releases {
    textures: MailSender<Release<Texture>>,
    fonts: MailSender<Release<Font>>,
    shaders: MailSender<Release<Shader>>,
    meshes: MailSender<Release<Mesh>>,
    skeletons: MailSender<Release<Skeleton>>,
    materials: MailSender<Release<Material>>,
}

/// A port's callback mailing each `Loaded` to `mail`.
fn mailing<T: Asset>(mail: MailSender<Loaded<T>>) -> impl Fn(Loaded<T>) + Send + Sync + 'static {
    move |loaded| mail.send(loaded)
}

impl Assets {
    /// Mailing to the uploader of the render workstream `render` in
    /// `engine`; textures (and source shaders) from `content`, fonts from
    /// `own` (the preview's content).
    pub fn new(engine: &Engine, render: WorkstreamId, content: &Path, own: &Path) -> Result<Self, String> {
        fn error(what: &'static str) -> impl Fn(enso_block::EngineError) -> String {
            move |err| format!("the render workstream's {what}: {err}")
        }
        let root = engine.root::<RenderRoot>(render).map_err(error("root"))?;
        let begin = engine.get(root.begin).map_err(error("begin"))?;
        let uploader = engine.get(begin.uploader).map_err(error("uploader"))?;
        let sender = |what| error(what);
        let registry = Registry::new();
        let load = LoadContext::new(registry.clone());
        let shader_mail = engine.sender(uploader.shaders).map_err(sender("shaders"))?;
        load.set_port(ContentPort::direct_in::<ShaderImporter>(content, &load, mailing(shader_mail)));
        let texture_mail = engine.sender(uploader.textures).map_err(sender("textures"))?;
        load.set_port(ContentPort::direct_in::<TextureImporter>(content, &load, mailing(texture_mail)));
        let fonts = engine.sender(uploader.fonts).map_err(sender("fonts"))?;
        let material_mail = engine.sender(uploader.materials).map_err(sender("materials"))?;
        Ok(Self {
            fonts: ContentPort::direct_in::<FontImporter>(own, &load, mailing(fonts)),
            meshes: ContentPort::made_in_code(mailing(engine.sender(uploader.meshes).map_err(sender("meshes"))?)),
            skeletons: ContentPort::made_in_code(mailing(
                engine.sender(uploader.skeletons).map_err(sender("skeletons"))?,
            )),
            materials: ContentPort::made_in_code(mailing(material_mail.clone())),
            material_mail,
            releases: Releases {
                textures: engine.sender(uploader.texture_releases).map_err(sender("releases"))?,
                fonts: engine.sender(uploader.font_releases).map_err(sender("releases"))?,
                shaders: engine.sender(uploader.shader_releases).map_err(sender("releases"))?,
                meshes: engine.sender(uploader.mesh_releases).map_err(sender("releases"))?,
                skeletons: engine.sender(uploader.skeleton_releases).map_err(sender("releases"))?,
                materials: engine.sender(uploader.material_releases).map_err(sender("releases"))?,
            },
            registry,
            load,
        })
    }

    /// The material graph `root/<path>`, compiled (each call compiles it
    /// again: the file, and the functions it calls, as they are now).
    pub fn compile(&self, root: &Path, path: &str) -> Result<Material, String> {
        load_file::<MaterialImporter>(root, path, &self.load).map(|(m, _)| m).map_err(|e| e.to_string())
    }

    /// `material`, mailed to the renderer as material `name` (`gen:preview/<name>`).
    pub fn insert_material(&self, name: &str, material: Material) -> Resource<Material> {
        material.insert(&self.registry, &self.materials, &format!("gen:preview/{name}"))
    }

    /// `material` mailed again as `resource` (compiled again: its shader
    /// may be another, its slots too; the uploader rebuilds it).
    pub fn replace_material(&self, resource: &Resource<Material>, material: &Material) {
        self.material_mail.send(Loaded {
            key: resource.key(),
            path: resource.path().into(),
            result: Ok(Contents { data: Arc::new(material.data()), front: Arc::new(material.clone()) }),
        });
    }

    pub fn mesh(&self, name: &str, geometry: impl Into<MeshGeometry>) -> Resource<Mesh> {
        Mesh::insert(&self.registry, &self.meshes, &format!("gen:preview/{name}"), geometry)
    }

    pub fn skeleton(&self, name: &str, skeleton: Skeleton) -> Result<Resource<Skeleton>, String> {
        skeleton.insert(&self.registry, &self.skeletons, &format!("gen:preview/{name}")).map_err(|e| e.to_string())
    }

    /// A font of the preview's own content (`fonts/<file>`).
    pub fn font(&self, file: &str) -> Resource<Font> {
        self.registry.load(&self.fonts, &format!("fonts/{file}"))
    }

    /// Announce what was dropped since the last call.
    pub fn release_dropped(&self) {
        fn mail<T: Asset>(registry: &Registry, sender: &MailSender<Release<T>>) {
            for release in registry.take_released::<T>() {
                sender.send(release);
            }
        }
        let (r, s) = (&self.registry, &self.releases);
        mail(r, &s.materials);
        mail(r, &s.textures);
        mail(r, &s.fonts);
        mail(r, &s.shaders);
        mail(r, &s.meshes);
        mail(r, &s.skeletons);
    }
}

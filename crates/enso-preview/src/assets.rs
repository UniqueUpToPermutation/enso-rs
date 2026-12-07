//! What content would do in an engine, for the preview: assets compiled
//! from files (the previewed material from the project's content folder,
//! the preview's own materials and font from this crate's `content/`) or
//! made in code (the preview's meshes, its skeleton), each `Loaded` mailed
//! to the render workstream's `GpuUploader`, each `Release` once dropped
//! ([`AssetMail`]: the preview block's outboxes, linked by tag).

use std::{collections::BTreeMap, path::Path, sync::Arc};

use enso_block::{Engine, Forwarder, MailSender, Message, WorkstreamId};
use enso_visual::{
    enso_asset::{
        Asset, ContentPort, Contents, Font, Loaded, Material, Mesh, Registry, Release, Resource, Shader, Skeleton,
        Texture, TextureData, TextureFormat,
        graph::{BakePlan, Constant, Field, Folder, Library, MaterialGraph, TextureSettings, inline_call, plan_bake, view_node},
        import::{
            FontImporter, LoadContext, MaterialImporter, ShaderImporter, TextureImporter, load_file,
            material::load_graph,
            texture::{picture_field, plan_texture_graph, textures_of},
        },
        mesh::MeshGeometry,
    },
};

use crate::viewport::RenderRoot;

/// A texture shown on a card: its name, the texture, its settings.
pub(crate) type NamedTexture = (String, Resource<Texture>, TextureSettings);

/// Where a message goes: a block's outbox (a [`Forwarder`]) or, in tests,
/// an inbox's [`MailSender`].
pub type Mail<M> = Arc<dyn Fn(M) + Send + Sync>;

/// Something mail goes through.
pub trait Post<M>: Send + Sync + 'static {
    fn post(&self, message: M);
}

impl<M: Message> Post<M> for MailSender<M> {
    fn post(&self, message: M) {
        self.send(message);
    }
}

impl<M: Message> Post<M> for Forwarder<M> {
    fn post(&self, message: M) {
        self.send(message);
    }
}

/// As a [`Mail`].
pub fn mail<M: 'static>(to: impl Post<M>) -> Mail<M> {
    Arc::new(move |message| to.post(message))
}

/// Where the preview's assets go: each kind's `Loaded` and `Release`, to
/// the renderer's uploader.
#[derive(Clone)]
pub struct AssetMail {
    pub textures: Mail<Loaded<Texture>>,
    pub fonts: Mail<Loaded<Font>>,
    pub shaders: Mail<Loaded<Shader>>,
    pub meshes: Mail<Loaded<Mesh>>,
    pub skeletons: Mail<Loaded<Skeleton>>,
    pub materials: Mail<Loaded<Material>>,
    pub texture_releases: Mail<Release<Texture>>,
    pub font_releases: Mail<Release<Font>>,
    pub shader_releases: Mail<Release<Shader>>,
    pub mesh_releases: Mail<Release<Mesh>>,
    pub skeleton_releases: Mail<Release<Skeleton>>,
    pub material_releases: Mail<Release<Material>>,
}

impl AssetMail {
    /// Straight to the uploader of the render workstream `render` in
    /// `engine` (one [`add_render`](crate::viewport::add_render) added),
    /// from outside it (tests that step the renderer by hand).
    pub fn to_uploader(engine: &Engine, render: WorkstreamId) -> Result<Self, String> {
        fn error(what: &'static str) -> impl Fn(enso_block::EngineError) -> String {
            move |err| format!("the render workstream's {what}: {err}")
        }
        let root = engine.root::<RenderRoot>(render).map_err(error("root"))?;
        let begin = engine.get(root.begin).map_err(error("begin"))?;
        let u = engine.get(begin.uploader).map_err(error("uploader"))?;
        let to = |what| error(what);
        Ok(Self {
            textures: mail(engine.sender(u.textures).map_err(to("textures"))?),
            fonts: mail(engine.sender(u.fonts).map_err(to("fonts"))?),
            shaders: mail(engine.sender(u.shaders).map_err(to("shaders"))?),
            meshes: mail(engine.sender(u.meshes).map_err(to("meshes"))?),
            skeletons: mail(engine.sender(u.skeletons).map_err(to("skeletons"))?),
            materials: mail(engine.sender(u.materials).map_err(to("materials"))?),
            texture_releases: mail(engine.sender(u.texture_releases).map_err(to("releases"))?),
            font_releases: mail(engine.sender(u.font_releases).map_err(to("releases"))?),
            shader_releases: mail(engine.sender(u.shader_releases).map_err(to("releases"))?),
            mesh_releases: mail(engine.sender(u.mesh_releases).map_err(to("releases"))?),
            skeleton_releases: mail(engine.sender(u.skeleton_releases).map_err(to("releases"))?),
            material_releases: mail(engine.sender(u.material_releases).map_err(to("releases"))?),
        })
    }
}

pub(crate) struct Assets {
    pub registry: Registry,
    /// Loads material graphs: their generated shaders, their textures
    /// (from the project's content folder).
    load: LoadContext,
    fonts: ContentPort<Font>,
    /// Baked texture graphs.
    textures: ContentPort<Texture>,
    meshes: ContentPort<Mesh>,
    skeletons: ContentPort<Skeleton>,
    materials: ContentPort<Material>,
    mail: AssetMail,
}

/// `value` (1 to 4 numbers set in the inspector) as a constant (`None`:
/// none or too many). A parameter of another type ignores it.
fn constant(value: &[f32]) -> Option<Constant> {
    use enso_visual::glam::{Vec2, Vec3, Vec4};
    Some(match *value {
        [x] => Constant::F32(x),
        [x, y] => Constant::Vec2(Vec2::new(x, y)),
        [x, y, z] => Constant::Vec3(Vec3::new(x, y, z)),
        [x, y, z, w] => Constant::Vec4(Vec4::new(x, y, z, w)),
        _ => return None,
    })
}

/// A port's callback handing each `Loaded` to `mail`.
fn mailing<T: Asset>(mail: &Mail<Loaded<T>>) -> impl Fn(Loaded<T>) + Send + Sync + 'static {
    let mail = mail.clone();
    move |loaded| mail(loaded)
}

impl Assets {
    /// Mailing through `mail`; textures (and source shaders) from
    /// `content`, fonts from `own` (the preview's content).
    pub fn new(mail: AssetMail, content: &Path, own: &Path) -> Self {
        let registry = Registry::new();
        let load = LoadContext::new(registry.clone());
        load.set_port(ContentPort::direct_in::<ShaderImporter>(content, &load, mailing(&mail.shaders)));
        load.set_port(ContentPort::direct_in::<TextureImporter>(content, &load, mailing(&mail.textures)));
        Self {
            fonts: ContentPort::direct_in::<FontImporter>(own, &load, mailing(&mail.fonts)),
            textures: ContentPort::made_in_code(mailing(&mail.textures)),
            meshes: ContentPort::made_in_code(mailing(&mail.meshes)),
            skeletons: ContentPort::made_in_code(mailing(&mail.skeletons)),
            materials: ContentPort::made_in_code(mailing(&mail.materials)),
            mail,
            registry,
            load,
        }
    }

    /// The material graph `root/<path>`, compiled (each call compiles it
    /// again: the file, and the functions it calls, as they are now).
    pub fn compile(&self, root: &Path, path: &str) -> Result<Material, String> {
        load_file::<MaterialImporter>(root, path, &self.load).map(|(m, _)| m).map_err(|e| e.to_string())
    }

    /// The material graph `root/<path>` drawing its node `node` as its
    /// colour (`graph::view_node`), compiled.
    pub fn compile_view(&self, root: &Path, path: &str, node: &str) -> Result<Material, String> {
        let file = root.join(path);
        let text = std::fs::read_to_string(&file).map_err(|err| format!("can't read {}: {err}", file.display()))?;
        let graph = MaterialGraph::parse(&text)
            .map_err(|errors| errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"))?;
        let view = view_node(&graph, &Library::new(Folder(root.to_owned())), node, None)?;
        load_graph(root, &view, &self.load).map_err(|e| e.to_string())
    }

    /// A texture a texture graph's node made, mailed to the renderer as
    /// `name`: a colour (vec3, vec4) sRGB, a number or a vec2 as stored.
    fn node_texture(&self, name: &str, field: &Field) -> (Resource<Texture>, TextureSettings) {
        let srgb = field.channels() >= 3;
        let format = if srgb { TextureFormat::Rgba8UnormSrgb } else { TextureFormat::Rgba8Unorm };
        let texture = Texture::d2(format, field.width, field.height, 1);
        let data = TextureData { levels: vec![field.rgba8(srgb)] };
        let resource = self.registry.insert(&self.textures, &format!("gen:preview/{name}"), texture, data);
        (resource, TextureSettings { width: field.width, height: field.height, srgb, mips: false })
    }

    /// The texture graph `root/<path>` (calling `root`'s functions) baked,
    /// its parameters' `values` (set in the inspector) for their defaults:
    /// each output's texture mailed to the renderer as `<name>-<output>`,
    /// with its name and settings.
    pub fn bake(
        &self,
        root: &Path,
        path: &str,
        values: &BTreeMap<String, Vec<f32>>,
        name: &str,
    ) -> Result<Vec<NamedTexture>, String> {
        let (plan, _) = plan(root, path, values, None)?;
        let baked = textures_of(&plan, plan.bake()?).map_err(|e| e.to_string())?;
        Ok(baked
            .into_iter()
            .map(|baked| {
                let path = format!("gen:preview/{name}-{}", baked.name);
                let texture = self.registry.insert(&self.textures, &path, baked.texture, baked.data);
                (baked.name, texture, baked.settings)
            })
            .collect())
    }

    /// The texture graph's node `node` baked on its own (it and what it
    /// reads, nothing else): each of its textures mailed as
    /// `<name>-<node>-<out>`, named `node` (`node.out` when it makes several).
    pub fn bake_node(
        &self,
        root: &Path,
        path: &str,
        values: &BTreeMap<String, Vec<f32>>,
        node: &str,
        name: &str,
    ) -> Result<Vec<NamedTexture>, String> {
        // A node inside a function (`call/node`): baked as that call
        // makes it (the call inlined first).
        let (plan, id) = plan(root, path, values, Some(node))?;
        let baked = plan.bake_node(&id)?;
        let one = baked.outputs.len() == 1;
        Ok(baked
            .outputs
            .iter()
            .map(|(out, field)| {
                let (texture, settings) = self.node_texture(&format!("{name}-{node}-{out}"), field);
                (if one { node.to_owned() } else { format!("{node}.{out}") }, texture, settings)
            })
            .collect())
    }
}

/// The texture graph `root/<path>` planned, `values` for its parameters'
/// defaults; with `node` a path into a call (`call/node`), the calls it
/// goes through inlined first (`graph::inline_call`), and that node's id
/// there.
fn plan(
    root: &Path,
    path: &str,
    values: &BTreeMap<String, Vec<f32>>,
    node: Option<&str>,
) -> Result<(BakePlan, String), String> {
    let file = root.join(path);
    let text = std::fs::read_to_string(&file).map_err(|err| format!("can't read {}: {err}", file.display()))?;
    let values: Vec<(String, Constant)> =
        values.iter().filter_map(|(name, v)| Some((name.clone(), constant(v)?))).collect();
    let pictures = |picture: &str| {
        let bytes = std::fs::read(root.join(picture)).map_err(|err| err.to_string())?;
        picture_field(&bytes)
    };
    let functions = Library::new(Folder(root.to_owned()));
    match node {
        Some(node) if node.contains('/') => {
            let graph = MaterialGraph::parse(&text).map_err(|errors| list(&errors))?;
            let (graph, id) = inline_call(&graph, &functions, node)?;
            Ok((plan_bake(&graph, &functions, &values, &pictures).map_err(|errors| list(&errors))?, id))
        }
        _ => {
            let plan = plan_texture_graph(&text, &functions, &values, &pictures).map_err(|e| e.to_string())?;
            Ok((plan, node.unwrap_or_default().to_owned()))
        }
    }
}

/// Every error, a line each.
fn list(errors: &[impl ToString]) -> String {
    errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n")
}

impl Assets {

    /// `material`, mailed to the renderer as material `name` (`gen:preview/<name>`).
    pub fn insert_material(&self, name: &str, material: Material) -> Resource<Material> {
        material.insert(&self.registry, &self.materials, &format!("gen:preview/{name}"))
    }

    /// `material` mailed again as `resource` (compiled again: its shader
    /// may be another, its slots too; the uploader rebuilds it).
    pub fn replace_material(&self, resource: &Resource<Material>, material: &Material) {
        (self.mail.materials)(Loaded {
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
        fn release<T: Asset>(registry: &Registry, mail: &Mail<Release<T>>) {
            for release in registry.take_released::<T>() {
                mail(release);
            }
        }
        let (r, m) = (&self.registry, &self.mail);
        release(r, &m.material_releases);
        release(r, &m.texture_releases);
        release(r, &m.font_releases);
        release(r, &m.shader_releases);
        release(r, &m.mesh_releases);
        release(r, &m.skeleton_releases);
    }
}

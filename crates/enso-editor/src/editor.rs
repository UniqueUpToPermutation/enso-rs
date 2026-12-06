//! [`Editor`]: the scene being edited, in a world of the editor's own,
//! drawn offscreen by the real renderer through the editor's camera, the
//! move gizmo drawn over it.
//!
//! The world is kept here, on the caller's thread (not in a sim
//! workstream): the game is paused (scene-editor.md E6), and everything the
//! editor does (load a text, move an entity, read where things are) is a
//! direct change to it. Each frame, what changed is mailed to the render
//! workstream as a `RenderDelta`, as the sim does.

use std::sync::Arc;

use enso_block::{Engine, MailReceiver, MailSender, WorkstreamId};
use enso_ecs::{Children, Entity, Parent, Scene, SceneBackend, SceneImporter, World, WorldTransform};
use enso_protocol::scene::{Pointer, PointerButton, PointerKind, SceneEvent};
use enso_visual::{
    Camera, Gpu, OffscreenTarget, Passes, RenderDelta, RenderSceneGlobals, Target, Transform,
    enso_asset::{
        Asset, ContentPort, Font, Loaded, Material, Mesh, Release, Shader, Skeleton, Texture,
        import::{Importer, LoadContext},
    },
    glam::{Mat4, Vec2, Vec3, Vec4},
    runtime::FRAME_DELTA,
    wgpu,
};

use crate::{
    camera::OrbitCamera,
    gizmo::{AXES, Gizmo},
};

/// Rendered pixels: RGBA8, sRGB, rows top-down.
pub type Image = enso_preview::Image;

/// The largest frame drawn, a side (a bigger viewport is scaled).
pub const MAX_SIZE: u32 = 4096;

/// A gizmo arrow being dragged.
#[derive(Debug, Clone, Copy)]
struct Drag {
    /// The entity's place in the file.
    entity: usize,
    axis: usize,
    /// The gizmo when the drag began (the camera doesn't move meanwhile).
    gizmo: Gizmo,
    /// Where along the axis the pointer was then.
    start: f32,
    /// World → the entity's parent's space.
    to_parent: Mat4,
    /// Whether it has moved yet (`moving` said).
    moved: bool,
}

/// What a drag on the viewport (not on the gizmo) does.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Look {
    Turn,
    Pan,
}

/// The scene editor's scene: see the [module docs](self).
pub struct Editor {
    render: WorkstreamId,
    frames: MailSender<RenderDelta>,
    /// Scenes content loaded (nested in the edited one: prefabs).
    scenes: MailReceiver<Loaded<Scene>>,
    released: MailReceiver<Release<Scene>>,
    /// Loads what the scene text names, through content.
    load: LoadContext,
    gpu: Gpu,
    offscreen: Arc<OffscreenTarget>,
    world: World,
    /// The editor's camera.
    camera: Entity,
    /// The text drawn now, and its entities: `entities[i]` is the file's
    /// `[[entity]]` `i`, all children of `root`.
    text: Option<String>,
    root: Option<Entity>,
    entities: Vec<Entity>,
    /// The scene's own camera (the first in the file), where Home goes.
    scene_camera: Option<Camera>,
    orbit: OrbitCamera,
    /// Home once the scene is placed (it was loaded, or Home asked).
    home_pending: bool,
    selected: Option<usize>,
    /// The gizmo arrow under the pointer.
    hover: Option<usize>,
    drag: Option<Drag>,
    look: Option<Look>,
    pointer: Vec2,
}

impl Editor {
    /// A scene editor drawing `width` × `height`, with a render workstream
    /// added to `engine` (stepped by [`Self::render`]), loading what scene
    /// texts name through `engine`'s content (added already), its scenes'
    /// background `clear_color` (linear RGB).
    pub fn new(engine: &mut Engine, (width, height): (u32, u32), clear_color: [f32; 3]) -> Result<Self, String> {
        let gpu = Gpu::new_blocking(Gpu::create_instance(), None).map_err(|err| format!("no GPU adapter: {err}"))?;
        let size = (width.clamp(1, MAX_SIZE), height.clamp(1, MAX_SIZE));
        let offscreen = Arc::new(OffscreenTarget::new(&gpu, size.0, size.1, wgpu::TextureFormat::Rgba8UnormSrgb));
        let scene = enso_ecs::Ecs::new();
        let root = enso_visual::runtime::root(&scene, Target::offscreen(gpu.clone(), offscreen.clone()), Passes::ALL);
        let workstream = enso_block::Workstream::build(root).map_err(|err| err.to_string())?;
        let render = engine.add("render", workstream);
        engine.set_icon(render, "device-camera").map_err(|err| err.to_string())?;
        let frames = engine.sender_tag(FRAME_DELTA).map_err(|err| err.to_string())?;
        let delivery = enso_block::Delivery::default();
        let scenes = engine.listen_tag(Scene::LOADED, delivery).map_err(|err| err.to_string())?;
        let released = engine.listen_tag(Scene::RELEASE, delivery).map_err(|err| err.to_string())?;

        let load = LoadContext::new(enso_visual::enso_asset::registry().clone());
        port::<Texture>(engine, &load);
        port::<Font>(engine, &load);
        port::<Shader>(engine, &load);
        port::<Mesh>(engine, &load);
        port::<Skeleton>(engine, &load);
        port::<Material>(engine, &load);
        port::<Scene>(engine, &load);

        let mut world = World::new();
        let globals = world.spawn();
        let [r, g, b] = clear_color;
        world.insert(globals, RenderSceneGlobals { time: 0.0, clear_color: Vec4::new(r, g, b, 1.0) });
        let camera = world.spawn();
        let orbit = OrbitCamera::default();
        world.insert(camera, orbit.camera());
        Ok(Self {
            render,
            frames,
            scenes,
            released,
            load,
            gpu,
            offscreen,
            world,
            camera,
            text: None,
            root: None,
            entities: Vec::new(),
            scene_camera: None,
            orbit,
            home_pending: true,
            selected: None,
            hover: None,
            drag: None,
            look: None,
            pointer: Vec2::ZERO,
        })
    }

    pub fn size(&self) -> (u32, u32) {
        self.offscreen.size()
    }

    fn size_vec(&self) -> Vec2 {
        let (width, height) = self.size();
        Vec2::new(width as f32, height as f32)
    }

    /// Draw frames `width` × `height` from now on.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.offscreen.resize(&self.gpu, width.clamp(1, MAX_SIZE), height.clamp(1, MAX_SIZE));
    }

    /// The camera back home: the scene's camera, else the scene in view.
    pub fn home(&mut self) {
        self.home_pending = true;
    }

    pub fn orbit(&self) -> OrbitCamera {
        self.orbit
    }

    /// How many entities the file has (as last loaded).
    pub fn len(&self) -> usize {
        self.entities.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entities.is_empty()
    }

    /// The world entity of the file's entity `index`.
    pub fn entity(&self, index: usize) -> Option<Entity> {
        self.entities.get(index).copied()
    }

    /// The world the scene is in (as drawn).
    pub fn world(&self) -> &World {
        &self.world
    }

    /// Draw `text` (a scene file) instead of the scene drawn now; the
    /// number of its entities. A text that doesn't load isn't drawn (the
    /// last good one stays): why, as an error. The same text again changes
    /// nothing.
    pub fn scene(&mut self, text: &str) -> Result<usize, String> {
        if self.text.as_deref() == Some(text) {
            return Ok(self.entities.len());
        }
        let (_, data) = SceneImporter::load(text.as_bytes(), &self.load).map_err(|err| err.to_string())?;
        // The new one first, then the old one away: what both use stays
        // loaded (no release and load again).
        let root = self.world.spawn();
        let entities = data.spawn_into(&mut self.world);
        for &entity in &entities {
            if self.world.get::<Parent>(entity).is_none() {
                self.world.insert(entity, Parent::new(root));
            }
        }
        if let Some(old) = self.root.replace(root) {
            self.world.despawn(old);
        }
        let first = self.text.is_none();
        self.scene_camera = entities.iter().find_map(|&e| self.world.get::<Camera>(e).copied());
        self.entities = entities;
        self.text = Some(text.to_owned());
        self.drag = None;
        if first {
            self.home_pending = true;
        }
        self.settle();
        Ok(self.entities.len())
    }

    /// Put the gizmo on the file's entity `index` (`None`: no gizmo).
    pub fn select(&mut self, index: Option<usize>) {
        if self.selected != index {
            self.selected = index;
            self.drag = None;
            self.hover = None;
        }
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    /// The gizmo arrow under the pointer, or being dragged.
    pub fn active_arrow(&self) -> Option<usize> {
        self.drag.map(|d| d.axis).or(self.hover)
    }

    /// The pointer did something over the viewport: what the editor
    /// should hear of it (a gizmo drag).
    pub fn pointer(&mut self, pointer: Pointer) -> Vec<SceneEvent> {
        let at = Vec2::new(pointer.x, pointer.y);
        let delta = at - self.pointer;
        self.pointer = at;
        let mut events = Vec::new();
        match pointer.kind {
            PointerKind::Down => {
                let arrow = (pointer.button == PointerButton::Left).then(|| self.gizmo()).flatten();
                if let Some((gizmo, axis)) = arrow.and_then(|g| g.hit(at).map(|axis| (g, axis))) {
                    self.start_drag(gizmo, axis, at);
                } else {
                    self.look = Some(match (pointer.button, pointer.shift) {
                        (PointerButton::Middle, _) | (_, true) => Look::Pan,
                        _ => Look::Turn,
                    });
                }
            }
            PointerKind::Move => {
                if let Some(drag) = self.drag {
                    if let Some(event) = self.drag_to(drag, at) {
                        events.push(event);
                    }
                } else if let Some(look) = self.look {
                    match look {
                        Look::Turn => self.orbit.turn(delta),
                        Look::Pan => self.orbit.pan(delta, self.size_vec().y),
                    }
                } else {
                    self.hover = self.gizmo().and_then(|g| g.hit(at));
                }
            }
            PointerKind::Up | PointerKind::Leave => {
                if let Some(drag) = self.drag.take()
                    && drag.moved
                    && let Some(&entity) = self.entities.get(drag.entity)
                {
                    let translation = self.world.get::<Transform>(entity).map_or(Vec3::ZERO, |t| t.translation);
                    events.push(SceneEvent::Moved { entity: drag.entity, translation: translation.to_array() });
                }
                self.look = None;
                if pointer.kind == PointerKind::Leave {
                    self.hover = None;
                }
            }
            PointerKind::Wheel => self.orbit.zoom(pointer.delta),
        }
        events
    }

    /// The gizmo on the selected entity, if it's in the world.
    fn gizmo(&self) -> Option<Gizmo> {
        let entity = *self.entities.get(self.selected?)?;
        let origin = self.world.get::<WorldTransform>(entity)?.matrix().w_axis.truncate();
        let size = self.size_vec();
        Some(Gizmo::new(origin, self.orbit.view_proj(size), size))
    }

    fn start_drag(&mut self, gizmo: Gizmo, axis: usize, at: Vec2) {
        let (Some(index), Some(start)) = (self.selected, gizmo.along(axis, at)) else {
            return;
        };
        let Some(&entity) = self.entities.get(index) else {
            return;
        };
        let parent = self.world.get::<Parent>(entity).map(|p| p.get());
        let parent_world =
            parent.and_then(|p| self.world.get::<WorldTransform>(p)).map_or(Mat4::IDENTITY, |w| w.matrix());
        let to_parent = parent_world.inverse();
        if !to_parent.is_finite() {
            return; // a parent scaled to nothing: nowhere to move to
        }
        self.drag = Some(Drag { entity: index, axis, gizmo, start, to_parent, moved: false });
    }

    /// The dragged entity moved to where the pointer is along the arrow.
    fn drag_to(&mut self, mut drag: Drag, at: Vec2) -> Option<SceneEvent> {
        let along = drag.gizmo.along(drag.axis, at)?;
        let world = drag.gizmo.origin + AXES[drag.axis] * (along - drag.start);
        let entity = *self.entities.get(drag.entity)?;
        let mut transform = self.world.get::<Transform>(entity).copied().unwrap_or_default();
        transform.translation = drag.to_parent.transform_point3(world);
        self.world.insert(entity, transform);
        let first = !drag.moved;
        drag.moved = true;
        self.drag = Some(drag);
        first.then_some(SceneEvent::Moving { entity: drag.entity })
    }

    /// Draw the scene and read it back (the gizmo drawn over it): one step
    /// of the render workstream in `engine` (the one it was made with).
    pub fn render(&mut self, engine: &mut Engine) -> Result<Image, String> {
        for loaded in self.scenes.drain() {
            let backend = match loaded.result {
                Ok(contents) => SceneBackend::Loaded(contents.data),
                Err(err) => SceneBackend::Failed(err),
            };
            self.world.set_asset(loaded.key, backend);
        }
        for release in self.released.drain() {
            self.world.remove_asset::<SceneBackend>(release.key);
        }
        self.settle();
        if std::mem::take(&mut self.home_pending) {
            self.orbit = match &self.scene_camera {
                Some(camera) => OrbitCamera::looking(camera),
                None => self.framing(),
            };
        }
        let camera = self.orbit.camera();
        if self.world.get::<Camera>(self.camera) != Some(&camera) {
            self.world.insert(self.camera, camera);
        }
        let mut delta = RenderDelta::default();
        self.world.collect(&mut delta);
        self.frames.send(delta);
        engine.workstream_mut(self.render).ok_or("the render workstream was taken out of the engine")?.step();
        engine.collect_garbage();
        let mut pixels =
            self.offscreen.read_pixels(&self.gpu).map_err(|err| format!("reading the frame back: {err}"))?;
        let (width, height) = self.size();
        if let Some(gizmo) = self.gizmo() {
            gizmo.draw(&mut pixels, self.active_arrow());
        }
        Ok(Image { width, height, pixels })
    }

    /// The world as it should be drawn: nested scenes in, only the
    /// editor's camera, every world transform from the hierarchy.
    fn settle(&mut self) {
        self.world.expand_prefabs();
        let cameras: Vec<Entity> = self
            .world
            .storage::<Camera>()
            .map(|s| s.iter().map(|(e, _)| e).filter(|&e| e != self.camera).collect())
            .unwrap_or_default();
        for entity in cameras {
            self.world.remove::<Camera>(entity);
        }
        propagate_transforms(&mut self.world);
    }

    /// The camera with every entity of the scene in view.
    fn framing(&self) -> OrbitCamera {
        let points: Vec<Vec3> = self
            .entities
            .iter()
            .filter_map(|&e| self.world.get::<WorldTransform>(e))
            .map(|w| w.matrix().w_axis.truncate())
            .collect();
        if points.is_empty() {
            return OrbitCamera::default();
        }
        let centre = points.iter().sum::<Vec3>() / points.len() as f32;
        let radius = points.iter().map(|p| p.distance(centre)).fold(0.0, f32::max) + 1.0;
        OrbitCamera::framing(centre, radius)
    }
}

/// Load assets of kind `T` through content's loader, if it has one.
fn port<T: Asset>(engine: &Engine, load: &LoadContext) {
    if let Ok(port) = ContentPort::<T>::from_engine(engine) {
        load.set_port(port);
    }
}

/// Every [`WorldTransform`] from the hierarchy, as the sim's
/// `PropagateTransforms` keeps them: its parent's (identity for a root)
/// times its own `Transform` (identity if none), for whatever has a
/// `Transform` or a parent; written only where it changed (deltas carry
/// what moved), and stale ones removed.
pub fn propagate_transforms(world: &mut World) {
    let mut stack: Vec<(Entity, Mat4, bool)> = Vec::new();
    let roots = |stack: &mut Vec<(Entity, Mat4, bool)>, entities: Vec<Entity>| {
        stack.extend(entities.into_iter().map(|e| (e, Mat4::IDENTITY, false)));
    };
    let with_transform: Vec<Entity> =
        world.storage::<Transform>().map(|s| s.iter().map(|(e, _)| e).collect()).unwrap_or_default();
    let with_children: Vec<Entity> =
        world.storage::<Children>().map(|s| s.iter().map(|(e, _)| e).collect()).unwrap_or_default();
    let is_root = |e: &Entity| world.get::<Parent>(*e).is_none();
    roots(&mut stack, with_transform.iter().copied().filter(is_root).collect());
    roots(
        &mut stack,
        with_children.iter().copied().filter(is_root).filter(|&e| world.get::<Transform>(e).is_none()).collect(),
    );
    let mut computed: Vec<(Entity, Mat4)> = Vec::new();
    while let Some((entity, parent, has_parent)) = stack.pop() {
        let local = world.get::<Transform>(entity);
        let matrix = local.map_or(parent, |t| parent * t.to_matrix());
        if local.is_some() || has_parent {
            computed.push((entity, matrix));
        }
        if let Some(children) = world.get::<Children>(entity) {
            stack.extend(children.iter().map(|child| (child, matrix, true)));
        }
    }
    for &(entity, matrix) in &computed {
        if world.get::<WorldTransform>(entity).map(|w| w.matrix()) != Some(matrix) {
            world.insert(entity, WorldTransform(matrix));
        }
    }
    computed.sort_unstable_by_key(|&(e, _)| e);
    let stale: Vec<Entity> = world
        .storage::<WorldTransform>()
        .map(|s| s.iter().map(|(e, _)| e).filter(|e| computed.binary_search_by_key(e, |&(c, _)| c).is_err()).collect())
        .unwrap_or_default();
    for entity in stale {
        world.remove::<WorldTransform>(entity);
    }
}

#[cfg(test)]
mod tests {
    use enso_visual::glam::Quat;

    use super::*;

    #[test]
    fn world_transforms_follow_the_hierarchy() {
        let mut world = World::new();
        let group = world.spawn();
        let parent = world.spawn();
        let child = world.spawn();
        world.insert(parent, Parent::new(group));
        world.insert(child, Parent::new(parent));
        world.insert(parent, Transform { translation: Vec3::new(1.0, 0.0, 0.0), ..Transform::default() });
        world.insert(
            child,
            Transform { translation: Vec3::new(0.0, 2.0, 0.0), rotation: Quat::IDENTITY, scale: Vec3::ONE },
        );
        propagate_transforms(&mut world);
        let at = |world: &World, e| world.get::<WorldTransform>(e).map(|w| w.matrix().w_axis.truncate());
        assert_eq!(at(&world, child), Some(Vec3::new(1.0, 2.0, 0.0)));
        assert_eq!(at(&world, group), None, "a group without a transform has none");
        world.get_mut::<Transform>(parent).unwrap().translation.x = 5.0;
        propagate_transforms(&mut world);
        assert_eq!(at(&world, child), Some(Vec3::new(5.0, 2.0, 0.0)));
        world.remove::<Parent>(child);
        world.remove::<Transform>(child);
        propagate_transforms(&mut world);
        assert_eq!(at(&world, child), None, "stale: removed");
    }
}

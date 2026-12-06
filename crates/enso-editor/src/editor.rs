//! [`Editor`]: the scene being edited, in a world of the editor's own,
//! drawn offscreen by the real renderer through the editor's camera, the
//! gizmo (move, rotate, scale) drawn over it.
//!
//! The world is kept here, on the caller's thread (not in a sim
//! workstream): the game is paused (scene-editor.md E6), and everything the
//! editor does (load a text, move an entity, read where things are) is a
//! direct change to it. Each frame, what changed is mailed to the render
//! workstream as a `RenderDelta`, as the sim does.

use std::sync::Arc;

use enso_block::{Engine, MailReceiver, MailSender, WorkstreamId};
use enso_ecs::{Children, Entity, Parent, Scene, SceneBackend, SceneImporter, World, WorldTransform};
use enso_protocol::scene::{GizmoMode, Pointer, PointerButton, PointerKind, SceneEvent};
use enso_visual::{
    Camera, Gpu, OffscreenTarget, Passes, RenderDelta, RenderSceneGlobals, Target, Transform,
    enso_asset::{
        Asset, ContentPort, Font, Loaded, Material, Mesh, Release, Shader, Skeleton, Texture,
        import::{Importer, LoadContext},
    },
    glam::{EulerRot, Mat4, Quat, Vec2, Vec3, Vec4},
    runtime::FRAME_DELTA,
    wgpu,
};

use crate::{
    camera::OrbitCamera,
    gizmo::{AXES, Gizmo, Handle},
};

/// Rendered pixels: RGBA8, sRGB, rows top-down.
pub type Image = enso_preview::Image;

/// The largest frame drawn, a side (a bigger viewport is scaled).
pub const MAX_SIZE: u32 = 4096;

/// A gizmo handle being dragged.
#[derive(Debug, Clone, Copy)]
struct Drag {
    /// The entity's place in the file.
    entity: usize,
    handle: Handle,
    /// The gizmo when the drag began (the camera doesn't move meanwhile).
    gizmo: Gizmo,
    /// The entity's transform then (relative to its parent).
    start: Transform,
    /// Where the pointer was then.
    pointer: Vec2,
    /// Where along the handle's axis the pointer was then (move, scale).
    along: f32,
    /// Moving in a plane: where the pointer's ray met it then.
    grab: Vec3,
    /// World → the entity's parent's space, and the parent's rotation.
    to_parent: Mat4,
    parent_rotation: Quat,
    /// Rotating: the pointer from the gizmo's centre at the last move, and
    /// how far it has turned around it since the drag began (radians,
    /// clockwise on screen; past a whole turn too).
    last: Vec2,
    turned: f32,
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
    /// What the gizmo does.
    mode: GizmoMode,
    /// The gizmo handle under the pointer.
    hover: Option<Handle>,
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
            mode: GizmoMode::Translate,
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

    /// What the gizmo does from now on (a drag in progress ends).
    pub fn set_mode(&mut self, mode: GizmoMode) {
        if self.mode != mode {
            self.mode = mode;
            self.drag = None;
            self.hover = None;
        }
    }

    pub fn mode(&self) -> GizmoMode {
        self.mode
    }

    /// The gizmo handle under the pointer, or being dragged.
    pub fn active_handle(&self) -> Option<Handle> {
        self.drag.map(|d| d.handle).or(self.hover)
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
                let gizmo = (pointer.button == PointerButton::Left).then(|| self.gizmo()).flatten();
                if let Some((gizmo, handle)) = gizmo.and_then(|g| g.hit(at).map(|handle| (g, handle))) {
                    self.start_drag(gizmo, handle, at);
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
                    let now = self.world.get::<Transform>(entity).copied().unwrap_or_default();
                    events.push(moved(drag.entity, drag.gizmo.mode, &now));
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
    pub fn gizmo(&self) -> Option<Gizmo> {
        let entity = *self.entities.get(self.selected?)?;
        let (_, rotation, origin) = self.world.get::<WorldTransform>(entity)?.matrix().to_scale_rotation_translation();
        // Scaling is along the entity's own axes; moving and turning, the world's.
        let axes = match self.mode {
            GizmoMode::Scale => AXES.map(|axis| (rotation * axis).normalize_or(axis)),
            GizmoMode::Translate | GizmoMode::Rotate => AXES,
        };
        Some(Gizmo::new(self.mode, origin, axes, &self.orbit.camera(), self.size_vec()))
    }

    fn start_drag(&mut self, gizmo: Gizmo, handle: Handle, at: Vec2) {
        let Some(index) = self.selected else { return };
        let Some(&entity) = self.entities.get(index) else { return };
        let along = match (gizmo.mode, handle) {
            (GizmoMode::Translate | GizmoMode::Scale, Handle::Axis(axis)) => match gizmo.along(gizmo.axes[axis], at) {
                Some(along) => along,
                None => return,
            },
            _ => 0.0,
        };
        let grab = match plane_normal(&gizmo, handle) {
            Some(normal) => match gizmo.on_plane(normal, at) {
                Some(grab) => grab,
                None => return, // seen edge on: nowhere on it to hold
            },
            None => Vec3::ZERO,
        };
        let parent = self.world.get::<Parent>(entity).map(|p| p.get());
        let parent_world =
            parent.and_then(|p| self.world.get::<WorldTransform>(p)).map_or(Mat4::IDENTITY, |w| w.matrix());
        let to_parent = parent_world.inverse();
        if !to_parent.is_finite() {
            return; // a parent scaled to nothing: nowhere to move to
        }
        let (_, parent_rotation, _) = parent_world.to_scale_rotation_translation();
        let centre = gizmo.screen(gizmo.origin).unwrap_or(at);
        self.drag = Some(Drag {
            entity: index,
            handle,
            gizmo,
            start: self.world.get::<Transform>(entity).copied().unwrap_or_default(),
            pointer: at,
            along,
            grab,
            to_parent,
            parent_rotation,
            last: at - centre,
            turned: 0.0,
            moved: false,
        });
    }

    /// The dragged entity as the pointer at `at` makes it: moved along the
    /// arrow, turned around the ring's axis, or scaled.
    fn drag_to(&mut self, mut drag: Drag, at: Vec2) -> Option<SceneEvent> {
        let entity = *self.entities.get(drag.entity)?;
        let gizmo = drag.gizmo;
        let mut transform = drag.start;
        match (gizmo.mode, drag.handle) {
            (GizmoMode::Translate, Handle::Axis(axis)) => {
                let along = gizmo.along(gizmo.axes[axis], at)?;
                let world = gizmo.origin + gizmo.axes[axis] * (along - drag.along);
                transform.translation = drag.to_parent.transform_point3(world);
            }
            (GizmoMode::Translate, Handle::Plane(_) | Handle::Centre) => {
                let now = gizmo.on_plane(plane_normal(&gizmo, drag.handle)?, at)?;
                transform.translation = drag.to_parent.transform_point3(gizmo.origin + (now - drag.grab));
            }
            (GizmoMode::Rotate, Handle::Axis(axis)) => {
                let now = at - gizmo.screen(gizmo.origin)?;
                if now.length() < 2.0 || drag.last.length() < 2.0 {
                    drag.last = now;
                    self.drag = Some(drag);
                    return None; // too near the centre to say which way
                }
                drag.turned += drag.last.perp_dot(now).atan2(drag.last.dot(now));
                drag.last = now;
                // On screen (y down) a positive turn is clockwise; turning
                // around an axis pointing at the viewer, positive is
                // anticlockwise.
                let toward = gizmo.axes[axis].dot(gizmo.eye - gizmo.origin) > 0.0;
                let angle = if toward { -drag.turned } else { drag.turned };
                let turn = Quat::from_axis_angle(gizmo.axes[axis], angle);
                transform.rotation =
                    (drag.parent_rotation.inverse() * turn * drag.parent_rotation * drag.start.rotation).normalize();
            }
            (GizmoMode::Scale, Handle::Axis(axis)) => {
                let along = gizmo.along(gizmo.axes[axis], at)?;
                if drag.along.abs() < 1e-6 {
                    return None;
                }
                transform.scale[axis] = drag.start.scale[axis] * (along / drag.along).max(0.01);
            }
            (GizmoMode::Scale, Handle::Centre) => {
                let moved = at - drag.pointer;
                // Right or up: bigger; doubled every 100 pixels.
                transform.scale = drag.start.scale * ((moved.x - moved.y) / 100.0).exp2();
            }
            _ => return None,
        }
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
            gizmo.draw(&mut pixels, self.active_handle());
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

/// The plane a move handle moves in, across this (`None`: not one that
/// moves in a plane): a square's axis, or for the middle box the camera's
/// looking direction (the plane facing it).
fn plane_normal(gizmo: &Gizmo, handle: Handle) -> Option<Vec3> {
    match (gizmo.mode, handle) {
        (GizmoMode::Translate, Handle::Plane(axis)) => Some(gizmo.axes[axis]),
        (GizmoMode::Translate, Handle::Centre) => Some(gizmo.forward),
        _ => None,
    }
}

/// What a drag in `mode` changed of `entity`'s transform (`now`), as the
/// editor writes it: a moved entity's translation, a turned one's rotation
/// (Euler degrees, X then Y then Z), a scaled one's scale.
fn moved(entity: usize, mode: GizmoMode, now: &Transform) -> SceneEvent {
    let (mut translation, mut rotation_degrees, mut scale) = (None, None, None);
    match mode {
        GizmoMode::Translate => translation = Some(now.translation.to_array()),
        GizmoMode::Rotate => {
            let (x, y, z) = now.rotation.to_euler(EulerRot::XYZ);
            rotation_degrees = Some([x.to_degrees(), y.to_degrees(), z.to_degrees()]);
        }
        GizmoMode::Scale => scale = Some(now.scale.to_array()),
    }
    SceneEvent::Moved { entity, translation, rotation_degrees, scale }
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

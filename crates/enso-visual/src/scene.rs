//! The scene as the renderer reads it: components in an ECS, and the
//! queries it's drawn from.
//!
//! A scene is any ECS world holding these components: [`Transform`],
//! [`MeshDraw`], [`SkinnedDraw`] + [`Pose`], [`SpriteDraw`], [`TextDraw`] +
//! [`TextString`], [`InstanceValues`]; and, on one entity, what belongs to
//! the whole scene: [`RenderSceneGlobals`] (time, camera, clear colour, sky) and
//! [`MaterialValues`]. Nothing in them is a GPU handle.
//!
//! **The sim keeps the scene in its ECS** and sends what changed in it, an
//! [`DatabaseDelta`] of [`RenderSet`] ([`RenderDelta`]), made by its database store.
//! The render workstream's database load applies each delta to the render ECS,
//! so the render ECS mirrors the sim's (with entities of its own).
//!
//! The renderer reads the scene through **queries**, one per kind of thing
//! it draws ([`Scene`]). In the `render` workstream these are the query
//! pins of its Parallel block, fed by database load; outside one, [`SceneQueries`]
//! refreshes them by hand.

use std::collections::HashMap;

use enso_ecs::{Component, Ecs, DatabaseDelta, Query};
use glam::Vec4;

use crate::{
    Camera, MaterialId, Param, ParamType, Transform,
    params::{ParamName, ParamValue},
    skinned_mesh::SkinnedDraw,
    sprite::SpriteDraw,
    static_mesh::MeshDraw,
    text::TextDraw,
};

// ---- components ------------------------------------------------------------------

impl Component for MeshDraw {}
impl Component for SkinnedDraw {}
impl Component for SpriteDraw {}
impl Component for TextDraw {}

/// A skinned mesh's pose: the *local* transform of each joint, in skeleton
/// order (start from the skeleton's
/// [`rest_pose`](crate::skinned_mesh::SkeletonDesc::rest_pose) and change
/// what moves). Missing trailing joints use the rest pose; without a pose,
/// the rest pose is drawn.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Pose(Vec<Transform>);

impl Pose {
    pub fn new(joints: Vec<Transform>) -> Self {
        Self(joints)
    }

    pub fn joints(&self) -> &[Transform] {
        &self.0
    }

    /// To change in place (keeps its memory).
    pub fn joints_mut(&mut self) -> &mut Vec<Transform> {
        &mut self.0
    }
}

impl From<&[Transform]> for Pose {
    fn from(joints: &[Transform]) -> Self {
        Self(joints.to_vec())
    }
}

impl Component for Pose {}

/// What a text says ([`TextDraw`] says how it looks): drawn once an entity
/// has both.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TextString(String);

impl TextString {
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Say something else, keeping the memory.
    pub fn set(&mut self, text: &str) {
        self.0.clear();
        self.0.push_str(text);
    }
}

impl Component for TextString {}

/// An object's `struct Instance` field values, set by name. Fields never
/// set are 0.
///
/// ```ignore
/// world.insert(key, InstanceValues::new().with(velocity, 0.8).with(age, 0.1));
/// ```
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InstanceValues(pub(crate) Vec<(ParamName, ParamValue)>);

impl InstanceValues {
    pub fn new() -> Self {
        Self::default()
    }

    /// With one field set.
    pub fn with<T: ParamType>(mut self, param: Param<T>, value: T) -> Self {
        self.set(param, value);
        self
    }

    /// Set one field, keeping the others.
    pub fn set<T: ParamType>(&mut self, param: Param<T>, value: T) {
        let (name, value) = param.value(value);
        match self.0.iter_mut().find(|(n, _)| *n == name) {
            Some((_, old)) => *old = value,
            None => self.0.push((name, value)),
        }
    }

    /// How many fields are set.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Every field back to 0.
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

impl Component for InstanceValues {}

/// What belongs to the whole scene: one entity has it (a scene without one
/// draws with the defaults).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RenderSceneGlobals {
    /// Simulation time, in seconds (`globals.time` in shaders).
    pub time: f64,
    pub camera: Camera,
    /// Linear RGBA, visible wherever nothing is drawn. Unused while a sky
    /// covers the screen.
    pub clear_color: Vec4,
    /// A material of a sky shader ([`SkyShaderId`](crate::SkyShaderId)),
    /// drawn behind everything.
    pub sky: Option<MaterialId>,
}

impl Default for RenderSceneGlobals {
    fn default() -> Self {
        Self { time: 0.0, camera: Camera::default(), clear_color: Vec4::new(0.0, 0.0, 0.0, 1.0), sky: None }
    }
}

impl Component for RenderSceneGlobals {}

/// Values set for materials' `struct Material` fields, by name (the rest
/// use the materials' defaults). On the entity with [`RenderSceneGlobals`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MaterialValues(pub(crate) HashMap<(MaterialId, ParamName), ParamValue>);

impl MaterialValues {
    pub fn new() -> Self {
        Self::default()
    }

    /// Set a field of `material`'s `struct Material`, until changed again.
    pub fn set<T: ParamType>(&mut self, material: MaterialId, param: Param<T>, value: T) {
        let (name, value) = param.value(value);
        self.0.insert((material, name), value);
    }

    /// Back to the material's default.
    pub fn reset<T: ParamType>(&mut self, material: MaterialId, param: Param<T>) {
        self.0.remove(&(material, param.name));
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Component for MaterialValues {}

// ---- what the sim sends ----------------------------------------------------------

/// Every component the renderer reads: what a sim watches and sends
/// ([`RenderDelta`]). Applied in this order, despawns last.
pub type RenderSet = (
    Transform,
    MeshDraw,
    SkinnedDraw,
    Pose,
    SpriteDraw,
    TextDraw,
    TextString,
    InstanceValues,
    RenderSceneGlobals,
    MaterialValues,
);

/// What changed in the scene since the previous frame: the message from
/// the sim to the renderer (tag [`FRAME_DELTA`](crate::runtime::FRAME_DELTA)).
/// A generic [`DatabaseDelta`]: see it for how deltas are made and applied.
pub type RenderDelta = DatabaseDelta<RenderSet>;

// ---- what the renderer reads ----------------------------------------------------

/// The scene-wide values (one match: the entity with them).
pub type GlobalsQuery = Query<(RenderSceneGlobals, Option<MaterialValues>)>;
/// Static meshes.
pub type MeshQuery = Query<(MeshDraw, Option<Transform>, Option<InstanceValues>)>;
/// Skinned meshes.
pub type SkinnedQuery = Query<(SkinnedDraw, Option<Transform>, Option<Pose>, Option<InstanceValues>)>;
/// Sprites.
pub type SpriteQuery = Query<(SpriteDraw, Option<Transform>, Option<InstanceValues>)>;
/// Texts (those that have a string).
pub type TextQuery = Query<(TextDraw, TextString, Option<Transform>, Option<InstanceValues>)>;

/// What [`Renderer::render`](crate::Renderer::render) draws: the scene,
/// through one query per kind of thing.
#[derive(Clone, Copy)]
pub struct Scene<'a> {
    pub globals: &'a GlobalsQuery,
    pub meshes: &'a MeshQuery,
    pub skinned: &'a SkinnedQuery,
    pub sprites: &'a SpriteQuery,
    pub texts: &'a TextQuery,
}

impl Scene<'_> {
    /// The scene-wide values (defaults if the queries aren't fed).
    pub fn globals(&self) -> RenderSceneGlobals {
        self.globals.view().iter().next().map_or_else(RenderSceneGlobals::default, |(_, (globals, _))| *globals)
    }
}

/// A [`Scene`]'s queries, owned and refreshed by hand: for drawing a
/// scene outside a workstream (examples, tests).
#[derive(Default)]
pub struct SceneQueries {
    pub globals: GlobalsQuery,
    pub meshes: MeshQuery,
    pub skinned: SkinnedQuery,
    pub sprites: SpriteQuery,
    pub texts: TextQuery,
}

impl SceneQueries {
    /// Read the scene in `ecs` as it is now (after the deltas applied so far).
    pub fn refresh(&mut self, ecs: &Ecs) {
        self.globals.refresh_from(ecs);
        self.meshes.refresh_from(ecs);
        self.skinned.refresh_from(ecs);
        self.sprites.refresh_from(ecs);
        self.texts.refresh_from(ecs);
    }

    pub fn scene(&self) -> Scene<'_> {
        Scene {
            globals: &self.globals,
            meshes: &self.meshes,
            skinned: &self.skinned,
            sprites: &self.sprites,
            texts: &self.texts,
        }
    }
}

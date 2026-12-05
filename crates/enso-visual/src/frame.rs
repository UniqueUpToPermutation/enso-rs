//! [`Frame`]: what every pass of a frame shares, and [`Pass`]: what a pass
//! hands [`Compose`](crate::Compose).

use std::collections::HashMap;

use bytemuck::Zeroable as _;
use enso_asset::AssetKey;
use enso_block::{Block, In, Io, Out, Ports, Tag};
use enso_ecs::Assets;
use glam::Vec4;
use wgpu::util::DeviceExt;

use crate::{
    CameraQuery, GlobalsQuery, LightQuery, MaterialBackend, RenderContext, RenderSceneGlobals, SkyQuery,
    context::GlobalsUniform,
    light::LightsUniform,
    target::{CONTEXT, FrameTarget, TARGET},
};

/// The tag of [`Frame`]'s output: every pass and Compose request it.
pub const FRAME: Tag<Option<FrameInfo>> = Tag::named("enso_visual::render::frame");

/// The tags of the passes' outputs, in draw order: Compose requests each.
pub const SKY_PASS: Tag<Pass> = Tag::named("enso_visual::render::pass::sky");
pub const MESH_PASS: Tag<Pass> = Tag::named("enso_visual::render::pass::mesh");
pub const SKINNED_PASS: Tag<Pass> = Tag::named("enso_visual::render::pass::skinned");
pub const SPRITE_PASS: Tag<Pass> = Tag::named("enso_visual::render::pass::sprite");
pub const TEXT_PASS: Tag<Pass> = Tag::named("enso_visual::render::pass::text");

/// This frame, as the passes need it. `None` on [`Frame`]'s output while
/// there's nothing to draw into.
#[derive(Clone, Debug)]
pub struct FrameInfo {
    pub(crate) context: RenderContext,
    /// Bind at `@group(0)`.
    pub(crate) globals: wgpu::BindGroup,
    pub width: u32,
    pub height: u32,
    /// The scene's sky material.
    pub sky: Option<AssetKey>,
    /// Linear RGBA, where nothing is drawn.
    pub clear_color: Vec4,
}

/// One pass's draws this frame, recorded (on the pool, beside the other
/// passes) for Compose to play back in draw order. Empty: nothing to draw.
#[derive(Clone, Debug, Default)]
pub struct Pass {
    pub(crate) bundle: Option<wgpu::RenderBundle>,
    /// It writes every pixel (an opaque sky that never `discard`s): the
    /// target needn't be cleared.
    pub(crate) covers_target: bool,
}

impl Pass {
    pub fn is_empty(&self) -> bool {
        self.bundle.is_none()
    }
}

/// Prepares what every pass of this frame shares: where the camera is, the
/// time, the lights and each material's current values, uploaded to the
/// GPU once so the passes can all read them.
///
/// The frame's shared part, in Parallel before the passes: the globals
/// (time, camera, target size) and the lights ([`Light`](crate::Light))
/// uploaded, and every material's `struct
/// Material` packed (its defaults, then the scene's
/// [`MaterialValues`](crate::MaterialValues)) and uploaded if it changed.
/// Output `frame` (tag [`FRAME`]).
#[derive(Ports, Default)]
pub struct Frame {
    #[input(requests = CONTEXT)]
    pub context: In<Option<RenderContext>>,
    #[input(requests = TARGET)]
    pub target: In<Option<FrameTarget>>,
    #[input]
    pub globals: In<GlobalsQuery>,
    #[input]
    pub cameras: In<CameraQuery>,
    #[input]
    pub skies: In<SkyQuery>,
    #[input]
    pub lights: In<LightQuery>,
    #[input]
    pub materials: In<Assets<MaterialBackend>>,
    #[output(provides = FRAME)]
    pub frame: Out<Option<FrameInfo>>,
    #[state]
    state: Option<FrameState>,
}

struct FrameState {
    buffer: wgpu::Buffer,
    lights: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    last_time: Option<f64>,
    /// What each material's buffer holds, to skip redundant uploads.
    uploaded: HashMap<AssetKey, Vec<u8>>,
    scratch: Vec<u8>,
}

impl FrameState {
    fn new(context: &RenderContext) -> Self {
        let device = &context.gpu().device;
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("enso globals"),
            contents: bytemuck::bytes_of(&GlobalsUniform::zeroed()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let lights = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("enso lights"),
            contents: bytemuck::bytes_of(&LightsUniform::zeroed()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("enso globals"),
            layout: &context.globals_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: lights.as_entire_binding() },
            ],
        });
        Self { buffer, lights, bind_group, last_time: None, uploaded: HashMap::new(), scratch: Vec::new() }
    }
}

impl Block for Frame {
    fn process(&mut self, io: &Io) {
        let (context, target) = (io.read(self.context), io.read(self.target));
        let (Some(context), Some(target)) = (&*context, &*target) else {
            *io.write(self.frame) = None;
            return;
        };
        let state = self.state.get_or_insert_with(|| FrameState::new(context));

        // Frame-wide values: the scene's one entity with globals.
        let globals = io.read(self.globals);
        let globals = globals.view();
        let (scene, values) = match globals.iter().next() {
            Some((_, (scene, values))) => (scene.clone(), values),
            None => (RenderSceneGlobals::default(), None),
        };
        let time = scene.time;
        let delta_time = state.last_time.map_or(0.0, |last| (time - last).max(0.0));
        state.last_time = Some(time);
        let aspect = target.width as f32 / target.height.max(1) as f32;
        let camera = io.read(self.cameras).view().iter().next().map(|(_, (camera,))| *camera).unwrap_or_default();
        let sky = io.read(self.skies).view().iter().next().map(|(_, (sky,))| sky.material.key());
        let view = camera.view();
        let view_proj = camera.projection(aspect) * view;
        let uniform = GlobalsUniform {
            view_proj: view_proj.to_cols_array_2d(),
            inv_view_proj: view_proj.inverse().to_cols_array_2d(),
            view: view.to_cols_array_2d(),
            camera_position: camera.eye.extend(1.0).to_array(),
            resolution: [target.width as f32, target.height as f32],
            time: time as f32,
            delta_time: delta_time as f32,
        };
        let queue = &context.gpu().queue;
        queue.write_buffer(&state.buffer, 0, bytemuck::bytes_of(&uniform));
        let lights = io.read(self.lights);
        let lights = lights.view();
        let packed = LightsUniform::pack(
            lights.iter().map(|(_, (light, world))| (light, world.map_or(glam::Mat4::IDENTITY, |w| w.matrix()))),
        );
        queue.write_buffer(&state.lights, 0, bytemuck::bytes_of(&packed));

        // Materials: defaults, then what the scene set; uploaded if changed.
        let materials = io.read(self.materials);
        let materials = materials.view();
        state.uploaded.retain(|key, _| materials.contains(*key));
        for (key, material) in materials.iter() {
            let set = values.into_iter().flat_map(|v| v.0.iter()).filter(|((m, _), _)| *m == key);
            material.pack(set.map(|((_, name), value)| (*name, value)), &mut state.scratch);
            let uploaded = state.uploaded.entry(key).or_default();
            if *uploaded != state.scratch {
                queue.write_buffer(&material.buffer, 0, &state.scratch);
                uploaded.clone_from(&state.scratch);
            }
        }

        *io.write(self.frame) = Some(FrameInfo {
            context: context.clone(),
            globals: state.bind_group.clone(),
            width: target.width,
            height: target.height,
            sky,
            clear_color: scene.clear_color,
        });
    }
}

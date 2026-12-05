//! [`SpritePass`]: the sprite pass block.

use enso_asset::{AssetKey, ShaderKind};
use glam::Mat4;
use enso_block::{Block, In, Io, Out, Ports};
use enso_ecs::Assets;

use super::SpriteDraw;
use crate::{
    MaterialBackend, SpriteQuery,
    frame::{FRAME, FrameInfo, Pass, SPRITE_PASS},
    instancing::{BatchKey, InstanceBatches, InstanceData},
};

/// Bind group of the per-instance parameter segment (`instances`).
const INSTANCE_PARAMS_GROUP: u32 = 2;

/// Matches `SpriteIn` in `prelude.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct SpriteRaw {
    model: [[f32; 4]; 4],
    color: [f32; 4],
    uv_rect: [f32; 4],
    size_anchor: [f32; 4],
    spin: f32,
    billboard: u32,
    param_slot: u32,
}

impl InstanceData for SpriteRaw {
    fn set_param_slot(&mut self, slot: u32) {
        self.param_slot = slot;
    }
}

impl SpriteRaw {
    fn new(d: &SpriteDraw, model: Mat4) -> Self {
        Self {
            model: model.to_cols_array_2d(),
            color: d.color.to_array(),
            uv_rect: d.uv_rect,
            size_anchor: [d.size.x, d.size.y, d.anchor.x, d.anchor.y],
            spin: d.spin,
            billboard: d.billboard.index(),
            param_slot: 0, // assigned in upload
        }
    }
}

const SPRITE_ATTRIBUTES: [wgpu::VertexAttribute; 10] = wgpu::vertex_attr_array![
    0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, // model matrix columns
    4 => Float32x4, // color
    5 => Float32x4, // uv_rect
    6 => Float32x4, // size_anchor
    7 => Float32,   // spin
    8 => Uint32,    // billboard
    9 => Uint32,    // param_slot
];

/// The vertex buffers of `sprite` pipelines: per instance only (the quad's
/// corners come from the vertex index).
pub(crate) const VERTEX_BUFFERS: [Option<wgpu::VertexBufferLayout<'static>>; 1] =
    [Some(wgpu::VertexBufferLayout {
        array_stride: size_of::<SpriteRaw>() as u64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &SPRITE_ATTRIBUTES,
    })];

/// Draws the scene's flat images placed in the world (sprites and
/// billboards that always face the camera).
///
/// Draws the scene's [`SpriteDraw`]s: one instanced quad each, batched by
/// material (opaque first). Output `pass` (tag [`SPRITE_PASS`]). Sprites
/// whose material has no backend yet, or isn't of kind `sprite`, are
/// skipped.
#[derive(Ports, Default)]
pub struct SpritePass {
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input]
    pub draws: In<SpriteQuery>,
    #[input]
    pub materials: In<Assets<MaterialBackend>>,
    #[output(provides = SPRITE_PASS)]
    pub pass: Out<Pass>,
    #[state]
    instances: Option<InstanceBatches<AssetKey, (), SpriteRaw>>,
}

impl Block for SpritePass {
    fn process(&mut self, io: &Io) {
        let frame = io.read(self.frame);
        let Some(frame) = &*frame else {
            *io.write(self.pass) = Pass::default();
            return;
        };
        let context = &frame.context;
        let instances = self.instances.get_or_insert_with(|| {
            InstanceBatches::new(&context.gpu().device, "sprite instances", context.instance_params_layout.clone())
        });
        instances.clear();
        let (draws, materials) = (io.read(self.draws), io.read(self.materials));
        let materials = materials.view();
        for (_, (draw, transform, values)) in draws.view().iter() {
            let material_key = draw.material.key();
            let Some(material) = materials.get(material_key).filter(|m| m.kind == ShaderKind::Sprite) else {
                continue;
            };
            let values = values.map_or(&[][..], |v| &v.0);
            let key = BatchKey { blended: material.blended(), shader: material.shader, material: material_key, mesh: () };
            let instance = SpriteRaw::new(draw, transform.map_or(Mat4::IDENTITY, |w| w.matrix()));
            instances.push(key, instance, |out| material.pack_instance(values, out));
        }
        instances.upload(context.gpu());
        if instances.batches().is_empty() {
            *io.write(self.pass) = Pass::default();
            return;
        }

        let mut bundle = context.bundle_encoder("sprites");
        bundle.set_bind_group(0, &frame.globals, &[]);
        bundle.set_vertex_buffer(0, instances.instance_buffer().slice(..));
        let mut current: Option<BatchKey<AssetKey, ()>> = None;
        for batch in instances.batches() {
            let key = batch.key;
            let material = materials.get(key.material).unwrap(); // the loop above skipped what's missing
            if current.is_none_or(|c| c.shader != key.shader) {
                bundle.set_bind_group(INSTANCE_PARAMS_GROUP, instances.segment(batch.segment), &[]);
            }
            if current.is_none_or(|c| c.material != key.material) {
                bundle.set_pipeline(&material.pipeline);
                bundle.set_bind_group(1, &material.bind_group, &[]);
            }
            current = Some(key);
            bundle.draw(0..6, batch.instances.clone()); // one quad per sprite
        }
        let bundle = bundle.finish(&wgpu::RenderBundleDescriptor { label: Some("sprites") });
        *io.write(self.pass) = Pass { bundle: Some(bundle), covers_target: false };
    }
}

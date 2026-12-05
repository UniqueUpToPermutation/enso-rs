//! [`MeshPass`]: the static mesh pass block.

use enso_asset::{AssetKey, ShaderKind};
use glam::Mat4;
use enso_block::{Block, In, Io, Out, Ports};
use enso_ecs::Assets;

use super::Vertex;
use crate::{
    MaterialBackend, MeshBackend, MeshQuery,
    frame::{FRAME, FrameInfo, MESH_PASS, Pass},
    instancing::{BatchKey, InstanceBatches, InstanceData},
};

/// Bind group of the per-instance parameter segment (`instances`).
const INSTANCE_PARAMS_GROUP: u32 = 2;

/// Matches the fixed part of `InstanceIn` in `prelude.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct InstanceRaw {
    model: [[f32; 4]; 4],
    color: [f32; 4],
    param_slot: u32,
}

impl InstanceData for InstanceRaw {
    fn set_param_slot(&mut self, slot: u32) {
        self.param_slot = slot;
    }
}

const VERTEX_ATTRIBUTES: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
    0 => Float32x3, // position
    1 => Float32x3, // normal
    2 => Float32x2, // uv
    3 => Float32x4, // tangent
];

const INSTANCE_ATTRIBUTES: [wgpu::VertexAttribute; 6] = wgpu::vertex_attr_array![
    4 => Float32x4, 5 => Float32x4, 6 => Float32x4, 7 => Float32x4, // model matrix columns
    8 => Float32x4, // color
    9 => Uint32,    // param_slot
];

/// The vertex buffers of `mesh` pipelines.
pub(crate) const VERTEX_BUFFERS: [Option<wgpu::VertexBufferLayout<'static>>; 2] = [
    Some(wgpu::VertexBufferLayout {
        array_stride: size_of::<Vertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &VERTEX_ATTRIBUTES,
    }),
    Some(wgpu::VertexBufferLayout {
        array_stride: size_of::<InstanceRaw>() as u64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &INSTANCE_ATTRIBUTES,
    }),
];

/// Draws the scene's solid 3D objects (meshes that don't bend).
///
/// Draws the scene's [`MeshDraw`](super::MeshDraw)s: instanced, batched by
/// material and mesh (opaque first), recorded into a render bundle for
/// [`Compose`](crate::Compose) (output `pass`, tag [`MESH_PASS`]). Draws
/// whose mesh or material has no backend yet, or whose material isn't of
/// kind `mesh`, are skipped.
#[derive(Ports, Default)]
pub struct MeshPass {
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input]
    pub draws: In<MeshQuery>,
    #[input]
    pub meshes: In<Assets<MeshBackend>>,
    #[input]
    pub materials: In<Assets<MaterialBackend>>,
    #[output(provides = MESH_PASS)]
    pub pass: Out<Pass>,
    /// This frame's instances (buffers reused from frame to frame).
    #[state]
    instances: Option<InstanceBatches<AssetKey, AssetKey, InstanceRaw>>,
}

impl Block for MeshPass {
    fn process(&mut self, io: &Io) {
        let frame = io.read(self.frame);
        let Some(frame) = &*frame else {
            *io.write(self.pass) = Pass::default();
            return;
        };
        let context = &frame.context;
        let instances = self.instances.get_or_insert_with(|| {
            InstanceBatches::new(&context.gpu().device, "static mesh instances", context.instance_params_layout.clone())
        });
        instances.clear();
        let (draws, meshes, materials) = (io.read(self.draws), io.read(self.meshes), io.read(self.materials));
        let (meshes, materials) = (meshes.view(), materials.view());
        for (_, (draw, transform, values)) in draws.view().iter() {
            let (mesh_key, material_key) = (draw.mesh.key(), draw.material.key());
            let Some(material) = materials.get(material_key).filter(|m| m.kind == ShaderKind::Mesh) else { continue };
            if !meshes.get(mesh_key).is_some_and(|m| !m.skinned) {
                continue;
            }
            let values = values.map_or(&[][..], |v| &v.0);
            let key =
                BatchKey { blended: material.blended(), shader: material.shader, material: material_key, mesh: mesh_key };
            let instance = InstanceRaw {
                model: transform.map_or(Mat4::IDENTITY, |w| w.matrix()).to_cols_array_2d(),
                color: draw.color.to_array(),
                param_slot: 0, // assigned in upload
            };
            instances.push(key, instance, |out| material.pack_instance(values, out));
        }
        instances.upload(context.gpu());
        if instances.batches().is_empty() {
            *io.write(self.pass) = Pass::default();
            return;
        }

        let mut bundle = context.bundle_encoder("static meshes");
        bundle.set_bind_group(0, &frame.globals, &[]);
        bundle.set_vertex_buffer(1, instances.instance_buffer().slice(..));
        let mut current: Option<BatchKey<AssetKey, AssetKey>> = None;
        for batch in instances.batches() {
            let key = batch.key;
            // Lookups can't fail: the loop above skipped what's missing,
            // and the world doesn't change during the step.
            let (material, mesh) = (&materials.get(key.material).unwrap(), meshes.get(key.mesh).unwrap());
            if current.is_none_or(|c| c.shader != key.shader) {
                bundle.set_bind_group(INSTANCE_PARAMS_GROUP, instances.segment(batch.segment), &[]);
            }
            if current.is_none_or(|c| c.material != key.material) {
                bundle.set_pipeline(&material.pipeline);
                bundle.set_bind_group(1, &material.bind_group, &[]);
            }
            if current.is_none_or(|c| c.mesh != key.mesh) {
                bundle.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
                bundle.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            }
            current = Some(key);
            bundle.draw_indexed(0..mesh.index_count, 0, batch.instances.clone());
        }
        let bundle = bundle.finish(&wgpu::RenderBundleDescriptor { label: Some("static meshes") });
        *io.write(self.pass) = Pass { bundle: Some(bundle), covers_target: false };
    }
}

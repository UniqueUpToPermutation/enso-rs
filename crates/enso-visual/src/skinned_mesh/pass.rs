//! [`SkinnedPass`]: the skinned mesh pass block.

use enso_asset::{AssetKey, ShaderKind};
use enso_block::{Block, In, Io, Out, Ports};
use enso_ecs::Assets;
use glam::Mat4;

use super::SkinnedVertex;
use crate::{
    Gpu, MaterialBackend, MeshBackend, SkeletonBackend, SkinnedQuery,
    frame::{FRAME, FrameInfo, Pass, SKINNED_PASS},
    instancing::{BatchKey, InstanceBatches, InstanceData},
};

/// Bind group of the joint matrices.
const JOINTS_GROUP: u32 = 2;
/// Bind group of the per-instance parameter segment (`instances`).
const INSTANCE_PARAMS_GROUP: u32 = 3;

/// Matches the fixed part of `InstanceIn` in `prelude.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct InstanceRaw {
    model: [[f32; 4]; 4],
    color: [f32; 4],
    joint_offset: u32,
    param_slot: u32,
}

impl InstanceData for InstanceRaw {
    fn set_param_slot(&mut self, slot: u32) {
        self.param_slot = slot;
    }
}

const VERTEX_ATTRIBUTES: [wgpu::VertexAttribute; 6] = wgpu::vertex_attr_array![
    0 => Float32x3, // position
    1 => Float32x3, // normal
    2 => Float32x2, // uv
    3 => Float32x4, // tangent
    4 => Uint16x4,  // joints (vec4<u32> in WGSL)
    5 => Float32x4, // weights
];

const INSTANCE_ATTRIBUTES: [wgpu::VertexAttribute; 7] = wgpu::vertex_attr_array![
    6 => Float32x4, 7 => Float32x4, 8 => Float32x4, 9 => Float32x4, // model matrix columns
    10 => Float32x4, // color
    11 => Uint32,    // joint_offset
    12 => Uint32,    // param_slot
];

/// The vertex buffers of `skinned` pipelines.
pub(crate) const VERTEX_BUFFERS: [Option<wgpu::VertexBufferLayout<'static>>; 2] = [
    Some(wgpu::VertexBufferLayout {
        array_stride: size_of::<SkinnedVertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &VERTEX_ATTRIBUTES,
    }),
    Some(wgpu::VertexBufferLayout {
        array_stride: size_of::<InstanceRaw>() as u64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &INSTANCE_ATTRIBUTES,
    }),
];

/// All instances' skinning matrices for one frame, in a storage buffer.
struct JointBuffer {
    layout: wgpu::BindGroupLayout,
    buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    /// In matrices.
    capacity: usize,
}

impl JointBuffer {
    fn new(device: &wgpu::Device, layout: wgpu::BindGroupLayout) -> Self {
        let capacity = 256;
        let (buffer, bind_group) = Self::create(device, &layout, capacity);
        Self { layout, buffer, bind_group, capacity }
    }

    fn create(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, capacity: usize) -> (wgpu::Buffer, wgpu::BindGroup) {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("skinned joint matrices"),
            size: (capacity * size_of::<Mat4>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("skinned joint matrices"),
            layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() }],
        });
        (buffer, bind_group)
    }

    fn upload(&mut self, gpu: &Gpu, matrices: &[Mat4]) {
        if matrices.is_empty() {
            return;
        }
        if matrices.len() > self.capacity {
            // The bind group points at the old buffer, so it is rebuilt too.
            self.capacity = matrices.len().next_power_of_two();
            (self.buffer, self.bind_group) = Self::create(&gpu.device, &self.layout, self.capacity);
        }
        gpu.queue.write_buffer(&self.buffer, 0, bytemuck::cast_slice(matrices));
    }
}

/// What the pass keeps from frame to frame: buffers and scratch space.
struct Buffers {
    instances: InstanceBatches<AssetKey, AssetKey, InstanceRaw>,
    joints: JointBuffer,
    joint_matrices: Vec<Mat4>,
    model_space: Vec<Mat4>,
}

/// Draws the scene's bending 3D objects: meshes with a skeleton, posed
/// by the game (tentacles, characters).
///
/// Draws the scene's [`SkinnedDraw`](super::SkinnedDraw)s in their
/// [`Pose`](crate::Pose)s: each draw's skinning matrices computed here
/// (one per joint) and uploaded together, then instanced and batched like
/// [`MeshPass`](crate::MeshPass). Output `pass` (tag [`SKINNED_PASS`]).
/// Draws missing a backend, or whose material isn't of kind `skinned`, are
/// skipped.
#[derive(Ports, Default)]
pub struct SkinnedPass {
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input]
    pub draws: In<SkinnedQuery>,
    #[input]
    pub meshes: In<Assets<MeshBackend>>,
    #[input]
    pub skeletons: In<Assets<SkeletonBackend>>,
    #[input]
    pub materials: In<Assets<MaterialBackend>>,
    #[output(provides = SKINNED_PASS)]
    pub pass: Out<Pass>,
    #[state]
    buffers: Option<Buffers>,
}

impl Block for SkinnedPass {
    fn process(&mut self, io: &Io) {
        let frame = io.read(self.frame);
        let Some(frame) = &*frame else {
            *io.write(self.pass) = Pass::default();
            return;
        };
        let context = &frame.context;
        let b = self.buffers.get_or_insert_with(|| {
            let device = &context.gpu().device;
            Buffers {
                instances: InstanceBatches::new(device, "skinned mesh instances", context.instance_params_layout.clone()),
                joints: JointBuffer::new(device, context.joints_layout.clone()),
                joint_matrices: Vec::new(),
                model_space: Vec::new(),
            }
        });
        b.instances.clear();
        b.joint_matrices.clear();

        let (draws, meshes, skeletons, materials) =
            (io.read(self.draws), io.read(self.meshes), io.read(self.skeletons), io.read(self.materials));
        let (meshes, skeletons, materials) = (meshes.view(), skeletons.view(), materials.view());
        for (_, (draw, transform, pose, values)) in draws.view().iter() {
            let (mesh_key, material_key) = (draw.mesh.key(), draw.material.key());
            let Some(material) = materials.get(material_key).filter(|m| m.kind == ShaderKind::Skinned) else {
                continue;
            };
            let Some(skeleton) = skeletons.get(draw.skeleton.key()) else { continue };
            if !meshes.get(mesh_key).is_some_and(|m| m.skinned) {
                continue;
            }

            let joint_offset = b.joint_matrices.len() as u32;
            let pose = pose.map_or(&[][..], |p| p.joints());
            skeleton.skeleton.skinning_matrices(pose, &mut b.model_space, &mut b.joint_matrices);
            let values = values.map_or(&[][..], |v| &v.0);
            let key =
                BatchKey { blended: material.blended(), shader: material.shader, material: material_key, mesh: mesh_key };
            let instance = InstanceRaw {
                model: transform.map_or(Mat4::IDENTITY, |w| w.matrix()).to_cols_array_2d(),
                color: draw.color.to_array(),
                joint_offset,
                param_slot: 0, // assigned in upload
            };
            b.instances.push(key, instance, |out| material.pack_instance(values, out));
        }
        b.instances.upload(context.gpu());
        b.joints.upload(context.gpu(), &b.joint_matrices);
        if b.instances.batches().is_empty() {
            *io.write(self.pass) = Pass::default();
            return;
        }

        let mut bundle = context.bundle_encoder("skinned meshes");
        bundle.set_bind_group(0, &frame.globals, &[]);
        bundle.set_bind_group(JOINTS_GROUP, &b.joints.bind_group, &[]);
        bundle.set_vertex_buffer(1, b.instances.instance_buffer().slice(..));
        let mut current: Option<BatchKey<AssetKey, AssetKey>> = None;
        for batch in b.instances.batches() {
            let key = batch.key;
            // Lookups can't fail: the loop above skipped what's missing.
            let (material, mesh) = (materials.get(key.material).unwrap(), meshes.get(key.mesh).unwrap());
            if current.is_none_or(|c| c.shader != key.shader) {
                bundle.set_bind_group(INSTANCE_PARAMS_GROUP, b.instances.segment(batch.segment), &[]);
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
        let bundle = bundle.finish(&wgpu::RenderBundleDescriptor { label: Some("skinned meshes") });
        *io.write(self.pass) = Pass { bundle: Some(bundle), covers_target: false };
    }
}

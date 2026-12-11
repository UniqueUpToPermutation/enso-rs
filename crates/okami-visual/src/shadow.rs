//! Shadows: a directional light's shadow map, cleared by
//! [`Frame`](crate::Frame), drawn by each kind that casts shadows (its
//! renderer's shadow sub-block: [`MeshShadow`](crate::static_mesh::MeshShadow),
//! [`SkinnedShadow`](crate::skinned_mesh::SkinnedShadow)) before the main
//! pass, and read by every lit shader through `okami_shadow` (group 0,
//! [`GLOBALS_WGSL`](crate::GLOBALS_WGSL)).
//!
//! The light that casts them is the first directional [`Light`] with
//! `shadows` on. Its camera is orthographic, looking along the light, over a
//! box `shadow_extent` each way from the scene camera's target, snapped to
//! whole texels so the shadows don't shimmer as the camera moves.

use glam::{Mat4, Vec3, camera};
use crate::{Light, Variant, draws::DrawList, frame::FrameInfo};

/// The shadow map's size, in texels each way.
pub const SHADOW_MAP_SIZE: u32 = 2048;

/// The shadow map's format.
pub(crate) const SHADOW_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// The shadow variant's depth bias: mostly by slope (a surface the light
/// grazes needs most); the shader subtracts [`ShadowUniform::bias`] too.
pub(crate) const DEPTH_BIAS: wgpu::DepthBiasState = wgpu::DepthBiasState { constant: 0, slope_scale: 2.0, clamp: 0.0 };

/// CPU mirror of `OkamiShadow` in [`GLOBALS_WGSL`](crate::GLOBALS_WGSL).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct ShadowUniform {
    pub view_proj: [[f32; 4]; 4],
    pub texel: f32,
    pub bias: f32,
    pub _pad: [f32; 2],
}

impl ShadowUniform {
    pub(crate) fn new(view_proj: Mat4) -> Self {
        Self { view_proj: view_proj.to_cols_array_2d(), texel: 1.0 / SHADOW_MAP_SIZE as f32, bias: 0.0005, _pad: [0.0; 2] }
    }
}

/// The casting `light`'s camera, placed by its world transform `world`,
/// over the box around `center`: its view, and view-projection (depth
/// 0..1, wgpu's).
pub(crate) fn light_camera(light: &Light, world: Mat4, center: Vec3) -> (Mat4, Mat4) {
    let direction = Light::direction(world);
    let extent = light.shadow_extent.max(0.01);
    // Far enough back that the whole box is in front of it.
    let eye = center - direction * extent * 2.0;
    let up = if direction.y.abs() > 0.99 { Vec3::Z } else { Vec3::Y };
    let view = camera::rh::view::look_at_mat4(eye, center, up);
    // wgpu's clip space: DirectX's (depth 0..1), as `Camera::projection`.
    let projection = camera::rh::proj::directx::orthographic(-extent, extent, -extent, extent, 0.0, extent * 4.0);
    // Snap to whole texels: the world's origin lands on a texel corner, so
    // moving the box slides the map by whole texels (no shimmering edges).
    let origin = (projection * view).project_point3(Vec3::ZERO);
    let half = SHADOW_MAP_SIZE as f32 / 2.0;
    let snap = |v: f32| ((v * half).round() - v * half) / half;
    let projection = Mat4::from_translation(Vec3::new(snap(origin.x), snap(origin.y), 0.0)) * projection;
    (view, projection * view)
}

/// The shadow map to draw into this frame, made (and cleared) by
/// [`Frame`](crate::Frame) when a light casts shadows.
#[derive(Clone, Debug)]
pub struct ShadowTarget {
    pub(crate) view: wgpu::TextureView,
    /// Group 0 through the light's camera (with a stand-in shadow map: the
    /// real one is being drawn).
    pub(crate) globals: wgpu::BindGroup,
}

/// Draw `list` into this frame's shadow map, if it has one: one depth-only
/// render pass through the light's camera, the list replayed as
/// [`Variant::Shadow`], submitted. The map was cleared by `Frame`, so every
/// kind's shadow block adds to it, in any order. Whether it drew.
pub(crate) fn draw_shadow(frame: &FrameInfo, list: &DrawList, label: &str) -> bool {
    let Some(shadow) = &frame.shadow else { return false };
    if list.is_empty() {
        return true;
    }
    let gpu = frame.context.gpu();
    let mut encoder = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(label) });
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &shadow.view,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_bind_group(0, &shadow.globals, &[]);
        list.replay(&mut pass, Variant::Shadow);
    }
    gpu.queue.submit([encoder.finish()]);
    true
}

/// Clear the shadow map (depth 1: nothing in the way) before the kinds draw
/// into it.
pub(crate) fn clear_shadow(gpu: &crate::Gpu, view: &wgpu::TextureView) {
    let mut encoder =
        gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("okami shadow clear") });
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("okami shadow clear"),
        color_attachments: &[],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view,
            depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
            stencil_ops: None,
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    gpu.queue.submit([encoder.finish()]);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The light's camera sees the box around the target: its centre in
    /// the middle of the map, its corners inside, depth increasing along
    /// the light.
    #[test]
    fn the_light_camera_covers_the_box() {
        let light = Light::directional(Vec3::ONE, 1.0).with_shadows(5.0);
        // -Z turned to point down and forward.
        let world = Mat4::from_rotation_x(-1.0);
        let center = Vec3::new(1.0, 0.0, -2.0);
        let (_, view_proj) = light_camera(&light, world, center);
        let middle = view_proj.project_point3(center);
        assert!(middle.x.abs() < 2.0 / SHADOW_MAP_SIZE as f32 && middle.y.abs() < 2.0 / SHADOW_MAP_SIZE as f32, "{middle}");
        for corner in [Vec3::new(4.0, 0.0, 0.0), Vec3::new(-4.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 4.0)] {
            let p = view_proj.project_point3(center + corner);
            assert!(p.x.abs() <= 1.0 && p.y.abs() <= 1.0 && (0.0..=1.0).contains(&p.z), "{corner}: {p}");
        }
        let along = Light::direction(world);
        let near = view_proj.project_point3(center - along).z;
        let far = view_proj.project_point3(center + along).z;
        assert!(near < far, "further along the light is deeper");
    }
}

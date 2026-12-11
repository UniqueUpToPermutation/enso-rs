//! [`MainPass`]: the picture, into the target.

use okami_block::{Block, In, Io, Ports};

use crate::{
    Variant,
    draws::{DEBUG_DRAWS, DrawList, MESH_DRAWS, SKINNED_DRAWS, SKY_DRAWS, SPRITE_DRAWS, TEXT_DRAWS},
    frame::{FRAME, FrameInfo},
    target::{FrameTarget, TARGET},
};

/// Draws the picture and shows it: the last block of every frame.
///
/// Last in Parallel: one render pass into the target, through the
/// scene's camera (the frame's globals at group 0), drawing each kind's
/// prepared draws in draw order (sky, meshes, skinned meshes, sprites,
/// text: blended ones land on top; then debug drawing), then submits and, for a window,
/// presents. Kinds not linked (an example testing one) draw nothing.
///
/// When the sky covers the target, its pixels replace whatever was there,
/// so the target isn't cleared first (the fastest load op on every GPU).
#[derive(Ports, Default)]
pub struct MainPass {
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input(requests = TARGET)]
    pub target: In<Option<FrameTarget>>,
    #[input(requests = SKY_DRAWS)]
    pub sky: In<DrawList>,
    #[input(requests = MESH_DRAWS)]
    pub meshes: In<DrawList>,
    #[input(requests = SKINNED_DRAWS)]
    pub skinned: In<DrawList>,
    #[input(requests = SPRITE_DRAWS)]
    pub sprites: In<DrawList>,
    #[input(requests = TEXT_DRAWS)]
    pub texts: In<DrawList>,
    /// Debug drawing: last, over everything.
    #[input(requests = DEBUG_DRAWS)]
    pub debug: In<DrawList>,
    /// The shared depth buffer, remade when the target's size changes.
    #[state]
    depth: Option<((u32, u32), wgpu::TextureView)>,
}

impl Block for MainPass {
    fn process(&mut self, io: &Io) {
        let (frame, target) = (io.read(self.frame), io.read(self.target));
        let (Some(frame), Some(target)) = (&*frame, &*target) else { return };
        let gpu = frame.context.gpu();

        let size = (target.width.max(1), target.height.max(1));
        if self.depth.as_ref().is_none_or(|(s, _)| *s != size) {
            let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("okami depth"),
                size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: frame.context.depth_format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            self.depth = Some((size, texture.create_view(&Default::default())));
        }
        let depth = &self.depth.as_ref().expect("made above").1;

        let lists = [self.sky, self.meshes, self.skinned, self.sprites, self.texts, self.debug].map(|list| io.read(list));
        let color_load = if lists[0].covers_target {
            // SAFETY: the sky draws first, as a fullscreen triangle with
            // REPLACE blending, from a shader without `discard`, so every
            // pixel is written before anything reads, blends with or stores it.
            wgpu::LoadOp::DontCare(unsafe { wgpu::LoadOpDontCare::enabled() })
        } else {
            let c = frame.clear_color.as_dvec4();
            wgpu::LoadOp::Clear(wgpu::Color { r: c.x, g: c.y, b: c.z, a: c.w })
        };

        let mut encoder =
            gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("okami frame") });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("okami main pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: color_load, store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            for list in lists.iter().filter(|list| !list.is_empty()) {
                pass.set_bind_group(0, &frame.globals, &[]);
                list.replay(&mut pass, Variant::Main);
            }
        }
        gpu.queue.submit([encoder.finish()]);

        if let Some(texture) = target.present.lock().unwrap_or_else(|p| p.into_inner()).take() {
            gpu.queue.present(texture);
        }
    }
}

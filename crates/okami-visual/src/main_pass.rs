//! [`MainPass`]: the picture, into the HDR image.

use okami_block::{Block, In, Io, Out, Ports, Tag};

use crate::{
    Variant,
    draws::{DEBUG_DRAWS, DrawList, MESH_DRAWS, SKINNED_DRAWS, SKY_DRAWS, SPRITE_DRAWS, TEXT_DRAWS},
    frame::{FRAME, FrameInfo},
    target::{FrameTarget, TARGET},
};

/// The tag of [`MainPass`]'s output: the frame drawn in HDR.
pub const HDR: Tag<Option<HdrImage>> = Tag::named("okami_visual::render::hdr");

/// The frame as the main pass drew it: linear light in
/// [`HDR_FORMAT`](crate::HDR_FORMAT), the target's size. `None` when
/// nothing was drawn.
#[derive(Clone, Debug)]
pub struct HdrImage {
    pub(crate) view: wgpu::TextureView,
    /// Changes whenever the image is made again (a new size), so a reader
    /// knows to bind it again.
    pub(crate) generation: u64,
}

/// Draws the picture: every kind's draws, in HDR.
///
/// In Parallel, once the prep blocks are done: one render pass into an HDR
/// image of its own (the target's size), through the scene's camera (the
/// frame's globals at group 0), drawing each kind's prepared draws in
/// draw order (sky, meshes, skinned meshes, sprites, text: blended ones
/// land on top; then debug drawing), and submits. Output `hdr` (tag
/// [`HDR`]): [`TonemapPass`](crate::TonemapPass) brings it to the target.
/// Kinds not linked (an example testing one) draw nothing.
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
    /// Each kind's shadows, drawn into the shadow map: shaders read it,
    /// so it's drawn first.
    #[input(requests = crate::static_mesh::MESH_SHADOW)]
    pub mesh_shadow: In<bool>,
    #[input(requests = crate::skinned_mesh::SKINNED_SHADOW)]
    pub skinned_shadow: In<bool>,
    #[output(provides = HDR)]
    pub hdr: Out<Option<HdrImage>>,
    /// The shared depth buffer, remade when the target's size changes.
    #[state]
    depth: Option<((u32, u32), wgpu::TextureView)>,
    /// The HDR image, remade with the depth buffer.
    #[state]
    image: Option<HdrImage>,
}

impl Block for MainPass {
    fn process(&mut self, io: &Io) {
        let (frame, target) = (io.read(self.frame), io.read(self.target));
        let (Some(frame), Some(target)) = (&*frame, &*target) else {
            *io.write(self.hdr) = None;
            return;
        };
        let gpu = frame.context.gpu();

        let size = (target.width.max(1), target.height.max(1));
        if self.depth.as_ref().is_none_or(|(s, _)| *s != size) {
            let texture = |label, format, usage| {
                gpu.device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: Some(label),
                        size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format,
                        usage,
                        view_formats: &[],
                    })
                    .create_view(&Default::default())
            };
            let depth = texture("okami depth", frame.context.depth_format, wgpu::TextureUsages::RENDER_ATTACHMENT);
            self.depth = Some((size, depth));
            let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
            let generation = self.image.as_ref().map_or(0, |image| image.generation + 1);
            self.image = Some(HdrImage { view: texture("okami hdr", frame.context.color_format, usage), generation });
        }
        let depth = &self.depth.as_ref().expect("made above").1;
        let image = self.image.as_ref().expect("made with the depth buffer");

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
                    view: &image.view,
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
        *io.write(self.hdr) = Some(image.clone());
    }
}

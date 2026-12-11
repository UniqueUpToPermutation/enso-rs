//! [`DrawList`]: a kind's draws this frame, prepared once by its prep block
//! ([`MeshPrep`](crate::MeshPrep), ...) for every pass that draws it
//! (design/render-passes.md §2).
//!
//! A list is what a render bundle would record, kept as commands instead:
//! the pipelines, bind groups, buffers and draw calls, in order. A pass
//! binds its own globals (its camera) at group 0, then replays the list
//! into its render pass as one [`Variant`] of every material's shader.
//! Nothing in a list depends on a camera: instances carry object → world
//! matrices.

use std::{ops::Range, sync::Arc};

use okami_block::Tag;
use okami_ecs::Entity;

use crate::{Variant, backend::Pipelines};

/// What an instance's `entity` holds (and the ID pass writes) for `entity`:
/// its index + 1, so 0 is nothing. Generations stay out of shaders.
pub(crate) fn entity_id(entity: Entity) -> u32 {
    entity.index().wrapping_add(1)
}

/// The tags of the prep blocks' outputs, in draw order: the passes
/// request each.
pub const SKY_DRAWS: Tag<DrawList> = Tag::named("okami_visual::render::draws::sky");
pub const MESH_DRAWS: Tag<DrawList> = Tag::named("okami_visual::render::draws::mesh");
pub const SKINNED_DRAWS: Tag<DrawList> = Tag::named("okami_visual::render::draws::skinned");
pub const SPRITE_DRAWS: Tag<DrawList> = Tag::named("okami_visual::render::draws::sprite");
pub const TEXT_DRAWS: Tag<DrawList> = Tag::named("okami_visual::render::draws::text");
/// The debug drawing's (design/debug-draw.md): the main pass draws it last.
pub const DEBUG_DRAWS: Tag<DrawList> = Tag::named("okami_visual::render::draws::debug");

/// One kind's draws this frame, as commands to replay in a pass. Empty:
/// nothing to draw. Its GPU objects are reference-counted handles, so a
/// list is cheap to hold.
#[derive(Clone, Debug, Default)]
pub struct DrawList {
    commands: Vec<Command>,
    /// It writes every pixel (an opaque sky that never `discard`s): the
    /// target needn't be cleared.
    pub(crate) covers_target: bool,
}

/// What a pass does, in order. Group 0 is never set: it's the pass's.
#[derive(Clone, Debug)]
enum Command {
    /// A material's pipelines from here on: the pass picks its variant.
    Pipeline(Arc<Pipelines>),
    /// A pipeline of the renderer's own (debug drawing): only the main
    /// pass draws with it.
    Fixed(wgpu::RenderPipeline),
    BindGroup { index: u32, group: wgpu::BindGroup },
    VertexBuffer { slot: u32, buffer: wgpu::Buffer },
    /// 32-bit indices.
    IndexBuffer { buffer: wgpu::Buffer },
    DrawIndexed { indices: Range<u32>, instances: Range<u32> },
    Draw { vertices: Range<u32>, instances: Range<u32> },
}

impl DrawList {
    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    /// Empty it for this frame's draws (keeping its memory).
    pub(crate) fn clear(&mut self) {
        self.commands.clear();
        self.covers_target = false;
    }

    /// Draw with a material's `pipelines` from here on.
    pub(crate) fn pipeline(&mut self, pipelines: &Arc<Pipelines>) {
        self.commands.push(Command::Pipeline(pipelines.clone()));
    }

    /// Draw with `pipeline` from here on, in the main pass only (other
    /// passes skip what follows, until the next pipeline).
    pub(crate) fn fixed_pipeline(&mut self, pipeline: &wgpu::RenderPipeline) {
        self.commands.push(Command::Fixed(pipeline.clone()));
    }

    /// Bind `group` at `index` (never 0: the pass's).
    pub(crate) fn bind_group(&mut self, index: u32, group: &wgpu::BindGroup) {
        debug_assert!(index != 0, "group 0 is the pass's globals");
        self.commands.push(Command::BindGroup { index, group: group.clone() });
    }

    pub(crate) fn vertex_buffer(&mut self, slot: u32, buffer: &wgpu::Buffer) {
        self.commands.push(Command::VertexBuffer { slot, buffer: buffer.clone() });
    }

    pub(crate) fn index_buffer(&mut self, buffer: &wgpu::Buffer) {
        self.commands.push(Command::IndexBuffer { buffer: buffer.clone() });
    }

    pub(crate) fn draw_indexed(&mut self, indices: Range<u32>, instances: Range<u32>) {
        self.commands.push(Command::DrawIndexed { indices, instances });
    }

    pub(crate) fn draw(&mut self, vertices: Range<u32>, instances: Range<u32>) {
        self.commands.push(Command::Draw { vertices, instances });
    }

    /// Replay it into `pass`, whose group 0 (the globals) is bound already,
    /// each material drawn as `variant`. A material without it (the sky's,
    /// for any but the main one) draws nothing.
    pub(crate) fn replay(&self, pass: &mut wgpu::RenderPass<'_>, variant: Variant) {
        let mut drawing = false;
        for command in &self.commands {
            match command {
                Command::Pipeline(pipelines) => {
                    let pipeline = pipelines.get(variant);
                    drawing = pipeline.is_some();
                    if let Some(pipeline) = pipeline {
                        pass.set_pipeline(pipeline);
                    }
                }
                Command::Fixed(pipeline) => {
                    drawing = variant == Variant::Main;
                    if drawing {
                        pass.set_pipeline(pipeline);
                    }
                }
                Command::DrawIndexed { .. } | Command::Draw { .. } if !drawing => {}
                Command::BindGroup { index, group } => pass.set_bind_group(*index, group, &[]),
                Command::VertexBuffer { slot, buffer } => pass.set_vertex_buffer(*slot, buffer.slice(..)),
                Command::IndexBuffer { buffer } => pass.set_index_buffer(buffer.slice(..), wgpu::IndexFormat::Uint32),
                Command::DrawIndexed { indices, instances } => pass.draw_indexed(indices.clone(), 0, instances.clone()),
                Command::Draw { vertices, instances } => pass.draw(vertices.clone(), instances.clone()),
            }
        }
    }
}

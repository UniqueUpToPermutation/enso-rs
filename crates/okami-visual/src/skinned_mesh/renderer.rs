//! [`SkinnedRenderer`]: the skinned kind as one block, a sub-block per pass
//! it takes part in.

use okami_block::{Block, Child, In, Io, LinkError, Linker, Out, Ports, Tag};

use super::SkinnedPrep;
use crate::{
    draws::DrawList,
    frame::{FRAME, FrameInfo},
    shadow::draw_shadow,
};

/// The tag of [`SkinnedShadow`]'s output: the main pass waits for it.
pub const SKINNED_SHADOW: Tag<bool> = Tag::named("okami_visual::render::shadow::skinned");

/// Draws the scene's bending 3D objects (meshes on a skeleton, in their current pose), once a frame, into every pass they take part in.
///
/// [`SkinnedPrep`] gets them ready (output `list`, tag
/// [`SKINNED_DRAWS`](crate::SKINNED_DRAWS), for the main and ID passes);
/// [`SkinnedShadow`] draws that list into the shadow map.
#[derive(Ports, Default)]
pub struct SkinnedRenderer {
    #[child(name = "prep", init = SkinnedPrep::default())]
    pub prep: Child<SkinnedPrep>,
    #[child(name = "shadow", init = SkinnedShadow::default())]
    pub shadow: Child<SkinnedShadow>,
}

impl Block for SkinnedRenderer {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.prep].list, l[self.shadow].list)
    }
}

/// Draws the skinned kind's shadows: its draws, depth only, through the
/// casting light, into the shadow map.
///
/// In Parallel, after [`SkinnedPrep`] (input `list`, linked by
/// [`SkinnedRenderer`]): when a light casts shadows, one render pass into the
/// map (cleared by `Frame`), the list replayed as the materials' shadow
/// variant (cut-outs and blended materials' clear parts let light
/// through), submitted. Output `drawn` (tag [`SKINNED_SHADOW`]).
#[derive(Ports, Default)]
pub struct SkinnedShadow {
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input]
    pub list: In<DrawList>,
    #[output(provides = SKINNED_SHADOW)]
    pub drawn: Out<bool>,
}

impl Block for SkinnedShadow {
    fn process(&mut self, io: &Io) {
        let frame = io.read(self.frame);
        let drawn = frame.as_ref().is_some_and(|frame| draw_shadow(frame, &io.read(self.list), "okami skinned shadow"));
        *io.write(self.drawn) = drawn;
    }
}

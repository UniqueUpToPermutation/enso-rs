//! [`SkyPrep`]: the sky's draw, for the main pass.

use enso_asset::ShaderKind;
use enso_block::{Block, In, Io, Out, Ports};
use enso_ecs::Assets;

use crate::{
    MaterialBackend,
    draws::{DrawList, SKY_DRAWS},
    frame::{FRAME, FrameInfo},
};

/// Gets the background ready: the sky behind everything, from its
/// material.
///
/// The scene's sky ([`Sky`](crate::Sky)), once its material has a backend
/// of kind `sky`: one fullscreen triangle. Output `list` (tag
/// [`SKY_DRAWS`]); it covers the target unless the shader `discard`s.
#[derive(Ports, Default)]
pub struct SkyPrep {
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input]
    pub materials: In<Assets<MaterialBackend>>,
    #[output(provides = SKY_DRAWS)]
    pub list: Out<DrawList>,
}

impl Block for SkyPrep {
    fn process(&mut self, io: &Io) {
        let mut list = io.write(self.list);
        list.clear();
        let frame = io.read(self.frame);
        let materials = io.read(self.materials);
        let materials = materials.view();
        let sky = frame.as_ref().and_then(|frame| frame.sky);
        let material = sky
            .and_then(|key| Some((key, materials.get(key)?)))
            .filter(|(_, material)| material.kind == ShaderKind::Sky);
        let Some((key, material)) = material else { return };
        list.pipeline(key, &material.pipeline);
        list.bind_group(1, &material.bind_group);
        list.draw(0..3, 0..1);
        list.covers_target = !material.discards;
    }
}

//! [`SkyPass`]: the sky pass block.

use enso_asset::ShaderKind;
use enso_block::{Block, In, Io, Out, Ports};
use enso_ecs::Assets;

use crate::{
    MaterialBackend,
    frame::{FRAME, FrameInfo, Pass, SKY_PASS},
};

/// Draws the background: the sky behind everything, from its material.
///
/// Draws the scene's sky ([`RenderSceneGlobals::sky`](crate::RenderSceneGlobals::sky)),
/// once its material has a backend of kind `sky`: one fullscreen triangle.
/// Output `pass` (tag [`SKY_PASS`]); it covers the target unless the
/// shader `discard`s.
#[derive(Ports, Default)]
pub struct SkyPass {
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input]
    pub materials: In<Assets<MaterialBackend>>,
    #[output(provides = SKY_PASS)]
    pub pass: Out<Pass>,
}

impl Block for SkyPass {
    fn process(&mut self, io: &Io) {
        let frame = io.read(self.frame);
        let materials = io.read(self.materials);
        let materials = materials.view();
        let material = frame
            .as_ref()
            .and_then(|frame| Some((frame, materials.get(frame.sky?)?)))
            .filter(|(_, material)| material.kind == ShaderKind::Sky);
        let Some((frame, material)) = material else {
            *io.write(self.pass) = Pass::default();
            return;
        };
        let mut bundle = frame.context.bundle_encoder("sky");
        bundle.set_pipeline(&material.pipeline);
        bundle.set_bind_group(0, &frame.globals, &[]);
        bundle.set_bind_group(1, &material.bind_group, &[]);
        bundle.draw(0..3, 0..1);
        let bundle = bundle.finish(&wgpu::RenderBundleDescriptor { label: Some("sky") });
        *io.write(self.pass) = Pass { bundle: Some(bundle), covers_target: !material.discards };
    }
}

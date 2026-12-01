//! Rendering in a running engine: the **`render` workstream** (a thread of
//! its own) and the `render` engine module that adds it. Register it with
//! [`register`](crate::register).
//!
//! ```toml
//! [modules.render]
//! rate = 60                    # frames per second
//! vsync = true                 # wait for the display (no tearing; may add up to a frame of latency)
//! clear_color = [0.0, 0.0, 0.0] # linear RGB behind everything
//! ```
//!
//! ```text
//!  startup workstream (entry thread, once)          render thread
//!  ───────────────────────────────────────          ─────────────
//!  winit: OpenWindow ── WINDOW ──▶ render: OpenGpu
//!                                  surface, GPU ── mail, tag SURFACE ──▶ Work: Render
//!
//!  a sim (any workstream) ── RenderWorld, tag WORLD ──▶ Begin: AwaitMail (waits; at most a frame)
//!                         ◀── the replaced world, tag DRAWN ──┘   │ newest world (LATEST_WORLD)
//!                                                                 ▼
//!                                                    Work: Render: resize if needed, render, present
//!                                                    End: Repeat
//! ```
//!
//! - **The window comes from another module** (enso-ui's `winit`): this
//!   module's startup block ([`OpenGpu`]) requests the
//!   [`enso_engine::window::WINDOW`] tag. No window (no window module, or
//!   it couldn't open one): the block fails, and the engine doesn't run.
//! - **The surface and the GPU are made in the startup workstream**, on
//!   the program's entry thread, which runs the window's event loop (on
//!   macOS, surfaces must be made on the main thread). No usable GPU is a
//!   startup failure too. They reach the render thread by mail, tagged
//!   [`SURFACE`]; the render thread starts only after startup.
//! - **It steps when a world arrives** (blocks.md decision 27): a sim
//!   mails its `RenderWorld` through an outbox requesting [`WORLD`] and
//!   runs its next step while this one draws. The Begin phase
//!   ([`AwaitMail`]) waits for it, but at most a frame (`1 / rate`), so
//!   without a sim (or while it's slow) it redraws the last world (at
//!   first an empty one in `clear_color`) at `rate`. When a newer world
//!   replaces one, the old one is mailed back to whoever provides
//!   [`DRAWN`], for the sim to refill (two worlds circulate; nothing
//!   allocates per frame).
//! - GPU errors are logged, never a panic (wgpu's default is to panic).

use std::{sync::Arc, time::Duration};

use enso_block::{AwaitMail, Block, In, Inbox, Io, Outbox, Phased, Ports, Repeat, Tag, Workstream};
use enso_engine::{
    Configure, Module, ModuleError, Registry, Schedule,
    window::{NativeWindow, WINDOW, WindowPort},
};
use glam::Vec4;
use serde::Deserialize;

use crate::{Gpu, RenderTarget, RenderWorld, Renderer, WgpuRenderer};

/// The label of the workstream the `render` module adds.
pub const WORKSTREAM: &str = "render";

/// The tag of the render workstream's inbox for worlds to draw: a sim's
/// outbox requests it.
pub const WORLD: Tag<RenderWorld> = Tag::named("enso_visual::render::world");

/// The newest world, inside the render workstream (Begin → Work).
pub const LATEST_WORLD: Tag<Option<RenderWorld>> = Tag::named("enso_visual::render::latest_world");

/// The tag a sim's inbox provides to get drawn worlds back, to refill.
pub const DRAWN: Tag<RenderWorld> = Tag::named("enso_visual::render::drawn");

/// Make the `render` module available to `config/engine.toml`.
pub fn register(registry: &mut Registry) {
    registry.add("render", |settings| Ok(Box::new(RenderModule::new(settings.parse()?))));
}

/// `[modules.render]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct RenderSettings {
    /// Frames per second while no world arrives (a world steps it at
    /// once); also the longest it waits for one.
    pub rate: f64,
    /// Wait for the display's refresh: no tearing, but up to a frame more
    /// latency. Off: present at once.
    pub vsync: bool,
    /// Linear RGB, behind everything.
    pub clear_color: [f32; 3],
}

impl Default for RenderSettings {
    fn default() -> Self {
        Self { rate: 60.0, vsync: true, clear_color: [0.0; 3] }
    }
}

/// The tag of the render workstream's inbox for [`WindowSurface`]s.
pub const SURFACE: Tag<WindowSurface> = Tag::named("enso_visual::render::surface");

/// A window's surface and the GPU that presents to it, made at startup
/// and mailed to the render thread. `Clone` (a mailbox message must be):
/// everything in it is shared.
#[derive(Clone)]
pub struct WindowSurface {
    pub gpu: Gpu,
    pub surface: Arc<wgpu::Surface<'static>>,
    /// Already applied to the surface.
    pub config: wgpu::SurfaceConfiguration,
    pub window: Arc<dyn NativeWindow>,
}

/// The `render` module's startup block: takes the window (tag
/// [`WINDOW`]), makes its surface, opens a GPU that can present to it and
/// configures the surface, then mails it all to the render workstream (tag
/// [`SURFACE`]). Fails without a window or a usable GPU.
#[derive(Ports)]
pub struct OpenGpu {
    vsync: bool,
    #[input(requests = WINDOW)]
    pub window: In<WindowPort>,
    #[outbox(requests = SURFACE)]
    pub surface: Outbox<WindowSurface>,
}

impl OpenGpu {
    pub fn new(settings: &RenderSettings) -> Self {
        Self { vsync: settings.vsync, window: In::default(), surface: Outbox::default() }
    }
}

impl Block for OpenGpu {
    fn process(&mut self, io: &Io) {
        let Some(window) = io.read(self.window).clone() else {
            io.fail("no window to draw into: add a window module (winit) to engine.modules");
            return;
        };
        match open_surface(window, self.vsync) {
            Ok(surface) => io.send(self.surface, surface),
            Err(err) => io.fail(err),
        }
    }
}

/// Make `window`'s surface, open a GPU that can present to it (blocks
/// once, at startup) and configure the surface.
fn open_surface(window: Arc<dyn NativeWindow>, vsync: bool) -> Result<WindowSurface, String> {
    let instance = Gpu::create_instance();
    let surface = instance.create_surface(window.clone()).map_err(|e| format!("can't make a surface for the window: {e}"))?;
    let gpu = Gpu::new_blocking(instance, Some(&surface)).map_err(|e| e.to_string())?;
    gpu.device.on_uncaptured_error(Arc::new(|err| log::error!("render: GPU error: {err}")));

    let (width, height) = window.size();
    let mut config = surface
        .get_default_config(&gpu.adapter, width.max(1), height.max(1))
        .ok_or("the GPU can't present to this window")?;
    // Prefer an sRGB format so colours are gamma-correct.
    let caps = surface.get_capabilities(&gpu.adapter);
    if let Some(srgb) = caps.formats.iter().copied().find(|f| f.is_srgb()) {
        config.format = srgb;
    }
    config.present_mode = if vsync { wgpu::PresentMode::AutoVsync } else { wgpu::PresentMode::AutoNoVsync };
    surface.configure(&gpu.device, &config);
    log::info!("render: drawing into the window ({width}x{height} px, {:?})", config.format);
    Ok(WindowSurface { gpu, surface: Arc::new(surface), config, window })
}

/// The `render` workstream's Work phase: owns the renderer and draws the
/// newest world every step.
#[derive(Ports)]
pub struct Render {
    /// A window to draw into, from the startup workstream.
    #[inbox(capacity = 2, provides = SURFACE)]
    pub surface: Inbox<WindowSurface>,
    /// The newest world, from the Begin phase (`None` until one came).
    #[input(requests = LATEST_WORLD)]
    pub world: In<Option<RenderWorld>>,
    /// Drawn until a world comes: empty, in the settings' clear colour.
    empty: RenderWorld,
    output: Option<WindowOutput>,
}

impl Render {
    pub fn new(settings: &RenderSettings) -> Self {
        let mut empty = RenderWorld::default();
        let [r, g, b] = settings.clear_color;
        empty.clear_color = Vec4::new(r, g, b, 1.0);
        Self { surface: Inbox::default(), world: In::default(), empty, output: None }
    }
}

impl Block for Render {
    fn process(&mut self, io: &Io) {
        for target in io.receive(self.surface) {
            self.output = Some(WindowOutput::new(target));
        }
        if let Some(output) = &mut self.output {
            let world = io.read(self.world);
            output.frame(world.as_ref().unwrap_or(&self.empty));
        }
    }
}

/// The render workstream: Begin waits for a world (at most `period`),
/// Work draws the newest, End keeps it looping.
pub fn workstream(settings: &RenderSettings) -> Result<Workstream, ModuleError> {
    let rate = settings.rate;
    if !(rate.is_finite() && rate > 0.0) {
        return Err(format!("rate must be a positive number of frames per second, not {rate}").into());
    }
    let begin = AwaitMail::new(WORLD, LATEST_WORLD).timeout(Duration::from_secs_f64(1.0 / rate)).returning(DRAWN);
    Ok(Workstream::build(Phased::new(begin, Render::new(settings), Repeat::default()))?)
}

/// The renderer and the window it presents to. Fields drop in order: the
/// surface before the window it was made from.
struct WindowOutput {
    renderer: WgpuRenderer,
    surface: Arc<wgpu::Surface<'static>>,
    config: wgpu::SurfaceConfiguration,
    window: Arc<dyn NativeWindow>,
}

impl WindowOutput {
    /// Take over what startup made (the renderer's pipelines are built
    /// here, on the render thread).
    fn new(target: WindowSurface) -> Self {
        let WindowSurface { gpu, surface, config, window } = target;
        let renderer = WgpuRenderer::new(gpu, config.format);
        Self { renderer, surface, config, window }
    }

    fn frame(&mut self, world: &RenderWorld) {
        let (width, height) = self.window.size();
        if width == 0 || height == 0 {
            return; // minimised
        }
        if (width, height) != (self.config.width, self.config.height) {
            self.config.width = width;
            self.config.height = height;
            self.configure();
        }
        let texture = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) => t,
            wgpu::CurrentSurfaceTexture::Suboptimal(t) => {
                // Draw this one, reconfigure for the next.
                self.configure();
                t
            }
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.configure();
                return;
            }
            // Occluded, timed out, ...: skip this frame.
            _ => return,
        };
        let view = texture.texture.create_view(&Default::default());
        self.renderer.render(RenderTarget { view: &view, width, height }, world);
        self.renderer.gpu().queue.present(texture);
    }

    fn configure(&self) {
        self.surface.configure(&self.renderer.gpu().device, &self.config);
    }
}

/// The `render` module: see the [module docs](self).
pub struct RenderModule {
    settings: RenderSettings,
}

impl RenderModule {
    pub fn new(settings: RenderSettings) -> Self {
        Self { settings }
    }
}

impl Module for RenderModule {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        cx.add_workstream(WORKSTREAM, workstream(&self.settings)?, Schedule::Thread)?;
        cx.add_startup(OpenGpu::new(&self.settings));
        Ok(())
    }
}

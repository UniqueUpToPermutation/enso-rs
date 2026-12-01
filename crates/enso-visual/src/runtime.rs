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
//!  host (main) thread                         render thread
//!  ──────────────────                         ─────────────
//!  configure: query the window service ──┐
//!  update:    window open? create the    │    Render (root block)
//!             wgpu surface (main thread) ─┴─▶  surface inbox: opens the GPU, configures the surface
//!                                             every step: resize if needed, render, present
//! ```
//!
//! - **The window comes from another module** (enso-ui's `winit`), found
//!   as an [`enso_engine::window::NativeWindowProvider`] service. List
//!   `winit` before `render` in `engine.modules`. No window module: this
//!   module fails to configure (and is left out; the rest runs).
//! - **The surface is created on the host thread**, which runs the
//!   window's event loop (on macOS, surfaces must be made on the main
//!   thread). It reaches the render thread through the root block's
//!   `surface` inbox; the GPU is opened there.
//! - **For now it draws an empty scene** (the clear colour). Next, the sim
//!   workstream mails a `RenderWorld` at the end of each step and runs its
//!   next step while this draws it; drawn worlds are mailed back for
//!   reuse (blocks.md decision 27).
//! - GPU errors are logged, never a panic (wgpu's default is to panic).

use std::sync::Arc;

use enso_block::{Block, Inbox, Io, MailSender, Ports, Workstream};
use enso_engine::{
    Configure, Context, Module, ModuleError, Registry, Schedule,
    window::{NativeWindow, NativeWindowProvider},
};
use glam::Vec4;
use serde::Deserialize;

use crate::{Gpu, RenderTarget, RenderWorld, Renderer, WgpuRenderer};

/// The label of the workstream the `render` module adds.
pub const WORKSTREAM: &str = "render";

/// Make the `render` module available to `config/engine.toml`.
pub fn register(registry: &mut Registry) {
    registry.add("render", |settings| Ok(Box::new(RenderModule::new(settings.parse()?))));
}

/// `[modules.render]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct RenderSettings {
    /// Frames per second.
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

/// A window's surface, handed from the host thread to the render thread.
/// `Clone` (a mailbox message must be): everything in it is shared.
#[derive(Clone)]
pub struct WindowSurface {
    /// The instance the surface was made with; the GPU is opened from it.
    pub instance: wgpu::Instance,
    pub surface: Arc<wgpu::Surface<'static>>,
    pub window: Arc<dyn NativeWindow>,
}

/// The `render` workstream's root: owns the GPU and renders every step.
#[derive(Ports)]
pub struct Render {
    /// A window to draw into (the module sends one when it opens).
    #[inbox(capacity = 2)]
    pub surface: Inbox<WindowSurface>,
    vsync: bool,
    world: RenderWorld,
    output: Option<WindowOutput>,
}

impl Render {
    pub fn new(settings: &RenderSettings) -> Self {
        let mut world = RenderWorld::default();
        let [r, g, b] = settings.clear_color;
        world.clear_color = Vec4::new(r, g, b, 1.0);
        Self { surface: Inbox::default(), vsync: settings.vsync, world, output: None }
    }
}

impl Block for Render {
    fn process(&mut self, io: &Io) {
        for target in io.receive(self.surface) {
            match WindowOutput::open(target, self.vsync) {
                Ok(output) => self.output = Some(output),
                Err(err) => log::error!("render: can't draw into the window: {err}"),
            }
        }
        if let Some(output) = &mut self.output {
            // An empty scene for now: the same world twice, no interpolation.
            output.frame(&self.world, &self.world, 1.0);
        }
    }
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
    /// Open the GPU (an adapter that can present to this surface) and
    /// configure the surface. Blocks the render thread once, at startup.
    fn open(target: WindowSurface, vsync: bool) -> Result<Self, String> {
        let WindowSurface { instance, surface, window } = target;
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

        let renderer = WgpuRenderer::new(gpu, config.format);
        Ok(Self { renderer, surface, config, window })
    }

    fn frame(&mut self, prev: &RenderWorld, curr: &RenderWorld, alpha: f32) {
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
        self.renderer.render(RenderTarget { view: &view, width, height }, prev, curr, alpha);
        self.renderer.gpu().queue.present(texture);
    }

    fn configure(&self) {
        self.surface.configure(&self.renderer.gpu().device, &self.config);
    }
}

/// The `render` module: see the [module docs](self).
pub struct RenderModule {
    settings: RenderSettings,
    windows: Option<Arc<dyn NativeWindowProvider>>,
    instance: Option<wgpu::Instance>,
    sender: Option<MailSender<WindowSurface>>,
}

impl RenderModule {
    pub fn new(settings: RenderSettings) -> Self {
        Self { settings, windows: None, instance: None, sender: None }
    }
}

impl Module for RenderModule {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        let windows = cx.query::<dyn NativeWindowProvider>().ok_or(
            "no window to draw into: list a window module (winit) before render in engine.modules",
        )?;
        let workstream = Workstream::build(Render::new(&self.settings))?;
        let id = cx.add_workstream(WORKSTREAM, workstream, Schedule::Thread { rate: self.settings.rate })?;
        let engine = cx.engine();
        let inbox = engine.root::<Render>(id)?.surface;
        self.sender = Some(engine.sender(inbox)?);
        self.windows = Some(windows);
        self.instance = Some(Gpu::create_instance());
        Ok(())
    }

    /// On the host thread: once the window is open, make its surface here
    /// (the main thread, where macOS wants it) and send it to the render
    /// thread. Done once.
    fn update(&mut self, _cx: &mut Context<'_>) {
        let Some(window) = self.windows.as_ref().and_then(|w| w.window()) else { return };
        let (Some(instance), Some(sender)) = (self.instance.take(), self.sender.take()) else { return };
        self.windows = None;
        match instance.create_surface(window.clone()) {
            Ok(surface) => sender.send(WindowSurface { instance, surface: Arc::new(surface), window }),
            Err(err) => log::error!("render: can't make a surface for the window: {err}"),
        }
    }
}

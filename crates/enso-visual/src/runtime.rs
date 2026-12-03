//! Rendering in a running engine: the **`render` workstream** (a thread of
//! its own) and the `render` engine module that adds it. Register it with
//! [`register`](crate::register).
//!
//! ```toml
//! [modules.render]
//! vsync = true                 # wait for the display (no tearing; may add up to a frame of latency)
//! ```
//!
//! ```text
//!  startup workstream (entry thread, once)          render thread
//!  ───────────────────────────────────────          ─────────────
//!  winit: OpenWindow ── WINDOW ──▶ render: OpenGpu
//!                                  surface, GPU ── mail, tag SURFACE ──▶ Parallel: Render
//!
//!  the sim (enso-sim) ── RenderDelta, FRAME_DELTA ──▶ Begin: AwaitDeltas (parks until one comes,
//!                                                     but not on its first step):
//!                         ◀── the previous delta, emptied, DRAWN ──  every delta that came, in order,
//!                                                                     joined into one, for database load
//!                                                     Parallel: database load: the delta, applied to the render
//!                                                                     ECS; the queries, refreshed
//!                                                           Render: resize if needed, draw the
//!                                                                   scene from its queries, present
//!                                                           (database store: nothing to store)
//!                                                     End: Repeat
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
//! - **It draws only when a delta arrives** (blocks.md decision 27; owner:
//!   no redrawing unchanged frames): a sim mails a [`RenderDelta`] (what
//!   changed in its scene since its previous one, made by its database store)
//!   through an outbox requesting [`FRAME_DELTA`], and runs its next step
//!   while this one draws. The Begin phase ([`AwaitDeltas`], no timeout)
//!   **parks the render thread** until one comes, then joins **every**
//!   delta that came, in order, into the one it hands to database load: none may
//!   be skipped, or its changes would be lost. **Its first step doesn't
//!   wait**, so the window gets one (black) frame even without a sim. The
//!   clear colour is the sim's to set, like everything in the
//!   scene (`[modules.sim] clear_color`).
//! - **The scene lives in the workstream's ECS**, a mirror of the sim's
//!   (with entities of its own). **Database load applies the deltas, in Parallel**
//!   (on the pool, not on the render thread's Begin), before it refreshes
//!   the queries, so the frame drawn includes them; the Parallel block
//!   ([`Render`]) reads the scene through query pins. Other Parallel blocks may
//!   query it too.
//! - **Deltas circulate** (the sim's are reused, nothing allocates per
//!   frame once warm, but for components owning memory): Begin keeps the
//!   newest delta it received (emptied) and mails the one it held before
//!   back to whoever provides [`DRAWN`]. Holding one keeps the sim's
//!   pacing: with n deltas, it runs at most n − 1 frames ahead. The inbox
//!   never drops one (mailboxes are lossless), however many are on their way.
//! - **Not redrawn on its own:** a resize (or an uncovered window) shows
//!   the last frame until the next delta comes.
//! - GPU errors are logged, never a panic (wgpu's default is to panic).

use std::sync::Arc;

use enso_block::{Block, In, Inbox, Io, Out, Outbox, Ports, Repeat, Tag, Waited, Workstream};
use enso_ecs::Ecs;
use enso_engine::{
    Configure, Module, ModuleError, Registry, Schedule,
    window::{NativeWindow, WINDOW, WindowPort},
};
use serde::Deserialize;

use crate::{
    GlobalsQuery, Gpu, MeshQuery, RenderDelta, RenderTarget, Renderer, Scene, SkinnedQuery, SpriteQuery, TextQuery,
    WgpuRenderer,
};

/// The label of the workstream the `render` module adds.
pub const WORKSTREAM: &str = "render";

/// The tag of the render workstream's inbox for frame deltas: a sim's
/// outbox requests it.
pub const FRAME_DELTA: Tag<RenderDelta> = Tag::named("enso_visual::render::frame_delta");

/// The tag a sim's inbox provides to get applied deltas back (emptied), to
/// refill.
pub const DRAWN: Tag<RenderDelta> = Tag::named("enso_visual::render::drawn");

/// The render inbox's capacity. It never drops a delta (a dropped delta
/// would lose its changes): the render workstream isn't real-time, so its
/// mailboxes grow as needed and this is only their size if one were fixed.
pub const DELTA_CAPACITY: usize = 64;

/// Make the `render` module available to `config/engine.toml`.
pub fn register(registry: &mut Registry) {
    registry.add("render", |settings| Ok(Box::new(RenderModule::new(settings.parse()?))));
}

/// `[modules.render]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct RenderSettings {
    /// Wait for the display's refresh: no tearing, but up to a frame more
    /// latency. Off: present at once.
    pub vsync: bool,
}

impl Default for RenderSettings {
    fn default() -> Self {
        Self { vsync: true }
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

/// The `render` workstream's Begin phase: parks until a delta comes (but
/// not on its first step, so the window gets a frame even without a sim),
/// then joins every delta that came, in order, into its `delta` output,
/// which database load applies to the scene (the workstream's ECS) in Parallel.
/// Keeps the newest delta (emptied) and mails the one it held before back
/// ([`DRAWN`]).
#[derive(Ports, Default)]
pub struct AwaitDeltas {
    /// Deltas mailed by the sim. Shown as `delta`, like the output it
    /// joins them into.
    #[inbox(name = "delta", capacity = DELTA_CAPACITY, provides = FRAME_DELTA)]
    pub deltas: Inbox<RenderDelta>,
    #[outbox(requests = DRAWN)]
    pub drawn: Outbox<RenderDelta>,
    /// This step's changes. Unlinked: database load applies (and empties) it.
    #[output]
    pub delta: Out<RenderDelta>,
    /// The newest delta received, emptied, until the next one comes. Kept
    /// across rebuilds: a delta lost would never come back to the sim.
    #[state]
    held: Option<RenderDelta>,
    /// Has stepped once (a rebuild doesn't draw an extra frame).
    #[state]
    started: bool,
}

impl Block for AwaitDeltas {
    fn process(&mut self, io: &Io) {
        // The first step draws whatever there is (nothing: the clear colour).
        if std::mem::replace(&mut self.started, true) && io.wait(self.deltas, None) == Waited::Interrupted {
            return; // shutting down
        }
        let mut delta = io.write(self.delta);
        for mut received in io.receive(self.deltas) {
            // Moves the changes (no copy); the delta keeps its memory.
            delta.append(&mut received);
            if let Some(previous) = self.held.replace(received) {
                io.send(self.drawn, previous);
            }
        }
    }
}

/// The `render` workstream's Parallel phase: owns the renderer and draws the
/// scene, which it reads through query pins (fed by database load from the
/// workstream's ECS, after it applied the deltas).
#[derive(Ports, Default)]
pub struct Render {
    /// A window to draw into, from the startup workstream.
    #[inbox(capacity = 2, provides = SURFACE)]
    pub surface: Inbox<WindowSurface>,
    #[input]
    pub globals: In<GlobalsQuery>,
    #[input]
    pub meshes: In<MeshQuery>,
    #[input]
    pub skinned: In<SkinnedQuery>,
    #[input]
    pub sprites: In<SpriteQuery>,
    #[input]
    pub texts: In<TextQuery>,
    /// The renderer and its window. Kept across rebuilds (its GPU
    /// resources with it).
    #[state]
    output: Option<WindowOutput>,
}

impl Block for Render {
    fn process(&mut self, io: &Io) {
        for target in io.receive(self.surface) {
            self.output = Some(WindowOutput::new(target));
        }
        let Some(output) = &mut self.output else { return };
        let (globals, meshes, skinned) = (io.read(self.globals), io.read(self.meshes), io.read(self.skinned));
        let (sprites, texts) = (io.read(self.sprites), io.read(self.texts));
        output.frame(&Scene { globals: &globals, meshes: &meshes, skinned: &skinned, sprites: &sprites, texts: &texts });
    }
}

/// The render workstream, with a scene (an ECS) of its own: Begin parks
/// until a delta arrives, Parallel applies it and draws, End keeps it looping
/// (until the engine shuts down, which wakes it).
pub fn workstream() -> Result<Workstream, ModuleError> {
    workstream_with(&Ecs::new())
}

/// The render workstream on `scene`, which becomes the workstream's ECS.
/// Rebuilding with the same ECS keeps what the deltas so far described.
pub fn workstream_with(scene: &Ecs) -> Result<Workstream, ModuleError> {
    let root = enso_ecs::phased(scene, AwaitDeltas::default(), Render::default(), Repeat::default());
    Ok(Workstream::build(root)?)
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

    fn frame(&mut self, scene: &Scene<'_>) {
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
        self.renderer.render(RenderTarget { view: &view, width, height }, scene);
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
        let id = cx.add_workstream(WORKSTREAM, workstream()?, Schedule::Thread)?;
        cx.engine().set_icon(id, "device-camera-video")?;
        cx.add_startup(OpenGpu::new(&self.settings));
        Ok(())
    }
}

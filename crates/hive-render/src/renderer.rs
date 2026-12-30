//! The wgpu device, the surface of a window, and the frame drawn into it.

use std::fmt;
use std::sync::Arc;

use hive_assets::TextureArray;
use hive_diagnostics::{Metrics, Stopwatch};
use wgpu::rwh::HasDisplayHandle;

use crate::crosshair::CrosshairPainter;
use crate::cube::CubePainter;
use crate::culling::Culler;
use crate::depth::DepthBuffer;
use crate::device::Gpu;
use crate::frame::{FrameTarget, Painters, encode_frame};
use crate::lines::LinePainter;
use crate::mesh::MeshPainter;
use crate::metrics::{RENDER_ACQUIRE, RENDER_SUBMIT, RENDER_UI};
use crate::scene::Scene;
use crate::settings::{RenderSettings, present_mode};
use crate::shaders::{ShaderError, reload};
use crate::sky::SkyPainter;
use crate::surface::{
    SurfaceAction, SurfaceStatus, clamp_size, surface_action, surface_formats, surface_view_formats,
};
use crate::textures::BlockTextureGroup;
use crate::ui::{UiFrame, UiPainter};

/// Creates a surface from the instance; kept to create it again when lost.
type SurfaceFactory =
    Box<dyn Fn(&wgpu::Instance) -> Result<wgpu::Surface<'static>, wgpu::CreateSurfaceError>>;

/// What [`Renderer::render`] did with the frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presented {
    /// The frame was drawn and handed to the display.
    Yes,
    /// Nothing was drawn (no size yet, a timeout, or the surface was being
    /// recovered); the next frame tries again.
    Skipped,
    /// Nothing was drawn because the window is not visible (minimized or
    /// covered). The caller may slow its loop down until this changes.
    Occluded,
}

/// Why the renderer could not start, or cannot go on. All of these are fatal
/// for M0: the caller shows the message and ends.
#[derive(Debug)]
pub enum RenderError {
    /// The surface could not be created from the window (on the web: the
    /// browser has no WebGPU).
    Surface(wgpu::CreateSurfaceError),
    /// No adapter can draw to the surface.
    Adapter(wgpu::RequestAdapterError),
    /// The adapter refused to give a device.
    Device(wgpu::RequestDeviceError),
    /// The adapter offers no format to draw to the surface in.
    NoSurfaceFormat,
    /// The GPU device was lost (driver reset, GPU removed, device destroyed).
    DeviceLost,
    /// An [`Offscreen`](crate::Offscreen) target of this size cannot exist:
    /// a side is zero or over the device's `max_texture_dimension_2d`.
    Size {
        /// Requested width in pixels.
        width: u32,
        /// Requested height in pixels.
        height: u32,
        /// The device's limit for either side.
        max: u32,
    },
    /// The staging buffer of [`Offscreen::read_rgba8`](crate::Offscreen::read_rgba8)
    /// could not be mapped.
    Readback(wgpu::BufferAsyncError),
    /// Waiting for the GPU to finish failed (see
    /// [`Offscreen::read_rgba8`](crate::Offscreen::read_rgba8)).
    Poll(wgpu::PollError),
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Surface(e) => write!(f, "cannot create the window surface: {e}"),
            Self::Adapter(e) => write!(f, "no suitable graphics adapter: {e}"),
            Self::Device(e) => write!(f, "cannot create the graphics device: {e}"),
            Self::NoSurfaceFormat => f.write_str("the surface offers no texture format"),
            Self::DeviceLost => f.write_str("the graphics device was lost"),
            Self::Size { width, height, max } => write!(
                f,
                "an offscreen target of {width}x{height} pixels is not possible: \
                 each side must be from 1 to {max}"
            ),
            Self::Readback(e) => write!(f, "cannot read the pixels back: {e}"),
            Self::Poll(e) => write!(f, "cannot wait for the graphics device: {e}"),
        }
    }
}

impl std::error::Error for RenderError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Surface(e) => Some(e),
            Self::Adapter(e) => Some(e),
            Self::Device(e) => Some(e),
            Self::Readback(e) => Some(e),
            Self::Poll(e) => Some(e),
            Self::NoSurfaceFormat | Self::DeviceLost | Self::Size { .. } => None,
        }
    }
}

/// The GPU device and the surface of one window.
///
/// Not `Send`: on the web a wgpu surface belongs to the page's thread.
pub struct Renderer {
    // Declared first: the surface must drop before the device and the instance.
    surface: wgpu::Surface<'static>,
    create_surface: SurfaceFactory,
    painter: UiPainter,
    cubes: CubePainter,
    meshes: MeshPainter,
    lines: LinePainter,
    crosshair: CrosshairPainter,
    sky: SkyPainter,
    textures: BlockTextureGroup,
    /// Chooses the chunks each frame draws.
    culler: Culler,
    /// The scene pass's depth buffer, the size of the surface texture drawn
    /// last; made again when that changes.
    depth: Option<DepthBuffer>,
    gpu: Gpu,
    /// Format of the surface texture.
    format: wgpu::TextureFormat,
    /// Format the frame is drawn in: an sRGB view of `format`.
    view_format: wgpu::TextureFormat,
    /// Format the egui pass draws in: the plain (non-sRGB) form of
    /// `view_format`, or `view_format` itself where the surface cannot be
    /// viewed as plain (ADR 0006's fallback, found out in [`Renderer::new`]).
    ui_format: wgpu::TextureFormat,
    /// The present mode the surface is configured with, from
    /// [`RenderSettings::vsync`].
    present_mode: wgpu::PresentMode,
    /// The size the surface is configured with; `None` while the window has a
    /// zero size, when nothing is drawn (the surface was configured once at
    /// 1x1 by [`Renderer::new`]'s probe, and is configured again by
    /// [`Renderer::resize`] when a real size arrives).
    size: Option<(u32, u32)>,
}

impl Renderer {
    /// Creates the instance, the surface of `window`, the adapter and the
    /// device, and configures the surface for `width` by `height` physical
    /// pixels. A zero `width` or `height` (a window with no size yet) is
    /// probed once with a 1x1 configuration, since the surface's view formats
    /// are found out by configuring it; [`render`](Self::render) then draws
    /// nothing until [`resize`](Self::resize) brings a real size.
    ///
    /// The window is kept alive by the renderer for as long as the surface
    /// exists. Call it on the thread that owns the window (the main thread on
    /// macOS and on the web).
    ///
    /// # Errors
    ///
    /// [`RenderError::Surface`], [`RenderError::Adapter`],
    /// [`RenderError::Device`] or [`RenderError::NoSurfaceFormat`] when the
    /// machine, or the browser, cannot draw to the window. On the web,
    /// `Surface` is what a browser without WebGPU produces.
    pub async fn new<W>(window: Arc<W>, width: u32, height: u32) -> Result<Self, RenderError>
    where
        W: wgpu::WindowHandle + HasDisplayHandle + fmt::Debug + Send + Sync + 'static,
    {
        // X11 and Wayland (through GLES) need the display handle at instance
        // creation; the other backends ignore it.
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle(
            Box::new(window.clone()),
        ));
        let create_surface: SurfaceFactory =
            Box::new(move |instance| instance.create_surface(window.clone()));
        let surface = create_surface(&instance).map_err(RenderError::Surface)?;

        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                compatible_surface: Some(&surface),
                ..wgpu::RequestAdapterOptions::default()
            })
            .await
            .map_err(RenderError::Adapter)?;
        log::info!("graphics adapter: {:?}", adapter.get_info());

        let gpu = Gpu::new(instance, &adapter).await?;

        let (format, view_format) = surface_formats(&surface.get_capabilities(&adapter).formats)
            .ok_or(RenderError::NoSurfaceFormat)?;
        log::info!("surface format {format:?}, drawn as {view_format:?}");

        let painter = UiPainter::new(&gpu.device);
        let textures = BlockTextureGroup::new(&gpu.device, RenderSettings::default().textures);
        let cubes = CubePainter::new(&gpu.device, view_format, &textures);
        let meshes = MeshPainter::new(
            &gpu.device,
            &gpu.queue,
            view_format,
            cubes.camera_layout(),
            &textures,
        );
        let lines = LinePainter::new(
            &gpu.device,
            view_format,
            cubes.camera_layout(),
            RenderSettings::default().chunk_borders,
        );
        let crosshair = CrosshairPainter::new(&gpu.device, view_format);
        let sky = SkyPainter::new(&gpu.device, view_format);
        let mut renderer = Self {
            surface,
            create_surface,
            painter,
            cubes,
            meshes,
            lines,
            crosshair,
            sky,
            textures,
            culler: Culler::default(),
            depth: None,
            gpu,
            format,
            view_format,
            ui_format: view_format.remove_srgb_suffix(),
            present_mode: present_mode(RenderSettings::default().vsync),
            size: None,
        };
        let max = renderer.max_texture_side();
        renderer.size = clamp_size(width, height, max);
        renderer.choose_ui_format().await;
        Ok(renderer)
    }

    /// The largest texture side the device accepts: what to tell egui as
    /// `RawInput::max_texture_side`.
    pub fn max_texture_side(&self) -> u32 {
        self.gpu.device.limits().max_texture_dimension_2d
    }

    /// Finds out whether the surface can be viewed as plain, which the egui
    /// pass wants, by configuring it that way inside an error scope: wgpu
    /// reports a refused configuration as a validation error, and the scope
    /// catches it instead of the default handler (which panics). On a refusal
    /// the egui pass uses the sRGB view and its linear shader.
    ///
    /// This is the one place the answer is known: wgpu lists no view formats
    /// in the surface's capabilities. The refusal itself could not be provoked
    /// on any machine at hand (wgpu checks only that the view differs from the
    /// format by sRGB-ness, which the plain form always does), so that branch
    /// is covered by the offscreen test of the sRGB view, not by this probe.
    async fn choose_ui_format(&mut self) {
        // Configured even when the window has no size yet, at 1x1: the probe
        // needs a configuration to be refused, and `render` draws nothing
        // until a real size arrives.
        let (width, height) = self.size.unwrap_or((1, 1));
        if self.ui_format != self.view_format {
            let scope = self
                .gpu
                .device
                .push_error_scope(wgpu::ErrorFilter::Validation);
            self.configure_to(width, height);
            if let Some(error) = scope.pop().await {
                log::warn!(
                    "the surface cannot be viewed as {:?} ({error}); the debug UI will be \
                     drawn through {:?}",
                    self.ui_format,
                    self.view_format
                );
                self.ui_format = self.view_format;
            }
        }
        self.configure_to(width, height);
    }

    /// Follows a change of the window's size, in physical pixels. A zero width
    /// or height leaves the surface unconfigured and [`render`](Self::render)
    /// draws nothing until a non-zero size arrives. Sizes over the device's
    /// `max_texture_dimension_2d` are clamped to it.
    pub fn resize(&mut self, width: u32, height: u32) {
        let max = self.gpu.device.limits().max_texture_dimension_2d;
        self.size = clamp_size(width, height, max);
        self.configure();
    }

    /// Applies `settings`: reconfigures the surface when the present mode they
    /// ask for is not the one it has, turns the chunk borders, the block
    /// textures and frustum culling on or off and chooses how the faces' edges
    /// are drawn ([`RenderSettings::wireframe`]) for the frames after this
    /// call. Until
    /// called, the renderer runs with [`RenderSettings::default`].
    pub fn apply_settings(&mut self, settings: &RenderSettings) {
        self.lines.set_borders_enabled(settings.chunk_borders);
        self.cubes.set_wireframe(settings.wireframe);
        self.meshes.set_wireframe(settings.wireframe);
        self.culler.set_mode(settings.frustum_culling);
        self.textures
            .set_enabled(&self.gpu.queue, settings.textures);
        let mode = present_mode(settings.vsync);
        if mode != self.present_mode {
            self.present_mode = mode;
            self.configure();
        }
    }

    /// Uploads `array` as the block textures of the frames after this call:
    /// the layer a mesh's record or a cube face names is the array's. Until
    /// called, and with an empty array, every face shows its color. It makes
    /// the GPU texture anew, so it is for the start and for a reload, not for
    /// every frame.
    pub fn set_block_textures(&mut self, array: &TextureArray) {
        self.textures
            .set_array(&self.gpu.device, &self.gpu.queue, array);
    }

    /// Replaces the shader called `name` (`cube`, `mesh`, `lines`,
    /// `sky`, `crosshair` or `ui`, see
    /// [`SHADER_FILES`](crate::SHADER_FILES)) with `source`, WGSL text, for
    /// the frames after this call. The new source is built inside a
    /// validation error scope and swapped in only if that made no error; the
    /// egui pass is checked with the pipeline for the format it draws in.
    ///
    /// The scope belongs to the thread that polls the future, so await it on
    /// the thread that made the call (it is not `Send`).
    ///
    /// # Errors
    ///
    /// [`ShaderError::Unknown`] when no shader has that name, and
    /// [`ShaderError::Invalid`] when `source` does not make a working shader;
    /// either way the old shader stays.
    pub async fn reload_shader(&mut self, name: &str, source: &str) -> Result<(), ShaderError> {
        reload(
            &self.gpu,
            &mut Painters {
                cubes: &mut self.cubes,
                meshes: &mut self.meshes,
                lines: &mut self.lines,
                crosshair: &mut self.crosshair,
                sky: &mut self.sky,
                textures: &self.textures,
                culler: &mut self.culler,
                ui: &mut self.painter,
            },
            self.ui_format,
            name,
            source,
        )
        .await
    }

    /// Draws one frame: the scene (the whole window cleared to its color,
    /// linear RGB, its cubes and chunks drawn with a depth test, and the chunks'
    /// borders over them when they are on), then `ui` over it if there is any.
    ///
    /// The time of its parts is added to `metrics`, in the frame the caller
    /// has open: `render.acquire` (the surface texture, where a vsynced
    /// present waits), `render.scene`, the gauges `render.chunk_uploads`,
    /// `render.triangles`, `render.chunks`, `render.chunks_culled` and
    /// `render.chunks_kib`,
    /// `render.ui` (only when `ui` is given) and `render.submit`. A skipped
    /// frame records what it did. Where the device has timestamp queries, the
    /// GPU's times of an earlier frame, `gpu.scene` and `gpu.ui`, are recorded
    /// too once they arrive (ADR 0041).
    ///
    /// An outdated or lost surface is recovered here, and that frame is
    /// skipped; the caller keeps calling once per frame.
    ///
    /// The texture changes of `ui` are applied on every call, before anything
    /// else and whether or not the frame is drawn, and its frees before the
    /// call returns: egui sends each once, so a skipped frame must not lose
    /// them.
    ///
    /// # Errors
    ///
    /// [`RenderError::DeviceLost`] once the device is lost, and
    /// [`RenderError::Surface`] if a lost surface cannot be created again.
    /// Both are fatal.
    pub fn render(
        &mut self,
        scene: &Scene<'_>,
        ui: Option<UiFrame<'_>>,
        metrics: &mut Metrics,
    ) -> Result<Presented, RenderError> {
        self.gpu.check_lost()?;
        if let Some(ui) = &ui {
            let stopwatch = Stopwatch::start();
            self.painter.apply_sets(&self.gpu, ui);
            metrics.record(RENDER_UI, stopwatch.elapsed());
        }
        // One exit path for every outcome of the frame, so no early return
        // of `draw_frame` can skip the frees.
        let result = self.draw_frame(scene, ui.as_ref(), metrics);
        if let Some(ui) = &ui {
            let stopwatch = Stopwatch::start();
            self.painter.apply_frees(ui.textures);
            metrics.record(RENDER_UI, stopwatch.elapsed());
        }
        result
    }

    /// The frame of [`render`](Self::render), without the texture changes.
    fn draw_frame(
        &mut self,
        scene: &Scene<'_>,
        ui: Option<&UiFrame<'_>>,
        metrics: &mut Metrics,
    ) -> Result<Presented, RenderError> {
        if self.size.is_none() {
            return Ok(Presented::Skipped);
        }

        let stopwatch = Stopwatch::start();
        let acquired = self.surface.get_current_texture();
        metrics.record(RENDER_ACQUIRE, stopwatch.elapsed());
        let (status, texture) = match acquired {
            wgpu::CurrentSurfaceTexture::Success(t) => (SurfaceStatus::Success, Some(t)),
            wgpu::CurrentSurfaceTexture::Suboptimal(t) => (SurfaceStatus::Suboptimal, Some(t)),
            wgpu::CurrentSurfaceTexture::Timeout => (SurfaceStatus::Timeout, None),
            wgpu::CurrentSurfaceTexture::Occluded => (SurfaceStatus::Occluded, None),
            wgpu::CurrentSurfaceTexture::Outdated => (SurfaceStatus::Outdated, None),
            wgpu::CurrentSurfaceTexture::Lost => (SurfaceStatus::Lost, None),
            wgpu::CurrentSurfaceTexture::Validation => (SurfaceStatus::Validation, None),
        };

        let action = surface_action(status);
        match action {
            SurfaceAction::Draw | SurfaceAction::DrawThenReconfigure => {
                // Both actions come only from statuses that carry a texture.
                if let Some(texture) = texture {
                    self.draw(texture, scene, ui, metrics);
                }
                if action == SurfaceAction::DrawThenReconfigure {
                    self.configure();
                }
                Ok(Presented::Yes)
            }
            SurfaceAction::Skip => Ok(Presented::Skipped),
            SurfaceAction::SkipOccluded => Ok(Presented::Occluded),
            SurfaceAction::ReconfigureAndSkip => {
                self.configure();
                Ok(Presented::Skipped)
            }
            SurfaceAction::RecreateAndSkip => {
                log::warn!("surface lost, creating it again");
                self.surface =
                    (self.create_surface)(&self.gpu.instance).map_err(RenderError::Surface)?;
                self.configure();
                Ok(Presented::Skipped)
            }
            SurfaceAction::LogAndSkip => {
                log::warn!("validation error while acquiring the surface texture");
                Ok(Presented::Skipped)
            }
        }
    }

    /// Configures the surface for `self.size`, if there is one.
    fn configure(&self) {
        if let Some((width, height)) = self.size {
            self.configure_to(width, height);
        }
    }

    fn configure_to(&self, width: u32, height: u32) {
        self.surface.configure(
            &self.gpu.device,
            &wgpu::SurfaceConfiguration {
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                format: self.format,
                color_space: wgpu::SurfaceColorSpace::Auto,
                width,
                height,
                present_mode: self.present_mode,
                // 2 is wgpu's own default: one frame of CPU work ahead.
                desired_maximum_frame_latency: 2,
                alpha_mode: wgpu::CompositeAlphaMode::Auto,
                // Every form the frame is drawn through that is not the
                // format itself: the sRGB view of a plain format (web), the
                // plain view of an sRGB one (desktop, for egui).
                view_formats: surface_view_formats(self.format, self.view_format, self.ui_format),
            },
        );
    }

    /// Draws the frame into the surface texture, submits it and presents.
    fn draw(
        &mut self,
        texture: wgpu::SurfaceTexture,
        scene: &Scene<'_>,
        ui: Option<&UiFrame<'_>>,
        metrics: &mut Metrics,
    ) {
        let view = texture.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.view_format),
            ..wgpu::TextureViewDescriptor::default()
        });
        let ui_view = texture.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.ui_format),
            ..wgpu::TextureViewDescriptor::default()
        });
        let size = (texture.texture.width(), texture.texture.height());
        let depth_view = DepthBuffer::view_for(&mut self.depth, &self.gpu.device, size);
        let target = FrameTarget {
            view: &view,
            ui_view: &ui_view,
            ui_format: self.ui_format,
            depth_view,
            size,
        };
        let commands = encode_frame(
            &mut self.gpu,
            &mut Painters {
                cubes: &mut self.cubes,
                meshes: &mut self.meshes,
                lines: &mut self.lines,
                crosshair: &mut self.crosshair,
                sky: &mut self.sky,
                textures: &self.textures,
                culler: &mut self.culler,
                ui: &mut self.painter,
            },
            &target,
            scene,
            ui,
            metrics,
        );
        let stopwatch = Stopwatch::start();
        self.gpu.queue.submit([commands]);
        self.gpu.queue.present(texture);
        metrics.record(RENDER_SUBMIT, stopwatch.elapsed());
        // Nothing polls here: a later submit runs the callback on native, the
        // browser does on the web.
        if let Some(timer) = &mut self.gpu.timer {
            timer.map();
        }
    }
}

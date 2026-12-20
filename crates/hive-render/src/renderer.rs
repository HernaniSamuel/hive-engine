//! The wgpu device, the surface of a window, and the frame that clears it.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use wgpu::rwh::HasDisplayHandle;

use crate::surface::{SurfaceAction, SurfaceStatus, clamp_size, surface_action, surface_formats};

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
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Surface(e) => write!(f, "cannot create the window surface: {e}"),
            Self::Adapter(e) => write!(f, "no suitable graphics adapter: {e}"),
            Self::Device(e) => write!(f, "cannot create the graphics device: {e}"),
            Self::NoSurfaceFormat => f.write_str("the surface offers no texture format"),
            Self::DeviceLost => f.write_str("the graphics device was lost"),
        }
    }
}

impl std::error::Error for RenderError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Surface(e) => Some(e),
            Self::Adapter(e) => Some(e),
            Self::Device(e) => Some(e),
            Self::NoSurfaceFormat | Self::DeviceLost => None,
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
    instance: wgpu::Instance,
    device: wgpu::Device,
    queue: wgpu::Queue,
    /// Format of the surface texture.
    format: wgpu::TextureFormat,
    /// Format the frame is drawn in: an sRGB view of `format`.
    view_format: wgpu::TextureFormat,
    /// The size the surface is configured with; `None` while the window has a
    /// zero size, when nothing is configured and nothing is drawn.
    size: Option<(u32, u32)>,
    /// Set by the device-lost callback, which may run on another thread.
    device_lost: Arc<AtomicBool>,
}

impl Renderer {
    /// Creates the instance, the surface of `window`, the adapter and the
    /// device, and configures the surface for `width` by `height` physical
    /// pixels (zero leaves it unconfigured until [`resize`](Self::resize)).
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

        // The default descriptor asks for no features and for
        // `Limits::default()`, the WebGPU baseline every adapter meets.
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("hive device"),
                ..wgpu::DeviceDescriptor::default()
            })
            .await
            .map_err(RenderError::Device)?;

        let device_lost = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&device_lost);
        device.set_device_lost_callback(move |reason, message| {
            log::error!("graphics device lost ({reason:?}): {message}");
            flag.store(true, Ordering::Release);
        });

        let (format, view_format) = surface_formats(&surface.get_capabilities(&adapter).formats)
            .ok_or(RenderError::NoSurfaceFormat)?;
        log::info!("surface format {format:?}, drawn as {view_format:?}");

        let mut renderer = Self {
            surface,
            create_surface,
            instance,
            device,
            queue,
            format,
            view_format,
            size: None,
            device_lost,
        };
        renderer.resize(width, height);
        Ok(renderer)
    }

    /// Follows a change of the window's size, in physical pixels. A zero width
    /// or height leaves the surface unconfigured and [`render`](Self::render)
    /// draws nothing until a non-zero size arrives. Sizes over the device's
    /// `max_texture_dimension_2d` are clamped to it.
    pub fn resize(&mut self, width: u32, height: u32) {
        let max = self.device.limits().max_texture_dimension_2d;
        self.size = clamp_size(width, height, max);
        self.configure();
    }

    /// Draws one frame: the whole window cleared to `clear`, linear RGB.
    ///
    /// An outdated or lost surface is recovered here, and that frame is
    /// skipped; the caller keeps calling once per frame.
    ///
    /// # Errors
    ///
    /// [`RenderError::DeviceLost`] once the device is lost, and
    /// [`RenderError::Surface`] if a lost surface cannot be created again.
    /// Both are fatal.
    pub fn render(&mut self, clear: [f32; 3]) -> Result<Presented, RenderError> {
        if self.device_lost.load(Ordering::Acquire) {
            return Err(RenderError::DeviceLost);
        }
        if self.size.is_none() {
            return Ok(Presented::Skipped);
        }

        let (status, texture) = match self.surface.get_current_texture() {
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
                    self.draw(texture, clear);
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
                    (self.create_surface)(&self.instance).map_err(RenderError::Surface)?;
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
        let Some((width, height)) = self.size else {
            return;
        };
        self.surface.configure(
            &self.device,
            &wgpu::SurfaceConfiguration {
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                format: self.format,
                color_space: wgpu::SurfaceColorSpace::Auto,
                width,
                height,
                // Fifo is the only mode every platform has, and it is vsync.
                present_mode: wgpu::PresentMode::Fifo,
                // 2 is wgpu's own default: one frame of CPU work ahead.
                desired_maximum_frame_latency: 2,
                alpha_mode: wgpu::CompositeAlphaMode::Auto,
                // Only a plain format drawn through its sRGB view lists it.
                view_formats: if self.view_format == self.format {
                    vec![]
                } else {
                    vec![self.view_format]
                },
            },
        );
    }

    /// The one pass of the frame: clear the texture, submit, present.
    fn draw(&self, texture: wgpu::SurfaceTexture, clear: [f32; 3]) {
        let view = texture.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.view_format),
            ..wgpu::TextureViewDescriptor::default()
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("hive frame"),
            });
        {
            // The pass only clears; dropping it ends it.
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("clear"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: f64::from(clear[0]),
                            g: f64::from(clear[1]),
                            b: f64::from(clear[2]),
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..wgpu::RenderPassDescriptor::default()
            });
        }
        self.queue.submit([encoder.finish()]);
        self.queue.present(texture);
    }
}

//! A frame drawn into a texture instead of a window, and read back.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, Waker};

use hive_assets::TextureArray;
use hive_diagnostics::{Metrics, Stopwatch};

use crate::Presented;
use crate::RenderError;
use crate::crosshair::CrosshairPainter;
use crate::cube::CubePainter;
use crate::culling::Culler;
use crate::depth::DepthBuffer;
use crate::device::Gpu;
use crate::frame::{FrameTarget, Painters, encode_frame};
use crate::lines::LinePainter;
use crate::mesh::MeshPainter;
use crate::metrics::{RENDER_SUBMIT, RENDER_UI};
use crate::scene::Scene;
use crate::settings::RenderSettings;
use crate::shaders::{ShaderError, reload};
use crate::sky::SkyPainter;
use crate::textures::BlockTextureGroup;
use crate::ui::{UiFrame, UiPainter};

/// The format of the offscreen texture and of the bytes
/// [`Offscreen::read_rgba8`] returns: 8 bits per channel, sRGB encoded, the
/// same look as the window's surface (`surface_formats` prefers sRGB too).
pub(crate) const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// The plain (non-sRGB) form of [`FORMAT`], listed in the texture's
/// `view_formats` so a pass may write it without the hardware's sRGB encoding
/// (the egui pass).
const PLAIN_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// A device with no window, and a texture the size of a screenshot.
///
/// It draws the same frame as [`Renderer`](crate::Renderer), through the same
/// code, so what [`read_rgba8`](Self::read_rgba8) returns is what the window
/// would show. Used for screenshots, and by tests, which have no display.
pub struct Offscreen {
    // `pub(crate)`: the tests of the egui painter reach for them.
    pub(crate) gpu: Gpu,
    pub(crate) painter: UiPainter,
    pub(crate) cubes: CubePainter,
    pub(crate) meshes: MeshPainter,
    lines: LinePainter,
    crosshair: CrosshairPainter,
    sky: SkyPainter,
    textures: BlockTextureGroup,
    /// Chooses the chunks each frame draws.
    culler: Culler,
    /// Made once: the texture never changes size. In an `Option` because
    /// that is what [`DepthBuffer::view_for`] takes.
    depth: Option<DepthBuffer>,
    texture: wgpu::Texture,
    /// The format the egui pass draws through: [`PLAIN_FORMAT`], or [`FORMAT`]
    /// (sRGB) to exercise the fallback of ADR 0006, which a test sets.
    pub(crate) ui_format: wgpu::TextureFormat,
    width: u32,
    height: u32,
}

impl Offscreen {
    /// Creates a device with no surface and a `width` by `height` texture.
    ///
    /// The default adapter is tried first; if the machine has none, the
    /// fallback (software) one, which is how tests run on a machine with no
    /// GPU. The device is the same as the window's: timestamp queries where the
    /// adapter has them, no other optional feature, `Limits::default()`.
    ///
    /// # Errors
    ///
    /// [`RenderError::Adapter`] when neither adapter exists (the error is the
    /// default adapter's), [`RenderError::Device`] when it refuses a device,
    /// and [`RenderError::Size`] when a side is zero or over the device's
    /// `max_texture_dimension_2d`.
    pub async fn new(width: u32, height: u32) -> Result<Self, RenderError> {
        let instance = wgpu::Instance::default();
        let adapter = request_adapter(&instance).await?;
        log::info!("graphics adapter: {:?}", adapter.get_info());
        let gpu = Gpu::new(instance, &adapter).await?;

        let max = gpu.device.limits().max_texture_dimension_2d;
        if width == 0 || height == 0 || width > max || height > max {
            return Err(RenderError::Size { width, height, max });
        }

        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("hive offscreen"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            // COPY_SRC for the readback; RENDER_ATTACHMENT to draw.
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[PLAIN_FORMAT],
            texture_binding_view_dimension: None,
        });
        let painter = UiPainter::new(&gpu.device);
        let textures = BlockTextureGroup::new(&gpu.device, RenderSettings::default().textures);
        let cubes = CubePainter::new(&gpu.device, FORMAT, &textures);
        let meshes = MeshPainter::new(
            &gpu.device,
            &gpu.queue,
            FORMAT,
            cubes.camera_layout(),
            &textures,
        );
        let lines = LinePainter::new(
            &gpu.device,
            FORMAT,
            cubes.camera_layout(),
            RenderSettings::default().chunk_borders,
        );
        let crosshair = CrosshairPainter::new(&gpu.device, FORMAT);
        let sky = SkyPainter::new(&gpu.device, FORMAT);
        let depth = Some(DepthBuffer::new(&gpu.device, (width, height)));
        Ok(Self {
            gpu,
            painter,
            cubes,
            meshes,
            lines,
            crosshair,
            sky,
            textures,
            culler: Culler::default(),
            depth,
            texture,
            ui_format: PLAIN_FORMAT,
            width,
            height,
        })
    }

    /// The size of the texture in pixels.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// The largest texture side the device accepts: what to tell egui as
    /// `RawInput::max_texture_side`.
    pub fn max_texture_side(&self) -> u32 {
        self.gpu.device.limits().max_texture_dimension_2d
    }

    /// Applies `settings` to the frames after this call, as
    /// [`Renderer::apply_settings`](crate::Renderer::apply_settings) does for a
    /// window: here [`RenderSettings::chunk_borders`],
    /// [`RenderSettings::wireframe`], [`RenderSettings::textures`] and
    /// [`RenderSettings::frustum_culling`] mean something, and there is no surface to present (`vsync` is ignored).
    /// Until called, the target runs with
    /// [`RenderSettings::default`], so a picture of a scene with chunks
    /// depends on the build profile unless the caller applies its own
    /// settings.
    pub fn apply_settings(&mut self, settings: &RenderSettings) {
        self.lines.set_borders_enabled(settings.chunk_borders);
        self.cubes.set_wireframe(settings.wireframe);
        self.meshes.set_wireframe(settings.wireframe);
        self.culler.set_mode(settings.frustum_culling);
        self.textures
            .set_enabled(&self.gpu.queue, settings.textures);
    }

    /// Sets the block textures the frames after this call draw from, as
    /// [`Renderer::set_block_textures`](crate::Renderer::set_block_textures)
    /// does for a window.
    pub fn set_block_textures(&mut self, array: &TextureArray) {
        self.textures
            .set_array(&self.gpu.device, &self.gpu.queue, array);
    }

    /// Draws one frame: the scene (the whole texture cleared to its color,
    /// linear RGB, its cubes and chunks drawn with a depth test, and the
    /// chunks' borders over them when they are on), then `ui` over it, as
    /// [`Renderer::render`](crate::Renderer::render) does. It never skips: the
    /// result is [`Presented::Yes`] and the pixels are ready for
    /// [`read_rgba8`](Self::read_rgba8) once the work finishes (reading waits
    /// for it).
    ///
    /// The texture changes of `ui` are applied before drawing and the frees
    /// after it, as `Renderer::render` does, and the time of the frame is added
    /// to `metrics` as there: `render.scene`, the gauges
    /// `render.chunk_uploads`, `render.triangles`, `render.chunks`,
    /// `render.chunks_culled`, `render.chunks_kib`, `render.ui` (only when `ui`
    /// is given) and `render.submit`; there is no surface, so no
    /// `render.acquire`.
    ///
    /// Where the device has timestamp queries, the call first waits for the
    /// work of the render before it, and records that frame's `gpu.scene` and,
    /// if it had a UI pass, `gpu.ui` (ADR 0041). So the first render records
    /// no GPU time.
    ///
    /// # Errors
    ///
    /// [`RenderError::DeviceLost`] once the device is lost.
    pub fn render(
        &mut self,
        scene: &Scene<'_>,
        ui: Option<UiFrame<'_>>,
        metrics: &mut Metrics,
    ) -> Result<Presented, RenderError> {
        self.gpu.check_lost()?;
        // So that the times of the render before are there to record. The wait
        // only serves the measurement, so its failure does not stop the frame
        // (a lost device is found by `check_lost`).
        if self.gpu.timer.is_some()
            && let Err(error) = self.gpu.device.poll(wgpu::PollType::wait_indefinitely())
        {
            log::debug!("cannot wait for the GPU's times: {error}");
        }
        if let Some(ui) = &ui {
            let stopwatch = Stopwatch::start();
            self.painter.apply_sets(&self.gpu, ui);
            metrics.record(RENDER_UI, stopwatch.elapsed());
        }
        let view = self.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(FORMAT),
            ..wgpu::TextureViewDescriptor::default()
        });
        let ui_view = self.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.ui_format),
            ..wgpu::TextureViewDescriptor::default()
        });
        let size = (self.width, self.height);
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
            ui.as_ref(),
            metrics,
        );
        let stopwatch = Stopwatch::start();
        self.gpu.queue.submit([commands]);
        metrics.record(RENDER_SUBMIT, stopwatch.elapsed());
        if let Some(timer) = &mut self.gpu.timer {
            timer.map();
        }
        if let Some(ui) = &ui {
            let stopwatch = Stopwatch::start();
            self.painter.apply_frees(ui.textures);
            metrics.record(RENDER_UI, stopwatch.elapsed());
        }
        Ok(Presented::Yes)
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

    /// Copies the texture to the CPU: `width * height * 4` bytes, RGBA, sRGB
    /// encoded, rows from top to bottom with no padding between them.
    ///
    /// Native only. It copies to a staging buffer, maps it and blocks the
    /// thread in `Device::poll` until the GPU is done, which the web does not
    /// allow; there the call is not exercised and `hive` never makes it (it
    /// awaits it through `block_on`, which does not run on the web).
    ///
    /// # Errors
    ///
    /// [`RenderError::DeviceLost`] when the device is lost,
    /// [`RenderError::Poll`] when waiting fails and
    /// [`RenderError::Readback`] when the buffer cannot be mapped.
    pub async fn read_rgba8(&self) -> Result<Vec<u8>, RenderError> {
        self.gpu.check_lost()?;
        let device = &self.gpu.device;
        let row_bytes = self.width * 4;
        let padded_row_bytes = padded_row_bytes(self.width);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("hive readback"),
            size: u64::from(padded_row_bytes) * u64::from(self.height),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("hive readback"),
        });
        encoder.copy_texture_to_buffer(
            self.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_row_bytes),
                    rows_per_image: Some(self.height),
                },
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );
        self.gpu.queue.submit([encoder.finish()]);

        let (sender, receiver) = oneshot();
        buffer.map_async(wgpu::MapMode::Read, .., move |result| sender.send(result));
        // Runs the mapping callback once the copy is done.
        match device.poll(wgpu::PollType::wait_indefinitely()) {
            // The browser maps by itself and cannot be waited for; awaiting
            // the receiver below is then what waits.
            Ok(_) | Err(wgpu::PollError::CantWait) => {}
            Err(e) => return Err(RenderError::Poll(e)),
        }
        receiver.await.map_err(RenderError::Readback)?;

        let mapped = buffer.slice(..).get_mapped_range().map_err(|e| {
            log::error!("mapped readback buffer unreadable: {e}");
            RenderError::Readback(wgpu::BufferAsyncError)
        })?;
        let mut rgba = Vec::with_capacity(row_bytes as usize * self.height as usize);
        for row in mapped.chunks_exact(padded_row_bytes as usize) {
            rgba.extend_from_slice(&row[..row_bytes as usize]);
        }
        drop(mapped);
        buffer.unmap();
        Ok(rgba)
    }
}

/// The default adapter, else the fallback one. With neither, the error of the
/// first, which names what is missing.
async fn request_adapter(instance: &wgpu::Instance) -> Result<wgpu::Adapter, RenderError> {
    let first = match instance
        .request_adapter(&wgpu::RequestAdapterOptions::default())
        .await
    {
        Ok(adapter) => return Ok(adapter),
        Err(e) => e,
    };
    log::warn!("no default graphics adapter ({first}), trying the fallback one");
    instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            force_fallback_adapter: true,
            ..wgpu::RequestAdapterOptions::default()
        })
        .await
        .map_err(|second| {
            log::warn!("no fallback graphics adapter either: {second}");
            RenderError::Adapter(first)
        })
}

/// Bytes between the starts of two rows in the staging buffer: a row of
/// `width` RGBA pixels rounded up to
/// [`wgpu::COPY_BYTES_PER_ROW_ALIGNMENT`] (256), which a texture-to-buffer
/// copy requires.
fn padded_row_bytes(width: u32) -> u32 {
    (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
}

/// What the mapping callback leaves for the future.
struct Slot {
    result: Option<Result<(), wgpu::BufferAsyncError>>,
    waker: Option<Waker>,
}

/// The sending half of [`oneshot`]; moved into the mapping callback.
struct Sender(Arc<Mutex<Slot>>);

/// The receiving half: a future that is ready once the callback has run.
struct Receiver(Arc<Mutex<Slot>>);

/// A one-value channel with just enough machinery to await a wgpu callback
/// without a dependency; `read_rgba8` is its only user.
fn oneshot() -> (Sender, Receiver) {
    let slot = Arc::new(Mutex::new(Slot {
        result: None,
        waker: None,
    }));
    (Sender(Arc::clone(&slot)), Receiver(slot))
}

impl Sender {
    fn send(self, result: Result<(), wgpu::BufferAsyncError>) {
        // A poisoned lock only means another thread panicked holding it; the
        // slot is still consistent (two plain assignments).
        let mut slot = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        slot.result = Some(result);
        if let Some(waker) = slot.waker.take() {
            waker.wake();
        }
    }
}

impl Future for Receiver {
    type Output = Result<(), wgpu::BufferAsyncError>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut slot = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(result) = slot.result.take() {
            Poll::Ready(result)
        } else {
            slot.waker = Some(cx.waker().clone());
            Poll::Pending
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{
        CLEAR_BYTES, assert_all_pixels_near, clear_color, clear_scene, offscreen, read,
        try_offscreen,
    };

    #[test]
    fn a_cleared_frame_reads_back_as_the_srgb_color() {
        let mut target = offscreen(64, 48);
        assert_eq!(
            target
                .render(&clear_scene(clear_color()), None, &mut Metrics::new())
                .expect("render"),
            Presented::Yes
        );
        let rgba = read(&target);
        assert_eq!(rgba.len(), 64 * 48 * 4);
        assert_all_pixels_near(&rgba, CLEAR_BYTES, 1);
    }

    #[test]
    fn a_one_by_one_target_reads_back_whole() {
        let mut target = offscreen(1, 1);
        target
            .render(&clear_scene(clear_color()), None, &mut Metrics::new())
            .expect("render");
        let rgba = read(&target);
        assert_eq!(rgba.len(), 4);
        assert_all_pixels_near(&rgba, CLEAR_BYTES, 1);
    }

    #[test]
    fn an_odd_width_has_its_row_padding_removed() {
        // 101 * 4 = 404 bytes a row, padded to 512 in the staging buffer. Left
        // in, the zeroed padding would show as transparent black pixels.
        let mut target = offscreen(101, 7);
        target
            .render(&clear_scene(clear_color()), None, &mut Metrics::new())
            .expect("render");
        let rgba = read(&target);
        assert_eq!(rgba.len(), 101 * 7 * 4);
        assert_all_pixels_near(&rgba, CLEAR_BYTES, 1);
    }

    #[test]
    fn a_later_frame_replaces_the_earlier_one() {
        let mut target = offscreen(8, 8);
        target
            .render(&clear_scene([1.0, 1.0, 1.0]), None, &mut Metrics::new())
            .expect("render");
        assert_all_pixels_near(&read(&target), [255, 255, 255, 255], 0);
        target
            .render(&clear_scene([0.0, 0.0, 0.0]), None, &mut Metrics::new())
            .expect("render");
        assert_all_pixels_near(&read(&target), [0, 0, 0, 255], 0);
    }

    #[test]
    fn size_reports_what_was_asked() {
        assert_eq!(offscreen(5, 3).size(), (5, 3));
    }

    #[test]
    fn a_zero_side_is_a_size_error() {
        for (w, h) in [(0, 16), (16, 0), (0, 0)] {
            let err = try_offscreen(w, h).err();
            assert!(
                matches!(err, Some(RenderError::Size { width, height, .. }) if (width, height) == (w, h)),
                "{w}x{h}: {err:?}"
            );
        }
    }

    #[test]
    fn a_side_over_the_device_limit_is_a_size_error() {
        let err = try_offscreen(u32::MAX, 16).err();
        assert!(matches!(err, Some(RenderError::Size { .. })), "{err:?}");
    }

    #[test]
    fn rows_are_padded_to_256_bytes() {
        assert_eq!(padded_row_bytes(1), 256);
        assert_eq!(padded_row_bytes(64), 256);
        assert_eq!(padded_row_bytes(65), 512);
        assert_eq!(padded_row_bytes(101), 512);
        assert_eq!(padded_row_bytes(1280), 5120);
    }
}

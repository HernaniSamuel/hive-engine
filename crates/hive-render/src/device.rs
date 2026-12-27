//! The wgpu device and everything that does not depend on where the frame is
//! drawn: shared by the window's [`Renderer`](crate::Renderer) and by
//! [`Offscreen`](crate::Offscreen).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::RenderError;
use crate::gpu_timer::GpuTimer;

/// The instance, device and queue, and the flag the device-lost callback sets.
///
/// The target (a surface or a texture) lives in the owner, so a frame is
/// encoded the same way for both.
pub(crate) struct Gpu {
    // Field order is drop order, as it was in `Renderer` before the split:
    // the instance first, then the device and queue.
    pub(crate) instance: wgpu::Instance,
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
    /// Times the passes (ADR 0041); `None` where the adapter has no timestamp
    /// queries.
    pub(crate) timer: Option<GpuTimer>,
    /// Set by the device-lost callback, which may run on another thread.
    device_lost: Arc<AtomicBool>,
}

impl Gpu {
    /// Asks `adapter` for a device with `TIMESTAMP_QUERY` if it offers it,
    /// no other optional feature, and `Limits::default()`, the WebGPU baseline
    /// every adapter meets, and watches it for loss.
    pub(crate) async fn new(
        instance: wgpu::Instance,
        adapter: &wgpu::Adapter,
    ) -> Result<Self, RenderError> {
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("hive device"),
                // The one optional feature: it only observes, and drawing must
                // never depend on one (ADR 0041).
                required_features: adapter.features() & wgpu::Features::TIMESTAMP_QUERY,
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

        let timer = if device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            Some(GpuTimer::new(&device, &queue))
        } else {
            log::info!("the adapter has no timestamp queries: no GPU times");
            None
        };

        Ok(Self {
            instance,
            device,
            queue,
            timer,
            device_lost,
        })
    }

    /// `Err(DeviceLost)` once the device is lost.
    pub(crate) fn check_lost(&self) -> Result<(), RenderError> {
        if self.device_lost.load(Ordering::Acquire) {
            Err(RenderError::DeviceLost)
        } else {
            Ok(())
        }
    }
}

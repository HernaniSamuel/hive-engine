//! The time the GPU takes for each pass, from timestamp queries (ADR 0041).
//!
//! A frame writes a timestamp at the start and the end of each of its passes,
//! resolves them into a buffer and copies that to one of a ring of readback
//! buffers, which is mapped after the submit. A later frame reads the oldest
//! one that has arrived and records it, so a time belongs to an earlier frame
//! than the one it is recorded in. Nothing here waits for the GPU.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use hive_diagnostics::{Metric, Metrics};

use crate::metrics::{GPU_SCENE, GPU_UI};

/// The index of the scene pass in [`GpuTimer::writes`] and in [`METRICS`].
pub(crate) const SCENE_PASS: u32 = 0;

/// The index of the egui pass. It is the last, so that the queries of the
/// passes a frame encoded are always one range from 0.
pub(crate) const UI_PASS: u32 = 1;

/// The metric of each pass, by its index.
const METRICS: [Metric; 2] = [GPU_SCENE, GPU_UI];

/// A start and an end for each pass.
const QUERIES: u32 = 2 * METRICS.len() as u32;

/// The bytes of all the queries resolved, a `u64` each.
const BUFFER_SIZE: u64 = QUERIES as u64 * wgpu::QUERY_SIZE as u64;

/// How many frames' times can be on their way at once. A result takes a few
/// frames to arrive (the surface lets the CPU run 2 ahead, and the map is
/// seen at the next submit), so 8 leaves room; a frame that finds none free is
/// only not measured.
const SLOTS: usize = 8;

/// The state of a slot's buffer, set by the mapping callback.
const PENDING: u8 = 0;
const MAPPED: u8 = 1;
const FAILED: u8 = 2;

/// The query set and the buffers the passes' times go through.
pub(crate) struct GpuTimer {
    queries: wgpu::QuerySet,
    /// Where the queries are resolved: a query set cannot be mapped, and a
    /// buffer cannot be both resolved into and mapped.
    resolve: wgpu::Buffer,
    slots: [Slot; SLOTS],
    ring: Ring,
    /// Nanoseconds per tick of the queue's timestamps.
    period: f32,
    /// The slot of the frame being encoded, until it is mapped after the
    /// submit; `None` for a frame that is not measured.
    current: Option<usize>,
}

/// One readback buffer.
struct Slot {
    buffer: wgpu::Buffer,
    /// [`PENDING`], [`MAPPED`] or [`FAILED`]; shared with the callback, which
    /// may run on another thread.
    state: Arc<AtomicU8>,
    /// How many passes the frame in this slot encoded.
    passes: u32,
}

impl GpuTimer {
    /// The timer of a device that was given `TIMESTAMP_QUERY`; without that
    /// feature making the query set is a validation error.
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let buffer = |label, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: BUFFER_SIZE,
                usage,
                mapped_at_creation: false,
            })
        };
        Self {
            queries: device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("hive pass times"),
                ty: wgpu::QueryType::Timestamp,
                count: QUERIES,
            }),
            resolve: buffer(
                "hive pass times resolve",
                wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            ),
            slots: std::array::from_fn(|_| Slot {
                buffer: buffer(
                    "hive pass times readback",
                    wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                ),
                state: Arc::new(AtomicU8::new(PENDING)),
                passes: 0,
            }),
            ring: Ring::default(),
            period: queue.get_timestamp_period(),
            current: None,
        }
    }

    /// Records into `metrics` the times of the oldest frame still on its way,
    /// if they have arrived, and frees its slot. At most one frame's: the
    /// times of two would be summed by [`Metrics::record`].
    pub(crate) fn collect(&mut self, metrics: &mut Metrics) {
        let slots = &self.slots;
        let Some(index) = self
            .ring
            .take_oldest(|index| slots[index].state.load(Ordering::Acquire) != PENDING)
        else {
            return;
        };
        let slot = &self.slots[index];
        // A failed map leaves nothing to read and nothing to unmap.
        if slot.state.load(Ordering::Acquire) != MAPPED {
            log::debug!("the GPU's times of a frame could not be mapped");
            return;
        }
        match slot.buffer.slice(..).get_mapped_range() {
            Ok(bytes) => {
                let ticks: Vec<u64> = bytes
                    .chunks_exact(wgpu::QUERY_SIZE as usize)
                    .map(|tick| {
                        let mut le = [0; 8];
                        le.copy_from_slice(tick);
                        u64::from_le_bytes(le)
                    })
                    .collect();
                for (&metric, pair) in METRICS
                    .iter()
                    .zip(ticks.chunks_exact(2))
                    .take(slot.passes as usize)
                {
                    if let Some(time) = pass_time(pair[0], pair[1], self.period) {
                        metrics.record(metric, time);
                    }
                }
            }
            Err(error) => log::debug!("the GPU's times of a frame could not be read: {error}"),
        }
        slot.buffer.unmap();
    }

    /// Takes a slot for the frame about to be encoded. With none free the
    /// frame is not measured: [`writes`](Self::writes) gives `None` for it.
    pub(crate) fn begin(&mut self) {
        self.current = self.ring.acquire();
    }

    /// The timestamps the pass of index `pass` ([`SCENE_PASS`] or
    /// [`UI_PASS`]) writes, if the frame is measured.
    pub(crate) fn writes(&self, pass: u32) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        self.current?;
        Some(wgpu::RenderPassTimestampWrites {
            query_set: &self.queries,
            beginning_of_pass_write_index: Some(2 * pass),
            end_of_pass_write_index: Some(2 * pass + 1),
        })
    }

    /// After the passes: resolves the queries of the first `passes` passes
    /// (those encoded, which must be a prefix, as an unwritten query has no
    /// value) and copies them to the frame's slot.
    pub(crate) fn resolve(&mut self, encoder: &mut wgpu::CommandEncoder, passes: u32) {
        let Some(index) = self.current else {
            return;
        };
        let slot = &mut self.slots[index];
        slot.passes = passes;
        // One range from 0: a second one would have to start 256 bytes into
        // the resolve buffer (`QUERY_RESOLVE_BUFFER_ALIGNMENT`).
        encoder.resolve_query_set(&self.queries, 0..2 * passes, &self.resolve, 0);
        encoder.copy_buffer_to_buffer(
            &self.resolve,
            0,
            &slot.buffer,
            0,
            u64::from(2 * passes * wgpu::QUERY_SIZE),
        );
    }

    /// After the submit of the frame: asks for its slot to be mapped. The
    /// callback runs on a later submit or poll (the browser runs it on the
    /// web).
    pub(crate) fn map(&mut self) {
        let Some(index) = self.current.take() else {
            return;
        };
        let slot = &self.slots[index];
        slot.state.store(PENDING, Ordering::Release);
        let state = Arc::clone(&slot.state);
        slot.buffer
            .map_async(wgpu::MapMode::Read, .., move |result| {
                let value = if result.is_ok() { MAPPED } else { FAILED };
                state.store(value, Ordering::Release);
            });
    }
}

/// Which slots are in use: a circular queue, so that results are taken in the
/// order the frames were encoded.
#[derive(Debug, Default)]
struct Ring {
    /// The oldest slot in use.
    head: usize,
    /// How many slots are in use, from `head` on.
    used: usize,
}

impl Ring {
    /// The next free slot, now in use; `None` when all are.
    fn acquire(&mut self) -> Option<usize> {
        if self.used == SLOTS {
            return None;
        }
        let index = (self.head + self.used) % SLOTS;
        self.used += 1;
        Some(index)
    }

    /// Frees and returns the oldest slot in use, if `finished` says it is. A
    /// newer one that finished first waits for it.
    fn take_oldest(&mut self, finished: impl FnOnce(usize) -> bool) -> Option<usize> {
        let index = self.head;
        if self.used == 0 || !finished(index) {
            return None;
        }
        self.head = (self.head + 1) % SLOTS;
        self.used -= 1;
        Some(index)
    }
}

/// The time between two timestamps, `period` nanoseconds a tick; `None` when
/// the end is before the start, which a GPU can report when its clock is reset
/// between the two.
fn pass_time(start: u64, end: u64, period: f32) -> Option<Duration> {
    let ticks = end.checked_sub(start)?;
    let nanos = (ticks as f64 * f64::from(period)).round();
    Some(Duration::from_nanos(nanos as u64))
}

#[cfg(test)]
mod tests {
    use hive_diagnostics::Instant;

    use super::*;
    use crate::test_support::{clear_color, clear_scene, offscreen, read};
    use crate::{Offscreen, UiFrame};

    #[test]
    fn the_ring_gives_the_oldest_first_one_at_a_time() {
        let mut ring = Ring::default();
        assert_eq!(ring.take_oldest(|_| true), None);
        assert_eq!(ring.acquire(), Some(0));
        assert_eq!(ring.acquire(), Some(1));
        // The second finished first: it waits for the first.
        assert_eq!(ring.take_oldest(|slot| slot == 1), None);
        assert_eq!(ring.take_oldest(|_| true), Some(0));
        assert_eq!(ring.take_oldest(|_| true), Some(1));
        assert_eq!(ring.take_oldest(|_| true), None);
    }

    #[test]
    fn a_full_ring_skips_and_wraps_around_once_freed() {
        let mut ring = Ring::default();
        for slot in 0..SLOTS {
            assert_eq!(ring.acquire(), Some(slot));
        }
        assert_eq!(ring.acquire(), None);
        assert_eq!(ring.take_oldest(|_| true), Some(0));
        assert_eq!(ring.acquire(), Some(0));
        assert_eq!(ring.acquire(), None);
        for slot in (1..SLOTS).chain([0]) {
            assert_eq!(ring.take_oldest(|_| true), Some(slot));
        }
        assert_eq!(ring.take_oldest(|_| true), None);
    }

    #[test]
    fn ticks_are_multiplied_by_the_period() {
        assert_eq!(pass_time(100, 1100, 1.0), Some(Duration::from_micros(1)));
        assert_eq!(pass_time(0, 1000, 83.5), Some(Duration::from_nanos(83_500)));
        assert_eq!(pass_time(7, 7, 1.0), Some(Duration::ZERO));
        assert_eq!(pass_time(8, 7, 1.0), None);
    }

    /// Renders one frame, with a rectangle of egui over it if `ui`, and gives
    /// what the frame recorded of the GPU: `(gpu.scene, gpu.ui)`.
    fn frame(target: &mut Offscreen, metrics: &mut Metrics, ui: bool) -> (bool, bool) {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(32.0, 32.0),
            )),
            ..egui::RawInput::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            ui.painter().rect_filled(
                egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(8.0, 8.0)),
                egui::CornerRadius::ZERO,
                egui::Color32::WHITE,
            );
        });
        let primitives =
            ctx.tessellate(std::mem::take(&mut output.shapes), output.pixels_per_point);
        let frame = UiFrame {
            primitives: &primitives,
            textures: &output.textures_delta,
            pixels_per_point: output.pixels_per_point,
            unchanged: false,
        };
        target
            .render(&clear_scene(clear_color()), ui.then_some(frame), metrics)
            .expect("render");
        output.textures_delta.clear();
        metrics.end_frame(Instant::now());
        let recorded = |wanted: Metric| metrics.last_frame().any(|(metric, _)| metric == wanted);
        (recorded(GPU_SCENE), recorded(GPU_UI))
    }

    #[test]
    fn a_render_records_the_times_of_the_one_before() {
        let mut target = offscreen(32, 32);
        // An adapter may lack the feature: then there is nothing to record.
        let timed = target.gpu.timer.is_some();
        let mut metrics = Metrics::new();
        // Each frame's `ui`, and what it must record: the passes of the frame
        // before it.
        let script = [
            (false, (false, false)),
            (false, (timed, false)),
            (true, (timed, false)),
            (false, (timed, timed)),
            (false, (timed, false)),
        ];
        for (index, (ui, expected)) in script.into_iter().enumerate() {
            assert_eq!(
                frame(&mut target, &mut metrics, ui),
                expected,
                "frame {index}"
            );
        }
    }

    #[test]
    fn a_frame_with_no_free_slot_still_renders() {
        let mut target = offscreen(32, 32);
        let Some(timer) = &mut target.gpu.timer else {
            return;
        };
        // All the slots taken by frames that never arrive.
        while timer.ring.acquire().is_some() {}
        let mut metrics = Metrics::new();
        for _ in 0..2 {
            assert_eq!(frame(&mut target, &mut metrics, false), (false, false));
        }
    }

    #[test]
    fn without_the_feature_nothing_is_recorded_and_the_picture_is_the_same() {
        let mut target = offscreen(32, 32);
        let mut metrics = Metrics::new();
        frame(&mut target, &mut metrics, true);
        let timed = read(&target);
        // What `Gpu::new` leaves on an adapter without the feature.
        target.gpu.timer = None;
        for _ in 0..3 {
            assert_eq!(frame(&mut target, &mut metrics, true), (false, false));
        }
        assert_eq!(read(&target), timed);
    }
}

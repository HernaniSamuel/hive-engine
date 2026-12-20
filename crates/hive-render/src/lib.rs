//! `hive-render`, the layer that owns the GPU: the wgpu device, the surface and
//! the frame.
//!
//! This crate implements the "Presentation" layer of `docs/ARCHITECTURE.md`
//! and, from phase 3, its contract 3 (the render graph). Until the graph
//! exists its pass list is a single pass that clears the window to a color.
//!
//! # What it does
//!
//! - [`Renderer::new`]: creates the wgpu instance, the surface of a window, the
//!   adapter and the device, and configures the surface (`Fifo` present mode,
//!   `wgpu::Limits::default()`, no optional features).
//! - [`Renderer::resize`] and [`Renderer::render`]: one frame is one
//!   `render(clear)`; it recovers from an outdated or lost surface by itself and
//!   reports whether anything was shown ([`Presented`]).
//! - [`Offscreen`]: the same frame drawn into a texture on a device with no
//!   window, and [`Offscreen::read_rgba8`], which copies it back to the CPU
//!   (native only). It is what screenshots and the GPU tests use; both
//!   targets encode the frame through one private function, so they cannot
//!   draw differently.
//! - Pure helpers, tested without a GPU: [`surface_formats`], [`clamp_size`] and
//!   [`surface_action`].
//!
//! # What it deliberately does not do
//!
//! - It knows no window library and no `cfg(target_arch = "wasm32")`: it takes
//!   anything that gives raw window and display handles (winit's `Window`
//!   does, on desktop and on the web), and the sizes in physical pixels. Both
//!   differences between native and web belong to `hive-platform`.
//! - It does not recover from a lost device: [`RenderError::DeviceLost`] is
//!   fatal. Recreating the device and its resources waits for the render graph
//!   (phase 3), when passes own GPU resources.
//! - `Offscreen` never skips a frame and has no present mode; reading it back
//!   blocks the thread, so it is not meant for the web's page thread.
//! - It has no frame pacing and no clock: `hive` decides when a frame happens.
//!
//! # Invariants
//!
//! - It depends on no HIVE crate.
//! - The surface is always drawn through an sRGB view of its format, so a
//!   linear color looks the same on every platform: desktop surfaces offer sRGB
//!   formats, web canvases only an sRGB *view* of a plain format.
//! - A surface with a zero width or height is never configured and never drawn.

mod device;
mod frame;
mod offscreen;
mod renderer;
mod surface;

pub use offscreen::Offscreen;
pub use renderer::{Presented, RenderError, Renderer};
pub use surface::{SurfaceAction, SurfaceStatus, clamp_size, surface_action, surface_formats};

//! The winit application: window events in, frames out.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use hive_diagnostics::Metrics;
use hive_platform::IS_WEB;
use hive_platform::time::Instant;
use hive_platform::window::winit::application::ApplicationHandler;
use hive_platform::window::winit::dpi::PhysicalSize;
use hive_platform::window::winit::event::{ElementState, StartCause, WindowEvent};
use hive_platform::window::winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use hive_platform::window::winit::keyboard::PhysicalKey;
use hive_platform::window::winit::window::{Window, WindowId};
use hive_platform::window::{show_fatal_error, spawn, window_attributes};
use hive_render::{Presented, RenderError, Renderer};

use super::buttons::{button_from_key, button_from_mouse};
use super::stats::FrameStats;
use super::{RunError, UserEvent};
use crate::{Frame, Game, Runner};

/// How long a window that reports itself as hidden waits between frames, when
/// the platform sends no `Occluded` event (Windows, Wayland) and only the
/// surface knows. Long enough to cost nothing, short enough that the picture
/// is back within a blink of the window being shown again.
const HIDDEN_FRAME_INTERVAL: Duration = Duration::from_millis(100);

/// What the user sees when the browser cannot give a GPU (ADR 0002).
const NO_WEBGPU: &str = "WebGPU is not available in this browser. HIVE needs a browser with \
                         WebGPU turned on, such as a current Chrome, Edge, Firefox or Safari.";

/// The state of the app loop. Created before the event loop runs; the window
/// and the renderer arrive later, from `resumed` and a user event.
pub(super) struct App<G: Game> {
    runner: Runner<G>,
    title: String,
    proxy: EventLoopProxy<UserEvent>,
    /// Where a fatal error goes for `run` to return it (native).
    failure: Rc<RefCell<Option<RunError>>>,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    frame: Frame,
    /// The window's size in physical pixels, as of the last event.
    size: PhysicalSize<u32>,
    /// Winit reported `Occluded(true)`.
    occluded: bool,
    /// The loop has no size to draw to or no window to show: it asks for no
    /// redraws and the simulation does not advance.
    asleep: bool,
    /// The surface reported itself as not visible; frames run slowly.
    hidden: bool,
    /// When the loop next wakes, while `hidden`.
    next_hidden_frame: Option<Instant>,
    last_frame: Instant,
    stats: FrameStats,
    /// What the renderer (and, from the debug panel on, the loop) measured
    /// over the last second.
    metrics: Metrics,
}

impl<G: Game> App<G> {
    pub(super) fn new(
        runner: Runner<G>,
        title: String,
        proxy: EventLoopProxy<UserEvent>,
        failure: Rc<RefCell<Option<RunError>>>,
    ) -> Self {
        let now = Instant::now();
        Self {
            runner,
            title,
            proxy,
            failure,
            window: None,
            renderer: None,
            frame: Frame::default(),
            size: PhysicalSize::new(0, 0),
            occluded: false,
            asleep: false,
            hidden: false,
            next_hidden_frame: None,
            last_frame: now,
            stats: FrameStats::new(now),
            metrics: Metrics::new(),
        }
    }

    /// Ends the loop with `error`, shown to the user, to be returned by `run`.
    fn fail(&mut self, event_loop: &ActiveEventLoop, error: RunError, message: &str) {
        show_fatal_error(message);
        *self.failure.borrow_mut() = Some(error);
        event_loop.exit();
    }

    /// Follows a new size in physical pixels.
    fn resize(&mut self, size: PhysicalSize<u32>) {
        self.size = size;
        if let Some(renderer) = &mut self.renderer {
            renderer.resize(size.width, size.height);
        }
        self.refresh_sleep();
    }

    /// Puts the loop to sleep or wakes it, from the size and `occluded`.
    ///
    /// Waking resets the last-frame instant, so the time spent asleep is not
    /// handed to the clock, and asks for the first redraw.
    fn refresh_sleep(&mut self) {
        let asleep = self.size.width == 0 || self.size.height == 0 || self.occluded;
        let woke = self.asleep && !asleep;
        self.asleep = asleep;
        if asleep {
            self.hidden = false;
            self.next_hidden_frame = None;
        }
        if woke {
            self.last_frame = Instant::now();
            self.request_redraw();
        }
    }

    fn request_redraw(&self) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    /// One frame: ticks the simulation for the time that passed, presents,
    /// draws, and asks for the next.
    fn redraw(&mut self, event_loop: &ActiveEventLoop) {
        if self.asleep {
            return;
        }
        let now = Instant::now();
        // While the surface is hidden the simulation pauses: the time that
        // passes is dropped, not handed to the clock.
        let elapsed = if self.hidden {
            Duration::ZERO
        } else {
            now.saturating_duration_since(self.last_frame)
        };
        self.last_frame = now;

        let ticks = self.runner.frame(elapsed);
        self.runner.present(&mut self.frame);
        if let Some(report) = self.stats.record(now, ticks) {
            log::info!(
                "{:.2} s: {} ticks, {} frames, at most {} ticks in one frame",
                report.seconds,
                report.ticks,
                report.frames,
                report.max_ticks_in_frame
            );
        }

        if let Some(renderer) = &mut self.renderer {
            let color = self.frame.clear_color;
            match renderer.render([color.r, color.g, color.b], None, &mut self.metrics) {
                Ok(presented) => {
                    self.hidden = presented == Presented::Occluded;
                }
                Err(error) => {
                    let message = error.to_string();
                    self.fail(event_loop, RunError::Render(error), &message);
                    return;
                }
            }
        }
        // Closes the metrics frame, so the window of the last second moves on;
        // nothing reads it until the debug panel.
        self.metrics.end_frame(Instant::now());

        if self.hidden {
            self.next_hidden_frame = Some(Instant::now() + HIDDEN_FRAME_INTERVAL);
        } else {
            self.next_hidden_frame = None;
            self.request_redraw();
        }
    }

    /// The renderer finished starting up, or failed to.
    fn renderer_ready(
        &mut self,
        event_loop: &ActiveEventLoop,
        result: Result<Renderer, RenderError>,
    ) {
        match result {
            Ok(mut renderer) => {
                // The canvas may have been laid out since the renderer began
                // to start, so the size it was given can be stale.
                if let Some(window) = &self.window {
                    self.size = window.inner_size();
                }
                renderer.resize(self.size.width, self.size.height);
                self.renderer = Some(renderer);
                self.refresh_sleep();
            }
            Err(error) => {
                log::error!("{error}");
                let message = match &error {
                    // Without `navigator.gpu` wgpu fails at the surface, and
                    // a browser that has it but no adapter fails at the next
                    // two: to the user it is all "no WebGPU".
                    RenderError::Surface(_) | RenderError::Adapter(_) | RenderError::Device(_)
                        if IS_WEB =>
                    {
                        NO_WEBGPU.to_owned()
                    }
                    _ => error.to_string(),
                };
                self.fail(event_loop, RunError::Render(error), &message);
            }
        }
    }
}

impl<G: Game> ApplicationHandler<UserEvent> for App<G> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        // Only the first `resumed` makes a window; later ones (a platform
        // that suspends and resumes) keep it.
        if self.window.is_some() {
            return;
        }
        let window = match event_loop.create_window(window_attributes(&self.title)) {
            Ok(window) => Arc::new(window),
            Err(error) => {
                let message = format!("cannot create the window: {error}");
                self.fail(event_loop, RunError::Window(Box::new(error)), &message);
                return;
            }
        };
        self.size = window.inner_size();
        self.window = Some(Arc::clone(&window));
        self.last_frame = Instant::now();
        self.refresh_sleep();
        if !self.asleep {
            self.request_redraw();
        }

        // On the web this returns at once and the renderer arrives later; on
        // desktop it blocks until the renderer is ready. Either way it comes
        // back as a user event.
        let proxy = self.proxy.clone();
        let size = self.size;
        spawn(async move {
            let renderer = Renderer::new(window, size.width, size.height).await;
            // The loop having ended is the only way this fails, and then
            // nobody is left to care.
            let _ = proxy.send_event(UserEvent::Renderer(renderer));
        });
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        let UserEvent::Renderer(result) = event;
        self.renderer_ready(event_loop, result);
    }

    fn new_events(&mut self, _event_loop: &ActiveEventLoop, cause: StartCause) {
        if matches!(cause, StartCause::ResumeTimeReached { .. }) && self.hidden && !self.asleep {
            self.request_redraw();
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        if self.window.as_ref().map(|w| w.id()) != Some(window_id) {
            return;
        }
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => self.resize(size),
            WindowEvent::ScaleFactorChanged { .. } => {
                if let Some(window) = &self.window {
                    let size = window.inner_size();
                    self.resize(size);
                }
            }
            WindowEvent::Occluded(occluded) => {
                self.occluded = occluded;
                self.refresh_sleep();
            }
            WindowEvent::Focused(false) => self.runner.input_focus_lost(),
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } => {
                if let PhysicalKey::Code(code) = event.physical_key
                    && let Some(button) = button_from_key(code)
                {
                    let down = event.state == ElementState::Pressed;
                    self.runner.input_button(button, down, event.repeat);
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if let Some(button) = button_from_mouse(button) {
                    let down = state == ElementState::Pressed;
                    self.runner.input_button(button, down, false);
                }
            }
            WindowEvent::RedrawRequested => self.redraw(event_loop),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let flow = match self.next_hidden_frame {
            Some(deadline) if !self.asleep => ControlFlow::WaitUntil(deadline),
            _ => ControlFlow::Wait,
        };
        event_loop.set_control_flow(flow);
    }
}

//! When the engine owns the cursor: the rules of the mouse capture, as a state
//! machine that knows no window.
//!
//! A left click in the window, outside the debug panel, captures the cursor;
//! while it is captured mouse motion turns the view (`Runner::input_look`,
//! ADR 0009). Escape, losing the focus, or the browser leaving or refusing
//! pointer lock releases it. [`CursorCapture`] decides; `app.rs` does what it
//! says (`set_cursor_grab`, `set_cursor_visible`) and feeds it the events.
//!
//! The capturing click and the releasing Escape belong to the engine: neither
//! reaches the game. Everything else goes on as before.

use hive_platform::window::winit::event::{ElementState, WindowEvent};

use crate::math::Vec2;

/// What the app does after [`CursorCapture::on_left_press`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Grab {
    /// Grab the cursor now (and call [`CursorCapture::on_grab_failed`] if the
    /// window refuses). The click was the engine's: the game never sees it.
    Capture,
    /// Nothing to grab. The click goes on to egui's and the game's usual rules.
    None,
}

/// Whether the cursor is captured, and what each event does to that.
///
/// Capture is optimistic: [`on_left_press`](Self::on_left_press) counts as
/// captured at once, and the app reports back with
/// [`on_grab_failed`](Self::on_grab_failed) if the window said no. On the web
/// a lock request is answered later, by an event the app turns into
/// [`on_lock_lost`](Self::on_lock_lost) (a refusal) or not at all (a grant).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct CursorCapture {
    captured: bool,
    /// The window has refused a grab before, and the app already said so.
    refused: bool,
}

impl CursorCapture {
    pub(super) fn new() -> Self {
        Self::default()
    }

    /// Whether the cursor is captured.
    pub(super) fn is_captured(self) -> bool {
        self.captured
    }

    /// The mouse moved by `delta`. Returns the motion the game gets: all of it
    /// while captured, none otherwise, since the web reports every pointer
    /// move, locked or not.
    pub(super) fn motion(self, delta: Vec2) -> Option<Vec2> {
        self.captured.then_some(delta)
    }

    /// The left button went down. `egui_took` says whether the debug panel
    /// consumed the press (the pointer is over it).
    ///
    /// A press egui did not take, while not captured, captures. While captured
    /// a press is the game's, and a press egui took is egui's.
    pub(super) fn on_left_press(&mut self, egui_took: bool) -> Grab {
        if self.captured || egui_took {
            return Grab::None;
        }
        self.captured = true;
        Grab::Capture
    }

    /// The window refused both grab modes: stay as if the click never was.
    /// Returns whether this is the first refusal, which the app logs (and the
    /// ones after it do not, or every click would).
    pub(super) fn on_grab_failed(&mut self) -> bool {
        self.captured = false;
        !std::mem::replace(&mut self.refused, true)
    }

    /// Escape went down. Returns whether the engine took it: it was captured
    /// and now is not, and the app releases the cursor and does not give the
    /// key to the game. Uncaptured, Escape is the game's like any key.
    pub(super) fn on_escape(&mut self) -> bool {
        self.release()
    }

    /// The window lost the keyboard focus. Returns whether the app must
    /// release the cursor.
    pub(super) fn on_focus_lost(&mut self) -> bool {
        self.release()
    }

    /// The platform says the lock is gone (the browser left pointer lock on
    /// its own, or refused the request). Returns whether the app must release
    /// the cursor; a loss reported while uncaptured (the echo of our own
    /// release) changes nothing.
    pub(super) fn on_lock_lost(&mut self) -> bool {
        self.release()
    }

    /// Becomes uncaptured; returns whether it was captured.
    fn release(&mut self) -> bool {
        std::mem::replace(&mut self.captured, false)
    }
}

/// Whether egui must not see `event` while the cursor is captured: pointer
/// events, so that the panel does not react to a hidden, locked cursor.
///
/// A button release is the exception, for the reason a release always reaches
/// the game: egui saw the capturing press, and would otherwise think the
/// button still down.
pub(super) fn hidden_from_egui(event: &WindowEvent) -> bool {
    match event {
        WindowEvent::MouseInput {
            state: ElementState::Released,
            ..
        } => false,
        WindowEvent::CursorMoved { .. }
        | WindowEvent::CursorEntered { .. }
        | WindowEvent::CursorLeft { .. }
        | WindowEvent::MouseWheel { .. }
        | WindowEvent::MouseInput { .. }
        | WindowEvent::Touch(_)
        | WindowEvent::TouchpadPressure { .. }
        | WindowEvent::PinchGesture { .. }
        | WindowEvent::PanGesture { .. }
        | WindowEvent::DoubleTapGesture { .. }
        | WindowEvent::RotationGesture { .. } => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use hive_platform::window::winit::event::{
        DeviceId, MouseButton, MouseScrollDelta, TouchPhase,
    };

    use super::*;

    fn captured() -> CursorCapture {
        let mut capture = CursorCapture::new();
        assert_eq!(capture.on_left_press(false), Grab::Capture);
        capture
    }

    #[test]
    fn a_left_press_egui_does_not_take_captures() {
        let mut capture = CursorCapture::new();
        assert!(!capture.is_captured());
        assert_eq!(capture.on_left_press(false), Grab::Capture);
        assert!(capture.is_captured());
    }

    #[test]
    fn a_left_press_egui_takes_does_not_capture() {
        let mut capture = CursorCapture::new();
        assert_eq!(capture.on_left_press(true), Grab::None);
        assert!(!capture.is_captured());
    }

    #[test]
    fn a_left_press_while_captured_is_the_games() {
        let mut capture = captured();
        assert_eq!(capture.on_left_press(false), Grab::None);
        assert!(capture.is_captured());
    }

    #[test]
    fn escape_while_captured_releases_and_is_taken() {
        let mut capture = captured();
        assert!(capture.on_escape());
        assert!(!capture.is_captured());
    }

    #[test]
    fn escape_while_uncaptured_is_the_games() {
        let mut capture = CursorCapture::new();
        assert!(!capture.on_escape());
        assert!(!capture.is_captured());
    }

    #[test]
    fn losing_the_focus_releases() {
        let mut capture = captured();
        assert!(capture.on_focus_lost());
        assert!(!capture.is_captured());
        // Nothing to release the second time.
        assert!(!capture.on_focus_lost());
    }

    #[test]
    fn a_reported_loss_or_refusal_of_the_lock_releases() {
        let mut capture = captured();
        assert!(capture.on_lock_lost());
        assert!(!capture.is_captured());
        // The echo of the app's own release changes nothing.
        assert!(!capture.on_lock_lost());
        assert!(!capture.is_captured());
    }

    #[test]
    fn a_window_that_refuses_both_grab_modes_stays_uncaptured() {
        let mut capture = CursorCapture::new();
        assert_eq!(capture.on_left_press(false), Grab::Capture);
        assert!(capture.on_grab_failed(), "the first refusal is reported");
        assert!(!capture.is_captured());
        // A later click tries again, and its refusal is not reported again.
        assert_eq!(capture.on_left_press(false), Grab::Capture);
        assert!(!capture.on_grab_failed());
    }

    #[test]
    fn motion_reaches_the_game_only_while_captured() {
        let delta = Vec2::new(3.0, -2.0);
        let mut capture = CursorCapture::new();
        assert_eq!(capture.motion(delta), None, "at the start");
        assert_eq!(capture.on_left_press(true), Grab::None);
        assert_eq!(capture.motion(delta), None, "after a click on the panel");
        capture.on_left_press(false);
        let _ = capture.on_grab_failed();
        assert_eq!(capture.motion(delta), None, "after a refused grab");
        capture.on_left_press(false);
        assert_eq!(capture.motion(delta), Some(delta), "while captured");
        capture.on_escape();
        assert_eq!(capture.motion(delta), None, "after Escape");
        capture.on_left_press(false);
        capture.on_focus_lost();
        assert_eq!(capture.motion(delta), None, "after losing the focus");
        capture.on_left_press(false);
        capture.on_lock_lost();
        assert_eq!(capture.motion(delta), None, "after the lock was lost");
    }

    #[test]
    fn it_captures_again_after_a_release() {
        let mut capture = captured();
        capture.on_escape();
        assert_eq!(capture.on_left_press(false), Grab::Capture);
        assert!(capture.is_captured());
    }

    #[test]
    fn egui_sees_no_pointer_events_while_captured_except_releases() {
        let device_id = DeviceId::dummy();
        let position = hive_platform::window::winit::dpi::PhysicalPosition::new(1.0, 2.0);
        for event in [
            WindowEvent::CursorMoved {
                device_id,
                position,
            },
            WindowEvent::CursorEntered { device_id },
            WindowEvent::CursorLeft { device_id },
            WindowEvent::MouseWheel {
                device_id,
                delta: MouseScrollDelta::LineDelta(0.0, 1.0),
                phase: TouchPhase::Moved,
            },
            WindowEvent::MouseInput {
                device_id,
                state: ElementState::Pressed,
                button: MouseButton::Left,
            },
        ] {
            assert!(hidden_from_egui(&event), "{event:?}");
        }
        let release = WindowEvent::MouseInput {
            device_id,
            state: ElementState::Released,
            button: MouseButton::Left,
        };
        assert!(!hidden_from_egui(&release));
        assert!(!hidden_from_egui(&WindowEvent::Focused(false)));
        assert!(!hidden_from_egui(&WindowEvent::Resized(
            hive_platform::window::winit::dpi::PhysicalSize::new(1, 1)
        )));
    }
}

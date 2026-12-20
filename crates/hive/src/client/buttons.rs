//! The translation from winit's keys and mouse buttons to [`Button`].

use hive_platform::window::winit::event::MouseButton;
use hive_platform::window::winit::keyboard::KeyCode;

use crate::Button;

/// The [`Button`] of a physical key, or `None` for a key the engine does not
/// offer (numpad, media keys, punctuation, ...: ADR 0005 leaves them out of M0).
pub(crate) fn button_from_key(key: KeyCode) -> Option<Button> {
    Some(match key {
        KeyCode::KeyA => Button::A,
        KeyCode::KeyB => Button::B,
        KeyCode::KeyC => Button::C,
        KeyCode::KeyD => Button::D,
        KeyCode::KeyE => Button::E,
        KeyCode::KeyF => Button::F,
        KeyCode::KeyG => Button::G,
        KeyCode::KeyH => Button::H,
        KeyCode::KeyI => Button::I,
        KeyCode::KeyJ => Button::J,
        KeyCode::KeyK => Button::K,
        KeyCode::KeyL => Button::L,
        KeyCode::KeyM => Button::M,
        KeyCode::KeyN => Button::N,
        KeyCode::KeyO => Button::O,
        KeyCode::KeyP => Button::P,
        KeyCode::KeyQ => Button::Q,
        KeyCode::KeyR => Button::R,
        KeyCode::KeyS => Button::S,
        KeyCode::KeyT => Button::T,
        KeyCode::KeyU => Button::U,
        KeyCode::KeyV => Button::V,
        KeyCode::KeyW => Button::W,
        KeyCode::KeyX => Button::X,
        KeyCode::KeyY => Button::Y,
        KeyCode::KeyZ => Button::Z,
        KeyCode::Digit0 => Button::Digit0,
        KeyCode::Digit1 => Button::Digit1,
        KeyCode::Digit2 => Button::Digit2,
        KeyCode::Digit3 => Button::Digit3,
        KeyCode::Digit4 => Button::Digit4,
        KeyCode::Digit5 => Button::Digit5,
        KeyCode::Digit6 => Button::Digit6,
        KeyCode::Digit7 => Button::Digit7,
        KeyCode::Digit8 => Button::Digit8,
        KeyCode::Digit9 => Button::Digit9,
        KeyCode::Space => Button::Space,
        KeyCode::Enter => Button::Enter,
        KeyCode::Escape => Button::Escape,
        KeyCode::Tab => Button::Tab,
        KeyCode::Backspace => Button::Backspace,
        KeyCode::ArrowUp => Button::ArrowUp,
        KeyCode::ArrowDown => Button::ArrowDown,
        KeyCode::ArrowLeft => Button::ArrowLeft,
        KeyCode::ArrowRight => Button::ArrowRight,
        KeyCode::ShiftLeft => Button::LeftShift,
        KeyCode::ShiftRight => Button::RightShift,
        KeyCode::ControlLeft => Button::LeftControl,
        KeyCode::ControlRight => Button::RightControl,
        KeyCode::AltLeft => Button::LeftAlt,
        KeyCode::AltRight => Button::RightAlt,
        KeyCode::F1 => Button::F1,
        KeyCode::F2 => Button::F2,
        KeyCode::F3 => Button::F3,
        KeyCode::F4 => Button::F4,
        KeyCode::F5 => Button::F5,
        KeyCode::F6 => Button::F6,
        KeyCode::F7 => Button::F7,
        KeyCode::F8 => Button::F8,
        KeyCode::F9 => Button::F9,
        KeyCode::F10 => Button::F10,
        KeyCode::F11 => Button::F11,
        KeyCode::F12 => Button::F12,
        _ => return None,
    })
}

/// The [`Button`] of a mouse button, or `None` for back, forward and the
/// extra buttons.
pub(crate) fn button_from_mouse(button: MouseButton) -> Option<Button> {
    match button {
        MouseButton::Left => Some(Button::MouseLeft),
        MouseButton::Right => Some(Button::MouseRight),
        MouseButton::Middle => Some(Button::MouseMiddle),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_and_digits_translate() {
        assert_eq!(button_from_key(KeyCode::KeyA), Some(Button::A));
        assert_eq!(button_from_key(KeyCode::KeyZ), Some(Button::Z));
        assert_eq!(button_from_key(KeyCode::Digit0), Some(Button::Digit0));
        assert_eq!(button_from_key(KeyCode::Digit9), Some(Button::Digit9));
    }

    #[test]
    fn named_keys_translate() {
        assert_eq!(button_from_key(KeyCode::Space), Some(Button::Space));
        assert_eq!(button_from_key(KeyCode::ArrowLeft), Some(Button::ArrowLeft));
        assert_eq!(button_from_key(KeyCode::F12), Some(Button::F12));
    }

    #[test]
    fn modifiers_keep_their_side() {
        assert_eq!(button_from_key(KeyCode::ShiftLeft), Some(Button::LeftShift));
        assert_eq!(
            button_from_key(KeyCode::ShiftRight),
            Some(Button::RightShift)
        );
        assert_eq!(
            button_from_key(KeyCode::ControlLeft),
            Some(Button::LeftControl)
        );
        assert_eq!(
            button_from_key(KeyCode::ControlRight),
            Some(Button::RightControl)
        );
        assert_eq!(button_from_key(KeyCode::AltLeft), Some(Button::LeftAlt));
        assert_eq!(button_from_key(KeyCode::AltRight), Some(Button::RightAlt));
    }

    #[test]
    fn mouse_buttons_translate() {
        assert_eq!(
            button_from_mouse(MouseButton::Left),
            Some(Button::MouseLeft)
        );
        assert_eq!(
            button_from_mouse(MouseButton::Right),
            Some(Button::MouseRight)
        );
        assert_eq!(
            button_from_mouse(MouseButton::Middle),
            Some(Button::MouseMiddle)
        );
    }

    #[test]
    fn unmapped_keys_and_buttons_give_none() {
        assert_eq!(button_from_key(KeyCode::Numpad1), None);
        assert_eq!(button_from_key(KeyCode::NumpadEnter), None);
        assert_eq!(button_from_key(KeyCode::Minus), None);
        assert_eq!(button_from_mouse(MouseButton::Back), None);
        assert_eq!(button_from_mouse(MouseButton::Other(7)), None);
    }
}

//! Turns button events into the per-tick input the simulation receives.

use std::collections::HashMap;

use crate::{ActionDef, ActionId, ActionSet, Button, Tick, TickInput};

/// Collects button events between ticks and hands them out as a [`TickInput`].
///
/// It is built from the actions a game declared, so it knows which button
/// drives which action; events for any other button are dropped. It has no
/// notion of time: the loop calls [`take`](Self::take) once per tick, and every
/// event since the previous call is folded into that one input, so a tap
/// shorter than a tick is never lost (ADR 0005).
#[derive(Clone, Debug)]
pub struct InputCollector {
    bindings: HashMap<Button, ActionId>,
    /// Actions held right now.
    down: ActionSet,
    /// Actions that went down since the last `take`.
    pressed: ActionSet,
    /// Actions that went up since the last `take`.
    released: ActionSet,
}

impl InputCollector {
    /// A collector for `actions`, each bound to its default button.
    ///
    /// The action at position `i` gets the [`ActionId`] with index `i`, as
    /// [`Setup::action`](crate::Setup::action) hands them out.
    pub fn new(actions: &[ActionDef]) -> Self {
        let bindings = actions
            .iter()
            .enumerate()
            // `Setup` allows 256 actions, so the index always fits in a `u8`.
            .map(|(index, action)| (action.default, ActionId::new(index as u8)))
            .collect();
        Self {
            bindings,
            down: ActionSet::new(),
            pressed: ActionSet::new(),
            released: ActionSet::new(),
        }
    }

    /// Records that `button` went down (`down`) or up.
    ///
    /// `repeat` is the operating system's key repeat: it is ignored, since a
    /// held button is already in `down`. A press of a button already held, or
    /// a release of one that is not, changes nothing either, so `pressed` and
    /// `released` are always real transitions.
    pub fn button(&mut self, button: Button, down: bool, repeat: bool) {
        if repeat {
            return;
        }
        let Some(&id) = self.bindings.get(&button) else {
            return;
        };
        match (down, self.down.contains(id)) {
            (true, false) => {
                self.down.insert(id);
                self.pressed.insert(id);
            }
            (false, true) => {
                self.down.remove(id);
                self.released.insert(id);
            }
            _ => {}
        }
    }

    /// The window lost the keyboard: every held action is released.
    ///
    /// Without this, a key let go while another window had the focus would
    /// stay down for ever. The next [`take`](Self::take) shows those actions as
    /// `released` and none as `down`.
    pub fn focus_lost(&mut self) {
        for index in 0..=u8::MAX {
            let id = ActionId::new(index);
            if self.down.contains(id) {
                self.released.insert(id);
            }
        }
        self.down = ActionSet::new();
    }

    /// The input of tick `tick`: what is held now, and what went down and up
    /// since the previous call, which this call forgets.
    pub fn take(&mut self, tick: Tick) -> TickInput {
        TickInput {
            tick,
            down: self.down,
            pressed: std::mem::take(&mut self.pressed),
            released: std::mem::take(&mut self.released),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collector() -> (InputCollector, ActionId, ActionId) {
        let actions = [
            ActionDef {
                name: "test:jump".to_owned(),
                default: Button::Space,
            },
            ActionDef {
                name: "test:fire".to_owned(),
                default: Button::MouseLeft,
            },
        ];
        (
            InputCollector::new(&actions),
            ActionId::new(0),
            ActionId::new(1),
        )
    }

    #[test]
    fn press_and_release_before_a_take_show_as_pressed_and_released_not_down() {
        let (mut input, jump, fire) = collector();
        input.button(Button::Space, true, false);
        input.button(Button::Space, false, false);
        let taken = input.take(Tick(4));
        assert_eq!(taken.tick, Tick(4));
        assert!(taken.pressed(jump) && taken.released(jump));
        assert!(!taken.down(jump));
        assert!(!taken.pressed(fire) && !taken.released(fire) && !taken.down(fire));
    }

    #[test]
    fn a_held_button_stays_down_and_is_pressed_once() {
        let (mut input, jump, _) = collector();
        input.button(Button::Space, true, false);
        let first = input.take(Tick(0));
        assert!(first.down(jump) && first.pressed(jump));
        let second = input.take(Tick(1));
        assert!(second.down(jump) && !second.pressed(jump) && !second.released(jump));
        input.button(Button::Space, false, false);
        let third = input.take(Tick(2));
        assert!(!third.down(jump) && third.released(jump) && !third.pressed(jump));
    }

    #[test]
    fn a_key_repeat_changes_nothing() {
        let (mut input, jump, _) = collector();
        input.button(Button::Space, true, false);
        input.take(Tick(0));
        // Repeats of a held key, and a repeat that arrives with no press seen.
        input.button(Button::Space, true, true);
        input.button(Button::Space, false, true);
        let taken = input.take(Tick(1));
        assert!(taken.down(jump) && !taken.pressed(jump) && !taken.released(jump));
    }

    #[test]
    fn an_unbound_button_changes_nothing() {
        let (mut input, _, _) = collector();
        input.button(Button::Z, true, false);
        input.button(Button::Z, false, false);
        assert_eq!(input.take(Tick(0)), TickInput::default());
    }

    #[test]
    fn a_press_of_a_held_button_or_release_of_a_free_one_is_not_a_transition() {
        let (mut input, jump, _) = collector();
        input.button(Button::Space, false, false);
        assert_eq!(input.take(Tick(0)), TickInput::default());
        input.button(Button::Space, true, false);
        input.take(Tick(1));
        input.button(Button::Space, true, false);
        let taken = input.take(Tick(2));
        assert!(taken.down(jump) && !taken.pressed(jump));
    }

    #[test]
    fn focus_lost_releases_every_held_action() {
        let (mut input, jump, fire) = collector();
        input.button(Button::Space, true, false);
        input.button(Button::MouseLeft, true, false);
        input.take(Tick(0));
        input.focus_lost();
        let taken = input.take(Tick(1));
        assert!(taken.released(jump) && taken.released(fire));
        assert!(!taken.down(jump) && !taken.down(fire));
        // The release after the focus came back is not a second one.
        input.button(Button::Space, false, false);
        let later = input.take(Tick(2));
        assert!(later.released.is_empty() && later.down.is_empty());
    }

    #[test]
    fn focus_lost_with_nothing_held_does_nothing() {
        let (mut input, _, _) = collector();
        input.focus_lost();
        assert_eq!(input.take(Tick(0)), TickInput::default());
    }

    #[test]
    fn take_forgets_pressed_and_released() {
        let (mut input, jump, _) = collector();
        input.button(Button::Space, true, false);
        input.button(Button::Space, false, false);
        input.take(Tick(0));
        let again = input.take(Tick(1));
        assert!(!again.pressed(jump) && !again.released(jump));
    }
}

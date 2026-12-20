//! Buttons, actions and the per-tick input snapshot (ADR 0005, 0007).

use crate::param::{ParamChanges, ParamId};

/// The number of actions a game can declare, and the bits of an [`ActionSet`].
pub(crate) const MAX_ACTIONS: usize = 256;

/// A physical button an action can be bound to: a key or a mouse button.
///
/// Games never see windowing-library key types; the engine translates them
/// to `Button` and then to actions. Keys are named by position on a US layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)] // The variants are the buttons their names say.
pub enum Button {
    A,
    B,
    C,
    D,
    E,
    F,
    G,
    H,
    I,
    J,
    K,
    L,
    M,
    N,
    O,
    P,
    Q,
    R,
    S,
    T,
    U,
    V,
    W,
    X,
    Y,
    Z,
    /// The digit `0` of the top row (not the numpad).
    Digit0,
    Digit1,
    Digit2,
    Digit3,
    Digit4,
    Digit5,
    Digit6,
    Digit7,
    Digit8,
    Digit9,
    Space,
    Enter,
    Escape,
    Tab,
    Backspace,
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    LeftShift,
    RightShift,
    LeftControl,
    RightControl,
    LeftAlt,
    RightAlt,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
    MouseLeft,
    MouseRight,
    MouseMiddle,
}

/// The number of a simulation tick, counted from 0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Tick(pub u64);

/// A handle to an action a game declared with [`Setup::action`](crate::Setup::action).
///
/// A game cannot make one up: the engine hands them out in declaration order,
/// from 0, so an `ActionId` is always a valid bit of an [`ActionSet`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ActionId(u8);

impl ActionId {
    pub(crate) const fn new(index: u8) -> Self {
        Self(index)
    }

    /// The position of the action in declaration order, from 0.
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

/// A set of actions: a bit per [`ActionId`], 256 in all.
///
/// Fixed-size plain data, so a [`TickInput`] is cheap to copy and to send.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ActionSet([u64; MAX_ACTIONS / 64]);

impl ActionSet {
    /// The empty set.
    pub const fn new() -> Self {
        Self([0; MAX_ACTIONS / 64])
    }

    /// Whether `id` is in the set.
    pub const fn contains(&self, id: ActionId) -> bool {
        self.0[id.index() / 64] & (1 << (id.index() % 64)) != 0
    }

    /// Adds `id` to the set.
    pub const fn insert(&mut self, id: ActionId) {
        self.0[id.index() / 64] |= 1 << (id.index() % 64);
    }

    /// Removes `id` from the set.
    pub const fn remove(&mut self, id: ActionId) {
        self.0[id.index() / 64] &= !(1 << (id.index() % 64));
    }

    /// Whether no action is in the set.
    pub const fn is_empty(&self) -> bool {
        self.0[0] | self.0[1] | self.0[2] | self.0[3] == 0
    }
}

/// The input of one tick: the command the simulation applies (ADR 0004, 0005).
///
/// Built from every input event since the previous tick, so a tap shorter than
/// a tick is never lost: it shows as `pressed` and `released` on the same tick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TickInput {
    /// The number of the tick this input is for.
    pub tick: Tick,
    /// Actions held when the input was taken.
    pub down: ActionSet,
    /// Actions that went down at least once since the previous tick.
    pub pressed: ActionSet,
    /// Actions that went up at least once since the previous tick.
    pub released: ActionSet,
    /// Parameters changed since the previous tick; the first tick carries
    /// every parameter (ADR 0007).
    pub params: ParamChanges,
}

impl TickInput {
    /// Whether `id` was held when the input was taken.
    pub const fn down(&self, id: ActionId) -> bool {
        self.down.contains(id)
    }

    /// Whether `id` went down since the previous tick.
    pub const fn pressed(&self, id: ActionId) -> bool {
        self.pressed.contains(id)
    }

    /// Whether `id` went up since the previous tick.
    pub const fn released(&self, id: ActionId) -> bool {
        self.released.contains(id)
    }

    /// The new value of parameter `id` if it changed since the previous tick
    /// (on the first tick: its value then, which is its default unless a tool
    /// changed it before), and `None` otherwise.
    pub fn param(&self, id: ParamId) -> Option<f32> {
        self.params.get(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_set_holds_ids_at_word_boundaries() {
        for index in [0_u8, 63, 64, 255] {
            let id = ActionId::new(index);
            let mut set = ActionSet::new();
            assert!(set.is_empty());
            assert!(!set.contains(id));
            set.insert(id);
            assert!(set.contains(id));
            assert!(!set.is_empty());
            // No other bit moved with it.
            for other in [0_u8, 63, 64, 255] {
                assert_eq!(set.contains(ActionId::new(other)), other == index);
            }
            set.remove(id);
            assert!(!set.contains(id));
            assert!(set.is_empty());
        }
    }

    #[test]
    fn tick_input_reads_its_three_sets() {
        let (a, b, c) = (ActionId::new(1), ActionId::new(70), ActionId::new(200));
        let mut input = TickInput::default();
        input.down.insert(a);
        input.pressed.insert(b);
        input.released.insert(c);
        assert!(input.down(a) && !input.down(b) && !input.down(c));
        assert!(input.pressed(b) && !input.pressed(a));
        assert!(input.released(c) && !input.released(a));
    }

    #[test]
    fn tick_input_reads_a_changed_parameter() {
        let (a, b) = (ParamId::new(0), ParamId::new(31));
        let mut input = TickInput::default();
        assert_eq!((input.param(a), input.param(b)), (None, None));
        input.params.set(b, 0.25);
        assert_eq!((input.param(a), input.param(b)), (None, Some(0.25)));
    }
}

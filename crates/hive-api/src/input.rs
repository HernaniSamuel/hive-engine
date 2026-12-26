//! Buttons, actions and the per-tick input snapshot (ADR 0005, 0007).

use glam::Vec2;

use crate::param::{ParamChanges, ParamId};

/// The number of actions a game can declare, and the bits of an [`ActionSet`].
pub const MAX_ACTIONS: usize = 256;

/// A physical button an action can be bound to: a key or a mouse button.
///
/// Games never see windowing-library key types; the engine translates them
/// to `Button` and then to actions. Keys are named by position on a US layout.
///
/// On the web, the keys the browser keeps for itself never arrive: F5, F12,
/// and R, I, J or C pressed with the browser's shortcut modifiers (see
/// `hive_platform::run_event_loop`).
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
    /// Not a key to hold in a game for the web: a browser keeps some
    /// shortcuts with Control for itself, and Control with W closes the tab,
    /// even while the mouse is captured.
    LeftControl,
    /// As [`LeftControl`](Self::LeftControl).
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
/// The engine hands them out in declaration order, from 0. One can be made
/// from any number, and every number is a valid bit of an [`ActionSet`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ActionId(u8);

impl ActionId {
    /// The handle of the action at position `index` of the declarations.
    pub const fn new(index: u8) -> Self {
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

    /// The bits, lowest ids first, for the encoding.
    pub(crate) const fn words(&self) -> [u64; MAX_ACTIONS / 64] {
        self.0
    }

    /// The set of the bits of [`words`](Self::words).
    pub(crate) const fn from_words(words: [u64; MAX_ACTIONS / 64]) -> Self {
        Self(words)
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

/// Mouse motion summed over some span of time (ADR 0009): `x` to the right,
/// `y` downwards, in the units of the platform's raw mouse motion (they differ
/// by platform, mouse and display scaling, so a game scales them by its own
/// sensitivity).
///
/// The two `f32`s are kept as their bits, so a `Look` is `Eq` and a
/// [`TickInput`] stays `Eq`, as ADR 0005 wants for comparing and replaying
/// commands. The engine never makes a NaN (see
/// `InputCollector::look` in `hive`); a `Look` built by
/// hand from one compares by bits, so equal values are bit-for-bit equal
/// (`0.0` and `-0.0` differ).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Look {
    x: u32,
    y: u32,
}

impl Look {
    /// No motion.
    pub const ZERO: Self = Self { x: 0, y: 0 };

    /// A motion of `delta`: `x` to the right, `y` downwards.
    pub const fn new(delta: Vec2) -> Self {
        Self {
            x: delta.x.to_bits(),
            y: delta.y.to_bits(),
        }
    }

    /// The motion: `x` to the right, `y` downwards.
    pub const fn delta(self) -> Vec2 {
        Vec2::new(f32::from_bits(self.x), f32::from_bits(self.y))
    }
}

/// How loud the player's voice is, from 0 (silence, or no microphone) to 1, the
/// loudest a microphone gives (ADR 0029).
///
/// It is input like a button: the engine measures it and a game reads it as
/// [`TickInput::voice`]. The samples themselves never reach a game.
///
/// The `f32` is kept as its bits, as in [`Look`], so a [`TickInput`] stays
/// `Eq`. [`new`](Self::new) is the only way to make one, so the value is always
/// a number from 0 to 1, and equal loudnesses have equal bits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Loudness(u32);

impl Loudness {
    /// Silence.
    pub const ZERO: Self = Self(0);

    /// A loudness of `value`, clamped to `0.0..=1.0`; a NaN is taken as 0.
    pub fn new(value: f32) -> Self {
        // Not `clamp`, which lets a NaN and a -0.0 through: -0.0 has other bits
        // than `ZERO`.
        if value > 0.0 {
            Self(value.min(1.0).to_bits())
        } else {
            Self::ZERO
        }
    }

    /// The loudness, from 0 to 1.
    pub const fn get(self) -> f32 {
        f32::from_bits(self.0)
    }
}

/// What [`Game::present`](crate::Game::present) receives besides the frame to
/// fill (ADR 0009).
///
/// Plain data, so later present-only inputs (a cursor position, the window's
/// aspect) can join it without another break of the signature.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PresentInput {
    /// How far the present lies between the previous tick (0) and the latest
    /// one (1), in `[0, 1)`.
    pub alpha: f32,
    /// The mouse motion collected since the latest tick's input was taken,
    /// which the next tick receives as [`TickInput::look`]. A game shows its
    /// view as its latest orientation plus this motion, through the same
    /// function the tick uses, and does not interpolate orientation.
    pub look: Look,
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
    /// The mouse motion summed since the previous tick's input was taken
    /// (ADR 0009); zero while the engine has not captured the cursor.
    pub look: Look,
    /// How loud the player's voice was: the highest heard since the previous
    /// tick's input was taken, or that tick's again if nothing was heard since,
    /// so the ticks of one frame agree (ADR 0029). Zero until the engine has a
    /// microphone open and has measured something.
    pub voice: Loudness,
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
    fn look_round_trips_its_values_and_zero_is_the_default() {
        for delta in [
            Vec2::ZERO,
            Vec2::new(1.5, -2.25),
            Vec2::new(-0.0, 1e-30),
            Vec2::new(f32::MAX, f32::MIN_POSITIVE),
        ] {
            let look = Look::new(delta);
            assert_eq!(look.delta().x.to_bits(), delta.x.to_bits());
            assert_eq!(look.delta().y.to_bits(), delta.y.to_bits());
        }
        assert_eq!(Look::default(), Look::ZERO);
        assert_eq!(Look::ZERO.delta(), Vec2::ZERO);
        assert_ne!(
            Look::new(Vec2::new(1.0, 0.0)),
            Look::new(Vec2::new(0.0, 1.0))
        );
    }

    #[test]
    fn tick_input_with_look_is_still_eq() {
        // Compiles only while `TickInput: Eq`.
        fn assert_eq_type<T: Eq>() {}
        assert_eq_type::<TickInput>();
        assert_eq_type::<Look>();

        let mut a = TickInput::default();
        let mut b = TickInput::default();
        assert_eq!(a, b);
        a.look = Look::new(Vec2::new(3.0, -1.0));
        assert_ne!(a, b);
        b.look = Look::new(Vec2::new(3.0, -1.0));
        assert_eq!(a, b);
    }

    #[test]
    fn a_loudness_is_clamped_to_0_and_1_and_nan_is_silence() {
        for (value, expected) in [
            (0.0, 0.0),
            (0.25, 0.25),
            (1.0, 1.0),
            (1.5, 1.0),
            (f32::INFINITY, 1.0),
            (-0.5, 0.0),
            (f32::NEG_INFINITY, 0.0),
            (f32::NAN, 0.0),
        ] {
            let loudness = Loudness::new(value);
            assert_eq!(loudness.get().to_bits(), f32::to_bits(expected), "{value}");
        }
        // Equality is of bits, so a negative zero must not differ from zero.
        assert_eq!(Loudness::new(-0.0), Loudness::ZERO);
        assert_eq!(Loudness::default(), Loudness::ZERO);
    }

    #[test]
    fn tick_input_with_a_voice_is_still_eq() {
        // Compiles only while `TickInput: Eq`.
        fn assert_eq_type<T: Eq>() {}
        assert_eq_type::<TickInput>();
        assert_eq_type::<Loudness>();

        let mut a = TickInput::default();
        let b = TickInput::default();
        assert_eq!(a, b);
        a.voice = Loudness::new(0.5);
        assert_ne!(a, b);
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

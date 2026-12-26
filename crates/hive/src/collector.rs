//! Turns button, mouse, voice and parameter events into the per-tick input the simulation receives.

use std::collections::HashMap;

use glam::Vec2;

use hive_api::MAX_PARAMS;

use crate::{
    ActionDef, ActionId, ActionSet, Button, Look, Loudness, ParamChanges, ParamDef, ParamId, Tick,
    TickInput,
};

/// Collects button, mouse, voice and parameter events between ticks and hands them out as a
/// [`TickInput`].
///
/// It is built from the actions and parameters a game declared, so it knows
/// which button drives which action and the range of each parameter; events
/// for any other button are dropped. It also holds the current value of every
/// parameter (ADR 0007). It has no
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
    /// The parameters as declared; the position is the [`ParamId`].
    params: Vec<ParamDef>,
    /// The current value of each parameter.
    values: Vec<f32>,
    /// Bit `i` is set when parameter `i` changed since the last `take`.
    /// Starts with every declared parameter, so the first tick carries them all.
    changed: u32,
    /// Mouse motion summed since the last `take`.
    look: Vec2,
    /// The highest loudness reported since the last `take`; `None` if none was.
    heard: Option<Loudness>,
    /// What the last `take` gave, which the next repeats if nothing is heard.
    voice: Loudness,
}

impl InputCollector {
    /// A collector for `actions`, each bound to its default button, and
    /// `params`, each at its default value.
    ///
    /// The action at position `i` gets the [`ActionId`] with index `i`, and
    /// the parameter at position `i` the [`ParamId`] with index `i`, as
    /// [`Setup::action`](crate::Setup::action) and
    /// [`Setup::param`](crate::Setup::param) hand them out.
    ///
    /// # Panics
    ///
    /// If there are more than 32 `params`, which `Setup` never allows.
    pub fn new(actions: &[ActionDef], params: &[ParamDef]) -> Self {
        assert!(params.len() <= MAX_PARAMS, "more than {MAX_PARAMS} params");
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
            params: params.to_vec(),
            values: params.iter().map(|p| p.default).collect(),
            // 32 parameters would overflow the shift, hence the wide type.
            changed: ((1_u64 << params.len()) - 1) as u32,
            look: Vec2::ZERO,
            heard: None,
            voice: Loudness::ZERO,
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

    /// Adds `delta` (`x` to the right, `y` downwards) to the mouse motion
    /// summed since the last [`take`](Self::take).
    ///
    /// A delta with a NaN or an infinity is ignored, so a broken device cannot
    /// poison the sum, and with it the game's view, for good. The engine
    /// calls this only while it has captured the cursor (ADR 0009); this
    /// collector does not know about the capture.
    pub fn look(&mut self, delta: Vec2) {
        if delta.is_finite() {
            self.look += delta;
        }
    }

    /// The mouse motion summed since the last [`take`](Self::take): what
    /// `present` shows ahead and the next tick will receive (ADR 0009).
    pub fn pending_look(&self) -> Look {
        Look::new(self.look)
    }

    /// Records how loud the player's voice was. The next [`take`](Self::take)
    /// gives the highest loudness reported since the previous one.
    pub fn voice(&mut self, loudness: Loudness) {
        if self.heard.is_none_or(|heard| loudness.get() > heard.get()) {
            self.heard = Some(loudness);
        }
    }

    /// The window lost the keyboard: every held action is released, and the
    /// pending mouse motion is dropped.
    ///
    /// Without this, a key let go while another window had the focus would
    /// stay down for ever. The next [`take`](Self::take) shows those actions as
    /// `released` and none as `down`. The motion goes too, since the engine
    /// releases the cursor on the same event and the view must not turn on
    /// what was in flight. The voice is left alone: the microphone keeps
    /// hearing a window that is visible but not focused.
    pub fn focus_lost(&mut self) {
        self.look = Vec2::ZERO;
        for index in 0..=u8::MAX {
            let id = ActionId::new(index);
            if self.down.contains(id) {
                self.released.insert(id);
            }
        }
        self.down = ActionSet::new();
    }

    /// Sets parameter `id` to `value`, clamped to its range.
    ///
    /// A NaN is ignored, so a broken tool cannot poison the game. A value
    /// equal to the current one (bit for bit, after clamping) changes
    /// nothing. Otherwise the next [`take`](Self::take) carries it.
    ///
    /// # Panics
    ///
    /// If `id` was not handed out for the parameters this collector was built
    /// with.
    pub fn set_param(&mut self, id: ParamId, value: f32) {
        if value.is_nan() {
            return;
        }
        let param = &self.params[id.index()];
        // `Setup` declares finite bounds with `min <= max`, which `clamp`
        // needs.
        let value = value.clamp(param.min, param.max);
        let current = &mut self.values[id.index()];
        if current.to_bits() != value.to_bits() {
            *current = value;
            self.changed |= 1 << id.index();
        }
    }

    /// The current value of parameter `id`: its default until
    /// [`set_param`](Self::set_param) changes it.
    ///
    /// # Panics
    ///
    /// As [`set_param`](Self::set_param).
    pub fn param_value(&self, id: ParamId) -> f32 {
        self.values[id.index()]
    }

    /// Becomes the collector of the actions and parameters of a new module (ADR
    /// 0036). A parameter keeps the value of the one with its name, clamped to
    /// the new range, unless that one is still at its old default, when it
    /// takes the new one. The next take carries all of them. Held buttons are
    /// forgotten; the mouse motion and the voice are the player's and stay.
    pub(crate) fn reload(&mut self, actions: &[ActionDef], params: &[ParamDef]) {
        let mut next = Self::new(actions, params);
        for (index, param) in params.iter().enumerate() {
            let Some(old) = self.params.iter().position(|p| p.name == param.name) else {
                continue;
            };
            if self.values[old].to_bits() != self.params[old].default.to_bits() {
                // `index` is below 32: `new` checked it.
                next.set_param(ParamId::new(index as u8), self.values[old]);
            }
        }
        next.look = self.look;
        next.heard = self.heard;
        next.voice = self.voice;
        *self = next;
    }

    /// Sets the parameters of `saved`, by name, as
    /// [`set_param`](Self::set_param) does: clamped to the range declared now.
    /// A name no parameter has is forgotten.
    pub(crate) fn restore_params(&mut self, saved: &[(String, f32)]) {
        for (name, value) in saved {
            if let Some(index) = self.params.iter().position(|p| &p.name == name) {
                // `index` is below 32: `new` checked it.
                self.set_param(ParamId::new(index as u8), *value);
            }
        }
    }

    /// Every parameter's name and current value, as a save keeps them.
    pub(crate) fn named_values(&self) -> Vec<(String, f32)> {
        self.params
            .iter()
            .zip(&self.values)
            .map(|(param, &value)| (param.name.clone(), value))
            .collect()
    }

    /// The input of tick `tick`: what is held now, and what went down and up
    /// since the previous call, which this call forgets. The parameters that
    /// changed since the previous call carry their value (the first call: all
    /// of them). The mouse motion summed since then goes in
    /// [`TickInput::look`], and the sum starts again from zero.
    /// [`TickInput::voice`] is the highest loudness reported since then, or
    /// what the previous call gave if none was.
    pub fn take(&mut self, tick: Tick) -> TickInput {
        let mut params = ParamChanges::new();
        let changed = std::mem::take(&mut self.changed);
        for (index, &value) in self.values.iter().enumerate() {
            if changed & (1 << index) != 0 {
                // `index` is below 32: `new` checked it.
                params.set(ParamId::new(index as u8), value);
            }
        }
        if let Some(heard) = self.heard.take() {
            self.voice = heard;
        }
        TickInput {
            tick,
            down: self.down,
            pressed: std::mem::take(&mut self.pressed),
            released: std::mem::take(&mut self.released),
            params,
            look: Look::new(std::mem::take(&mut self.look)),
            voice: self.voice,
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
            InputCollector::new(&actions, &[]),
            ActionId::new(0),
            ActionId::new(1),
        )
    }

    #[test]
    fn a_reload_keeps_the_values_chosen_by_name_and_gives_new_defaults() {
        let old = [
            param_def("t:chosen", 0.0, 10.0, 1.0),
            param_def("t:untouched", 0.0, 10.0, 2.0),
            param_def("t:clamped", 0.0, 10.0, 3.0),
            param_def("t:gone", 0.0, 10.0, 4.0),
        ];
        let actions = [ActionDef {
            name: "t:jump".to_owned(),
            default: Button::Space,
        }];
        let mut collector = InputCollector::new(&actions, &old);
        collector.set_param(ParamId::new(0), 7.0);
        collector.set_param(ParamId::new(2), 9.0);
        collector.button(Button::Space, true, false);
        collector.look(Vec2::new(2.0, 1.0));
        collector.take(Tick(0));
        collector.look(Vec2::new(3.0, 0.0));
        collector.voice(Loudness::new(0.5));

        // Reordered, with other defaults and a narrower range.
        let new = [
            param_def("t:new", 0.0, 1.0, 0.25),
            param_def("t:clamped", 0.0, 5.0, 1.0),
            param_def("t:untouched", 0.0, 10.0, 8.0),
            param_def("t:chosen", 0.0, 10.0, 5.0),
        ];
        collector.reload(&actions, &new);
        let values = [0, 1, 2, 3].map(|i| collector.param_value(ParamId::new(i)));
        assert_eq!(
            values.map(f32::to_bits),
            [0.25_f32, 5.0, 8.0, 7.0].map(f32::to_bits)
        );

        let input = collector.take(Tick(1));
        for i in 0..4 {
            assert!(input.param(ParamId::new(i)).is_some(), "{i}");
        }
        let jump = ActionId::new(0);
        assert!(!input.down(jump) && !input.pressed(jump) && !input.released(jump));
        assert_eq!(input.look, Look::new(Vec2::new(3.0, 0.0)));
        assert_eq!(input.voice, Loudness::new(0.5));
        // The key let go later was never held by the new game.
        collector.button(Button::Space, false, false);
        assert!(!collector.take(Tick(2)).released(jump));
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
    fn look_is_summed_between_takes_and_take_starts_again_from_zero() {
        let (mut input, _, _) = collector();
        assert_eq!(input.pending_look(), Look::ZERO);
        input.look(Vec2::new(1.5, -2.0));
        input.look(Vec2::new(0.25, 4.0));
        // Exact in binary: 1.75 and 2.0.
        let sum = Look::new(Vec2::new(1.75, 2.0));
        assert_eq!(input.pending_look(), sum);
        // Looking at the pending motion does not consume it.
        assert_eq!(input.pending_look(), sum);

        let taken = input.take(Tick(0));
        assert_eq!(taken.look, sum);
        assert_eq!(input.pending_look(), Look::ZERO);
        assert_eq!(input.take(Tick(1)).look, Look::ZERO);
    }

    #[test]
    fn focus_lost_drops_the_pending_look() {
        let (mut input, _, _) = collector();
        input.look(Vec2::new(3.0, 3.0));
        input.focus_lost();
        assert_eq!(input.pending_look(), Look::ZERO);
        assert_eq!(input.take(Tick(0)).look, Look::ZERO);
        // Motion after the focus came back counts again.
        input.look(Vec2::new(1.0, 0.0));
        assert_eq!(input.take(Tick(1)).look.delta(), Vec2::new(1.0, 0.0));
    }

    #[test]
    fn a_look_that_is_not_finite_is_ignored() {
        let (mut input, _, _) = collector();
        input.look(Vec2::new(1.0, 1.0));
        input.look(Vec2::new(f32::NAN, 5.0));
        input.look(Vec2::new(2.0, f32::INFINITY));
        input.look(Vec2::new(f32::NEG_INFINITY, 0.0));
        assert_eq!(input.take(Tick(0)).look.delta(), Vec2::new(1.0, 1.0));
    }

    #[test]
    fn the_voice_is_zero_until_something_is_reported() {
        let (mut input, _, _) = collector();
        assert_eq!(input.take(Tick(0)).voice, Loudness::ZERO);
        assert_eq!(input.take(Tick(1)).voice, Loudness::ZERO);
    }

    #[test]
    fn a_take_gives_the_highest_loudness_reported_since_the_last() {
        let (mut input, _, _) = collector();
        for value in [0.2, 0.7, 0.4] {
            input.voice(Loudness::new(value));
        }
        assert_eq!(input.take(Tick(0)).voice, Loudness::new(0.7));
        // What was taken does not hold up a quieter report.
        input.voice(Loudness::new(0.1));
        assert_eq!(input.take(Tick(1)).voice, Loudness::new(0.1));
    }

    #[test]
    fn a_take_with_no_report_repeats_the_voice_until_a_zero_arrives() {
        let (mut input, _, _) = collector();
        input.voice(Loudness::new(0.6));
        for tick in 0..3 {
            assert_eq!(input.take(Tick(tick)).voice, Loudness::new(0.6));
        }
        input.voice(Loudness::ZERO);
        assert_eq!(input.take(Tick(3)).voice, Loudness::ZERO);
        assert_eq!(input.take(Tick(4)).voice, Loudness::ZERO);
    }

    #[test]
    fn focus_lost_leaves_the_voice_alone() {
        let (mut input, _, _) = collector();
        input.voice(Loudness::new(0.5));
        input.focus_lost();
        assert_eq!(input.take(Tick(0)).voice, Loudness::new(0.5));
        input.focus_lost();
        assert_eq!(input.take(Tick(1)).voice, Loudness::new(0.5));
    }

    fn param_def(name: &str, min: f32, max: f32, default: f32) -> ParamDef {
        ParamDef {
            name: name.to_owned(),
            min,
            max,
            default,
        }
    }

    /// Two parameters: `speed` in 0..=10 at 5, and `gravity` in -2..=2 at -1.
    fn params_collector() -> (InputCollector, ParamId, ParamId) {
        let params = [
            param_def("test:speed", 0.0, 10.0, 5.0),
            param_def("test:gravity", -2.0, 2.0, -1.0),
        ];
        (
            InputCollector::new(&[], &params),
            ParamId::new(0),
            ParamId::new(1),
        )
    }

    #[test]
    fn the_first_take_carries_every_default_and_the_next_none() {
        let (mut input, speed, gravity) = params_collector();
        let first = input.take(Tick(0));
        assert_eq!(first.param(speed), Some(5.0));
        assert_eq!(first.param(gravity), Some(-1.0));
        let second = input.take(Tick(1));
        assert_eq!((second.param(speed), second.param(gravity)), (None, None));
        assert_eq!(
            second,
            TickInput {
                tick: Tick(1),
                ..TickInput::default()
            }
        );
    }

    #[test]
    fn a_collector_with_no_params_carries_none() {
        let (mut input, _, _) = collector();
        assert!(input.take(Tick(0)).params.is_empty());
    }

    #[test]
    fn a_collector_with_32_params_carries_all_on_the_first_take() {
        let params: Vec<ParamDef> = (0..32)
            .map(|i| param_def(&format!("t:p{i}"), 0.0, 1.0, i as f32 / 32.0))
            .collect();
        let mut input = InputCollector::new(&[], &params);
        let first = input.take(Tick(0));
        for i in 0..32_u8 {
            assert_eq!(first.param(ParamId::new(i)), Some(f32::from(i) / 32.0));
        }
        assert!(input.take(Tick(1)).params.is_empty());
    }

    #[test]
    fn a_change_before_the_first_take_replaces_the_default() {
        let (mut input, speed, gravity) = params_collector();
        input.set_param(speed, 7.0);
        let first = input.take(Tick(0));
        assert_eq!(first.param(speed), Some(7.0));
        assert_eq!(first.param(gravity), Some(-1.0));
    }

    #[test]
    fn a_change_shows_once_and_only_for_its_parameter() {
        let (mut input, speed, gravity) = params_collector();
        input.take(Tick(0));
        input.set_param(speed, 3.0);
        assert_eq!(input.param_value(speed).to_bits(), 3.0_f32.to_bits());
        let next = input.take(Tick(1));
        assert_eq!((next.param(speed), next.param(gravity)), (Some(3.0), None));
        assert_eq!(input.take(Tick(2)).param(speed), None);
        // The value stays, though the input no longer carries it.
        assert_eq!(input.param_value(speed).to_bits(), 3.0_f32.to_bits());
    }

    #[test]
    fn several_changes_between_takes_deliver_the_last() {
        let (mut input, speed, _) = params_collector();
        input.take(Tick(0));
        input.set_param(speed, 1.0);
        input.set_param(speed, 2.0);
        input.set_param(speed, 9.0);
        assert_eq!(input.take(Tick(1)).param(speed), Some(9.0));
    }

    #[test]
    fn setting_the_current_value_is_not_a_change() {
        let (mut input, speed, _) = params_collector();
        input.take(Tick(0));
        input.set_param(speed, 5.0);
        assert_eq!(input.take(Tick(1)).param(speed), None);
    }

    #[test]
    fn values_are_clamped_to_the_range() {
        let (mut input, speed, gravity) = params_collector();
        input.take(Tick(0));
        input.set_param(speed, 100.0);
        input.set_param(gravity, f32::NEG_INFINITY);
        assert_eq!(input.param_value(speed).to_bits(), 10.0_f32.to_bits());
        assert_eq!(input.param_value(gravity).to_bits(), (-2.0_f32).to_bits());
        let taken = input.take(Tick(1));
        assert_eq!(taken.param(speed), Some(10.0));
        assert_eq!(taken.param(gravity), Some(-2.0));
        // Past the bound again: still the bound, so no change.
        input.set_param(speed, 11.0);
        assert_eq!(input.take(Tick(2)).param(speed), None);
    }

    #[test]
    fn nan_is_ignored() {
        let (mut input, speed, _) = params_collector();
        input.take(Tick(0));
        input.set_param(speed, f32::NAN);
        assert_eq!(input.param_value(speed).to_bits(), 5.0_f32.to_bits());
        assert_eq!(input.take(Tick(1)).param(speed), None);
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

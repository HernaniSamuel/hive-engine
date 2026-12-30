//! The changes of the panel's values (ADR 0047): the steps of undo and redo
//! (what a step is, when a hand's changes are one and what undoing one writes)
//! and the two sets of values, A and B, that are compared. Each set has its
//! own steps and keeps the metrics' numbers it was left with.
//!
//! An edit is a value whose state differs after a run of the panel, or after a
//! reset. Edits are kept by the value's name, so that a reload that moves or
//! drops a parameter cannot send one to another. Nothing here reads or writes a
//! value: [`super::tuning`] does.

use std::collections::VecDeque;
use std::time::Duration;

use hive_diagnostics::{Instant, Metric};
use hive_render::egui;

use super::readings::{Kind, Numbers, Readings};
use super::tuning::ValueState;
use super::values::{MICROPHONE, State};
use crate::ParamDef;

/// The most steps kept to undo (the M18c plan); older ones are forgotten.
const STEPS: usize = 100;

/// How long after a set came into force its numbers must have been read to be
/// kept: the window of [`Metrics`](hive_diagnostics::Metrics), a second, after
/// which none of its frames are of the set before.
const WINDOW: Duration = Duration::from_secs(1);

/// One value's state before and after a change.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Edit {
    pub(super) name: String,
    pub(super) before: State,
    pub(super) after: State,
}

/// What differs between two reads of the states of the same fields, taken
/// before and after a change. The microphone is left out: undo and redo never
/// touch it (ADR 0047). Names are made only for what differs, so a run that
/// changes nothing allocates nothing.
pub(super) fn differences(
    before: &[ValueState],
    after: &[ValueState],
    params: &[ParamDef],
) -> Vec<Edit> {
    before
        .iter()
        .zip(after)
        .filter(|(before, after)| {
            debug_assert_eq!(before.key, after.key, "the same fields, in order");
            before.state != after.state
        })
        .map(|(before, after)| Edit {
            name: before.name(params),
            before: before.state,
            after: after.state,
        })
        .filter(|edit| edit.name != MICROPHONE)
        .collect()
}

/// The value of every state but the microphone's, which no set holds (ADR
/// 0047), by name.
pub(super) fn named(states: &[ValueState], params: &[ParamDef]) -> Vec<(String, State)> {
    states
        .iter()
        .map(|value| (value.name(params), value.state))
        .filter(|(name, _)| name != MICROPHONE)
        .collect()
}

/// One of the two sets of values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Set {
    /// In force at the start.
    #[default]
    A,
    B,
}

impl Set {
    /// What its button and the head of its column say.
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::A => "A",
            Self::B => "B",
        }
    }

    fn other(self) -> Self {
        match self {
            Self::A => Self::B,
            Self::B => Self::A,
        }
    }
}

/// The metrics' numbers a set was left with, by metric.
#[derive(Debug, Default)]
pub(super) struct SetNumbers(Vec<(Metric, Kind, Numbers)>);

impl SetNumbers {
    /// The numbers of the rows of `readings` that are not idle: those of an
    /// idle one are from before the window, maybe of the other set.
    pub(super) fn of(readings: &Readings) -> Self {
        Self(
            readings
                .rows()
                .iter()
                .filter(|row| !row.idle)
                .filter_map(|row| row.shown.map(|numbers| (row.metric, row.kind, numbers)))
                .collect(),
        )
    }

    /// Those of `metric`, if the set has them.
    pub(super) fn get(&self, metric: Metric, kind: Kind) -> Option<Numbers> {
        self.0
            .iter()
            .find(|&&(of, of_kind, _)| of == metric && of_kind == kind)
            .map(|&(_, _, numbers)| numbers)
    }
}

/// The set not in force, to read.
#[derive(Clone, Copy, Debug)]
pub(super) struct OtherSet<'a> {
    pub(super) set: Set,
    /// Every value it was left with, by name.
    pub(super) values: &'a [(String, State)],
    /// The metrics' numbers it was left with.
    pub(super) numbers: &'a SetNumbers,
}

/// What the panel shows of the sets.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Compared<'a> {
    /// The set in force.
    pub(super) set: Set,
    /// The numbers of the other one; `None` while it is empty.
    pub(super) other: Option<&'a SetNumbers>,
}

impl<'a> Compared<'a> {
    /// The other set and its numbers, for its column of the metrics.
    pub(super) fn other_column(self) -> Option<(Set, &'a SetNumbers)> {
        self.other.map(|numbers| (self.set.other(), numbers))
    }
}

/// The set not in force.
#[derive(Debug)]
struct Parked {
    states: Vec<(String, State)>,
    edits: Edits,
    numbers: SetNumbers,
}

/// The two sets. The values of the one in force are in the structs; the other
/// is empty until it is first pressed, and again once dropped.
#[derive(Debug, Default)]
pub(super) struct Sets {
    current: Set,
    /// When the set in force came into it; `None` for A from the start, before
    /// which there is no other set whose frames could be in its numbers.
    since: Option<Instant>,
    /// The steps of the set in force.
    pub(super) edits: Edits,
    /// The numbers the set in force was last left with.
    numbers: SetNumbers,
    /// The other set; `None` while it is empty.
    other: Option<Parked>,
}

impl Sets {
    /// The set not in force; `None` while it is empty.
    pub(super) fn parked(&self) -> Option<OtherSet<'_>> {
        self.other.as_ref().map(|other| OtherSet {
            set: self.current.other(),
            values: &other.states,
            numbers: &other.numbers,
        })
    }

    /// Puts the other set in force at `now`. `left` is the state of every value
    /// of the one in force ([`named`]), and `readings` the live ones, whose
    /// numbers it keeps if they were read more than `WINDOW` after it came
    /// into force, and those it had otherwise.
    ///
    /// Returns the states the caller is to write: those of the other set, or
    /// none if it was empty, which makes it a copy of what is in force.
    pub(super) fn switch(
        &mut self,
        left: Vec<(String, State)>,
        readings: &Readings,
        now: Instant,
    ) -> Vec<(String, State)> {
        self.edits.close();
        let fresh = readings.read_at().is_some_and(|read| {
            self.since
                .is_none_or(|since| read.saturating_duration_since(since) > WINDOW)
        });
        if fresh {
            self.numbers = SetNumbers::of(readings);
        }
        let (states, edits, numbers) = match self.other.take() {
            Some(other) => (other.states, other.edits, other.numbers),
            None => Default::default(),
        };
        self.other = Some(Parked {
            states: left,
            edits: std::mem::replace(&mut self.edits, edits),
            numbers: std::mem::replace(&mut self.numbers, numbers),
        });
        self.current = self.current.other();
        self.since = Some(now);
        states
    }

    /// Forgets the set not in force.
    pub(super) fn drop_other(&mut self) {
        self.other = None;
    }

    /// What the panel shows of them.
    pub(super) fn compared(&self) -> Compared<'_> {
        Compared {
            set: self.current,
            other: self.other.as_ref().map(|other| &other.numbers),
        }
    }
}

/// The last step, while more changes of its value may still join it.
#[derive(Debug)]
struct Open {
    /// The field that had the keyboard at the end of the run that started the
    /// step.
    focus: Option<egui::Id>,
    /// Started in the run that has not ended yet.
    fresh: bool,
}

/// The steps to undo and to redo.
#[derive(Debug, Default)]
pub(super) struct Edits {
    /// Oldest first, at most [`STEPS`].
    done: VecDeque<Vec<Edit>>,
    /// The last undone last.
    undone: Vec<Vec<Edit>>,
    /// Whether the newest of `done` is still open.
    open: Option<Open>,
}

impl Edits {
    /// Whether there is a step to undo.
    pub(super) fn can_undo(&self) -> bool {
        !self.done.is_empty()
    }

    /// Whether there is a step to redo.
    pub(super) fn can_redo(&self) -> bool {
        !self.undone.is_empty()
    }

    /// Takes a change a hand made in a run of the panel: it joins the last step
    /// if that one is open and of the same value, and starts one otherwise.
    /// Call [`end_run`](Self::end_run) after the changes of each run.
    pub(super) fn edit(&mut self, edit: Edit) {
        self.undone.clear();
        if self.open.is_some()
            && let Some([last]) = self.done.back_mut().map(Vec::as_mut_slice)
            && last.name == edit.name
        {
            last.after = edit.after;
            return;
        }
        self.close();
        self.push(vec![edit]);
        self.open = Some(Open {
            focus: None,
            fresh: true,
        });
    }

    /// Ends a run of the panel, `down` saying whether the primary button is
    /// held and `focus` which field has the keyboard. The open step closes when
    /// neither holds it, or when the keyboard went to another field.
    pub(super) fn end_run(&mut self, down: bool, focus: Option<egui::Id>) {
        let Some(open) = &mut self.open else {
            return;
        };
        if std::mem::take(&mut open.fresh) {
            open.focus = focus;
        }
        if (!down && focus.is_none()) || (focus.is_some() && focus != open.focus) {
            self.close();
        }
    }

    /// Closes the open step, and forgets it if it ended where it began, as a
    /// drag back to the start does.
    pub(super) fn close(&mut self) {
        if self.open.take().is_some()
            && self
                .done
                .back()
                .is_some_and(|step| step.iter().all(|edit| edit.before == edit.after))
        {
            self.done.pop_back();
        }
    }

    /// Takes what a reset changed as one closed step; nothing if it changed
    /// nothing.
    pub(super) fn reset(&mut self, step: Vec<Edit>) {
        self.close();
        if step.is_empty() {
            return;
        }
        self.undone.clear();
        self.push(step);
    }

    /// Takes back the last step: the caller writes the `before` of each edit.
    pub(super) fn undo(&mut self) -> Option<Vec<Edit>> {
        self.close();
        let step = self.done.pop_back()?;
        self.undone.push(step.clone());
        Some(step)
    }

    /// Does again the last step undone: the caller writes the `after` of each
    /// edit.
    pub(super) fn redo(&mut self) -> Option<Vec<Edit>> {
        self.close();
        let step = self.undone.pop()?;
        self.push(step.clone());
        Some(step)
    }

    fn push(&mut self, step: Vec<Edit>) {
        if self.done.len() == STEPS {
            self.done.pop_front();
        }
        self.done.push_back(step);
    }
}

#[cfg(test)]
mod tests {
    use hive_diagnostics::Metrics;

    use super::super::panel::SIM;
    use super::super::tuning::Key;
    use super::super::values::Value;
    use super::*;

    fn edit(name: &str, before: f32, after: f32) -> Edit {
        Edit {
            name: name.to_owned(),
            before: Some(Value::Number(before)),
            after: Some(Value::Number(after)),
        }
    }

    /// `edit`, in a run of its own with no button down and no field.
    fn clicked(edits: &mut Edits, edit: Edit) {
        edits.edit(edit);
        edits.end_run(false, None);
    }

    #[test]
    fn a_held_button_or_field_keeps_a_step_open_for_its_value_only() {
        let field = Some(egui::Id::unique("a"));
        let other = Some(egui::Id::unique("b"));
        for (down, focus) in [(true, None), (false, field)] {
            let mut edits = Edits::default();
            edits.edit(edit("x", 0.0, 1.0));
            edits.end_run(down, focus);
            edits.edit(edit("x", 1.0, 2.0));
            edits.end_run(down, focus);
            assert_eq!(edits.undo(), Some(vec![edit("x", 0.0, 2.0)]));
            assert!(!edits.can_undo());
        }
        let mut edits = Edits::default();
        edits.edit(edit("x", 0.0, 1.0));
        edits.end_run(false, field);
        // The keyboard goes to another field.
        edits.end_run(false, other);
        edits.edit(edit("x", 1.0, 2.0));
        edits.end_run(false, other);
        // Another value, though the same field holds.
        edits.edit(edit("y", 0.0, 1.0));
        edits.end_run(false, other);
        assert_eq!(edits.done.len(), 3);
    }

    #[test]
    fn a_new_edit_empties_redo_and_redo_gives_the_step_back() {
        let mut edits = Edits::default();
        clicked(&mut edits, edit("x", 0.0, 1.0));
        clicked(&mut edits, edit("y", 0.0, 1.0));
        assert_eq!(edits.undo(), Some(vec![edit("y", 0.0, 1.0)]));
        assert!(edits.can_redo());
        assert_eq!(edits.redo(), Some(vec![edit("y", 0.0, 1.0)]));
        assert!(!edits.can_redo() && edits.redo().is_none());
        edits.undo();
        clicked(&mut edits, edit("z", 0.0, 1.0));
        assert!(!edits.can_redo());
        assert_eq!(edits.done.len(), 2);
    }

    #[test]
    fn the_101st_step_forgets_the_first() {
        let mut edits = Edits::default();
        for step in 0..=STEPS {
            clicked(&mut edits, edit(&step.to_string(), 0.0, 1.0));
        }
        let names: Vec<String> = std::iter::from_fn(|| edits.undo())
            .map(|step| step[0].name.clone())
            .collect();
        assert_eq!(names.len(), 100);
        assert_eq!(names.first().map(String::as_str), Some("100"));
        assert_eq!(names.last().map(String::as_str), Some("1"));
    }

    #[test]
    fn a_step_that_ends_where_it_began_is_forgotten() {
        let mut edits = Edits::default();
        edits.edit(edit("x", 0.0, 1.0));
        edits.end_run(true, None);
        edits.edit(edit("x", 1.0, 0.0));
        edits.end_run(false, None);
        assert!(!edits.can_undo());
    }

    #[test]
    fn a_reset_of_nothing_is_no_step_and_keeps_redo() {
        let mut edits = Edits::default();
        clicked(&mut edits, edit("x", 0.0, 1.0));
        edits.undo();
        edits.reset(Vec::new());
        assert!(edits.can_redo() && !edits.can_undo());
    }

    /// Readings in which `sim` took `ms`, read `read` after `start`.
    fn readings(start: Instant, read: u64, ms: u64) -> Readings {
        let mut metrics = Metrics::new();
        metrics.record(SIM, Duration::from_millis(ms));
        let now = start + Duration::from_millis(read);
        metrics.end_frame(now);
        let mut readings = Readings::empty();
        readings.take(now, &metrics);
        readings
    }

    fn mean(numbers: Option<&SetNumbers>) -> Option<u128> {
        numbers?
            .get(SIM, Kind::Timing)
            .map(|numbers| match numbers {
                Numbers::Timing { mean, .. } => mean.as_millis(),
                Numbers::Gauge { .. } => panic!("a time"),
            })
    }

    fn states(value: f32) -> Vec<(String, State)> {
        vec![("x".to_owned(), Some(Value::Number(value)))]
    }

    #[test]
    fn a_set_keeps_its_numbers_unless_they_were_read_within_a_second() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut sets = Sets::default();
        // A, from the start: any reading is of it.
        assert!(
            sets.switch(states(0.0), &readings(start, 10, 1), at(20))
                .is_empty()
        );
        assert_eq!(mean(sets.compared().other), Some(1));
        // B left exactly a second after it came: the reading may be of A.
        assert_eq!(
            sets.switch(states(1.0), &readings(start, 1020, 2), at(1100)),
            states(0.0)
        );
        assert_eq!(mean(sets.compared().other), None);
        // A left too soon keeps what it had.
        assert_eq!(
            sets.switch(states(2.0), &readings(start, 1500, 3), at(1600)),
            states(1.0)
        );
        assert_eq!(mean(sets.compared().other), Some(1));
        // B, later than a second.
        assert_eq!(
            sets.switch(states(3.0), &readings(start, 2601, 4), at(2700)),
            states(2.0)
        );
        assert_eq!(mean(sets.compared().other), Some(4));
    }

    #[test]
    fn an_idle_row_keeps_no_number() {
        let start = Instant::now();
        let mut readings = readings(start, 0, 1);
        // Two seconds on, the window has no frame with `sim`.
        let mut metrics = Metrics::new();
        metrics.end_frame(start + Duration::from_secs(2));
        readings.refresh(&metrics);
        let row = readings.row(SIM, Kind::Timing).expect("the row stays");
        assert!(row.idle && row.shown.is_some(), "grey, with its number");
        assert_eq!(SetNumbers::of(&readings).get(SIM, Kind::Timing), None);
    }

    #[test]
    fn each_set_has_its_own_steps_and_a_dropped_one_is_copied_again() {
        let mut sets = Sets::default();
        let (readings, now) = (Readings::empty(), Instant::now());
        clicked(&mut sets.edits, edit("x", 0.0, 1.0));
        assert!(sets.switch(states(1.0), &readings, now).is_empty());
        assert_eq!(sets.compared().set, Set::B);
        assert!(!sets.edits.can_undo(), "B's own");
        clicked(&mut sets.edits, edit("y", 0.0, 1.0));
        assert_eq!(sets.switch(states(2.0), &readings, now), states(1.0));
        assert_eq!(sets.edits.undo(), Some(vec![edit("x", 0.0, 1.0)]));
        assert!(!sets.edits.can_undo());

        sets.drop_other();
        assert!(sets.compared().other.is_none());
        assert!(
            sets.switch(states(5.0), &readings, now).is_empty(),
            "a copy"
        );
        assert!(!sets.edits.can_undo());
    }

    #[test]
    fn the_microphone_is_in_no_set() {
        let states = [
            Key::Field("audio", "microphone"),
            Key::Field("audio", "reverb"),
        ]
        .map(|key| ValueState {
            key,
            state: None,
            default: Value::Toggle(false),
        });
        assert_eq!(named(&states, &[]), [("audio.reverb".to_owned(), None)]);
    }

    #[test]
    fn differences_name_each_changed_value_but_the_microphone() {
        let state = |key, state| ValueState {
            key,
            state,
            default: Value::Toggle(false),
        };
        let budget = |state| ValueState {
            key: Key::Field("frame", "frame"),
            state,
            default: Value::Time(Duration::from_millis(16)),
        };
        let on = Some(Value::Toggle(true));
        let before = [
            state(Key::Field("audio", "microphone"), on),
            state(Key::Field("audio", "reverb"), None),
            state(Key::Field("audio", "occlusion"), on),
            budget(None),
        ];
        let after = [
            state(Key::Field("audio", "microphone"), None),
            state(Key::Field("audio", "reverb"), on),
            state(Key::Field("audio", "occlusion"), on),
            budget(Some(Value::Time(Duration::from_millis(8)))),
        ];
        let names: Vec<String> = differences(&before, &after, &[])
            .into_iter()
            .map(|edit| edit.name)
            .collect();
        assert_eq!(names, ["audio.reverb", "frame.frame_budget"]);
    }
}

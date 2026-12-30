//! The steps of undo and redo of the panel's values (ADR 0047): what a step
//! is, when a hand's changes are one and what undoing one writes.
//!
//! An edit is a value whose state differs after a run of the panel, or after a
//! reset. Edits are kept by the value's name, so that a reload that moves or
//! drops a parameter cannot send one to another. Nothing here reads or writes a
//! value: [`super::tuning`] does.

use std::collections::VecDeque;

use hive_render::egui;

use super::tuning::ValueState;
use super::values::{MICROPHONE, State};
use crate::ParamDef;

/// The most steps kept to undo (the M18c plan); older ones are forgotten.
const STEPS: usize = 100;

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
            default: Value::Time(std::time::Duration::from_millis(16)),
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
            budget(Some(Value::Time(std::time::Duration::from_millis(8)))),
        ];
        let names: Vec<String> = differences(&before, &after, &[])
            .into_iter()
            .map(|edit| edit.name)
            .collect();
        assert_eq!(names, ["audio.reverb", "frame.frame_budget"]);
    }
}

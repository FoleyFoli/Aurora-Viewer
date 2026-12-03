//! Manual transform edits belong to one preview. Keeping their history in
//! the variation makes a committed placement a single world-history step.
use super::{ObjectPlacer, PreviewEdits};
use std::collections::VecDeque;
use std::time::Instant;

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct State {
    pub(super) edits: PreviewEdits,
    pub(super) locked_axes: [Option<f32>; 3],
    pub(super) offset: f32,
    pub(super) manual_heading: f32,
    pub(super) source_size: (u16, super::AxisEdits),
}

struct Change {
    before: State,
    after: State,
    at: Instant,
    // egui's start time for a held numeric field. None is a discrete edit.
    press: Option<u64>,
}

#[derive(Default)]
pub(super) struct Edits {
    undo: VecDeque<Change>,
    redo: Vec<Change>,
}

impl Edits {
    fn record(&mut self, before: State, after: State, press: Option<u64>, at: Instant) {
        self.redo.clear();
        if let Some(previous) = self.undo.back_mut()
            && press.is_some()
            && previous.press == press
            && previous.after == before
        {
            previous.after = after;
            previous.at = at;
            if previous.before == after {
                self.undo.pop_back();
            }
            return;
        }
        if self.undo.len() == super::history::STEPS {
            self.undo.pop_front();
        }
        self.undo.push_back(Change { before, after, at, press });
    }

    fn step(&mut self, redo: bool, at: Instant) -> Option<State> {
        let mut change = if redo { self.redo.pop()? } else { self.undo.pop_back()? };
        change.at = at;
        change.press = None;
        if redo {
            let state = change.after;
            self.undo.push_back(change);
            Some(state)
        } else {
            let state = change.before;
            self.redo.push(change);
            Some(state)
        }
    }
}

impl ObjectPlacer {
    pub(crate) fn preview_edit_state(&self) -> Option<State> {
        let v = self.variation.as_ref()?;
        Some(State {
            edits: v.edits,
            locked_axes: self.locked_axes,
            offset: self.offsets.get(v.item),
            manual_heading: self.manual_heading,
            source_size: self.source_size(v.item),
        })
    }

    pub(crate) fn finish_preview_edit(&mut self, before: Option<State>, press: Option<u64>) {
        if !self.random_scale
            && let Some(v) = self.variation.as_ref()
            && let Some(old) = before
            && (old.edits.size != v.edits.size || old.edits.axes != v.edits.axes)
        {
            let (id, size, axes) = (v.item, self.current_scale_percent(), v.edits.axes);
            self.remember_size(id, size, axes);
        }
        if let Some((before, after)) = before.zip(self.preview_edit_state())
            && before != after
        {
            self.variation
                .as_mut()
                .unwrap()
                .edit_history
                .record(before, after, press, Instant::now());
            self.discard_placement_redo();
            self.trim_edit_history();
        }
    }

    pub(super) fn preview_undo_count(&self) -> usize {
        self.variation.as_ref().map_or(0, |v| v.edit_history.undo.len())
    }

    pub(super) fn oldest_preview_undo(&self) -> Option<Instant> {
        Some(self.variation.as_ref()?.edit_history.undo.front()?.at)
    }

    pub(super) fn prune_oldest_preview_undo(&mut self) {
        if let Some(v) = &mut self.variation {
            v.edit_history.undo.pop_front();
        }
    }

    pub(super) fn preview_edit_time(&self, redo: bool) -> Option<Instant> {
        let history = &self.variation.as_ref()?.edit_history;
        if redo { history.redo.last() } else { history.undo.back() }.map(|step| step.at)
    }

    pub(in crate::build) fn clear_preview_redo(&mut self) {
        if let Some(v) = &mut self.variation {
            v.edit_history.redo.clear();
        }
    }

    pub(super) fn undo_preview_edit(&mut self, redo: bool) -> bool {
        let Some(v) = &mut self.variation else { return false };
        let Some(state) = v.edit_history.step(redo, Instant::now()) else {
            return false;
        };
        v.edits = state.edits;
        self.manual_heading = state.manual_heading;
        self.locked_axes = state.locked_axes;
        if self.offsets.get(v.item) != state.offset {
            self.offsets.set(v.item, state.offset);
            self.offsets.flush();
        }
        let item = v.item;
        self.remember_size(item, state.source_size.0, state.source_size.1);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn state(offset: f32) -> State {
        State {
            edits: Default::default(),
            locked_axes: Default::default(),
            offset,
            manual_heading: 0.,
            source_size: (super::super::ORIGINAL, Default::default()),
        }
    }

    #[test]
    fn placement_numeric_drag_consumes_one_step_and_undo_preserves_redo_order() {
        let now = Instant::now();
        let mut edits = Edits::default();
        edits.record(state(0.), state(0.1), Some(1), now);
        edits.record(state(0.1), state(0.2), Some(1), now);
        edits.record(state(0.2), state(-0.5), Some(2), now);
        assert_eq!(edits.step(false, now).unwrap().offset, 0.2);
        assert_eq!(edits.step(false, now).unwrap().offset, 0.);
        assert!(edits.step(false, now).is_none());
        assert_eq!(edits.step(true, now).unwrap().offset, 0.2);
        assert_eq!(edits.step(true, now).unwrap().offset, -0.5);
        assert!(edits.step(true, now).is_none());
    }

    #[test]
    fn placement_drag_back_to_start_leaves_no_entry_and_new_edit_discards_redo() {
        let mut edits = Edits::default();
        let now = Instant::now();
        edits.record(state(0.), state(9.), Some(1), now);
        edits.record(state(9.), state(0.), Some(1), now);
        assert!(edits.step(false, now).is_none());
        edits.record(state(0.), state(3.), None, now);
        assert_eq!(edits.step(false, now).unwrap().offset, 0.);
        edits.record(state(0.), state(8.), None, now);
        assert!(edits.step(true, now).is_none());
    }

    #[test]
    fn placement_preview_history_keeps_latest_32_completed_edits_and_times_undo() {
        let now = Instant::now();
        let mut edits = Edits::default();
        for i in 0..40 {
            edits.record(state(i as f32), state((i + 1) as f32), None, now);
        }
        let t = now + Duration::from_secs(2);
        for i in (8..40).rev() {
            assert_eq!(edits.step(false, t).unwrap().offset, i as f32);
            assert_eq!(edits.redo.last().unwrap().at, t);
        }
        assert!(edits.step(false, t).is_none());
    }

    #[test]
    fn placement_preview_undo_restores_saved_offset_and_per_copy_overrides() {
        let mut p = ObjectPlacer::default();
        let item = uuid::Uuid::new_v4();
        p.sample_angle(item);
        let starting = p.preview_edit_state();
        p.set_current_offset(item, -0.12);
        p.set_current_heading(23.);
        p.set_current_scale_percent(130);
        p.set_axis_metres(item, 0, 12.);
        p.finish_preview_edit(starting, None);
        assert!(p.undo_preview_edit(false));
        assert_eq!(p.current_offset(item), 0.);
        assert_eq!(p.current_heading(), 0.);
        assert_eq!(p.current_scale_percent(), 100);
        assert!(p.variation.as_ref().unwrap().edits.axes.dimensions_at_percent[0].is_none());
        assert!(p.undo_preview_edit(true));
        assert_eq!(p.current_offset(item), -0.12);
        assert_eq!(p.current_heading(), 23.);
        assert_eq!(p.variation.as_ref().unwrap().edits.axes.dimensions_at_percent[0], Some((12., 130)));
        p.sample_angle(uuid::Uuid::new_v4());
        assert!(!p.undo_preview_edit(false), "preview undo stays with the original variation");
    }
}

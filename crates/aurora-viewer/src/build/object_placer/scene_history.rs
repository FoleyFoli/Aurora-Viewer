//! Session-only authoring history shares the shortcut with the durable draft journal.
//! A point that finishes a line attaches its editor state to that journal edit,
//! so one Undo removes its placements and returns to the preceding pinned point.
use super::*;
use crate::build::arrange_line::LineEdit;
use crate::build::local_draft::DraftEntry;
use crate::keybinds::EditHistory;
use std::{collections::VecDeque, sync::Arc};

// Store only values that differ from the saved pose. Copies held by Undo share
// these usually empty maps until the next committed numeric field changes.
#[derive(Clone, Default, PartialEq)]
pub(in crate::build) struct SelectionFields {
    pub(in crate::build) relative: HashMap<egui::Id, [f32; 3]>,
    pub(in crate::build) absolute: HashMap<Uuid, (DraftEntry, [[f32; 3]; 3])>,
}

#[derive(Clone, PartialEq)]
struct GroupFields {
    roots: Vec<Uuid>,
    transform: [f32; 3],
}

const LIMIT: usize = 256;

#[derive(Clone, PartialEq)]
struct Settings {
    surface: SurfaceMode,
    slope: bool,
    stable_terrain: bool,
    max_slope: f32,
    random_items: bool,
    nested: bool,
    limit: Option<u32>,
    allow_unknown: bool,
}

#[derive(Clone, PartialEq)]
enum Controls {
    Place {
        item: Option<Uuid>,
        row: Option<Uuid>,
        inline: bool,
        source_rows: Arc<[Uuid]>,
        manual_heading: f32,
        edits: PreviewEdits,
        locked: [Option<f32>; 3],
        position_lock: Option<LockedPosition>,
        offset: f32,
        random_rotation: bool,
        random_scale: bool,
        range: [u16; 2],
    },
    Brush {
        radius: f32,
        spacing: f32,
        density: u32,
        stable: bool,
        avoid: bool,
        height: f32,
        transform: LayoutTransform,
    },
    Line(LineEdit),
    Select {
        surface: Option<SurfaceMode>,
        slope: bool,
        range: [u16; 2],
        gizmo: crate::build::EditMode,
        fields: Arc<SelectionFields>,
        group: Option<GroupFields>,
    },
}

#[derive(Clone, PartialEq)]
struct State {
    settings: Settings,
    controls: Controls,
    source: Option<(Uuid, f32, (u16, AxisEdits))>,
}

pub(in crate::build) struct Capture {
    state: State,
    journal: Option<u64>,
    revision: u64,
    group_commit: Option<Instant>,
}

struct Change {
    before: State,
    after: State,
    when: Instant,
}

#[derive(Default)]
pub(in crate::build) struct ToolHistory {
    pub(in crate::build) fields: Arc<SelectionFields>,
    undo: VecDeque<Change>,
    redo: Vec<Change>,
    // The durable book can trim or retire individual edits on publication.
    // Book serials are unique in this region session and never refer to another edit.
    journal: VecDeque<(u64, Change)>,
    latest_edit: Option<Instant>,
    deferred_line: Option<(Uuid, Instant)>,
    panel_drag: Option<Capture>,
    pointer: Option<Capture>,
    adjustment: Option<Capture>,
}

impl PlacerSources {
    pub(in crate::build) fn restore_scene_offer(
        &mut self,
        inv: &crate::world::inventory::Inventory,
        row: Uuid,
        item: Uuid,
        inline: bool,
        rows: &[Uuid],
    ) {
        if rows.is_empty() {
            self.restore_line_offer(inv, row, item, inline);
        } else {
            self.restore_inline_pool(inv, rows, row);
            self.restore_pool_member(inv, item);
        }
    }
}

impl BuildTool {
    fn scene_state(&self, world: &World) -> State {
        let p = &self.object_placer;
        let controls = if let Some(line) = self.line_edit_state(world) {
            Controls::Line(line)
        } else if self.brush_enabled() {
            let b = &self.arrange_brush;
            Controls::Brush {
                radius: b.radius,
                spacing: b.spacing,
                density: b.density,
                stable: b.stable_ground,
                avoid: b.avoid_crowding,
                height: b.height,
                transform: b.transform,
            }
        } else if self.arrange_selecting() || !self.local_mode && self.placement_group.enabled && self.placement_group.count() > 0 {
            Controls::Select {
                surface: self.placement_group_input.surface,
                slope: self.placement_group_input.follow_slope,
                range: self.placement_group_input.scale_range,
                gizmo: self.draft_gizmo_mode(),
                fields: self.scene_history.fields.clone(),
                group: self.placement_group.active().then(|| GroupFields {
                    roots: self.placement_group.roots().to_vec(),
                    transform: [
                        self.placement_group.offset,
                        self.placement_group.rotation,
                        self.placement_group.scale,
                    ],
                }),
            }
        } else {
            let item = p.sources.current_item(world);
            Controls::Place {
                item,
                row: p.sources.selected,
                inline: p.sources.inline_source,
                source_rows: p.sources.shared_pool(),
                manual_heading: p.manual_heading,
                edits: p
                    .variation
                    .as_ref()
                    .filter(|v| Some(v.item) == item)
                    .map_or_else(Default::default, |v| v.edits),
                locked: p.locked_axes,
                position_lock: p.locked,
                offset: item.map_or(0., |i| p.offsets.get(i)),
                random_rotation: p.random_rotation,
                random_scale: p.random_scale,
                range: [p.min_scale_percent, p.max_scale_percent],
            }
        };
        let source = match &controls {
            Controls::Place { item, .. } => *item,
            Controls::Select { .. } => self.single_calibration_entry().map(|e| e.item),
            _ => None,
        };
        State {
            controls,
            source: source.map(|id| (id, p.offsets.get(id), p.source_size(id))),
            settings: Settings {
                surface: p.mode,
                slope: p.follow_slope,
                stable_terrain: p.stable_terrain,
                max_slope: p.max_slope_degrees,
                random_items: p.sources.random,
                nested: p.sources.include_subpacks,
                limit: p.max_li,
                allow_unknown: p.allow_unmeasured,
            },
        }
    }

    pub(in crate::build) fn capture_scene_edit(&self, world: &World) -> Option<Capture> {
        self.draft_context_matches(world).then(|| Capture {
            state: self.scene_state(world),
            group_commit: self.object_placer.history.groups.last_edit,
            revision: self.draft_book.as_ref().unwrap().revision(),
            journal: self.draft_book.as_ref().and_then(|b| b.history_head(false)).map(|(id, _)| id),
        })
    }

    fn record_scene_edit(&mut self, world: &World, before: Option<Capture>) {
        let Some(mut before) = before else { return };
        let Some(mut after) = self.capture_scene_edit(world) else { return };
        // Selecting a different instance changes which original the controls
        // inspect. A selection click alone is not a calibration undo step.
        if before.state.source.map(|s| s.0) != after.state.source.map(|s| s.0) {
            before.state.source = None;
            after.state.source = None;
        }
        if before.group_commit != after.group_commit
            || before.state == after.state
            || std::mem::discriminant(&before.state.controls) != std::mem::discriminant(&after.state.controls)
        {
            return;
        }
        let when = Instant::now();
        let change = Change {
            before: before.state,
            after: after.state,
            when,
        };
        let awaiting_save = self.line_waiting_for_save();
        let h = &mut self.scene_history;
        h.deferred_line = None;
        h.redo.clear();
        h.latest_edit = Some(when);
        self.object_placer.discard_placement_redo();
        if let Some(id) = after.journal.filter(|id| *id >= before.revision) {
            h.journal.push_back((id, change));
            if h.journal.len() > LIMIT {
                h.journal.pop_front();
            }
        } else {
            if let Some(book) = &mut self.draft_book
                && let Err(error) = book.discard_redo()
            {
                self.status = aurora_i18n::tr!("arrange-draft-input-save-error", error = error.to_string());
            }
            h.deferred_line = awaiting_save.map(|id| (id, when));
            h.undo.push_back(change);
            if h.undo.len() > LIMIT {
                h.undo.pop_front();
            }
        }
    }

    // A keyboard or panel deletion may rebuild the line one frame after the
    // input. Attach its still-current editor step to the resulting journal
    // write so a single shortcut restores the member rows and pinned points.
    pub(in crate::build) fn attach_deferred_line_edit(&mut self, line: Uuid, serial: u64) {
        let h = &mut self.scene_history;
        if let Some((id, stamp)) = h.deferred_line.take()
            && id == line
            && h.undo.back().is_some_and(|edit| edit.when == stamp)
        {
            h.journal.push_back((serial, h.undo.pop_back().unwrap()));
            if h.journal.len() > LIMIT {
                h.journal.pop_front();
            }
        }
    }

    // UI value fields deliver many updates during one drag. Keep the initial
    // value and let the release frame include any durable line write as well.
    pub(in crate::build) fn finish_panel_history(&mut self, world: &World, before: Option<Capture>, held: bool) {
        if held {
            if self.scene_history.panel_drag.is_none() && before.as_ref().is_some_and(|c| c.state != self.scene_state(world)) {
                self.scene_history.panel_drag = before;
            }
        } else {
            let start = self.scene_history.panel_drag.take().or(before);
            self.record_scene_edit(world, start);
        }
    }

    pub(in crate::build) fn begin_line_history(&mut self, world: &World) {
        self.scene_history.pointer = self.capture_scene_edit(world);
    }

    pub(in crate::build) fn end_line_history(&mut self, world: &World, changed: bool) {
        let before = self.scene_history.pointer.take();
        if changed {
            self.record_scene_edit(world, before);
        }
    }

    pub(crate) fn placement_source_key(&mut self, world: &World, cycle: Option<bool>) {
        let before = self.capture_scene_edit(world);
        let p = &mut self.object_placer;
        if let Some(next) = cycle {
            if let Some(id) = p.sources.next_asset(&world.inventory, next) {
                p.sources.choose_member(&world.inventory, id);
            }
        } else {
            p.toggle_position_lock(world);
        }
        self.record_scene_edit(world, before);
    }

    pub(crate) fn begin_adjustment_history(&mut self, world: &World) {
        self.scene_history.adjustment = self.capture_scene_edit(world);
    }

    pub(crate) fn finish_adjustment_history(&mut self, world: &World, cancel: bool) {
        let before = self.scene_history.adjustment.take();
        if !cancel {
            self.record_scene_edit(world, before);
        }
    }

    fn restore_scene_state(&mut self, world: &World, s: &State) {
        let p = &mut self.object_placer;
        p.mode = s.settings.surface;
        p.follow_slope = s.settings.slope;
        p.stable_terrain = s.settings.stable_terrain;
        p.max_slope_degrees = s.settings.max_slope;
        if let Some((item, offset, (percent, axes))) = s.source {
            p.remember_size(item, percent, axes);
            if p.offsets.get(item) != offset {
                p.set_current_offset(item, offset);
                p.offsets.flush();
            }
            if let Some(v) = p.variation.as_mut().filter(|v| v.item == item) {
                v.edits.size = None;
                v.edits.axes = axes;
            }
        }
        p.sources.random = s.settings.random_items;
        p.sources.include_subpacks = s.settings.nested;
        p.max_li = s.settings.limit;
        p.allow_unmeasured = s.settings.allow_unknown;
        match &s.controls {
            Controls::Place {
                item,
                row,
                inline,
                source_rows,
                manual_heading,
                edits,
                locked,
                position_lock,
                offset,
                random_rotation,
                random_scale,
                range,
            } => {
                p.manual_heading = *manual_heading;
                p.locked_axes = *locked;
                p.locked = position_lock.filter(|l| p.lock_matches(world, *l));
                p.random_rotation = *random_rotation;
                p.random_scale = *random_scale;
                [p.min_scale_percent, p.max_scale_percent] = *range;
                if let Some(id) = *item
                    && super::super::object_placer_source::object(&world.inventory, id) == Some(id)
                {
                    if let Some(row) = row
                        && (p.sources.current_item(world) != Some(id)
                            || p.sources.selected != Some(*row)
                            || p.sources.inline_pool() != source_rows.as_ref())
                    {
                        p.sources.restore_scene_offer(&world.inventory, *row, id, *inline, source_rows);
                        p.direct.reset(p.sources.manual_revision);
                        p.draft_input = Default::default();
                    }
                    p.draft_input.panel_dirty = true;
                    p.sample_angle(id);
                    if let Some(v) = &mut p.variation {
                        v.edits = *edits;
                    }
                    if p.offsets.get(id) != *offset {
                        p.offsets.set(id, *offset);
                        p.offsets.flush();
                    }
                }
            }
            Controls::Brush {
                radius,
                spacing,
                density,
                stable,
                avoid,
                height,
                transform,
            } => {
                let b = &mut self.arrange_brush;
                b.radius = *radius;
                b.spacing = *spacing;
                b.density = *density;
                b.stable_ground = *stable;
                b.avoid_crowding = *avoid;
                b.height = *height;
                b.transform = *transform;
            }
            Controls::Line(line) => self.restore_line_edit(world, line),
            Controls::Select {
                surface,
                slope,
                range,
                gizmo,
                fields,
                group,
            } => {
                self.scene_history.fields = fields.clone();
                if let Some(g) = group {
                    if self.placement_group.roots() == g.roots && self.begin_group_panel_edit(world) {
                        [
                            self.placement_group.offset,
                            self.placement_group.rotation,
                            self.placement_group.scale,
                        ] = g.transform;
                    }
                } else if self.placement_group.active() {
                    self.cancel_group_gesture();
                }
                self.placement_group_input.surface = *surface;
                self.placement_group_input.follow_slope = *slope;
                self.placement_group_input.scale_range = *range;
                self.set_draft_gizmo_mode(*gizmo);
            }
        }
    }

    pub(in crate::build) fn scene_history_shortcut(&mut self, world: &World, redo: bool) {
        if !self.draft_context_matches(world) || world.teleporting || world.rlva.has("showinv") || world.rlva_drops_picks() {
            return;
        }
        if self.cancel_arrange_local_gesture() {
            return;
        }
        self.scene_history.deferred_line = None;
        let Some(book) = &self.draft_book else { return };
        let h = &self.scene_history;
        // An edit on any stack forks the redo timeline on the other stacks.
        let live = !self.local_mode;
        let history = &self.object_placer.history;
        let last_edit =
            h.latest_edit
                .max(book.last_user_edit)
                .max(history.groups.last_edit)
                .max(if live { history.latest_edit } else { None });
        let eligible = |when: Instant| !redo || last_edit.is_none_or(|cutoff| when >= cutoff);
        let editor = (if redo { h.redo.last() } else { h.undo.back() })
            .map(|c| c.when)
            .filter(|t| eligible(*t));
        let journal = book.history_head(redo).filter(|(_, t)| eligible(*t));
        let group = (if live {
            history.groups.newest(redo)
        } else {
            self.selected_live_history_time(redo)
        })
        .filter(|t| eligible(*t));
        let world_step = live.then(|| history.newest_placement(redo)).flatten().filter(|t| eligible(*t));
        let Some(newest) = editor.max(journal.map(|(_, t)| t)).max(world_step).max(group) else {
            return;
        };
        if editor == Some(newest) {
            let h = &mut self.scene_history;
            let mut c = if redo { h.redo.pop().unwrap() } else { h.undo.pop_back().unwrap() };
            self.restore_scene_state(world, if redo { &c.after } else { &c.before });
            c.when = Instant::now();
            if redo {
                self.scene_history.undo.push_back(c);
            } else {
                self.scene_history.redo.push(c);
            }
        } else if group == Some(newest) {
            if live {
                self.placement_group_undo(world, redo, Instant::now());
            } else {
                self.undo_selected_live_group(world, redo);
            }
        } else if world_step == Some(newest) {
            self.replay_world_placement(world, if redo { EditHistory::Redo } else { EditHistory::Undo }, Instant::now());
        } else if let Some((id, _)) = journal {
            if !(if redo { book.can_redo() } else { book.can_undo() })
                || (self.draft_publishing() && book.history_touches(redo, |entry| self.entry_queued_for_publish(entry)))
            {
                return;
            }
            let book = self.draft_book.as_mut().unwrap();
            if let Err(error) = if redo { book.redo() } else { book.undo() } {
                self.status = aurora_i18n::tr!("arrange-draft-input-save-error", error = error.to_string());
                return;
            }
            if let Some((_, c)) = self.scene_history.journal.iter().rev().find(|(serial, _)| *serial == id) {
                let state = if redo { &c.after } else { &c.before }.clone();
                self.restore_scene_state(world, &state);
            }
        }
    }
}

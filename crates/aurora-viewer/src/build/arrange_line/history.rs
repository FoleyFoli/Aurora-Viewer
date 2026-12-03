//! Only authoring inputs belong in Undo. Rays, projected curves, temporary slots,
//! queued jobs and pointer capture are recomputed from the current scene.
use super::*;

#[derive(Clone, PartialEq)]
pub(in crate::build) struct LineEdit {
    id: Option<Uuid>,
    seed: u64,
    points: Vec<Vec3>,
    mode: LineMode,
    prefix: u8,
    prior_shape: Option<interaction::ShapeChoice>,
    drawing: bool,
    existing: bool,
    smooth: bool,
    spacing: f32,
    yaw: f32,
    height: f32,
    lateral: f32,
    transform: LayoutTransform,
    follow_path: bool,
    surface: Option<SurfaceMode>,
    group_surface: Option<(Option<SurfaceMode>, bool)>,
    selection_gizmo: Option<crate::build::EditMode>,
    snap_lines: bool,
    snap_right_angle: bool,
    source: Option<(Uuid, Uuid, bool)>,
    source_rows: std::sync::Arc<[Uuid]>,
}

impl BuildTool {
    pub(in crate::build) fn line_waiting_for_save(&self) -> Option<Uuid> {
        self.arrange_line.as_ref()?.save_on_refresh.then(|| self.active_line_id()).flatten()
    }

    pub(in crate::build) fn line_edit_state(&self, world: &World) -> Option<LineEdit> {
        let d = self.arrange_line.as_ref()?;
        let src = &self.object_placer.sources;
        Some(LineEdit {
            id: d.saved.as_ref().map(|s| s.id),
            seed: d.seed,
            points: d.points.clone(),
            mode: d.mode,
            prefix: d.leading_spans,
            prior_shape: d.prior_shape.clone(),
            drawing: d.drawing,
            existing: d.existing,
            smooth: d.smooth,
            spacing: d.spacing,
            yaw: d.yaw_deg,
            height: d.height,
            lateral: d.lateral,
            transform: d.transform,
            follow_path: d.follow_path,
            surface: d.surface,
            group_surface: (d.existing || self.arrange_selecting())
                .then_some((self.placement_group_input.surface, self.placement_group_input.follow_slope)),
            selection_gizmo: self.arrange_selecting().then(|| self.draft_gizmo_mode()),
            snap_lines: d.snap_lines,
            snap_right_angle: d.snap_right_angle,
            source_rows: src.shared_pool(),
            source: src
                .selected
                .zip(src.current_item(world))
                .map(|(row, item)| (row, item, src.inline_source)),
        })
    }

    pub(in crate::build) fn restore_line_edit(&mut self, world: &World, edit: &LineEdit) {
        if let Some(id) = edit.id
            && self.draft_book.as_ref().and_then(|b| b.line(id)).is_none_or(|s| {
                s.members.iter().any(|id| self.entry_queued_for_publish(*id)) || !self.draft_book.as_ref().unwrap().line_editable(s)
            })
        {
            return;
        }
        if edit
            .source
            .is_some_and(|(_, item, _)| object_placer_source::object(&world.inventory, item) != Some(item))
        {
            return;
        }
        if self.arrange_line.is_none() {
            self.restore_line_edit_source(world, edit);
            self.arrange_ready(world);
            self.leave_arrange_select();
            if edit.existing {
                self.begin_arrange_line(world);
            } else {
                self.begin_new_line(world);
            }
        }
        if let Some(id) = edit.id {
            self.select_saved_line(world, id);
        }
        self.restore_line_edit_source(world, edit);
        let Some(d) = &mut self.arrange_line else { return };
        if edit.id.is_none() {
            d.saved = None;
            d.opened_line = None;
            d.frozen = false;
            d.existing = edit.existing;
        }
        d.source_controls = SourceControls::read(&self.object_placer);
        d.seed = edit.seed;
        d.points.clone_from(&edit.points);
        d.mode = edit.mode;
        self.preferred_line_shape = edit.mode;
        d.leading_spans = edit.prefix;
        d.prior_shape.clone_from(&edit.prior_shape);
        d.drawing = edit.drawing;
        d.smooth = edit.smooth;
        d.spacing = edit.spacing;
        d.yaw_deg = edit.yaw;
        d.height = edit.height;
        d.lateral = edit.lateral;
        d.transform = edit.transform;
        d.follow_path = edit.follow_path;
        d.surface = edit.surface;
        d.snap_lines = edit.snap_lines;
        d.snap_right_angle = edit.snap_right_angle;
        d.save_on_refresh = false;
        d.finish_after_save = false;
        d.replace_slots = false;
        d.restore_drag = false;
        d.tentative = None;
        d.snapped = None;
        d.insertion = None;
        d.last_snap = None;
        d.pressed = None;
        d.selected = d.points.len().checked_sub(1);
        d.preview_members.clear();
        if let Some((surface, slope)) = edit.group_surface {
            self.placement_group_input.surface = surface;
            self.placement_group_input.follow_slope = slope;
        }
        if let Some(gizmo) = edit.selection_gizmo
            && self.draft_gizmo_mode() != gizmo
        {
            self.set_draft_gizmo_mode(gizmo);
        }
        self.clear_draft_aims();
        self.mark_line_dirty();
    }

    fn restore_line_edit_source(&mut self, world: &World, edit: &LineEdit) {
        if let Some((row, item, inline)) = edit.source {
            let src = &mut self.object_placer.sources;
            if src.selected != Some(row) || src.current_item(world) != Some(item) || src.inline_pool() != edit.source_rows.as_ref() {
                src.restore_scene_offer(&world.inventory, row, item, inline, &edit.source_rows);
            }
        }
    }
}

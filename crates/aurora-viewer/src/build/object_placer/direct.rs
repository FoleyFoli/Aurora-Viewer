//! Arrange's neutral contact cursor. Only an intentional surface click may
//! enter a placement run. Nothing in the Ready hover path can rez inventory.
use super::{BuildSettings, BuildTool, Painter3d, Scene, SurfaceMode, Tool, World};
use crate::build::{Mods, placement_group, placer_surface::SurfaceHit};
use glam::Vec3;
use std::collections::HashSet;
use std::time::{Duration, Instant};
use uuid::Uuid;

type Pixel = (f32, f32);

#[derive(Debug, Clone, Copy)]
struct SurfacePress {
    pixel: Pixel,
    hit: SurfaceHit,
    /// Slab indices may be reused before release.
    object: Option<Uuid>,
    move_on_drag: bool,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum BoxOperation {
    Replace,
    Add,
    Remove,
}

impl BoxOperation {
    fn from_mods(mods: Mods) -> Self {
        if mods.shift {
            Self::Add
        } else if mods.ctrl {
            Self::Remove
        } else {
            Self::Replace
        }
    }

    fn affects(self, already_selected: bool) -> bool {
        match self {
            Self::Replace => true,
            Self::Add => !already_selected,
            Self::Remove => already_selected,
        }
    }
}

#[derive(Debug)]
struct BoxPreview {
    sampled_at: Instant,
    sample_cost: Duration,
    end: Pixel,
    hits: Vec<Uuid>,
    operation: BoxOperation,
    after: Vec<Uuid>,
    count: usize,
}

impl BoxPreview {
    fn update_operation(&mut self, selected: &[Uuid], operation: BoxOperation) {
        self.operation = operation;
        self.after.clear();
        match operation {
            BoxOperation::Replace => {
                self.after.extend_from_slice(&self.hits);
                self.count = self.hits.len();
            }
            BoxOperation::Add => {
                let selected_ids: HashSet<_> = selected.iter().copied().collect();
                self.after.extend_from_slice(selected);
                self.after
                    .extend(self.hits.iter().filter(|id| !selected_ids.contains(*id)).copied());
                self.count = self.after.len() - selected.len();
            }
            BoxOperation::Remove => {
                let removed: HashSet<_> = self.hits.iter().copied().collect();
                self.after.extend(selected.iter().filter(|id| !removed.contains(*id)).copied());
                self.count = selected.len() - self.after.len();
            }
        }
    }

    fn caption(&self) -> String {
        match self.operation {
            BoxOperation::Replace => self.count.to_string(),
            BoxOperation::Add => format!("+{}", self.count),
            BoxOperation::Remove => format!("−{}", self.count),
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Direct {
    placing: bool,
    presented: Option<Uuid>,
    press: Option<SurfacePress>,
    marker: Option<SurfaceHit>,
    revision: u64,
    explicit_revision: u64,
    select_hint: bool,
    has_source: bool,
    support_cache: Option<(Uuid, Vec3, Vec3, Instant, bool)>,
    box_start: Option<Pixel>,
    box_preview: Option<BoxPreview>,
}

impl Direct {
    pub(super) fn reset(&mut self, revision: u64) {
        *self = Self {
            revision,
            ..Default::default()
        };
    }
}

impl BuildTool {
    /// Report the preview submitted to the scene during a frame. A click can
    /// refresh the aim itself, so an identity first observed inside that click
    /// is too early to commit.
    pub(crate) fn arrange_frame_pose(&mut self, world: &World) -> Option<(usize, glam::Mat4)> {
        let pose = self.placer_visual_pose(world);
        self.object_placer.direct.presented = pose.and_then(|(idx, _)| world.objects.get(idx).map(|o| o.full_id));
        pose.or_else(|| self.publication_render_pose(world))
    }

    pub(crate) fn arrange_placing(&self) -> bool {
        self.object_placer.direct.placing
    }

    pub(super) fn clear_arrange_selection(&mut self) {
        self.cancel_group_gesture();
        self.placement_group.clear();
        self.placement_group_input.reset_gesture();
        self.placement_group.enabled = false;
    }

    pub(crate) fn arrange_ready(&mut self, world: &World) {
        self.arrange_drop_press();
        self.cancel_arrange_line();
        self.cancel_arrange_brush();
        self.clear_arrange_selection();
        self.object_placer.retire_stage();
        self.update_placer_receipt(world, Instant::now());
        self.status.clear();
    }

    fn arrange_sync_source(&mut self, world: &World) {
        let p = &mut self.object_placer;
        if self.local_mode || self.draft_book.is_some() {
            if p.direct.revision != p.sources.manual_revision {
                p.draft_input = Default::default();
                p.variation = None;
                p.locked = None;
                p.direct.revision = p.sources.manual_revision;
                p.direct.placing = false;
                self.mark_line_dirty();
            }
            return;
        }
        if p.direct.revision == p.sources.manual_revision {
            return;
        }
        if p.direct.placing && p.direct.explicit_revision == p.sources.explicit_revision {
            // Arrow navigation stays in this run. Keep its last world ray
            // when the pointer is on the panel, never its old press or UUID.
            let ray = p.last_world;
            p.retire_stage();
            p.direct.placing = true;
            p.direct.explicit_revision = p.sources.explicit_revision;
            p.last_world = ray;
            p.ui_replacement = ray.is_some();
            self.update_placer_receipt(world, Instant::now());
        } else {
            self.arrange_ready(world);
        }
    }

    pub(crate) fn arrange_can_start_here(&self, world: &World) -> bool {
        self.open
            && self.tool == Tool::ObjectPlacer
            && self.object_placer.sources.current_item(world).is_some()
            && !self.arrange_sample_busy()
            && !self.brush_enabled()
            && !self.arrange_batch_active()
            && self.arrange_line.is_none()
            && world.rlva_can_rez(None)
            && !world.rlva_drops_picks()
    }

    pub(super) fn arrange_pick(&mut self, world: &World, settings: &BuildSettings, scene: &Scene, cursor: Pixel) -> Option<SurfaceHit> {
        if world.rlva_drops_picks() {
            return None;
        }
        let ray = self.placement_aim_ray(cursor);
        let hit = self.arrange_scene_contact(world, settings, scene, ray)?;
        let reach = world
            .rlva_select_limit()
            .into_iter()
            .chain(settings.select_limit())
            .reduce(f32::min);
        reach.is_none_or(|d| hit.point.distance(world.agent.position) <= d).then_some(hit)
    }

    pub(super) fn arrange_scene_contact(
        &mut self,
        world: &World,
        settings: &BuildSettings,
        scene: &Scene,
        ray: (Vec3, Vec3),
    ) -> Option<SurfaceHit> {
        let far = settings.select_limit().map_or(512., |d| d + ray.0.distance(world.agent.position));
        let excluded = self.staged_root_indices(world);
        let p = &mut self.object_placer;
        p.parcel.pick(
            world,
            scene,
            ray,
            far,
            SurfaceMode::Scene,
            &mut p.candidates,
            Instant::now(),
            excluded,
        )
    }

    // Use the actual triangles of the clicked prim to distinguish a broad
    // upward-facing patch from a large object's narrow branch or vertical wall.
    // This is a gesture affordance. Shift-click always designates an editable root.
    fn broad_support(world: &World, scene: &Scene, idx: usize, hit: SurfaceHit) -> bool {
        let normal = hit.normal.normalize_or_zero();
        if normal.z < 0.65 || world.objects.get(idx).is_none_or(|o| o.scale.max_element() < 1.5) {
            return false;
        }
        let u = normal.any_orthonormal_vector() * 0.72;
        let v = normal.cross(u);
        [u, -u, v, -v].into_iter().all(|offset| {
            let center = hit.point + offset;
            scene
                .edit_hit_point(world, idx, (center + normal * 0.16, -normal))
                .is_some_and(|sample| sample.distance_squared(center) < 0.08 * 0.08)
        })
    }

    pub(super) fn arrange_selects(&mut self, world: &World, settings: &BuildSettings, scene: &Scene, hit: SurfaceHit, mods: Mods) -> bool {
        let Some(idx) = hit.target else { return false };
        let Some(object) = world.objects.get(idx) else { return false };
        if !crate::build::passes_select_filters(world, settings, idx)
            || !placement_group::editable(world, world.objects.linkset_root(idx), self.placement_group.shared, false)
        {
            return false;
        }
        if mods.shift || mods.ctrl || self.object_placer.sources.current_item(world).is_none() || self.placement_group.contains(world, idx)
        {
            return true;
        }
        let now = Instant::now();
        let cache = &mut self.object_placer.direct.support_cache;
        if let Some((id, point, normal, when, broad)) = *cache
            && id == object.full_id
            && now.saturating_duration_since(when).as_millis() < 120
            && point.distance_squared(hit.point) < 0.000225
            && normal.dot(hit.normal) > 0.995
        {
            return !broad;
        }
        let broad = Self::broad_support(world, scene, idx, hit);
        *cache = Some((object.full_id, hit.point, hit.normal, now, broad));
        !broad
    }

    pub(crate) fn arrange_cursor_hint(&self) -> &'static str {
        if self.local_mode {
            return aurora_i18n::tr!("arrange-draft-direct-hint");
        }
        if self.draft_book.is_some() && self.has_direct_draft() {
            return aurora_i18n::tr!("arrange-live-direct-hint");
        }
        if self.object_placer.direct.marker.is_none() {
            aurora_i18n::tr!("arrange-ready-hint")
        } else if self.object_placer.direct.select_hint {
            aurora_i18n::tr!("arrange-ready-prop")
        } else if !self.object_placer.direct.has_source {
            aurora_i18n::tr!("placer-choose")
        } else {
            aurora_i18n::tr!("arrange-ready-support")
        }
    }

    /// The drag preview and button release must use identical permission, geometry and linkset rules.
    pub(super) fn arrange_box_hits(&self, world: &World, s: &BuildSettings, scene: Option<&Scene>, a: Pixel, b: Pixel) -> Vec<Uuid> {
        let rect = egui::Rect::from_two_pos(egui::pos2(a.0, a.1), egui::pos2(b.0, b.1));
        let now = Instant::now();
        let mut seen = HashSet::new();
        let limit = world.rlva_select_limit().into_iter().chain(s.select_limit()).reduce(f32::min);
        world
            .objects
            .iter()
            .filter_map(|(i, _)| self.rectangle_unit(world, s, scene, i, rect, now, limit, false))
            .filter(|key| seen.insert(*key))
            .filter_map(|key| world.objects.index_of(&key))
            .filter(|idx| placement_group::editable(world, *idx, self.placement_group.shared, false))
            .filter_map(|idx| world.objects.get(idx).map(|o| o.full_id))
            .filter(|id| !self.staged_placer_roots().any(|root| root == *id))
            .take(1024)
            .collect()
    }

    fn update_arrange_box_preview(&mut self, world: &World, s: &BuildSettings, scene: Option<&Scene>, a: Pixel, b: Pixel, mods: Mods) {
        if world.rlva_drops_picks() {
            self.object_placer.direct.box_preview = None;
            return;
        }
        let now = Instant::now();
        let operation = BoxOperation::from_mods(mods);
        let preview = &mut self.object_placer.direct.box_preview;
        if let Some(cached) = preview {
            // Coalesce pointer events and periodically pick moving geometry even if the mouse is still.
            let interval = Duration::from_millis(if cached.end == b { 250 } else { 67 });
            if now.duration_since(cached.sampled_at) < interval.max(cached.sample_cost * 5) {
                if cached.operation != operation {
                    cached.update_operation(self.placement_group.roots(), operation);
                }
                return;
            }
        }
        let hits = self.arrange_box_hits(world, s, scene, a, b);
        let sampled_at = Instant::now();
        let mut preview = BoxPreview {
            sampled_at,
            sample_cost: sampled_at.duration_since(now),
            end: b,
            hits,
            operation,
            after: Vec::new(),
            count: 0,
        };
        preview.update_operation(self.placement_group.roots(), operation);
        self.object_placer.direct.box_preview = Some(preview);
    }

    pub(crate) fn arrange_outline_roots(&self) -> &[Uuid] {
        if let Some(preview) = &self.object_placer.direct.box_preview {
            &preview.after
        } else if self.placement_group.enabled {
            self.placement_group.roots()
        } else {
            &[]
        }
    }

    pub(crate) fn draw_arrange_box_count(&self, p: &Painter3d, cursor: egui::Pos2) {
        if let Some(preview) = &self.object_placer.direct.box_preview {
            crate::build::placement_gizmos::screen_readout(p, cursor, &preview.caption());
        }
    }

    fn arrange_box_select(&mut self, world: &World, s: &BuildSettings, scene: Option<&Scene>, a: Pixel, b: Pixel, mods: Mods) {
        if world.rlva_drops_picks() {
            return;
        }
        // Recheck the exact release coordinates and current permissions even if a sample is recent.
        let hits = self.arrange_box_hits(world, s, scene, a, b);
        let operation = BoxOperation::from_mods(mods);
        if operation == BoxOperation::Replace {
            self.clear_arrange_selection();
        }
        for id in hits {
            if let Some(idx) = world.objects.index_of_uuid(&id)
                && operation.affects(self.placement_group.contains(world, idx))
            {
                self.placement_group.select(world, Some(idx), true);
            }
        }
        self.placement_group.enabled = self.placement_group.count() > 0;
    }

    fn arrange_begin_stage(&mut self, world: &World, s: &BuildSettings, scene: &Scene, cursor: Pixel, hit: SurfaceHit) -> bool {
        if self.draft_inventory_input() {
            return false;
        }
        if !self.arrange_can_start_here(world) {
            return false;
        }
        let now = Instant::now();
        if let Some(cmd) = self.object_placer.parcel.track(world, Some(hit.point), now) {
            self.send(cmd);
        }
        if self.object_placer.parcel.build_right(world, now) == crate::world::land::BuildRight::Denied {
            self.status = aurora_i18n::tr!("placer-no-build-rights").to_owned();
            return false;
        }
        self.clear_arrange_selection();
        self.object_placer.direct.press = None;
        self.object_placer.direct.marker = None;
        self.object_placer.direct.placing = true;
        self.object_placer.direct.explicit_revision = self.object_placer.sources.explicit_revision;
        self.status.clear();
        self.object_placer.release_capture();
        self.placer_hover(world, s, Some(scene), cursor, Mods::default(), false);
        if self.object_placer.aim.is_none() && self.object_placer.mode != SurfaceMode::Navmesh {
            self.object_placer.direct.placing = false;
            return false;
        }
        true
    }

    pub(crate) fn arrange_start_here(&mut self, world: &World, s: &BuildSettings, scene: &Scene, cursor: Pixel) -> bool {
        if self.missing_draft_scope(world) {
            self.clear_draft_aims();
            return false;
        }
        self.arrange_sync_source(world);
        if self.draft_inventory_input() {
            if !self.arrange_can_start_here(world) {
                return false;
            }
            self.leave_arrange_select();
            self.object_placer.world_menu_paused = false;
            self.object_placer.direct.placing = true;
            return self.direct_draft_hover(world, s, scene, cursor, Mods::default());
        }
        let Some(hit) = self.arrange_pick(world, s, scene, cursor) else {
            return false;
        };
        self.object_placer.world_menu_paused = false;
        self.arrange_begin_stage(world, s, scene, cursor, hit)
    }

    pub(crate) fn arrange_down(&mut self, world: &World, s: &BuildSettings, scene: &Scene, cursor: Pixel, mods: Mods) {
        if self.missing_draft_scope(world) {
            self.clear_draft_aims();
            return;
        }
        self.arrange_sync_source(world);
        self.arrange_drop_press();
        if mods.alt || self.object_placer.world_menu_paused || self.object_placer.sources.picker.is_some() {
            return;
        }
        if self.arrange_batch_active() {
            return;
        }
        if self.arrange_sample_busy() {
            if self.arrange_sample_armed() {
                self.arrange_sample_pointer(world, s, scene, cursor, true);
            }
            return;
        }
        if mods.ctrl && !mods.shift && self.begin_line_back_click(cursor) {
            self.begin_line_history(world);
            return;
        }
        if self.arrange_selection_down(world, s, scene, cursor, mods) {
            return;
        }
        if self.brush_enabled() {
            if !self.arrange_sample_busy()
                && !mods.shift
                && !mods.ctrl
                && !self.arrange_brush.erasing
                && self.brush_adjusting_at().is_none()
            {
                self.brush_point(world, s, scene, cursor, true);
            }
            return;
        }
        if self.arrange_line.is_some() {
            // Back-out and modified selection have already had their turn.
            // A scale chord on an unmodifiable source must never pin a point.
            if !mods.ctrl && !mods.shift {
                self.line_down(world, s, scene, cursor);
            }
            return;
        }
        if self.draft_inventory_input() && (self.local_mode || !self.placement_group.active()) {
            if self.direct_draft_hover(world, s, scene, cursor, mods) {
                self.object_placer.draft_input.press = Some(cursor);
                return;
            }
            if self.local_mode || self.arrange_placing() {
                return;
            }
        }
        if self.arrange_placing() {
            self.placer_hover(world, s, Some(scene), cursor, mods, false);
            let shown = self.object_placer.direct.presented;
            if self.object_placer.retry_on_click.is_some() || shown.is_some_and(|id| self.staged_placer_roots().any(|root| root == id)) {
                self.placer_down(world, cursor, mods);
            } else {
                self.object_placer.release_capture();
            }
            return;
        }
        if self.placement_group.enabled && (self.placement_group.active() || self.placement_group_input.carrying()) {
            self.placement_group_press(world, s, None, None, cursor, mods);
            return;
        }
        let hit = self.arrange_pick(world, s, scene, cursor);
        self.object_placer.direct.box_start = hit.is_none_or(|h| h.target.is_none()).then_some(cursor);
        let Some(hit) = hit else { return };
        let edit = hit.target.is_some_and(|i| {
            crate::build::passes_select_filters(world, s, i)
                && placement_group::editable(world, world.objects.linkset_root(i), self.placement_group.shared, false)
        });
        let has_source = self.object_placer.sources.current_item(world).is_some();
        if let Some(i) = hit.target
            && self.arrange_selects(world, s, scene, hit, mods)
        {
            self.placement_group.enabled = true;
            self.placement_group_press(world, s, Some(i), Some(hit.point), cursor, mods);
            self.placement_group.enabled = self.placement_group.count() > 0;
            return;
        }
        if has_source && !mods.shift && !mods.ctrl {
            self.object_placer.direct.press = Some(SurfacePress {
                pixel: cursor,
                hit,
                object: hit.target.and_then(|i| world.objects.get(i).map(|o| o.full_id)),
                move_on_drag: edit,
            });
        }
    }

    fn arrange_drag(&mut self, world: &World, s: &BuildSettings, cursor: Pixel) -> bool {
        if let Some(start) = self.object_placer.direct.box_start
            && (self.rect.is_some() || super::super::rect_dragged(start, cursor, self.cam.ppp))
        {
            self.rect = Some((start, cursor, false));
            self.rect_walked = true;
            self.object_placer.direct.press = None;
            return true;
        }
        let Some(press) = self.object_placer.direct.press else {
            return false;
        };
        if !super::super::rect_dragged(press.pixel, cursor, self.cam.ppp) {
            return false;
        }
        self.object_placer.direct.press = None;
        if press.move_on_drag
            && let Some(idx) = press.object.and_then(|id| world.objects.index_of_uuid(&id))
        {
            self.placement_group.enabled = true;
            self.placement_group_press(world, s, Some(idx), Some(press.hit.point), press.pixel, Mods::default());
            self.placement_group.enabled = self.placement_group.count() > 0;
        }
        true
    }

    pub(crate) fn arrange_hover(
        &mut self,
        world: &World,
        s: &BuildSettings,
        scene: Option<&Scene>,
        cursor: Pixel,
        mods: Mods,
        inactive: bool,
    ) {
        if self.missing_draft_scope(world) {
            self.clear_draft_aims();
            return;
        }
        self.arrange_sync_source(world);
        let blocked = inactive || mods.alt || self.object_placer.world_menu_paused || self.object_placer.sources.picker.is_some();
        if self.arrange_batch_active() {
            return;
        }
        if self.arrange_sample_busy() {
            self.clear_draft_aims();
            self.object_placer.direct.marker = None;
            if let Some(scene) = scene.filter(|_| !blocked) {
                self.arrange_sample_pointer(world, s, scene, cursor, false);
            } else {
                self.clear_sample_hover();
            }
            return;
        }
        if self.arrange_selection_hover(world, s, scene, cursor, mods, blocked) {
            self.object_placer.direct.marker = None;
            return;
        }
        if self.brush_enabled() {
            if blocked || self.arrange_sample_busy() {
                self.brush_blocked();
            } else if let Some(scene) = scene {
                self.brush_point(world, s, scene, cursor, false);
            }
            return;
        }
        if self.arrange_line.is_some() {
            self.object_placer.direct.marker = None;
            if mods.alt && !self.object_placer.world_menu_paused && self.object_placer.sources.picker.is_none() {
                self.line_suspend_camera();
            } else if blocked {
                self.line_blocked();
            } else if let Some(scene) = scene {
                self.line_hover(world, s, scene, cursor);
            }
            return;
        }
        if self.draft_inventory_input() && (self.local_mode || !self.placement_group.enabled) {
            if blocked {
                self.object_placer.draft_input.press = None;
                if inactive
                    && !mods.alt
                    && !self.object_placer.world_menu_paused
                    && self.object_placer.sources.picker.is_none()
                    && let Some(scene) = scene
                {
                    self.refresh_direct_panel_guide(world, s, scene);
                }
                return;
            }
            if let Some(scene) = scene
                && self.direct_draft_hover(world, s, scene, cursor, mods)
            {
                self.object_placer.direct.marker = None;
                return;
            }
            if self.local_mode || self.arrange_placing() {
                return;
            }
        }
        if self.arrange_placing() {
            self.placer_hover(world, s, scene, cursor, mods, blocked);
            return;
        }
        self.object_placer.direct.marker = None;
        if !blocked {
            self.arrange_drag(world, s, cursor);
            if self.object_placer.direct.box_start.is_some()
                && let Some((a, b, _)) = self.rect
            {
                self.update_arrange_box_preview(world, s, scene, a, b, mods);
                return;
            }
        }
        if self.placement_group.enabled {
            self.placement_group_hover(world, s, scene, cursor, blocked);
            if self.placement_group.count() == 0 {
                self.placement_group.enabled = false;
            }
            if self.placement_group.active() || self.placement_group_input.carrying() {
                return;
            }
        }
        if blocked {
            return;
        }
        let hit = scene.and_then(|scene| self.arrange_pick(world, s, scene, cursor));
        self.object_placer.direct.has_source = self.object_placer.sources.current_item(world).is_some();
        self.object_placer.direct.select_hint = hit
            .zip(scene)
            .is_some_and(|(hit, scene)| self.arrange_selects(world, s, scene, hit, mods));
        self.object_placer.direct.marker = hit;
        self.placement_aim.contact = hit.map(|v| v.point);
        if !self.draft_publishing()
            && let Some(cmd) = self.object_placer.parcel.track(world, self.placement_aim.contact, Instant::now())
        {
            self.send(cmd);
        }
    }

    pub(crate) fn arrange_up(&mut self, world: &World, s: &BuildSettings, scene: Option<&Scene>, cursor: Pixel, mods: Mods) {
        if self.missing_draft_scope(world) {
            self.clear_draft_aims();
            return;
        }
        self.arrange_sync_source(world);
        if self.arrange_batch_active() {
            return;
        }
        if self.arrange_selection_up(world, s, scene, cursor, mods) {
            return;
        }
        if self.brush_enabled() {
            if self.arrange_brush.erasing {
                return;
            }
            if !mods.alt && !self.object_placer.world_menu_paused {
                if self.arrange_brush.drawing
                    && let Some(scene) = scene
                {
                    self.brush_point(world, s, scene, cursor, false);
                }
                let ids = std::mem::take(&mut self.arrange_brush.pending_finalize);
                self.finalize_local_edit(world, &ids);
            }
            self.brush_blocked();
            return;
        }
        if self.arrange_line.is_some() {
            if mods.alt {
                self.line_suspend_camera();
            } else if self.object_placer.world_menu_paused {
                self.line_blocked();
            } else if let Some(scene) = scene {
                self.line_up(world, s, scene, cursor);
            }
            return;
        }
        if self.draft_inventory_input() {
            if let Some(start) = self.object_placer.draft_input.press.take() {
                if !mods.alt
                    && !self.object_placer.world_menu_paused
                    && !self.arrange_sample_busy()
                    && !super::super::rect_dragged(start, cursor, self.cam.ppp)
                    && let Some(scene) = scene
                    && self.direct_draft_hover(world, s, scene, cursor, mods)
                    && self.object_placer.parcel.surface_confirmed()
                    && let Some(item) = self.object_placer.sources.current_item(world)
                    && self.save_draft_aims(world, None)
                {
                    self.object_placer.sources.placed_if_current(world, item);
                    self.object_placer.variation = None;
                    self.object_placer.draft_input.handle = None;
                    self.object_placer.locked = None;
                }
                return;
            }
            if self.local_mode || self.arrange_placing() {
                return;
            }
        }
        if mods.alt || self.object_placer.world_menu_paused || self.arrange_sample_busy() {
            self.placement_group_blocked_release();
            return;
        }
        if self.arrange_placing() {
            self.placer_up(world, s, scene, cursor, mods);
            return;
        }
        self.arrange_drag(world, s, cursor);
        self.object_placer.direct.box_preview = None;
        let box_start = self.object_placer.direct.box_start.take();
        if box_start.is_some()
            && let Some((a, b, _)) = self.rect.take()
        {
            self.rect_walked = false;
            self.arrange_box_select(world, s, scene, a, b, mods);
            return;
        }
        if box_start.is_some() && self.object_placer.sources.current_item(world).is_none() && !mods.shift && !mods.ctrl {
            self.clear_arrange_selection();
        }
        if let Some(press) = self.object_placer.direct.press.take() {
            if let Some(scene) = scene
                && press.object.is_none_or(|id| world.objects.index_of_uuid(&id).is_some())
                && let Some(hit) = self.arrange_pick(world, s, scene, press.pixel)
                && hit.target.and_then(|i| world.objects.get(i).map(|o| o.full_id)) == press.object
            {
                self.arrange_begin_stage(world, s, scene, press.pixel, hit);
            }
            return;
        }
        if self.placement_group.enabled {
            self.placement_group_release(world, s, scene, cursor, mods);
        }
    }

    pub(crate) fn suspend_arrange_pointer(&mut self) {
        self.interrupt_world_gizmo();
        self.suspend_draft_transform();
        self.drop_selection_press();
        self.object_placer.release_capture();
        self.placement_group_blocked_release();
        self.line_suspend_camera();
    }

    pub(crate) fn arrange_drop_press(&mut self) {
        self.drop_selection_press();
        if self.brush_enabled() {
            self.brush_blocked();
        }
        self.object_placer.draft_input.press = None;
        self.object_placer.direct.press = None;
        self.object_placer.direct.box_preview = None;
        if self.object_placer.direct.box_start.take().is_some() {
            self.rect = None;
            self.rect_walked = false;
        }
    }

    pub(crate) fn arrange_marker(&self, p: &Painter3d, world: &World, size: f32) {
        if self.arrange_batch_active() {
            return;
        }
        if self.brush_enabled() {
            self.brush_draw(p, world, size);
            return;
        }
        if self.arrange_line.is_some() {
            self.line_draw(p, size);
            return;
        }
        let Some(hit) = self.object_placer.direct.marker else { return };
        let normal = hit.normal.normalize_or(Vec3::Z);
        let u = normal.any_orthonormal_vector();
        let v = normal.cross(u);
        let at = hit.point + normal * 0.012;
        let radius = p.cam.meters_for_points(at, 9. * size).max(0.012);
        let color = p.pal.ink;
        for axis in [u, v] {
            p.line_cased(at - axis * radius, at + axis * radius, color, 2. * size);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrange_box_preview_counts_only_changes_and_preserves_the_rest_of_the_selection() {
        let [a, b, c] = [1u128, 2, 3].map(Uuid::from_u128);
        let mut preview = BoxPreview {
            sampled_at: Instant::now(),
            sample_cost: Duration::ZERO,
            end: (100., 100.),
            hits: vec![b, c],
            operation: BoxOperation::Replace,
            after: Vec::new(),
            count: 0,
        };
        let selected = [a, b];
        for (mods, expected, label) in [
            (Mods::default(), vec![b, c], "2"),
            (
                Mods {
                    shift: true,
                    ..Default::default()
                },
                vec![a, b, c],
                "+1",
            ),
            (
                Mods {
                    ctrl: true,
                    ..Default::default()
                },
                vec![a],
                "−1",
            ),
            (
                Mods {
                    shift: true,
                    ctrl: true,
                    alt: false,
                },
                vec![a, b, c],
                "+1",
            ),
        ] {
            preview.update_operation(&selected, BoxOperation::from_mods(mods));
            assert_eq!(preview.after, expected);
            assert_eq!(preview.caption(), label);
        }
    }

    #[test]
    fn arrange_box_preview_and_commit_recheck_shared_permissions() {
        use crate::build::geom::Cam;
        use crate::ui::context::flags::{OBJECT_MOVE, OBJECT_YOU_OWNER};
        let (mut world, scene, own, shared) = crate::scene::picking::tests::scene_with_two_objects();
        let mut tool = BuildTool::default();
        tool.open_build(Tool::ObjectPlacer);
        let settings = BuildSettings::default();
        let own_id = world.objects.get(own).unwrap().full_id;
        let shared_id = world.objects.get(shared).unwrap().full_id;
        let focus = world.objects.get(own).unwrap().position;
        let eye = focus - 8.0 * Vec3::X;
        let view = glam::camera::rh::view::look_at_mat4(eye, focus, Vec3::Z);
        let projection = glam::camera::rh::proj::directx::perspective_infinite_reverse(1.0, 1.0, 0.1);
        tool.cam = Cam::new(eye, focus, projection * view, 1.0, 800.0, 800.0, 1.0);
        world.agent.position = eye;
        world.objects.get_mut(own).unwrap().update_flags = OBJECT_YOU_OWNER | OBJECT_MOVE;
        world.objects.get_mut(shared).unwrap().update_flags = OBJECT_MOVE;
        let (a, b) = ((0., 0.), (800., 800.));
        let mods = Mods::default();
        tool.update_arrange_box_preview(&world, &settings, Some(&scene), a, b, mods);
        assert!(tool.arrange_outline_roots().contains(&own_id));
        assert!(!tool.arrange_outline_roots().contains(&shared_id));
        assert!(tool.placement_group.roots().is_empty());
        tool.arrange_drop_press();
        tool.placement_group.shared = true;
        tool.update_arrange_box_preview(&world, &settings, Some(&scene), a, b, mods);
        assert!(tool.arrange_outline_roots().contains(&shared_id));
        // A permission change between the last sample and mouse-up must take effect.
        world.objects.get_mut(shared).unwrap().update_flags = 0;
        tool.arrange_box_select(&world, &settings, Some(&scene), a, b, mods);
        assert!(tool.placement_group.roots().contains(&own_id));
        assert!(!tool.placement_group.roots().contains(&shared_id));
    }

    #[test]
    fn arrange_broad_support_checks_the_drawn_face_near_the_contact() {
        let (mut world, scene, idx, _) = crate::scene::picking::tests::scene_with_two_objects();
        // The fixture supplies one quad on local -X. Rotate that quad to face up.
        let o = world.objects.get_mut(idx).unwrap();
        o.scale = Vec3::new(1., 8., 8.);
        o.rotation = glam::Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        let top = o.position + Vec3::Z * 0.5;
        let hit = SurfaceHit {
            point: top,
            normal: Vec3::Z,
            target: Some(idx),
        };
        assert!(BuildTool::broad_support(&world, &scene, idx, hit));
        // The same large part can be tapped near its rim to select it.
        assert!(!BuildTool::broad_support(
            &world,
            &scene,
            idx,
            SurfaceHit {
                point: top + Vec3::Y * 3.95,
                ..hit
            }
        ));
        assert!(!BuildTool::broad_support(
            &world,
            &scene,
            idx,
            SurfaceHit { normal: Vec3::X, ..hit }
        ));
        world.objects.get_mut(idx).unwrap().scale = Vec3::new(1., 8., 0.4);
        assert!(!BuildTool::broad_support(&world, &scene, idx, hit));
    }
}

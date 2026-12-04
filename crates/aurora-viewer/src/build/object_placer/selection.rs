//! Selection is a pointer mode independent of Direct, Line and Brush. Local IDs
//! refer to durable journal entries. World IDs refer to permission-checked roots.
use super::{BuildSettings, BuildTool, Scene, Tool, World};
use crate::build::{Mods, family, local_draft::DraftStatus, passes_select_filters, placement_group, rect_dragged};
use std::collections::HashSet;
use std::time::{Duration, Instant};
use uuid::Uuid;

mod marquee;

type Pixel = (f32, f32);

#[path = "selection_menu.rs"]
mod selection_menu;
pub(crate) use selection_menu::{ArrangeMenuPick, ArrangeMenuSelection};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Draft(Uuid),
    World(Uuid),
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum LocalSelection {
    Object(Uuid),
    Line(Uuid),
}

#[derive(Clone, Copy, Debug)]
struct Press {
    start: Pixel,
    hit: Option<Target>,
    mods: Mods,
}

#[derive(Debug, Default)]
pub(in crate::build) struct Selection {
    enabled: bool,
    live_members: Vec<(usize, Uuid)>,
    finish_world_drag: bool,
    local: HashSet<LocalSelection>,
    // First selected stays the native primary for the grid, pivot and rotation.
    order: Vec<LocalSelection>,
    hover: Option<Target>,
    sampled: Option<(Pixel, glam::Mat4, Instant)>,
    press: Option<Press>,
    group_press: bool,
    marquee: marquee::Marquee,
}

impl BuildTool {
    pub(crate) fn arrange_selecting(&self) -> bool {
        self.arrange_select.enabled
    }

    pub(crate) fn arrange_selection_busy(&self) -> bool {
        self.has_selection_press()
            || self.local_move_pending()
            || self.local_carry_active()
            || self.local_handle_dragging()
            || self.arrange_world_dragging()
            || self.placement_group.active()
            || self.placement_group_input.carrying()
            || self.group_adjusting()
            || self.line_pointer_active()
    }

    /// An ordinary selection survives the viewer's Return to avatar command.
    pub(crate) fn arrange_escape_idle(&self) -> bool {
        self.tool == Tool::ObjectPlacer && self.arrange_selecting() && !self.arrange_sample_busy() && !self.arrange_selection_busy()
    }

    pub(crate) fn selected_draft_ids(&self) -> Vec<Uuid> {
        let Some(book) = &self.draft_book else { return Vec::new() };
        let mut ids = Vec::new();
        for selection in &self.arrange_select.order {
            let members = match selection {
                LocalSelection::Line(id) => book.line(*id).map_or(&[][..], |line| line.members.as_slice()),
                LocalSelection::Object(id) => std::slice::from_ref(id),
            };
            ids.extend(
                members
                    .iter()
                    .filter(|id| book.entry(**id).is_some_and(|e| e.status == DraftStatus::Local)),
            );
        }
        ids
    }

    /// Parcel review selects the listed local objects exactly. A line can
    /// cross parcel boundaries, so ordinary whole-line hit expansion would
    /// select unrelated destinations here.
    pub(in crate::build) fn select_exact_local_drafts(&mut self, world: &World, ids: &[Uuid]) -> bool {
        if ids.is_empty()
            || !self.open
            || self.tool != Tool::ObjectPlacer
            || !self.draft_context_matches(world)
            || world.rlva.has("showinv")
            || world.rlva_drops_picks()
            || ids.iter().any(|id| {
                self.entry_queued_for_publish(*id)
                    || !self
                        .draft_book
                        .as_ref()
                        .is_some_and(|book| book.entry(*id).is_some_and(|entry| entry.status == DraftStatus::Local))
            })
        {
            return false;
        }
        self.enter_arrange_select(world);
        for id in ids {
            let target = LocalSelection::Object(*id);
            if self.arrange_select.local.insert(target) {
                self.arrange_select.order.push(target);
            }
        }
        true
    }

    pub(in crate::build) fn single_calibration_entry(&self) -> Option<&crate::build::local_draft::DraftEntry> {
        let [LocalSelection::Object(id)] = self.arrange_select.order.as_slice() else {
            return None;
        };
        let book = self.draft_book.as_ref()?;
        let entry = book.entry(*id)?;
        (self.arrange_selecting()
            && self.placement_group.count() == 0
            && book.line_for_member(*id).is_none()
            && entry.status == DraftStatus::Local
            && !self.entry_queued_for_publish(*id))
        .then_some(entry)
    }

    /// Only the named single-asset Offset control calibrates the source. Dragging
    /// a group, or changing the selected instance's world position, is an instance edit.
    pub(crate) fn set_selected_source_offset(&mut self, world: &World, scene: &Scene, id: Uuid, value: f32) {
        if !value.is_finite() || !self.draft_context_matches(world) || world.rlva.has("showinv") || world.rlva_drops_picks() {
            return;
        }
        let Some(mut entry) = self.single_calibration_entry().filter(|e| e.id == id).cloned() else {
            return;
        };
        let Some(old) = self.object_placer.prepare_offset(entry.item) else {
            return;
        };
        let value = value.clamp(-super::OFFSET_LIMIT, super::OFFSET_LIMIT);
        if value == old {
            return;
        }
        let Some(origin) = world.main_region.and_then(|handle| world.region_offset(handle)) else {
            return;
        };
        let pos = glam::Vec3::from(entry.position);
        let axis = if self.placement_group_input.follow_slope {
            let authored = scene.arrange_template_pose(world, entry.item).map_or(glam::Quat::IDENTITY, |p| p.0);
            (glam::Quat::from_array(entry.rotation) * authored.inverse() * glam::Vec3::Z).normalize_or(glam::Vec3::Z)
        } else {
            glam::Vec3::Z
        };
        let corrected = pos + axis * (value - old);
        if !world.rlva_can_place_at(corrected + origin) || Self::region_at(world, corrected + origin).map(|(h, _)| h) != world.main_region {
            return;
        }
        let item = entry.item;
        entry.position = corrected.to_array();
        match self.draft_book.as_mut().unwrap().update(entry) {
            Ok(()) => self.object_placer.set_current_offset(item, value),
            Err(error) => self.status = aurora_i18n::tr!("arrange-draft-edit-error", error = error.to_string()),
        }
    }

    pub(crate) fn remember_selected_size(
        &mut self,
        world: &World,
        old: &crate::build::local_draft::DraftEntry,
        new: &crate::build::local_draft::DraftEntry,
    ) {
        if old.id != new.id
            || old.item != new.item
            || old.scale == new.scale
            || self.single_calibration_entry() != Some(new)
            || !self.object_placer.draft_scalable(world, new.item)
        {
            return;
        }
        let Some(authored) = self.object_placer.draft_original_size(world, new.item) else {
            return;
        };
        let factors = glam::Vec3::from(new.scale);
        let percent = (factors.x * 100.)
            .round()
            .clamp(f32::from(super::MIN_SCALE_PERCENT), f32::from(super::MAX_SCALE_PERCENT)) as u16;
        let uniform = factors.abs_diff_eq(glam::Vec3::splat(super::factor(percent)), 0.00001);
        let (percent, axes) = if uniform {
            (percent, super::AxisEdits::default())
        } else {
            (super::ORIGINAL, super::AxisEdits::exact(authored * factors))
        };
        let p = &mut self.object_placer;
        p.remember_size(new.item, percent, axes);
        if let Some(v) = p.variation.as_mut().filter(|v| v.item == new.item) {
            v.edits.size = None;
            v.edits.axes = axes;
        }
    }

    pub(crate) fn single_selected_local_line(&self) -> Option<Uuid> {
        let [LocalSelection::Line(id)] = self.arrange_select.order.as_slice() else {
            return None;
        };
        let line = self.draft_book.as_ref()?.line(*id)?;
        (self.placement_group.count() == 0 && self.editable_selection_line(line)).then_some(*id)
    }

    fn editable_selection_line(&self, line: &crate::build::local_draft::SavedLine) -> bool {
        self.draft_book.as_ref().is_some_and(|book| book.line_editable(line))
            && !line.members.iter().any(|id| self.entry_queued_for_publish(*id))
    }

    pub(in crate::build) fn selected_local_lines(&self) -> impl Iterator<Item = Uuid> + '_ {
        self.arrange_select.order.iter().filter_map(|target| match target {
            LocalSelection::Line(id) => Some(*id),
            _ => None,
        })
    }

    pub(in crate::build) fn hovered_local_line(&self) -> Option<Uuid> {
        let Some(Target::Draft(id)) = self.arrange_select.hover else {
            return None;
        };
        let line = self.draft_book.as_ref()?.line_for_member(id)?;
        self.editable_selection_line(line).then_some(line.id)
    }

    pub(in crate::build) fn set_line_tool_selection(&mut self, id: Option<Uuid>) {
        self.clear_arrange_selection();
        self.leave_arrange_select();
        if let Some(id) = id {
            let target = LocalSelection::Line(id);
            self.arrange_select.local.insert(target);
            self.arrange_select.order.push(target);
        }
    }

    pub(crate) fn start_arrange_selection(&mut self) {
        self.arrange_select = Selection {
            enabled: true,
            ..Default::default()
        };
    }

    pub(crate) fn enter_arrange_select(&mut self, world: &World) {
        self.cancel_world_gizmo();
        self.cancel_draft_gizmo();
        self.stop_arrange_batch(world);
        self.arrange_sample_cancel();
        self.arrange_ready(world);
        self.clear_draft_aims();
        self.start_arrange_selection();
        self.placement_aim.contact = None;
    }

    pub(crate) fn leave_arrange_select(&mut self) {
        self.cancel_world_gizmo();
        self.cancel_draft_gizmo();
        self.drop_selection_press();
        self.arrange_select = Default::default();
    }

    pub(in crate::build) fn local_select_pressed(&self) -> bool {
        self.arrange_select.press.is_some()
    }
    pub(in crate::build) fn cancel_local_select_press(&mut self) {
        self.drop_selection_press();
    }

    pub(in crate::build) fn selection_support(
        &mut self,
        world: &World,
        s: &BuildSettings,
        scene: &Scene,
        cursor: Pixel,
    ) -> Option<glam::Vec3> {
        let ray = self.cam.ray(cursor.0, cursor.1);
        let mode = self.placement_group_input.surface.unwrap_or(super::SurfaceMode::Scene);
        let excluded = self.staged_root_indices(world);
        let far = s.select_limit().map_or(512., |d| d + ray.0.distance(world.agent.position));
        let p = &mut self.object_placer;
        p.parcel
            .pick(world, scene, ray, far, mode, &mut p.candidates, Instant::now(), excluded)
            .map(|h| h.point)
    }

    pub(super) fn has_selection_press(&self) -> bool {
        self.arrange_select.press.is_some() || self.arrange_select.group_press
    }

    pub(super) fn drop_selection_press(&mut self) {
        if self.arrange_select.press.take().is_some() {
            self.rect = None;
            self.rect_walked = false;
        }
        self.arrange_select.marquee.clear();
        self.arrange_select.group_press = false;
        self.arrange_select.hover = None;
        self.arrange_select.sampled = None;
    }

    pub(crate) fn arrange_local_highlighted(&self, id: Uuid) -> bool {
        self.open
            && self.tool == Tool::ObjectPlacer
            && (self.arrange_select.hover == Some(Target::Draft(id))
                || self.arrange_select.marquee.objects.contains(&id)
                || self.arrange_select.local.contains(&LocalSelection::Object(id))
                || self
                    .draft_book
                    .as_ref()
                    .and_then(|book| book.line_for_member(id))
                    .is_some_and(|line| self.arrange_select.local.contains(&LocalSelection::Line(line.id))))
    }

    pub(crate) fn arrange_world_contours(&self, world: &World, prims: &mut HashSet<usize>) {
        let hover = match self.arrange_select.hover {
            Some(Target::World(id)) => Some(id),
            _ => None,
        };
        for id in self
            .arrange_outline_roots()
            .iter()
            .copied()
            .chain(hover)
            .chain(self.arrange_select.marquee.world.iter().copied())
        {
            if let Some(root) = world.objects.index_of_uuid(&id) {
                prims.extend(family(world, root));
            }
        }
    }

    pub(in crate::build) fn row_within_selection_reach(&self, world: &World, member: Uuid, reach: Option<f32>) -> bool {
        let Some(limit) = reach else { return true };
        let Some(book) = &self.draft_book else { return false };
        let Some(row) = book.line_for_member(member) else { return true };
        if !self.editable_selection_line(row) {
            return true;
        }
        let Some(off) = world.main_region.and_then(|region| world.region_offset(region)) else {
            return false;
        };
        row.members.iter().all(|id| {
            book.entry(*id)
                .is_some_and(|e| (off + glam::Vec3::from_array(e.position)).distance_squared(world.agent.position) <= limit * limit)
        })
    }

    /// Returns the nearest drawn draft or eligible live root. Any nearer world
    /// surface (including terrain or an ineligible root) occludes a draft.
    fn selection_hit(&mut self, world: &World, s: &BuildSettings, scene: &Scene, cursor: Pixel) -> Option<(Target, glam::Vec3)> {
        if world.rlva_drops_picks() {
            return None;
        }
        let ray = self.cam.ray(cursor.0, cursor.1);
        let hit = self.arrange_scene_contact(world, s, scene, ray);
        let reach = world.rlva_select_limit().into_iter().chain(s.select_limit()).reduce(f32::min);
        let far = hit.map_or(512.0 + ray.0.distance(world.agent.position), |h| {
            (h.point - ray.0).dot(ray.1) + 0.001
        });
        if let Some((id, t)) = scene.pick_arrange_local(world, ray, far) {
            let point = ray.0 + t * ray.1;
            if reach.is_none_or(|max| point.distance(world.agent.position) <= max)
                && self.row_within_selection_reach(world, id, reach)
                && self
                    .draft_book
                    .as_ref()
                    .and_then(|b| b.entry(id))
                    .is_some_and(|e| e.status == DraftStatus::Local)
            {
                return Some((Target::Draft(id), point));
            }
        }
        let hit = hit?;
        if reach.is_some_and(|max| hit.point.distance(world.agent.position) > max) {
            return None;
        }
        let idx = hit.target?;
        let root = world.objects.linkset_root(idx);
        if !passes_select_filters(world, s, idx) || !placement_group::editable(world, root, self.placement_group.shared, false) {
            return None;
        }
        Some((Target::World(world.objects.get(root)?.full_id), hit.point))
    }

    fn is_line_member(&self, id: Uuid) -> bool {
        self.draft_book
            .as_ref()
            .is_some_and(|b| b.line_for_member(id).is_some_and(|line| self.editable_selection_line(line)))
    }

    pub(in crate::build) fn arrange_line_member_at(
        &mut self,
        world: &World,
        s: &BuildSettings,
        scene: &Scene,
        cursor: Pixel,
    ) -> Option<Uuid> {
        self.draft_book.as_ref()?.lines().next()?;
        let (Target::Draft(id), _) = self.selection_hit(world, s, scene, cursor)? else {
            return None;
        };
        self.is_line_member(id).then_some(id)
    }

    pub(crate) fn arrange_over_line_member(&mut self, world: &World, s: &BuildSettings, scene: &Scene, cursor: Pixel) -> bool {
        self.arrange_line_member_at(world, s, scene, cursor).is_some()
    }

    fn arrange_world_keys(&self, world: &World, s: &BuildSettings) -> Option<Vec<crate::world::objects::ObjKey>> {
        if !self.arrange_selecting()
            || self.placement_group.count() == 0
            || self.placement_group.active()
            || self.placement_group_input.carrying()
            || !self.selected_draft_ids().is_empty()
            || world.rlva_drops_picks()
        {
            return None;
        }
        let mode = self.draft_gizmo_mode();
        let reach = world.rlva_select_limit().into_iter().chain(s.select_limit()).reduce(f32::min);
        self.placement_group
            .roots()
            .iter()
            .map(|id| {
                let idx = world.objects.index_of_uuid(id)?;
                let o = world.objects.get(idx)?;
                let position = Scene::object_transform(world, idx, Instant::now(), 0)?.0;
                (placement_group::editable(world, idx, self.placement_group.shared, mode == crate::build::EditMode::Stretch)
                    && reach.is_none_or(|max| position.distance(world.agent.position) <= max))
                .then_some(o.key)
            })
            .collect()
    }

    fn world_gizmo_down(&mut self, world: &World, s: &BuildSettings, cursor: Pixel) -> bool {
        let Some(keys) = self.arrange_world_keys(world, s) else {
            return false;
        };
        if !self
            .manip
            .try_grab(world, s, &self.cam, &keys, false, self.draft_gizmo_mode(), cursor, Instant::now())
        {
            return false;
        }
        // The manipulator holds slab indices, including children of a scaled
        // linkset. Do not send a transform if a delayed update reused a slot.
        self.arrange_select.live_members = keys
            .iter()
            .filter_map(|key| world.objects.index_of(key))
            .flat_map(|i| family(world, i))
            .filter_map(|i| world.objects.get(i).map(|o| (i, o.full_id)))
            .collect();
        self.arrange_select.hover = None;
        true
    }

    pub(in crate::build) fn update_arrange_world_gizmo(
        &mut self,
        world: &mut World,
        s: &BuildSettings,
        scene: Option<&Scene>,
        cursor: Pixel,
        mods: Mods,
        blocked: bool,
    ) -> bool {
        let dragging = !self.arrange_select.live_members.is_empty();
        let stretch_chord = mods.shift && mods.ctrl && self.draft_gizmo_mode() == crate::build::EditMode::Stretch;
        if !dragging
            && (blocked
                || ((mods.shift || mods.ctrl) && !stretch_chord)
                || self.has_selection_press()
                || self.object_placer.world_menu_paused)
        {
            return false;
        }
        let keys = self.arrange_world_keys(world, s);
        if dragging
            && (keys.is_none()
                || !self
                    .arrange_select
                    .live_members
                    .iter()
                    .all(|(i, id)| world.objects.get(*i).is_some_and(|o| o.full_id == *id)))
        {
            self.cancel_world_gizmo();
            return true;
        }
        if dragging && (blocked || mods.alt || self.object_placer.world_menu_paused || self.arrange_select.finish_world_drag) {
            self.release_arrange_world_gizmo(world, s, scene);
            return true;
        }
        let Some(keys) = keys else { return false };
        let mut commands = Vec::new();
        // A modifier pressed after grabbing an axis must not turn this
        // selection gesture into the Edit tool's Shift-drag duplication.
        self.manip.update(
            world,
            s,
            &self.cam,
            &keys,
            false,
            self.draft_gizmo_mode(),
            cursor,
            blocked,
            Mods::default(),
            Instant::now(),
            &mut commands,
            scene,
        );
        self.send_arrange_manip_updates(world, s, scene, commands);
        let owns = dragging || self.manip.hover.is_some();
        if owns {
            self.arrange_select.hover = None;
        }
        owns
    }

    fn send_arrange_manip_updates(
        &mut self,
        world: &mut World,
        s: &BuildSettings,
        scene: Option<&Scene>,
        commands: Vec<aurora_net::build::BuildCmd>,
    ) {
        for command in commands {
            self.send(command);
        }
        for idx in self.manip.take_te_dirty() {
            self.send_te(world, idx);
            self.send_stretch_materials(world, scene, idx, s.scale_stretch_textures);
        }
    }

    pub(in crate::build) fn release_arrange_world_gizmo(&mut self, world: &mut World, s: &BuildSettings, scene: Option<&Scene>) -> bool {
        if self.arrange_select.live_members.is_empty() {
            return false;
        }
        let mut commands = Vec::new();
        if self.arrange_world_keys(world, s).is_some()
            && self
                .arrange_select
                .live_members
                .iter()
                .all(|(i, id)| world.objects.get(*i).is_some_and(|o| o.full_id == *id))
        {
            self.manip.release(world, s, false, &mut commands);
        }
        self.cancel_world_gizmo();
        self.send_arrange_manip_updates(world, s, scene, commands);
        true
    }

    pub(in crate::build) fn arrange_world_dragging(&self) -> bool {
        !self.arrange_select.live_members.is_empty()
    }

    pub(super) fn interrupt_world_gizmo(&mut self) {
        self.arrange_select.finish_world_drag = self.arrange_world_dragging();
    }

    fn cancel_world_gizmo(&mut self) {
        if self.arrange_world_dragging() {
            self.manip.cancel();
        }
        self.arrange_select.live_members.clear();
        self.arrange_select.finish_world_drag = false;
    }

    pub(in crate::build) fn draw_arrange_world_gizmo(&self, p: &mut crate::build::draw::Painter3d, world: &World, s: &BuildSettings) {
        if let Some(keys) = self.arrange_world_keys(world, s) {
            self.manip.draw(p, world, s, &keys, false, self.draft_gizmo_mode(), Instant::now());
            self.manip.draw_world_guides(p, world, s, &keys, false, self.draft_gizmo_mode());
        }
    }

    fn selection_resize_checks(&mut self, world: &World, s: &BuildSettings, scene: &Scene, retry: bool) {
        let mut items: Vec<_> = self
            .selected_draft_ids()
            .into_iter()
            .filter_map(|id| self.draft_book.as_ref()?.entry(id).map(|entry| entry.item))
            .collect();
        items.sort_unstable();
        items.dedup();
        for item in items {
            if retry {
                self.check_draft_resize(world, s, scene, item, Instant::now());
            } else {
                self.auto_check_draft_resize(world, s, scene, item, Instant::now());
            }
        }
    }

    pub(super) fn arrange_selection_down(&mut self, world: &World, s: &BuildSettings, scene: &Scene, cursor: Pixel, mods: Mods) -> bool {
        let neutral = self.arrange_selecting();
        let extending = !self.arrange_select.local.is_empty() && (mods.ctrl || mods.shift);
        if !neutral && !mods.shift && !extending {
            return false;
        }
        if neutral && self.local_carry_active() {
            self.press_local_carry();
            return true;
        }
        self.show_selection_stretch(world, mods);
        if neutral && mods.ctrl && mods.shift && !mods.alt {
            self.selection_resize_checks(world, s, scene, true);
            // No Ctrl+Shift click or box may silently remove a selection.
            if self.draft_gizmo_mode() == crate::build::EditMode::Stretch && !self.world_gizmo_down(world, s, cursor) {
                self.draft_gizmo_down(world, s, scene, cursor);
            }
            return true;
        }
        if neutral && !mods.shift && !mods.ctrl {
            if self.world_gizmo_down(world, s, cursor) || self.draft_gizmo_down(world, s, scene, cursor) {
                return true;
            }
            if self.placement_group.active() || self.placement_group_input.carrying() {
                // A selection can already have a panel preview just from
                // switching to Scene Surface. Its body is still draggable.
                let hit = if self.placement_group_input.panel_editing() {
                    self.selection_hit(world, s, scene, cursor).and_then(|(target, at)| {
                        let Target::World(root) = target else { return None };
                        let idx = world.objects.index_of_uuid(&root)?;
                        self.placement_group.contains(world, idx).then_some((idx, at))
                    })
                } else {
                    None
                };
                self.placement_group_press(world, s, hit.map(|(i, _)| i), hit.map(|(_, p)| p), cursor, mods);
                self.arrange_select.group_press = true;
                return true;
            }
        }
        let hit = self.selection_hit(world, s, scene, cursor);
        if !neutral && !extending && !hit.is_some_and(|(hit, _)| matches!(hit, Target::Draft(id) if self.is_line_member(id))) {
            return false;
        }
        if !mods.shift
            && !mods.ctrl
            && self.arrange_select.local.is_empty()
            && let Some((Target::World(id), pt)) = hit
            && let Some(idx) = world.objects.index_of_uuid(&id)
            && self.placement_group.contains(world, idx)
        {
            self.placement_group_press(world, s, Some(idx), Some(pt), cursor, mods);
            self.arrange_select.group_press = true;
            return true;
        }
        let hit = hit.map(|h| h.0);
        self.arrange_select.press = Some(Press { start: cursor, hit, mods });
        self.arrange_select.hover = hit;
        true
    }

    pub(super) fn arrange_selection_hover(
        &mut self,
        world: &World,
        s: &BuildSettings,
        scene: Option<&Scene>,
        cursor: Pixel,
        mods: Mods,
        blocked: bool,
    ) -> bool {
        let neutral = self.arrange_selecting();
        if !neutral && self.arrange_select.press.is_none() {
            self.arrange_select.hover = None;
            return false;
        }
        if neutral && let Some(scene) = scene {
            self.poll_formation_request(world, s, scene, cursor, blocked);
            if blocked && self.local_move_pending() {
                return true;
            }
            if self.local_carry_active() {
                self.update_local_carry(world, s, scene, cursor, mods, blocked);
                return true;
            }
        }
        self.show_selection_stretch(world, mods);
        if neutral
            && mods.ctrl
            && mods.shift
            && !mods.alt
            && !blocked
            && let Some(scene) = scene
        {
            self.selection_resize_checks(world, s, scene, false);
        }
        if neutral
            && self.arrange_select.press.is_none()
            && (!mods.shift && !mods.ctrl || mods.shift && mods.ctrl || self.local_handle_dragging())
            && self.draft_gizmo_hover(world, s, scene, cursor, blocked)
        {
            self.arrange_select.hover = None;
            return true;
        }
        if self.arrange_select.group_press || self.placement_group.active() || self.placement_group_input.carrying() {
            self.placement_group_hover(world, s, scene, cursor, blocked);
            return true;
        }
        if blocked {
            self.drop_selection_press();
        } else if let Some(press) = self.arrange_select.press {
            self.rect_walked |= rect_dragged(press.start, cursor, self.cam.ppp);
            if self.rect_walked {
                if let Some(scene) = scene
                    && self.begin_selected_body_drag(world, s, scene, press, cursor, mods)
                {
                    return true;
                }
                self.rect = Some((press.start, cursor, press.mods.shift || press.mods.ctrl));
                if let Some(scene) = scene {
                    self.preview_selection_box(world, s, scene, press, cursor);
                }
                self.arrange_select.hover = None;
            }
        } else if !self
            .arrange_select
            .sampled
            .is_some_and(|(p, pv, at)| cursor == p && self.cam.view_proj == pv && at.elapsed() < Duration::from_millis(80))
        {
            self.arrange_select.hover = scene.and_then(|scene| self.selection_hit(world, s, scene, cursor)).map(|h| h.0);
            self.arrange_select.sampled = Some((cursor, self.cam.view_proj, Instant::now()));
        }
        true
    }

    fn begin_selected_body_drag(
        &mut self,
        world: &World,
        s: &BuildSettings,
        scene: &Scene,
        press: Press,
        cursor: Pixel,
        mods: Mods,
    ) -> bool {
        if !self.arrange_selecting() || press.mods.shift || press.mods.ctrl || self.placement_group.count() != 0 {
            return false;
        }
        let Some(Target::Draft(id)) = press.hit else { return false };
        if !self.selected_draft_ids().contains(&id) || !self.begin_local_carry(world, s, scene, press.start, false) {
            return false;
        }
        self.rect = None;
        self.arrange_select.hover = None;
        self.update_local_carry(world, s, scene, cursor, mods, false);
        true
    }

    fn apply_arrange_hits(&mut self, world: &World, hits: impl IntoIterator<Item = Target>, mods: Mods) {
        if !mods.shift && !mods.ctrl {
            self.clear_arrange_selection();
            self.arrange_select.local.clear();
            self.arrange_select.order.clear();
        } else if let Some(book) = &self.draft_book {
            // Undo, Clear or a completed publication may have retired a selected
            // target before the next additive click.
            self.arrange_select.local.retain(|target| match target {
                LocalSelection::Object(id) => book.entry(*id).is_some_and(|entry| entry.status == DraftStatus::Local),
                LocalSelection::Line(id) => book.line(*id).is_some_and(|line| book.line_editable(line)),
            });
            self.arrange_select
                .order
                .retain(|target| self.arrange_select.local.contains(target));
        }
        for hit in hits {
            match hit {
                Target::Draft(id) => {
                    let Some(book) = self.draft_book.as_ref() else { continue };
                    let target = if self.arrange_selecting() {
                        book.line_for_member(id)
                            .filter(|line| self.editable_selection_line(line))
                            .map_or(LocalSelection::Object(id), |line| LocalSelection::Line(line.id))
                    } else {
                        LocalSelection::Object(id)
                    };
                    if mods.ctrl {
                        self.arrange_select.local.remove(&target);
                    } else if book.entry(id).is_some_and(|e| e.status == DraftStatus::Local) && self.arrange_select.local.insert(target) {
                        self.arrange_select.order.push(target);
                    }
                }
                Target::World(id) => {
                    if let Some(idx) = world.objects.index_of_uuid(&id)
                        && self.placement_group.contains(world, idx) == mods.ctrl
                    {
                        self.placement_group.select(world, Some(idx), true);
                    }
                }
            }
        }
        if mods.ctrl {
            self.arrange_select.order.retain(|id| self.arrange_select.local.contains(id));
        }
        self.placement_group.enabled = self.placement_group.count() > 0;
    }

    pub(super) fn arrange_selection_up(
        &mut self,
        world: &World,
        s: &BuildSettings,
        scene: Option<&Scene>,
        cursor: Pixel,
        mods: Mods,
    ) -> bool {
        let neutral = self.arrange_selecting();
        let blocked =
            mods.alt || self.object_placer.world_menu_paused || self.object_placer.sources.picker.is_some() || world.rlva_drops_picks();
        if neutral && self.local_carry_active() {
            if blocked {
                self.suspend_draft_transform();
            } else if self.local_drop_requested() {
                if let Some(scene) = scene {
                    self.update_local_carry(world, s, scene, cursor, mods, false);
                }
                self.finish_local_carry(world, s, scene, scene.is_none());
            }
            self.drop_selection_press();
            return true;
        }
        if neutral && !self.has_selection_press() {
            self.draft_gizmo_hover(world, s, scene, cursor, blocked);
            if self.draft_gizmo_up(world, scene, blocked) {
                return true;
            }
        }
        if std::mem::take(&mut self.arrange_select.group_press) {
            if blocked {
                self.placement_group_blocked_release();
            } else {
                self.placement_group_release(world, s, scene, cursor, mods);
            }
            return true;
        }
        let Some(press) = self.arrange_select.press.take() else {
            return neutral;
        };
        let dragged = std::mem::take(&mut self.rect_walked) || rect_dragged(press.start, cursor, self.cam.ppp);
        self.rect = None;
        self.arrange_select.marquee.clear();
        self.arrange_select.sampled = None;
        let Some(scene) = scene.filter(|_| !blocked) else { return true };
        if dragged {
            // A full body drag may arrive between two render ticks.
            if self.begin_selected_body_drag(world, s, scene, press, cursor, mods) {
                self.finish_local_carry(world, s, Some(scene), false);
                return true;
            }
            let hits = self.selection_box_hits(world, s, scene, press, cursor);
            self.apply_arrange_hits(world, hits, press.mods);
        } else {
            let hit = self.selection_hit(world, s, scene, cursor).map(|h| h.0);
            if hit != press.hit {
                return true;
            }
            self.apply_arrange_hits(world, hit, press.mods);
            if neutral && hit.is_none() && !press.mods.ctrl && !press.mods.shift {
                self.cancel_arrange_line();
                return true;
            }
            if !neutral
                && press.mods.shift
                && !press.mods.ctrl
                && let Some(Target::Draft(id)) = hit
                && self.is_line_member(id)
                && self.edit_arrange_line_member(world, id)
            {
                self.arrange_select.enabled = false;
                self.arrange_select.hover = None;
            }
        }
        if neutral {
            let target = self.single_selected_local_line();
            if target != self.active_line_id() {
                if let Some(id) = target {
                    self.edit_selected_local_line(world, id);
                } else {
                    self.cancel_arrange_line();
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build::{
        EditMode,
        geom::Cam,
        manip::{self, Part},
    };
    use crate::ui::context::flags::{OBJECT_MOVE, OBJECT_YOU_OWNER};
    use glam::Vec3;

    #[test]
    fn arrange_selection_live_axis_uses_native_move_and_modifiers_never_duplicate() {
        let (mut world, scene, idx, _) = crate::scene::picking::tests::scene_with_two_objects();
        let mut tool = BuildTool::default();
        tool.open_build(Tool::ObjectPlacer);
        tool.enter_arrange_select(&world);
        let start = world.objects.get(idx).unwrap().position;
        let eye = start - 8.0 * Vec3::X;
        world.agent.position = eye;
        world.objects.get_mut(idx).unwrap().update_flags = OBJECT_YOU_OWNER | OBJECT_MOVE;
        let key = world.objects.get(idx).unwrap().key;
        let proj = glam::camera::rh::proj::directx::perspective_infinite_reverse(1., 1., 0.1);
        let view = glam::camera::rh::view::look_at_mat4(eye, start, Vec3::Z);
        tool.cam = Cam::new(eye, start, proj * view, 1., 800., 800., 1.);
        let s = BuildSettings {
            snap: false,
            ..Default::default()
        };
        assert!(tool.placement_group.select(&world, Some(idx), false));
        tool.placement_group.enabled = true;
        let f = manip::frame(&world, &s, &[key], false, Instant::now(), None).unwrap();
        let (cx, cy) = tool.cam.project_px(f.pivot).unwrap();
        let axis = (-140..140)
            .map(|d| (cx + d as f32, cy))
            .find(|p| tool.manip.pick(&tool.cam, &f, EditMode::Move, *p) == Some(Part::Arrow(1)))
            .expect("ordinary Y arrow");
        let shift = Mods {
            shift: true,
            ..Default::default()
        };
        tool.arrange_down(&world, &s, &scene, axis, shift);
        assert!(!tool.arrange_world_dragging(), "modified presses select even over handles");
        tool.arrange_drop_press();
        tool.arrange_down(&world, &s, &scene, axis, Mods::default());
        assert!(tool.arrange_world_dragging());
        let end = (axis.0 + 30., axis.1);
        tool.mouse_up(&mut world, &s, Some(&scene), end, shift);
        assert!(!tool.arrange_world_dragging());
        assert!((world.objects.get(idx).unwrap().position - start).length() > 0.01);
        assert!(
            tool.out
                .iter()
                .any(|c| matches!(c, aurora_net::NetCommand::Build(aurora_net::build::BuildCmd::Transform { .. })))
        );
        assert!(
            !tool
                .out
                .iter()
                .any(|c| matches!(c, aurora_net::NetCommand::Build(aurora_net::build::BuildCmd::Duplicate { .. })))
        );
    }
}

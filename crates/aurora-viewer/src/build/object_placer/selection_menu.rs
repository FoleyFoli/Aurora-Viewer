//! A context menu holds stable draft and simulator IDs from the opening click.
use super::*;

#[cfg_attr(test, derive(Default))]
#[derive(Debug, Clone, PartialEq)]
pub struct ArrangeMenuSelection {
    local_mode: bool,
    agent: Uuid,
    region: Option<u64>,
    pub(crate) local: Vec<Uuid>,
    pub(crate) live: Vec<Uuid>,
    pub(crate) lines: Vec<Uuid>,
    pub(crate) source: Option<Uuid>,
}

pub(crate) enum ArrangeMenuPick {
    World,
    WorldSelection(ArrangeMenuSelection),
    Blocked,
    Selection(ArrangeMenuSelection),
}

impl BuildTool {
    pub(crate) fn arrange_enter_place_on_empty(&mut self, world: &World) {
        if self.local_mode
            && self.arrange_selecting()
            && self.object_placer.sources.current_item(world).is_some()
            && !world.rlva.has("showinv")
            && world.rlva_can_rez(None)
        {
            self.arrange_ready(world);
            self.leave_arrange_select();
        }
    }

    fn menu_snapshot(&self, world: &World, source: Option<Uuid>) -> ArrangeMenuSelection {
        ArrangeMenuSelection {
            local_mode: self.local_mode,
            agent: world.agent_id,
            region: world.main_region,
            local: self.selected_draft_ids(),
            live: self.placement_group.roots().to_vec(),
            lines: self.selected_local_lines().collect(),
            source,
        }
    }

    pub(crate) fn arrange_menu_target(&mut self, world: &World, s: &BuildSettings, scene: &Scene, cursor: Pixel) -> ArrangeMenuPick {
        use ArrangeMenuPick::{Blocked, Selection, World as Native};
        if !self.open
            || self.tool != Tool::ObjectPlacer
            || !self.local_mode
            || !self.draft_context_matches(world)
            || self.arrange_sample_busy()
            || self.brush_enabled()
            || self.arrange_batch_active()
            || world.rlva_drops_picks()
            || world.rlva.has("showinv")
        {
            return Native;
        }
        let ray = self.cam.ray(cursor.0, cursor.1);
        let hit = self.arrange_scene_contact(world, s, scene, ray);
        let far = hit.map_or(512. + ray.0.distance(world.agent.position), |h| {
            (h.point - ray.0).dot(ray.1) + 0.001
        });
        let reach = world.rlva_select_limit().into_iter().chain(s.select_limit()).reduce(f32::min);
        if let Some((id, t)) = scene.pick_arrange_entry(world, ray, far, true) {
            let Some(entry) = self.draft_book.as_ref().and_then(|book| book.entry(id)) else {
                return Blocked;
            };
            let original = entry.item;
            if entry.status != DraftStatus::Local
                || !self.row_within_selection_reach(world, id, reach)
                || reach.is_some_and(|d| (ray.0 + t * ray.1).distance(world.agent.position) > d)
                || (!self.arrange_selecting()
                    && self
                        .arrange_line
                        .as_ref()
                        .is_some_and(|line| line.drawing && !line.points.is_empty()))
            {
                return Blocked;
            }
            if !self.arrange_selecting() {
                self.start_arrange_selection();
            }
            if !self.selected_draft_ids().contains(&id) {
                self.apply_arrange_hits(world, [Target::Draft(id)], Mods::default());
            }
            let row = self.single_selected_local_line();
            if row != self.active_line_id() || row.is_none() {
                if let Some(row) = row {
                    self.edit_selected_local_line(world, row);
                } else {
                    self.cancel_arrange_line();
                }
            }
            return Selection(self.menu_snapshot(world, Some(original)));
        }
        Native
    }

    /// Native GPU picking owns the designated live prim; the CPU depth here is only
    /// used to decide if a draft in front of it took the click.
    pub(crate) fn arrange_world_menu_target(&mut self, world: &World, s: &BuildSettings, idx: usize, point: glam::Vec3) -> ArrangeMenuPick {
        use ArrangeMenuPick::{Selection, World as Native};
        if !self.open
            || self.tool != Tool::ObjectPlacer
            || !self.local_mode
            || !self.arrange_selecting()
            || !self.draft_context_matches(world)
            || self.arrange_sample_busy()
            || self.brush_enabled()
            || self.arrange_batch_active()
            || world.rlva_drops_picks()
            || world.rlva.has("showinv")
        {
            return Native;
        }
        let reach = world.rlva_select_limit().into_iter().chain(s.select_limit()).reduce(f32::min);
        let root = world.objects.linkset_root(idx);
        let Some(id) = world.objects.get(root).map(|o| o.full_id) else {
            return Native;
        };
        if self.placement_group.roots().contains(&id) {
            let scope = self.menu_snapshot(world, None);
            if !scope.local.is_empty() {
                return Selection(scope);
            }
            if scope.live.len() > 1 {
                return ArrangeMenuPick::WorldSelection(scope);
            }
        } else if passes_select_filters(world, s, idx)
            && placement_group::editable(world, root, self.placement_group.shared, false)
            && reach.is_none_or(|d| point.distance(world.agent.position) <= d)
        {
            self.apply_arrange_hits(world, [Target::World(id)], Mods::default());
            self.cancel_arrange_line();
        }
        Native
    }

    pub(crate) fn arrange_menu_current(&self, world: &World, scope: &ArrangeMenuSelection) -> bool {
        self.open
            && self.local_mode
            && self.tool == Tool::ObjectPlacer
            && self.arrange_selecting()
            && self.draft_context_matches(world)
            && !world.rlva_drops_picks()
            && !world.rlva.has("showinv")
            && self.menu_snapshot(world, scope.source) == *scope
    }

    fn arrange_delete_ready(&self, world: &World) -> bool {
        self.open
            && self.tool == Tool::ObjectPlacer
            && !world.teleporting
            && !world.rlva_drops_picks()
            && !world.rlva.has("showinv")
            && !self.arrange_selection_busy()
            && !self.arrange_sample_busy()
            && !self.arrange_brush.drawing
            && !self.arrange_brush.erasing
            && self.brush_adjusting_at().is_none()
            && self.object_placer.draft_input.press.is_none()
            && !self.object_placer.adjusting()
            && !self.arrange_batch_active()
            && !self.replacement_active()
            && (!self.local_mode || self.draft_context_matches(world))
    }

    /// A protected handle owns Delete even when the minimum geometry disallows removal.
    pub(in crate::build) fn delete_arrange_selection(&mut self, world: &World, s: &BuildSettings) {
        if !self.arrange_delete_ready(world) {
            return;
        }
        let scope = self.menu_snapshot(world, None);
        if !scope.local.is_empty() && !scope.live.is_empty() {
            self.status = aurora_i18n::tr!("arrange-menu-split").to_owned();
            return;
        }
        if let Some(line) = &self.arrange_line {
            if line.drawing && !line.points.is_empty() {
                return;
            }
            if let Some(id) = self.active_line_id()
                && (self.single_selected_local_line() == Some(id) || (!self.arrange_selecting() && scope.local.is_empty()))
            {
                if !scope.live.is_empty()
                    || line.frozen
                    || self.active_line_publishing()
                    || !self.draft_book.as_ref().is_some_and(|book| {
                        !book.write_failed()
                            && book.line(id).is_some_and(|row| {
                                book.line_editable(row) && !row.members.iter().any(|m| self.entry_queued_for_publish(*m))
                            })
                    })
                {
                    return;
                }
                if line.selected.is_some() {
                    self.delete_line_point();
                    return;
                }
                if !self.arrange_selecting() {
                    if self.local_mode {
                        self.delete_saved_line(world);
                    }
                    return;
                }
            }
        }

        if self.local_mode && self.local_scope_removable(&scope) {
            self.remove_local_scope(world, &scope);
        } else if self.arrange_live_delete_roots(world, s, &scope).is_some() {
            self.ui.requests.push(crate::build::ui::Request::ArrangeDelete(scope));
        }
    }

    /// Revalidate every captured root, including reach, when showing and confirming Delete.
    pub(crate) fn arrange_live_delete_roots(&self, world: &World, s: &BuildSettings, scope: &ArrangeMenuSelection) -> Option<Vec<usize>> {
        if !self.arrange_delete_ready(world)
            || self.brush_enabled()
            || scope.live.is_empty()
            || !scope.local.is_empty()
            || !scope.lines.is_empty()
            || self.menu_snapshot(world, scope.source) != *scope
        {
            return None;
        }
        if self.local_mode {
            if !self.arrange_selecting() {
                return None;
            }
        } else if !self.placement_group.enabled || self.arrange_line.is_some() {
            return None;
        }
        let reach = world.rlva_select_limit().into_iter().chain(s.select_limit()).reduce(f32::min);
        scope
            .live
            .iter()
            .map(|id| {
                let root = world.objects.index_of_uuid(id)?;
                let object = world.objects.get(root)?;
                let pos = Scene::object_transform(world, root, Instant::now(), 0)?.0;
                (object.parent_id == 0
                    && !object.is_editable_preview()
                    && world.rlva_can_delete_or_return_object(root)
                    && passes_select_filters(world, s, root)
                    && placement_group::editable(world, root, self.placement_group.shared, false)
                    && reach.is_none_or(|limit| pos.distance(world.agent.position) <= limit))
                .then_some(root)
            })
            .collect()
    }

    pub(crate) fn delete_arrange_live(&mut self, world: &mut World, s: &BuildSettings, scope: &ArrangeMenuSelection) {
        let Some(roots) = self.arrange_live_delete_roots(world, s, scope) else {
            return;
        };
        self.select_many(world, s, &roots);
        let actual: HashSet<_> = self.roots(world).into_iter().collect();
        if actual.len() == roots.len() && roots.iter().all(|root| actual.contains(root)) {
            self.delete(world);
        }
    }

    fn local_scope_removable(&self, scope: &ArrangeMenuSelection) -> bool {
        !scope.local.is_empty()
            && scope.live.is_empty()
            && scope.local.iter().all(|id| !self.entry_queued_for_publish(*id))
            && self
                .draft_book
                .as_ref()
                .is_some_and(|book| !book.write_failed() && book.can_remove_selection(&scope.local))
    }

    pub(crate) fn arrange_menu_can_remove(&self, world: &World, scope: &ArrangeMenuSelection) -> bool {
        self.arrange_menu_current(world, scope) && self.local_scope_removable(scope)
    }

    pub(crate) fn arrange_menu_remove(&mut self, world: &World, scope: &ArrangeMenuSelection) {
        if self.arrange_menu_can_remove(world, scope) {
            self.remove_local_scope(world, scope);
        }
    }

    fn remove_local_scope(&mut self, world: &World, scope: &ArrangeMenuSelection) {
        match self.draft_book.as_mut().unwrap().remove_selection(scope.local.clone()) {
            Ok(()) if self.arrange_selecting() => self.enter_arrange_select(world),
            Ok(()) => {
                self.leave_arrange_select();
                if self
                    .active_line_id()
                    .is_some_and(|id| self.draft_book.as_ref().is_some_and(|book| book.line(id).is_none()))
                {
                    self.begin_new_line(world);
                }
            }
            Err(error) => self.draft_session.notice = aurora_i18n::tr!("arrange-draft-input-save-error", error = error.to_string()),
        }
    }

    pub(in crate::build) fn arrange_sample_pointer(&mut self, world: &World, s: &BuildSettings, scene: &Scene, cursor: Pixel, click: bool) {
        self.arrange_select.hover = None;
        if !self.arrange_sample_armed() || world.rlva_drops_picks() || world.rlva.has("showinv") {
            return;
        }
        let ray = self.cam.ray(cursor.0, cursor.1);
        let hit = self.arrange_scene_contact(world, s, scene, ray);
        let reach = world.rlva_select_limit().into_iter().chain(s.select_limit()).reduce(f32::min);
        let far = hit.map_or(512. + ray.0.distance(world.agent.position), |h| {
            (h.point - ray.0).dot(ray.1) + 0.001
        });
        if self.local_mode
            && self.draft_context_matches(world)
            && let Some((id, t)) = scene.pick_arrange_entry(world, ray, far, true)
        {
            if reach.is_none_or(|r| (ray.0 + ray.1 * t).distance(world.agent.position) <= r)
                && let Some(entry) = self.draft_book.as_ref().and_then(|book| book.entry(id))
            {
                let item = entry.item;
                self.arrange_select.hover = Some(Target::Draft(id));
                if click {
                    self.arrange_sample_local(world, item);
                }
            }
            return;
        }
        if let Some(h) = hit
            && reach.is_none_or(|r| h.point.distance(world.agent.position) <= r)
            && let Some(idx) = h.target
            && let Some(root) = world.objects.get(world.objects.linkset_root(idx))
        {
            if !root.is_avatar() {
                self.arrange_select.hover = Some(Target::World(root.full_id));
            }
            if click {
                self.arrange_sample_click(world, Some(idx));
            }
        }
    }

    pub(in crate::build) fn clear_sample_hover(&mut self) {
        self.arrange_select.hover = None;
        self.arrange_select.sampled = None;
    }
}

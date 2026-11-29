//! Arrange's neutral contact cursor. Only an intentional surface click may
//! enter a placement run. Nothing in the Ready hover path can rez inventory.
use super::{BuildSettings, BuildTool, Painter3d, Scene, SurfaceMode, Tool, World};
use crate::build::{Mods, placement_group, placer_surface::SurfaceHit};
use glam::Vec3;
use std::time::Instant;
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
        pose
    }

    pub(crate) fn arrange_placing(&self) -> bool {
        self.object_placer.direct.placing
    }

    pub(crate) fn arrange_has_press(&self) -> bool {
        self.object_placer.direct.press.is_some() || self.object_placer.direct.box_start.is_some()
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

    fn arrange_pick(&mut self, world: &World, settings: &BuildSettings, scene: &Scene, cursor: Pixel) -> Option<SurfaceHit> {
        if world.rlva_drops_picks() {
            return None;
        }
        let ray = self.placement_aim_ray(cursor);
        let far = settings.select_limit().map_or(512., |d| d + ray.0.distance(world.agent.position));
        let excluded = self.staged_placer_root();
        let p = &mut self.object_placer;
        let hit = p.parcel.pick(
            world,
            scene,
            ray,
            far,
            SurfaceMode::Scene,
            &mut p.candidates,
            Instant::now(),
            excluded,
        )?;
        let reach = world
            .rlva_select_limit()
            .into_iter()
            .chain(settings.select_limit())
            .reduce(f32::min);
        reach.is_none_or(|d| hit.point.distance(world.agent.position) <= d).then_some(hit)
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

    fn arrange_selects(&mut self, world: &World, settings: &BuildSettings, scene: &Scene, hit: SurfaceHit, mods: Mods) -> bool {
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

    fn arrange_box_select(&mut self, world: &World, s: &BuildSettings, scene: Option<&Scene>, a: Pixel, b: Pixel, mods: Mods) {
        if world.rlva_drops_picks() {
            return;
        }
        let rect = egui::Rect::from_two_pos(egui::pos2(a.0, a.1), egui::pos2(b.0, b.1));
        let now = Instant::now();
        let mut seen = std::collections::HashSet::new();
        let limit = world.rlva_select_limit().into_iter().chain(s.select_limit()).reduce(f32::min);
        let roots: Vec<_> = world
            .objects
            .iter()
            .filter_map(|(i, _)| self.rectangle_unit(world, s, scene, i, rect, now, limit, false))
            .filter(|key| seen.insert(*key))
            .filter_map(|key| world.objects.index_of(&key))
            .filter(|idx| placement_group::editable(world, *idx, self.placement_group.shared, false))
            .filter(|idx| {
                world
                    .objects
                    .get(*idx)
                    .is_some_and(|o| Some(o.full_id) != self.staged_placer_root())
            })
            .take(1024)
            .collect();
        if !mods.ctrl && !mods.shift {
            self.clear_arrange_selection();
        }
        for idx in roots {
            let selected = self.placement_group.contains(world, idx);
            if selected == (mods.ctrl && !mods.shift) {
                self.placement_group.select(world, Some(idx), true);
            }
        }
        self.placement_group.enabled = self.placement_group.count() > 0;
    }

    fn arrange_begin_stage(&mut self, world: &World, s: &BuildSettings, scene: &Scene, cursor: Pixel, hit: SurfaceHit) -> bool {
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
        self.arrange_sync_source(world);
        let Some(hit) = self.arrange_pick(world, s, scene, cursor) else {
            return false;
        };
        self.object_placer.world_menu_paused = false;
        self.arrange_begin_stage(world, s, scene, cursor, hit)
    }

    pub(crate) fn arrange_down(&mut self, world: &World, s: &BuildSettings, scene: &Scene, cursor: Pixel, mods: Mods) {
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
                let target = self.arrange_pick(world, s, scene, cursor).and_then(|hit| hit.target);
                self.arrange_sample_click(world, target);
            }
            return;
        }
        if self.brush_enabled() {
            if !self.arrange_sample_busy() {
                self.brush_point(world, s, scene, cursor, true);
            }
            return;
        }
        if self.arrange_line.is_some() {
            self.line_down(world, s, scene, cursor);
            return;
        }
        if self.arrange_placing() {
            self.placer_hover(world, s, Some(scene), cursor, mods, false);
            let shown = self.object_placer.direct.presented;
            if self.object_placer.retry_on_click.is_some() || shown.is_some_and(|id| self.staged_placer_root() == Some(id)) {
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
        self.arrange_sync_source(world);
        let blocked = inactive || mods.alt || self.object_placer.world_menu_paused || self.object_placer.sources.picker.is_some();
        if self.arrange_batch_active() {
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
            if blocked {
                self.line_blocked();
            } else if let Some(scene) = scene {
                self.line_hover(world, s, scene, cursor);
            }
            return;
        }
        if self.arrange_sample_busy() {
            self.object_placer.direct.marker = None;
            return;
        }
        if self.arrange_placing() {
            self.placer_hover(world, s, scene, cursor, mods, blocked);
            return;
        }
        self.object_placer.direct.marker = None;
        if !blocked {
            self.arrange_drag(world, s, cursor);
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
        if let Some(cmd) = self.object_placer.parcel.track(world, self.placement_aim.contact, Instant::now()) {
            self.send(cmd);
        }
    }

    pub(crate) fn arrange_up(&mut self, world: &World, s: &BuildSettings, scene: Option<&Scene>, cursor: Pixel, mods: Mods) {
        self.arrange_sync_source(world);
        if self.arrange_batch_active() {
            return;
        }
        if self.brush_enabled() {
            self.brush_blocked();
            return;
        }
        if self.arrange_line.is_some() {
            if mods.alt || self.object_placer.world_menu_paused {
                self.line_blocked();
            } else if let Some(scene) = scene {
                self.line_up(world, s, scene, cursor);
            }
            return;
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

    pub(crate) fn arrange_drop_press(&mut self) {
        if self.brush_enabled() {
            self.brush_blocked();
        }
        self.object_placer.direct.press = None;
        if self.object_placer.direct.box_start.take().is_some() {
            self.rect = None;
            self.rect_walked = false;
        }
    }

    pub(crate) fn arrange_marker(&self, p: &Painter3d) {
        if self.arrange_batch_active() {
            return;
        }
        if self.brush_enabled() {
            self.brush_draw(p);
            return;
        }
        if self.arrange_line.is_some() {
            self.line_draw(p);
            return;
        }
        let Some(hit) = self.object_placer.direct.marker else { return };
        let normal = hit.normal.normalize_or(Vec3::Z);
        let u = normal.any_orthonormal_vector();
        let v = normal.cross(u);
        let at = hit.point + normal * 0.012;
        let radius = p.cam.meters_for_points(at, 6.).max(0.012);
        let color = p.pal.ink;
        for axis in [u, v] {
            p.line_cased(at - axis * radius, at + axis * radius, color, 1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

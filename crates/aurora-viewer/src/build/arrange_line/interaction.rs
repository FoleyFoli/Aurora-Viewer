//! Construction handles are local until a complete segment has been confirmed.
//! Saved control points stay distinct from the path samples and placement slots.
use super::super::{
    arrange_line_geometry::{forward_tangent, right_angle, snap_path},
    geom::Cam,
};
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LineSnapKind {
    Straight,
    BasicCurve,
    FinishChain,
    Tangent,
    Endpoint,
    Node,
    Path,
    RightAngle,
}

// Reuse the projection query on frames where only the UI repaints. Surface
// hits are still evaluated independently (a supporting object can move).
#[derive(PartialEq)]
pub(super) struct SnapQuery {
    cursor: Pixel,
    viewport: (f32, f32, f32),
    view_projection: glam::Mat4,
    paths_revision: Option<u64>,
    excluded: Option<Uuid>,
}

fn pixel_distance(cam: &Cam, point: Vec3, cursor: Pixel) -> Option<f32> {
    let (x, y) = cam.project_px(point)?;
    Some((x - cursor.0).hypot(y - cursor.1))
}

impl Draft {
    pub(crate) fn preview_points(&self) -> Vec<Vec3> {
        let mut points = self.points.clone();
        if let Some(tip) = self.tentative
            && points.last().is_none_or(|last| !last.abs_diff_eq(tip, 0.001))
        {
            points.push(tip);
        }
        points
    }

    pub(crate) fn can_save_geometry(&self) -> bool {
        self.tentative.is_none() && self.mode.valid_count(self.points.len())
    }

    pub(crate) fn can_delete_point(&self) -> bool {
        let Some(i) = self.selected.filter(|i| *i < self.points.len()) else {
            return false;
        };
        if self.frozen {
            return false;
        }
        match self.mode {
            LineMode::Legacy => self.saved.is_none() || self.points.len() > 2,
            LineMode::Continuous if !self.drawing => i >= 2 && i % 2 == 0 && self.points.len() >= 5,
            _ => self.drawing && self.saved.is_none() && i + 1 == self.points.len(),
        }
    }

    fn guide_dead_zone(&self, cam: &Cam, cursor: Pixel) -> Option<(Vec3, LineSnapKind)> {
        let n = self.points.len();
        if !self.drawing || n == 0 {
            return None;
        }
        let kind = match self.mode {
            _ if n == 1 => LineSnapKind::Endpoint,
            LineMode::Curve | LineMode::Complex if n == 2 => LineSnapKind::Straight,
            LineMode::Complex if n == 3 => LineSnapKind::BasicCurve,
            LineMode::Continuous if n % 2 == 0 => LineSnapKind::Straight,
            LineMode::Continuous if self.saved.as_ref().is_some_and(|line| line.anchors.len() == n) => LineSnapKind::FinishChain,
            _ => return None,
        };
        let last = self.points[n - 1];
        (pixel_distance(cam, last, cursor)? <= 8. * cam.ppp).then_some((last, kind))
    }

    fn nearby_handle(&self, cam: &Cam, cursor: Pixel) -> Option<usize> {
        self.points
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                let dist = pixel_distance(cam, *p, cursor)?;
                (dist <= 10. * cam.ppp).then_some((i, dist))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }

    /// Earlier controls define the direction of a turn. Yaw on the asset is
    /// independent, and incoming segments can point in any map direction.
    pub(super) fn angle_axes(&self, index: usize) -> Option<(Vec3, Vec3)> {
        if index < 2 || index > self.points.len() {
            return None;
        }
        let use_angle = match self.mode {
            LineMode::Curve => index == 2,
            LineMode::Complex => index == 2 || index == 3,
            LineMode::Continuous => index % 2 == 0,
            _ => false,
        };
        use_angle.then(|| (self.points[index - 2], self.points[index - 1]))
    }

    /// Object joints and the painted centerline are physical positions.
    /// Their exact position wins when an angle guide would move it off-path.
    fn path_target(&mut self, cam: &Cam, cursor: Pixel) -> Option<(Vec3, LineSnapKind)> {
        if !self.snap_lines {
            return None;
        }
        let excluded = self
            .saved
            .as_ref()
            .and_then(|line| (!(self.drawing && self.mode == LineMode::Continuous)).then_some(line.id));
        let query = SnapQuery {
            cursor,
            viewport: (cam.width, cam.height, cam.ppp),
            view_projection: cam.view_proj,
            paths_revision: self.paths_revision,
            excluded,
        };
        if let Some((last, value)) = &self.last_snap
            && last == &query
        {
            return *value;
        }
        let target = self.closest_path_target(cam, cursor, excluded);
        self.last_snap = Some((query, target));
        target
    }

    fn closest_path_target(&self, cam: &Cam, cursor: Pixel, excluded: Option<Uuid>) -> Option<(Vec3, LineSnapKind)> {
        let others = self.cached_paths.iter().filter(|(id, _, _)| excluded != Some(*id));
        let endpoint = others
            .clone()
            .flat_map(|(_, _, nodes)| nodes.first().into_iter().chain(nodes.last()))
            .filter_map(|p| Some((*p, pixel_distance(cam, *p, cursor)?)))
            .filter(|(_, dist)| *dist <= 10. * cam.ppp)
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((point, _)) = endpoint {
            return Some((point, LineSnapKind::Endpoint));
        }
        let node = others
            .clone()
            .flat_map(|(_, _, nodes)| nodes.iter().skip(1).take(nodes.len().saturating_sub(2)))
            .filter_map(|p| Some((*p, pixel_distance(cam, *p, cursor)?)))
            .filter(|(_, dist)| *dist <= 10. * cam.ppp)
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((point, _)) = node {
            return Some((point, LineSnapKind::Node));
        }
        others
            .filter_map(|(_, path, _)| snap_path(cam, path, cursor, 7. * cam.ppp))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(p, _)| (p, LineSnapKind::Path))
    }

    /// Commit the press-time candidate once. Returning true marks a complete
    /// segment (and makes it eligible for a single journal transaction).
    fn pin(&mut self, at: Vec3) -> bool {
        let n = self.points.len();
        self.tentative = None;
        self.snapped = None;
        self.dirty = true;
        if n >= MAX_POINTS || (self.mode == LineMode::Continuous && n + 1 == MAX_POINTS) {
            return false;
        }
        let repeated = self.points.last().is_some_and(|last| last.distance_squared(at) < 0.0004);
        if repeated {
            if self.mode == LineMode::Complex && (n == 2 || n == 3) {
                // The preview with two or three distinct controls was already a
                // straight or basic curve. Keep that exact guide and its editing handles.
                self.mode = if n == 2 { LineMode::Straight } else { LineMode::Curve };
                self.drawing = false;
                self.selected = Some(n - 1);
                return true;
            }
            if n >= 2 && (self.mode == LineMode::Curve || self.mode == LineMode::Continuous) && n % 2 == 0 {
                self.points[n - 1] = self.points[n - 2].lerp(self.points[n - 1], 0.5);
            } else {
                return false;
            }
        }
        self.points.push(at);
        self.selected = Some(n);
        if self.mode.valid_count(n + 1) {
            self.drawing = self.mode == LineMode::Continuous && n + 3 <= MAX_POINTS;
            return true;
        }
        false
    }
}

impl BuildTool {
    pub(crate) fn set_line_mode(&mut self, world: &World, mode: LineMode) {
        if !self.local_mode || mode == LineMode::Legacy || self.arrange_line.as_ref().is_none_or(|d| d.mode == mode) {
            return;
        }
        if self.object_placer.sources.current_item(world).is_none() {
            return;
        }
        self.begin_new_line(world);
        if let Some(d) = &mut self.arrange_line
            && d.saved.is_none()
            && d.points.is_empty()
        {
            d.mode = mode;
            self.preferred_line_shape = mode;
        }
    }

    pub(crate) fn finish_continuous_line(&mut self, world: &World) {
        let Some(d) = &mut self.arrange_line else { return };
        if d.mode != LineMode::Continuous || !d.drawing || d.frozen {
            return;
        }
        let Some(saved) = &d.saved else { return };
        // Each completed span is journaled. Drop only the unconfirmed guide;
        // keep spacing and transforms edited while the final guide was live.
        d.points.truncate(saved.anchors.len());
        d.drawing = false;
        d.selected = None;
        d.pressed = None;
        d.tentative = None;
        d.snapped = None;
        d.finish_after_save = true;
        let terrain = d.surface.unwrap_or(self.object_placer.mode) == SurfaceMode::Terrain;
        if d.spacing != saved.spacing
            || d.yaw_deg != saved.yaw_deg
            || d.lateral != saved.lateral
            || d.height != saved.height
            || d.follow_path != saved.follow_path
            || d.replace_slots
            || SourceControls::read(&self.object_placer) != d.source_controls
            || terrain != saved.terrain
        {
            self.line_setting_changed();
        } else {
            self.finish_new_line(world);
        }
    }

    /// The first Escape discards the current guide or saved-row focus. Completed
    /// spans and released edits already reside in the journal. Never publish here.
    pub(crate) fn escape_line(&mut self, world: &World) -> bool {
        if !self.local_mode
            || self.arrange_selecting()
            || self.arrange_line.as_ref().is_none_or(|d| d.points.is_empty() && d.saved.is_none())
        {
            return false;
        }
        self.begin_new_line(world);
        self.leave_arrange_select();
        true
    }

    fn line_target(&mut self, world: &World, s: &BuildSettings, scene: &Scene, cursor: Pixel, index: usize) -> Option<Vec3> {
        // Native orbit can warp the OS cursor. Keep the exact displayed
        // point, including a path snap, until fresh physical motion arrives.
        if self.placement_aim.waiting_for_motion_after_camera()
            && let Some(d) = &self.arrange_line
            && d.drawing
            && d.tentative.is_some()
        {
            return d.tentative.filter(|_| !world.rlva_drops_picks());
        }
        let hit = self.line_hit(world, s, scene, cursor);
        let d = self.arrange_line.as_mut()?;
        d.snapped = None;
        if world.rlva_drops_picks() {
            return None;
        }
        if let Some((guide, kind)) = d.guide_dead_zone(&self.cam, cursor) {
            d.snapped = Some(kind);
            return Some(guide);
        }
        let candidate = if let Some(target) = d.path_target(&self.cam, cursor) {
            Some(target)
        } else if d.snap_right_angle {
            hit.and_then(|p| {
                if d.drawing && d.mode == LineMode::Continuous && index >= 3 && index % 2 == 1 && index == d.points.len() {
                    return Some((
                        forward_tangent(d.points[index - 3], d.points[index - 2], d.points[index - 1], p, 5.)?,
                        LineSnapKind::Tangent,
                    ));
                }
                let (before, pivot) = d.angle_axes(index)?;
                Some((right_angle(before, pivot, p, 5.)?, LineSnapKind::RightAngle))
            })
        } else {
            None
        };
        if let Some((point, kind)) = candidate {
            let reach = world.rlva_select_limit().into_iter().chain(s.select_limit()).reduce(f32::min);
            if reach.is_none_or(|limit| point.distance(world.agent.position) <= limit)
                && world.rlva_can_place_at(point)
                && Self::region_at(world, point).is_some_and(|(handle, _)| Some(handle) == world.main_region)
            {
                d.snapped = Some(kind);
                return Some(point);
            }
        }
        hit
    }

    pub(in crate::build) fn line_down(&mut self, world: &World, s: &BuildSettings, scene: &Scene, cursor: Pixel) {
        self.line_refresh(world, scene);
        let Some(d) = &self.arrange_line else { return };
        if d.mode == LineMode::Legacy {
            return self.legacy_line_down(world, s, scene, cursor);
        }
        if self.active_line_publishing() {
            return;
        }
        let handle = (!d.drawing).then(|| d.nearby_handle(&self.cam, cursor)).flatten();
        if !d.drawing && handle.is_none() {
            if path_hit(&self.cam, &d.poly, cursor, 7. * self.cam.ppp).is_none()
                && let Some((id, _)) = d
                    .cached_paths
                    .iter()
                    .filter(|(id, _, _)| d.saved.as_ref().is_none_or(|l| *id != l.id))
                    .filter_map(|(id, poly, _)| Some((*id, path_hit(&self.cam, poly, cursor, 7. * self.cam.ppp)?.1)))
                    .min_by(|a, b| a.1.total_cmp(&b.1))
            {
                self.select_saved_line(world, id);
            }
            return;
        }
        if d.frozen {
            return;
        }
        let index = handle.unwrap_or(d.points.len());
        let hit = self.line_target(world, s, scene, cursor, index);
        let d = self.arrange_line.as_mut().unwrap();
        d.selected = handle;
        d.pressed = Some((cursor, handle, handle.map(|i| d.points[i]).or(hit)));
    }

    pub(in crate::build) fn line_hover(&mut self, world: &World, s: &BuildSettings, scene: &Scene, cursor: Pixel) {
        // The very first hover after New, Undo or a saved segment must snap to
        // exactly the same curves that its press will use.
        if self.arrange_line.as_ref().is_some_and(|d| {
            d.restore_drag
                || !d.existing
                    && self
                        .draft_book
                        .as_ref()
                        .is_some_and(|book| Some(book.revision()) != d.paths_revision)
        }) {
            self.line_refresh(world, scene);
        }
        let Some(d) = &self.arrange_line else { return };
        if d.mode == LineMode::Legacy {
            return self.legacy_line_hover(world, s, scene, cursor);
        }
        if d.region != world.main_region {
            self.cancel_arrange_line();
            return;
        }
        if !d.frozen {
            if let Some((start, Some(i), _)) = d.pressed {
                if super::super::rect_dragged(start, cursor, self.cam.ppp)
                    && let Some(p) = self.line_target(world, s, scene, cursor, i)
                    && let Some(d) = &mut self.arrange_line
                    && let Some(pt) = d.points.get_mut(i)
                    && !pt.abs_diff_eq(p, 0.001)
                {
                    *pt = p;
                    d.dirty = true;
                }
            } else if d.drawing && d.pressed.is_none() {
                let i = d.points.len();
                let at = self.line_target(world, s, scene, cursor, i);
                let d = self.arrange_line.as_mut().unwrap();
                let changed = match (d.tentative, at) {
                    (Some(a), Some(b)) => !a.abs_diff_eq(b, 0.001),
                    (None, None) => false,
                    _ => true,
                };
                if changed {
                    d.tentative = at;
                    d.dirty = true;
                }
            }
        }
        self.line_refresh(world, scene);
    }

    pub(in crate::build) fn line_up(&mut self, world: &World, s: &BuildSettings, scene: &Scene, cursor: Pixel) {
        if self.arrange_line.as_ref().is_some_and(|d| d.mode == LineMode::Legacy) {
            return self.legacy_line_up(world, s, scene, cursor);
        }
        self.line_hover(world, s, scene, cursor);
        let Some(d) = &mut self.arrange_line else { return };
        let Some((start, handle, at)) = d.pressed.take() else { return };
        let drag = super::super::rect_dragged(start, cursor, self.cam.ppp);
        if !drag && handle.is_none() && d.snapped == Some(LineSnapKind::FinishChain) {
            self.finish_continuous_line(world);
            return;
        }
        let complete = if handle.is_some() {
            drag
        } else {
            !drag && at.is_some_and(|point| d.pin(point))
        };
        if complete && handle.is_none() && !d.drawing {
            d.finish_after_save = true;
        }
        self.line_refresh(world, scene);
        if complete
            && !self.save_current_line(world)
            && let Some(d) = &mut self.arrange_line
            && !d.points.is_empty()
        {
            // Invalid placement (e.g. 128-copy ceiling) can still be fixed by
            // editing handles or spacing. Never continue onto an unsaved span.
            d.drawing = false;
        }
    }
}

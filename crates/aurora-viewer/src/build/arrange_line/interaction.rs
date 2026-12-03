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

/// Keep the entered handles until the next actual edit. Trying a simpler
/// construction and switching back can therefore restore a complex bend exactly.
#[derive(Clone, PartialEq)]
pub(super) struct ShapeChoice {
    mode: LineMode,
    points: Vec<Vec3>,
    tip: Option<Vec3>,
    leading_spans: u8,
    drawing: bool,
}

impl Draft {
    fn tail_len(&self) -> usize {
        self.points.len().saturating_sub(usize::from(self.leading_spans) * 2)
    }

    fn change_shape(&mut self, mode: LineMode) {
        let previous = self
            .prior_shape
            .get_or_insert_with(|| ShapeChoice {
                mode: self.mode,
                points: self.points.clone(),
                tip: self.tentative,
                leading_spans: self.leading_spans,
                drawing: self.drawing,
            })
            .clone();
        self.points = previous.points;
        self.leading_spans = previous.leading_spans;
        self.drawing = previous.drawing;
        self.tentative = previous.tip;
        self.mode = mode;
        self.selected = None;
        self.pressed = None;
        self.snapped = None;
        self.last_snap = None;
        self.valid = false;
        self.dirty = true;
        self.save_on_refresh = false;
        self.finish_after_save = false;
        if previous.mode == mode {
            self.prior_shape = None;
            return;
        }
        if previous.mode == LineMode::Continuous {
            // All finished spans stay in this same row. An opened, completed
            // chain instead exposes its last span for shape editing.
            let controls = self.points.len();
            self.leading_spans = if self.drawing {
                self.saved.as_ref().map_or(0, |line| line.anchors.len().saturating_sub(1) / 2)
            } else {
                controls.saturating_sub(3) / 2
            } as u8;
        }
        let at = usize::from(self.leading_spans) * 2;
        let tail = &self.points[at..];
        if self.drawing {
            // Only the next endpoint is provisional. Switching modes must
            // never invent a click or publish whatever the cursor hovered.
            let max_pins = match mode {
                LineMode::Straight => 1,
                LineMode::Curve | LineMode::Continuous => 2,
                _ => 3,
            };
            if tail.len() > max_pins {
                self.tentative = tail.last().copied();
                self.points.truncate(at + max_pins);
            }
        } else if let (Some(&start), Some(&end)) = (tail.first(), tail.last()) {
            let mid = start.midpoint(end);
            let converted = match (mode, tail) {
                (LineMode::Straight, _) => vec![start, end],
                (LineMode::Complex, [a, b, c]) => super::super::arrange_line_geometry::basic_controls(*a, *b, *c).to_vec(),
                (LineMode::Complex, [a, b]) => vec![*a, a.lerp(*b, 1. / 3.), a.lerp(*b, 2. / 3.), *b],
                (LineMode::Curve | LineMode::Continuous, [_, b, c, _]) => {
                    vec![start, (start + 1.5 * (*b - start)).midpoint(end + 1.5 * (*c - end)), end]
                }
                (LineMode::Curve | LineMode::Continuous, [_, _]) => vec![start, mid, end],
                _ => tail.to_vec(),
            };
            self.points.truncate(at);
            self.points.extend(converted);
        }
        if mode == LineMode::Continuous {
            // All prefix spans and the new tail use the same construction.
            self.leading_spans = 0;
        }
    }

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
        self.tentative.is_none() && self.mode.valid_count(self.tail_len())
    }

    pub(crate) fn can_back_out(&self) -> bool {
        self.drawing && !self.frozen && !self.points.is_empty() && (self.mode != LineMode::Legacy || self.saved.is_none())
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
        let n = self.tail_len();
        if !self.drawing || n == 0 {
            return None;
        }
        let kind = match self.mode {
            _ if n == 1 => LineSnapKind::Endpoint,
            LineMode::Curve | LineMode::Complex if n == 2 => LineSnapKind::Straight,
            LineMode::Complex if n == 3 => LineSnapKind::BasicCurve,
            LineMode::Continuous if n % 2 == 0 => LineSnapKind::Straight,
            LineMode::Continuous if self.saved.as_ref().is_some_and(|line| line.anchors.len() == self.points.len()) => {
                LineSnapKind::FinishChain
            }
            _ => return None,
        };
        let last = *self.points.last()?;
        (pixel_distance(cam, last, cursor)? <= 8. * cam.ppp).then_some((last, kind))
    }

    fn nearby_handle(&self, cam: &Cam, cursor: Pixel, size: f32) -> Option<usize> {
        self.points
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                let dist = pixel_distance(cam, *p, cursor)?;
                (dist <= 10. * size.max(1.) * cam.ppp).then_some((i, dist))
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
        let tail_index = index.saturating_sub(usize::from(self.leading_spans) * 2);
        let use_angle = match self.mode {
            LineMode::Curve => tail_index == 2,
            LineMode::Complex => tail_index == 2 || tail_index == 3,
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
        let others = self.cached_paths.iter().filter(|(id, _)| excluded != Some(**id));
        let endpoint = others
            .clone()
            .flat_map(|(_, g)| g.nodes.first().into_iter().chain(g.nodes.last()))
            .filter_map(|p| Some((*p, pixel_distance(cam, *p, cursor)?)))
            .filter(|(_, dist)| *dist <= 10. * cam.ppp)
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((point, _)) = endpoint {
            return Some((point, LineSnapKind::Endpoint));
        }
        let node = others
            .clone()
            .flat_map(|(_, g)| g.nodes.iter().skip(1).take(g.nodes.len().saturating_sub(2)))
            .filter_map(|p| Some((*p, pixel_distance(cam, *p, cursor)?)))
            .filter(|(_, dist)| *dist <= 10. * cam.ppp)
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((point, _)) = node {
            return Some((point, LineSnapKind::Node));
        }
        others
            .filter_map(|(_, g)| snap_path(cam, &g.path, cursor, 7. * cam.ppp))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(p, _)| (p, LineSnapKind::Path))
    }

    /// Commit the press-time candidate once. Returning true marks a complete
    /// segment (and makes it eligible for a single journal transaction).
    fn pin(&mut self, at: Vec3) -> bool {
        let n = self.points.len();
        let tail = self.tail_len();
        self.prior_shape = None;
        self.tentative = None;
        self.snapped = None;
        self.dirty = true;
        if n >= MAX_POINTS || (self.mode == LineMode::Continuous && n + 1 == MAX_POINTS) {
            return false;
        }
        let repeated = self.points.last().is_some_and(|last| last.distance_squared(at) < 0.0004);
        if repeated {
            if self.mode == LineMode::Complex && (tail == 2 || tail == 3) {
                // The preview with two or three distinct controls was already a
                // straight or basic curve. Keep that exact guide and its editing handles.
                self.mode = if tail == 2 { LineMode::Straight } else { LineMode::Curve };
                self.drawing = false;
                self.selected = Some(n - 1);
                return true;
            }
            if tail >= 2 && (self.mode == LineMode::Curve || self.mode == LineMode::Continuous) && n % 2 == 0 {
                self.points[n - 1] = self.points[n - 2].lerp(self.points[n - 1], 0.5);
            } else {
                return false;
            }
        }
        self.points.push(at);
        self.selected = Some(n);
        if self.mode.valid_count(tail + 1) {
            self.drawing = self.mode == LineMode::Continuous && n + 3 <= MAX_POINTS;
            return true;
        }
        false
    }
}

impl BuildTool {
    pub(crate) fn set_line_mode(&mut self, world: &World, mode: LineMode) {
        if !self.local_mode
            || mode == LineMode::Legacy
            || self.active_line_publishing()
            || self.object_placer.sources.current_item(world).is_none()
        {
            return;
        }
        let Some(d) = self.arrange_line.as_mut() else { return };
        if d.mode == mode || d.frozen || d.existing {
            return;
        }
        // Legacy routes can contain any number of interpolation knots, which
        // have no lossless meaning as Bezier handles. Keep the saved route.
        if d.mode == LineMode::Legacy && !d.points.is_empty() {
            self.preferred_line_shape = mode;
            self.begin_new_line(world);
            return;
        }
        d.change_shape(mode);
        self.preferred_line_shape = mode;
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
        let surface = d.surface.unwrap_or(self.object_placer.mode);
        if d.spacing != saved.spacing
            || d.transform != saved.transform.unwrap_or_default()
            || d.yaw_deg != saved.yaw_deg
            || d.lateral != saved.lateral
            || d.height != saved.height
            || d.follow_path != saved.follow_path
            || d.replace_slots
            || SourceControls::read(&self.object_placer) != d.source_controls
            || surface != saved.surface_mode()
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

    /// Only provisional controls belong to this gesture. Published copies, saved spans
    /// and the current selection are independent of where the mouse was clicked.
    pub(crate) fn back_out_of_line(&mut self, world: &World) -> bool {
        if self.arrange_selecting() || self.active_line_publishing() {
            return false;
        }
        let Some(d) = self
            .arrange_line
            .as_mut()
            .filter(|d| d.can_back_out() && d.region == world.main_region)
        else {
            return false;
        };
        // Switching from Continuous to another construction can leave its saved spans
        // at the beginning of this guide. Never pop their shared endpoint.
        if d.mode == LineMode::Continuous || d.saved.as_ref().is_some_and(|s| d.points.len() <= s.anchors.len()) {
            return self.escape_line(world);
        }
        d.points.pop();
        d.selected = d.points.len().checked_sub(1);
        d.prior_shape = None;
        d.pressed = None;
        d.tentative = None;
        d.snapped = None;
        d.insertion = None;
        d.save_on_refresh = false;
        d.finish_after_save = false;
        d.dirty = true;
        d.valid = false;
        self.clear_draft_aims();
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

    pub(in crate::build) fn begin_line_back_click(&mut self, cursor: Pixel) -> bool {
        if self.arrange_selecting() {
            return false;
        }
        // Repeating the chord after the last point was removed must not start a fresh line.
        let Some(d) = self
            .arrange_line
            .as_mut()
            .filter(|d| d.can_back_out() || (d.drawing && !d.frozen && d.points.is_empty()))
        else {
            return false;
        };
        d.pressed = Some(LinePress::Back(cursor));
        true
    }

    /// Handles belong to the open editor. Away from a handle an idle click can
    /// open a rendered member (including its source item) or the visible guide.
    fn idle_line_at(&mut self, world: &World, s: &BuildSettings, scene: &Scene, cursor: Pixel) -> Option<(Uuid, Option<Uuid>)> {
        if world.rlva.has("showinv") || world.rlva_drops_picks() || !self.draft_context_matches(world) {
            return None;
        }
        if let Some(member) = self.arrange_line_member_at(world, s, scene, cursor) {
            let book = self.draft_book.as_ref()?;
            return Some((book.line_for_member(member)?.id, Some(book.entry(member)?.item)));
        }
        let reach = world.rlva_select_limit().into_iter().chain(s.select_limit()).reduce(f32::min);
        let d = self.arrange_line.as_ref()?;
        let book = self.draft_book.as_ref()?;
        let active = self.active_line_id();
        d.cached_paths
            .iter()
            .filter_map(|(id, g)| {
                let distance = path_hit(&self.cam, &g.path, cursor, 7. * self.cam.ppp)?.1;
                let line = book.line(*id)?;
                (book.line_editable(line)
                    && !line.members.iter().any(|id| self.entry_queued_for_publish(*id))
                    && self.row_within_selection_reach(world, *line.members.first()?, reach))
                .then_some((*id, distance))
            })
            .min_by(|a, b| {
                a.1.total_cmp(&b.1)
                    .then_with(|| (Some(b.0) == active).cmp(&(Some(a.0) == active)))
                    .then_with(|| a.0.cmp(&b.0))
            })
            .map(|(id, _)| (id, None))
    }

    pub(in crate::build) fn line_down(&mut self, world: &World, s: &BuildSettings, scene: &Scene, cursor: Pixel) {
        self.line_refresh(world, scene);
        self.begin_line_history(world);
        let Some(d) = &self.arrange_line else { return };
        let legacy = d.mode == LineMode::Legacy;
        let handle = (!d.drawing).then(|| d.nearby_handle(&self.cam, cursor, s.gizmo_scale())).flatten();
        let saved = d.saved.is_some();
        let idle = (d.drawing && d.points.is_empty()) || (!d.drawing && saved);
        if self.local_mode && idle && handle.is_none() {
            // A new stroke (including the one armed after finishing the prior row)
            // owns the first snap marker. A body away from it still opens for editing.
            let inventory = self.object_placer.sources.current_item(world).is_some();
            let first_pin = d.drawing && !d.frozen && !legacy && inventory;
            let at = if first_pin {
                self.line_target(world, s, scene, cursor, 0)
            } else {
                None
            };
            let snapped = at.is_some() && self.arrange_line.as_ref().is_some_and(|d| d.snapped.is_some());
            if !snapped && let Some((id, item)) = self.idle_line_at(world, s, scene, cursor) {
                self.arrange_line.as_mut().unwrap().pressed = Some(LinePress::Open(cursor, id, item));
                return;
            }
            if first_pin {
                self.arrange_line.as_mut().unwrap().pressed = Some(LinePress::Point(cursor, None, at));
                return;
            }
            if !inventory {
                return;
            }
            if saved {
                if let Some(at) = self.line_hit(world, s, scene, cursor) {
                    self.arrange_line.as_mut().unwrap().pressed = Some(LinePress::Start(cursor, at));
                }
                return;
            }
        }
        if legacy {
            return self.legacy_line_down(world, s, scene, cursor);
        }
        let d = self.arrange_line.as_ref().unwrap();
        if d.frozen || self.active_line_publishing() || (!d.drawing && handle.is_none()) {
            return;
        }
        let index = handle.unwrap_or(d.points.len());
        let hit = self.line_target(world, s, scene, cursor, index);
        let d = self.arrange_line.as_mut().unwrap();
        d.selected = handle;
        d.pressed = Some(LinePress::Point(cursor, handle, handle.map(|i| d.points[i]).or(hit)));
    }

    pub(in crate::build) fn line_hover(&mut self, world: &World, s: &BuildSettings, scene: &Scene, cursor: Pixel) {
        if self.line_adjusting() {
            return;
        }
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
            if let Some(LinePress::Point(start, Some(i), _)) = d.pressed {
                if super::super::rect_dragged(start, cursor, self.cam.ppp)
                    && let Some(p) = self.line_target(world, s, scene, cursor, i)
                    && let Some(d) = &mut self.arrange_line
                    && let Some(pt) = d.points.get_mut(i)
                    && !pt.abs_diff_eq(p, 0.001)
                {
                    *pt = p;
                    d.prior_shape = None;
                    d.dirty = true;
                }
            } else if d.drawing && d.pressed.is_none() && self.object_placer.sources.current_item(world).is_some() {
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
        let edit = !matches!(self.arrange_line.as_ref().and_then(|d| d.pressed), None | Some(LinePress::Open(..)));
        self.release_line_point(world, s, scene, cursor);
        self.end_line_history(world, edit);
    }

    fn release_line_point(&mut self, world: &World, s: &BuildSettings, scene: &Scene, cursor: Pixel) {
        let Some(d) = &mut self.arrange_line else { return };
        match d.pressed {
            Some(LinePress::Back(start)) => {
                d.pressed = None;
                if !super::super::rect_dragged(start, cursor, self.cam.ppp) {
                    self.back_out_of_line(world);
                }
                return;
            }
            Some(LinePress::Open(start, id, item)) => {
                d.pressed = None;
                if !super::super::rect_dragged(start, cursor, self.cam.ppp)
                    && self.idle_line_at(world, s, scene, cursor) == Some((id, item))
                {
                    self.focus_line_from_tool(world, id, item);
                }
                return;
            }
            Some(LinePress::Start(start, at)) => {
                d.pressed = None;
                if !super::super::rect_dragged(start, cursor, self.cam.ppp)
                    && self.draft_context_matches(world)
                    && !world.rlva_drops_picks()
                    && !world.rlva.has("showinv")
                    && self.object_placer.sources.current_item(world).is_some()
                {
                    self.begin_new_line(world);
                    if let Some(d) = self.arrange_line.as_mut().filter(|d| d.drawing && d.points.is_empty()) {
                        d.pin(at);
                    }
                    self.line_refresh(world, scene);
                }
                return;
            }
            _ => {}
        }
        if self.arrange_line.as_ref().is_some_and(|d| d.mode == LineMode::Legacy) {
            return self.legacy_line_up(world, s, scene, cursor);
        }
        self.line_hover(world, s, scene, cursor);
        let Some(d) = &mut self.arrange_line else { return };
        let Some(LinePress::Point(start, handle, at)) = d.pressed.take() else {
            return;
        };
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
            if handle.is_none() {
                d.selected = None;
            }
        }
    }
}

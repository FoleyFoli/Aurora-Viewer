//! A local path draft. Only Apply sends world transforms, through the existing
//! checked group transaction. An existing selection sets the number of targets.
use super::{
    BuildSettings, BuildTool,
    draw::Painter3d,
    family,
    placer_surface::{GroupSurfaces, SurfaceMode},
};
use crate::{scene::Scene, world::World};
use glam::Vec3;
use std::collections::HashSet;

type Pixel = (f32, f32);
const MAX_POINTS: usize = 32;
pub(crate) const MAX_ROOTS: usize = 128;
const SUBDIVISIONS: usize = 16;

pub(crate) struct Draft {
    pub(crate) smooth: bool,
    pub(crate) follow_path: bool,
    pub(crate) existing: bool,
    pub(crate) spacing: f32,
    pub(crate) limit_hit: bool,
    pub(crate) repeat_count: usize,
    insertion: Option<usize>,
    pub(crate) points: Vec<Vec3>,
    pub(crate) selected: Option<usize>,
    pub(crate) valid: bool,
    pub(crate) length: f32,
    poly: Vec<Vec3>,
    stops: Vec<Vec3>,
    dirty: bool,
    pressed: Option<(Pixel, Option<usize>, Option<Vec3>)>,
    surfaces: GroupSurfaces,
    excluded: HashSet<usize>,
    region: Option<u64>,
}

fn polyline(points: &[Vec3], smooth: bool) -> Vec<Vec3> {
    if !smooth || points.len() < 3 {
        return points.to_vec();
    }
    let mut out = Vec::with_capacity(1 + (points.len() - 1) * SUBDIVISIONS);
    out.push(points[0]);
    for i in 0..points.len() - 1 {
        let a = points[i.saturating_sub(1)];
        let b = points[i];
        let c = points[i + 1];
        let d = points[(i + 2).min(points.len() - 1)];
        for j in 1..=SUBDIVISIONS {
            let t = j as f32 / SUBDIVISIONS as f32;
            out.push((2. * b + (-a + c) * t + (2. * a - 5. * b + 4. * c - d) * t * t + (-a + 3. * b - 3. * c + d) * t * t * t) * 0.5);
        }
    }
    out
}

fn distribute(poly: &[Vec3], count: usize) -> (f32, Vec<Vec3>) {
    if poly.len() < 2 || count < 2 {
        return (0., Vec::new());
    }
    let mut arc = vec![0.];
    for pair in poly.windows(2) {
        arc.push(arc.last().copied().unwrap_or_default() + pair[0].distance(pair[1]));
    }
    let length = *arc.last().unwrap();
    if !length.is_finite() || length < 0.02 {
        return (0., Vec::new());
    }
    let stops = (0..count)
        .map(|n| {
            if n == 0 {
                return poly[0];
            }
            if n + 1 == count {
                return poly[poly.len() - 1];
            }
            let distance = length * (n as f32 / (count - 1) as f32);
            let next = arc.partition_point(|d| *d <= distance).min(arc.len() - 1);
            let t = (distance - arc[next - 1]) / (arc[next] - arc[next - 1]).max(f32::EPSILON);
            poly[next - 1].lerp(poly[next], t.clamp(0., 1.))
        })
        .collect();
    (length, stops)
}

impl BuildTool {
    pub(crate) fn begin_arrange_line(&mut self, world: &World) {
        let roots = self.placement_group.roots();
        let existing = (2..=MAX_ROOTS).contains(&roots.len());
        if (!existing && self.object_placer.sources.current_item(world).is_none())
            || self.arrange_sample_busy()
            || self.placement_group.active()
            || self.arrange_placing()
        {
            return;
        }
        let excluded = roots
            .iter()
            .filter_map(|id| world.objects.index_of_uuid(id))
            .flat_map(|i| family(world, i))
            .collect();
        self.arrange_line = Some(Draft {
            region: world.main_region,
            existing,
            spacing: 2.,
            limit_hit: false,
            repeat_count: 0,
            insertion: None,
            excluded,
            surfaces: GroupSurfaces::default(),
            smooth: false,
            follow_path: false,
            selected: None,
            valid: false,
            length: 0.,
            dirty: true,
            points: Vec::new(),
            poly: Vec::new(),
            stops: Vec::new(),
            pressed: None,
        });
        self.status.clear();
    }

    pub(crate) fn cancel_arrange_line(&mut self) -> bool {
        if self.arrange_line.take().is_none() {
            return false;
        }
        self.cancel_group_gesture();
        true
    }

    pub(crate) fn set_line_source(&mut self, existing: bool) {
        self.placement_group.cancel();
        if let Some(d) = self.arrange_line.as_mut() {
            d.existing = existing;
        }
        self.mark_line_dirty();
    }

    pub(crate) fn set_line_spacing(&mut self, spacing: f32) {
        if let Some(d) = self.arrange_line.as_mut() {
            d.spacing = spacing.clamp(0.25, 256.);
        }
        self.mark_line_dirty();
    }

    pub(crate) fn mark_line_dirty(&mut self) {
        if let Some(d) = self.arrange_line.as_mut() {
            d.dirty = true;
            d.valid = false;
        }
    }

    pub(crate) fn change_line_curve(&mut self, smooth: bool) {
        if let Some(d) = self.arrange_line.as_mut() {
            d.smooth = smooth;
        }
        self.mark_line_dirty();
    }

    pub(crate) fn delete_line_point(&mut self) {
        let Some(d) = self.arrange_line.as_mut() else { return };
        if let Some(i) = d.selected.take().filter(|i| *i < d.points.len()) {
            d.points.remove(i);
            d.pressed = None;
            self.mark_line_dirty();
        }
    }

    fn line_hit(&mut self, world: &World, s: &BuildSettings, scene: &Scene, cursor: Pixel) -> Option<Vec3> {
        if world.rlva_drops_picks() {
            return None;
        }
        let ray = self.placement_aim_ray(cursor);
        let d = self.arrange_line.as_mut()?;
        let far = s.select_limit().map_or(512., |dist| dist + ray.0.distance(world.agent.position));
        let mode = if d.existing {
            self.placement_group_input.surface.unwrap_or(SurfaceMode::Scene)
        } else {
            self.object_placer.mode
        };
        let hit = d.surfaces.aim(world, scene, ray, far, mode, &d.excluded)?;
        let reach = world.rlva_select_limit().into_iter().chain(s.select_limit()).reduce(f32::min);
        reach
            .is_none_or(|limit| hit.point.distance(world.agent.position) <= limit)
            .then_some(hit.point)
    }

    pub(super) fn line_down(&mut self, world: &World, s: &BuildSettings, scene: &Scene, cursor: Pixel) {
        let hit = self.line_hit(world, s, scene, cursor);
        let Some(d) = self.arrange_line.as_mut() else { return };
        let radius = (10. * self.cam.ppp).max(8.);
        let nearby = d
            .points
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                let (x, y) = self.cam.project_px(*p)?;
                let dist = (x - cursor.0).hypot(y - cursor.1);
                (dist <= radius).then_some((i, dist))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i);
        // Clicking the drawn stroke inserts an anchor in that span. Use the
        // actual displayed spline samples, so a curved segment is hit where it is drawn.
        d.insertion = None;
        if nearby.is_none() {
            let click = glam::Vec2::new(cursor.0, cursor.1);
            let nearest = d
                .poly
                .windows(2)
                .enumerate()
                .filter_map(|(i, line)| {
                    let (ax, ay) = self.cam.project_px(line[0])?;
                    let (bx, by) = self.cam.project_px(line[1])?;
                    let a = glam::Vec2::new(ax, ay);
                    let v = glam::Vec2::new(bx, by) - a;
                    let frac = ((click - a).dot(v) / v.length_squared().max(0.001)).clamp(0., 1.);
                    let distance = (a + v * frac).distance(click);
                    (distance <= 5. * self.cam.ppp).then_some((i, distance))
                })
                .min_by(|a, b| a.1.total_cmp(&b.1));
            d.insertion = nearest.map(|(i, _)| {
                if d.smooth && d.points.len() >= 3 {
                    i / SUBDIVISIONS + 1
                } else {
                    i + 1
                }
            });
        }
        d.selected = nearby;
        d.pressed = Some((cursor, nearby, hit));
    }

    pub(super) fn line_blocked(&mut self) {
        if let Some(d) = self.arrange_line.as_mut() {
            d.pressed = None;
        }
    }

    pub(super) fn line_hover(&mut self, world: &World, s: &BuildSettings, scene: &Scene, cursor: Pixel) {
        if self.arrange_line.as_ref().is_some_and(|d| d.region != world.main_region) {
            self.cancel_arrange_line();
            return;
        }
        if let Some((start, Some(i), _)) = self.arrange_line.as_ref().and_then(|d| d.pressed)
            && super::rect_dragged(start, cursor, self.cam.ppp)
            && let Some(at) = self.line_hit(world, s, scene, cursor)
            && let Some(d) = self.arrange_line.as_mut()
            && !d.points[i].abs_diff_eq(at, 0.005)
        {
            d.points[i] = at;
            d.dirty = true;
            d.valid = false;
        }
        self.line_refresh(world, scene);
    }

    pub(super) fn line_up(&mut self, world: &World, s: &BuildSettings, scene: &Scene, cursor: Pixel) {
        self.line_hover(world, s, scene, cursor);
        let Some(d) = self.arrange_line.as_mut() else { return };
        let Some((start, selected, Some(at))) = d.pressed.take() else {
            return;
        };
        if selected.is_none()
            && !super::rect_dragged(start, cursor, self.cam.ppp)
            && d.points.len() < MAX_POINTS
            && d.points.last().is_none_or(|last| last.distance_squared(at) > 0.0004)
        {
            let index = d.insertion.unwrap_or(d.points.len()).min(d.points.len());
            d.points.insert(index, at);
            d.selected = Some(index);
            d.dirty = true;
        }
        self.line_refresh(world, scene);
    }

    pub(crate) fn line_refresh(&mut self, world: &World, scene: &Scene) {
        if self.arrange_line.as_ref().is_some_and(|d| d.region != world.main_region) {
            self.cancel_arrange_line();
            return;
        }
        let Some(d) = self.arrange_line.as_mut() else { return };
        if !d.dirty {
            return;
        }
        d.dirty = false;
        d.poly = polyline(&d.points, d.smooth);
        if d.existing {
            (d.length, d.stops) = distribute(&d.poly, self.placement_group.count());
        }
        if !d.existing {
            let length = d.poly.windows(2).map(|p| p[0].distance(p[1])).sum::<f32>();
            d.length = length;
            let count = if length.is_finite() && length >= 0.02 {
                ((length / d.spacing).floor() as usize).saturating_add(1)
            } else {
                0
            };
            d.limit_hit = count > super::arrange_brush::LIMIT;
            d.repeat_count = count;
            d.valid = count > 0
                && !d.limit_hit
                && self.object_placer.sources.current_item(world).is_some()
                && self.object_placer.mode != SurfaceMode::Navmesh;
            d.stops = if d.valid && count == 1 {
                vec![d.poly[0]]
            } else if d.valid {
                distribute(&d.poly, count).1
            } else {
                Vec::new()
            };
            return;
        }
        d.repeat_count = d.stops.len();
        if d.stops.is_empty() {
            d.valid = false;
            self.placement_group.cancel();
            return;
        }
        d.valid = self.placement_group.distribute_along_line(
            world,
            scene,
            &d.stops,
            self.placement_group_input.surface,
            self.placement_group_input.follow_slope,
            d.follow_path,
        );
        if !d.valid {
            let issue = self.placement_group.issue;
            self.placement_group.cancel();
            self.placement_group.issue = issue;
        }
    }

    pub(crate) fn apply_arrange_line(&mut self, world: &World, scene: &Scene) {
        self.line_refresh(world, scene);
        let Some(d) = self.arrange_line.as_ref().filter(|d| d.valid) else {
            return;
        };
        if !d.existing {
            let contacts = d.stops.clone();
            if self.start_arrange_batch(world, contacts) {
                self.arrange_line = None;
            }
        } else if self.commit_placement_group(world) {
            self.arrange_line = None;
        }
    }

    pub(super) fn line_draw(&self, p: &Painter3d) {
        let Some(d) = self.arrange_line.as_ref() else { return };
        let lift = Vec3::Z * 0.035;
        for seg in d.poly.windows(2) {
            p.line_cased(seg[0] + lift, seg[1] + lift, p.pal.ink, 1.5);
        }
        if d.valid {
            for point in &d.stops {
                p.square(*point + lift, 4., p.pal.success, egui::Stroke::NONE);
            }
        }
        for (i, at) in d.points.iter().enumerate() {
            p.square(
                *at + lift,
                if d.selected == Some(i) { 11. } else { 8. },
                p.pal.violet_light,
                egui::Stroke::new(1., p.pal.ink),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arrange_line_group_preview_keeps_world_intact_and_apply_sets_root_centres_once() {
        use aurora_net::build::BuildCmd;
        let (world, scene, mut group, indices) = super::super::placement_group::tests::fixture(3);
        let before = group.snapshot(&world);
        let at = [Vec3::new(70., 70., 0.), Vec3::new(70., 75., 0.), Vec3::new(70., 80., 0.)];
        assert!(group.distribute_along_line(&world, &scene, &at, None, false, true));
        assert_eq!(before, group.snapshot(&world));
        let expected = group.target_snapshot();
        for (&idx, target) in indices.iter().take(3).zip(at) {
            let root = world.objects.get(idx).unwrap();
            let (_, _, position, rotation, _) = expected.iter().find(|(id, ..)| *id == root.full_id).unwrap();
            assert!(position.truncate().abs_diff_eq(target.truncate(), 0.0001));
            assert!((*rotation * Vec3::X).abs_diff_eq(Vec3::Y, 0.0001));
        }
        let commands = group.commit_result(&world).unwrap();
        assert!(matches!(&commands[..],[BuildCmd::Transform{updates,..}] if updates.len()==3 && updates.iter().all(|v|v.linked)));
    }

    #[test]
    fn arrange_line_distributes_by_distance_through_short_and_long_segments() {
        let (_, stops) = distribute(&[Vec3::ZERO, Vec3::X, Vec3::X * 9.], 4);
        assert_eq!(stops, vec![Vec3::ZERO, Vec3::X * 3., Vec3::X * 6., Vec3::X * 9.]);
        assert!(distribute(&[Vec3::X, Vec3::X], 3).1.is_empty());
    }
    #[test]
    fn arrange_line_curves_interpolate_anchors_and_retain_both_endpoints() {
        let p = [Vec3::ZERO, Vec3::new(1., 3., 1.), Vec3::new(5., 3., 0.), Vec3::X * 8.];
        let curve = polyline(&p, true);
        for (i, pt) in p.iter().enumerate() {
            assert!(curve[i * SUBDIVISIONS].abs_diff_eq(*pt, 0.0001));
        }
        let (length, stops) = distribute(&curve, 10);
        assert!(length > p[0].distance(p[3]));
        assert_eq!(stops.first(), Some(&p[0]));
        assert_eq!(stops.last(), Some(&p[3]));
    }
}

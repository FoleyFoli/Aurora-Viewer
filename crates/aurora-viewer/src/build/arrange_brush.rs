//! Brush strokes and their eraser share one region-scoped placement journal.
use super::{
    BuildSettings, BuildTool,
    draw::Painter3d,
    local_draft::DraftStatus,
    object_placer::Removal,
    placer_surface::{GroupSurfaces, SurfaceHit, SurfaceMode},
};
use crate::{scene::Scene, world::World};
use glam::{Quat, Vec3};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};
use uuid::Uuid;

mod adjust;
mod crowding;

pub(super) const LIMIT: usize = 32;

pub(super) struct Brush {
    pub(super) enabled: bool,
    pub(super) erasing: bool,
    seen: HashSet<Uuid>,
    removals: HashMap<Uuid, EraseRequest>,
    pub(super) radius: f32,
    pub(super) spacing: f32,
    pub(super) density: u32,
    pub(super) avoid_crowding: bool,
    pub(super) stable_ground: bool,
    pub(super) height: f32,
    pub(super) transform: super::object_placer::LayoutTransform,
    adjustment: Option<adjust::Adjustment>,
    crowding: crowding::Crowding,
    pub(super) dots: Vec<Vec3>,
    cursor: Option<SurfaceHit>,
    last: Option<Vec3>,
    pub(super) drawing: bool,
    seed: u64,
    group: Uuid,
    painted: usize,
    hover: Option<(
        Vec3,
        Vec3,
        u64,
        f32,
        f32,
        u32,
        f32,
        bool,
        bool,
        SurfaceMode,
        super::object_placer::LayoutInputs,
    )>,
    surfaces: GroupSurfaces,
    excluded: HashSet<usize>,
    region: Option<u64>,
    mode: Option<SurfaceMode>,
}

struct EraseRequest {
    root: Uuid,
    position: Vec3,
    next: Instant,
    expires: Instant,
    sent: bool,
}

pub(super) fn brush_children(world: &World, root: usize) -> Vec<Uuid> {
    let mut children: Vec<_> = super::linking::members(world, root)
        .into_iter()
        .filter(|&i| i != root)
        .filter_map(|i| world.objects.get(i).map(|o| o.full_id))
        .collect();
    children.sort_unstable();
    children
}

// The ordinary Delete UI asks separately about locked, no-copy or foreign
// parts. A drag cannot confirm those exceptions. Compare the complete set of
// current child IDs with the sorted snapshot in the simulator receipt, too.
fn can_erase_linkset(world: &World, index: usize, expected: Option<&[Uuid]>) -> bool {
    use crate::ui::context::flags::{OBJECT_COPY, OBJECT_MOVE, OBJECT_YOU_OWNER};
    let Some(expected) = expected else { return false };
    let parts = super::linking::members(world, index);
    let ordinary = OBJECT_MOVE | OBJECT_COPY | OBJECT_YOU_OWNER;
    parts.len() == expected.len() + 1
        && parts.iter().all(|&i| {
            world
                .objects
                .get(i)
                .is_some_and(|p| p.update_flags & ordinary == ordinary && (i == index || expected.binary_search(&p.full_id).is_ok()))
        })
}

// Distance to the swept disk in the support plane. Compare height separately
// so a large radius never erases the ground floor through an upstairs deck.
fn in_sweep(point: Vec3, from: Vec3, to: Vec3, normal: Vec3, radius: f32) -> bool {
    let delta = to - from;
    let t = ((point - from).dot(delta) / delta.length_squared().max(f32::EPSILON)).clamp(0., 1.);
    let d = point - (from + t * delta);
    let height = d.dot(normal);
    height.abs() <= 0.55 && (d - normal * height).length_squared() <= radius * radius
}

impl Default for Brush {
    fn default() -> Self {
        Self {
            enabled: false,
            erasing: false,
            seen: HashSet::new(),
            removals: HashMap::new(),
            radius: 3.,
            spacing: 1.5,
            density: 4,
            avoid_crowding: true,
            stable_ground: true,
            height: 0.,
            transform: Default::default(),
            adjustment: None,
            crowding: Default::default(),
            dots: Vec::new(),
            cursor: None,
            last: None,
            drawing: false,
            seed: 1,
            group: Uuid::nil(),
            painted: 0,
            hover: None,
            surfaces: Default::default(),
            excluded: Default::default(),
            region: None,
            mode: None,
        }
    }
}

// The neighbouring ground can be many metres below a deck. Keep a stable
// stroke on its aimed sheet, allowing ordinary curvature on rolling terrain.
fn same_brush_surface(center: SurfaceHit, sample: SurfaceHit) -> bool {
    let delta = sample.point - center.point;
    let allowance = (0.20 + delta.truncate().length() * 0.20).min(0.8);
    delta.dot(center.normal.normalize_or(Vec3::Z)).abs() <= allowance
}

fn unit(seed: &mut u64) -> f32 {
    *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    (*seed >> 40) as f32 / 16777216.
}

impl Brush {
    pub(super) fn clear(&mut self) {
        self.dots.clear();
        self.seen.clear();
        self.removals.clear();
        self.adjustment = None;
        self.erasing = false;
        self.group = Uuid::nil();
        self.painted = 0;
        self.hover = None;
        self.last = None;
        self.drawing = false;
        self.region = None;
        self.mode = None;
    }
    fn stamp(&mut self, world: &World, scene: &Scene, hit: SurfaceHit, mode: SurfaceMode) {
        let Some((region, _)) = BuildTool::region_at(world, hit.point) else {
            return;
        };
        if self.region.is_some_and(|r| r != region) || self.dots.len() >= LIMIT {
            return;
        }
        self.region = Some(region);
        self.mode = Some(mode);
        for _ in 0..self.density {
            let angle = unit(&mut self.seed) * std::f32::consts::TAU;
            let radius = self.radius * unit(&mut self.seed).sqrt();
            let hint = hit.point + radius * Vec3::new(angle.cos(), angle.sin(), 0.);
            let Some(s) = self.surfaces.below(world, scene, hint, mode, &self.excluded) else {
                continue;
            };
            if BuildTool::region_at(world, s.point).is_some_and(|(r, _)| r == region)
                && self
                    .dots
                    .iter()
                    .all(|old| old.truncate().distance_squared(s.point.truncate()) >= self.spacing * self.spacing)
                && world.rlva_can_place_at(s.point)
            {
                self.dots.push(s.point);
                if self.dots.len() == LIMIT {
                    break;
                }
            }
        }
    }
}

impl BuildTool {
    pub(crate) fn brush_enabled(&self) -> bool {
        self.arrange_brush.enabled
    }

    pub(crate) fn set_brush_enabled(&mut self, world: &World, on: bool) {
        if self.brush_enabled() == on {
            return;
        }
        self.arrange_ready(world);
        self.arrange_brush.enabled = on;
        self.arrange_brush.erasing = false;
    }

    pub(crate) fn begin_brush_erase(&mut self) -> bool {
        if !self.brush_enabled()
            || self.arrange_sample_busy()
            || self.arrange_brush.drawing
            || self.arrange_brush.adjustment.is_some()
            || self.draft_book.is_none()
        {
            return false;
        }
        self.clear_draft_aims();
        self.arrange_brush.erasing = true;
        true
    }

    pub(crate) fn end_brush_erase(&mut self) {
        if self.arrange_brush.erasing {
            self.brush_blocked();
            self.arrange_brush.erasing = false;
        }
    }
    pub(crate) fn brush_erase_press(&mut self, world: &World, settings: &BuildSettings, scene: &Scene, cursor: (f32, f32)) {
        if self.begin_brush_erase() {
            self.brush_point(world, settings, scene, cursor, true);
        }
    }

    pub(crate) fn brush_erase_last_point(&mut self, world: &World, settings: &BuildSettings, scene: &Scene, cursor: (f32, f32)) {
        if self.brush_enabled() && self.arrange_brush.erasing && self.arrange_brush.drawing {
            self.brush_point(world, settings, scene, cursor, false);
        }
    }

    pub(super) fn cancel_arrange_brush(&mut self) {
        self.arrange_brush.clear();
        self.clear_draft_aims();
        self.arrange_brush.cursor = None;
        self.arrange_brush.enabled = false;
        self.arrange_batch = None;
    }

    pub(super) fn brush_blocked(&mut self) {
        if self.draft_inventory_input() {
            if self.arrange_brush.drawing {
                self.arrange_brush.seed = Uuid::new_v4().as_u128() as u64;
            }
            self.arrange_brush.group = Uuid::nil();
            self.arrange_brush.painted = 0;
            self.arrange_brush.dots.clear();
            self.arrange_brush.hover = None;
            self.clear_draft_aims();
        }
        self.arrange_brush.cursor = None;
        self.arrange_brush.erasing = false;
        self.arrange_brush.drawing = false;
        self.arrange_brush.last = None;
    }

    pub(super) fn brush_point(&mut self, world: &World, s: &BuildSettings, scene: &Scene, cursor: (f32, f32), down: bool) {
        let ray = self.placement_aim_ray(cursor);
        let far = s.select_limit().map_or(512., |limit| ray.0.distance(world.agent.position) + limit);
        let mode = match self.object_placer.mode {
            SurfaceMode::Scene | SurfaceMode::Stable if self.arrange_brush.stable_ground => SurfaceMode::Stable,
            SurfaceMode::Stable => SurfaceMode::Scene,
            mode => mode,
        };
        let drafts = self.draft_inventory_input();
        let has_source = self.object_placer.sources.current_item(world).is_some();
        let sample_root = self.staged_root_indices(world);
        let brush = &mut self.arrange_brush;
        brush.surfaces.sample_roots = sample_root;
        if brush.mode.is_some_and(|m| m != mode) {
            brush.clear();
        }
        if mode == SurfaceMode::Navmesh || world.rlva_drops_picks() || world.rlva.has("showinv") {
            self.brush_blocked();
            return;
        }
        brush.cursor = brush.anchor().or_else(|| {
            brush
                .surfaces
                .aim(world, scene, ray, far, if drafts { mode.exact() } else { mode }, &brush.excluded)
                .filter(|h| {
                    world.rlva_can_place_at(h.point) && s.select_limit().is_none_or(|d| h.point.distance(world.agent.position) <= d)
                })
        });
        let Some(hit) = brush.cursor else {
            brush.last = None;
            brush.hover = None;
            self.clear_draft_aims();
            return;
        };
        if brush.erasing {
            self.erase_brush_point(world, s, scene, hit, down);
            return;
        }
        if !has_source {
            self.clear_draft_aims();
            return;
        }
        if drafts {
            self.draft_brush_point(world, scene, hit, mode, down);
            return;
        }
        if down {
            brush.drawing = true;
            brush.last = None;
            brush.seed = Uuid::new_v4().as_u128() as u64;
        }
        if !brush.drawing {
            return;
        }
        let step = (brush.radius * 0.5).max(brush.spacing).max(0.15);
        let previous = brush.last.unwrap_or(hit.point);
        let delta = hit.point - previous;
        if brush.last.is_none() {
            brush.stamp(world, scene, hit, mode);
            brush.last = Some(hit.point);
        } else if delta.length() >= step {
            let count = (delta.length() / step).floor().min(LIMIT as f32) as usize;
            let dir = delta.normalize_or_zero();
            for n in 1..=count {
                if brush.dots.len() == LIMIT {
                    break;
                }
                let point = previous + dir * (n as f32 * step);
                brush.stamp(world, scene, SurfaceHit { point, ..hit }, mode);
                brush.last = Some(point);
            }
        }
    }

    pub(super) fn erase_brush_point(&mut self, world: &World, settings: &BuildSettings, scene: &Scene, hit: SurfaceHit, down: bool) {
        if !self.draft_context_matches(world)
            || world.rlva_drops_picks()
            || world.rlva.has("showinv")
            || Self::region_at(world, hit.point).map(|p| p.0) != world.main_region
        {
            self.brush_blocked();
            return;
        }
        let Some(off) = world.main_region.and_then(|r| world.region_offset(r)) else {
            return;
        };
        let brush = &mut self.arrange_brush;
        if down {
            brush.drawing = true;
            brush.last = None;
            brush.seen.clear();
            brush.group = Uuid::new_v4();
        }
        if !brush.drawing || brush.last == Some(hit.point) {
            return;
        }
        let last = brush.last.replace(hit.point).unwrap_or(hit.point);
        let normal = hit.normal.normalize_or(Vec3::Z);
        let targeted = hit.target.map(|i| world.objects.linkset_root(i));
        let now = Instant::now();
        let book = self.draft_book.as_mut().unwrap();
        let mut local = Vec::new();
        let mut templates = HashMap::new();
        for entry in book.brush_entries() {
            if brush.seen.contains(&entry.id) || brush.removals.contains_key(&entry.id) {
                continue;
            }
            let (root, position, rotation, live_size, direct_hit) = match entry.status {
                DraftStatus::Local if self.local_mode => (
                    None,
                    Vec3::from_array(entry.position),
                    Quat::from_array(entry.rotation),
                    None,
                    false,
                ),
                DraftStatus::Published(root) if !self.local_mode => {
                    let Some(i) = world.objects.index_of_uuid(&root) else { continue };
                    let Some(o) = world
                        .objects
                        .get(i)
                        .filter(|o| Some(o.key.region) == world.main_region && o.parent_id == 0)
                    else {
                        continue;
                    };
                    (Some(root), o.position, o.rotation, Some(o.scale), targeted == Some(i))
                }
                _ => continue,
            };
            let center = position + off;
            if settings.select_limit().is_some_and(|r| center.distance(world.agent.position) > r) || !world.rlva_can_place_at(center) {
                continue;
            }
            let template = templates
                .entry(entry.item)
                .or_insert_with(|| scene.arrange_template_pose(world, entry.item));
            let foot = match *template {
                Some((_, _, _, _, true)) => center,
                Some((_, authored, lo, hi, false)) => {
                    let scale = live_size.map_or_else(|| Vec3::from_array(entry.scale), |s| s / authored.max(Vec3::splat(0.001)));
                    center + rotation * ((lo + hi) * 0.5 * scale)
                        - normal * (rotation.inverse() * normal).abs().dot((hi - lo) * 0.5 * scale)
                }
                None => {
                    let size = live_size.unwrap_or_else(|| Vec3::from_array(entry.scale));
                    center - normal * (rotation.inverse() * normal).abs().dot(size * 0.5)
                }
            };
            if !direct_hit
                && !in_sweep(foot, last, hit.point, normal, brush.radius)
                && !in_sweep(center, last, hit.point, normal, brush.radius)
            {
                continue;
            }
            brush.seen.insert(entry.id);
            if let Some(root) = root {
                brush.removals.insert(
                    entry.id,
                    EraseRequest {
                        root,
                        position,
                        next: now,
                        expires: now + Duration::from_secs(8),
                        sent: false,
                    },
                );
            } else {
                local.push(entry.id);
            }
        }
        if !local.is_empty() {
            let erased = local.iter().copied().collect();
            match book.erase_brush(brush.group, local) {
                Ok(()) => {
                    self.cancel_erased_submissions(&erased);
                }
                Err(e) => self.status = aurora_i18n::tr!("arrange-draft-input-save-error", error = e.to_string()),
            }
        }
        self.advance_brush_removals(world, settings, now);
    }

    // A click may precede the full ObjectProperties reply. Complete just the
    // explicit gesture in its original context, and send each root once.
    pub(super) fn advance_brush_removals(&mut self, world: &World, settings: &BuildSettings, now: Instant) {
        if self.arrange_brush.removals.is_empty() {
            return;
        }
        if self.local_mode
            || !self.open
            || self.tool != super::Tool::ObjectPlacer
            || !self.brush_enabled()
            || !self.draft_context_matches(world)
            || world.rlva_drops_picks()
            || world.rlva.has("showinv")
        {
            self.arrange_brush.removals.clear();
            return;
        }
        let Some(off) = world.main_region.and_then(|r| world.region_offset(r)) else {
            return;
        };
        self.arrange_brush
            .removals
            .retain(|_, job| now < job.expires && world.objects.index_of_uuid(&job.root).is_some());
        let ready: Vec<_> = self
            .arrange_brush
            .removals
            .iter()
            .filter(|(_, j)| !j.sent && now >= j.next)
            .map(|(&id, _)| id)
            .take(8)
            .collect();
        for id in ready {
            let mut job = self.arrange_brush.removals.remove(&id).unwrap();
            let Some(index) = world.objects.index_of_uuid(&job.root) else {
                continue;
            };
            let Some(obj) = world.objects.get(index) else { continue };
            let point = off + obj.position;
            let book = self.draft_book.as_ref().unwrap();
            if book.entry(id).is_none_or(|e| e.status != DraftStatus::Published(job.root))
                || Some(obj.key.region) != world.main_region
                || obj.parent_id != 0
                || obj.is_attachment()
                || obj.is_avatar()
                || !obj.position.abs_diff_eq(job.position, 0.25)
                || !world.rlva_can_place_at(point)
                || settings.select_limit().is_some_and(|r| point.distance(world.agent.position) > r)
                || !can_erase_linkset(world, index, book.brush_children(id))
            {
                self.status = aurora_i18n::tr!("placer-history-changed").into();
                continue;
            }
            match self.remove_placer_root(world, index, job.root, world.agent_id) {
                Removal::Sent => {
                    job.sent = true;
                    self.remember_brush_delete(world, index, now);
                    self.object_placer.parcel.invalidate();
                }
                Removal::Querying => job.next = now + Duration::from_secs(1),
                Removal::Restricted | Removal::Foreign => {
                    self.status = aurora_i18n::tr!("placer-history-changed").into();
                    continue;
                }
            }
            self.arrange_brush.removals.insert(id, job);
        }
    }

    /// Preview and commit use the same stamp seed. A stationary mouse paints
    /// once, and a fast physical movement is resampled in world metres.
    fn draft_brush_point(&mut self, world: &World, scene: &Scene, hit: SurfaceHit, mode: SurfaceMode, down: bool) {
        if !self.draft_context_matches(world) || Self::region_at(world, hit.point).map(|(r, _)| r) != world.main_region {
            self.brush_blocked();
            return;
        }
        let brush = &mut self.arrange_brush;
        let stamp_step = brush.spacing.max(0.15);
        if brush.avoid_crowding
            && brush
                .crowding
                .sync(world, scene, self.draft_book.as_ref().unwrap(), brush.spacing, down)
        {
            brush.hover = None;
        }
        if down {
            brush.group = Uuid::new_v4();
            brush.painted = 0;
            brush.drawing = true;
            brush.last = None;
            brush.dots.clear();
            brush.hover = None;
        }
        let mut centers = Vec::new();
        if brush.drawing {
            if let Some(last) = brush.last {
                let delta = hit.point - last;
                let count = ((delta.length() / stamp_step).floor() as usize).min(LIMIT);
                if count == 0 {
                    return;
                }
                let direction = delta.normalize_or_zero();
                centers.extend((1..=count).map(|i| last + direction * (stamp_step * i as f32)));
            } else {
                centers.push(hit.point);
            }
        } else {
            let key = (
                hit.point,
                hit.normal,
                brush.seed,
                brush.radius,
                brush.spacing,
                brush.density,
                brush.height,
                brush.avoid_crowding,
                brush.stable_ground,
                mode,
                self.object_placer
                    .layout_inputs(world, scene, brush.transform, self.object_info.revision),
            );
            if brush.hover == Some(key) {
                return;
            }
            brush.hover = Some(key);
            centers.push(hit.point);
        }
        let mut scatter_seed = brush.seed;
        let draw_seed = brush.seed;
        let mut hits: Vec<SurfaceHit> = Vec::new();
        for center in centers {
            for i in 0..brush.density {
                // The first sample is always the clicked spot, including at
                // the edge of a small mesh platform.
                let angle = unit(&mut scatter_seed) * std::f32::consts::TAU;
                let radius = if i == 0 {
                    0.
                } else {
                    brush.radius * unit(&mut scatter_seed).sqrt()
                };
                let hint = center + Vec3::new(angle.cos(), angle.sin(), 0.) * radius;
                if let Some(h) = brush.surfaces.below(world, scene, hint, mode.exact(), &brush.excluded)
                    && (!brush.stable_ground || same_brush_surface(hit, h))
                    && Self::region_at(world, h.point).map(|(r, _)| r) == world.main_region
                    && world.rlva_can_place_at(h.point)
                    && brush
                        .dots
                        .iter()
                        .chain(hits.iter().map(|h| &h.point))
                        .all(|old| old.truncate().distance_squared(h.point.truncate()) >= brush.spacing.powi(2))
                {
                    hits.push(h);
                }
            }
            if brush.drawing {
                brush.last = Some(center);
            }
        }
        let group = brush.group;
        let start = brush.painted;
        let drawing = brush.drawing;
        let height = brush.height;
        let follow = self.object_placer.follow_slope;
        let shifted: Vec<_> = hits
            .iter()
            .map(|h| SurfaceHit {
                point: h.point + if follow { h.normal.normalize_or(Vec3::Z) } else { Vec3::Z } * height,
                ..*h
            })
            .collect();
        let mut accepted = Vec::with_capacity(hits.len());
        let mut entries = self.draft_at_hits(world, scene, &shifted, draw_seed, start, None, false, Some(&mut accepted));
        let b = &self.arrange_brush;
        let mut added = Vec::new();
        if b.avoid_crowding {
            (entries, accepted) = entries
                .into_iter()
                .zip(accepted)
                .filter(|(e, _)| b.crowding.permit(world, scene, e))
                .unzip();
            if drawing {
                added = crowding::Crowding::positions(world, scene, &entries);
            }
        }
        let count = entries.len();
        self.set_draft_aims(world, entries);
        if drawing && self.save_draft_aims(world, Some(group)) {
            let b = &mut self.arrange_brush;
            if b.avoid_crowding {
                b.crowding.extend(self.draft_book.as_ref().unwrap(), &added);
            }
            b.seed = scatter_seed;
            b.painted += count;
            b.dots.extend(accepted.into_iter().map(|i| hits[i].point));
            if b.dots.len() > LIMIT * 4 {
                b.dots.drain(..b.dots.len() - LIMIT * 4);
            }
        }
    }

    pub(super) fn brush_draw(&self, p: &Painter3d, world: &World, size: f32) {
        let b = &self.arrange_brush;
        if let Some(hit) = b.cursor {
            let (u, v) = if !b.erasing && hit.normal.z > 0.1 {
                // Paint scatters a horizontal disk and drops each sample onto
                // support. Keep its projected XY radius even on a steep bank.
                let n = hit.normal;
                (Vec3::new(1., 0., -n.x / n.z) * b.radius, Vec3::new(0., 1., -n.y / n.z) * b.radius)
            } else {
                // The eraser measures distance in the actual contact plane.
                let u = hit.normal.any_orthonormal_vector() * b.radius;
                (u, hit.normal.cross(u))
            };
            let color = if b.erasing { p.pal.danger } else { p.pal.ink };
            let segments = ((b.radius * std::f32::consts::TAU / 0.6).ceil() as usize).clamp(48, 160);
            let vertex = |i| {
                let (sn, cs) = (i as f32 * std::f32::consts::TAU / segments as f32).sin_cos();
                let hint = hit.point + u * cs + v * sn;
                if hit.target.is_none()
                    && let Some(ground) = super::placer_surface::terrain(world, hint)
                {
                    ground.point
                } else {
                    hint
                }
            };
            let mut last = vertex(0);
            for i in 1..=segments {
                let next = vertex(i);
                p.line_cased(last, next, color, 2.5 * size);
                last = next;
            }
        }
        b.draw_adjustment(p, self.object_placer.follow_slope);
        if self.draft_inventory_input() {
            return;
        }
        for point in &b.dots {
            p.square(*point + Vec3::Z * 0.04, 5., p.pal.success, egui::Stroke::NONE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arrange_brush_maintains_spacing_and_caps_a_draft_on_the_picked_terrain() {
        let (world, scene, _, _) = crate::build::placement_group::tests::fixture(1);
        let mut brush = Brush {
            radius: 4.,
            spacing: 1.2,
            density: 16,
            ..Default::default()
        };
        for n in 0..24 {
            let hit = SurfaceHit {
                point: Vec3::new(122. + n as f32 * 1.5, 70., 0.),
                normal: Vec3::Z,
                target: None,
            };
            brush.stamp(&world, &scene, hit, SurfaceMode::Terrain);
        }
        assert_eq!(brush.dots.len(), LIMIT);
        for (i, p) in brush.dots.iter().enumerate() {
            assert!((p.z - (p.x - 96.) * 0.25).abs() < 0.002);
            assert!(brush.dots[..i].iter().all(|old| old.truncate().distance(p.truncate()) >= 1.1999));
        }
        brush.clear();
        assert!(brush.dots.is_empty());
    }
}

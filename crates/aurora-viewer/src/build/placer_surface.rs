//! Asset Placement surfaces and parcel accounting. The local ray follows the
//! cursor on every frame. A bounded stream of independent bridge samples
//! confirms which candidate belongs to the region's baked navigation mesh.
use super::BuildTool;
use crate::scene::picking::SupportPick;
use crate::world::land::PrimUsage;
use crate::{scene::Scene, world::World};
use aurora_net::{ParcelInfo, RegionHandle, build::BuildCmd};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SurfaceMode {
    Navmesh,
    Scene,
    Terrain,
    #[default]
    Stable,
}

impl SurfaceMode {
    pub(super) fn scene(self) -> bool {
        matches!(self, Self::Scene | Self::Stable)
    }
    /// Inventory placement verifies support after choosing the actual asset and
    /// its scale. Keep the visible contact until that test, including on a rail.
    pub(in crate::build) fn exact(self) -> Self {
        if self == Self::Stable { Self::Scene } else { self }
    }

    fn pick_policy(self) -> SupportPick {
        if self == Self::Stable {
            SupportPick::Stable
        } else {
            SupportPick::Exact
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SurfaceHit {
    /// Contact and support normal in the viewer's coordinate frame.
    pub point: Vec3,
    pub normal: Vec3,
    pub target: Option<usize>,
}

// Find supports around the pointed level. A distant skybox must never
// intercept a deck, and a roof well above a resident stays out of range.
const LAYER_RANGE: f32 = 4.0;
// One in-flight bridge sample. Mouse movement never restarts its timer.
const NAV_INTERVAL: Duration = Duration::from_millis(200);
const NAV_EXACT_RADIUS: f32 = 0.035;
const NAV_HISTORY: usize = 32;
const NAV_TTL: Duration = Duration::from_secs(5);
const NAV_TIMEOUT: Duration = Duration::from_secs(5);

pub(super) fn terrain(world: &World, at: Vec3) -> Option<SurfaceHit> {
    let (region, off) = BuildTool::region_at(world, at)?;
    let map = &world.regions.get(&region)?.heightmap;
    if map.size_x < 2 || map.size_y < 2 {
        return None;
    }
    let x = at.x - off.x;
    let y = at.y - off.y;
    let (i, j) = (x.floor() as u32, y.floor() as u32);
    let vertex = |ix: u32, iy: u32| {
        if ix < map.size_x && iy < map.size_y {
            return map.received_height(ix, iy);
        }
        // The mesh extends to the region boundary. Its final vertex borrows
        // the neighbour's received edge height or repeats the last local one.
        let point = off + Vec3::new(ix as f32, iy as f32, 0.);
        BuildTool::region_at(world, point)
            .and_then(|(handle, origin)| {
                world.regions[&handle]
                    .heightmap
                    .received_height((point.x - origin.x) as u32, (point.y - origin.y) as u32)
            })
            .or_else(|| map.received_height(ix.min(map.size_x - 1), iy.min(map.size_y - 1)))
    };
    // Match world::terrain::build_chunk's A-B-D and A-D-C triangles. A
    // bilinear saddle can be visually separated from either rendered face.
    let a = vertex(i, j)?;
    let d = vertex(i + 1, j + 1)?;
    let fx = x.fract();
    let fy = y.fract();
    let (dx, dy) = if fx >= fy {
        let b = vertex(i + 1, j)?;
        (b - a, d - b)
    } else {
        let c = vertex(i, j + 1)?;
        (d - c, c - a)
    };
    let z = a + fx * dx + fy * dy;
    let normal = Vec3::new(-dx, -dy, 1.).try_normalize()?;
    z.is_finite().then_some(SurfaceHit {
        point: Vec3::new(at.x, at.y, z),
        normal,
        target: None,
    })
}

fn ground_ray(world: &World, ray: (Vec3, Vec3), far: f32) -> Option<SurfaceHit> {
    let mut previous = 0.;
    let mut distance = 0.25_f32.min(far);
    loop {
        let p = ray.0 + ray.1 * distance;
        if terrain(world, p).is_some_and(|hit| p.z <= hit.point.z) {
            let (mut lo, mut hi) = (previous, distance);
            for _ in 0..12 {
                let mid = (lo + hi) * 0.5;
                let at = ray.0 + ray.1 * mid;
                if terrain(world, at).is_some_and(|s| at.z <= s.point.z) {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            return terrain(world, ray.0 + ray.1 * hi);
        }
        if distance >= far {
            return None;
        }
        previous = distance;
        distance = (distance + 1.).min(far);
    }
}

/// Reuse the click ray and material mask cache for all roots of a local move.
/// Every selected prim is excluded before testing its triangles.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct StagedRoots(pub(super) [Option<usize>; super::object_placer::MAX_CACHE_SAMPLES + 1]);

impl StagedRoots {
    fn contains_member(&self, world: &World, index: usize) -> bool {
        self.0[0].is_some() && self.0.contains(&Some(world.objects.linkset_root(index)))
    }
}

#[derive(Debug, Default)]
pub(super) struct GroupSurfaces {
    // Refreshed from the receipt UUID before Arrange picks. The temporary
    // cache sample must not become a supporting surface of the local draft.
    pub(super) sample_roots: StagedRoots,
    candidates: Vec<usize>,
    masks: crate::scene::picking::PlacementMasks,
}

pub(in crate::build) struct SupportAsset {
    pub root_on_surface: Vec3,
    pub item: Uuid,
    pub rotation: glam::Quat,
    pub scale: Vec3,
    pub authored: glam::Quat,
    pub size: Vec3,
}

impl GroupSurfaces {
    pub(super) fn aim(
        &mut self,
        world: &World,
        scene: &Scene,
        ray: (Vec3, Vec3),
        far: f32,
        mode: SurfaceMode,
        excluded: &std::collections::HashSet<usize>,
    ) -> Option<SurfaceHit> {
        if !ray.0.is_finite() || !far.is_finite() || far <= 0.0 || mode == SurfaceMode::Navmesh {
            return None;
        }
        let ray = (ray.0, ray.1.try_normalize()?);
        let mut nearest = far.min(512.);
        let mut front = None;
        if mode.scene() {
            scene.placer_faces_excluding(
                world,
                ray,
                nearest,
                mode.pick_policy(),
                &mut self.candidates,
                |idx| excluded.contains(&idx) || self.sample_roots.contains_member(world, idx),
                &mut self.masks,
                |idx, t, normal| {
                    if t < nearest || (t == nearest && front.is_none_or(|old: SurfaceHit| Some(idx) < old.target)) {
                        nearest = t;
                        front = Some(SurfaceHit {
                            point: ray.0 + ray.1 * t,
                            normal,
                            target: Some(idx),
                        });
                    }
                },
            );
        }
        ground_ray(world, ray, nearest).or(front)
    }

    pub(in crate::build) fn supports_asset(
        &mut self,
        world: &World,
        scene: &Scene,
        hit: SurfaceHit,
        shape: SupportAsset,
        max_slope: f32,
    ) -> bool {
        let SupportAsset {
            root_on_surface,
            item,
            rotation,
            scale,
            authored,
            size,
        } = shape;
        let mut hit = hit;
        let axes = if let Some((lo, hi)) = scene.arrange_base_bounds(world, item) {
            // Inset from the outline to tolerate a deliberate small overhang.
            let n = hit.normal.normalize_or(Vec3::Z);
            let center = root_on_surface + rotation * ((authored.inverse() * ((lo + hi) * 0.5)) * scale);
            hit.point = center - n * (center - hit.point).dot(n);
            let half = (hi - lo) * 0.4;
            [Vec3::X * half.x.max(0.015), Vec3::Y * half.y.max(0.015)].map(|v| rotation * ((authored.inverse() * v) * scale))
        } else {
            // A source without mesh data uses the inner part of its measured
            // dimensions until the actual base is available to the renderer.
            [rotation * Vec3::X * size.x * 0.30, rotation * Vec3::Y * size.y * 0.30]
        };
        self.supports_base(world, scene, hit, axes, max_slope)
    }

    /// Probe around the base of this copy in a narrow slab about the picked
    /// plane. Nearby coplanar prims may share support across a mesh seam.
    pub(in crate::build) fn supports_base(
        &mut self,
        world: &World,
        scene: &Scene,
        hit: SurfaceHit,
        axes: [Vec3; 2],
        max_slope: f32,
    ) -> bool {
        let n = hit.normal.normalize_or_zero();
        let min_z = max_slope.clamp(0., 90.).to_radians().cos().max(0.0);
        if n.z <= 0.0001 || n.z + 1e-6 < min_z {
            return false;
        }
        let tolerance = 0.12;
        for axis in axes {
            // Project the inset radius onto the plane. A measured contact patch
            // can be very slim (trunk, pole), so preserve its actual width.
            let tangent = Vec3::new(axis.x, axis.y, -(axis.x * n.x + axis.y * n.y) / n.z);
            for sign in [-1., 1.] {
                let expected = hit.point + sign * tangent;
                let accepted = |point: Vec3, normal: Vec3| {
                    (point - expected).dot(n).abs() <= tolerance && normal.z + 1e-6 >= min_z && normal.dot(n) >= 0.8
                };
                if terrain(world, expected).is_some_and(|h| accepted(h.point, h.normal)) {
                    continue;
                }
                if hit.target.is_none() {
                    return false;
                }
                let ray = (expected + n * tolerance, -n);
                let mut supported = false;
                scene.placer_faces_excluding(
                    world,
                    ray,
                    2. * tolerance,
                    SupportPick::Exact,
                    &mut self.candidates,
                    |idx| self.sample_roots.contains_member(world, idx),
                    &mut self.masks,
                    |_, t, normal| supported |= accepted(ray.0 + ray.1 * t, normal),
                );
                if !supported {
                    return false;
                }
            }
        }
        true
    }

    /// One direct heightmap sample; the optional shorter downward cast tests
    /// rendered objects around the predicted supporting elevation.
    pub(super) fn below(
        &mut self,
        world: &World,
        scene: &Scene,
        foot: Vec3,
        mode: SurfaceMode,
        excluded: &std::collections::HashSet<usize>,
    ) -> Option<SurfaceHit> {
        let ground = terrain(world, foot);
        if mode == SurfaceMode::Terrain {
            return ground;
        }
        if !mode.scene() {
            return None;
        }
        // Choose the level nearest the predicted feet. A ceiling above an
        // existing group must not become its floor. If a roof was met overhead,
        // one extra ray from foot level can see a lower floor of the same mesh.
        let mut best = ground;
        let mut overhead = false;
        for rise in [LAYER_RANGE, 0.01] {
            let top = foot + Vec3::Z * rise;
            scene.placer_faces_excluding(
                world,
                (top, Vec3::NEG_Z),
                512.,
                mode.pick_policy(),
                &mut self.candidates,
                |idx| excluded.contains(&idx) || self.sample_roots.contains_member(world, idx),
                &mut self.masks,
                |idx, t, normal| {
                    if normal.z <= 0.1 {
                        return;
                    }
                    let point = top - Vec3::Z * t;
                    overhead |= point.z > foot.z + 0.01;
                    let candidate = SurfaceHit {
                        point,
                        normal,
                        target: Some(idx),
                    };
                    if nearest_level(foot.z, best, candidate) {
                        best = Some(candidate)
                    }
                },
            );
            if !overhead {
                break;
            }
        }
        best
    }
}

fn nearest_level(z: f32, best: Option<SurfaceHit>, next: SurfaceHit) -> bool {
    best.is_none_or(|old| {
        let a = (next.point.z - z).abs();
        let b = (old.point.z - z).abs();
        a < b || a == b && (next.point.z < old.point.z || next.point.z == old.point.z && next.target < old.target)
    })
}

fn layers(
    world: &World,
    scene: &Scene,
    ray: (Vec3, Vec3),
    far: f32,
    candidates: &mut Vec<usize>,
    hits: &mut Vec<SurfaceHit>,
    mode: SurfaceMode,
    excluded: StagedRoots,
    masks: &mut crate::scene::picking::PlacementMasks,
) {
    hits.clear();
    // The hovering copy and every prim in its linkset must be transparent to
    // both rays. Otherwise the surface moves upward as the pointer catches
    // the asset it is already moving.
    let mut nearest = far;
    let mut anchor = None;
    scene.placer_faces_excluding(
        world,
        ray,
        far,
        mode.pick_policy(),
        candidates,
        |idx| excluded.contains_member(world, idx),
        masks,
        |idx, t, normal| {
            if t < nearest || (t == nearest && anchor.is_none_or(|hit: SurfaceHit| Some(idx) < hit.target)) {
                nearest = t;
                anchor = Some(SurfaceHit {
                    point: ray.0 + ray.1 * t,
                    normal,
                    target: Some(idx),
                });
            }
        },
    );
    let Some(aimed) = ground_ray(world, ray, nearest).or(anchor) else {
        return;
    };
    if mode != SurfaceMode::Navmesh {
        hits.push(aimed);
        return;
    }
    let at = aimed.point;
    let start = at + Vec3::Z * LAYER_RANGE;
    scene.placer_faces_excluding(
        world,
        (start, Vec3::NEG_Z),
        LAYER_RANGE * 2.,
        SupportPick::Layers,
        candidates,
        |idx| excluded.contains_member(world, idx),
        masks,
        |idx, t, normal| {
            if let Some(normal) = normal.try_normalize()
                && normal.z > 0.1
            {
                hits.push(SurfaceHit {
                    point: start - Vec3::Z * t,
                    normal,
                    target: Some(idx),
                });
            }
        },
    );
    if let Some(ground) = terrain(world, at)
        && (ground.point.z - at.z).abs() <= LAYER_RANGE
    {
        hits.push(ground);
    }
    hits.sort_unstable_by(|a, b| b.point.z.total_cmp(&a.point.z).then_with(|| a.target.cmp(&b.target)));
    hits.dedup_by(|a, b| (a.point.z - b.point.z).abs() < 0.025);
}

#[derive(Debug)]
struct Probe {
    region: RegionHandle,
    origin: Vec3,
    extent: [f32; 2],
    layers: Vec<SurfaceHit>,
    index: usize,
    pending: Option<(Uuid, Instant)>,
    outgoing: Option<(RegionHandle, Uuid, Vec3)>,
    accepted: Option<(SurfaceHit, Instant)>,
    failed: Option<Instant>,
}

impl Probe {
    fn distance(&self, region: RegionHandle, origin: Vec3, top: SurfaceHit) -> Option<f32> {
        let old = self.layers.first()?;
        let delta = top.point - old.point;
        (self.region == region
            && self.origin == origin
            && old.target == top.target
            && old.normal.dot(top.normal) > 0.94
            && delta.dot(old.normal).abs() < 0.45)
            .then(|| delta.length_squared())
    }

    fn answer(&mut self, token: Uuid, point: Option<Vec3>, now: Instant) {
        let Some((expected, sent)) = self.pending else { return };
        if expected != token {
            return;
        }
        self.pending = None;
        if now.saturating_duration_since(sent) >= NAV_TIMEOUT {
            self.outgoing = None;
            self.failed = Some(now);
            return;
        }
        let Some(&layer) = self.layers.get(self.index) else { return };
        if let Some(local) = point.filter(|p| p.is_finite() && p.x >= 0. && p.y >= 0. && p.x < self.extent[0] && p.y < self.extent[1]) {
            let delta = local - (layer.point - self.origin);
            // Reject a nearest point snapped onto a wall beside the cursor,
            // a neighbouring deck, or too far from the aimed support.
            // Use the returned XY for the actual parcel check.
            if delta.truncate().length_squared() <= 0.20_f32.powi(2) && delta.z.abs() <= 0.45 {
                self.accepted = Some((
                    SurfaceHit {
                        point: local + self.origin,
                        ..layer
                    },
                    now,
                ));
                return;
            }
        }
        self.index += 1;
        if self.index == self.layers.len() {
            self.failed = Some(now);
        }
    }
}

// Build costs and land use [1000,2000) and [2000,3000). An increasing,
// disjoint sequence also rejects late replies after leaving an old target.
pub(super) const PLACER_PARCEL_SEQ: i32 = aurora_net::build::BUILD_PARCEL_SEQ + 2000;
const PARCEL_THROTTLE: Duration = Duration::from_millis(300);
const PARCEL_REFRESH: Duration = Duration::from_secs(3);
const PARCEL_TTL: Duration = Duration::from_secs(6);

/// Requests issued in one frame can share a sample time. Their replies have
/// no trustworthy ordering, so retain both conservative bounds until a
/// strictly newer observation can replace them, including a lower total.
pub(in crate::build) fn merge_pool_usage(current: (PrimUsage, Instant), next: (PrimUsage, Instant)) -> (PrimUsage, Instant) {
    match next.1.cmp(&current.1) {
        std::cmp::Ordering::Greater => next,
        std::cmp::Ordering::Less => current,
        std::cmp::Ordering::Equal => (
            PrimUsage {
                used: current.0.used.max(next.0.used),
                max: current.0.max.min(next.0.max),
            },
            current.1,
        ),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cell {
    region: RegionHandle,
    x: u32,
    y: u32,
    columns: u32,
}

impl Cell {
    fn at(world: &World, p: Vec3) -> Option<Self> {
        let (region, off) = BuildTool::region_at(world, p)?;
        let map = &world.regions.get(&region)?.heightmap;
        let local = (p - off) / 4.;
        Some(Self {
            region,
            x: local.x.floor() as u32,
            y: local.y.floor() as u32,
            columns: map.size_x.div_ceil(4),
        })
    }

    fn bit(self, bitmap: &[u8]) -> bool {
        let n = (u64::from(self.y) * u64::from(self.columns) + u64::from(self.x)) as usize;
        bitmap.get(n / 8).is_some_and(|b| b & (1 << (n % 8)) != 0)
    }
}

#[derive(Debug)]
struct Report {
    requested: Cell,
    info: Arc<ParcelInfo>,
    at: Instant,
    /// When the acknowledged query was sent (late samples may arrive after a reservation expires).
    sampled: Instant,
}

impl Report {
    fn pool(&self) -> (RegionHandle, Uuid, i32) {
        // SimWideTotalPrims is shared by parcels belonging to the same owner on this region.
        let owner = self.info.owner_id;
        (self.requested.region, owner, if owner.is_nil() { self.info.local_id } else { 0 })
    }

    fn covers(&self, cell: Cell) -> bool {
        if self.requested.region != cell.region || self.requested.columns != cell.columns {
            return false;
        }
        if self.requested == cell || cell.bit(&self.info.bitmap) {
            return true;
        }
        // Some grids omit Bitmap. Only an area equal to the entire
        // grid-aligned bounding rectangle proves that it has no holes.
        let lo = self.info.aabb_min.truncate() / 4.0;
        let hi = self.info.aabb_max.truncate() / 4.0;
        let extent = hi - lo;
        if !self.info.bitmap.is_empty()
            || !lo.is_finite()
            || !hi.is_finite()
            || !lo.cmpge(glam::Vec2::ZERO).all()
            || lo.floor() != lo
            || hi.floor() != hi
            || extent.min_element() <= 0.0
            || self.info.area <= 0
            || f64::from(self.info.area) != f64::from(extent.x) * f64::from(extent.y) * 16.0
        {
            return false;
        }
        let inside = |c: Cell| {
            let xy = glam::vec2(c.x as f32, c.y as f32);
            xy.cmpge(lo).all() && xy.cmplt(hi).all()
        };
        inside(self.requested) && inside(cell)
    }
}

#[derive(Debug, Default)]
pub struct ParcelBudget {
    requested: Option<(i32, Cell, Instant)>,
    target: Option<Cell>,
    report: Option<Report>,
    /// A rez, size change or removal requires newer counters. The previous
    /// parcel's bitmap and last reported figures still describe the display.
    dirty: bool,
    // A measured Make Live copy already reserves its full peak LI locally.
    // Refresh its parcel in the background, retaining narrowly fresh admission.
    reserved_refresh: bool,
    region_limit: Option<i32>,
    /// Minimum usage already committed locally while simulator parcel counters catch up.
    floors: HashMap<(RegionHandle, Uuid, i32), (i32, Instant)>,
    /// Review-only observations survive a floor being reconciled or the pointer
    /// moving to another owner's pool. Admission still uses the current report.
    recent_usage: HashMap<(RegionHandle, Uuid, i32), (PrimUsage, Instant)>,
    last_send: Option<Instant>,
    sequence: i32,
    probe: Option<Probe>,
    probe_layers: Vec<SurfaceHit>,
    placement_masks: crate::scene::picking::PlacementMasks,
    nav_history: std::collections::VecDeque<Probe>,
    nav_anchor: Option<SurfaceHit>,
    nav_predicted: bool,
    nav_rejected: bool,
    last_probe_send: Option<Instant>,
    outside_bridge_region: bool,
}

impl ParcelBudget {
    /// Pick the visible surface. Navmesh returns a provisional contact between
    /// simulator samples. Only surface_confirmed() authorizes an exact drop.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn pick(
        &mut self,
        world: &World,
        scene: &Scene,
        ray: (Vec3, Vec3),
        far: f32,
        mode: SurfaceMode,
        candidates: &mut Vec<usize>,
        now: Instant,
        excluded: StagedRoots,
    ) -> Option<SurfaceHit> {
        if !far.is_finite() || far <= 0. || !ray.0.is_finite() || !ray.1.is_finite() {
            self.leave_surface();
            return None;
        }
        let Some(direction) = ray.1.try_normalize() else {
            self.leave_surface();
            return None;
        };
        let ray = (ray.0, direction);
        // A long camera far plane must not turn this into a kilometre-scale
        // terrain march at frame rate. This is an interactive edit tool.
        let far = far.min(512.);
        if mode != SurfaceMode::Navmesh {
            self.leave_surface();
        }
        if mode == SurfaceMode::Terrain {
            return ground_ray(world, ray, far);
        }
        layers(
            world,
            scene,
            ray,
            far,
            candidates,
            &mut self.probe_layers,
            mode,
            excluded,
            &mut self.placement_masks,
        );
        let Some(&highest) = self.probe_layers.first() else {
            self.leave_surface();
            return None;
        };
        if mode.scene() {
            return Some(highest);
        }
        let (region, origin) = BuildTool::region_at(world, highest.point)?;
        self.outside_bridge_region = world.main_region != Some(region);
        if self.outside_bridge_region {
            self.probe = None;
            return None;
        }
        let map = &world.regions.get(&region)?.heightmap;
        self.sample_nav(region, origin, [map.size_x as f32, map.size_y as f32], now)
    }

    fn sample_nav(&mut self, region: RegionHandle, origin: Vec3, extent: [f32; 2], now: Instant) -> Option<SurfaceHit> {
        let top = *self.probe_layers.first()?;
        self.nav_anchor = None;
        self.nav_predicted = true;
        self.nav_rejected = false;
        if let Some(probe) = self.probe.as_mut()
            && probe.pending.is_some_and(|(_, t)| now.saturating_duration_since(t) >= NAV_TIMEOUT)
        {
            probe.pending = None;
            probe.failed = Some(now);
        }
        if self.probe.as_ref().is_some_and(|p| p.region != region || p.origin != origin) {
            self.probe = None;
        }
        if self.probe.as_ref().is_some_and(|p| p.accepted.is_some() || p.failed.is_some()) {
            let completed = self.probe.take().unwrap();
            if self.nav_history.len() == NAV_HISTORY {
                self.nav_history.pop_front();
            }
            self.nav_history.push_back(completed);
        }
        self.nav_history.retain(|p| {
            p.accepted
                .map(|(_, t)| t)
                .or(p.failed)
                .is_some_and(|t| now.saturating_duration_since(t) < NAV_TTL)
        });
        // A nearby accepted sample tells us which local layer to follow while
        // moving. A reply from an earlier aim never snaps the cursor back there.
        let mut predicted = top;
        let mut best = 32.0_f32.powi(2);
        for probe in self.nav_history.iter().rev() {
            let Some(d) = probe.distance(region, origin, top) else { continue };
            if d <= NAV_EXACT_RADIUS.powi(2) {
                // A new/deleted deck at the same XY invalidates the old answer,
                // including a cached "no walkable layer" result.
                if probe.layers.len() != self.probe_layers.len()
                    || !probe.layers.iter().zip(&self.probe_layers).all(|(old, current)| {
                        old.target == current.target
                            && old.normal.dot(current.normal) > 0.98
                            && old.point.distance_squared(current.point) < 0.075_f32.powi(2)
                    })
                {
                    continue;
                }
                if let Some((hit, _)) = probe.accepted {
                    self.nav_anchor = Some(hit);
                    self.nav_predicted = false;
                    return Some(hit);
                }
                self.nav_rejected = true;
                return None;
            }
            if d >= best {
                continue;
            }
            if let Some((hit, _)) = probe.accepted {
                let Some(old) = probe.layers.get(probe.index) else { continue };
                // On a multi-storey mesh one object contains several layers.
                // Match the old layer's plane, including its slope, as well as
                // the object's identity before using the vertical correction.
                let Some(current) = self.probe_layers.iter().find(|h| {
                    h.target == old.target && h.normal.dot(old.normal) > 0.94 && (h.point - old.point).dot(old.normal).abs() < 0.45
                }) else {
                    continue;
                };
                best = d;
                self.nav_anchor = Some(hit);
                predicted = SurfaceHit {
                    point: current.point + Vec3::Z * (hit.point.z - old.point.z),
                    ..*current
                };
            }
        }
        if self
            .last_probe_send
            .is_none_or(|t| now.saturating_duration_since(t) >= NAV_INTERVAL)
        {
            // Capture the newest ray on the frame we actually send. Never
            // overwrite geometry associated with an outstanding token.
            let probe = self.probe.get_or_insert_with(|| Probe {
                region,
                origin,
                extent,
                layers: self.probe_layers.clone(),
                index: 0,
                pending: None,
                outgoing: None,
                accepted: None,
                failed: None,
            });
            if probe.pending.is_none()
                && let Some(layer) = probe.layers.get(probe.index)
            {
                let token = Uuid::new_v4();
                probe.pending = Some((token, now));
                probe.outgoing = Some((region, token, layer.point - origin));
                self.last_probe_send = Some(now);
            }
        }
        Some(predicted)
    }

    pub(crate) fn surface_confirmed(&self) -> bool {
        !self.nav_predicted && !self.outside_bridge_region && !self.nav_rejected
    }

    pub(crate) fn confirmed_surface(&self) -> Option<SurfaceHit> {
        self.nav_anchor
    }

    pub(crate) fn surface_rejected(&self) -> bool {
        self.nav_rejected || self.outside_bridge_region
    }

    pub fn leave_surface(&mut self) {
        self.probe = None;
        self.nav_history.clear();
        self.nav_anchor = None;
        self.nav_rejected = false;
        self.nav_predicted = false;
        self.outside_bridge_region = false;
    }

    pub fn nav_status(&self) -> Option<&'static str> {
        if self.outside_bridge_region {
            Some(aurora_i18n::tr!("placer-nav-same-region"))
        } else if self.nav_rejected {
            Some(aurora_i18n::tr!("placer-nav-unavailable"))
        } else if self.nav_predicted && self.nav_anchor.is_none() {
            Some(aurora_i18n::tr!("placer-nav-checking"))
        } else {
            None
        }
    }

    // Reuse a parcel query already on the wire when only its age is at issue.
    pub(super) fn await_refresh(&mut self) {
        self.dirty = true;
    }

    pub fn invalidate(&mut self) {
        self.dirty = true;
        self.requested = None;
    }

    /// Refresh counters at the *root*, after surface offsets/adjustments.
    /// Superseded responses never authorize a rez on a different parcel.
    pub fn track(&mut self, world: &World, root: Option<Vec3>, now: Instant) -> Option<BuildCmd> {
        self.target = root.and_then(|p| Cell::at(world, p));
        self.region_limit = self.target.and_then(|cell| {
            let max = world.regions.get(&cell.region)?.max_tasks;
            (max > 0).then_some(i32::try_from(max).unwrap_or(i32::MAX))
        });
        let cell = self.target?;
        self.track_cell(cell, now)
    }

    fn track_cell(&mut self, cell: Cell, now: Instant) -> Option<BuildCmd> {
        let report = self.report.as_ref();
        if !self.dirty
            && !self.reserved_refresh
            && report.is_some_and(|r| r.covers(cell) && now.saturating_duration_since(r.at) < PARCEL_REFRESH)
        {
            return None;
        }
        // While sliding across unknown cells, let the outstanding parcel
        // reply supply its bitmap. Replacing the query every time the mouse
        // crosses a 4 m cell can starve every reply on a slow circuit.
        if self.requested.is_some_and(|(_, pending, sent)| {
            let outside = report.is_some_and(|r| !r.info.bitmap.is_empty() && r.covers(pending) && !r.covers(cell));
            pending.region == cell.region && !outside && now.saturating_duration_since(sent) < PARCEL_REFRESH
        }) || self.last_send.is_some_and(|at| now.saturating_duration_since(at) < PARCEL_THROTTLE)
        {
            return None;
        }
        self.sequence = self
            .sequence
            .checked_add(1)
            .filter(|next| *next < super::draft_parcels::FIRST_SEQUENCE)
            .unwrap_or(PLACER_PARCEL_SEQ)
            .max(PLACER_PARCEL_SEQ);
        self.last_send = Some(now);
        self.requested = Some((self.sequence, cell, now));
        let (x, y) = (cell.x as f32 * 4., cell.y as f32 * 4.);
        Some(BuildCmd::ParcelRequest {
            handle: cell.region,
            sequence: self.sequence,
            snap: true,
            west: x + 1.,
            south: y + 1.,
            east: x + 3.,
            north: y + 3.,
        })
    }

    pub(super) fn reply(&mut self, region: RegionHandle, sequence: i32, parcel: Arc<ParcelInfo>, now: Instant) {
        let Some((expected, cell, sent)) = self.requested else { return };
        if sequence != expected || cell.region != region {
            return;
        }
        self.requested = None;
        if now.saturating_duration_since(sent) >= PARCEL_TTL
            || parcel.request_result != aurora_net::land::PARCEL_RESULT_SUCCESS
            || parcel.local_id < 0
            || parcel.sim_max_prims <= 0
            || parcel.sim_total_prims < 0
            || (!parcel.bitmap.is_empty() && !cell.bit(&parcel.bitmap))
        {
            self.report = None;
            return;
        }
        let report = Report {
            requested: cell,
            info: parcel,
            at: now,
            sampled: sent,
        };
        if self
            .floors
            .get(&report.pool())
            .is_some_and(|&(minimum, until)| report.info.sim_total_prims >= minimum || report.sampled >= until)
        {
            self.floors.remove(&report.pool());
        }
        self.recent_usage
            .retain(|_, (_, sampled)| now.saturating_duration_since(*sampled) < Duration::from_secs(30));
        let usage = (PrimUsage::of(&report.info, 0), report.sampled);
        self.recent_usage
            .entry(report.pool())
            .and_modify(|old| *old = merge_pool_usage(*old, usage))
            .or_insert(usage);
        self.report = Some(report);
        self.dirty = false;
        self.reserved_refresh = false;
    }

    /// Apply the viewer's normal land build rules to the destination.
    /// If the simulator later revokes a right, the simulator still decides.
    pub fn rez_allowed(&self, world: &World, now: Instant) -> bool {
        self.build_right(world, now) == crate::world::land::BuildRight::Allowed
    }

    pub(super) fn build_right(&self, world: &World, now: Instant) -> crate::world::land::BuildRight {
        crate::world::land::BuildRight::of(
            self.current_report(now),
            &crate::world::land::AgentRights {
                id: world.agent_id,
                groups: &world.groups.groups,
                god: world.god_level > 0,
            },
        )
    }

    /// The Build preference selects the target parcel's group if the
    /// resident belongs to it, exactly as for inventory-object rez.
    pub fn rez_group(&self, world: &World, now: Instant, under_land: bool) -> Uuid {
        self.current_report(now)
            .filter(|_| under_land)
            .map(|p| p.group_id)
            .filter(|g| !g.is_nil() && world.groups.is_member(g))
            .unwrap_or(world.groups.active)
    }

    pub(super) fn owner_pool(&self, now: Instant) -> Option<(RegionHandle, Uuid, i32)> {
        self.current_report(now)?;
        Some(self.report.as_ref()?.pool())
    }

    pub(super) fn parcel_id(&self, now: Instant) -> Option<i32> {
        Some(self.current_report(now)?.local_id)
    }

    pub(super) fn entry_allowed(&self, world: &World, object_group: Uuid, now: Instant) -> bool {
        use aurora_net::parcel_flags::{ALLOW_ALL_OBJECT_ENTRY, ALLOW_GROUP_OBJECT_ENTRY};
        self.current_report(now).is_some_and(|p| {
            world.god_level > 0
                || p.owner_id == world.agent_id
                || p.flags & ALLOW_ALL_OBJECT_ENTRY != 0
                || (p.flags & ALLOW_GROUP_OBJECT_ENTRY != 0 && !object_group.is_nil() && object_group == p.group_id)
        })
    }

    fn current_report(&self, now: Instant) -> Option<&ParcelInfo> {
        let cell = self.target?;
        let r = self.report.as_ref()?;
        (r.covers(cell) && now.duration_since(r.at) < PARCEL_TTL).then_some(&r.info)
    }

    /// Whether the same fresh report covers the simulator-confirmed root.
    pub(super) fn contains(&self, world: &World, point: Vec3, now: Instant) -> Option<bool> {
        self.current_report(now)?;
        let cell = Cell::at(world, point)?;
        Some(self.report.as_ref()?.covers(cell))
    }
    // A fresh checked report immediately preceded a successful temporary
    // birth. Preparation owns its separate per-receipt LI reserve. Refresh in
    // the background and expire reuse at the same deadline as publication.
    pub(super) fn refresh_reserved_cache(&mut self) {
        self.dirty = false;
        self.reserved_refresh = true;
    }

    pub fn reading(&self, now: Instant) -> Option<(i32, i32)> {
        if self.dirty {
            return None;
        }
        let info = self.current_report(now)?;
        Some((info.sim_total_prims, info.sim_max_prims))
    }

    // The footer retains the last report while the pointer is over the panel.
    // A new world target can only display a report that covers that cell.
    fn display_report(&self) -> Option<&Report> {
        self.report.as_ref().filter(|r| self.target.is_none_or(|cell| r.covers(cell)))
    }

    /// The last reported figures stay visible while the simulator refreshes
    /// this parcel, including after a resize. Never use these for admission.
    pub(super) fn display_reading(&self) -> Option<(i32, i32)> {
        self.display_report().map(|r| (r.info.sim_total_prims, r.info.sim_max_prims))
    }

    pub(super) fn display_parcel(&self) -> Option<(i32, (RegionHandle, Uuid, i32))> {
        self.display_report().map(|r| (r.info.local_id, r.pool()))
    }

    /// A reservation is a minimum observed usage, never another charge to add
    /// to a simulator total that may already contain the same objects.
    pub(in crate::build) fn reserved_usage(&self, pool: (RegionHandle, Uuid, i32), observed: i32, sampled: Instant) -> i32 {
        self.floors
            .get(&pool)
            .filter(|(_, until)| sampled < *until)
            .map_or(observed, |(minimum, _)| observed.max(*minimum))
    }

    pub(in crate::build) fn observed_usage(&self, pool: (RegionHandle, Uuid, i32)) -> Option<(PrimUsage, Instant)> {
        self.recent_usage.get(&pool).copied()
    }

    /// A pure move of an object already on this parcel uses its existing
    /// capacity. It can continue during an accounting refresh. New rezzes
    /// and size increases use the stricter admission reading.
    pub(super) fn movement_budget(&self, now: Instant) -> Option<(i32, i32)> {
        let info = self.current_report(now)?;
        Some((
            info.sim_total_prims,
            self.region_limit.map_or(info.sim_max_prims, |limit| info.sim_max_prims.min(limit)),
        ))
    }

    /// Reserve the observed cost of our committed copy even when a fresh
    /// parcel reply still carries the old aggregate. Other residents can remove
    /// objects at any time, so a later query can legitimately report less.
    pub(super) fn record_commit(&mut self, minimum_used: i32, now: Instant) {
        let Some(report) = &self.report else { return };
        self.record_pool_commit(report.pool(), minimum_used, now);
    }

    pub(super) fn record_pool_commit(&mut self, pool: (RegionHandle, Uuid, i32), minimum_used: i32, now: Instant) {
        self.reserve_publication(pool, minimum_used, now);
        self.invalidate();
    }

    pub(super) fn reserve_publication(&mut self, pool: (RegionHandle, Uuid, i32), minimum_used: i32, now: Instant) {
        self.floors.retain(|_, (_, until)| *until > now);
        self.floors
            .entry(pool)
            .and_modify(|v| *v = (v.0.max(minimum_used), now + Duration::from_secs(15)))
            .or_insert((minimum_used, now + Duration::from_secs(15)));
        self.reserved_refresh = true;
    }

    pub(super) fn raise_reservation(&mut self, pool: (RegionHandle, Uuid, i32), extra: i32, now: Instant) {
        let floor = self.floors.get(&pool).map_or(0, |&(minimum, _)| minimum);
        let observed = self
            .report
            .as_ref()
            .filter(|r| r.pool() == pool)
            .map_or(0, |r| r.info.sim_total_prims);
        self.record_pool_commit(pool, floor.max(observed).saturating_add(extra), now);
    }

    pub(super) fn fresh_for_publication(&self, now: Instant) -> bool {
        self.reading(now).is_some()
            && self
                .report
                .as_ref()
                .is_some_and(|r| now.saturating_duration_since(r.sampled) < Duration::from_secs(1))
    }

    // A counted, unchanged-size birth can reuse the fresh authoritative
    // report requested after identity was known, if it leaves ample headroom.
    pub(super) fn observed_publication(
        &self,
        pool: (RegionHandle, Uuid, i32),
        parcel: i32,
        minimum: i32,
        identified: Instant,
        now: Instant,
    ) -> bool {
        let Some(report) = self.report.as_ref() else { return false };
        self.reading(now).is_some_and(|(used, _)| used >= minimum)
            && self
                .admission(now)
                .is_some_and(|(used, max)| max.saturating_sub(used) > super::object_placer::UNMEASURED_HEADROOM)
            && report.pool() == pool
            && report.info.local_id == parcel
            && report.sampled >= identified
    }

    /// A parcel bonus can advertise a larger pool than the host region can
    /// hold. The region capacity is one more ceiling, not a measurement of
    /// space consumed by other owners elsewhere on the simulator.
    pub fn admission(&self, now: Instant) -> Option<(i32, i32)> {
        if self.reserved_refresh && !self.fresh_for_publication(now) {
            return None;
        }
        let (used, allowance) = self.reading(now)?;
        let report = self.report.as_ref()?;
        let minimum = self
            .floors
            .get(&report.pool())
            .filter(|(_, until)| report.sampled < *until)
            .map_or(used, |(value, _)| used.max(*value));
        Some((minimum, self.region_limit.map_or(allowance, |max| allowance.min(max))))
    }
}

impl BuildTool {
    /// The app sends this through the authenticated bridge of this region only.
    pub fn take_placer_navquery(&mut self) -> Option<(RegionHandle, Uuid, Vec3)> {
        self.object_placer.parcel.probe.as_mut()?.outgoing.take()
    }

    pub fn on_placer_navpoint(&mut self, region: RegionHandle, token: Uuid, local: Option<Vec3>) {
        if let Some(probe) = self.object_placer.parcel.probe.as_mut()
            && probe.region == region
        {
            probe.answer(token, local, Instant::now());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn group_support_prefers_the_current_floor_to_an_overhead_roof() {
        fn level(z: f32, i: usize) -> SurfaceHit {
            SurfaceHit {
                point: Vec3::new(1., 2., z),
                normal: Vec3::Z,
                target: Some(i),
            }
        }
        let roof = level(12., 2);
        let floor = level(9.9, 3);
        assert!(nearest_level(10., Some(roof), floor));
        assert!(!nearest_level(10., Some(floor), roof));
        assert!(nearest_level(10., Some(level(11., 4)), level(9., 6)));
        assert!(nearest_level(10., Some(level(9., 4)), level(9., 1)));
    }

    fn cell(x: u32) -> Cell {
        Cell {
            region: 25,
            x,
            y: 1,
            columns: 128,
        }
    }

    fn report(c: Cell) -> ParcelInfo {
        let mut bitmap = vec![0; 32];
        let index = (c.columns * c.y + c.x) as usize;
        bitmap[index / 8] |= 1 << (index % 8);
        ParcelInfo {
            local_id: 1,
            sim_total_prims: 340,
            sim_max_prims: 800,
            bitmap,
            ..Default::default()
        }
    }

    #[test]
    fn scene_builder_tied_pool_observations_keep_conservative_bounds_in_either_order() {
        let start = Instant::now();
        let cell = cell(2);
        let pool = (cell.region, Uuid::nil(), 1);
        let first = (PrimUsage { used: 80, max: 90 }, start);
        let second = (PrimUsage { used: 96, max: 110 }, start);
        let expected = (PrimUsage { used: 96, max: 90 }, start);
        for observations in [[first, second], [second, first]] {
            assert_eq!(observations.into_iter().reduce(merge_pool_usage), Some(expected));
            let mut budget = ParcelBudget {
                target: Some(cell),
                ..Default::default()
            };
            budget.reserve_publication(pool, 96, start);
            for (index, (usage, sampled)) in observations.into_iter().enumerate() {
                let sequence = 3070 + index as i32;
                let mut parcel = report(cell);
                parcel.sim_total_prims = usage.used;
                parcel.sim_max_prims = usage.max;
                budget.requested = Some((sequence, cell, sampled));
                budget.reply(cell.region, sequence, Arc::new(parcel), start + Duration::from_secs(1));
            }
            assert_eq!(budget.reserved_usage(pool, 80, start), 80, "the confirmed floor was cleared");
            assert_eq!(budget.observed_usage(pool), Some(expected));
            let newer = (PrimUsage { used: 70, max: 120 }, start + Duration::from_secs(2));
            assert_eq!(merge_pool_usage(expected, newer), newer);
            assert_eq!(merge_pool_usage(newer, expected), newer);
            let mut parcel = report(cell);
            parcel.sim_total_prims = newer.0.used;
            parcel.sim_max_prims = newer.0.max;
            budget.requested = Some((3072, cell, newer.1));
            budget.reply(cell.region, 3072, Arc::new(parcel), newer.1);
            assert_eq!(budget.observed_usage(pool), Some(newer));
        }
    }

    #[test]
    fn foreign_stale_contradictory_and_expired_parcels_cannot_authorize_another_rez() {
        let now = Instant::now();
        let from = cell(2);
        let to = cell(3);
        let mut budget = ParcelBudget {
            target: Some(to),
            requested: Some((3010, to, now)),
            ..Default::default()
        };
        let data = Arc::new(report(to));
        budget.reply(to.region, 3009, Arc::clone(&data), now);
        budget.reply(to.region + 1, 3010, Arc::clone(&data), now);
        assert!(budget.reading(now).is_none());
        budget.reply(to.region, 3010, Arc::new(report(from)), now);
        assert!(budget.reading(now).is_none());
        budget.requested = Some((3010, to, now));
        budget.reply(to.region, 3010, Arc::clone(&data), now + PARCEL_TTL);
        assert!(budget.reading(now + PARCEL_TTL).is_none());
        budget.requested = Some((3011, to, now));
        budget.reply(to.region, 3011, data, now);
        assert_eq!(budget.reading(now), Some((340, 800)));
        budget.region_limit = Some(700);
        assert_eq!(budget.admission(now), Some((340, 700)));
        budget.target = Some(from);
        assert!(budget.reading(now).is_none());
        budget.target = Some(to);
        assert!(budget.reading(now + PARCEL_TTL).is_none());
        budget.invalidate();
        assert!(budget.reading(now).is_none());
        assert_eq!(budget.display_reading(), Some((340, 800)));
        assert_eq!(budget.movement_budget(now), Some((340, 700)));
    }

    #[test]
    fn scene_builder_publication_reuses_only_a_fresh_post_identity_reading_with_room() {
        let start = Instant::now();
        let cell = cell(2);
        let t = start + Duration::from_millis(100);
        let mut budget = ParcelBudget {
            target: Some(cell),
            requested: Some((3010, cell, start)),
            ..Default::default()
        };
        budget.reply(cell.region, 3010, Arc::new(report(cell)), t);
        let pool = budget.owner_pool(t).unwrap();
        assert!(budget.observed_publication(pool, 1, 340, start, t));
        assert!(!budget.observed_publication(pool, 1, 340, t, t));
        assert!(!budget.observed_publication(pool, 1, 341, start, t));
        assert!(!budget.observed_publication(pool, 2, 340, start, t));
        budget.region_limit = Some(350);
        assert!(!budget.observed_publication(pool, 1, 340, start, t));
        budget.region_limit = None;
        budget.invalidate();
        assert!(!budget.observed_publication(pool, 1, 340, start, t));
    }

    #[test]
    fn placer_keeps_room_for_rapid_commits_and_accepts_a_newer_lower_total() {
        let start = Instant::now();
        let cell = cell(2);
        let owner = Uuid::from_u128(3);
        let mut budget = ParcelBudget {
            target: Some(cell),
            ..Default::default()
        };
        let supply = |b: &mut ParcelBudget, seconds: u64, used: i32, parcel: i32, who: Uuid| {
            let at = start + Duration::from_secs(seconds);
            let mut data = report(cell);
            data.sim_total_prims = used;
            data.owner_id = who;
            data.local_id = parcel;
            b.requested = Some((3077, cell, at));
            b.reply(cell.region, 3077, Arc::new(data), at);
            b.admission(at).unwrap().0
        };
        assert_eq!(supply(&mut budget, 0, 340, 1, owner), 340);
        budget.record_commit(353, start);
        assert_eq!(budget.admission(start), None); // a new query is still required
        assert_eq!(supply(&mut budget, 1, 340, 1, owner), 353);
        budget.record_commit(366, start + Duration::from_secs(1));
        assert_eq!(supply(&mut budget, 2, 353, 2, owner), 366); // same region-wide owner pool
        assert_eq!(supply(&mut budget, 3, 25, 4, Uuid::from_u128(4)), 25);
        assert_eq!(supply(&mut budget, 4, 330, 1, owner), 366); // another resident removed an object
        assert_eq!(supply(&mut budget, 17, 330, 1, owner), 330); // fresh server correction
        budget.record_commit(341, start + Duration::from_secs(17));
        assert_eq!(supply(&mut budget, 18, 341, 1, owner), 341);
        assert_eq!(supply(&mut budget, 19, 320, 1, owner), 320); // confirmation cleared the reservation
    }

    #[test]
    fn only_a_complete_rectangle_can_replace_a_missing_parcel_bitmap() {
        let origin = cell(2);
        let mut info = report(origin);
        info.bitmap.clear();
        info.aabb_min = Vec3::new(8., 4., 0.);
        info.aabb_max = Vec3::new(20., 12., 100.);
        info.area = 96;
        let mut report = Report {
            requested: origin,
            info: Arc::new(info),
            at: Instant::now(),
            sampled: Instant::now(),
        };
        assert!(report.covers(cell(4)));
        assert!(!report.covers(cell(5)));
        assert!(!report.covers(Cell { region: 500, ..cell(3) }));
        Arc::make_mut(&mut report.info).area = 80;
        assert!(
            !report.covers(cell(3)),
            "an L-shaped parcel has an unverified cell inside its bounds"
        );
        assert!(report.covers(origin));
    }

    #[test]
    fn a_moving_pointer_waits_for_one_bitmap_and_reuses_it_across_the_parcel() {
        let start = Instant::now();
        let a = cell(2);
        let b = cell(3);
        let c = cell(4);
        let mut budget = ParcelBudget {
            target: Some(a),
            ..Default::default()
        };
        let Some(BuildCmd::ParcelRequest { sequence, .. }) = budget.track_cell(a, start) else {
            panic!("first lookup")
        };
        let after = start + PARCEL_THROTTLE;
        budget.target = Some(b);
        assert!(budget.track_cell(b, after).is_none(), "the first reply may cover both cells");
        let mut response = report(a);
        let i = (b.columns * b.y + b.x) as usize;
        response.bitmap[i / 8] |= 1 << (i % 8);
        budget.reply(a.region, sequence, Arc::new(response), after);
        assert_eq!(budget.reading(after), Some((340, 800)));
        for cell in [a, b, a] {
            budget.target = Some(cell);
            assert!(budget.track_cell(cell, after).is_none());
            assert_eq!(budget.display_reading(), Some((340, 800)));
        }
        budget.invalidate();
        let Some(BuildCmd::ParcelRequest { sequence: refresh, .. }) = budget.track_cell(a, after) else {
            panic!("refresh")
        };
        assert!(budget.reading(after).is_none(), "new rez awaits current counters");
        assert_eq!(budget.display_reading(), Some((340, 800)), "refresh keeps the readout");
        budget.target = Some(b);
        let later = after + PARCEL_THROTTLE;
        assert!(budget.track_cell(b, later).is_none(), "same parcel already has a refresh pending");
        budget.target = Some(c);
        assert!(budget.display_reading().is_none(), "unknown parcel has its own budget");
        let Some(BuildCmd::ParcelRequest { sequence: new, .. }) = budget.track_cell(c, later) else {
            panic!("crossed parcel lookup")
        };
        assert_ne!(new, refresh);
        budget.reply(a.region, refresh, Arc::new(report(a)), later);
        assert!(budget.reading(later).is_none());
        let mut next = report(c);
        next.sim_total_prims = 221;
        budget.reply(c.region, new, Arc::new(next), later);
        assert_eq!(budget.display_reading(), Some((221, 800)));
        assert_eq!(budget.reading(later), Some((221, 800)));
    }

    #[test]
    fn placer_navmesh_samples_a_moving_cursor_without_dwell_or_snapping_back() {
        let start = Instant::now();
        let mut budget = ParcelBudget::default();
        let region = 12;
        let sample = |b: &mut ParcelBudget, x, now| {
            b.probe_layers = vec![SurfaceHit {
                point: Vec3::new(x, 60., 20.),
                normal: Vec3::Z,
                target: Some(4),
            }];
            b.sample_nav(region, Vec3::ZERO, [256., 256.], now)
        };
        assert_eq!(sample(&mut budget, 10., start).unwrap().point.x, 10.);
        let (_, first, point) = budget.probe.as_mut().unwrap().outgoing.take().expect("first frame sends");
        assert!(!budget.surface_confirmed());
        for frame in 1..=6 {
            let x = 10. + frame as f32 * 0.2;
            assert_eq!(
                sample(&mut budget, x, start + Duration::from_millis(frame * 16)).unwrap().point.x,
                x
            );
            assert_eq!(budget.probe.as_ref().unwrap().pending.unwrap().0, first);
        }
        budget
            .probe
            .as_mut()
            .unwrap()
            .answer(first, Some(point + Vec3::Z * 0.15), start + Duration::from_millis(110));
        let predicted = sample(&mut budget, 11.5, start + Duration::from_millis(120)).unwrap();
        assert_eq!(predicted.point, Vec3::new(11.5, 60., 20.15));
        assert_eq!(budget.confirmed_surface().unwrap().point.x, 10.);
        assert!(!budget.surface_confirmed());
        let clicked = 12.0;
        sample(&mut budget, clicked, start + NAV_INTERVAL).unwrap();
        let (_, second, probe) = budget.probe.as_mut().unwrap().outgoing.take().unwrap();
        assert_eq!(probe.x, clicked);
        budget
            .probe
            .as_mut()
            .unwrap()
            .answer(second, Some(probe), start + Duration::from_millis(230));
        assert_eq!(
            sample(&mut budget, clicked, start + Duration::from_millis(232)).unwrap().point,
            probe
        );
        assert!(budget.surface_confirmed());

        sample(&mut budget, 14., start + NAV_INTERVAL * 2).unwrap();
        let (_, third, _) = budget.probe.as_mut().unwrap().outgoing.take().unwrap();
        budget
            .probe
            .as_mut()
            .unwrap()
            .answer(third, None, start + Duration::from_millis(450));
        assert!(sample(&mut budget, 14., start + Duration::from_millis(452)).is_none());
        assert!(budget.surface_rejected());
    }

    #[test]
    fn navpoint_rejects_old_replies_and_neighbours_and_uses_actual_confirmed_xy() {
        let now = Instant::now();
        let high = SurfaceHit {
            point: Vec3::new(31., 22., 20.),
            normal: Vec3::Z,
            target: Some(8),
        };
        let low = SurfaceHit {
            point: high.point - Vec3::Z * 3.,
            target: None,
            ..high
        };
        let first = Uuid::new_v4();
        let mut probe = Probe {
            region: 42,
            origin: Vec3::ZERO,
            extent: [256., 256.],
            layers: vec![high, low],
            index: 0,
            pending: Some((first, now)),
            outgoing: None,
            accepted: None,
            failed: None,
        };
        probe.answer(Uuid::new_v4(), Some(high.point), now);
        assert_eq!(probe.index, 0);
        assert!(probe.accepted.is_none());
        probe.answer(first, Some(high.point + Vec3::X), now);
        assert_eq!(probe.index, 1);
        let second = Uuid::new_v4();
        probe.pending = Some((second, now));
        let actual = low.point + Vec3::new(-0.05, 0., 0.12);
        probe.answer(second, Some(actual), now);
        assert_eq!(probe.accepted.unwrap().0.point, actual);
        assert_eq!(probe.accepted.unwrap().0.target, None);
        probe.accepted = None;
        probe.pending = Some((second, now));
        probe.answer(second, Some(actual), now + NAV_TIMEOUT);
        assert!(probe.accepted.is_none());
        assert!(probe.failed.is_some());
    }
}

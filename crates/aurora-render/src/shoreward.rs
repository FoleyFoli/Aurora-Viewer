//! A world-anchored 128² contour-distance field, independent of the interaction bed.
//! Coordinates are metric and the sea-level key is per sample across regions.
use glam::Vec2;
use std::{collections::HashMap, sync::Arc, time::Instant};

#[path = "shore_corners.rs"]
mod corners;
pub use corners::{CORNER_ATLAS_HEIGHT, CornerField};

pub const SIDE: usize = 128;
pub const EXTENT: f32 = 512.0;
const REACH: f32 = 64.0;
const SUBSTANTIAL_BANK: f32 = 0.24;
// Numeric f32 can encode all 24 integer bits exactly. Distance and confidence
// use at most 23. Bit 23 is a land-material flag, never a wave parameter.
const NATIVE_DRY: u32 = 1 << 23;
// Search up to 64 m for the coast and another 32 m for valid bathymetry.
// The rendered tile remains 128². Only the contour worker uses the margin.
pub const CELL: f32 = EXTENT / SIDE as f32;
pub const MARGIN: usize = 24;
pub const INPUT_SIDE: usize = SIDE + 2 * MARGIN;
pub const INPUT_EXTENT: f32 = INPUT_SIDE as f32 * CELL;

#[derive(Debug)]
pub struct Chart {
    pub origin: Vec2,
    pub extent: f32,
    pub cells: Vec<[f32; 4]>,
    pub active: bool,
    pub corner: CornerField,
    first_active: Option<Instant>,
}

/// Snapshot the arrival blend once per viewer frame. Contacts, optics, mesh
/// displacement and the swash source then use the same clock even when EEP is paused.
#[derive(Clone, Debug)]
pub struct ChartFrame {
    pub chart: Arc<Chart>,
    pub arrival: f32,
    pub zones: crate::shore_zones::Zones,
}

impl Chart {
    /// Install stationary, grounded rock contours in renderer-local XY.
    pub fn set_rock_fronts(&mut self, lines: &[Crossing]) {
        self.survey_rock_fronts(|emit| lines.iter().copied().for_each(emit));
    }

    /// Stream real waterline cuts from the worker's BVH audit. Combined mesh
    /// materials may intersect several regional planes in one survey.
    pub fn survey_rock_fronts(&mut self, visit: impl FnOnce(&mut dyn FnMut(Crossing))) {
        self.corner = CornerField::build(self, visit);
    }

    /// Survey a point beside an established contour. Require all occupied posts to
    /// share the receiver's water plane and a measured, trusted bank. The bed is
    /// interpolated at the actual point so a four-metre cell does not stand in for
    /// contact on a sloping beach. This worker query never modifies the wave field.
    pub fn receiver_bank_bed(&self, point: Vec2, level: f32, reach: f32) -> Option<f32> {
        self.receiver_bank_sample(point, level, reach).map(|sample| sample.x)
    }

    // Bed elevation and signed distance to the trusted bank. Mesh-built beaches
    // can have a flat simulator floor on both sides of their visible waterline.
    fn receiver_bank_sample(&self, point: Vec2, level: f32, reach: f32) -> Option<Vec2> {
        if !self.active || self.cells.len() != SIDE * SIDE {
            return None;
        }
        let q = (point - self.origin) * (SIDE as f32 / self.extent) - Vec2::splat(0.5);
        if !q.is_finite() || q.min_element() < 0. || q.max_element() >= (SIDE - 1) as f32 {
            return None;
        }
        let cell = q.floor().as_uvec2();
        let f = q.fract();
        let mut confidence = 0.;
        let mut distance = 0.;
        let mut bed = 0.;
        for (oy, wy) in [1. - f.y, f.y].into_iter().enumerate() {
            for (ox, wx) in [1. - f.x, f.x].into_iter().enumerate() {
                let w = wx * wy;
                if w == 0. {
                    continue;
                }
                let post = self.cells[(cell.y as usize + oy) * SIDE + cell.x as usize + ox];
                let packed = post[3] as u32 & !NATIVE_DRY;
                let trust = w * (packed & 255) as f32 / 255.;
                if post[1] != level || trust <= 0. {
                    return None;
                }
                confidence += trust;
                distance += trust * (REACH - (packed >> 8) as f32 / 128.);
                bed += w * post[0];
            }
        }
        (confidence >= 0.15 && distance.abs() <= reach * confidence).then(|| Vec2::new(bed, distance / confidence))
    }

    pub fn published_after(mut self, previous: Option<&Self>, now: Instant) -> Self {
        if self.active {
            self.first_active = previous.filter(|old| old.active).map_or(Some(now), |old| old.first_active);
        }
        self
    }

    pub fn frame(self: &Arc<Self>, now: Instant) -> ChartFrame {
        let arrival = self
            .first_active
            .map_or(1.0, |at| smooth(0.0, 0.9, now.saturating_duration_since(at).as_secs_f32()));
        ChartFrame {
            chart: Arc::clone(self),
            arrival,
            zones: Default::default(),
        }
    }
}

/// A real upward-facing mesh triangle intersected this water plane. Coordinates
/// are relative to the chart origin, in metres. Looking from a to b, the
/// downslope (water) side is on the left. The segment may cross a chart edge.
#[derive(Clone, Copy)]
pub struct Crossing {
    pub a: Vec2,
    pub b: Vec2,
    pub level: f32,
    /// Index in the immutable scene snapshot that supplied this crossing.
    pub source: u8,
}

fn smooth(lo: f32, hi: f32, x: f32) -> f32 {
    let t = ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

// Store each mesh fragment inside its own grid cell. Its midpoint is a KD-tree
// key, while its finite segment gives continuous distance right up to the beach.
// Terrain crossings are point features and take their sign from the heightfield.
#[derive(Clone, Copy)]
struct Seed {
    point: Vec2,
    half: Vec2,
    seaward: Vec2,
    source: u8,
    relief: f32,
}

// A genuine shallow beach keeps gaining height inland. Flat waterline lips on
// surround meshes can stand several centimetres proud of the sea across a
// broad area. Such a lip can intersect water without steering offshore swell.
fn bank_strength(near: f32, middle: f32, far: f32) -> f32 {
    let relief = near.max(middle).max(far);
    let substantial = smooth(0.10, SUBSTANTIAL_BANK, relief);
    let sustained_rise = smooth(0.009, 0.050, far - middle) * smooth(0.030, 0.085, far);
    substantial.max(sustained_rise)
}

fn partition(seeds: &mut [Seed], axis: usize) {
    if seeds.len() < 2 {
        return;
    }
    let (a, _, b) = seeds.select_nth_unstable_by(seeds.len() / 2, |p, q| p.point[axis].total_cmp(&q.point[axis]));
    partition(a, 1 - axis);
    partition(b, 1 - axis);
}

fn nearest(seeds: &[Seed], p: Vec2, axis: usize, half_cell: f32, best: &mut (f32, Option<Seed>)) {
    let (left, right) = seeds.split_at(seeds.len() / 2);
    let Some((pivot, rest)) = right.split_first() else { return };
    let delta = p - pivot.point;
    let length2 = pivot.half.length_squared();
    let d2 = if length2 > 0.0 {
        let t = (delta.dot(pivot.half) / length2).clamp(-1.0, 1.0);
        (delta - t * pivot.half).length_squared()
    } else {
        delta.length_squared()
    };
    if d2 < best.0 {
        *best = (d2, Some(*pivot));
    }
    let (a, b) = if delta[axis] < 0.0 { (left, rest) } else { (rest, left) };
    nearest(a, p, 1 - axis, half_cell, best);
    // A mesh segment can reach at most half a cell beyond its midpoint on
    // either axis. Keep the bound conservative when pruning the second branch.
    if (delta[axis].abs() - half_cell).max(0.0).powi(2) < best.0 {
        nearest(b, p, 1 - axis, half_cell, best);
    }
}

/// Observed waterline sources in the padded chart and influenced wet cells in
/// its rendered interior. Height-field edges include a published shelf.
#[derive(Clone, Copy, Debug, Default)]
pub struct SourceCounts {
    pub heightfield_edges: usize,
    pub mesh_cells: usize,
    /// Rigid objects whose connected, rising contour actually seeded this chart.
    pub mesh_sources: u64,
    pub wet_cells: usize,
}

#[cfg(test)]
fn controls(heights: &[[f32; 2]], known: &[bool], extent: f32, n: usize, mesh: &[Crossing]) -> Vec<f32> {
    collect_controls(
        heights,
        known,
        extent,
        n,
        &mut SourceCounts::default(),
        |emit| mesh.iter().copied().for_each(emit),
        |_, _, _| 1.0,
    )
    .0
}

fn collect_controls(
    heights: &[[f32; 2]],
    known: &[bool],
    extent: f32,
    n: usize,
    sources: &mut SourceCounts,
    mesh: impl FnOnce(&mut dyn FnMut(Crossing)),
    mut bank: impl FnMut(Vec2, f32, u8) -> f32,
) -> (Vec<f32>, Vec<f32>, Vec<bool>) {
    if heights.len() != n * n || known.len() != n * n || !extent.is_finite() || extent <= 0.0 {
        return (Vec::new(), Vec::new(), Vec::new());
    }
    let step = extent / n as f32;
    let xy = |i: usize| Vec2::new((i % n) as f32, (i / n) as f32) * step;
    let wet = |i: usize| heights[i][1] - heights[i][0];
    let valid = |i: usize| known[i] && heights[i].iter().all(|v| v.is_finite());
    let same = |i: usize, j: usize| valid(i) && valid(j) && heights[i][1] == heights[j][1];
    let mut by_level: HashMap<u32, Vec<Seed>> = HashMap::new();
    // Keep at most one authored crossing per grid cell. Clip first so off-chart
    // megaprim triangles cannot inflate the work or create invented edge seeds.
    let mut mesh_seeds = vec![None; n * n];
    mesh(&mut |Crossing { a, b, level, source }| {
        let a = a.as_dvec2();
        let ab = b.as_dvec2() - a;
        if !ab.is_finite() || ab.length_squared() == 0.0 {
            return;
        }
        let mut lo = 0.0_f64;
        let mut hi = 1.0_f64;
        for axis in 0..2 {
            if ab[axis] == 0.0 {
                if !(0.0..f64::from(extent)).contains(&a[axis]) {
                    hi = -1.0;
                }
            } else {
                let aa = -a[axis] / ab[axis];
                let bb = (f64::from(extent) - a[axis]) / ab[axis];
                lo = lo.max(aa.min(bb));
                hi = hi.min(aa.max(bb));
            }
        }
        if lo >= hi {
            return;
        }
        let cell_size = f64::from(step);
        let mut cell = ((a + lo * ab) / cell_size)
            .floor()
            .as_ivec2()
            .clamp(glam::IVec2::ZERO, glam::IVec2::splat(n as i32 - 1));
        let steps = glam::IVec2::new(ab.x.signum() as i32, ab.y.signum() as i32);
        let crossing = |idx: i32, axis: usize| {
            if ab[axis] == 0.0 {
                return f64::INFINITY;
            }
            (f64::from(idx + i32::from(ab[axis] > 0.0)) * cell_size - a[axis]) / ab[axis]
        };
        while lo < hi && cell.min_element() >= 0 && cell.max_element() < n as i32 {
            let tx = crossing(cell.x, 0);
            let ty = crossing(cell.y, 1);
            let end = hi.min(tx.min(ty));
            let i = cell.y as usize * n + cell.x as usize;
            if end > lo && valid(i) && heights[i][1] == level {
                let seed = Seed {
                    point: (a + (0.5 * (lo + end)) * ab).as_vec2() - Vec2::splat(0.5 * step),
                    half: (0.5 * (end - lo) * ab).as_vec2(),
                    seaward: ab.normalize().perp().as_vec2(),
                    source,
                    relief: 1.,
                };
                if mesh_seeds[i].is_none_or(|old: Seed| xy(i).distance_squared(seed.point) < xy(i).distance_squared(old.point)) {
                    mesh_seeds[i] = Some(seed);
                }
            }
            if tx <= end {
                cell.x += steps.x;
            }
            if ty <= end {
                cell.y += steps.y;
            }
            lo = end;
        }
    });
    let mut native = vec![false; n * n];
    let mut margin = vec![0u8; n * n];
    for i in 0..n * n {
        let (x, y) = (i % n, i / n);
        if !valid(i) {
            continue;
        }
        for (j, inside) in [(i + 1, x + 1 < n), (i + n, y + 1 < n)] {
            if inside && same(i, j) && (wet(i) > 0.0) != (wet(j) > 0.0) {
                let (dry, wet_cell) = if wet(i) > 0.0 { (j, i) } else { (i, j) };
                let to_cell = |k: usize| glam::IVec2::new((k % n) as i32, (k / n) as i32);
                let inland = to_cell(dry) - to_cell(wet_cell);
                let mut sampled = [0.; 4];
                sampled[0] = -wet(dry);
                for look in 1..4 {
                    let c = to_cell(dry) + look as i32 * inland;
                    if c.min_element() < 0 || c.max_element() >= n as i32 {
                        break;
                    }
                    let k = c.y as usize * n + c.x as usize;
                    if !same(dry, k) || wet(k) > 0. {
                        break;
                    }
                    sampled[look] = -wet(k);
                }
                let strength = bank_strength(sampled[0].max(sampled[1]), sampled[2], sampled[3]);
                if strength < 0.5 / 255.0 {
                    continue;
                }
                sources.heightfield_edges += 1;
                native[i] = true;
                native[j] = true;
                let point = xy(i).lerp(xy(j), wet(i) / (wet(i) - wet(j)));
                by_level.entry(heights[i][1].to_bits()).or_default().push(Seed {
                    point,
                    half: Vec2::ZERO,
                    seaward: (xy(wet_cell) - xy(dry)).normalize(),
                    source: 0,
                    relief: strength,
                });
            }
        }
        if x > 0 && y > 0 && x + 1 < n && y + 1 < n && [i - 1, i + 1, i - n, i + n].iter().all(|&j| same(i, j)) {
            margin[i] = n as u8;
        }
    }
    // A stone can have a perfectly valid waterline but cannot turn an entire
    // 64 m swell. Require a connected mesh contour spanning three cells or
    // joining real terrain; neighbouring faces/objects count as one bank.
    // A low triangulated rim close to the water plane produces genuine
    // crossings, too. Require persistent relief on its actual landward side.
    // Survey each chart cell once, after clipping/tessellation, on the worker.
    let mut mesh_barrier = vec![Vec2::ZERO; n * n];
    for (i, slot) in mesh_seeds.iter_mut().enumerate() {
        let Some(seed) = slot else { continue };
        let inland = -seed.half.normalize_or_zero().perp();
        let point = seed.point + Vec2::splat(0.5 * step);
        let z = heights[i][1];
        let near = bank(point + 2.0 * inland, z, seed.source);
        let middle = bank(point + 6.0 * inland, z, seed.source);
        let far = bank(point + 12.0 * inland, z, seed.source);
        let relief = smooth(0.008, 0.025, near) * bank_strength(near, middle, far);
        if relief < 0.5 / 255.0 {
            *slot = None;
        } else {
            seed.relief = relief;
        }
    }
    let mut component = Vec::new();
    let mut seeds = Vec::new();
    for start in 0..mesh_seeds.len() {
        let Some(first) = mesh_seeds[start].take() else { continue };
        seeds.clear();
        seeds.push((start, first));
        component.clear();
        component.push(start);
        let mut min = xy(start);
        let mut max = min;
        let mut joins_land = false;
        while let Some(i) = component.pop() {
            min = min.min(xy(i));
            max = max.max(xy(i));
            let (x, y) = (i % n, i / n);
            for row in y.saturating_sub(1)..=(y + 1).min(n - 1) {
                for col in x.saturating_sub(1)..=(x + 1).min(n - 1) {
                    let j = row * n + col;
                    if heights[j][1] == heights[i][1] {
                        joins_land |= native[j];
                        if let Some(s) = mesh_seeds[j].take() {
                            seeds.push((j, s));
                            component.push(j);
                        }
                    }
                }
            }
        }
        if joins_land || (max - min).max_element() >= 3.0 * step {
            sources.mesh_cells += seeds.len();
            let points = by_level.entry(heights[start][1].to_bits()).or_default();
            for &(i, seed) in &seeds {
                sources.mesh_sources |= 1u64.checked_shl(u32::from(seed.source)).unwrap_or(0);
                mesh_barrier[i] = -seed.half.normalize_or_zero().perp() * seed.relief;
                points.push(seed);
            }
        }
    }
    let mut result = vec![0.0; n * n];
    if by_level.is_empty() {
        return (result, vec![0.0; n * n], vec![false; n * n]);
    }
    for seeds in by_level.values_mut() {
        partition(seeds, 0);
    }
    // Chebyshev distance to missing terrain, a water-plane step or atlas edge
    // is a conservative lower bound on the available Euclidean search radius.
    for i in 0..n * n {
        if margin[i] != 0 {
            margin[i] = margin[i].min(1 + margin[i - 1].min(margin[i - n]).min(margin[i - n - 1]).min(margin[i - n + 1]));
        }
    }
    for i in (0..n * n).rev() {
        if margin[i] != 0 {
            margin[i] = margin[i].min(1 + margin[i + 1].min(margin[i + n]).min(margin[i + n - 1]).min(margin[i + n + 1]));
        }
    }
    let observed_shelter = directional_shelter(heights, known, &native, &mesh_barrier, n, step);
    let mut shelter = observed_shelter.clone();
    let mut distances = vec![REACH; n * n];
    let mut relief = vec![1.; n * n];
    for (i, d) in distances.iter_mut().enumerate() {
        if valid(i)
            && let Some(seeds) = by_level.get(&heights[i][1].to_bits())
        {
            let mut best = (REACH * REACH, None);
            nearest(seeds, xy(i), 0, step * 0.5, &mut best);
            let Some(seed) = best.1 else { continue };
            let distance = best.0.sqrt();
            // Phase changes in the normal direction. Beyond a finite endpoint,
            // signed Euclidean distance would jump from -r to +r across the
            // line containing the segment, even far from that shoreline.
            let normal_distance = if seed.half == Vec2::ZERO {
                distance
            } else {
                seed.half.normalize().perp_dot(xy(i) - seed.point)
            };
            let beyond_endpoint = (best.0 - normal_distance * normal_distance).max(0.).sqrt();
            let water_side = wet(i) > 0.0 && normal_distance >= 0.0;
            *d = if water_side { normal_distance } else { -normal_distance.abs() };
            let tangent = smooth(0.5 * step, 2.5 * step, beyond_endpoint);
            // Landward samples supply derivatives at the actual crossing.
            // Keep that interpolation collar local. On a surround the terrain
            // under a finite mesh can be wet on *both* sides of its endpoint.
            let inland = if water_side {
                1.0
            } else {
                1.0 - smooth(2.0 * step, 3.0 * step, distance)
            };
            relief[i] = seed.relief * (1.0 - tangent) * inland;
            // A dry cell's own fetch looks straight into its bank from every
            // direction. Run-up carries the incident energy from the actual
            // water side, using the closest crossing on the same plane.
            if !water_side && relief[i] > 0.0 {
                let water = ((seed.point + 1.5 * step * seed.seaward) / step).round().as_ivec2();
                if water.min_element() >= 0 && water.max_element() < n as i32 {
                    let j = water.y as usize * n + water.x as usize;
                    if same(i, j) && wet(j) > 0.0 {
                        shelter[i] = observed_shelter[j];
                    }
                }
            }
        }
    }
    for i in n..n * (n - 1) {
        if margin[i] == 0 {
            continue;
        }
        let d = distances[i];
        if d < 0. && relief[i] > 0. {
            // In an open or concave mesh two nearest segments can disagree
            // about which side is land. A signed distance may change by at
            // most the spacing between observed points. Discard an ambiguous
            // dry control if any wet control in a common 3×3 spline stencil
            // would violate that bound; wet samples still give finite distance.
            let (x, y) = (i % n, i / n);
            'neighbors: for row in y.saturating_sub(2)..=(y + 2).min(n - 1) {
                for col in x.saturating_sub(2)..=(x + 2).min(n - 1) {
                    let j = row * n + col;
                    let wet_distance = distances[j];
                    if wet_distance > 0.0 && relief[j] > 0.0 && same(i, j) && wet_distance - d > xy(i).distance(xy(j)) + 0.02 {
                        relief[i] = 0.;
                        break 'neighbors;
                    }
                }
            }
        }
        // Compare normals over several texels. At an inlet's centre two
        // opposed shores blend back to the incident sea before the phase flips.
        let r = usize::from(margin[i].min(3));
        let gradient =
            Vec2::new(distances[i + r] - distances[i - r], distances[i + n * r] - distances[i - n * r]) / (2.0 * step * r as f32);
        // Opposite fronts meet at a medial axis. Fade the coastal train there,
        // and whenever an unobserved shore could beat the nearest observed one.
        let confidence =
            relief[i] * smooth(0.35, 0.86, gradient.length()) * smooth(0.0, 28.0, f32::from(margin[i]) * step - d.abs() - step);
        // Both amplitude controls fit exactly in the unused 32-bit float lane:
        // 1/128 m signed distance precision and eight bits of confidence.
        let proximity = ((REACH - d) * 128.0).round();
        result[i] = proximity * 256.0 + (confidence * 255.0).round();
    }
    (result, shelter, native_dry_bank(heights, known, &native, n))
}

// A charted native beach can have a long, nearly level dry terrace beyond
// the swash travel limit. Suppress the legacy 45 cm wet band there: only a
// sheet that actually reached a fragment should leave it damp. Follow
// low, contiguous ground from an accepted terrain crossing and stop at
// unknown terrain, a change of water plane or a ridge above that wet band.
fn native_dry_bank(heights: &[[f32; 2]], known: &[bool], crossing: &[bool], n: usize) -> Vec<bool> {
    let low = |i: usize| known[i] && (0.0..=0.45).contains(&(heights[i][0] - heights[i][1]));
    let mut owned: Vec<_> = (0..heights.len()).map(|i| crossing[i] && low(i)).collect();
    let mut pending: Vec<_> = (0..owned.len()).filter(|&i| owned[i]).collect();
    while let Some(i) = pending.pop() {
        let x = i % n;
        let y = i / n;
        let mut visit = |j: usize| {
            if !owned[j] && low(j) && heights[i][1] == heights[j][1] {
                owned[j] = true;
                pending.push(j);
            }
        };
        if x > 0 {
            visit(i - 1);
        }
        if x + 1 < n {
            visit(i + 1);
        }
        if y > 0 {
            visit(i - n);
        }
        if y + 1 < n {
            visit(i + n);
        }
    }
    owned
}

/// Trace toward eight compass sectors on a fixed world lattice. Each line
/// carries the nearest confirmed obstacle toward the open-water sample. The
/// maximum fetch (96 m) fits the chart margin, so adjacent tiles agree in
/// their overlap. Unknown data and plane changes terminate a trace without
/// manufacturing an obstacle. Runtime cost is eight linear grid sweeps.
fn directional_shelter(heights: &[[f32; 2]], known: &[bool], native: &[bool], mesh: &[Vec2], n: usize, cell: f32) -> Vec<f32> {
    const FETCH: f32 = 96.;
    let mut range = vec![FETCH; n * n];
    let mut moments = vec![glam::Vec3::ZERO; n * n];
    for (dx, dy) in [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)] {
        let delta = Vec2::new(dx as f32, dy as f32);
        let direction = delta.normalize();
        let spacing = cell * delta.length();
        for row in 0..n {
            let y = if dy > 0 { n - 1 - row } else { row };
            for col in 0..n {
                let x = if dx > 0 { n - 1 - col } else { col };
                let i = y * n + x;
                let (xx, yy) = (x as isize + dx, y as isize + dy);
                let dist = if xx >= 0 && yy >= 0 && xx < n as isize && yy < n as isize {
                    let j = yy as usize * n + xx as usize;
                    if known[i] && known[j] && heights[i][1] == heights[j][1] {
                        // A rising mesh bank blocks rays entering its dry side.
                        let dry = heights[j][0] - heights[j][1];
                        if dry >= SUBSTANTIAL_BANK || (dry >= 0. && native[j]) || mesh[j].dot(direction) > 0.15 {
                            spacing
                        } else {
                            (range[j] + spacing).min(FETCH)
                        }
                    } else {
                        FETCH
                    }
                } else {
                    FETCH
                };
                range[i] = dist;
                let shadow = 1. - smooth(64., FETCH, dist);
                moments[i] += glam::Vec3::new(1., direction.x, direction.y) * (shadow / 8.);
            }
        }
    }
    // Eight-way energy integrated against (1 + heading dot incoming) only
    // needs its zeroth and first angular moments. Pack all three into an
    // exactly representable float in the chart's formerly spare Z channel.
    moments
        .into_iter()
        .map(|v| {
            let byte = |x: f32| ((127. * x).round() as i32 & 255) as u32;
            ((255. * v.x).round() as u32 | byte(v.y) << 8 | byte(v.z) << 16) as f32
        })
        .collect()
}

fn wave_approach(rotations: [f32; 4], state: [f32; 4]) -> Vec2 {
    let r = Vec2::new(rotations[0], rotations[1]).lerp(Vec2::new(rotations[2], rotations[3]), state[2]);
    -r.rotate(Vec2::new(0.94, 0.342).normalize()) * (1. - state[3]).clamp(0., 1.)
}

fn blocked_moments(packed: u32) -> (f32, Vec2) {
    let byte = |shift: u32| (((packed >> shift) & 255) as u8 as i8) as f32 / 127.;
    ((packed & 255) as f32 / 255., Vec2::new(byte(8), byte(16)))
}

fn transmission(packed: u32, incoming: Vec2) -> f32 {
    let (mean, direction) = blocked_moments(packed);
    let loss = mean + incoming.dot(direction);
    // A beach exposed to an open half-plane receives a full mixed swell.
    // A small diffracted remainder reaches fully enclosed waters.
    0.08 + 0.92 * smooth(0., 1., 2. * (1. - loss))
}

/// Build a bounded chart independent of the camera-local interaction grid. The
/// shoreward shader filters this distance field; dry/wet depth damping continues
/// to use the original, higher-detail local bed.
pub fn chart(origin: Vec2, heights: &[[f32; 2]], known: &[bool], crossings: &[Crossing]) -> Chart {
    build_chart(
        origin,
        heights,
        known,
        0,
        |emit| crossings.iter().copied().for_each(emit),
        |_, _, _| 1.,
    )
    .0
}

/// The crossing coordinates are relative to the padded input's lower corner.
/// Output samples retain the exact 4 m world lattice and 512 m texture extent.
pub fn chart_with_margin(origin: Vec2, heights: &[[f32; 2]], known: &[bool], crossings: &[Crossing]) -> Chart {
    chart_with_sources(origin, heights, known, |emit| crossings.iter().copied().for_each(emit)).0
}

/// Streams the eligible triangles of dense resident meshes into the fixed-size
/// chart. Only one clipped segment per observed cell is retained.
pub fn chart_with_sources(
    origin: Vec2,
    heights: &[[f32; 2]],
    known: &[bool],
    mesh: impl FnOnce(&mut dyn FnMut(Crossing)),
) -> (Chart, SourceCounts) {
    build_chart(origin, heights, known, MARGIN, mesh, |_, _, _| 1.)
}

/// Chart from the viewer's surveyed world and the dry height of the
/// originating mesh on the inland side of each candidate crossing.
pub fn chart_with_banks(
    origin: Vec2,
    heights: &[[f32; 2]],
    known: &[bool],
    mesh: impl FnOnce(&mut dyn FnMut(Crossing)),
    bank: impl FnMut(Vec2, f32, u8) -> f32,
) -> (Chart, SourceCounts) {
    build_chart(origin, heights, known, MARGIN, mesh, bank)
}

fn build_chart(
    origin: Vec2,
    heights: &[[f32; 2]],
    known: &[bool],
    margin: usize,
    mesh: impl FnOnce(&mut dyn FnMut(Crossing)),
    bank: impl FnMut(Vec2, f32, u8) -> f32,
) -> (Chart, SourceCounts) {
    let n = SIDE + 2 * margin;
    let mut sources = SourceCounts::default();
    let (packed, shelter, native_dry) = collect_controls(heights, known, n as f32 * CELL, n, &mut sources, mesh, bank);
    let mut cells = Vec::with_capacity(SIDE * SIDE);
    if !packed.is_empty() {
        for y in 0..SIDE {
            for x in 0..SIDE {
                let i = (y + margin) * n + x + margin;
                let [bed, level] = heights[i];
                let value = packed[i] as u32;
                // The shader's cubic filter may touch clamped outer
                // cells. Fade only the last 12 m of the rendered tile. The
                // distance at every interior sample still uses real sources
                // on both sides of the tile boundary.
                let edge = x.min(y).min(SIDE - 1 - x).min(SIDE - 1 - y) as f32;
                let trust = (smooth(0., 3., edge) * (value & 255) as f32).round() as u32;
                let proximity = value >> 8;
                let steer = trust >= 64 && (512..=(REACH * 128.) as u32).contains(&proximity);
                // In a narrow channel, opposing banks can cancel the local
                // steering gradient while still blocking the incoming swell.
                let (mean, direction) = blocked_moments(shelter[i] as u32);
                let sheltered = edge > 0. && mean + direction.length() > 0.5;
                sources.wet_cells += usize::from(known[i] && bed < level && (steer || sheltered));
                let owner = if native_dry[i] { NATIVE_DRY } else { 0 };
                cells.push([bed, level, shelter[i], (owner | (value & !255) | trust) as f32]);
            }
        }
    }
    (
        Chart {
            origin,
            extent: EXTENT,
            cells,
            active: sources.wet_cells != 0,
            corner: CornerField::default(),
            first_active: None,
        },
        sources,
    )
}

fn cubic_weights(t: f32) -> [f32; 4] {
    let f = t * t;
    let g = f * t;
    [
        (1.0 - t).powi(3) / 6.0,
        (3.0 * g - 6.0 * f + 4.0) / 6.0,
        (-3.0 * g + 3.0 * f + 3.0 * t + 1.0) / 6.0,
        g / 6.0,
    ]
}

/// Occasional camera and avatar contact queries mirror the GPU's cubic
/// coastal field, cubic conservative shore damping and broad horizontal inversion.
pub(super) fn visual_level(
    ground: &crate::WaterGround,
    eye: Vec2,
    p: Vec2,
    level: f32,
    time: f32,
    mut settings: crate::WaterEffects,
) -> Option<f32> {
    let frame = ground.shoreward_controls.as_ref()?;
    let chart = &frame.chart;
    let atlas = &chart.cells;
    if frame.arrival <= 0.0 || !chart.active || atlas.len() != SIDE * SIDE {
        return None;
    }
    let origin = chart.origin;
    let scale = SIDE as f32 / chart.extent;
    let load = |x: i32, y: i32| atlas[(y.clamp(0, SIDE as i32 - 1) * SIDE as i32 + x.clamp(0, SIDE as i32 - 1)) as usize];
    let macro_wave = settings.resolved_wave_frame(time).macro_wave;
    let heading = wave_approach(macro_wave.rotations, macro_wave.state);
    let field = |xy: Vec2| {
        let local = xy - origin;
        if local.min_element() <= 0.0 || local.max_element() >= chart.extent {
            return (0.0, 0.0, 1.0, Vec2::ZERO);
        }
        let q = local * scale - Vec2::splat(0.5);
        let cell = q.floor().as_ivec2();
        let f = q - q.floor();
        let derivative = |t: f32| [-0.5 * (1. - t).powi(2), 1.5 * t * t - 2. * t, -1.5 * t * t + t + 0.5, 0.5 * t * t];
        let gx = derivative(f.x);
        let gy = derivative(f.y);
        let mut prox_grad = Vec2::ZERO;
        let mut conf_grad = Vec2::ZERO;
        let mut proximity = 0.0;
        let mut confidence = 0.0;
        let mut gain = 1.;
        for (y, wy) in cubic_weights(f.y).into_iter().enumerate() {
            for (x, wx) in cubic_weights(f.x).into_iter().enumerate() {
                let cx = (cell.x + x as i32 - 1).clamp(0, SIDE as i32 - 1);
                let cy = (cell.y + y as i32 - 1).clamp(0, SIDE as i32 - 1);
                let c = load(cx, cy);
                if c[1] == level {
                    let edge = cx.min(cy).min(SIDE as i32 - 1 - cx.max(cy)) as f32;
                    gain += frame.arrival * wx * wy * smooth(1., 4., edge) * (transmission(c[2] as u32, heading) - 1.);
                    let packed = c[3] as u32 & !NATIVE_DRY;
                    let trust = (packed & 255) as f32 / 255.0 * wx * wy;
                    let metres = (packed >> 8) as f32 / 128.;
                    let dg = Vec2::new(gx[x] * wy, wx * gy[y])
                        * scale
                        * ((packed & 255) as f32 / 255.);
                    conf_grad += dg;
                    prox_grad += metres * dg;
                    proximity += metres * trust;
                    confidence += trust;
                }
            }
        }
        if confidence <= 0.05 || proximity <= 0.0 {
            return (0.0, 0.0, gain, Vec2::ZERO);
        }
        let mean = proximity / confidence;
        let t = (mean / REACH).clamp(0.0, 1.0);
        let blend = t * t * t * (t * (6.0 * t - 15.0) + 10.0);
        (
            frame.arrival * 0.82 * blend * smooth(0.05, 1.0, confidence),
            REACH - mean,
            gain,
            -(prox_grad - mean * conf_grad) / confidence,
        )
    };
    let (weight, _, gain, _) = field(p);
    if weight <= 0.0 && gain >= 1.0 {
        return None;
    }
    // The visual mesh displaces only the macro band; micro is optical detail.
    let zones = &frame.zones;
    let chart_arrival = frame.arrival;
    let mut frame = settings.resolved_wave_frame(time);
    frame.micro_wave.state[1] = 0.0;
    settings.wave_frame = Some(frame);
    let state = frame.macro_wave.state;
    let length_scale = settings.ocean_length();
    let sample = |xy: Vec2| {
        let (weight, d, gain, gradient) = field(xy);
        let sample_d = d * smooth(7., 22., d);
        let grad_length = gradient.length();
        let mix = ((grad_length - 0.30) / 0.10).clamp(0., 1.);
        let normal = gradient / grad_length.max(0.35 + 0.05 * mix * mix);
        let sample_xy = xy + (sample_d - d) * normal;
        let warp_a = sample_xy.dot(Vec2::new(0.049087385, 0.024543693)).sin();
        let warp_b = sample_xy.dot(Vec2::new(-0.024543693, 0.049087385)).sin();
        let near = 1.0 - (sample_d / 14.0).clamp(0.0, 1.0);
        let (zone_gain, shift, spill) = if weight > 0. {
            crate::shore_zones::sample(zones, sample_xy, level, sample_d)
        } else {
            (1., 0., 0.)
        };
        let inner = 4. / (4. + d.max(0.));
        let period_head = 1. - smooth(0.5, 1., length_scale);
        let runup = period_head + (1. - period_head) * smooth(2., 6., state[1] * zone_gain);
        let radial_path = d + 0.68 * (4. * inner - d.min(0.));
        let path = radial_path + runup * (sample_d - radial_path) + shift;
        let near_weight = smooth(0., 1., near);
        let shaped = near_weight * spill * smooth(0., 5., sample_d);
        let shape = 0.32 * near_weight + 0.38 * shaped;
        let skew = -0.27 * near_weight + 0.18 * shaped;
        let corner = if weight > 0. && near_weight > 0. {
            chart.corner.sample(origin, xy, level) * (chart_arrival * near_weight)
        } else {
            Vec2::ZERO
        };
        // Same Fourier components, directional weights and paired packet
        // envelopes as shoreward_wave.wgsl. Camera and actor queries use
        // the same pulse throughout shoaling, run-up, and retreat.
        let radial = [0.16464409, 0.2097014, 0.3075316, 0.43905094];
        let seeds = [5.0394063, 5.7128162, 2.8564446, 1.55969];
        let heights = [0.047, 0.048, 0.044, 0.033];
        let transverse = [Vec2::X, Vec2::Y, Vec2::NEG_X, Vec2::NEG_Y];
        let bends_a = [0.35, -0.16, 0.22, -0.30];
        let bends_b = [-0.20, 0.32, -0.12, 0.24];
        let window_axes = [Vec2::new(17., 8.), Vec2::new(-12., 17.), Vec2::new(11., -18.), Vec2::new(-19., -5.)];
        let window_bends = [1.2, -1.5, 1.7, -0.9];
        let window_offsets = [0.4, 2.1, -1.0, 0.8];
        let grid = std::f32::consts::TAU / 256.;
        let directional: [f32; 4] = std::array::from_fn(|i| heights[i] * (1. + 0.48 * heading.dot(transverse[i])));
        let normalization = heights.iter().sum::<f32>() / directional.iter().sum::<f32>();
        let phase: [f32; 4] = std::array::from_fn(|i| {
            let k = radial[i] / length_scale;
            let omega = (9.81 * k).sqrt();
            path * k + crate::water_controls::angular_phase(omega, state[0]) - seeds[i]
                + sample_xy.dot(transverse[i]) * grid + warp_a * bends_a[i] + warp_b * bends_b[i] - 0.34 * omega * corner.x
        });
        let packet_amount = 1. - smooth(20., 52., d);
        // Match the swash projection in shoreward_wave.wgsl. The packet
        // follows source XY offshore, where the nearest bank can change.
        let reach = (d / 8.).clamp(0., 1.);
        let keep = 1. - reach * reach;
        let swash_offset = d * keep * keep * keep;
        let foot_offset = swash_offset + runup * (d - sample_d - swash_offset);
        let foot = xy - foot_offset * normal;
        let window_bend = foot.dot(Vec2::new(0.049087385, 0.024543693)).sin();
        let mut head = 0.;
        for i in 0..4 {
            let window_phase = grid * foot.dot(window_axes[i]) + window_bend * window_bends[i] + window_offsets[i];
            let lobe = 0.5 + 0.5 * (window_phase + phase[i] - phase[i ^ 1]).cos();
            let envelope = 0.28 + 1.70 * lobe * lobe;
            let (sine, cosine) = phase[i].sin_cos();
            let crest = cosine + shape * (cosine * cosine - 0.5) + skew * 2. * cosine * sine;
            head += directional[i] * normalization * (1. + packet_amount * (envelope - 1.)) * crest;
        }
        let exposure = (gain + 0.8 * (1. - gain) * spill) * (1. - corner.y);
        let gain = exposure * zone_gain.min(1.);
        let h = head * state[1] * zone_gain.max(1.) * gain * smooth(-7., -1., d);
        let local = xy - Vec2::from_array(ground.origin);
        let wave = (crate::ocean::displacement(xy, settings, time) * gain).lerp(glam::Vec3::Z * h, weight);
        if local.min_element() <= 0.0 || local.max_element() >= ground.extent {
            return wave;
        }
        // Match ocean_bed_coverage. The raw grid scrolls by two cells while
        // the camera and the visible part of its footprint move continuously.
        let pitch = ground.extent / 64.0;
        let clearance = Vec2::splat(ground.extent * 0.5 - 4.5 * pitch) - (xy - eye + Vec2::splat(pitch)).abs();
        let edge = smooth(0.0, 12.0, clearance.x) * smooth(0.0, 12.0, clearance.y);
        if edge == 0.0 {
            return wave;
        }
        let q = local * (64.0 / ground.extent) - Vec2::splat(0.5);
        let cell = q.floor().as_ivec2();
        let mut damp = 0.0;
        for (y, wy) in cubic_weights(q.y.rem_euclid(1.0)).into_iter().enumerate() {
            for (x, wx) in cubic_weights(q.x.rem_euclid(1.0)).into_iter().enumerate() {
                let cx = (cell.x + x as i32 - 1).clamp(0, 63);
                let cy = (cell.y + y as i32 - 1).clamp(0, 63);
                let mut depth = f32::INFINITY;
                for dy in -2..=2 {
                    for dx in -2..=2 {
                        let c = ground.heights[((cy + dy).clamp(0, 63) * 64 + (cx + dx).clamp(0, 63)) as usize];
                        depth = depth.min(if c[1] == level { c[1] - c[0] } else { 0.0 });
                    }
                }
                damp += smooth(0.08, 2.4, depth) * wx * wy;
            }
        }
        let damp = 1.0 + (damp - 1.0) * edge;
        let f = q - q.floor();
        let w = f * f * (Vec2::splat(3.0) - f * 2.0);
        let mut wet = 0.0;
        let mut local_depth = 0.0;
        for (y, wy) in [1.0 - w.y, w.y].into_iter().enumerate() {
            for (x, wx) in [1.0 - w.x, w.x].into_iter().enumerate() {
                let cx = (cell.x + x as i32).clamp(0, 63);
                let cy = (cell.y + y as i32).clamp(0, 63);
                let [bottom, plane] = ground.heights[(cy * 64 + cx) as usize];
                if plane == level {
                    local_depth += wx * wy * (level - bottom);
                }
                let mut column = f32::INFINITY;
                for j in -1..=1 {
                    for i in -1..=1 {
                        let [bed, plane] = ground.heights[((cy + j).clamp(0, 63) * 64 + (cx + i).clamp(0, 63)) as usize];
                        column = column.min(if bed.is_finite() && plane == level { plane - bed } else { 0.0 });
                    }
                }
                wet += wx * wy * crate::water_effects::coast_column(column);
            }
        }
        let connected = 1. - smooth(7., 15., d);
        let column = wet + (1. - wet) * connected;
        let mut train = h * weight;
        if d > 2. && local_depth > 0.001 && train < -0.60 * local_depth {
            let excess = -train - 0.60 * local_depth;
            let span = 0.32 * local_depth;
            let limited = -0.60 * local_depth - span * excess / (span + excess);
            train += (limited - train) * smooth(2., 7., d);
        }
        wave * damp + glam::Vec3::Z * (train * column * (1. - damp))
    };
    let mut source = p;
    for _ in 0..4 {
        source = p - sample(source).truncate();
    }
    Some(level + sample(source).z)
}

#[cfg(test)]
#[path = "ocean_shoreward_tests.rs"]
mod tests;

//! Render-only coast continuation. Never inserted into heightmaps or floor queries.
//! Received metre attachments and conforming adaptive offshore/deep geometry.
use super::terrain::{self, Composition, EdgeHeights, Heightmap};
use glam::{DVec2, Vec2, Vec3};

pub const SUPPORT: f64 = 512.0;
pub const MAX_CHUNKS: usize = 128;
/// Reserve replacement room: complete tile groups publish atomically.
pub const ACTIVE_CHUNKS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub min: DVec2,
    pub max: DVec2,
}
impl Rect {
    pub fn contains(self, p: DVec2) -> bool {
        p.cmpge(self.min).all() && p.cmplt(self.max).all()
    }
    /// Conservative square-domain broadphase, also used by scene protection.
    pub fn distance(self, p: DVec2) -> f64 {
        (p - p.clamp(self.min, self.max)).abs().max_element()
    }
    /// Rounded geometry/weight/frame metric; never used to cull protection.
    fn radial_distance(self, p: DVec2) -> f64 {
        (p - p.clamp(self.min, self.max)).length()
    }
}

#[derive(Clone, PartialEq)]
pub struct Source {
    pub handle: u64,
    pub rect: Rect,
    pub water: f32,
    pub comp: Composition,
    // Four received boundary polylines and their one-metre inward rows.
    pub edge: [Vec<Option<[f32; 2]>>; 4],
    // Outward grade measured across an interior terrain patch. The last drawn
    // east/north metre can be clamped flat even on a sloping beach.
    grade: [Vec<f32>; 4],
    // Original diagonal stencil, without modifying received terrain.
    pub boundary_normals: [Vec<Vec3>; 4],
}
impl Source {
    pub fn new(handle: u64, hm: &Heightmap, edges: &EdgeHeights, comp: Composition, water: f32) -> Self {
        let w = hm.size_x as i32;
        let h = hm.size_y as i32;
        let mut edge: [Vec<Option<[f32; 2]>>; 4] = Default::default();
        for (side, values) in edge.iter_mut().enumerate() {
            let n = if side < 2 { h } else { w };
            *values = (0..=n)
                .map(|t| {
                    let (x, y, ix, iy) = match side {
                        0 => (0, t, 1, t),
                        1 => (w, t, w - 1, t),
                        2 => (t, 0, t, 1),
                        _ => (t, h, t, h - 1),
                    };
                    // Validate the clamped local samples before using the renderer's
                    // outer-vertex helper. East/north may be at size, not size-1.
                    let local = |x: i32, y: i32| hm.received_height(x.clamp(0, w - 1) as u32, y.clamp(0, h - 1) as u32);
                    local(x, y)?;
                    let inner = local(ix, iy)?;
                    let height = edges.height(hm, x, y);
                    (height.is_finite() && inner.is_finite()).then_some([
                        height,
                        (height as f64 - inner as f64).clamp(f32::MIN as f64, f32::MAX as f64) as f32,
                    ])
                })
                .collect();
        }
        let mut boundary_normals: [Vec<Vec3>; 4] = Default::default();
        for (side, normals) in boundary_normals.iter_mut().enumerate() {
            let n = if side < 2 { h } else { w };
            *normals = (0..=n)
                .map(|t| {
                    let (x, y) = match side {
                        0 => (0, t),
                        1 => (w, t),
                        2 => (t, 0),
                        _ => (t, h),
                    };
                    terrain::terrain_normal(hm, x, y)
                })
                .collect();
        }
        let grade = std::array::from_fn(|side| {
            edge[side]
                .iter()
                .enumerate()
                .map(|(t, row)| {
                    let Some([height, tangent]) = *row else { return 0.0 };
                    let t = t as i32;
                    let (x, y) = match side {
                        0 => (12, t),
                        1 => (w - 12, t),
                        2 => (t, 12),
                        _ => (t, h - 12),
                    };
                    hm.received_height(x.clamp(0, w - 1) as u32, y.clamp(0, h - 1) as u32)
                        .filter(|z| z.is_finite())
                        .map_or(tangent, |inland| ((f64::from(height) - f64::from(inland)) / 12.0) as f32)
                })
                .collect()
        });
        let min = DVec2::new(comp.origin_x, comp.origin_y);
        Self {
            handle,
            rect: Rect {
                min,
                max: min + DVec2::new(w as f64, h as f64),
            },
            water,
            comp,
            edge,
            grade,
            boundary_normals,
        }
    }
    /// Exterior profiles descend monotonically from interpolated edge samples.
    /// The offshore blend uses positive weights and the deep datum is lower.
    /// Include f32 rounding at the high end before rejecting overhead draws.
    pub fn maximum_exterior_height(&self) -> f64 {
        let peak = self
            .edge
            .iter()
            .flatten()
            .flatten()
            .map(|[h, _]| *h)
            .fold(f32::NEG_INFINITY, f32::max);
        f64::from(peak.next_up())
    }
    pub fn has_received_edge(&self) -> bool {
        self.edge
            .iter()
            .any(|side| side.windows(2).any(|edge| edge.iter().all(Option::is_some)))
    }
    #[cfg(test)]
    pub fn has_complete_boundary(&self) -> bool {
        self.edge.iter().all(|side| !side.is_empty() && side.iter().all(Option::is_some))
    }
    fn boundary(&self, p: DVec2) -> Option<(f32, f32, f32)> {
        let q = p.clamp(self.rect.min, self.rect.max);
        let local = q - self.rect.min;
        let d = p - q;
        let side = if d.x < 0.0 {
            0
        } else if d.x > 0.0 {
            1
        } else if d.y < 0.0 {
            2
        } else if d.y > 0.0 {
            3
        } else if local.x == 0.0 {
            0
        } else if q.x == self.rect.max.x {
            1
        } else if local.y == 0.0 {
            2
        } else {
            3
        };
        let sample = |s: usize, t: f64| -> Option<[f32; 3]> {
            let e = &self.edge[s];
            let i = (t.floor() as usize).min(e.len().checked_sub(1)?);
            let [h, slope] = e[i]?;
            let a = [h, slope, self.grade[s][i]];
            let f = t.fract() as f32;
            if f == 0.0 {
                return Some(a);
            }
            let j = (i + 1).min(e.len() - 1);
            let [h, slope] = e[j]?;
            let b = [h, slope, self.grade[s][j]];
            Some([0, 1, 2].map(|i| (a[i] as f64 * (1.0 - f as f64) + b[i] as f64 * f as f64) as f32))
        };
        let along = if side < 2 { local.y } else { local.x };
        let [height, mut slope, mut grade] = sample(side, along)?;
        // At convex corners project the inward derivatives onto the radial
        // outward direction using the profile's Euclidean metric. Exact side
        // profile values meet on either axis; no overlapping corner strips.
        if d.x != 0.0 && d.y != 0.0 {
            let sx = if d.x < 0.0 { 0 } else { 1 };
            let sy = if d.y < 0.0 { 2 } else { 3 };
            let a = sample(sx, local.y)?;
            let b = sample(sy, local.x)?;
            let radial = |i: usize| {
                ((a[i] as f64 * d.x.abs() + b[i] as f64 * d.y.abs()) / d.length()).clamp(f32::MIN as f64, f32::MAX as f64) as f32
            };
            slope = radial(1);
            grade = radial(2);
        }
        Some((height, slope, grade))
    }
    fn boundary_normal(&self, p: DVec2) -> Vec3 {
        let q = p.clamp(self.rect.min, self.rect.max);
        let local = q - self.rect.min;
        // Corner sides store the identical original stencil.
        let side = if q.x == self.rect.min.x {
            0
        } else if q.x == self.rect.max.x {
            1
        } else if q.y == self.rect.min.y {
            2
        } else {
            3
        };
        let t = if side < 2 { local.y } else { local.x };
        let values = &self.boundary_normals[side];
        let i = (t.floor() as usize).min(values.len() - 1);
        let a = values[i];
        let f = t.fract() as f32;
        if f == 0.0 {
            a
        } else {
            a.lerp(values[(i + 1).min(values.len() - 1)], f).normalize_or(Vec3::Z)
        }
    }
    fn profile(&self, p: DVec2, deep: f32) -> Option<f32> {
        let d = self.rect.radial_distance(p) as f32;
        if d > SUPPORT as f32 {
            return None;
        }
        // Normal stencils can enter the first interior metre. Use the same
        // boundary/inward row rather than accidentally sampling another edge.
        if d == 0.0 && p.cmpgt(self.rect.min).all() && p.cmplt(self.rect.max).all() {
            let gaps = [
                p.x - self.rect.min.x,
                self.rect.max.x - p.x,
                p.y - self.rect.min.y,
                self.rect.max.y - p.y,
            ];
            let side = (0..4).min_by(|&a, &b| gaps[a].total_cmp(&gaps[b]))?;
            let mut q = p;
            match side {
                0 => q.x = self.rect.min.x,
                1 => q.x = self.rect.max.x,
                2 => q.y = self.rect.min.y,
                _ => q.y = self.rect.max.y,
            }
            let (h, slope, _) = self.boundary(q)?;
            return Some((h as f64 - slope as f64 * gaps[side]).clamp(f32::MIN as f64, f32::MAX as f64) as f32);
        }
        let (h, slope, grade) = self.boundary(p)?;
        let z = profile_to(h, slope, grade, self.water, d, deep);
        z.is_finite().then_some(z)
    }
}

fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
/// Monotone C1 descent across a beach or cliff toe to the common offshore datum.
/// Incoming uphill/extreme slopes are intentionally not preserved when unsafe.
fn profile_to(h: f32, s: f32, grade: f32, water: f32, d: f32, deep: f32) -> f32 {
    if d <= 0.0 {
        return h;
    }
    if d >= SUPPORT as f32 {
        return deep;
    }
    // f64 intermediates handle finite f32 extremes without overflow.
    let (h, deep, water, s, d) = (h as f64, deep as f64, water as f64, s as f64, d as f64);
    let toe = deep.max((h - 2.0).min(water - 6.0));
    // The distance to the submerged toe is set by the amount of relief and
    // the grade coming out of this beach. A 10 m plateau with a flat edge
    // needs a wide apron. A cliff with a steep inland grade gets a shorter
    // one. Keep the immediate edge tangent for the seam Hermite below.
    let coast_grade = (-f64::from(grade)).clamp(0.16, 0.80);
    let width = ((h - toe) / coast_grade).clamp(32.0, 120.0);
    let first = (toe - h) / width;
    let offshore = (deep - toe) / (SUPPORT - width);
    // Sufficient monotonicity: normalized endpoint derivatives sum to <=3,
    // so every interval between Bezier control points is nonpositive.
    let shared = offshore.max(3.0 * first).min(0.0);
    let incoming = s.min(0.0).max(3.0 * first - shared);
    let (a, b, m0, m1, length, t) = if d <= width {
        (h, toe, incoming, shared, width, d / width)
    } else {
        (toe, deep, shared, 0.0, SUPPORT - width, (d - width) / (SUPPORT - width))
    };
    let u = 1.0 - t;
    (u * u * u * a + 3.0 * u * u * t * (a + length * m0 / 3.0) + 3.0 * u * t * t * (b - length * m1 / 3.0) + t * t * t * b) as f32
}

#[path = "coastal_footprints.rs"]
mod footprints;
pub(crate) use footprints::{MAX_FOOTPRINTS, compact_footprints, sort_footprints};

#[path = "coastal_strips.rs"]
pub(crate) mod strips;

#[path = "coastal_continuous.rs"]
mod continuous;
pub use continuous::{Builder, DOMAIN_HALF, Mesh};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provenance {
    Provisional,
    ConfirmedVoid,
}
#[derive(Clone, Copy, Debug)]
pub struct BedSample {
    pub height: f32,
    pub water: f32,
    pub provenance: Provenance,
    pub generation: u64,
}

impl Source {
    fn composition(&self, q: Vec2, height: f32) -> [f32; 2] {
        // Only authored thresholds clamp at the footprint. Both noise fields
        // continue at actual generated XY, and layer mixing uses generated Z.
        [
            self.comp
                .coastal_value_size((self.rect.max - self.rect.min).as_vec2(), q.x, q.y, height),
            self.comp.blend_noise(q.x, q.y),
        ]
    }
}

pub fn received_ground(world: &super::World, p: Vec3) -> Option<f32> {
    for r in world.regions.values() {
        let off = world.region_offset(r.handle)?;
        let q = (p - off).truncate();
        if q.x < 0.0 || q.y < 0.0 || q.x >= r.heightmap.size_x as f32 || q.y >= r.heightmap.size_y as f32 {
            continue;
        }
        let x = q.x.floor() as u32;
        let y = q.y.floor() as u32;
        let hm = &r.heightmap;
        for (x, y) in [
            (x, y),
            ((x + 1).min(hm.size_x - 1), y),
            (x, (y + 1).min(hm.size_y - 1)),
            ((x + 1).min(hm.size_x - 1), (y + 1).min(hm.size_y - 1)),
        ] {
            hm.received_height(x, y).filter(|h| h.is_finite())?;
        }
        return Some(hm.sample(q.x, q.y));
    }
    None
}

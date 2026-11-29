//! Incremental, finite-domain seabed. All leaf boundaries are split at the union
//! of neighboring endpoints before triangulation; no skirts or T junctions.
use super::*;
use aurora_render::{SkinVertex, Vertex};
use std::collections::{BTreeMap, BTreeSet};

/// Matches the existing water background half extent, in main-origin coordinates.
pub const DOMAIN_HALF: i64 = 16384;
pub const MAX_PAYLOAD: usize = 8 * 1024 * 1024;
const MAX_LEAVES: usize = 32768;
const MAX_VISITS: usize = 262144;
const BATCH_VERTICES: usize = 8192;
const MAX_EDGE_POINTS: usize = 512;
/// Conservative CPU accounting, not process RSS: query leaves128 bytes,
/// edge points64 bytes, edge lines256 bytes; Vec capacities count real slots.
const MAX_QUERY_BYTES: usize = 4 * 1024 * 1024;
const MAX_CPU_LEDGER: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug)]
struct Cell {
    x: i64,
    y: i64,
    size: i64,
}
impl Cell {
    fn rect(self) -> Rect {
        Rect {
            min: DVec2::new(self.x as f64, self.y as f64),
            max: DVec2::new((self.x + self.size) as f64, (self.y + self.size) as f64),
        }
    }
}
fn intersects(a: Rect, b: Rect) -> bool {
    a.min.cmplt(b.max).all() && a.max.cmpgt(b.min).all()
}
// Deliberately conservative Chebyshev broadphase: never under-refine the
// rounded Euclidean support or the received metre-detail seam.
fn separation(a: Rect, b: Rect) -> f64 {
    (a.min - b.max).max(b.min - a.max).max(DVec2::ZERO).max_element()
}

pub struct Mesh {
    pub handle: u64,
    pub water: f32,
    pub vertices: Vec<Vertex>,
    pub frames: Vec<SkinVertex>,
    pub indices: Vec<u16>,
    pub min: Vec3,
    pub max: Vec3,
    pub(super) origin: DVec2,
    pub(super) domain_min: DVec2,
    /// Canonical dyadic leaf (relative x,y,size) -> complete fan index range.
    pub(super) cells: BTreeMap<[i64; 3], [usize; 2]>,
}
impl Mesh {
    /// Apply the same triangle selection to the draw indices and the leaf lookup.
    /// Cells are emitted in traversal order; the spatial BTreeMap is not index order.
    pub fn retain_triangles(&mut self, keep: &[bool]) {
        assert_eq!(keep.len() * 3, self.indices.len());
        let mut offsets = Vec::with_capacity(keep.len() + 1);
        let mut write = 0;
        for (i, &wanted) in keep.iter().enumerate() {
            offsets.push(write);
            if wanted {
                self.indices.copy_within(i * 3..i * 3 + 3, write);
                write += 3;
            }
        }
        offsets.push(write);
        self.indices.truncate(write);
        self.cells.retain(|_, span| {
            *span = [offsets[span[0] / 3], offsets[span[1] / 3]];
            span[0] < span[1]
        });
    }

    pub fn sample(&self, local: Vec2) -> Option<f32> {
        let mut budget = usize::MAX;
        self.sample_budgeted(local, &mut budget)
    }
    /// Shared exact query; support workers charge every leaf lookup/triangle.
    pub fn sample_budgeted(&self, local: Vec2, budget: &mut usize) -> Option<f32> {
        if local.cmplt(self.min.truncate()).any() || local.cmpgt(self.max.truncate()).any() {
            return None;
        }
        let g = local.as_dvec2() + self.origin - self.domain_min;
        for level in 0..=15 {
            *budget = budget.checked_sub(1)?;
            let size = 1i64 << level;
            let key = [
                (g.x / size as f64).floor() as i64 * size,
                (g.y / size as f64).floor() as i64 * size,
                size,
            ];
            let Some(&[start, end]) = self.cells.get(&key) else { continue };
            for tri in self.indices[start..end].as_chunks::<3>().0 {
                *budget = budget.checked_sub(1)?;
                let a = Vec3::from_array(self.vertices[tri[0] as usize].pos);
                let b = Vec3::from_array(self.vertices[tri[1] as usize].pos);
                let c = Vec3::from_array(self.vertices[tri[2] as usize].pos);
                let u = b.truncate() - a.truncate();
                let v = c.truncate() - a.truncate();
                let p = local - a.truncate();
                let det = u.perp_dot(v);
                if det <= 0.0 {
                    continue;
                }
                let x = p.perp_dot(v) / det;
                let y = u.perp_dot(p) / det;
                if x >= -1e-5 && y >= -1e-5 && x + y <= 1.00001 {
                    // Same submitted triangle interpolation, with finite intermediates
                    // even when opposite source/deep f32 extremes meet.
                    let z = a.z as f64 + x as f64 * (b.z as f64 - a.z as f64) + y as f64 * (c.z as f64 - a.z as f64);
                    return Some(z.clamp(f32::MIN as f64, f32::MAX as f64) as f32);
                }
            }
        }
        None
    }
    /// Retained CPU storage ledger, with conservative B-tree slot charges.
    pub fn cpu_ledger(&self) -> usize {
        self.vertices.capacity() * std::mem::size_of::<Vertex>()
            + self.frames.capacity() * std::mem::size_of::<SkinVertex>()
            + self.indices.capacity() * 2
            + self.cells.len() * 128
    }
    pub fn payload(&self) -> usize {
        self.vertices.len() * (std::mem::size_of::<Vertex>() + std::mem::size_of::<SkinVertex>()) + self.indices.len() * 2
    }
}
#[derive(Default)]
struct Raw {
    vertices: Vec<Vertex>,
    frames: Vec<SkinVertex>,
    indices: Vec<u16>,
    cells: BTreeMap<[i64; 3], [usize; 2]>,
}

/// Offshore bands whose projected edge is missing a height sample. Do not
/// fabricate attachments from the heightmap's zero-initialized patches.
/// At a corner both sides must be present for the radial profile.
fn unreceived_bands(s: &Source) -> Vec<Rect> {
    let mut bands = Vec::new();
    for (side, edge) in s.edge.iter().enumerate() {
        let along = usize::from(side < 2);
        let across = 1 - along;
        let mut cursor = 0;
        while cursor < edge.len() {
            if edge[cursor].is_some() {
                cursor += 1;
                continue;
            }
            let start = cursor;
            while cursor < edge.len() && edge[cursor].is_none() {
                cursor += 1;
            }
            let mut band = s.rect;
            band.min[along] += if start == 0 { -SUPPORT } else { (start - 1) as f64 };
            band.max[along] = if cursor == edge.len() {
                s.rect.max[along] + SUPPORT
            } else {
                s.rect.min[along] + cursor as f64
            };
            if side % 2 == 0 {
                band.max[across] = s.rect.min[across];
                band.min[across] -= SUPPORT;
            } else {
                band.min[across] = s.rect.max[across];
                band.max[across] += SUPPORT;
            }
            bands.push(band);
        }
    }
    bands
}

pub struct Builder {
    sources: Vec<Source>,
    occupied: Vec<Rect>,
    unreceived: Vec<Vec<Rect>>,
    root: Cell,
    deep: f32,
    queue: Vec<Cell>,
    leaves: Vec<Cell>,
    visits: usize,
    phase: u8,
    cursor: usize,
    edge_points: usize,
    horizontal: BTreeMap<i64, BTreeSet<i64>>,
    vertical: BTreeMap<i64, BTreeSet<i64>>,
    raw: BTreeMap<usize, Raw>,
    meshes: Vec<Mesh>,
    payload: usize,
    coarsening: u8,
    pub failed: Option<&'static str>,
    pub steps: usize,
}
impl Builder {
    pub fn new(sources: Vec<Source>, occupied: Vec<Rect>, domain_min: DVec2) -> Self {
        let root = Cell {
            x: domain_min.x as i64,
            y: domain_min.y as i64,
            size: DOMAIN_HALF * 2,
        };
        let mut deep = f32::INFINITY;
        let mut valid =
            !sources.is_empty() && sources.len() <= 16 && occupied.len() <= super::MAX_FOOTPRINTS && domain_min.fract() == DVec2::ZERO;
        for r in &occupied {
            valid &= r.min.is_finite() && r.max.is_finite() && r.min.fract() == DVec2::ZERO && r.max.fract() == DVec2::ZERO;
        }
        let mut edge_count = 0;
        for s in &sources {
            valid &= s.water.is_finite() && s.has_received_edge();
            deep = deep.min(s.water - 128.0);
            for (side, e) in s.edge.iter().enumerate() {
                valid &= s.boundary_normals[side].len() == e.len() && s.boundary_normals[side].iter().all(|n| n.is_finite());
                valid &= !e.is_empty();
                edge_count += e.len();
                for v in e {
                    if let Some([h, slope]) = v {
                        valid &= h.is_finite() && slope.is_finite();
                        deep = deep.min(((*h as f64).min(*h as f64 + 2.0 * *slope as f64) - 4.0).max(f32::MIN as f64) as f32);
                    }
                }
            }
            // boundary() combines BOTH inward derivatives at a convex corner.
            // Bound the most negative combined shoulder, not just either side.
            for (xs, xi, ys, yi) in [
                (0, 0, 2, 0),
                (0, s.edge[0].len().saturating_sub(1), 3, 0),
                (1, 0, 2, s.edge[2].len().saturating_sub(1)),
                (1, s.edge[1].len().saturating_sub(1), 3, s.edge[3].len().saturating_sub(1)),
            ] {
                if let (Some(Some([hx, sx])), Some(Some([hy, sy]))) = (s.edge[xs].get(xi), s.edge[ys].get(yi)) {
                    deep = deep
                        .min(((hx.min(*hy) as f64) + 2.0 * (sx.min(0.0) as f64 + sy.min(0.0) as f64) - 2.0).max(f32::MIN as f64) as f32);
                }
            }
        }
        valid &= deep.is_finite() && edge_count <= 131072;
        let unreceived = sources.iter().map(unreceived_bands).collect();
        Self {
            sources,
            occupied,
            unreceived,
            root,
            deep,
            queue: vec![root],
            leaves: Vec::new(),
            visits: 0,
            phase: 0,
            cursor: 0,
            edge_points: 0,
            horizontal: BTreeMap::new(),
            vertical: BTreeMap::new(),
            raw: BTreeMap::new(),
            meshes: Vec::new(),
            payload: 0,
            coarsening: 0,
            failed: (!valid).then_some("incomplete/oversized source boundary or footprint metadata"),
            steps: 0,
        }
    }
    fn retry(&mut self, reason: &'static str) {
        if self.coarsening >= 3 {
            self.failed = Some(reason);
            return;
        }
        self.coarsening += 1;
        self.queue = vec![self.root];
        self.leaves.clear();
        self.visits = 0;
        self.phase = 0;
        self.cursor = 0;
        self.edge_points = 0;
        self.horizontal.clear();
        self.vertical.clear();
        self.raw.clear();
        self.meshes.clear();
        self.payload = 0;
    }
    fn height(&self, p: DVec2) -> f32 {
        let mut sum = 0.0f64;
        let mut weight = 0.0f64;
        for s in &self.sources {
            let d = s.rect.radial_distance(p);
            if d >= SUPPORT {
                continue;
            }
            let Some(h) = s.profile(p, self.deep) else { continue };
            if d < 1e-8 {
                return h;
            }
            let w = (1.0 - d / SUPPORT).powi(2) / d.powi(2);
            sum += w * f64::from(h);
            weight += w;
        }
        // Average heights directly: subtracting an extreme deep datum would
        // erase small nearshore heights through catastrophic cancellation.
        // Each source profile tends to exactly the same datum, including where
        // the last compact support ends; there is no source-order fallback.
        if weight > 0.0 { (sum / weight) as f32 } else { self.deep }
    }
    /// World-point frame independent of triangle fans, owners and batches.
    fn frame(&self, p: DVec2) -> (Vec3, Vec3, f32) {
        let e = 0.25;
        let dx = (self.height(p + DVec2::X * e) as f64 - self.height(p - DVec2::X * e) as f64) / (2.0 * e);
        let dy = (self.height(p + DVec2::Y * e) as f64 - self.height(p - DVec2::Y * e) as f64) / (2.0 * e);
        // f64 normalization avoids overflow at extreme finite source heights.
        let generated = glam::DVec3::new(-dx, -dy, 1.0).normalize().as_vec3();
        let nearest = self
            .sources
            .iter()
            .min_by(|a, b| {
                a.rect
                    .radial_distance(p)
                    .total_cmp(&b.rect.radial_distance(p))
                    .then(a.handle.cmp(&b.handle))
            })
            .expect("validated sources");
        let d = nearest.rect.radial_distance(p) as f32;
        let normal = if d == 0.0 {
            nearest.boundary_normal(p)
        } else if d < 4.0 {
            nearest.boundary_normal(p).lerp(generated, ease(d / 4.0)).normalize_or(generated)
        } else {
            generated
        };
        let u = glam::DVec3::new(1.0, 0.0, dx).normalize().as_vec3();
        let projected = u - normal * normal.dot(u);
        let tangent = if projected.length_squared() > 1e-12 {
            projected.normalize()
        } else {
            Vec3::Y.cross(normal).normalize_or(Vec3::X)
        };
        let v = glam::DVec3::new(0.0, 1.0, dy).normalize().as_vec3();
        let hand = if normal.cross(tangent).dot(v) < 0.0 { -1.0 } else { 1.0 };
        (normal, tangent, hand)
    }
    fn visit(&mut self, c: Cell) {
        self.visits += 1;
        if self.visits > MAX_VISITS {
            self.retry("topology visit budget");
            return;
        }
        let r = c.rect();
        if self.occupied.iter().any(|o| r.min.cmpge(o.min).all() && r.max.cmple(o.max).all()) {
            return;
        }
        let cut = self.occupied.iter().any(|o| intersects(r, *o));
        let d = self.sources.iter().map(|s| separation(r, s.rect)).fold(f64::INFINITY, f64::min);
        let target = if d <= 2.0 {
            1
        } else if d <= 8.0 {
            2
        } else if d <= 32.0 {
            4
        } else if d <= 96.0 {
            8
        } else if d <= 256.0 {
            16
        } else if d < SUPPORT {
            32
        } else {
            c.size
        };
        // Never coarsen the received seam or the finite cliff bevel.
        let target = if d <= 8.0 || d >= SUPPORT {
            target
        } else {
            (target << self.coarsening).min(128)
        };
        if c.size > 1 && (cut || c.size > target) {
            let h = c.size / 2;
            for (x, y) in [(c.x, c.y), (c.x + h, c.y), (c.x, c.y + h), (c.x + h, c.y + h)] {
                self.queue.push(Cell { x, y, size: h });
            }
        } else {
            // Integral footprints imply a one-metre leaf cannot be partly cut.
            if cut {
                self.failed = Some("nonconforming occupied footprint");
                return;
            }
            self.leaves.push(c);
            if self.leaves.len() > MAX_LEAVES {
                self.retry("irreducible boundary/leaf budget");
            }
        }
    }
    fn edges(&mut self, c: Cell) {
        for y in [c.y, c.y + c.size] {
            let line = self.horizontal.entry(y).or_default();
            for x in [c.x, c.x + c.size] {
                self.edge_points += usize::from(line.insert(x));
            }
        }
        for x in [c.x, c.x + c.size] {
            let line = self.vertical.entry(x).or_default();
            for y in [c.y, c.y + c.size] {
                self.edge_points += usize::from(line.insert(y));
            }
        }
    }
    fn boundary(&self, c: Cell) -> Vec<DVec2> {
        let mut p = Vec::new();
        for &x in self.horizontal[&c.y].range(c.x..c.x + c.size) {
            p.push(DVec2::new(x as f64, c.y as f64));
        }
        for &y in self.vertical[&(c.x + c.size)].range(c.y..c.y + c.size) {
            p.push(DVec2::new((c.x + c.size) as f64, y as f64));
        }
        for &x in self.horizontal[&(c.y + c.size)].range(c.x + 1..=c.x + c.size).rev() {
            p.push(DVec2::new(x as f64, (c.y + c.size) as f64));
        }
        for &y in self.vertical[&c.x].range(c.y + 1..=c.y + c.size).rev() {
            p.push(DVec2::new(c.x as f64, y as f64));
        }
        p
    }
    fn emit(&mut self, c: Cell) {
        let mut points = self.boundary(c);
        if points.len() > MAX_EDGE_POINTS {
            self.retry("conforming edge budget");
            return;
        }
        let centre = (c.rect().min + c.rect().max) * 0.5;
        let owner = (0..self.sources.len())
            .min_by(|&a, &b| {
                self.sources[a]
                    .rect
                    .radial_distance(centre)
                    .total_cmp(&self.sources[b].rect.radial_distance(centre))
                    .then(self.sources[a].handle.cmp(&self.sources[b].handle))
            })
            .expect("validated sources");
        // Coarse offshore cells can span a gap even when both endpoints
        // are received. Omit the whole crossing cell until the patch arrives.
        if self.unreceived[owner].iter().any(|band| intersects(c.rect(), *band)) {
            return;
        }
        if self
            .raw
            .get(&owner)
            .is_some_and(|r| r.vertices.len() + points.len() + 1 > BATCH_VERTICES)
            && !self.flush(owner)
        {
            return;
        }
        if self.failed.is_some() {
            return;
        }
        let n = points.len();
        points.push(centre);
        let s = &self.sources[owner];
        let mut vertices = Vec::with_capacity(n + 1);
        let mut frames = Vec::with_capacity(n + 1);
        for p in points {
            let z = self.height(p);
            let (normal, tangent, hand) = self.frame(p);
            let local = (p - s.rect.min).as_vec2();
            let mut vertex = Vertex::new([local.x, local.y, z], normal.to_array(), s.composition(local, z));
            vertex.normal[3] = aurora_render::pack_snorm(hand);
            vertices.push(vertex);
            frames.push(aurora_render::pack_terrain_frame(normal, tangent));
        }
        self.payload += (n + 1) * (std::mem::size_of::<Vertex>() + std::mem::size_of::<SkinVertex>()) + n * 6;
        if self.payload > MAX_PAYLOAD {
            self.retry("eight MiB geometry budget");
            return;
        }
        let r = self.raw.entry(owner).or_default();
        let base = r.vertices.len() as u16;
        let start = r.indices.len();
        r.vertices.extend(vertices);
        r.frames.extend(frames);
        for j in 0..n {
            r.indices.extend([base + n as u16, base + j as u16, base + ((j + 1) % n) as u16]);
        }
        r.cells
            .insert([c.x - self.root.x, c.y - self.root.y, c.size], [start, r.indices.len()]);
    }
    fn flush(&mut self, owner: usize) -> bool {
        if self.meshes.len() >= ACTIVE_CHUNKS {
            self.retry("irreducible material batch budget");
            return false;
        }
        let Some(r) = self.raw.remove(&owner) else { return true };
        let s = &self.sources[owner];
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for v in &r.vertices {
            let p = Vec3::from_array(v.pos);
            min = min.min(p);
            max = max.max(p);
        }
        self.meshes.push(Mesh {
            handle: s.handle,
            water: s.water,
            vertices: r.vertices,
            frames: r.frames,
            indices: r.indices,
            min,
            max,
            origin: s.rect.min,
            domain_min: self.root.rect().min,
            cells: r.cells,
        });
        true
    }
    fn cpu_ledger(&self) -> usize {
        let geometry = self.meshes.iter().map(Mesh::cpu_ledger).sum::<usize>()
            + self
                .raw
                .values()
                .map(|r| {
                    r.vertices.capacity() * std::mem::size_of::<Vertex>()
                        + r.frames.capacity() * std::mem::size_of::<SkinVertex>()
                        + r.indices.capacity() * 2
                        + r.cells.len() * 128
                })
                .sum::<usize>();
        geometry
            + (self.leaves.capacity() + self.queue.capacity()) * std::mem::size_of::<Cell>()
            + self.edge_points * 64
            + (self.horizontal.len() + self.vertical.len()) * 256
            // Charge the retained scene snapshot plus this builder clone.
            + self
                .sources
                .iter()
                .flat_map(|s| s.edge.iter())
                .map(|e| 2 * e.capacity() * std::mem::size_of::<Option<[f32; 2]>>())
                .sum::<usize>()
            + self
                .sources
                .iter()
                .flat_map(|s| s.boundary_normals.iter())
                .map(|e| 2 * e.capacity() * std::mem::size_of::<Vec3>())
                .sum::<usize>()
            + 2 * self.sources.capacity() * std::mem::size_of::<Source>()
            + self.occupied.capacity() * std::mem::size_of::<Rect>()
            + self.unreceived.capacity() * std::mem::size_of::<Vec<Rect>>()
            + self.unreceived.iter().map(|bands| bands.capacity() * std::mem::size_of::<Rect>()).sum::<usize>()
    }
    /// Bounded topology/edge work and at most512 emitted leaves per frame.
    /// Returns complete meshes only; failed/retried plans never publish a prefix.
    pub fn step(&mut self) -> Option<Result<Vec<Mesh>, &'static str>> {
        self.steps += 1;
        if let Some(reason) = self.failed {
            return Some(Err(reason));
        }
        let budget = if self.phase == 2 { 512 } else { 1024 };
        let started = std::time::Instant::now();
        for work in 0..budget {
            // A leaf/final frame-pack remains indivisible. This is a soft CPU
            // deadline, in addition to the hard topology/vertex/payload bounds.
            if work > 0 && started.elapsed() >= std::time::Duration::from_millis(2) {
                break;
            }
            if self.failed.is_some() {
                break;
            }
            match self.phase {
                0 => {
                    if let Some(c) = self.queue.pop() {
                        self.visit(c)
                    } else {
                        self.phase = 1;
                        self.cursor = 0;
                    }
                }
                1 => {
                    if let Some(&c) = self.leaves.get(self.cursor) {
                        self.edges(c);
                        self.cursor += 1;
                    } else {
                        self.phase = 2;
                        self.cursor = 0;
                        break;
                    }
                }
                2 => {
                    if let Some(&c) = self.leaves.get(self.cursor) {
                        self.cursor += 1;
                        self.emit(c);
                    } else {
                        self.phase = 3;
                        break;
                    }
                }
                _ => {
                    if let Some(&owner) = self.raw.keys().next() {
                        self.flush(owner);
                        break;
                    } else {
                        return Some(Ok(std::mem::take(&mut self.meshes)));
                    }
                }
            }
        }
        if self.cpu_ledger() > MAX_CPU_LEDGER || self.leaves.len() * 128 > MAX_QUERY_BYTES {
            self.retry("CPU topology/query accounting budget");
        }
        self.failed.map(Err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn source(origin: DVec2, size: u32, handle: u64) -> Source {
        let mut hm = Heightmap::new(size, size);
        hm.patch_received.fill(true);
        for y in 0..size {
            for x in 0..size {
                hm.heights[(y * size + x) as usize] = 12.0 + 0.02 * x as f32 + 0.01 * y as f32;
            }
        }
        Source::new(
            handle,
            &hm,
            &EdgeHeights::default(),
            Composition {
                start_height: [0.0; 4],
                height_range: [40.0; 4],
                origin_x: origin.x,
                origin_y: origin.y,
            },
            20.0,
        )
    }
    fn finish(mut b: Builder) -> Vec<Mesh> {
        let start = std::time::Instant::now();
        let mut slow = std::time::Duration::ZERO;
        let mut peak_cpu = b.cpu_ledger();
        for _ in 0..10000 {
            let t = std::time::Instant::now();
            let result = b.step();
            peak_cpu = peak_cpu.max(b.cpu_ledger());
            slow = slow.max(t.elapsed());
            if let Some(result) = result {
                let meshes = result.unwrap();
                eprintln!(
                    "coast continuous: {} steps {:?} total {:?} max step, {} meshes {} GPU bytes {} triangles coarsening{} peak CPU ledger {} retained CPU ledger {}",
                    b.steps,
                    start.elapsed(),
                    slow,
                    meshes.len(),
                    meshes.iter().map(Mesh::payload).sum::<usize>(),
                    meshes.iter().map(|m| m.indices.len() / 3).sum::<usize>(),
                    b.coarsening,
                    peak_cpu,
                    meshes.iter().map(Mesh::cpu_ledger).sum::<usize>()
                );
                assert!(meshes.len() <= ACTIVE_CHUNKS);
                assert!(meshes.iter().map(Mesh::payload).sum::<usize>() <= MAX_PAYLOAD);
                return meshes;
            }
        }
        panic!("builder did not complete");
    }
    fn sample(meshes: &[Mesh], p: DVec2) -> Option<f32> {
        meshes.iter().find_map(|m| m.sample((p - m.origin).as_vec2()))
    }
    #[test]
    fn water_coast_partial_source_reserves_its_footprint_without_vetoing_received_coast() {
        let ready = source(DVec2::ZERO, 64, 1);
        let mut hm = Heightmap::new(64, 64);
        let capture = |hm: &Heightmap| {
            Source::new(
                2,
                hm,
                &EdgeHeights::default(),
                Composition {
                    origin_x: 64.,
                    ..ready.comp
                },
                20.,
            )
        };
        hm.apply_patch(0, 0, 16, &[21.; 256]);
        let streaming = capture(&hm);
        assert!(ready.has_complete_boundary() && !streaming.has_complete_boundary());
        for y in 0..4 {
            for x in 0..4 {
                if x == 0 || x == 3 || y == 0 || y == 3 {
                    hm.apply_patch(x, y, 16, &[21.; 256]);
                }
            }
        }
        let received = capture(&hm);
        assert!(received.has_complete_boundary());
        hm.apply_patch(1, 1, 16, &[27.; 256]);
        assert!(capture(&hm) == received, "interior updates keep the published coast");
        hm.apply_patch(0, 1, 16, &[24.; 256]);
        assert!(capture(&hm) != received, "an edge edit replaces the coast");
        let occupied = vec![ready.rect, streaming.rect];
        let sources = [ready, streaming].into_iter().filter(Source::has_received_edge).collect();
        let meshes = finish(Builder::new(sources, occupied, DVec2::splat(-DOMAIN_HALF as f64)));
        assert!(sample(&meshes, DVec2::new(-2.5, 32.5)).is_some());
        assert!(sample(&meshes, DVec2::new(72.5, 32.5)).is_none());
        assert!(meshes.iter().any(|mesh| mesh.handle == 2));
        assert!(
            sample(&meshes, DVec2::new(71.5, -2.5)).is_some(),
            "the streamed south beach is attached"
        );
        assert!(
            sample(&meshes, DVec2::new(96.5, -2.5)).is_none(),
            "a missing patch does not invent a shore"
        );
        assert!(sample(&meshes, DVec2::new(150., 32.)).is_none(), "unreceived east side");
    }

    #[test]
    fn water_coast_streamed_beach_extends_from_real_wire_patch() {
        // SL land LayerData: flat 20m, west-edge patch (0,6), immediate EOB.
        let packet = [8, 1, 16, 76, 17, 0, 0, 160, 65, 0, 0, 6, 38, 16];
        let patches = aurora_net::terrain::decode_land_layer(b'L', &packet);
        let [patch] = patches.as_slice() else {
            panic!("expected one decoded patch")
        };
        assert_eq!((patch.x, patch.y, patch.size), (0, 6, 16));
        let mut hm = Heightmap::new(256, 256);
        hm.apply_patch(patch.x, patch.y, patch.size, &patch.heights);
        let comp = Composition {
            start_height: [0.; 4],
            height_range: [40.; 4],
            origin_x: 0.,
            origin_y: 0.,
        };
        let s = Source::new(1, &hm, &EdgeHeights::default(), comp, 20.);
        assert!(s.has_received_edge() && !s.has_complete_boundary());
        let meshes = finish(Builder::new(vec![s.clone()], vec![s.rect], DVec2::splat(-DOMAIN_HALF as f64)));
        assert!(meshes.iter().flat_map(|mesh| &mesh.vertices).any(|v| v.pos == [0., 104., 20.]));
        let bed = sample(&meshes, DVec2::new(-16., 104.)).expect("shelf at a received stretch of beach");
        assert!((18.0..20.).contains(&bed), "expected shallow nearshore bed, got {bed}");
        for p in [
            DVec2::new(4., 104.),
            DVec2::new(-4., 112.),
            DVec2::new(-4., 90.),
            DVec2::new(260., 104.),
            DVec2::new(-2., -2.),
        ] {
            assert!(sample(&meshes, p).is_none(), "unreceived attachment or occupied real terrain {p:?}");
        }
    }

    #[test]
    fn water_coast_large_map_keeps_known_regions_and_exposed_shore() {
        let origin = DVec2::splat(256. * 100.);
        let slot = |x: i32, y: i32| {
            let min = origin + DVec2::new(x as f64, y as f64) * 256.;
            Rect {
                min,
                max: min + DVec2::splat(256.),
            }
        };
        let source = source(origin, 256, 1);
        for sparse in [false, true] {
            let mut mapped = vec![source.rect, slot(1, 0)];
            for y in -18..=18 {
                for x in -18i32..=18 {
                    if x.abs().max(i32::abs(y)) >= 5 && (!sparse || (x + y) % 2 == 0) {
                        mapped.push(slot(x, y));
                    }
                }
            }
            assert!(mapped.len() > 512);
            let make = |map: &[Rect], anchor: DVec2| {
                let mut rects = map.to_vec();
                super::super::compact_footprints(&mut rects, anchor);
                rects
            };
            for anchor in [origin, origin + DVec2::new(256., 256.)] {
                let compact = make(&mapped, anchor);
                assert!(compact.len() <= super::super::MAX_FOOTPRINTS);
                if !sparse {
                    assert!(compact.len() < 10, "a connected mainland should merge exactly");
                }
                let mut repeated: Vec<_> = mapped.iter().copied().rev().collect();
                repeated.push(mapped[3]);
                assert_eq!(compact, make(&repeated, anchor), "cache order and duplicate replies");
                for rect in &mapped {
                    for p in [rect.min + DVec2::splat(0.5), rect.max - DVec2::splat(0.5)] {
                        assert!(compact.iter().any(|r| r.contains(p)), "known sim at {p:?}");
                    }
                }
                let offshore = origin + DVec2::new(-8.5, 75.);
                let neighbor = origin + DVec2::new(270.5, 75.);
                assert!(!compact.iter().any(|r| r.contains(offshore)));
                let meshes = finish(Builder::new(
                    vec![source.clone()],
                    compact,
                    anchor - DVec2::splat(DOMAIN_HALF as f64),
                ));
                assert!(sample(&meshes, offshore).is_some(), "eligible edge after map expansion");
                assert!(sample(&meshes, neighbor).is_none(), "received map neighbor");
                assert!(sample(&meshes, origin + DVec2::new(13., 13.)).is_none());
                assert!(sample(&meshes, slot(16, 16).min + DVec2::splat(96.)).is_none());
            }
        }
    }

    #[test]
    fn water_coast_continuous_profile_seam_and_far_closure() {
        let s = source(DVec2::ZERO, 256, 1);
        let deep = -108.0;
        for (h, slope) in [(12.0, -0.2), (19.0, 0.3), (30.0, 1.0), (-100.0, -2.0)] {
            assert_eq!(profile_to(h, slope, slope, 20.0, 0.0, deep), h);
            assert_eq!(profile_to(h, slope, slope, 20.0, 512.0, deep), deep);
            for i in 0..=5120 {
                let z = profile_to(h, slope, slope, 20.0, i as f32 / 10.0, deep);
                assert!(z.is_finite() && z <= h + 2.0 * slope.max(0.0) + 0.001 && z >= deep.min(h + 2.0 * slope) - 0.001);
            }
        }
        // Uphill incoming tangents no longer invent land offshore.
        assert!(profile_to(12.0, 0.3, 0.3, 20.0, 1.0, deep) < 12.0);
        assert!(profile_to(30.0, 0.0, 0.0, 20.0, 64.0, deep) > 20.0);
        assert!(profile_to(30.0, -0.8, -0.8, 20.0, 64.0, deep) < 20.0);
        let b = Builder::new(vec![s.clone()], vec![s.rect], DVec2::splat(-DOMAIN_HALF as f64));
        assert!(b.deep <= 20.0 - 128.0);
        let meshes = finish(b);
        for y in 0..256 {
            let y = y as f64 + 0.25;
            assert!(sample(&meshes, DVec2::new(-1.0, y)).unwrap() <= 12.0 + y.min(255.0) as f32 * 0.01);
        }
        for x in [-63.999, -64.0, -64.001, -511.999, -512.0, -512.001, -1000.0, -16000.0] {
            assert!(sample(&meshes, DVec2::new(x, 80.25)).is_some(), "coverage at {x}");
        }
        assert_eq!(sample(&meshes, DVec2::new(-1000.25, 80.25)), Some(deep));
        assert!(sample(&meshes, DVec2::new(20.25, 20.25)).is_none());
        let start = std::time::Instant::now();
        for i in 0..4096 {
            let p = DVec2::new(-510.25 + (i % 64) as f64 * 16.0, -510.25 + (i / 64) as f64 * 16.0);
            std::hint::black_box(sample(&meshes, p));
        }
        eprintln!("coast 4096 exact published triangle queries {:?}", start.elapsed());
        // Exact submitted triangles, not the smooth analytic profile.
        for m in &meshes {
            for tri in m.indices.as_chunks::<3>().0.iter().step_by(31) {
                let a = Vec3::from_array(m.vertices[tri[0] as usize].pos);
                let b = Vec3::from_array(m.vertices[tri[1] as usize].pos);
                let c = Vec3::from_array(m.vertices[tri[2] as usize].pos);
                let p = a * 0.2 + b * 0.3 + c * 0.5;
                assert!((m.sample(p.truncate()).unwrap() - p.z).abs() < 0.003);
            }
        }
    }
    #[test]
    fn water_coast_continuous_shared_edges_area_and_partial_neighbor() {
        let a = source(DVec2::ZERO, 64, 1);
        let mut b = source(DVec2::new(-128.0, 32.0), 64, 2);
        b.water = 24.0;
        // Mixed underwater attachment and above-water finite cliff/corner.
        for value in b.edge.iter_mut().flatten().flatten() {
            value[0] += 16.0;
        }
        let neighbor = Rect {
            min: DVec2::new(83.0, -117.0),
            max: DVec2::new(483.0, -31.0),
        };
        let occupied = vec![a.rect, b.rect, neighbor];
        let meshes = finish(Builder::new(vec![a, b], occupied.clone(), DVec2::splat(-DOMAIN_HALF as f64)));
        let mut edges: BTreeMap<([i64; 2], [i64; 2]), usize> = BTreeMap::new();
        let mut heights = BTreeMap::new();
        let mut packed_frames = BTreeMap::new();
        let mut area = 0.0f64;
        for m in &meshes {
            for tri in m.indices.as_chunks::<3>().0 {
                let p = tri.map(|i| {
                    let v = m.vertices[i as usize].pos;
                    m.origin + DVec2::new(v[0] as f64, v[1] as f64)
                });
                let centre = (p[0] + p[1] + p[2]) / 3.0;
                assert!(!occupied.iter().any(|r| r.contains(centre)));
                let signed = (p[1] - p[0]).perp_dot(p[2] - p[0]);
                assert!(signed > 0.0);
                area += signed * 0.5;
                for j in 0..3 {
                    let key = |q: DVec2| [(q.x * 2.0).round() as i64, (q.y * 2.0).round() as i64];
                    let a = key(p[j]);
                    let b = key(p[(j + 1) % 3]);
                    *edges.entry(if a < b { (a, b) } else { (b, a) }).or_default() += 1;
                    let vertex = &m.vertices[tri[j] as usize];
                    let frame = m.frames[tri[j] as usize];
                    let packed = (frame.joints, frame.weights, vertex.normal[3]);
                    if let Some(old) = packed_frames.insert(a, packed) {
                        assert_eq!(old, packed, "shared owner frame");
                    }
                    let z = vertex.pos[2];
                    if let Some(old) = heights.insert(a, z) {
                        assert_eq!(old, z, "shared vertex height");
                    }
                }
            }
        }
        let expected = (DOMAIN_HALF * 2).pow(2) as f64 - 64.0 * 64.0 * 2.0 - 400.0 * 86.0;
        assert_eq!(area, expected);
        for ((a, b), n) in edges {
            assert!(n <= 2);
            if n == 1 {
                let mid = DVec2::new((a[0] + b[0]) as f64 / 4.0, (a[1] + b[1]) as f64 / 4.0);
                let boundary = mid.abs().max_element() == DOMAIN_HALF as f64
                    || occupied.iter().any(|r| {
                        ((mid.x == r.min.x || mid.x == r.max.x) && mid.y >= r.min.y && mid.y <= r.max.y)
                            || ((mid.y == r.min.y || mid.y == r.max.y) && mid.x >= r.min.x && mid.x <= r.max.x)
                    });
                assert!(boundary, "interior open/T edge {a:?} {b:?}");
            }
        }
        assert!(sample(&meshes, DVec2::new(100.5, -70.5)).is_none());
        assert!(sample(&meshes, DVec2::new(482.75, -30.75)).is_some());
    }
    #[test]
    fn water_coast_continuous_refuses_empty_or_excessive_plans_without_prefix() {
        let mut s = source(DVec2::ZERO, 32, 1);
        for edge in &mut s.edge {
            edge.fill(None);
        }
        assert!(
            Builder::new(vec![s.clone()], vec![s.rect], DVec2::splat(-16384.0))
                .step()
                .unwrap()
                .is_err()
        );
        let s = source(DVec2::ZERO, 32, 1);
        assert!(
            Builder::new(vec![s.clone(); 17], vec![s.rect], DVec2::splat(-16384.0))
                .step()
                .unwrap()
                .is_err()
        );
        let mut b = Builder::new(vec![s.clone()], vec![s.rect], DVec2::splat(-16384.0));
        b.payload = MAX_PAYLOAD;
        b.phase = 2;
        b.leaves = vec![Cell { x: -1, y: 0, size: 1 }];
        b.edges(b.leaves[0]);
        assert!(b.step().is_none());
        assert_eq!(b.coarsening, 1);
        assert!(b.meshes.is_empty() && b.raw.is_empty());
        b.coarsening = 3;
        b.visits = MAX_VISITS;
        b.visit(b.root);
        assert!(b.step().unwrap().is_err());
        let fractional = Rect {
            min: DVec2::new(-4.5, -7.0),
            max: DVec2::ZERO,
        };
        assert!(
            Builder::new(vec![s], vec![fractional], DVec2::splat(-16384.0))
                .step()
                .unwrap()
                .is_err()
        );
    }
    #[test]
    fn water_coast_continuous_material_batches_and_cpu_budget_retry_whole_plan() {
        let s = source(DVec2::ZERO, 32, 1);
        let mut b = Builder::new(vec![s.clone()], vec![s.rect], DVec2::splat(-16384.0));
        // Exercise the final flush, not merely the per-leaf payload check.
        // A full batch list is never returned as a successful partial domain.
        for _ in 0..ACTIVE_CHUNKS {
            b.raw.insert(0, Raw::default());
            assert!(b.flush(0));
        }
        b.raw.insert(0, Raw::default());
        b.phase = 3;
        assert!(b.step().is_none());
        assert_eq!(b.coarsening, 1);
        assert!(b.meshes.is_empty() && b.raw.is_empty());
        b.coarsening = 3;
        b.edge_points = MAX_CPU_LEDGER / 64 + 1;
        assert!(b.step().unwrap().is_err());
        assert_eq!(b.failed, Some("CPU topology/query accounting budget"));
    }
    #[test]
    fn water_coast_continuous_deep_datum_below_all_shoulders() {
        let mut s = source(DVec2::ZERO, 32, 1);
        s.edge[0][0] = Some([-300.0, -10.0]);
        s.edge[2][0] = Some([-300.0, -12.0]);
        let b = Builder::new(vec![s.clone()], vec![s.rect], DVec2::splat(-16384.0));
        assert!(b.deep < -344.0);
        let (_, slope, _) = s.boundary(DVec2::splat(-3.0)).unwrap();
        assert!((slope - (-22.0 / 2.0f32.sqrt())).abs() < 0.00001);
        let shoulder = -300.0 + 2.0 * slope;
        assert!(b.deep < shoulder);
        for d in [3.0, 4.0, 16.0, 64.0, 256.0, 511.0] {
            assert!(profile_to(-300.0, slope, slope, 20.0, d, b.deep) <= -300.0);
        }
        for d in [511.99, 512.0, 512.01, 10000.0] {
            assert!((b.height(DVec2::new(-d, 0.0)) - b.deep).abs() < 0.001);
        }
    }
    #[test]
    fn water_coast_profile_monotone_waterline_sweep_and_c1() {
        let heights = (-100..=100)
            .map(|i| 20.0 + i as f32 * 0.01)
            .chain([-3000.0, -300.0, 0.0, 12.0, 100.0, 4096.0, f32::MIN, f32::MAX]);
        for h in heights {
            let deep = (-108.0f32).min(h - 128.0);
            for slope in [f32::MIN, -1000.0, -10.0, -0.6, 0.0, 0.6, 10.0, f32::MAX] {
                assert_eq!(profile_to(h, slope, slope, 20.0, 0.0, deep), h);
                assert_eq!(profile_to(h, slope, slope, 20.0, 512.0, deep), deep);
                let mut prev = h;
                for i in 1..=2048 {
                    let z = profile_to(h, slope, slope, 20.0, i as f32 * 0.25, deep);
                    assert!(z.is_finite() && z <= prev && z >= deep, "h{h} slope{slope} i{i}: {prev} -> {z}");
                    if h <= 20.0 {
                        assert!(z <= 20.0);
                    }
                    prev = z;
                }
                if h.abs() < 5000.0 {
                    for d in [0.25, 2.0, 8.0, 64.0, 511.0] {
                        let a = profile_to(h - 0.0001, slope, slope, 20.0, d, deep);
                        let b = profile_to(h + 0.0001, slope, slope, 20.0, d, deep);
                        assert!((a - b).abs() < 0.002, "continuous in height {h} {d}");
                    }
                    let eps = 0.02;
                    let far_slope = (deep - profile_to(h, slope, slope, 20.0, 512.0 - eps, deep)) / eps;
                    assert!(far_slope.abs() < 0.02 + deep.abs() * 0.0001);
                    let toe = profile_to(h, slope, slope, 20.0, 8.0, deep);
                    let left = (toe - profile_to(h, slope, slope, 20.0, 8.0 - eps, deep)) / eps;
                    let right = (profile_to(h, slope, slope, 20.0, 8.0 + eps, deep) - toe) / eps;
                    // Finite difference error grows with cliff curvature.
                    assert!((left - right).abs() < 0.02 + h.abs() * 0.002);
                }
            }
        }
    }
    #[test]
    fn water_coast_mesh_waterline_sweep_no_offshore_rise() {
        for h in [19.5, 19.9, 20.0, 20.1, 20.5, 1000.0, -300.0] {
            for slope in [-1000.0, -0.6, 0.6] {
                let mut s = source(DVec2::ZERO, 32, 1);
                for v in s.edge.iter_mut().flatten() {
                    *v = Some([h, slope]);
                }
                let b = Builder::new(vec![s.clone()], vec![s.rect], DVec2::splat(-16384.0));
                assert!(b.deep < (h - 2.0).min(14.0));
                let deep = b.deep;
                let meshes = finish(b);
                assert!(meshes.iter().all(|m| f64::from(m.max.z) <= s.maximum_exterior_height()));
                for ray in [DVec2::new(-1.0, 0.0), DVec2::new(-1.0, -1.0)] {
                    let mut prev = h;
                    for i in 1..=1024 {
                        let d = i as f64 * 0.5;
                        let p = if ray.y == 0.0 { DVec2::new(-d, 16.25) } else { ray * d };
                        let z = sample(&meshes, p).unwrap();
                        assert!(z <= prev + 0.0005 && z >= deep - 0.0005, "h{h} slope{slope} d{d}: {prev}->{z}");
                        if h <= 20.0 {
                            assert!(z <= 20.0001);
                        }
                        prev = z;
                    }
                }
                assert_eq!(sample(&meshes, DVec2::new(-512.0, 16.0)), Some(deep));
                assert_eq!(sample(&meshes, DVec2::new(32.0, 16.0)), Some(h));
            }
        }
    }
    #[test]
    fn water_coast_worldpoint_frames_match_duplicates_batches_and_original_seam() {
        let mut hm = Heightmap::new(32, 32);
        hm.patch_received.fill(true);
        for y in 0..32 {
            for x in 0..32 {
                hm.heights[y * 32 + x] = 19.5 + (x as f32 * 0.3).sin() + (y as f32 * 0.2).cos();
            }
        }
        let comp = Composition {
            start_height: [0.0; 4],
            height_range: [40.0; 4],
            origin_x: 0.0,
            origin_y: 0.0,
        };
        let s = Source::new(1, &hm, &EdgeHeights::default(), comp, 20.0);
        let b = Builder::new(vec![s.clone()], vec![s.rect], DVec2::splat(-16384.0));
        let (original, original_frames, _) = terrain::build_chunk(&hm, &s.comp, 0, &EdgeHeights::default());
        for (v, packed) in original.iter().zip(original_frames) {
            let p = DVec2::new(v.pos[0] as f64, v.pos[1] as f64);
            if p.x == 0.0 || p.y == 0.0 || p.x == 32.0 || p.y == 32.0 {
                let (normal, tangent, hand) = b.frame(p);
                assert_eq!(normal, terrain::terrain_normal(&hm, p.x as i32, p.y as i32));
                assert_eq!(aurora_render::pack_terrain_frame(normal, tangent).joints, packed.joints);
                assert!(normal.dot(tangent).abs() < 1e-5 && (tangent.length() - 1.0).abs() < 1e-5 && hand.abs() == 1.0);
            }
        }
        let fractional = DVec2::new(0.0, 5.5);
        let expected = terrain::terrain_normal(&hm, 0, 5)
            .lerp(terrain::terrain_normal(&hm, 0, 6), 0.5)
            .normalize();
        assert_eq!(b.frame(fractional).0, expected);
        let meshes = finish(b);
        assert!(meshes.len() > 1, "fixture must split batches");
        let mut seen = BTreeMap::new();
        let mut duplicates = 0;
        let mut cross_batch = 0;
        for (batch, m) in meshes.iter().enumerate() {
            for (v, f) in m.vertices.iter().zip(&m.frames) {
                let p = m.origin + DVec2::new(v.pos[0] as f64, v.pos[1] as f64);
                let key = [(p.x * 2.0) as i64, (p.y * 2.0) as i64];
                let value = (f.joints, f.weights, v.normal[3]);
                if (p.x == 0.0 || p.x == 32.0 || p.y == 0.0 || p.y == 32.0)
                    && p.cmpge(DVec2::ZERO).all()
                    && p.cmple(DVec2::splat(32.0)).all()
                {
                    let expected = terrain::terrain_normal(&hm, p.x as i32, p.y as i32);
                    assert_eq!(f.joints, aurora_render::pack_terrain_frame(expected, Vec3::X).joints);
                }
                let (n, t) = aurora_render::unpack_terrain_frame(*f);
                assert!(n.is_finite() && t.is_finite() && n.dot(t).abs() < 0.0003);
                assert!((n.length() - 1.0).abs() < 1e-5 && (t.length() - 1.0).abs() < 1e-5);
                if let Some((old, owner)) = seen.insert(key, (value, batch)) {
                    assert_eq!(value, old);
                    duplicates += 1;
                    if owner != batch {
                        cross_batch += 1;
                    }
                }
            }
            for tri in m.indices.as_chunks::<3>().0 {
                let [a, b, c] = tri.map(|i| Vec3::from_array(m.vertices[i as usize].pos));
                assert!((b.truncate() - a.truncate()).perp_dot(c.truncate() - a.truncate()) > 0.0);
            }
        }
        assert!(duplicates > 100 && cross_batch > 0);
    }
    #[test]
    fn water_coast_finite_extremes_keep_nearshore_height_and_mesh_queries() {
        for (h, slope) in [(-300.0, f32::MIN), (f32::MAX, f32::MIN), (f32::MIN, f32::MAX)] {
            let mut s = source(DVec2::ZERO, 32, 1);
            for v in s.edge.iter_mut().flatten() {
                *v = Some([h, slope]);
            }
            let mut b = Builder::new(vec![s.clone()], vec![s.rect], DVec2::splat(-16384.0));
            assert!(b.failed.is_none());
            let p = DVec2::new(-0.5, 16.5);
            assert_eq!(b.height(p), profile_to(h, slope, slope, 20.0, 0.5, b.deep));
            for x in [-1, -8, -256, -512] {
                let c = Cell { x, y: 16, size: 1 };
                b.edges(c);
                b.emit(c);
            }
            assert!(b.flush(0));
            for m in &b.meshes {
                for tri in m.indices.as_chunks::<3>().0 {
                    let q = tri.map(|i| Vec3::from_array(m.vertices[i as usize].pos).truncate());
                    let centre = (q[0] + q[1] + q[2]) / 3.0;
                    let z = m.sample(centre).unwrap();
                    assert!(z.is_finite() && z <= h && z >= b.deep);
                }
                for f in &m.frames {
                    let (n, t) = aurora_render::unpack_terrain_frame(*f);
                    assert!(n.is_finite() && t.is_finite() && n.dot(t).abs() < 0.0003);
                }
            }
        }
    }
    #[test]
    fn water_coast_radial_corners_unequal_tangents_and_axis_continuity() {
        let mut s = source(DVec2::new(-96.0, 64.0), 32, 1);
        let corner = s.rect.min;
        assert_eq!(s.rect.distance(corner - DVec2::splat(100.0)), 100.0);
        assert!((s.rect.radial_distance(corner - DVec2::splat(100.0)) - 100.0 * 2.0f64.sqrt()).abs() < 1e-10);
        for (sx, sy) in [(-0.1, -0.7), (0.6, -0.4), (-1000.0, 0.6), (f32::MIN, f32::MAX)] {
            for value in s.edge.iter_mut().flatten() {
                *value = Some([19.75, 0.0]);
            }
            for v in s.edge[0].iter_mut().flatten() {
                v[1] = sx;
            }
            for v in s.edge[2].iter_mut().flatten() {
                v[1] = sy;
            }
            let b = Builder::new(vec![s.clone()], vec![s.rect], DVec2::splat(-16384.0));
            for angle in [0.0, 0.15, 0.5, std::f64::consts::FRAC_PI_4, 1.3, std::f64::consts::FRAC_PI_2] {
                let direction = DVec2::new(angle.cos(), angle.sin());
                let mut previous = 19.75;
                for i in 0..=1024 {
                    let radius = i as f64 * 0.5;
                    let p = corner - direction * radius;
                    let z = b.height(p);
                    assert!(z.is_finite() && z <= previous && z >= b.deep, "{sx} {sy} angle{angle} r{radius}");
                    previous = z;
                }
                assert_eq!(b.height(corner - direction * 512.01), b.deep);
            }
            let p = corner - DVec2::new(3.0, 4.0);
            let (_, slope, _) = s.boundary(p).unwrap();
            let expected = ((sx as f64 * 3.0 + sy as f64 * 4.0) / 5.0).clamp(f32::MIN as f64, f32::MAX as f64) as f32;
            assert_eq!(slope, expected);
            // No max-axis derivative switch on the old 45-degree ridge.
            if sx.abs() < 100.0 && sy.abs() < 100.0 {
                let r = 4.0;
                let a = std::f64::consts::FRAC_PI_4;
                let eps = 0.001;
                let z = |angle: f64| b.height(corner - DVec2::new(angle.cos(), angle.sin()) * r);
                let left = (z(a) - z(a - eps)) / eps as f32;
                let right = (z(a + eps) - z(a)) / eps as f32;
                assert!((left - right).abs() < 0.02);
            }
        }
        // Varying edge heights cannot claim arbitrary C1 seam compatibility,
        // but must remain C0 across each side/corner axis, including uphill data.
        for (side, edge) in s.edge.iter_mut().enumerate() {
            for (i, v) in edge.iter_mut().enumerate() {
                let h = if side < 2 { 19.5 + 0.2 * i as f32 } else { 19.5 + 0.4 * i as f32 };
                *v = Some([h, if side % 2 == 0 { -0.3 } else { 0.6 }]);
            }
        }
        // All four received corner heights must agree, as constructor snapshots do.
        for (xs, xi, ys, yi) in [(0, 0, 2, 0), (0, 32, 3, 0), (1, 0, 2, 32), (1, 32, 3, 32)] {
            let h = s.edge[xs][xi].unwrap()[0];
            s.edge[ys][yi].as_mut().unwrap()[0] = h;
        }
        let b = Builder::new(vec![s.clone()], vec![s.rect], DVec2::splat(-16384.0));
        for radius in [0.5, 4.0, 8.0, 64.0, 511.0] {
            for (axis, along) in [(DVec2::X, DVec2::Y), (DVec2::Y, DVec2::X)] {
                let p = corner - axis * radius;
                let centre = b.height(p);
                for sign in [-1.0, 1.0] {
                    assert!((b.height(p + along * (sign * 0.0001)) - centre).abs() < 0.002);
                }
            }
        }
        let meshes = finish(b);
        for m in &meshes {
            for tri in m.indices.as_chunks::<3>().0.iter().step_by(17) {
                let [a, b, c] = tri.map(|i| Vec3::from_array(m.vertices[i as usize].pos));
                let p = a * 0.2 + b * 0.3 + c * 0.5;
                assert!((m.sample(p.truncate()).unwrap() - p.z).abs() < 0.002);
            }
        }
    }

    #[test]
    fn water_coast_emitted_composition_uses_generated_xy_height_and_preserves_seam() {
        let mut s = source(DVec2::new(-4096.0, 8192.0), 32, 1);
        s.comp.start_height = [-150.0, -140.0, -130.0, -120.0];
        s.comp.height_range = [200.0, 220.0, 240.0, 260.0];
        let meshes = finish(Builder::new(vec![s.clone()], vec![s.rect], DVec2::splat(-16384.0)));
        let mut offshore = Vec::new();
        let mut seams = [0; 4];
        for m in &meshes {
            for v in &m.vertices {
                let [x, y, z] = v.pos;
                let expected = s.composition(Vec2::new(x, y), z);
                assert_eq!(v.uv, expected);
                if x < -8.0 && x > -256.0 && (0.0..=32.0).contains(&y) {
                    offshore.push(v.uv);
                }
                for (side, on) in [
                    x == 0.0 && (0.0..=32.0).contains(&y),
                    x == 32.0 && (0.0..=32.0).contains(&y),
                    y == 0.0 && (0.0..=32.0).contains(&x),
                    y == 32.0 && (0.0..=32.0).contains(&x),
                ]
                .into_iter()
                .enumerate()
                {
                    if on {
                        seams[side] += 1;
                        assert_eq!(v.uv, [s.comp.value_size(Vec2::splat(32.0), x, y, z), s.comp.blend_noise(x, y)]);
                    }
                }
            }
        }
        assert!(seams.iter().all(|n| *n >= 33));
        assert!(offshore.len() > 100 && offshore.iter().any(|v| (v[0] - offshore[0][0]).abs() > 0.05));
        assert!(offshore.iter().any(|v| (v[1] - offshore[0][1]).abs() > 0.05));
    }
}

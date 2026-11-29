//! Camera-local FFT coverage, separate from the original OFF water draw path.
//! Reuses water mesh fans; region cuts propagate across the support window so
//! partial edges and large void slabs have identical displaced edge samples.
use super::*;
use std::collections::{HashMap, HashSet};

#[cfg(test)]
#[path = "water_fft_outer.rs"]
mod outer;
#[cfg(test)]
#[path = "water_fft_outer_work.rs"]
mod outer_work;
#[path = "water_fft_reusable.rs"]
mod reusable;
#[cfg(all(test, has_reusable_ocean_spike))]
#[path = "../../../../spikes/003-reusable-ocean/geometry.rs"]
mod reusable_spike;
const SUPPORT_HALF: f32 = 320.0;
const REFINED_MODE: u32 = 1 << 19; // DrawRecord.flags[3], consumed by water_vertex.
// On the flat world, a thin atmosphere can transmit light well beyond the
// normal 16 km void. At 1080p and 60 degrees vertical FOV, this last edge
// projects within one pixel of the horizon even from 1 km above the water.
const FFT_HORIZON_EXTENT: f32 = 1_048_576.0;

#[derive(Clone, Copy, Debug)]
struct Rect {
    origin: Vec3,
    size: Vec2,
    active: bool,
    dense: bool,
}

struct Draw {
    rect: Rect,
    mesh: MeshAlloc,
    record: u32,
}

#[derive(Default)]
pub(super) struct FftWater {
    key: Option<(u64, i32, i32, i32, u8, bool, i32, i32)>,
    records: Vec<u32>,
    meshes: HashMap<Vec<u32>, MeshAlloc>,
    draws: Vec<Draw>,
    template_work: reusable::Work,
    distant_ready: bool,
    gain_layout: bool,
    diagnostic_state: &'static str,
    trace: aurora_render::water_state_trace::Mesh,
}

fn window(eye: Vec3) -> (Vec2, Vec2) {
    let anchor = (eye.truncate() / 64.0).round() * 64.0;
    (anchor - Vec2::splat(SUPPORT_HALF), anchor + Vec2::splat(SUPPORT_HALF))
}

fn cuts(tiles: &[Tile], eye: Vec3, domain: (Vec2, Vec2), axis: usize, lo: f32, hi: f32) -> Vec<f32> {
    let mut cuts = vec![lo, hi];
    for i in 1..10 {
        cuts.push(lo + i as f32 * 64.0);
    }
    // Propagation prevents a terminating partial-region edge from leaving a
    // T-junction in the neighboring tile, including at four-way intersections.
    for tile in tiles {
        let (a, b) = domain;
        if !(tile.origin.truncate() + tile.size).cmpgt(a).all() || !tile.origin.truncate().cmplt(b).all() {
            continue;
        }
        for p in [tile.origin[axis], tile.origin[axis] + tile.size[axis]] {
            if p > lo && p < hi {
                cuts.push(p);
            }
        }
    }
    let local = (eye[axis] / LOCAL_SIZE).floor() * LOCAL_SIZE;
    for i in -2..=3 {
        let p = local + i as f32 * LOCAL_SIZE;
        if p > lo && p < hi {
            cuts.push(p);
        }
    }
    cuts.sort_by(f32::total_cmp);
    cuts.dedup();
    cuts
}

// Known-region tiles precede void tiles. Rectangular subtraction also fixes
// overlap from center-tested void cells at non-256-multiple region boundaries,
// without altering the original renderer's ownership when FFT is off.
fn sources(regions: &[Tile], height: f32, curved: bool) -> Vec<Tile> {
    let mut tiles: Vec<_> = regions
        .iter()
        .map(|r| Tile {
            origin: r.origin,
            size: r.size,
            record: 0,
            mesh: None,
            patches: Vec::new(),
        })
        .collect();
    // A complete background, not the original center-tested void cells: those
    // can leave holes as well as overlap for partial region dimensions.
    if curved {
        // These cells meet the 256 m lines on the curved horizon slabs. Keep
        // their full bounds for exact subtraction against partial regions.
        for y in -VOID_CELLS..=VOID_CELLS {
            for x in -VOID_CELLS..=VOID_CELLS {
                tiles.push(Tile {
                    origin: Vec3::new(x as f32 * 256.0, y as f32 * 256.0, height),
                    size: Vec2::splat(256.0),
                    record: 0,
                    patches: Vec::new(),
                    mesh: None,
                });
            }
        }
    } else {
        tiles.push(background_tile(VOID_EXTENT, height));
    }
    tiles
}

fn background_tile(half_extent: f32, height: f32) -> Tile {
    Tile {
        origin: Vec3::new(-half_extent, -half_extent, height),
        size: Vec2::splat(2.0 * half_extent),
        record: 0,
        mesh: None,
        patches: Vec::new(),
    }
}

fn uncovered<'a>(tile: &Tile, owners: impl Iterator<Item = &'a Tile>) -> Vec<Tile> {
    let mut pieces = vec![(tile.origin.truncate(), tile.origin.truncate() + tile.size)];
    for previous in owners {
        let p = previous.origin.truncate();
        let q = p + previous.size;
        pieces = pieces
            .into_iter()
            .flat_map(|(a, b)| {
                let l = a.max(p);
                let h = b.min(q);
                if !h.cmpgt(l).all() {
                    return vec![(a, b)];
                }
                [
                    (a, Vec2::new(b.x, l.y)),
                    (Vec2::new(a.x, h.y), b),
                    (Vec2::new(a.x, l.y), Vec2::new(l.x, h.y)),
                    (Vec2::new(h.x, l.y), Vec2::new(b.x, h.y)),
                ]
                .into_iter()
                .filter(|(a, b)| b.cmpgt(*a).all())
                .collect()
            })
            .collect();
    }
    pieces
        .into_iter()
        .map(|(a, b)| Tile {
            origin: a.extend(tile.origin.z),
            size: b - a,
            record: 0,
            mesh: None,
            patches: Vec::new(),
        })
        .collect()
}

fn owned_tiles(tiles: &[Tile]) -> Vec<Tile> {
    let mut owned = Vec::new();
    for tile in tiles {
        let pieces = uncovered(tile, owned.iter());
        owned.extend(pieces);
    }
    owned
}

fn horizon_tiles(regions: &[Tile], height: f32) -> Vec<Tile> {
    // Subtract the existing square first, keeping its precision, seams and
    // near-mesh ownership intact. Real regions outside it also keep priority.
    let inner = background_tile(VOID_EXTENT, height);
    uncovered(&background_tile(FFT_HORIZON_EXTENT, height), std::iter::once(&inner).chain(regions))
}

fn plan(tiles: &[Tile], eye: Vec3) -> Vec<Rect> {
    plan_at(tiles, eye, window(eye))
}

// Retain the resident outer hole while a replacement is prepared. Local dense
// selection still follows the current eye on the unchanged world lattice.
fn plan_at(tiles: &[Tile], eye: Vec3, domain: (Vec2, Vec2)) -> Vec<Rect> {
    let (lo, hi) = domain;
    // The plan is cached for an entire 8 m camera cell in all three axes.
    // Keep the central 3x3 parent cells resident. A parent outside that set
    // is at least 12 m from the actual eye on one axis even at a cell face.
    let eye_cell = (eye / LOCAL_SIZE).floor() * LOCAL_SIZE;
    let eye_center = eye_cell.truncate() + Vec2::splat(0.5 * LOCAL_SIZE);
    let xs = cuts(tiles, eye, domain, 0, lo.x, hi.x);
    let ys = cuts(tiles, eye, domain, 1, lo.y, hi.y);
    let mut plan = Vec::new();
    for tile in tiles {
        let a = tile.origin.truncate();
        let b = a + tile.size;
        let l = a.max(lo);
        let h = b.min(hi);
        let plane_distance = (tile.origin.z - tile.origin.z.clamp(eye_cell.z, eye_cell.z + LOCAL_SIZE)).abs();
        let mut add = |a: Vec2, b: Vec2, active: bool| {
            if b.cmpgt(a).all() {
                let origin = a.extend(tile.origin.z);
                let size = b - a;
                plan.push(Rect {
                    origin,
                    size,
                    active,
                    dense: active
                        && size == Vec2::splat(LOCAL_SIZE)
                        && (a / LOCAL_SIZE).fract() == Vec2::ZERO
                        && (a + 0.5 * size - eye_center).abs().max_element() <= LOCAL_SIZE
                        && plane_distance < LOCAL_RADIUS,
                });
            }
        };
        if !h.cmpgt(l).all() {
            add(a, b, false);
            continue;
        }
        // Four disjoint remainders; the support boundary lies beyond the
        // 256 m envelope plus its 0.12 m normal stencil at every camera phase.
        // Nearest-cell snapping leaves at least 288 m horizontal clearance.
        add(a, Vec2::new(b.x, l.y), false);
        add(Vec2::new(a.x, h.y), b, false);
        add(Vec2::new(a.x, l.y), Vec2::new(l.x, h.y), false);
        add(Vec2::new(h.x, l.y), Vec2::new(b.x, h.y), false);
        let x: Vec<_> = xs.iter().copied().filter(|p| *p >= l.x && *p <= h.x).collect();
        let y: Vec<_> = ys.iter().copied().filter(|p| *p >= l.y && *p <= h.y).collect();
        for yy in y.windows(2) {
            for xx in x.windows(2) {
                add(Vec2::new(xx[0], yy[0]), Vec2::new(xx[1], yy[1]), true);
            }
        }
    }
    plan
}

// Only the opt-in outer seam (beyond the entire256m fine envelope) uses a
// fixed binary submillimetre lattice. This removes camera-cut-dependent f32
// addition rounding; actual tile/cut endpoints retain exact ownership bounds.
#[cfg(test)]
fn seam_position(origin: f32, size: f32, offset: f32) -> f32 {
    let world = origin + offset;
    if offset == 0. || offset == size {
        world
    } else {
        (world * 1024.).round() / 1024.
    }
}
// Canonical coarse samples are evaluated in world coordinates FIRST. Clipping
// a partial patch never rescales its spacing or moves the adjoining edge phase.
fn axis(origin: f32, size: f32, n: usize) -> Vec<f32> {
    // Use f64 only during topology preparation: equivalent 64 m cells must
    // share one cached local mesh, not one per world-coordinate rounding phase.
    let start = f64::from(origin);
    let end = start + f64::from(size);
    let mut points = vec![0.0];
    for cell in (start / 64.0).floor() as i32..=(end / 64.0).floor() as i32 {
        for i in 0..=n {
            let p = f64::from(cell) * 64.0 + i as f64 / n as f64 * 64.0;
            if p > start && p < end {
                points.push((p - start) as f32);
            }
        }
    }
    points.push(size);
    points.sort_by(f32::total_cmp);
    points.dedup();
    points
}

// Refined-only record bits 20..23 carry same-level neighbors in -X, +X,
// -Y, +Y order. A region cut, unequal datum or ordinary neighbor stays pinned.
fn refined_flags(origin: Vec3, dense_origins: &[Vec3]) -> u32 {
    let mut flags = REFINED_MODE;
    for (side, direction) in [Vec3::NEG_X, Vec3::X, Vec3::NEG_Y, Vec3::Y].into_iter().enumerate() {
        if dense_origins.contains(&(origin + LOCAL_SIZE * direction)) {
            flags |= 1 << (20 + side);
        }
    }
    flags
}

fn mesh_axes(rect: Rect, q: usize) -> (Vec<u32>, Vec<f32>, Vec<f32>) {
    if !rect.active {
        return (vec![0], Vec::new(), Vec::new());
    }
    if rect.dense {
        return (vec![1, q as u32], Vec::new(), Vec::new());
    }
    let x = axis(rect.origin.x, rect.size.x, GRID_CELLS[q]);
    let y = axis(rect.origin.y, rect.size.y, GRID_CELLS[q]);
    let mut key = vec![2, x.len() as u32, y.len() as u32];
    key.extend(x.iter().chain(&y).map(|p| p.to_bits()));
    (key, x, y)
}

fn mesh_vertices(rect: Rect, q: usize, x: &[f32], y: &[f32]) -> (Vec<Vertex>, Vec<u16>) {
    if !rect.active {
        return mesh_data(1, 1);
    }
    if rect.dense {
        let edges = GRID_CELLS[q] / 8;
        let parent = axis(0.0, LOCAL_SIZE, GRID_CELLS[q]);
        let (mut vertices, indices) = mesh_data(LOCAL_CELLS[q], LOCAL_CELLS[q]);
        for v in &mut vertices {
            // Position is the fine grid and UV is its parent. The shared vertex
            // shader pins only the edges that border an ordinary or absent tile.
            v.pos[0] *= LOCAL_SIZE;
            v.pos[1] *= LOCAL_SIZE;
            v.uv = v.uv.map(|u| parent[(u * edges as f32).round() as usize]);
        }
        return (vertices, indices);
    }
    let mut vertices = Vec::with_capacity(x.len() * y.len());
    for &v in y {
        for &u in x {
            vertices.push(Vertex::new([u, v, 0.0], [0.0, 0.0, 1.0], [u / rect.size.x, v / rect.size.y]));
        }
    }
    let mut indices = Vec::with_capacity((x.len() - 1) * (y.len() - 1) * 6);
    for j in 0..y.len() - 1 {
        for i in 0..x.len() - 1 {
            let a = (j * x.len() + i) as u16;
            let b = a + x.len() as u16;
            indices.extend_from_slice(&[a, a + 1, b + 1, a, b + 1, b]);
        }
    }
    (vertices, indices)
}

// Small production resource seam; tests inject failures without a window.
pub(super) trait Resources {
    fn upload_mesh(&mut self, v: &[Vertex], i: &[u16]) -> Option<MeshAlloc>;
    fn free_mesh(&mut self, m: MeshAlloc);
    fn alloc_record(&mut self, r: DrawRecord) -> u32;
    fn set_record(&mut self, id: u32, r: DrawRecord);
    fn free_record(&mut self, id: u32);
}
impl Resources for Renderer {
    fn upload_mesh(&mut self, v: &[Vertex], i: &[u16]) -> Option<MeshAlloc> {
        Renderer::upload_mesh(self, v, i)
    }
    fn free_mesh(&mut self, m: MeshAlloc) {
        Renderer::free_mesh(self, m);
    }
    fn alloc_record(&mut self, r: DrawRecord) -> u32 {
        self.records.alloc(r)
    }
    fn set_record(&mut self, id: u32, r: DrawRecord) {
        self.records.set(id, r);
    }
    fn free_record(&mut self, id: u32) {
        self.records.free(id);
    }
}

impl FftWater {
    pub(super) fn distant_ready(&self, eye: Vec3) -> bool {
        self.distant_ready
            && self.key.is_some_and(|k| {
                let current = (((eye.truncate() / LOCAL_SIZE).floor() + Vec2::splat(0.5)) * LOCAL_SIZE).extend(eye.z);
                let anchor = (window(current).0 + window(current).1) * 0.5;
                k.6 == anchor.x as i32 && k.7 == anchor.y as i32
            })
    }
    pub(super) fn gain_ready(&self, eye: Vec3) -> bool {
        self.gain_layout && self.distant_ready(eye)
    }
    pub(super) fn distant_diagnostic(&self) -> &'static str {
        self.diagnostic_state
    }
    pub(super) fn trace(&self) -> aurora_render::water_state_trace::Mesh {
        self.trace
    }
    pub(super) fn active(&self) -> bool {
        self.key.is_some() || !self.meshes.is_empty() || !self.draws.is_empty()
    }

    pub(super) fn clear(&mut self, renderer: &mut impl Resources) {
        for record in self.records.drain(..) {
            renderer.free_record(record);
        }
        for (_, mesh) in self.meshes.drain() {
            renderer.free_mesh(mesh);
        }
        self.draws.clear();
        self.key = None;
        self.template_work.clear();
        self.distant_ready = false;
        self.trace.resident = false;
        self.trace.generation = self.trace.generation.wrapping_add(1);
    }

    pub(super) fn sync(
        &mut self,
        renderer: &mut impl Resources,
        regions: &[Tile],
        height: f32,
        curved: bool,
        topology: u64,
        eye: Vec3,
        q: u8,
        distant: bool,
        jobs: &super::super::Jobs,
        quad: Option<MeshAlloc>,
    ) {
        let snap = (eye.truncate() / LOCAL_SIZE).floor();
        let topology_eye = ((snap + Vec2::splat(0.5)) * LOCAL_SIZE).extend(eye.z);
        let desired = (window(topology_eye).0 + window(topology_eye).1) * 0.5;
        // Immutable templates are generated once, never on camera movement.
        self.template_work.poll(distant, jobs);
        let mut uploaded = false;
        if let Some(payload) = self.template_work.take() {
            let mut added = Vec::new();
            let mut failed = false;
            for (k, v, i) in &payload {
                if !self.meshes.contains_key(k) {
                    if let Some(mesh) = renderer.upload_mesh(v, i) {
                        self.meshes.insert(k.clone(), mesh);
                        added.push(k.clone());
                    } else {
                        failed = true;
                        break;
                    }
                }
            }
            if failed {
                for k in added {
                    renderer.free_mesh(self.meshes.remove(&k).unwrap());
                }
                self.template_work.retry(payload);
                self.distant_ready = false;
            } else {
                uploaded = true;
            }
        }
        let available = distant && self.meshes.contains_key(&vec![3, 4]) && self.meshes.contains_key(&vec![3, 2]);
        let anchor = desired;
        let key = (
            topology,
            snap.x as i32,
            snap.y as i32,
            (eye.z / LOCAL_SIZE).floor() as i32,
            q,
            available,
            anchor.x as i32,
            anchor.y as i32,
        );
        if self.key == Some(key) && !uploaded {
            return;
        }
        self.distant_ready = false;
        self.diagnostic_state = "templates-pending-or-upload-refused";
        let mut tiles = owned_tiles(&sources(regions, height, curved));
        let mut plan = plan(&tiles, topology_eye);
        let layout = available.then(|| reusable::build(&plan, &tiles, topology_eye)).transpose();
        let layout = match layout {
            Ok(v) => v,
            Err(reason) => {
                log::debug!("reusable ocean refused: {reason}");
                self.diagnostic_state = reason;
                None
            }
        };
        self.gain_layout = layout
            .as_ref()
            .is_some_and(|l| reusable::gain_admission(&plan, &tiles, l.step, q as usize, topology_eye));
        let far_ok = layout.is_some();
        let step = layout.as_ref().map_or(4., |l| l.step);
        let mut outer_start = usize::MAX;
        if let Some(l) = layout {
            plan.retain(|r| r.active);
            plan.extend(l.flat);
            outer_start = plan.len();
            plan.extend(l.patches);
        }
        // Continue only the flat background. It reuses the flat quad and never
        // enters the displaced mesh, seam certification or template budgets.
        let horizon_start = plan.len();
        let horizon = if curved { Vec::new() } else { horizon_tiles(regions, height) };
        plan.extend(horizon.iter().map(|t| Rect {
            origin: t.origin,
            size: t.size,
            active: false,
            dense: false,
        }));
        tiles.extend(horizon);
        let previous: HashSet<_> = self.meshes.keys().cloned().collect();
        let mut used = HashSet::new();
        let mut prepared = Vec::with_capacity(plan.len());
        // Stage the complete plan. Failure publishes current-source diagnostic flat
        // coverage, never a source-stale candidate window or seam.
        let dense_origins: Vec<_> = plan.iter().filter(|rect| rect.dense).map(|rect| rect.origin).collect();
        for (index, rect) in plan.into_iter().enumerate() {
            let custom = (outer_start..horizon_start).contains(&index);
            let (key, x, y) = if custom {
                (vec![3, step as u32], Vec::new(), Vec::new())
            } else {
                mesh_axes(rect, q as usize)
            };
            let mut draw_record = if far_ok {
                reusable::record(rect, topology_eye, &tiles, step, custom)
            } else {
                let scale = if rect.active { Vec3::ONE } else { rect.size.extend(1.) };
                DrawRecord {
                    model: (Mat4::from_translation(rect.origin) * Mat4::from_scale(scale)).to_cols_array_2d(),
                    ..Default::default()
                }
            };
            if rect.dense {
                draw_record.flags[3] |= refined_flags(rect.origin, &dense_origins);
            }
            let mesh = if let Some(mesh) = self.meshes.get(&key) {
                *mesh
            } else {
                let (vertices, indices) = mesh_vertices(rect, q as usize, &x, &y);
                let Some(mesh) = renderer.upload_mesh(&vertices, &indices) else {
                    self.meshes.retain(|key, mesh| {
                        if previous.contains(key) {
                            true
                        } else {
                            renderer.free_mesh(*mesh);
                            false
                        }
                    });
                    self.diagnostic_state = "required-upload-refused";
                    self.emergency(renderer, &tiles, quad, topology);
                    return;
                };
                self.meshes.insert(key.clone(), mesh);
                mesh
            };
            used.insert(key);
            let mesh = if custom { reusable::trimmed(mesh, rect, step) } else { mesh };
            prepared.push((rect, mesh, draw_record));
        }
        self.draws.clear();
        let mut signature = 0xcbf29ce484222325u64;
        let mut dense = 0u32;
        for (i, (rect, mesh, draw_record)) in prepared.into_iter().enumerate() {
            if i == self.records.len() {
                self.records.push(renderer.alloc_record(DrawRecord::default()));
            }
            dense += u32::from(rect.dense);
            for v in [
                rect.origin.x.to_bits(),
                rect.origin.y.to_bits(),
                rect.origin.z.to_bits(),
                rect.size.x.to_bits(),
                rect.size.y.to_bits(),
                u32::from(rect.active),
                u32::from(rect.dense),
                draw_record.flags[3],
                mesh.index_count,
                mesh.index_offset,
                mesh.vertex_offset,
            ] {
                signature = (signature ^ u64::from(v)).wrapping_mul(0x100000001b3);
            }
            let record = self.records[i];
            renderer.set_record(record, draw_record);
            self.draws.push(Draw { rect, mesh, record });
        }
        self.meshes.retain(|key, mesh| {
            if used.contains(key) || key.first() == Some(&3) {
                true
            } else {
                renderer.free_mesh(*mesh);
                false
            }
        });
        self.key = Some(key);
        self.distant_ready = far_ok;
        if far_ok {
            self.diagnostic_state = "layout-ready";
        }
        self.trace = aurora_render::water_state_trace::Mesh {
            resident: true,
            key: [
                key.0,
                key.1 as u32 as u64,
                key.2 as u32 as u64,
                key.3 as u32 as u64,
                u64::from(key.4),
            ],
            generation: self.trace.generation.wrapping_add(1),
            signature,
            origin: window(topology_eye).0.to_array().map(f32::to_bits),
            draws: self.draws.len() as u32,
            dense,
        };
    }

    fn emergency(&mut self, resources: &mut impl Resources, tiles: &[Tile], quad: Option<MeshAlloc>, topology: u64) {
        self.draws.clear();
        self.key = None;
        self.distant_ready = false;
        let mut signature = 0xcbf29ce484222325u64;
        if let Some(mesh) = quad {
            for (i, tile) in tiles.iter().enumerate() {
                let rect = Rect {
                    origin: tile.origin,
                    size: tile.size,
                    active: false,
                    dense: false,
                };
                if i == self.records.len() {
                    self.records.push(resources.alloc_record(DrawRecord::default()));
                }
                let record = self.records[i];
                resources.set_record(
                    record,
                    DrawRecord {
                        model: (Mat4::from_translation(rect.origin) * Mat4::from_scale(rect.size.extend(1.))).to_cols_array_2d(),
                        flags: [0, 0, 0, reusable::EMERGENCY_FLAT_MODE],
                        ..Default::default()
                    },
                );
                for v in rect.origin.to_array().into_iter().chain(rect.size.to_array()) {
                    signature = (signature ^ u64::from(v.to_bits())).wrapping_mul(0x100000001b3);
                }
                self.draws.push(Draw { rect, mesh, record });
            }
        }
        // No unused candidate seam/window records survive diagnostic publication.
        for id in self.records.drain(self.draws.len()..) {
            resources.free_record(id);
        }
        self.trace = aurora_render::water_state_trace::Mesh {
            resident: quad.is_some(),
            key: [topology, 0, 0, 0, 0],
            generation: self.trace.generation.wrapping_add(1),
            signature,
            origin: [0; 2],
            draws: self.draws.len() as u32,
            dense: 0,
        };
    }

    pub(super) fn draws(&self, view: super::super::CullView, curvature: aurora_render::curvature::Curvature) -> impl Iterator<Item = DrawCmd> + '_ {
        self.draws.iter().filter_map(move |p| {
            water_visible(view, curvature, p.rect.origin, p.rect.size)
                .then_some(DrawCmd {
                    index_count: p.mesh.index_count,
                    first_index: p.mesh.index_offset,
                    base_vertex: p.mesh.vertex_offset as i32,
                    record: p.record,
                    bounds: [0.0; 4],
                })
        })
    }
}

#[cfg(test)]
#[path = "water_fft_mesh_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "water_fft_publication_tests.rs"]
mod publication_tests;

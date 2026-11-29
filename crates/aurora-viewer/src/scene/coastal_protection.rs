//! Reserve authored geometry where it intersects the render-only coastal bed.
use super::{DrawRecord, GeomKey, GpuGeom, Scene, water_bed};
use crate::world::{
    World,
    coastal::{DOMAIN_HALF, Mesh, Rect},
};
use glam::{DMat4, DVec2, DVec3, Mat4, Vec3};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use uuid::Uuid;

const MAX_SLOTS: usize = 8192;
const MAX_FACES: usize = 65536;
const MAX_SURFACES: usize = 64;
const MAX_TRIANGLES: usize = 32768;
const MAX_SURFACE_TRIANGLES: usize = 8192;
const MAX_WORK: usize = 2_000_000;
const MAX_RETAINED_BYTES: usize = 32 * 1024 * 1024;
const MAX_SCAN_TIME: std::time::Duration = std::time::Duration::from_millis(2);

#[derive(Clone)]
struct Surface {
    id: Uuid,
    index: usize,
    geom: Arc<GpuGeom>,
    model: Mat4,
    placement: Placement,
    faces: u64,
    min: DVec3,
    max: DVec3,
    exterior_parts: Option<Vec<[DVec3; 2]>>,
    triangles: usize,
    rounding: f64,
}
impl Surface {
    fn same(&self, other: &Self) -> bool {
        self.id == other.id
            && self.index == other.index
            && Arc::ptr_eq(&self.geom, &other.geom)
            && self.placement == other.placement
            && self.faces == other.faces
            && self.exterior_parts == other.exterior_parts
    }
}
#[derive(Clone, Default)]
pub(super) struct Snapshot {
    surfaces: Vec<Surface>,
    bounds_only: Vec<[DVec3; 2]>,
}
impl Snapshot {
    pub fn same(&self, other: &Self) -> bool {
        self.bounds_only == other.bounds_only
            && self.surfaces.len() == other.surfaces.len()
            && self.surfaces.iter().zip(&other.surfaces).all(|(a, b)| a.same(b))
    }
    // A known footprint still protects a streamed placeholder or a mesh whose
    // triangle data is unavailable. Quantization tolerates sub-cell motion.
    pub(super) fn protect_bounds(&mut self, min: DVec3, max: DVec3) {
        let min = (min / 2.0).floor() * 2.0;
        let max = (max / 2.0).ceil() * 2.0;
        if self.bounds_only.len() < MAX_SURFACES {
            self.bounds_only.push([min, max]);
        } else {
            // Merge into the rectangle that covers the least extra XY area.
            // Objects on opposite shores should not erase the water between.
            let cost = |b: &[DVec3; 2]| {
                let old = (b[1] - b[0]).truncate();
                let joined = (b[1].max(max) - b[0].min(min)).truncate();
                joined.x * joined.y - old.x * old.y
            };
            let near = self.bounds_only.iter_mut().min_by(|a, b| cost(a).total_cmp(&cost(b))).unwrap();
            near[0] = near[0].min(min);
            near[1] = near[1].max(max);
        }
    }
    #[cfg(test)]
    pub(super) fn reserves(&self, rect: Rect, ceiling: f64, origin: DVec2) -> bool {
        let near = rect.min - origin;
        let far = rect.max - origin;
        let overlaps = |lo: DVec3, hi: DVec3| lo.z <= ceiling && lo.truncate().cmple(far).all() && hi.truncate().cmpge(near).all();
        self.bounds_only.iter().any(|b| overlaps(b[0], b[1])) || self.surfaces.iter().any(|s| overlaps(s.min, s.max))
    }
    // Client-authored draws and the coastal query use main-local coordinates.
    // Return global rectangles for conservative subcell clipping.
    pub(super) fn exclusions(&self, ceiling: f64, origin: DVec2) -> impl Iterator<Item = Rect> + '_ {
        self.bounds_only
            .iter()
            .copied()
            .chain(self.surfaces.iter().flat_map(|s| {
                s.exterior_parts
                    .iter()
                    .flatten()
                    .copied()
                    .chain(s.exterior_parts.is_none().then_some([s.min, s.max]))
            }))
            .filter(move |b| b[0].z <= ceiling)
            .map(move |b| Rect {
                min: origin + b[0].truncate(),
                max: origin + b[1].truncate(),
            })
    }
    pub fn len(&self) -> usize {
        self.surfaces.len() + self.bounds_only.len()
    }
    pub fn is_empty(&self) -> bool {
        self.surfaces.is_empty() && self.bounds_only.is_empty()
    }
}

/// Read the submitted model, including its current GPU mover anchor. Prediction
/// at a new Instant is NOT the state of a budget-deferred object's old records.
#[derive(Clone, Copy, PartialEq)]
struct Placement {
    model: Mat4,
    local: Mat4,
    anchor: Option<Mat4>,
}
impl Placement {
    fn rounding(self, min: Vec3, max: Vec3) -> f64 {
        let Some(anchor) = self.anchor else {
            return transform_rounding(self.model, min, max);
        };
        // Bound both shader matrix stages and CPU-composition rounding, even
        // when large opposing translations cancel in the final model.
        let abs_mul = |m: Mat4, p: glam::DVec4| {
            let m = m.as_dmat4();
            glam::DVec4::new(
                m.row(0).abs().dot(p),
                m.row(1).abs().dot(p),
                m.row(2).abs().dot(p),
                m.row(3).abs().dot(p),
            )
        };
        let extent = min.abs().max(max.abs()).as_dvec3().extend(1.0);
        tolerance(abs_mul(anchor, abs_mul(self.local, extent)).max_element()) * 4.0
    }
}
fn effective_model(scene: &Scene, record: DrawRecord) -> Result<Placement, &'static str> {
    let local = Mat4::from_cols_array_2d(&record.model);
    let anchor = if let Some(anchor) = record.anchor() {
        let palette = scene.palettes.get(anchor as usize).ok_or("missing drawn anchor")?;
        Some(Mat4::from_cols_array_2d(palette))
    } else {
        None
    };
    let affine = |m: Mat4| m.row(3) == glam::Vec4::W;
    if !affine(local) || anchor.is_some_and(|a| !affine(a)) {
        return Err("nonaffine drawn model");
    }
    let model = anchor.map_or(local, |anchor| anchor * local);
    if !model.is_finite() {
        return Err("invalid drawn model");
    }
    Ok(Placement { model, local, anchor })
}
fn transform_rounding(model: Mat4, min: Vec3, max: Vec3) -> f64 {
    let extent = min.abs().max(max.abs()).as_dvec3().extend(1.0);
    let m = model.as_dmat4();
    let rows = [m.row(0).abs(), m.row(1).abs(), m.row(2).abs()];
    tolerance(rows.into_iter().map(|r| r.dot(extent)).fold(0.0, f64::max))
}
fn geometric_bounds(model: Mat4, min: Vec3, max: Vec3) -> Result<(DVec3, DVec3), &'static str> {
    if !min.is_finite() || !max.is_finite() || min.cmpgt(max).any() {
        return Err("invalid geometry bounds");
    }
    let model = model.as_dmat4();
    let mut lo = DVec3::splat(f64::INFINITY);
    let mut hi = DVec3::splat(f64::NEG_INFINITY);
    for x in [min.x, max.x] {
        for y in [min.y, max.y] {
            for z in [min.z, max.z] {
                let p = model.transform_point3(DVec3::new(x as f64, y as f64, z as f64));
                if !p.is_finite() {
                    return Err("nonfinite transformed bounds");
                }
                lo = lo.min(p);
                hi = hi.max(p);
            }
        }
    }
    Ok((lo, hi))
}
// The mesh and anchor math in the GPU takes place in f32. Keep its margin for
// intersections with actual exterior geometry, after classifying the exact seam.
fn bounds(model: Mat4, min: Vec3, max: Vec3) -> Result<(DVec3, DVec3), &'static str> {
    let (lo, hi) = geometric_bounds(model, min, max)?;
    let margin = DVec3::splat(transform_rounding(model, min, max));
    Ok((lo - margin, hi + margin))
}
fn relevant(min: DVec3, max: DVec3, occupied: &[Rect], origin: DVec2) -> bool {
    let half = DOMAIN_HALF as f64;
    if min.x > half || min.y > half || max.x < -half || max.y < -half {
        return false;
    }
    !occupied
        .iter()
        .any(|r| min.truncate().cmpge(r.min - origin).all() && max.truncate().cmple(r.max - origin).all())
}

// The error margin must not grow a foundation across an exact border on an
// unrelated axis. A slight overhang to the east still leaves the north and
// south strips attached along the full width of a rectangular region.
fn exterior_bounds(min: DVec3, max: DVec3, margin: f64, occupied: &[Rect], origin: DVec2) -> (DVec3, DVec3) {
    let mut lo = min - DVec3::splat(margin);
    let mut hi = max + DVec3::splat(margin);
    for rect in occupied {
        let near = rect.min - origin;
        let far = rect.max - origin;
        for axis in 0..2 {
            let along = 1 - axis;
            if min[along] >= far[along] || max[along] <= near[along] {
                continue;
            }
            if min[axis] == near[axis] {
                lo[axis] = min[axis];
            }
            if max[axis] == far[axis] {
                hi[axis] = max[axis];
            }
        }
    }
    (lo, hi)
}

// Most region objects are fully inside received land. Bound the submitted
// unanchored draw about its local origin first, avoiding double-precision
// composition and per-face checks for those objects. Absolute axis lengths
// enclose rotations, negative scale and off-center geometry. The pad covers
// f32 arithmetic in this upper bound and in the vertex shader.
fn definitely_disjoint(record: &DrawRecord, geom: &GpuGeom, occupied: &[Rect], origin: DVec2, ceiling: f64) -> bool {
    if record.anchor().is_some() || !geom.min.is_finite() || !geom.max.is_finite() || geom.min.cmpgt(geom.max).any() {
        return false;
    }
    let model = Mat4::from_cols_array_2d(&record.model);
    if model.row(3) != glam::Vec4::W {
        return false;
    }
    let e = geom.min.abs().max(geom.max.abs());
    let span = model.x_axis.truncate().abs() * e.x + model.y_axis.truncate().abs() * e.y + model.z_axis.truncate().abs() * e.z;
    let center = model.w_axis.truncate();
    let pad = (span + center.abs()).max_element() * (32.0 * f32::EPSILON) + 0.01;
    let lo = center - span - Vec3::splat(pad);
    let hi = center + span + Vec3::splat(pad);
    lo.is_finite() && hi.is_finite() && (f64::from(lo.z) > ceiling || !relevant(lo.as_dvec3(), hi.as_dvec3(), occupied, origin))
}

// A drawn face can retain its last culling bounds while its detailed mesh,
// record or placement is replaced. Use the same current sphere as scene
// submission, including the anchor update, to protect only that part of the
// exterior. A sphere bounds an exclusion; it never contributes bed height.
fn reserve_streaming_draw(
    snapshot: &mut Snapshot,
    gpu: &super::ObjGpu,
    placement: Option<Placement>,
    occupied: &[Rect],
    origin: DVec2,
    ceiling: f64,
) {
    let (center, radius) = gpu.sphere();
    let limits = if center.is_finite() && radius.is_finite() && radius > 0. {
        let extent = DVec3::splat(f64::from(radius));
        Some((center.as_dvec3() - extent, center.as_dvec3() + extent))
    } else {
        // A transient object may have a submitted model before it has usable
        // culling bounds. Rigid SL volumes/meshes use normalized object space,
        // with their scale and any link transform in the submitted model.
        placement.and_then(|p| geometric_bounds(p.model, Vec3::splat(-0.5), Vec3::splat(0.5)).ok())
    };
    if let Some((lo, hi)) = limits
        && lo.z <= ceiling
        && relevant(lo, hi, occupied, origin)
    {
        let margin = tolerance(lo.abs().max(hi.abs()).max_element()).max(0.01);
        let (min, max) = exterior_bounds(lo, hi, margin, occupied, origin);
        snapshot.protect_bounds(min, max);
    }
    // Without a usable placement or culling bound there is no located surface
    // to protect. A later streamed draw is picked up by the next scan.
}

// A high-detail mesh can be a whole estate surround with empty water in its
// middle. Conservatively reserve groups of actual triangles from the existing
// picking tree instead of filling that middle with one object bounding box.
#[derive(Default)]
struct CoastIndices {
    builds: Vec<(Arc<GpuGeom>, usize)>,
    triangles: usize,
    groups: usize,
}
impl CoastIndices {
    fn reserve_faces(
        &mut self,
        scene: &Scene,
        snapshot: &mut Snapshot,
        geom: &Arc<GpuGeom>,
        placement: Placement,
        faces: u64,
        occupied: &[Rect],
        origin: DVec2,
        ceiling: f64,
    ) {
        for (index, face) in geom.pick_faces.iter().enumerate() {
            if (faces & (1 << index)) == 0 {
                continue;
            }
            let Some(face) = face else { continue };
            let mut reserve = |lo, hi| {
                if let Ok((min, max)) = geometric_bounds(placement.model, lo, hi)
                    && min.z <= ceiling
                    && relevant(min, max, occupied, origin)
                {
                    let (min, max) = exterior_bounds(min, max, placement.rounding(lo, hi), occupied, origin);
                    snapshot.protect_bounds(min, max);
                }
            };
            let triangles = face.indices.len() / 3;
            if triangles >= super::pick_accel::MIN_TRIANGLES && self.groups <= 256 - 32 {
                let ask = self.triangles.saturating_add(triangles) <= 262_144 && !scene.coast.index_job.load(Ordering::Relaxed);
                let accel = if ask {
                    face.accel.get_or_ask(|| {
                        self.triangles += triangles;
                        self.builds.push((geom.clone(), index));
                    })
                } else {
                    face.accel.ready()
                };
                if let Some(accel) = accel {
                    // The traversal is at most 32 boxes, without reading any
                    // triangle on the render thread. A group's empty water
                    // becomes available as soon as the worker finishes.
                    accel.coastal_bounds(|lo, hi| {
                        self.groups += 1;
                        reserve(lo, hi);
                    });
                    continue;
                }
            }
            reserve(face.bounds.center - face.bounds.half, face.bounds.center + face.bounds.half);
        }
    }

    fn submit(self, scene: &Scene) {
        if self.builds.is_empty() {
            return;
        }
        let busy = scene.coast.index_job.clone();
        busy.store(true, Ordering::Relaxed);
        scene.jobs.run(move || {
            for (geom, index) in self.builds {
                if let Some(Some(face)) = geom.pick_faces.get(index) {
                    face.accel.build(&face.positions, &face.indices);
                }
            }
            busy.store(false, Ordering::Relaxed);
        });
    }
}

/// Interior objects are discarded using submitted transforms before examining
/// their face geometry. Detailed exterior snapshots and exact worker tests have
/// fixed budgets. Further exterior objects reserve their displayed bounds.
pub(super) fn gather(
    scene: &Scene,
    world: &World,
    occupied: &[Rect],
    origin: DVec2,
    bed_height_limit: f64,
    record: impl Fn(u32) -> Option<DrawRecord>,
) -> Result<Snapshot, &'static str> {
    // The object slab retains vacated slots after streaming. An elapsed-time
    // veto restarts from slot zero each frame and permanently starves a busy
    // scene. Keep the detailed footprint and worker budgets deterministic.
    if occupied.len() > 512 {
        return Err("metadata slot/footprint budget");
    }
    let mut result = Snapshot::default();
    let mut indices = CoastIndices::default();
    let mut triangles = 0usize;
    let mut retained = 0usize;
    // Shared prim/sculpt geometry is common. Reuse only within this immutable
    // scene scan, so mesh replacements on the next frame are observed.
    let mut last_geom = None;
    for (index, gpu) in scene.gpu.iter().enumerate() {
        if gpu.faces.is_empty() {
            continue;
        }
        // World pcode/flex state can be newer than budget-deferred records.
        // Exclude only actual displayed GPU kinds, never future object shape.
        if !water_bed::rigid_draw_candidate(gpu)
            || matches!(
                gpu.geom,
                Some(
                    GeomKey::Tree { .. }
                        | GeomKey::Grass { .. }
                        | GeomKey::Flexible { .. }
                        | GeomKey::AvatarPart(_)
                        | GeomKey::AvatarMorph { .. }
                )
            )
        {
            continue;
        }
        // Rigid faces share a model and mover anchor in sync_object. Read the
        // submitted placement once; skip interior objects before per-face work.
        let Some(first) = gpu.faces.iter().find(|face| water_bed::opaque(face) && !face.first_person_hidden) else {
            continue;
        };
        let submitted = record(first.record);
        let reserve = |result: &mut Snapshot| {
            let placement = submitted.and_then(|r| effective_model(scene, r).ok());
            reserve_streaming_draw(result, gpu, placement, occupied, origin, bed_height_limit);
        };
        let (Some(record), Some(key)) = (submitted, gpu.geom) else {
            reserve(&mut result);
            continue;
        };
        if last_geom.as_ref().is_none_or(|(old, _)| *old != key) {
            let Some(geom) = scene.geom_ready(&key) else {
                reserve(&mut result);
                continue;
            };
            last_geom = Some((key, geom));
        }
        let (_, geom) = last_geom.as_ref().unwrap();
        if definitely_disjoint(&record, geom, occupied, origin, bed_height_limit) {
            continue;
        }
        let Ok(placement) = effective_model(scene, record) else {
            reserve(&mut result);
            continue;
        };
        let model = placement.model;
        let Ok((min, max)) = geometric_bounds(model, geom.min, geom.max) else {
            reserve(&mut result);
            continue;
        };
        // Real terrain and its exterior share a line. A region-sized seabed
        // prim ending exactly there has no area on the generated side. Testing
        // inflated bounds first erased a whole row of exterior triangles.
        if !relevant(min, max, occupied, origin) {
            continue;
        }
        let rounding = placement.rounding(geom.min, geom.max);
        let margin = rounding + transform_rounding(model, geom.min, geom.max);
        let (min, max) = exterior_bounds(min, max, margin, occupied, origin);
        if min.z > bed_height_limit {
            continue;
        }
        if model.determinant().abs() < 1e-12
            || matches!(key, GeomKey::SculptPlaceholder { .. })
            || gpu.faces.len() > 64
            || geom.faces.len() > 64
            || geom.pick_faces.len() > 64
        {
            result.protect_bounds(min, max);
            continue;
        }
        let Some(object) = world.objects.get(index) else {
            // The draw can outlive its object slot during streaming. Its GPU
            // geometry still gives a local extent to protect.
            result.protect_bounds(min, max);
            continue;
        };
        let mut faces = 0u64;
        let mut count = 0usize;
        let mut has_details = true;
        for face in &gpu.faces {
            if !water_bed::opaque(face) || face.first_person_hidden {
                continue;
            }
            let Some(bit) = 1u64.checked_shl(u32::from(face.te_index)) else {
                has_details = false;
                break;
            };
            if faces & bit != 0 {
                continue;
            }
            faces |= bit;
            let Some(pick) = geom.pick_faces.get(face.te_index as usize).and_then(Option::as_ref) else {
                has_details = false;
                break;
            };
            if pick.indices.is_empty() || !pick.indices.len().is_multiple_of(3) {
                has_details = false;
                break;
            }
            count = count.saturating_add(pick.indices.len() / 3);
        }
        // The Arc retains all faces and any lazy picking acceleration.
        let bytes = std::mem::size_of::<GpuGeom>()
            + geom.faces.capacity() * std::mem::size_of::<Option<aurora_render::MeshAlloc>>()
            + geom.pick_faces.capacity() * std::mem::size_of::<Option<super::picking::PickFace>>()
            + geom.joint_bounds.capacity() * std::mem::size_of::<super::animesh::JointBounds>()
            + geom
                .pick_faces
                .iter()
                .flatten()
                .map(|pick| {
                    pick.positions.capacity() * 12
                        + pick.uvs.capacity() * 8
                        + pick.indices.capacity() * 2
                        + (pick.indices.len() / 3 + 1) * 132
                })
                .sum::<usize>();
        if !has_details
            || result.surfaces.len() == MAX_SURFACES
            || count > MAX_SURFACE_TRIANGLES
            || triangles.saturating_add(count) > MAX_TRIANGLES
            || retained.saturating_add(bytes) > MAX_RETAINED_BYTES
        {
            if has_details && (max - min).truncate().max_element() >= 64.0 {
                indices.reserve_faces(scene, &mut result, geom, placement, faces, occupied, origin, bed_height_limit);
            } else {
                result.protect_bounds(min, max);
            }
            continue;
        }
        triangles += count;
        retained += bytes;
        // Preview strips and the exact worker use the same broad-phase groups.
        // Even after the worker exhausts its triangle budget, disconnected
        // geometry cannot suppress seabed in the empty middle of its bounds.
        let exterior_parts = if count >= super::pick_accel::MIN_TRIANGLES && (max - min).truncate().max_element() >= 64.0 {
            let mut coarse = Snapshot::default();
            indices.reserve_faces(scene, &mut coarse, geom, placement, faces, occupied, origin, bed_height_limit);
            Some(coarse.bounds_only)
        } else {
            None
        };
        result.surfaces.push(Surface {
            exterior_parts,
            id: object.full_id,
            index,
            rounding,
            placement,
            geom: geom.clone(),
            model,
            faces,
            min,
            max,
            triangles: count,
        });
    }
    indices.submit(scene);
    Ok(result)
}

/// Complete rigid opaque display bounds for height-support EXCLUSION only.
/// Unlike coast protection, received footprints are not excluded. No triangle
/// geometry is retained and no bound is treated as an inferred solid bed.
#[derive(Clone, PartialEq)]
pub(super) struct SupportBound {
    id: Uuid,
    index: usize,
    placement: Placement,
    faces: u64,
    pub min: DVec3,
    pub max: DVec3,
}

impl SupportBound {
    /// Exact world-lattice rectangle consumed by support exclusion rasterization.
    /// Geometry Z is deliberately unused: an authored bound excludes XY samples,
    /// never certifies a solid bed height. Keep conversion before floor/ceil.
    pub(super) fn exclusion_cells(&self) -> (glam::Vec2, glam::Vec2) {
        let cell = aurora_render::ocean_support::CELL;
        (
            (self.min.truncate().as_vec2() / cell - glam::Vec2::splat(0.5)).floor(),
            (self.max.truncate().as_vec2() / cell - glam::Vec2::splat(0.5)).ceil(),
        )
    }
    fn same_exclusion(&self, other: &Self) -> bool {
        self.id == other.id
            && self.index == other.index
            && self.placement == other.placement
            && self.faces == other.faces
            && self.exclusion_cells() == other.exclusion_cells()
    }
}
/// Preserve strict membership/placement guards; only LOD-derived bounds which
/// exclude identical cells may reuse the existing certified support publication.
pub(super) fn same_support_exclusions<'a>(
    mut old: impl Iterator<Item = &'a SupportBound>,
    mut next: impl Iterator<Item = &'a SupportBound>,
) -> bool {
    loop {
        match (old.next(), next.next()) {
            (None, None) => return true,
            (Some(a), Some(b)) if a.same_exclusion(b) => {}
            _ => return false,
        }
    }
}
#[cfg(test)]
pub(super) fn support_bound_differences(old: &[SupportBound], next: &[SupportBound]) -> Vec<String> {
    old.iter()
        .zip(next)
        .filter(|(a, b)| a != b)
        .map(|(a, b)| {
            format!(
                "index={} id={} placement_same={} faces_same={} min={:?}->{:?} max={:?}->{:?}",
                a.index,
                a.id,
                a.placement == b.placement,
                a.faces == b.faces,
                a.min,
                b.min,
                a.max,
                b.max
            )
        })
        .collect()
}

pub(super) fn support_bounds(
    scene: &Scene,
    world: &World,
    record: impl Fn(u32) -> Option<DrawRecord>,
) -> Result<Vec<SupportBound>, &'static str> {
    support_bounds_with_deadline(scene, world, record, MAX_SCAN_TIME)
}
fn support_bounds_with_deadline(
    scene: &Scene,
    world: &World,
    record: impl Fn(u32) -> Option<DrawRecord>,
    deadline: std::time::Duration,
) -> Result<Vec<SupportBound>, &'static str> {
    let started = std::time::Instant::now();
    let mut result = Vec::new();
    let mut occupied_slots = 0usize;
    let mut faces_seen = 0usize;
    for (index, gpu) in scene.gpu.iter().enumerate() {
        // Vacated draw slots persist across streaming. Bound the actual work
        // while allowing an otherwise small scene to recover after a crossing.
        if index.is_multiple_of(64) && started.elapsed() > deadline {
            return Err("metadata scan deadline");
        }
        if gpu.faces.is_empty() {
            continue;
        }
        occupied_slots += 1;
        if occupied_slots > MAX_SLOTS {
            return Err("metadata slot/footprint budget");
        }
        faces_seen = faces_seen.checked_add(gpu.faces.len()).ok_or("metadata face budget")?;
        if faces_seen > MAX_FACES {
            return Err("metadata face budget");
        }
        // A live draw without matching object identity cannot be certified.
        let object = world.objects.get(index).ok_or("drawn object identity unavailable")?;
        // World pcode/flex state can be newer than budget-deferred records.
        // Exclude only actual displayed GPU kinds, never future object shape.
        if !water_bed::rigid_draw_candidate(gpu)
            || matches!(
                gpu.geom,
                Some(
                    GeomKey::Tree { .. }
                        | GeomKey::Grass { .. }
                        | GeomKey::Flexible { .. }
                        | GeomKey::AvatarPart(_)
                        | GeomKey::AvatarMorph { .. }
                )
            )
        {
            continue;
        }
        let mut faces = 0u64;
        let mut model = None;
        for (face_index, face) in gpu.faces.iter().enumerate() {
            if face_index.is_multiple_of(64) && started.elapsed() > deadline {
                return Err("metadata scan deadline");
            }
            if !water_bed::opaque(face) || face.first_person_hidden {
                continue;
            }
            if face.te_index >= 64 {
                return Err("unsupported opaque face index");
            }
            let next = effective_model(scene, record(face.record).ok_or("draw record unavailable")?)?;
            if model.is_some_and(|m| m != next) {
                return Err("inconsistent face placements");
            }
            model = Some(next);
            faces |= 1u64 << face.te_index;
        }
        let Some(placement) = model else { continue };
        let model = placement.model;
        let key = gpu.geom.ok_or("opaque geometry unavailable")?;
        // Support uses only a conservative XY exclusion, including for a
        // displayed sculpt placeholder. Its submitted geometry must be ready
        // and its current transformed bounds finite, just like any rigid draw.
        let geom = scene.geom_ready(&key).ok_or("opaque geometry not ready")?;
        let (mut min, mut max) = bounds(model, geom.min, geom.max)?;
        let rounding = placement.rounding(geom.min, geom.max);
        min -= DVec3::splat(rounding);
        max += DVec3::splat(rounding);
        if !min.as_vec3().is_finite() || !max.as_vec3().is_finite() {
            return Err("unrepresentable support bounds");
        }
        result.push(SupportBound {
            id: object.full_id,
            index,
            placement,
            faces,
            min,
            max,
        });
    }
    if started.elapsed() > deadline {
        return Err("support metadata deadline");
    }
    Ok(result)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    Safe,
    Conflict,
    Unknown(&'static str),
}
struct Budget<'a> {
    left: usize,
    cancel: &'a AtomicBool,
}
impl Budget<'_> {
    fn charge(&mut self) -> Result<(), &'static str> {
        if self.left == 0 {
            return Err("triangle protection work budget");
        }
        self.left -= 1;
        if self.left.is_multiple_of(256) && self.cancel.load(Ordering::Relaxed) {
            return Err("cancelled authored protection");
        }
        Ok(())
    }
}
fn tolerance(magnitude: f64) -> f64 {
    0.001 + magnitude * f32::EPSILON as f64 * 8.0
}

/// Constant-capacity halfspace clipping. Unlike the existing UI clipper this
/// keeps world z, vertical segments and f64 intermediates; no mesh Boolean.
#[cfg(test)]
fn conflict(c: [DVec3; 3], a: [DVec3; 3]) -> Result<bool, &'static str> {
    conflict_with_rounding(c, a, 0.0)
}
fn conflict_with_rounding(c: [DVec3; 3], a: [DVec3; 3], rounding: f64) -> Result<bool, &'static str> {
    if c.iter().chain(&a).any(|p| !p.is_finite()) {
        return Err("nonfinite triangle");
    }
    let u = c[1] - c[0];
    let v = c[2] - c[0];
    let det = u.truncate().perp_dot(v.truncate());
    if !det.is_finite() || det <= 1e-12 {
        return Err("degenerate coast projection");
    }
    let normal = (a[1] - a[0]).cross(a[2] - a[0]);
    if !normal.is_finite() || normal.length_squared() <= 1e-24 {
        return Err("degenerate authored triangle");
    }
    let normal_length = normal.length();
    if !normal_length.is_finite() || (normal.z != 0.0 && normal.z.abs() <= normal_length * 1e-10) {
        return Err("ambiguous authored orientation");
    }
    let magnitude = c.iter().chain(&a).map(|p| p.abs().max_element()).fold(0.0, f64::max);
    let epsilon = tolerance(magnitude).max(rounding);
    let gradient_x = (u.z * v.y - v.z * u.y) / det;
    let gradient_y = (u.x * v.z - v.x * u.z) / det;
    let height_epsilon = epsilon * (1.0 + gradient_x.abs() + gradient_y.abs());
    if !height_epsilon.is_finite() {
        return Err("ambiguous height uncertainty");
    }
    let mut input = [DVec3::ZERO; 12];
    input[..3].copy_from_slice(&a);
    let mut len = 3;
    for edge in 0..3 {
        let start = c[edge].truncate();
        let direction = c[(edge + 1) % 3].truncate() - start;
        let edge_len = direction.length();
        if edge_len <= 1e-12 {
            return Err("degenerate coast edge");
        }
        let distance = |p: DVec3| direction.perp_dot(p.truncate() - start) / edge_len + epsilon * 2.0;
        let mut output = [DVec3::ZERO; 12];
        let mut n = 0usize;
        let mut push = |p| -> Result<(), &'static str> {
            if n == output.len() {
                return Err("clipped polygon capacity");
            }
            output[n] = p;
            n += 1;
            Ok(())
        };
        for j in 0..len {
            let p = input[j];
            let q = input[(j + 1) % len];
            let dp = distance(p);
            let dq = distance(q);
            if dp >= 0.0 {
                push(p)?;
            }
            if (dp >= 0.0) != (dq >= 0.0) {
                push(p + (q - p) * (dp / (dp - dq)))?;
            }
        }
        input = output;
        len = n;
        if len == 0 {
            return Ok(false);
        }
    }
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for p in &input[..len] {
        let q = p.truncate() - c[0].truncate();
        let x = q.perp_dot(v.truncate()) / det;
        let y = u.truncate().perp_dot(q) / det;
        let delta = c[0].z + x * u.z + y * v.z - p.z;
        if !delta.is_finite() {
            return Err("nonfinite height difference");
        }
        lo = lo.min(delta);
        hi = hi.max(delta);
    }
    // All orientations get actual contact protection. Only upward surfaces
    // get top-view overtopping protection: a wall is NOT an infinite solid bed.
    let contact = lo <= height_epsilon && hi >= -height_epsilon;
    let upward = normal.z > 0.0;
    Ok(contact || (upward && hi >= -height_epsilon))
}
fn overlap(a: DVec3, b: DVec3, c: DVec3, d: DVec3) -> bool {
    a.truncate().cmplt(d.truncate()).all() && b.truncate().cmpgt(c.truncate()).all()
}

/// Clip affected generated triangles on a worker. After the exact-triangle work
/// budget, remaining overlaps reserve the conservative displayed bounds.
pub(super) fn protect(snapshot: &Snapshot, meshes: &mut Vec<Mesh>, origin: DVec2, cancel: &AtomicBool) -> Verdict {
    protect_with_budget(snapshot, meshes, origin, Budget { left: MAX_WORK, cancel })
}
fn protect_with_budget(snapshot: &Snapshot, meshes: &mut Vec<Mesh>, origin: DVec2, mut budget: Budget<'_>) -> Verdict {
    let cancel = budget.cancel;
    let exact: Vec<_> = snapshot
        .surfaces
        .iter()
        .map(|s| (s, transformed_triangles(s, &mut budget).ok()))
        .collect();
    for mesh in meshes.iter_mut() {
        let (x, y) = aurora_net::handle_to_origin(mesh.handle);
        let offset = (DVec2::new(x as f64, y as f64) - origin).extend(0.0);
        let lo = mesh.min.as_dvec3() + offset;
        let hi = mesh.max.as_dvec3() + offset;
        let affected = |min: DVec3, max: DVec3| hi.z >= min.z && overlap(lo, hi, min, max);
        let bounds: Vec<_> = snapshot.bounds_only.iter().filter(|b| affected(b[0], b[1])).collect();
        let surfaces: Vec<_> = exact.iter().filter(|(s, _)| affected(s.min, s.max)).collect();
        if bounds.is_empty() && surfaces.is_empty() {
            continue;
        }
        let mut keep = Vec::with_capacity(mesh.indices.len() / 3);
        for tri in mesh.indices.as_chunks::<3>().0 {
            if keep.len().is_multiple_of(256) && cancel.load(Ordering::Relaxed) {
                return Verdict::Unknown("cancelled authored protection");
            }
            let coast = tri.map(|i| Vec3::from_array(mesh.vertices[i as usize].pos).as_dvec3() + offset);
            let min = coast[0].min(coast[1]).min(coast[2]);
            let max = coast[0].max(coast[1]).max(coast[2]);
            let touches = |lo: DVec3, hi: DVec3| max.z >= lo.z && overlap(min, max, lo, hi);
            let blocked = bounds.iter().any(|b| touches(b[0], b[1]))
                || surfaces.iter().any(|(s, triangles)| {
                    if !touches(s.min, s.max)
                        || s.exterior_parts
                            .as_ref()
                            .is_some_and(|parts| !parts.iter().any(|b| touches(b[0], b[1])))
                    {
                        return false;
                    }
                    let Some(triangles) = triangles else {
                        return true;
                    };
                    triangles.iter().any(|t| {
                        if budget.charge().is_err() {
                            return true;
                        }
                        let lo = t[0].min(t[1]).min(t[2]);
                        let hi = t[0].max(t[1]).max(t[2]);
                        let pad = DVec3::splat(tolerance(lo.abs().max(hi.abs()).max_element()).max(s.rounding));
                        touches(lo - pad, hi + pad) && conflict_with_rounding(coast, *t, s.rounding).unwrap_or(true)
                    })
                });
            keep.push(!blocked);
        }
        if keep.contains(&false) {
            mesh.retain_triangles(&keep);
        }
    }
    meshes.retain(|m| !m.indices.is_empty());
    if cancel.load(Ordering::Relaxed) {
        Verdict::Unknown("cancelled authored protection")
    } else if meshes.is_empty() {
        Verdict::Conflict
    } else {
        Verdict::Safe
    }
}

fn transformed_triangles(surface: &Surface, budget: &mut Budget<'_>) -> Result<Vec<[DVec3; 3]>, &'static str> {
    let model: DMat4 = surface.model.as_dmat4();
    // Exactly-sized worker copies: <=32768 * 72 bytes, no per-frame copy.
    let mut tris = Vec::with_capacity(surface.triangles);
    for face in 0..64 {
        if surface.faces & (1u64 << face) == 0 {
            continue;
        }
        let pick = surface
            .geom
            .pick_faces
            .get(face)
            .and_then(Option::as_ref)
            .ok_or("opaque CPU face unavailable")?;
        for indices in pick.indices.as_chunks::<3>().0 {
            budget.charge()?;
            let mut tri = [DVec3::ZERO; 3];
            for j in 0..3 {
                let p = pick.positions.get(indices[j] as usize).ok_or("invalid authored index")?;
                tri[j] = model.transform_point3(Vec3::from_array(*p).as_dvec3());
                if !tri[j].is_finite() {
                    return Err("nonfinite authored position");
                }
            }
            // Keep transformed winding, including mirrors: object.wgsl
            // uses cofactor(model), not determinant-divided inverse transpose.
            // Collapsed indices are common in streamed LODs. A zero-area
            // triangle cannot rasterize or cover any generated seafloor; the
            // remaining triangles of the same mesh still need exact clipping.
            if (tri[1] - tri[0]).cross(tri[2] - tri[0]).length_squared() > 0.0 {
                tris.push(tri);
            }
        }
    }
    Ok(tris)
}

#[cfg(test)]
mod tests {
    use super::super::{SurfaceGpu, picking::tests::scene_with_two_objects};
    use super::*;
    fn record() -> DrawRecord {
        let mut r = SurfaceGpu::default().record(Vec3::ZERO);
        r.model = Mat4::IDENTITY.to_cols_array_2d();
        r
    }
    #[test]
    fn water_ocean_support_exclusion_original_arithmetic_boundaries_and_origins() {
        let (world, scene, _, _) = scene_with_two_objects();
        let bound = support_bounds_with_deadline(&scene, &world, |_| Some(record()), std::time::Duration::from_secs(1))
            .unwrap()
            .remove(0);
        for (lo, hi) in [
            (-1.001, 1.001),
            (-0.999, 0.999),
            (-768., 768.),
            (1., 3.),
            (-3., -1.),
            (1e8, 1e8 + 64.),
            (-1e8, -1e8 + 64.),
        ] {
            let mut b = bound.clone();
            b.min = DVec3::new(lo, lo, -100.);
            b.max = DVec3::new(hi, hi, 100.);
            for origin in [glam::Vec2::splat(-384.), glam::Vec2::new(-416., -352.), glam::Vec2::splat(1e8)] {
                let cell = aurora_render::ocean_support::CELL;
                let original_lo =
                    ((b.min.truncate().as_vec2() / cell - glam::Vec2::splat(0.5)).floor() - origin / cell).max(glam::Vec2::ZERO);
                let original_hi = ((b.max.truncate().as_vec2() / cell - glam::Vec2::splat(0.5)).ceil() - origin / cell)
                    .min(glam::Vec2::splat((aurora_render::ocean_support::SIZE - 1) as f32));
                let (global_lo, global_hi) = b.exclusion_cells();
                assert_eq!((global_lo - origin / cell).max(glam::Vec2::ZERO), original_lo);
                assert_eq!(
                    (global_hi - origin / cell).min(glam::Vec2::splat((aurora_render::ocean_support::SIZE - 1) as f32)),
                    original_hi
                );
            }
        }
        let mut a = bound.clone();
        a.min.x = 0.999;
        a.max.x = 3.;
        let mut b = a.clone();
        b.min.x = 1.001;
        assert_ne!(a.exclusion_cells(), b.exclusion_cells(), "positive occupied-cell boundary");
        a.min.x = -1.001;
        b.min.x = -0.999;
        assert_ne!(a.exclusion_cells(), b.exclusion_cells(), "negative occupied-cell boundary");
        a.min.x = f64::INFINITY;
        assert!(
            !a.exclusion_cells().0.is_finite(),
            "helper does not saturate unknown coordinates into integer cells; scanner rejects them"
        );
    }
    #[test]
    fn water_ocean_support_lod_exclusion_preserves_safety_guards() {
        let (world, scene, _, _) = scene_with_two_objects();
        let old = support_bounds_with_deadline(&scene, &world, |_| Some(record()), std::time::Duration::from_secs(1)).unwrap();
        assert!(same_support_exclusions(old.iter(), old.iter()));
        let mut next = old.clone();
        next[0].max.z += 0.01;
        assert!(
            same_support_exclusions(old.iter(), next.iter()),
            "height of an exclusion is not a sampled solid bed"
        );
        next[0].max.x += 4.;
        assert!(
            !same_support_exclusions(old.iter(), next.iter()),
            "new potentially occupied XY cells require a rebuild"
        );
        next = old.clone();
        next[0].placement.model.w_axis.x += 0.001;
        assert!(
            !same_support_exclusions(old.iter(), next.iter()),
            "even subcell placement motion remains conservatively invalidated"
        );
        next = old.clone();
        next[0].placement.model.w_axis.z += 0.001;
        assert!(
            !same_support_exclusions(old.iter(), next.iter()),
            "Z placement remains strict even though exclusion bounds do not sample Z"
        );
        next = old.clone();
        next[0].faces ^= 1;
        assert!(!same_support_exclusions(old.iter(), next.iter()));
        next = old.clone();
        next[0].id = uuid::Uuid::nil();
        assert!(!same_support_exclusions(old.iter(), next.iter()));
        next = old.clone();
        next[0].index += 1;
        assert!(!same_support_exclusions(old.iter(), next.iter()));
        next = old.clone();
        next.pop();
        assert!(!same_support_exclusions(old.iter(), next.iter()));
        next = old.clone();
        next.reverse();
        assert!(
            !same_support_exclusions(old.iter(), next.iter()),
            "do not silently reinterpret source membership/order"
        );
    }
    #[test]
    fn water_ocean_support_complete_bounds_arrival_faces_transform_and_refusal() {
        let (world, mut scene, front, back) = scene_with_two_objects();
        let record = record();
        let scan = |scene: &Scene, r| support_bounds_with_deadline(scene, &world, |_| Some(r), std::time::Duration::from_secs(1)).unwrap();
        let first = scan(&scene, record);
        assert_eq!(first.len(), 2);
        scene.gpu.resize_with(MAX_SLOTS + 128, Default::default);
        assert!(
            first == scan(&scene, record),
            "vacated draw slots after streaming carry no exclusion"
        );
        let mut added = scene.gpu[front].faces[0];
        added.te_index = 1;
        scene.gpu[front].faces.push(added);
        assert!(first != scan(&scene, record), "new opaque face invalidates certification");
        scene.gpu[front].faces.pop();
        scene.gpu[front].faces[0].pass = super::super::Pass::Blend;
        let removed = scan(&scene, record);
        assert!(first != removed);
        scene.gpu[front].faces[0].pass = super::super::Pass::Opaque;
        assert!(first == scan(&scene, record));
        let mut moved = record;
        moved.model = Mat4::from_translation(Vec3::X).to_cols_array_2d();
        assert!(first != scan(&scene, moved));
        scene.gpu[back].faces[0].first_person_hidden = true;
        assert!(first != scan(&scene, record));
        scene.gpu[back].faces[0].first_person_hidden = false;
        scene.gpu[back].geom = None;
        assert!(support_bounds(&scene, &world, |_| Some(record)).is_err());
        assert!(support_bounds_with_deadline(&scene, &world, |_| Some(record), std::time::Duration::ZERO).is_err());
        // No received-region exclusion and no dependency on coast enablement.
        assert!(!scene.extend_ocean_terrain);
    }
    fn coast(z: f64) -> [DVec3; 3] {
        [DVec3::new(0., 0., z), DVec3::new(2., 0., z), DVec3::new(0., 2., z)]
    }
    #[test]
    fn water_coast_exact_floor_hole_sliver_vertical_and_mirrored() {
        let floor = coast(0.);
        assert!(!conflict(coast(-1.), floor).unwrap());
        assert!(conflict(coast(1.), floor).unwrap());
        assert!(conflict(coast(0.), [floor[2], floor[1], floor[0]]).unwrap());
        assert!(!conflict(coast(1.), [floor[2], floor[1], floor[0]]).unwrap());
        let outside = floor.map(|p| p + DVec3::new(3., 3., 0.));
        assert!(!conflict(coast(1.), outside).unwrap());
        // Bounding boxes overlap, but this projected coverage gap is empty.
        let gap = [DVec3::new(1.4, 1.4, 1.), DVec3::new(1.6, 1.4, 1.), DVec3::new(1.4, 1.6, 1.)];
        assert!(!conflict(gap, floor).unwrap());
        let sliver = [DVec3::new(0.999, -1., 0.), DVec3::new(1.001, -1., 0.), DVec3::new(1., 3., 0.)];
        assert!(conflict(coast(1.), sliver).unwrap());
        let wall = [DVec3::new(0.5, 0.5, -1.), DVec3::new(0.5, 1., -1.), DVec3::new(0.5, 0.5, 1.)];
        assert!(conflict(coast(0.), wall).unwrap());
        assert!(!conflict(coast(2.), wall).unwrap());
        assert!(conflict(coast(0.), [wall[2], wall[1], wall[0]]).unwrap());
        assert!(conflict(coast(0.), [DVec3::ZERO; 3]).is_err());
    }
    #[test]
    fn water_coast_snapshot_actual_records_arrivals_masks_identity_and_unready() {
        let (mut world, mut scene, front, back) = scene_with_two_objects();
        let mut record = record();
        let scan = |s: &Scene, w: &World, r| gather(s, w, &[], DVec2::ZERO, f64::INFINITY, |_| Some(r)).unwrap();
        let initial = scan(&scene, &world, record);
        assert_eq!(initial.surfaces.len(), 2);
        let mut changed = initial.clone();
        changed.surfaces[0].faces = 0;
        assert!(!initial.same(&changed));
        changed = initial.clone();
        changed.surfaces[0].geom = Arc::new(GpuGeom {
            faces: Vec::new(),
            min: Vec3::ZERO,
            max: Vec3::ONE,
            joint_bounds: Vec::new(),
            pick_faces: Vec::new(),
        });
        assert!(!initial.same(&changed));
        scene.gpu[front].faces[0].pass = super::super::Pass::Blend;
        assert!(!initial.same(&scan(&scene, &world, record)));
        scene.gpu[front].faces[0].pass = super::super::Pass::Opaque;
        world.objects.get_mut(front).unwrap().pcode = aurora_prim::params::LL_PCODE_LEGACY_TREE;
        world.objects.get_mut(front).unwrap().position += Vec3::splat(100.);
        assert!(initial.same(&scan(&scene, &world, record)));
        record.model = Mat4::from_translation(Vec3::X).to_cols_array_2d();
        assert!(!initial.same(&scan(&scene, &world, record)));
        scene.palettes[0] = Mat4::from_translation(Vec3::Y).to_cols_array_2d();
        record.set_anchor(Some(0));
        assert_eq!(
            scan(&scene, &world, record).surfaces[0].model.w_axis.truncate(),
            Vec3::new(1., 1., 0.)
        );
        let anchored = scan(&scene, &world, record);
        // Same composed matrix, different two-stage submitted transform must
        // still invalidate: shader rounding can differ under cancellation.
        scene.palettes[0] = Mat4::from_translation(Vec3::new(1., 1., 0.)).to_cols_array_2d();
        record.model = Mat4::IDENTITY.to_cols_array_2d();
        assert!(!anchored.same(&scan(&scene, &world, record)));
        world.objects.get_mut(front).unwrap().full_id = Uuid::new_v4();
        let mut unanchored = record;
        unanchored.set_anchor(None);
        unanchored.model = Mat4::IDENTITY.to_cols_array_2d();
        assert!(!initial.same(&scan(&scene, &world, unanchored)));
        scene.gpu[front].faces[0].first_person_hidden = true;
        scene.gpu[back].faces[0].first_person_hidden = true;
        let empty = scan(&scene, &world, record);
        assert!(empty.is_empty());
        scene.gpu[back].faces[0].first_person_hidden = false;
        assert!(!empty.same(&scan(&scene, &world, record)));
        scene.gpu[back].geom = None;
        scene.gpu[back].center = Vec3::new(32., 48., 1.);
        scene.gpu[back].radius = 2.;
        let reserved = scan(&scene, &world, record);
        assert_eq!(reserved.bounds_only.len(), 1);
        let at = |x| Rect {
            min: DVec2::new(x, 46.),
            max: DVec2::new(x + 4., 49.),
        };
        assert!(reserved.reserves(at(30.), 20., DVec2::ZERO));
        assert!(!reserved.reserves(at(80.), 20., DVec2::ZERO));
        scene.gpu[back].radius = f32::NAN;
        let placed = gather(&scene, &world, &[], DVec2::ZERO, f64::INFINITY, |_| Some(record)).unwrap();
        assert_eq!(
            placed.bounds_only.len(),
            1,
            "a temporarily missing sphere uses its live draw placement"
        );
        assert!(
            gather(&scene, &world, &[], DVec2::ZERO, f64::INFINITY, |_| None)
                .unwrap()
                .is_empty()
        );
    }
    #[test]
    fn water_coast_interior_placeholder_exclusion_uses_current_drawn_bounds() {
        let (world, mut scene, front, back) = scene_with_two_objects();
        let old_key = scene.gpu[front].geom.unwrap();
        let key = GeomKey::SculptPlaceholder { hash: 0, lod: 0 };
        let ready = scene.geoms.remove(&old_key).unwrap();
        scene.geoms.insert(key, ready);
        scene.gpu[front].geom = Some(key);
        scene.gpu[back].faces.clear();
        let origin = DVec2::new(1024., 2048.);
        let occupied = [Rect {
            min: origin,
            max: origin + DVec2::splat(256.),
        }];
        let mut r = record();
        r.model = Mat4::from_translation(Vec3::new(128., 128., 20.)).to_cols_array_2d();
        let scan = |s: &Scene, r| gather(s, &world, &occupied, origin, f64::INFINITY, |_| Some(r));
        assert!(scan(&scene, r).is_ok_and(|snapshot| snapshot.is_empty()));
        // Moving only the GPU anchor can bring the displayed surface across the edge.
        scene.palettes[0] = Mat4::from_translation(Vec3::new(128., 0., 0.)).to_cols_array_2d();
        r.set_anchor(Some(0));
        assert_eq!(scan(&scene, r).unwrap().bounds_only.len(), 1);
        scene.geoms.remove(&key);
        // update_anchors moves the submitted culling sphere before sync_coast.
        // While the detailed geometry is absent, reserve only the touched edge.
        scene.gpu[front].center = Vec3::new(256., 128., 20.);
        scene.gpu[front].radius = 1.0;
        let reserved = scan(&scene, r).unwrap();
        let edge = |y| Rect {
            min: origin + DVec2::new(256., y),
            max: origin + DVec2::new(260., y + 4.),
        };
        assert!(reserved.reserves(edge(127.), 20., origin));
        assert!(!reserved.reserves(edge(140.), 20., origin));
        scene.gpu[front].radius = f32::NAN;
        let placed = scan(&scene, r).unwrap();
        assert!(placed.reserves(edge(127.), 20., origin));
        assert!(!placed.reserves(edge(140.), 20., origin));
    }
    #[test]
    fn water_coast_flush_foundation_and_real_overhang_use_different_footprints() {
        let (world, mut scene, _, back) = scene_with_two_objects();
        scene.gpu[back].faces.clear();
        let origin = DVec2::new(196608., 229376.);
        let occupied = [Rect {
            min: origin,
            max: origin + DVec2::splat(256.),
        }];
        let scan = |east: f32| {
            let mut r = record();
            r.model =
                Mat4::from_scale_rotation_translation(Vec3::new(256., 256., 2.), glam::Quat::IDENTITY, Vec3::new(128. + east, 128., 5.))
                    .to_cols_array_2d();
            gather(&scene, &world, &occupied, origin, 12., |_| Some(r)).unwrap()
        };
        assert!(
            scan(0.).is_empty(),
            "a full-size underwater foundation has zero exterior coverage on all four edges"
        );
        assert_eq!(
            scan(0.125).surfaces.len(),
            1,
            "an actual 12.5 cm overhang still protects its part of the exterior"
        );
        let east = scan(0.125);
        let rect = east.exclusions(12., origin).next().unwrap();
        assert!(rect.max.x > origin.x + 256.);
        assert_eq!(
            (rect.min.y, rect.max.y),
            (origin.y, origin.y + 256.),
            "east overhang cannot detach the north and south edges"
        );
    }
    #[test]
    fn water_coast_dense_island_surround_reserves_land_and_leaves_open_sides_attached() {
        let (world, mut scene, front, back) = scene_with_two_objects();
        scene.gpu[back].faces.clear();
        // Four separate seabed platforms in one rendered face, dragged past
        // four corners of a 256 m region. Their enclosing box covers its coast.
        let mut positions = Vec::new();
        let mut indices = Vec::new();
        for y in [-0.4, 0.4] {
            for x in [-0.4, 0.4] {
                let first = positions.len() as u16;
                for row in 0..=34u16 {
                    for col in 0..=34u16 {
                        positions.push([x - 0.03 + 0.06 * f32::from(col) / 34., y - 0.03 + 0.06 * f32::from(row) / 34., 0.]);
                        if row < 34 && col < 34 {
                            let a = first + row * 35 + col;
                            indices.extend([a, a + 1, a + 35, a + 1, a + 36, a + 35]);
                        }
                    }
                }
            }
        }
        let face = super::super::picking::PickFace::new(positions, Vec::new(), indices);
        assert!(face.indices.len() / 3 > MAX_SURFACE_TRIANGLES);
        let accel = face.accel.get_or_build(&face.positions, &face.indices);
        let mut groups = 0;
        accel.coastal_bounds(|_, _| groups += 1);
        assert!((4..=32).contains(&groups));
        let key = scene.gpu[front].geom.unwrap();
        let ready = scene.geoms.get_mut(&key).unwrap();
        ready.state = super::super::GeomState::Ready(Arc::new(GpuGeom {
            min: Vec3::new(-0.43, -0.43, 0.),
            max: Vec3::new(0.43, 0.43, 0.),
            faces: Vec::new(),
            joint_bounds: Vec::new(),
            pick_faces: vec![Some(face)],
        }));
        let origin = DVec2::new(196608., 229376.);
        let occupied = [Rect {
            min: origin,
            max: origin + DVec2::splat(256.),
        }];
        let mut r = record();
        r.model = Mat4::from_scale_rotation_translation(Vec3::new(400., 400., 2.), glam::Quat::IDENTITY, Vec3::new(128., 128., 4.))
            .to_cols_array_2d();
        let scan = gather(&scene, &world, &occupied, origin, 12., |_| Some(r)).unwrap();
        let covered = |x, y| scan.exclusions(12., origin).any(|rect| rect.contains(origin + DVec2::new(x, y)));
        for y in [-32., 288.] {
            for x in [-32., 288.] {
                assert!(covered(x, y));
            }
        }
        for (x, y) in [(-0.25, 128.), (256.25, 128.), (128., -0.25), (128., 256.25)] {
            assert!(!covered(x, y));
        }
    }
    #[test]
    fn water_coast_transformed_far_center_bounds_and_refusal() {
        let m = Mat4::from_scale_rotation_translation(Vec3::new(-1024., 1024., 1.), glam::Quat::IDENTITY, Vec3::new(510., 0., 0.));
        let (min, max) = bounds(m, -Vec3::splat(0.5), Vec3::splat(0.5)).unwrap();
        assert!(min.x < 0. && max.x > 1000.);
        assert!(relevant(min, max, &[], DVec2::ZERO));
        assert!(!relevant(
            min,
            max,
            &[Rect {
                min: DVec2::splat(-2000.),
                max: DVec2::splat(2000.)
            }],
            DVec2::ZERO
        ));
        assert!(bounds(Mat4::IDENTITY, Vec3::splat(f32::NAN), Vec3::ONE).is_err());
        let cancel = AtomicBool::new(true);
        assert!(matches!(
            protect(&Snapshot::default(), &mut Vec::new(), DVec2::ZERO, &cancel),
            Verdict::Unknown(_)
        ));
        let cancel = AtomicBool::new(false);
        assert!(Budget { left: 0, cancel: &cancel }.charge().is_err());
    }
    #[test]
    fn water_coast_production_worker_masks_only_authored_footprint() {
        let (world, scene, _, _) = scene_with_two_objects();
        let snapshot = gather(&scene, &world, &[], DVec2::ZERO, f64::INFINITY, |_| Some(record())).unwrap();
        let surface = snapshot.surfaces[0].clone();
        let p = glam::vec2(-2.5, 16.2);
        let other = glam::vec2(-2.5, 23.7);
        for (above, mirror, invalid, limited) in [
            (true, false, false, false),
            (false, false, false, false),
            (false, true, false, false),
            (false, false, true, false),
            (false, false, false, true),
        ] {
            let mut meshes = super::super::coastal::tests::mesh_fixture();
            let sample = |m: &[Mesh], xy| m.iter().find_map(|m| m.sample(xy));
            let bed = sample(&meshes, p).unwrap();
            let reference = sample(&meshes, other).unwrap();
            let z = bed + if above { 50. } else { -5. };
            let mut block = surface.clone();
            block.model = Mat4::from_scale(Vec3::new(if mirror { -1. } else { 1. }, 1., 1.));
            let floor = [[-3.6, 14.9, z], [-0.7, 14.9, z], [-3.6, 18.3, z]];
            block.geom = Arc::new(GpuGeom {
                faces: Vec::new(),
                joint_bounds: Vec::new(),
                min: Vec3::new(-3.6, 14.9, z),
                max: Vec3::new(-0.7, 18.3, z),
                pick_faces: vec![Some(super::super::picking::PickFace::new(
                    floor.into_iter().map(|[x, y, h]| [if mirror { -x } else { x }, y, h]).collect(),
                    Vec::new(),
                    // A collapsed LOD triangle beside a real one has no raster
                    // coverage; it must not turn the whole object into a blocker.
                    vec![0, 0, 0, 0, 1, if invalid { 99 } else { 2 }],
                ))],
            });
            block.min = DVec3::new(-3.7, 14.8, f64::from(z) - 0.01);
            block.max = DVec3::new(-0.6, 18.4, f64::from(z) + 0.01);
            block.faces = 1;
            block.triangles = 2;
            let snapshot = Snapshot {
                surfaces: vec![block],
                bounds_only: Vec::new(),
            };
            let indices: usize = meshes.iter().map(|m| m.indices.len()).sum();
            let cancel = AtomicBool::new(false);
            let budget = Budget {
                left: if limited { 0 } else { MAX_WORK },
                cancel: &cancel,
            };
            assert_eq!(protect_with_budget(&snapshot, &mut meshes, DVec2::ZERO, budget), Verdict::Safe);
            assert_eq!(sample(&meshes, other), Some(reference));
            assert_eq!(sample(&meshes, p), above.then_some(bed));
            assert_eq!(meshes.iter().map(|m| m.indices.len()).sum::<usize>() == indices, above);
        }
    }
    #[test]
    fn water_coast_crowded_exclusions_keep_separate_shores() {
        let mut snapshot = Snapshot::default();
        for i in 0..=MAX_SURFACES {
            let x = if i % 2 == 0 { -100. } else { 100. };
            let y = (i / 2) as f64 * 4.;
            let min = DVec3::new(x, y, 0.);
            snapshot.protect_bounds(min, min + DVec3::ONE);
        }
        assert_eq!(snapshot.bounds_only.len(), MAX_SURFACES);
        assert!(snapshot.bounds_only.iter().all(|[lo, hi]| hi.x < 0. || lo.x > 0.));
    }
    #[test]
    fn water_coast_moving_overhead_rigid_geometry_does_not_restart_publication() {
        let (world, scene, _, _) = scene_with_two_objects();
        let scan = |x, z| {
            let mut r = record();
            r.model = Mat4::from_translation(Vec3::new(x, 1., z)).to_cols_array_2d();
            gather(&scene, &world, &[], DVec2::ZERO, 15.0, |_| Some(r)).unwrap()
        };
        let old = scan(1., 30.);
        assert!(old.is_empty());
        assert!(old.same(&scan(23., 23.)));
        assert!(!old.same(&scan(23., 15.)));
    }
    #[test]
    fn water_coast_metadata_disjoint_full_face_budget() {
        let (mut world, mut scene, front, _) = scene_with_two_objects();
        let region = world.objects.get(front).unwrap().key.region;
        let mut update = crate::demo::action_events()
            .into_iter()
            .find_map(|event| {
                if let aurora_net::NetEvent::ObjectUpdates { mut objects, .. } = event {
                    objects.pop()
                } else {
                    None
                }
            })
            .unwrap();
        for n in 0..MAX_SLOTS {
            update.local_id = 1_000_000 + n as u32;
            update.full_id = Uuid::from_u128(1_000_000 + n as u128);
            update.parent_id = 0;
            let index = world.objects.upsert(region, update.clone());
            if index >= MAX_SLOTS {
                break;
            }
        }
        let pcode = world.objects.get(front).unwrap().pcode;
        let face = scene.gpu[front].faces[0];
        let key = scene.gpu[front].geom;
        scene.gpu.resize_with(MAX_SLOTS, Default::default);
        // Actual store lookups, transforms and all65536 face entries are scanned.
        let mut slots = 0;
        for index in 0..MAX_SLOTS {
            if let Some(object) = world.objects.get_mut(index) {
                object.pcode = pcode;
                scene.gpu[index].geom = key;
                scene.gpu[index].faces = vec![face; (MAX_FACES / MAX_SLOTS).min(8)];
                slots += 1;
            } else {
                scene.gpu[index].faces.clear();
            }
        }
        let mut record = record();
        record.model = Mat4::from_translation(Vec3::splat(100_000.)).to_cols_array_2d();
        let started = std::time::Instant::now();
        let result = gather(&scene, &world, &[], DVec2::ZERO, f64::INFINITY, |_| Some(record));
        eprintln!(
            "coast protection8192 slots /{} disjoint populated /{} faces: {:?}, completed={}",
            slots,
            slots * 8,
            started.elapsed(),
            result.is_ok()
        );
        assert_eq!(slots, MAX_SLOTS);
        assert!(result.as_ref().is_ok_and(Snapshot::is_empty));
        // An already-disjoint object can have arbitrarily many opaque faces.
        scene.gpu[front].faces = vec![face; MAX_FACES + 1];
        assert!(gather(&scene, &world, &[], DVec2::ZERO, f64::INFINITY, |_| Some(record)).is_ok());
    }
    #[test]
    fn water_coast_metadata_maximum_empty_measurement() {
        let (world, mut scene, _, _) = scene_with_two_objects();
        for gpu in &mut scene.gpu {
            gpu.faces.clear();
        }
        scene.gpu.resize_with(MAX_SLOTS, Default::default);
        let started = std::time::Instant::now();
        let result = gather(&scene, &world, &[], DVec2::ZERO, f64::INFINITY, |_| None);
        eprintln!(
            "coast protection 8192 empty metadata slots: {:?}, completed={}",
            started.elapsed(),
            result.is_ok()
        );
        assert!(result.as_ref().is_ok_and(Snapshot::is_empty));
        scene.gpu.push(Default::default());
        assert!(matches!(
            gather(&scene, &world, &[], DVec2::ZERO, f64::INFINITY, |_| None),
            Ok(snapshot) if snapshot.is_empty()
        ));
    }
}

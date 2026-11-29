//! Optional visual bathymetry from loaded opaque triangles, never collision data.
//! Bounds only admit candidates. Unknown/over-budget geometry remains unknown.
use super::{FaceDraw, GeomKey, GpuGeom, Pass, Scene, pick_accel};
use crate::media::pick::ray_triangle;
use crate::world::World;
use glam::{Mat4, Vec2, Vec3};
use std::sync::Arc;
use std::time::Instant;
use uuid::Uuid;

const MAX_SURFACES: usize = 64;
const MAX_TRIANGLES: usize = 32768;
const MAX_SURFACE_TRIANGLES: usize = 8192;
// Dense shore faces are sliced on a worker through their picking hierarchy.
// Bound the total geometry retained for a chart independently of the ray bed.
const MAX_SHORE_TRIANGLES: usize = 512 * 1024;

const DEPTH: f32 = 100.0;

pub(super) fn opaque(face: &FaceDraw) -> bool {
    matches!(face.pass, Pass::Opaque | Pass::OpaqueTwoSided)
        && !face.fully_transparent()
        && !face.water_exclusion()
        && !super::textures::is_builtin_transparent(&face.tex_id)
}

fn transformed_bounds(model: Mat4, min: Vec3, max: Vec3) -> Option<(Vec3, Vec3)> {
    if !model.is_finite() || !model.determinant().is_finite() || model.determinant().abs() < 1e-12 {
        return None;
    }
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    for x in [min.x, max.x] {
        for y in [min.y, max.y] {
            for z in [min.z, max.z] {
                let p = model.transform_point3(Vec3::new(x, y, z));
                if !p.is_finite() {
                    return None;
                }
                lo = lo.min(p);
                hi = hi.max(p);
            }
        }
    }
    Some((lo, hi))
}

#[derive(Clone)]
struct Surface {
    id: Uuid,
    index: usize,
    key: GeomKey,
    geom: Arc<GpuGeom>,
    model: Mat4,
    inverse: Mat4,
    faces: u64,
    min: Vec3,
    max: Vec3,
}

/// Immutable, bounded gathered geometry. Future coast queries may reuse this
/// representation, but a point sample is NOT proof of triangle-overlap coverage.
#[derive(Clone, Default)]
pub(super) struct Snapshot {
    surfaces: Vec<Surface>,
    pub omitted: usize,
}

pub(super) fn rigid_draw_candidate(gpu: &super::ObjGpu) -> bool {
    !(gpu.hud
        || gpu.is_avatar
        || gpu.rigged
        || gpu.owner_avatar.is_some()
        || gpu.parcel_hidden
        || gpu.hidden
        || gpu.unseen
        || gpu.rlva_hidden
        || gpu.first_person_hidden)
}
fn rigid_candidate(scene: &Scene, world: &World, index: usize) -> bool {
    let Some(gpu) = scene.gpu.get(index) else { return false };
    let Some(object) = world.objects.get(index) else { return false };
    rigid_draw_candidate(gpu) && !scene.flexibles.contains_key(&index) && super::plants::plant_face(object).is_none()
}
pub(super) fn stationary_shore(world: &World, index: usize) -> bool {
    super::water_motion::stationary_ancestry(index, |index| {
        let object = world.objects.get(index)?;
        let parent = match object.parent_key() {
            None => None,
            Some(_) => Some(world.objects.parent_of(object)?),
        };
        Some(super::water_motion::Motion {
            parent,
            speed_squared: object.velocity.length_squared(),
            angular_speed_squared: object.angular_velocity.length_squared(),
        })
    })
}
fn eligible(scene: &Scene, world: &World, index: usize) -> Option<GeomKey> {
    if !rigid_candidate(scene, world, index) {
        return None;
    }
    scene
        .gpu
        .get(index)?
        .geom
        .filter(|k| !matches!(k, GeomKey::SculptPlaceholder { .. } | GeomKey::Flexible { .. }))
}
fn admitted(min: Vec3, max: Vec3, origin: Vec2, end: Vec2, water: [f32; 2]) -> bool {
    !min.truncate().cmpgt(end).any() && !max.truncate().cmplt(origin).any() && min.z <= water[1] && max.z >= water[0] - DEPTH
}
fn priority(surface: &Surface, origin: Vec2, end: Vec2) -> (f32, f32) {
    let center = (origin + end) * 0.5;
    let distance = (center - center.clamp(surface.min.truncate(), surface.max.truncate())).length_squared();
    let overlap = (surface.max.truncate().min(end) - surface.min.truncate().max(origin)).max(Vec2::ZERO);
    (distance, -overlap.x * overlap.y)
}
// Waterlines use the finest already observed shape while the same authored
// object is still visibly eligible. Orbiting outward must not replace a real
// beach contour with a simplified silhouette. Edits/asset changes remain live.
fn finer_shore_lod(old: GeomKey, drawn: GeomKey) -> bool {
    match (old, drawn) {
        (GeomKey::Mesh { id: a, lod: i }, GeomKey::Mesh { id: b, lod: j }) => a == b && i > j,
        (GeomKey::Prim { hash: a, lod: i }, GeomKey::Prim { hash: b, lod: j })
        | (GeomKey::Sculpt { hash: a, lod: i }, GeomKey::Sculpt { hash: b, lod: j }) => a == b && i > j,
        _ => false,
    }
}

fn shore_face_cost(gpu: &super::ObjGpu, geom: &GpuGeom) -> usize {
    gpu.faces
        .iter()
        .filter(|draw| opaque(draw) && draw.te_index < 64)
        .filter_map(|draw| geom.pick_faces.get(usize::from(draw.te_index))?.as_ref())
        .map(|face| face.indices.len() / 3)
        .sum()
}

// The height range of the actual drawn face after scaling and rotation. Inland
// faces within eight metres can corroborate relief inland of the waterline.
fn crosses_water(face: &super::picking::PickFace, model: Mat4, levels: [f32; 2]) -> bool {
    let row = model.row(2);
    let center = row.truncate().dot(face.bounds.center) + row.w;
    let radius = row.truncate().abs().dot(face.bounds.half);
    let pad = 8.0 * f32::EPSILON * (row.truncate().abs().dot(face.bounds.center.abs()) + row.w.abs() + radius + 1.0);
    center + radius + pad >= levels[0] && center - radius - pad <= levels[1] + 8.0
}

/// A strictly crossing triangle produces one finite segment. Coplanar caps and
/// an edge that only touches the plane from above cannot claim a waterline.
fn waterline(triangle: [Vec3; 3], level: f32) -> Option<[Vec2; 2]> {
    let [a, b, c] = triangle;
    let mut hits = [Vec2::ZERO; 2];
    let mut count = 0;
    for (first, second) in [(a, b), (b, c), (c, a)] {
        if (first.z < level) != (second.z < level) {
            hits[count] = first.truncate().lerp(second.truncate(), (level - first.z) / (second.z - first.z));
            count += 1;
        }
    }
    (count == 2 && hits[0].distance_squared(hits[1]) > 0.000001).then_some(hits)
}

#[path = "water_cliff.rs"]
mod cliff;

const SHORE_CONTACT: f32 = 3.0; // small rock without its own extended frontage
const CLIFF_CONTACT: f32 = 8.0; // measured, locally grounded large face

/// A draw record owns one material, potentially shared by many disconnected
/// triangles. A large rock face must prove its own contact locally. A remote
/// footing, an unresolved surface or an unrelated platform vetoes certification.
fn large_rock_face(
    face: &super::picking::PickFace,
    model: Mat4,
    chart: &aurora_render::shoreward::Chart,
    levels: &[f32],
    budget: &mut usize,
) -> bool {
    // shore_surface_sample's maximum vertical reach (the public amplitude caps at 2).
    const BAND: [f32; 2] = [-0.22, 1.44];
    let mut supported = false;
    let mut ambiguous = false;
    let mut audit = |tri: &[u16]| {
        if ambiguous {
            return;
        }
        let point = |i: u16| face.positions.get(i as usize).map(|p| model.transform_point3(Vec3::from_array(*p)));
        let (Some(a), Some(b), Some(c)) = (point(tri[0]), point(tri[1]), point(tri[2])) else {
            return;
        };
        let triangle = [a, b, c];
        let normal = (b - a).cross(c - a);
        let norm = normal.length();
        if !norm.is_finite() || norm < 1e-8 || normal.z < -0.20 * norm {
            return;
        }
        let lo = a.z.min(b.z).min(c.z);
        let hi = a.z.max(b.z).max(c.z);
        for &level in levels {
            if hi <= level + BAND[0] || lo > level + BAND[1] {
                continue;
            }
            // The material record has no triangle mask. An exposed cap or a
            // near-datum platform sharing this material could inherit another
            // polygon's film. Keep the full material dry in that ambiguous case.
            if normal.z > 0.80 * norm || lo >= level || hi <= level {
                ambiguous = true;
                return;
            }
            let Some([p, q]) = waterline(triangle, level) else {
                continue;
            };
            let ray = q - p;
            let length = ray.length();
            if !length.is_finite() {
                ambiguous = true;
                return;
            }
            // Clip the segment to this tile before metric sampling. Long
            // walls can meet the bank even when both ends and centre are offshore.
            let mut first = 0.0_f32;
            let mut last = 1.0_f32;
            for axis in 0..2 {
                let low = chart.origin[axis];
                let high = low + chart.extent;
                if ray[axis].abs() < 1e-8 {
                    if p[axis] < low || p[axis] > high {
                        last = -1.;
                    }
                } else {
                    let v = (low - p[axis]) / ray[axis];
                    let w = (high - p[axis]) / ray[axis];
                    first = first.max(v.min(w));
                    last = last.min(v.max(w));
                }
            }
            if first > last {
                continue;
            }
            // Probe each occupied metre along the clipped waterline.
            let count = ((last - first) * length).ceil().max(1.) as usize;
            if *budget < count + 1 {
                *budget = 0;
                ambiguous = true;
                return;
            }
            *budget -= count + 1;
            for i in 0..=count {
                let xy = p + ray * (first + (last - first) * (i as f32 / count as f32));
                let Some(bed) = chart.receiver_bank_bed(xy, level, CLIFF_CONTACT) else {
                    continue;
                };
                // Only the submerged side can establish grounding. Inland
                // rock is occluded by the bank and cannot ground a floating face.
                if bed > level + 0.015 {
                    continue;
                }
                let lower = (bed - 0.075).min(level - 0.006).max(lo + (level - lo).min(0.001) * 0.5);
                let Some([u, v]) = waterline(triangle, lower) else {
                    ambiguous = true;
                    return;
                };
                let line = v - u;
                let t = ((xy - u).dot(line) / line.length_squared().max(1e-10)).clamp(0., 1.);
                let foot = u + line * t;
                // Lower and upper samples are on the very same drawn triangle.
                // A long sloping part cannot borrow a deep vertex metres away.
                if foot.distance_squared(xy) > 1.0
                    || !chart
                        .receiver_bank_bed(foot, level, CLIFF_CONTACT)
                        .is_some_and(|ground| lower <= ground + 0.015)
                {
                    ambiguous = true;
                    return;
                }
                supported = true;
            }
        }
    };
    if face.indices.len() / 3 > MAX_SURFACE_TRIANGLES {
        let accel = face.accel.get_or_build(&face.positions, &face.indices);
        accel.visit_water_band(model.row(2), levels, BAND, &face.indices, audit);
    } else {
        for tri in face.indices.chunks_exact(3) {
            audit(tri);
        }
    }
    supported && !ambiguous
}

fn shore_slice_cost(gpu: &super::ObjGpu, geom: &GpuGeom, model: Mat4, levels: [f32; 2]) -> usize {
    gpu.faces
        .iter()
        .filter(|draw| opaque(draw) && draw.te_index < 64)
        .filter_map(|draw| geom.pick_faces.get(usize::from(draw.te_index))?.as_ref())
        .filter(|face| crosses_water(face, model, levels))
        .map(|face| face.indices.len() / 3)
        .sum()
}

impl Snapshot {
    #[cfg(test)]
    pub fn gather(scene: &Scene, world: &World, origin: Vec2, extent: f32, water: [f32; 2], now: Instant) -> Self {
        Self::gather_mode(scene, world, origin, extent, water, now, None, false)
    }

    pub fn gather_bed(
        scene: &Scene,
        world: &World,
        origin: Vec2,
        extent: f32,
        water: [f32; 2],
        now: Instant,
        previous: Option<&Self>,
    ) -> Self {
        Self::gather_mode(scene, world, origin, extent, water, now, previous, false)
    }

    pub fn gather_shore(scene: &Scene, world: &World, origin: Vec2, extent: f32, water: [f32; 2], now: Instant, previous: &Self) -> Self {
        Self::gather_mode(scene, world, origin, extent, water, now, Some(previous), true)
    }

    fn gather_mode(
        scene: &Scene,
        world: &World,
        origin: Vec2,
        extent: f32,
        water: [f32; 2],
        now: Instant,
        previous: Option<&Self>,
        shore: bool,
    ) -> Self {
        let previous: std::collections::HashMap<_, _> = previous
            .into_iter()
            .flat_map(|snapshot| &snapshot.surfaces)
            .map(|surface| (surface.index, surface))
            .collect();
        let mut result = Self::default();
        let mut triangles = 0;
        let mut builds = Vec::new();
        let end = origin + Vec2::splat(extent);
        for (index, gpu) in scene.gpu.iter().enumerate() {
            let Some(key) = eligible(scene, world, index) else { continue };
            let Some(object) = world.objects.get(index) else { continue };
            if shore && !stationary_shore(world, index) {
                continue;
            }
            if !gpu.faces.iter().any(opaque) {
                continue;
            }
            let Some(drawn_geom) = scene.geom_ready(&key) else { continue };
            let (key, geom) = match previous.get(&index) {
                Some(old) if old.id == object.full_id && finer_shore_lod(old.key, key) => (old.key, old.geom.clone()),
                _ => (key, drawn_geom),
            };
            let Some((pos, rot, _)) = Scene::object_transform(world, index, now, 0) else {
                continue;
            };
            let model = scene.drawn_model(gpu, object, world.visual_scale_at(index, now), Some(key), pos, rot);
            let Some((min, max)) = transformed_bounds(model, geom.min, geom.max) else {
                continue;
            };
            if !admitted(min, max, origin, end, water) || (shore && max.z < water[0]) {
                continue;
            }
            result.surfaces.push(Surface {
                id: object.full_id,
                index,
                key,
                geom,
                model,
                inverse: model.inverse(),
                faces: 0,
                min,
                max,
            });
            result.surfaces.sort_by(|a, b| {
                let pa = priority(a, origin, end);
                let pb = priority(b, origin, end);
                // Beaches and islands often span the camera-local clutter.
                // Reserve the coast budget for the largest overlapping drawn surfaces.
                let (a0, a1, b0, b1) = if shore {
                    (pa.1, pa.0, pb.1, pb.0)
                } else {
                    (pa.0, pa.1, pb.0, pb.1)
                };
                a0.total_cmp(&b0).then_with(|| a1.total_cmp(&b1)).then_with(|| a.id.cmp(&b.id))
            });
            if result.surfaces.len() > MAX_SURFACES {
                result.surfaces.pop();
                result.omitted += 1;
            }
        }
        for surface in &mut result.surfaces {
            let gpu = &scene.gpu[surface.index];
            // Keep the resident lower-detail floor until its replacement can
            // answer rays. A complex incoming LOD must not blank a beach while
            // its acceleration structure is being prepared on a worker.
            if !shore
                && let Some(old) = previous.get(&surface.index)
                && old.id == surface.id
                && finer_shore_lod(surface.key, old.key)
            {
                let cost = shore_face_cost(gpu, &surface.geom);
                let remaining = MAX_TRIANGLES - triangles;
                let room = remaining.saturating_sub(shore_face_cost(gpu, &old.geom));
                let mut ready = (1..=room.min(MAX_SURFACE_TRIANGLES)).contains(&cost);
                if ready {
                    for draw in gpu.faces.iter().filter(|d| opaque(d) && d.te_index < 64) {
                        let i = usize::from(draw.te_index);
                        if let Some(Some(face)) = surface.geom.pick_faces.get(i)
                            && face.indices.len() / 3 >= pick_accel::MIN_TRIANGLES
                            && face.accel.get_or_ask(|| builds.push((surface.geom.clone(), i))).is_none()
                        {
                            ready = false;
                        }
                    }
                    if !ready {
                        triangles += cost;
                    }
                }
                if !ready && let Some((lo, hi)) = transformed_bounds(surface.model, old.geom.min, old.geom.max) {
                    surface.key = old.key;
                    surface.geom = old.geom.clone();
                    surface.min = lo;
                    surface.max = hi;
                }
            }
            if shore && let GeomKey::Mesh { id, lod } = surface.key {
                // An uploaded high-detail beach can exceed the entire analysis
                // budget on a single face. Prefer a complete already-resident
                // coarser silhouette to dropping that coastline on zoom-in.
                let remaining = MAX_SHORE_TRIANGLES - triangles;
                if shore_slice_cost(gpu, &surface.geom, surface.model, water) > remaining {
                    for lower in (0..lod).rev() {
                        let key = GeomKey::Mesh { id, lod: lower };
                        let candidate = previous
                            .get(&surface.index)
                            .filter(|old| old.id == surface.id && old.key == key)
                            .map(|old| old.geom.clone())
                            .or_else(|| scene.geom_ready(&key));
                        if let Some(geom) = candidate
                            && (1..=remaining).contains(&shore_slice_cost(gpu, &geom, surface.model, water))
                        {
                            surface.key = key;
                            surface.geom = geom;
                            break;
                        }
                    }
                }
            }
            let geom = &surface.geom;
            let mut faces = 0u64;
            let mut surface_triangles = 0;
            for draw in gpu.faces.iter().filter(|f| opaque(f)) {
                let face = usize::from(draw.te_index);
                let Some(Some(pick)) = geom.pick_faces.get(face).filter(|_| face < 64) else {
                    continue;
                };
                if shore && !crosses_water(pick, surface.model, water) {
                    continue;
                }
                let count = pick.indices.len() / 3;
                let limit = if shore { MAX_SHORE_TRIANGLES } else { MAX_TRIANGLES };
                if (!shore && surface_triangles + count > MAX_SURFACE_TRIANGLES) || count > limit - triangles {
                    result.omitted += 1;
                    continue;
                }
                surface_triangles += count;
                triangles += count;
                // Charge unavailable faces too; one batched async request is
                // bounded by the same total triangle budget, never a frame build.
                if !shore && count >= pick_accel::MIN_TRIANGLES {
                    let ready = pick.accel.get_or_ask(|| builds.push((geom.clone(), face)));
                    if ready.is_none() {
                        result.omitted += 1;
                        continue;
                    }
                }
                faces |= 1 << face;
            }
            surface.faces = faces;
        }
        result.surfaces.retain(|s| s.faces != 0);
        if !builds.is_empty() {
            scene.jobs.run(move || {
                for (geom, face) in builds {
                    if let Some(Some(f)) = geom.pick_faces.get(face) {
                        f.accel.build(&f.positions, &f.indices);
                    }
                }
            });
        }
        result
    }

    pub fn same_shore(&self, other: &Self) -> bool {
        self.surfaces.len() == other.surfaces.len()
            && self.surfaces.iter().zip(&other.surfaces).all(|(a, b)| {
                a.id == b.id && a.index == b.index && Arc::ptr_eq(&a.geom, &b.geom) && a.model == b.model && a.faces == b.faces
            })
    }

    /// Intersect actual drawn upward-facing triangles with each water plane.
    /// A submerged-floor ray can never see the dry side of a mesh-built beach.
    /// Horizontal decks wholly above the surface contribute no contour.
    pub fn visit_shore_crossings(&self, origin: Vec2, levels: &[f32], emit: &mut dyn FnMut(aurora_render::shoreward::Crossing)) {
        self.visit_water_crossings(origin, levels, None, &mut |line, _| emit(line));
    }

    /// Include outward vertical sides of rocks already qualified as physical
    /// receivers. Do not pass these intersections to the wave-seeding survey.
    #[cfg(test)]
    pub fn visit_rock_fronts(&self, levels: &[f32], receivers: &[u64], emit: &mut dyn FnMut(aurora_render::shoreward::Crossing)) {
        self.visit_rock_faces(levels, receivers, &mut |line, _| emit(line));
    }

    pub fn visit_rock_faces(&self, levels: &[f32], receivers: &[u64], emit: &mut dyn FnMut(aurora_render::shoreward::Crossing, f32)) {
        self.visit_water_crossings(Vec2::ZERO, levels, Some(receivers), emit);
    }

    fn visit_water_crossings(
        &self,
        origin: Vec2,
        levels: &[f32],
        receivers: Option<&[u64]>,
        emit: &mut dyn FnMut(aurora_render::shoreward::Crossing, f32),
    ) {
        use aurora_render::shoreward::Crossing;
        for (source, s) in self.surfaces.iter().enumerate() {
            let mask = receivers.map_or(s.faces, |r| r.get(source).copied().unwrap_or(0));
            if mask == 0 {
                continue;
            }
            for (i, face) in s.geom.pick_faces.iter().enumerate() {
                if i >= 64 || mask & (1 << i) == 0 {
                    continue;
                }
                let Some(face) = face else { continue };
                let mut intersect = |tri: &[u16]| {
                    let point = |v: u16| {
                        face.positions
                            .get(v as usize)
                            .map(|p| s.model.transform_point3(Vec3::from_array(*p)))
                    };
                    let (Some(a), Some(b), Some(c)) = (point(tri[0]), point(tri[1]), point(tri[2])) else {
                        return;
                    };
                    let up = (b - a).cross(c - a);
                    let enough_slope = if receivers.is_some() {
                        up.z >= -0.20 * up.length() && up.truncate().length_squared() > 0.10 * up.length_squared()
                    } else {
                        up.z > up.length() * 0.001
                    };
                    if !up.is_finite() || !enough_slope {
                        return;
                    }
                    let low = a.z.min(b.z).min(c.z);
                    let high = a.z.max(b.z).max(c.z);
                    for &level in levels {
                        if low >= level || high < level {
                            continue;
                        }
                        if let Some(points) = waterline([a, b, c], level) {
                            let mut hits = points.map(|p| p - origin);
                            // Keep the downslope side on the left of the segment.
                            // A mesh-built island often has submerged simulator
                            // terrain on both sides of its visible waterline.
                            if (hits[1] - hits[0]).perp_dot(up.truncate()) < 0.0 {
                                hits.swap(0, 1);
                            }
                            emit(Crossing {
                                a: hits[0],
                                b: hits[1],
                                level,
                                source: source as u8,
                            }, up.z / up.length().max(1e-12));
                        }
                    }
                };
                if face.indices.len() / 3 > MAX_SURFACE_TRIANGLES {
                    let index = face.accel.get_or_build(&face.positions, &face.indices);
                    index.visit_waterline(s.model.row(2), levels, &face.indices, intersect);
                } else {
                    for tri in face.indices.chunks_exact(3) {
                        intersect(tri);
                    }
                }
            }
        }
    }

    #[cfg(test)]
    pub fn shore_crossings(&self, origin: Vec2, levels: &[f32]) -> Vec<aurora_render::shoreward::Crossing> {
        let mut crossings = Vec::new();
        self.visit_shore_crossings(origin, levels, &mut |s| crossings.push(s));
        crossings
    }

    // Each sample names its contributing surface. A moving prop can invalidate
    // its own depths without retiring the waterline of every other object.
    pub fn current_surfaces(&self, scene: &Scene, world: &World, now: Instant, mut used: u64) -> u64 {
        let current = |surface: &Surface| {
            let Some(object) = world.objects.get(surface.index).filter(|o| o.full_id == surface.id) else {
                return false;
            };
            let Some(gpu) = scene.gpu.get(surface.index) else { return false };
            let Some(key) = eligible(scene, world, surface.index) else {
                return false;
            };
            let Some(geom) = scene.geom_ready(&key) else { return false };
            let Some((pos, rot, _)) = Scene::object_transform(world, surface.index, now, 0) else {
                return false;
            };
            let model = scene.drawn_model(gpu, object, world.visual_scale_at(surface.index, now), Some(surface.key), pos, rot);
            let faces = gpu
                .faces
                .iter()
                .filter(|f| opaque(f) && f.te_index < 64)
                .fold(0u64, |m, f| m | (1 << f.te_index));
            (Arc::ptr_eq(&geom, &surface.geom) || finer_shore_lod(key, surface.key) || finer_shore_lod(surface.key, key))
                && model == surface.model
                && faces & surface.faces == surface.faces
        };
        let mut valid = 0;
        while used != 0 {
            let i = used.trailing_zeros();
            used &= used - 1;
            if self.surfaces.get(i as usize).is_some_and(current) {
                valid |= 1 << i;
            }
        }
        valid
    }

    /// Source faces remain receivers. Small grounded outcrops can share support
    /// across their visible triangles; larger materials prove same-triangle
    /// contact with the local bed. Classify once on the chart worker; material
    /// checks and the draw transform are revalidated before record upload.
    pub fn receiver_faces(&self, chart: &aurora_render::shoreward::Chart, levels: &[f32], seeds: u64) -> Vec<u64> {
        // Bound all large-face depth lookups per chart rebuild. A face that
        // cannot finish its audit receives no material flag.
        let mut large_budget = MAX_SHORE_TRIANGLES;
        self.surfaces
            .iter()
            .enumerate()
            .map(|(index, s)| {
                if seeds & (1 << index) != 0 {
                    return s.faces;
                }
                let extent = (s.max - s.min).truncate();
                if !chart.active {
                    return 0;
                }
                if extent.max_element() > 2. * aurora_render::shoreward::CELL {
                    let mut mask = 0;
                    for (i, face) in s.geom.pick_faces.iter().enumerate().take(64) {
                        let bit = 1u64 << i;
                        if large_budget > 0
                            && s.faces & bit != 0
                            && let Some(face) = face
                            && (large_rock_face(face, s.model, chart, levels, &mut large_budget)
                                || cliff::grounded(face, s.model, chart, levels, &mut large_budget))
                        {
                            mask |= bit;
                        }
                    }
                    return mask;
                }
                let mut eligible = 0;
                for &level in levels {
                    if s.min.z >= level || s.max.z <= level {
                        continue;
                    }
                    let center = (s.max + s.min).truncate() * 0.5;
                    if chart
                        .receiver_bank_bed(center, level, SHORE_CONTACT + 0.5 * extent.length())
                        .is_none()
                    {
                        continue;
                    }
                    let mut grounded = false;
                    let mut crossing = 0u64;
                    for (i, face) in s.geom.pick_faces.iter().enumerate().take(64) {
                        let bit = 1u64 << i;
                        let Some(face) = face.as_ref().filter(|_| s.faces & bit != 0) else {
                            continue;
                        };
                        for tri in face.indices.as_chunks::<3>().0 {
                            let [Some(a), Some(b), Some(c)] = tri.map(|i| {
                                face.positions
                                    .get(i as usize)
                                    .map(|p| s.model.transform_point3(Vec3::from_array(*p)))
                            }) else {
                                continue;
                            };
                            let triangle = [a, b, c];
                            let normal = (b - a).cross(c - a);
                            if !normal.is_finite() || normal.length_squared() < 1e-16 {
                                continue;
                            }
                            if !grounded {
                                grounded = triangle.iter().any(|p| {
                                    p.z < level - 0.005
                                        && chart
                                            .receiver_bank_bed(p.truncate(), level, SHORE_CONTACT)
                                            .is_some_and(|bed| p.z <= bed + 0.015)
                                });
                            }
                            if crossing & bit == 0
                                && normal.z >= -0.20 * normal.length()
                                && let Some([a, b]) = waterline(triangle, level)
                                && chart.receiver_bank_bed((a + b) * 0.5, level, SHORE_CONTACT).is_some()
                            {
                                crossing |= bit;
                            }
                            if grounded && crossing & bit != 0 {
                                break;
                            }
                        }
                    }
                    if grounded {
                        eligible |= crossing;
                    }
                }
                eligible
            })
            .collect()
    }

    /// A reused object slot, edited face or moving parent must stop receiving the
    /// film immediately, even while a replacement chart is being surveyed.
    pub fn spray_source_visible(&self, scene: &Scene, world: &World, now: Instant, source: u8) -> bool {
        let Some(s) = self.surfaces.get(source as usize) else { return false };
        let Some(o) = world.objects.get(s.index) else { return false };
        let Some(root) = world.objects.get(crate::build::root_of(world, s.index)) else { return false };
        (root.update_flags | o.update_flags) & crate::build::edits::FLAGS_PHANTOM == 0
            && !world.derender.contains(&root.full_id) && !world.derender.contains(&o.full_id)
            && !world.particles_blocked(&o.owner_id) && world.parcel_object_visible(s.index)
            && crate::snapshot::isolate::object_visible(world, s.index)
            && stationary_shore(world, s.index)
            && self.current_surfaces(scene,world,now,1u64 << source) != 0
    }

    pub fn receiver_records(&self, scene: &Scene, world: &World, now: Instant, receivers: &[u64], output: &mut Vec<u32>) {
        let used = receivers
            .iter()
            .enumerate()
            .fold(0u64, |bits, (i, faces)| bits | (u64::from(*faces != 0) << i));
        let mut valid = self.current_surfaces(scene, world, now, used);
        while valid != 0 {
            let source = valid.trailing_zeros() as usize;
            valid &= valid - 1;
            let s = &self.surfaces[source];
            if stationary_shore(world, s.index) {
                output.extend(scene.gpu[s.index].faces.iter().filter_map(|face| {
                    (face.te_index < 64 && receivers[source] & (1 << face.te_index) != 0 && opaque(face)).then_some(face.record)
                }));
            }
        }
    }

    #[cfg(test)]
    pub fn current(&self, scene: &Scene, world: &World, now: Instant) -> bool {
        self.current_surfaces(scene, world, now, u64::MAX).count_ones() as usize == self.surfaces.len()
    }

    /// Survey true relief above still water on this particular drawn shape.
    /// The first eight metres of dry surfaces are sufficient for bank evidence.
    pub fn bank_relief(&self, xy: Vec2, level: f32, owner: u8) -> f32 {
        let Some(surface) = self.surfaces.get(usize::from(owner)) else {
            return 0.;
        };
        if surface.max.z <= level + 0.008 || xy.cmplt(surface.min.truncate()).any() || xy.cmpgt(surface.max.truncate()).any() {
            return 0.;
        }
        let depth = surface_hit(surface, xy.extend(level + 8.001), 8.001, true);
        (8.001 - depth).max(0.)
    }

    /// Highest real upward-facing triangle within 100 m below this water level.
    /// No normalizing the transformed direction: t remains world metres.
    #[cfg(test)]
    pub fn sample(&self, xy: Vec2, water: f32) -> Option<f32> {
        self.sample_hit(xy, water).map(|(_, z)| z)
    }

    pub fn sample_hit(&self, xy: Vec2, water: f32) -> Option<(u8, f32)> {
        if !xy.is_finite() || !water.is_finite() {
            return None;
        }
        let from = xy.extend(water - 0.001);
        let mut best = DEPTH;
        let mut owner = 0;
        for (index, surface) in self.surfaces.iter().enumerate() {
            let before = best;
            if xy.cmplt(surface.min.truncate()).any()
                || xy.cmpgt(surface.max.truncate()).any()
                || surface.min.z > from.z
                || surface.max.z < from.z - best
            {
                continue;
            }
            best = surface_hit(surface, from, best, false);
            if best < before {
                owner = index as u8;
            }
        }
        (best < DEPTH).then_some((owner, from.z - best))
    }
}

fn surface_hit(surface: &Surface, from: Vec3, mut best: f32, build: bool) -> f32 {
    let origin = surface.inverse.transform_point3(from);
    let direction = surface.inverse.transform_vector3(-Vec3::Z);
    for (face, pick) in surface.geom.pick_faces.iter().enumerate() {
        if face >= 64 || surface.faces & (1 << face) == 0 {
            continue;
        }
        let Some(pick) = pick else { continue };
        let accepts = |_: [u16; 3], hit: &crate::media::pick::TriangleHit| {
            let normal = surface.inverse.transpose().transform_vector3(hit.e1.cross(hit.e2));
            normal.is_finite() && normal.z > normal.length() * 0.001
        };
        if pick.indices.len() / 3 >= pick_accel::MIN_TRIANGLES {
            let tree = if build {
                Some(pick.accel.get_or_build(&pick.positions, &pick.indices))
            } else {
                pick.accel.get_or_ask(|| {})
            };
            if let Some(accel) = tree {
                best = accel.nearest_filtered(&pick.positions, &pick.indices, origin, direction, true, best, accepts);
            }
        } else {
            for tri in pick.indices.as_chunks::<3>().0 {
                let p = |i: u16| pick.positions.get(i as usize).map(|p| Vec3::from_array(*p));
                let (Some(a), Some(b), Some(c)) = (p(tri[0]), p(tri[1]), p(tri[2])) else {
                    continue;
                };
                if let Some(hit) = ray_triangle(origin, direction, a, b, c, true)
                    && hit.t > 0.0
                    && hit.t < best
                    && accepts(*tri, &hit)
                {
                    best = hit.t;
                }
            }
        }
    }
    best
}

pub(super) fn combine(received: Option<f32>, authored: Option<f32>, fallback: f32) -> f32 {
    match (received, authored) {
        (Some(a), Some(b)) => a.max(b),
        (Some(a), None) | (None, Some(a)) => a,
        (None, None) => fallback,
    }
}

#[cfg(test)]
mod tests {
    use super::super::picking::PickFace;
    use super::*;
    use glam::Quat;

    fn snapshot(positions: Vec<[f32; 3]>, indices: Vec<u16>, model: Mat4, ready: bool) -> Snapshot {
        let pick = PickFace {
            bounds: super::super::blend_order::FaceBounds::of(&positions),
            uvs: vec![[0.0; 2]; positions.len()],
            positions,
            indices,
            accel: Default::default(),
        };
        if ready {
            pick.accel.build(&pick.positions, &pick.indices);
        }
        let min = pick.bounds.center - pick.bounds.half;
        let max = pick.bounds.center + pick.bounds.half;
        let (lo, hi) = transformed_bounds(model, min, max).expect("valid fixture");
        let geom = Arc::new(GpuGeom {
            faces: Vec::new(),
            min,
            max,
            joint_bounds: Vec::new(),
            pick_faces: vec![Some(pick)],
        });
        Snapshot {
            surfaces: vec![Surface {
                id: Uuid::nil(),
                index: 0,
                key: GeomKey::Prim { hash: 0, lod: 0 },
                geom,
                model,
                inverse: model.inverse(),
                faces: 1,
                min: lo,
                max: hi,
            }],
            omitted: 0,
        }
    }
    fn quad(model: Mat4) -> Snapshot {
        snapshot(
            vec![[-0.5, -0.5, 0.5], [0.5, -0.5, 0.5], [0.5, 0.5, 0.5], [-0.5, 0.5, 0.5]],
            vec![0, 1, 2, 0, 2, 3],
            model,
            false,
        )
    }
    #[test]
    fn shore_admission_follows_linked_root_motion_but_keeps_static_surrounds() {
        let (mut world, mut scene, child, root) = super::super::picking::tests::scene_with_two_objects();
        scene.gpu[root].faces.clear();
        let key = world.objects.get(root).expect("root").key;
        let object = world.objects.get_mut(root).expect("root");
        object.position = Vec3::new(32., 32., 20.);
        object.velocity = Vec3::ZERO;
        object.angular_velocity = Vec3::ZERO;
        let object = world.objects.get_mut(child).expect("child");
        object.parent_id = key.local_id;
        object.parent_region = key.region;
        object.position = Vec3::ZERO;
        object.velocity = Vec3::ZERO;
        object.angular_velocity = Vec3::ZERO;
        let gather = |world: &World, previous: &Snapshot| {
            Snapshot::gather_shore(&scene, world, Vec2::ZERO, 128., [20., 20.], Instant::now(), previous)
        };
        let stationary = gather(&world, &Snapshot::default());
        assert_eq!(stationary.surfaces.len(), 1, "stationary linked surround is still a coast");
        for (linear, angular) in [(Vec3::X, Vec3::ZERO), (Vec3::ZERO, Vec3::Z)] {
            let object = world.objects.get_mut(root).expect("root");
            object.velocity = linear;
            object.angular_velocity = angular;
            assert!(
                gather(&world, &stationary).surfaces.is_empty(),
                "moving root cannot leave a child coastline"
            );
            assert_eq!(
                Snapshot::gather(&scene, &world, Vec2::ZERO, 128., [20., 20.], Instant::now())
                    .surfaces
                    .len(),
                1,
                "moving geometry remains available to the visual bed"
            );
        }
        let object = world.objects.get_mut(root).expect("root");
        object.velocity = Vec3::ZERO;
        object.angular_velocity = Vec3::ZERO;
        assert_eq!(gather(&world, &Snapshot::default()).surfaces.len(), 1);
        world.objects.get_mut(child).expect("child").parent_region = key.region.wrapping_add(1);
        assert!(
            gather(&world, &stationary).surfaces.is_empty(),
            "unknown region-scoped parent is not a stationary root"
        );
    }

    #[test]
    fn shoreward_mesh_waterline_survives_a_camera_lod_drop_and_honors_edits() {
        use super::super::{GeomEntry, GeomState};
        let (mut world, mut scene, front, back) = super::super::picking::tests::scene_with_two_objects();
        scene.gpu[back].faces.clear();
        let object = world.objects.get_mut(front).unwrap();
        object.position = Vec3::new(32., 32., 20.);
        object.rotation = Quat::IDENTITY;
        object.scale = Vec3::ONE;
        let id = Uuid::from_u128(17);
        let over_budget = GeomKey::Mesh { id, lod: 3 };
        let fine = GeomKey::Mesh { id, lod: 2 };
        let coarse = GeomKey::Mesh { id, lod: 0 };
        let changed = GeomKey::Mesh {
            id: Uuid::from_u128(18),
            lod: 0,
        };
        let beach = snapshot(
            vec![[-12., -20., -2.], [12., -20., 2.], [12., 20., 2.], [-12., 20., -2.]],
            vec![0, 1, 2, 0, 2, 3],
            Mat4::IDENTITY,
            false,
        )
        .surfaces
        .remove(0)
        .geom;
        let flat = quad(Mat4::IDENTITY).surfaces.remove(0).geom;
        let large = snapshot(
            vec![[-12., -20., -2.], [12., -20., 2.], [12., 20., 2.]],
            [0, 1, 2].repeat(MAX_SHORE_TRIANGLES + 1),
            Mat4::IDENTITY,
            false,
        )
        .surfaces
        .remove(0)
        .geom;
        for (key, geom) in [(fine, beach), (over_budget, large), (coarse, flat.clone()), (changed, flat)] {
            scene.geoms.insert(
                key,
                GeomEntry {
                    refs: 1,
                    zero_since: 0,
                    state: GeomState::Ready(geom),
                },
            );
        }
        let gather =
            |scene: &Scene, prior: &Snapshot| Snapshot::gather_shore(scene, &world, Vec2::ZERO, 128., [20., 20.], Instant::now(), prior);
        scene.gpu[front].geom = Some(fine);
        let first = gather(&scene, &Snapshot::default());
        assert_eq!(first.shore_crossings(Vec2::ZERO, &[20.]).len(), 2);
        scene.gpu[front].geom = Some(over_budget);
        let close = gather(&scene, &first);
        assert!(first.same_shore(&close), "over-budget high LOD should keep a resident contour");
        scene.gpu[front].geom = Some(coarse);
        let far = gather(&scene, &first);
        assert!(first.same_shore(&far), "camera-only mesh LOD erased a beach");
        scene.gpu[front].hidden = true;
        assert!(gather(&scene, &far).surfaces.is_empty(), "hidden surface retained");
        scene.gpu[front].hidden = false;
        scene.gpu[front].unseen = true;
        assert!(gather(&scene, &far).surfaces.is_empty(), "isolated surface retained");
        scene.gpu[front].unseen = false;
        scene.gpu[front].geom = Some(changed);
        assert!(
            gather(&scene, &far).shore_crossings(Vec2::ZERO, &[20.]).is_empty(),
            "edited asset retained old contour"
        );
    }

    #[test]
    fn shoreward_dense_mesh_beach_without_a_cached_low_lod_supplies_its_real_waterline() {
        use super::super::{GeomEntry, GeomState};
        use aurora_render::shoreward;
        let (mut world, mut scene, front, back) = super::super::picking::tests::scene_with_two_objects();
        scene.gpu[back].faces.clear();
        let object = world.objects.get_mut(front).unwrap();
        object.position = Vec3::new(128., 128., 20.);
        object.rotation = Quat::from_rotation_z(0.2);
        object.scale = Vec3::ONE;
        let key = GeomKey::Mesh {
            id: Uuid::from_u128(273),
            lod: 3,
        };
        // A resident mesh with 51,200 real triangles, on a completely submerged simulator.
        let cells = 160_u16;
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        for y in 0..=cells {
            for x in 0..=cells {
                let uv = Vec2::new(f32::from(x), f32::from(y)) / f32::from(cells);
                vertices.push([(uv.x - 0.5) * 128., (uv.y - 0.5) * 168., (uv.x - 0.501) * 10.]);
                if x < cells && y < cells {
                    let a = y * (cells + 1) + x;
                    let d = a + cells + 1;
                    indices.extend([a, a + 1, d + 1, a, d + 1, d]);
                }
            }
        }
        let geom = snapshot(vertices, indices, Mat4::IDENTITY, false).surfaces.remove(0).geom;
        scene.geoms.insert(
            key,
            GeomEntry {
                refs: 1,
                zero_since: 0,
                state: GeomState::Ready(geom),
            },
        );
        scene.gpu[front].geom = Some(key);
        let origin = Vec2::splat(-128.);
        let input = origin - Vec2::splat(shoreward::CELL * shoreward::MARGIN as f32);
        let snap = Snapshot::gather_shore(
            &scene,
            &world,
            input,
            shoreward::INPUT_EXTENT,
            [20., 20.],
            Instant::now(),
            &Default::default(),
        );
        let n = shoreward::INPUT_SIDE.pow(2);
        let mut cuts = 0;
        let (chart, sources) = shoreward::chart_with_banks(
            origin,
            &vec![[5., 20.]; n],
            &vec![true; n],
            |emit| {
                snap.visit_shore_crossings(input, &[20.], &mut |s| {
                    cuts += 1;
                    emit(s);
                });
            },
            |p, z, owner| snap.bank_relief(input + p, z, owner),
        );
        assert_eq!(cuts, 320);
        assert_eq!(sources.heightfield_edges, 0);
        assert!(sources.mesh_cells > 35 && sources.wet_cells > 0);
        assert!(chart.active);
        let near_bank = chart.cells[64 * shoreward::SIDE + 59][3] as u32;
        assert!(near_bank & 255 > 245, "wet cell 18 m from the mesh bank");
        assert!((64.0 - (near_bank >> 8) as f32 / 128.0 - 17.39).abs() < 0.05);
        let mut receivers = Vec::new();
        let now = Instant::now();
        assert_eq!(sources.mesh_sources, 1, "only the surveyed mesh supplied this bank");
        let accepted = snap.receiver_faces(&chart, &[20.], sources.mesh_sources);
        snap.receiver_records(&scene, &world, now, &accepted, &mut receivers);
        assert_eq!(receivers, vec![scene.gpu[front].faces[0].record]);
        receivers.clear();
        scene.gpu[front].faces[0].pass = Pass::Blend;
        snap.receiver_records(&scene, &world, now, &accepted, &mut receivers);
        assert!(receivers.is_empty(), "edited transparent face cannot retain the film");
        scene.gpu[front].faces[0].pass = Pass::Opaque;
        world.objects.get_mut(front).unwrap().velocity.x = 2.0;
        snap.receiver_records(&scene, &world, now, &accepted, &mut receivers);
        assert!(receivers.is_empty(), "object started moving before a new chart was available");
    }

    #[test]
    fn small_vertical_outcrop_receives_beside_native_shore_without_seeding_waves() {
        use super::super::{GeomEntry, GeomState};
        use aurora_render::shoreward;
        let (mut world, mut scene, front, back) = super::super::picking::tests::scene_with_two_objects();
        scene.gpu[back].faces.clear();
        let key = GeomKey::Mesh {
            id: Uuid::from_u128(42),
            lod: 3,
        };
        // A closed box with exactly vertical waterline facets. Neither flat cap intersects.
        let positions = vec![
            [-0.5, -0.5, -0.5],
            [0.5, -0.5, -0.5],
            [0.5, 0.5, -0.5],
            [-0.5, 0.5, -0.5],
            [-0.5, -0.5, 0.5],
            [0.5, -0.5, 0.5],
            [0.5, 0.5, 0.5],
            [-0.5, 0.5, 0.5],
        ];
        let mut indices = vec![0, 2, 1, 0, 3, 2, 4, 5, 6, 4, 6, 7];
        for i in 0..4 {
            let j = (i + 1) % 4;
            indices.extend([i, j, j + 4, i, j + 4, i + 4]);
        }
        let geom = snapshot(positions, indices, Mat4::IDENTITY, false).surfaces.remove(0).geom;
        scene.geoms.insert(
            key,
            GeomEntry {
                refs: 1,
                zero_since: 0,
                state: GeomState::Ready(geom),
            },
        );
        scene.gpu[front].geom = Some(key);
        let object = world.objects.get_mut(front).unwrap();
        object.rotation = Quat::IDENTITY;
        object.scale = Vec3::ONE;
        object.position = Vec3::new(129., 128., 20.);
        let now = Instant::now();
        let origin = Vec2::splat(-128.);
        let input = origin - Vec2::splat(shoreward::MARGIN as f32 * shoreward::CELL);
        let gather = |scene: &Scene, world: &World| {
            Snapshot::gather_shore(scene, world, input, shoreward::INPUT_EXTENT, [20.; 2], now, &Default::default())
        };
        let native: Vec<_> = (0..shoreward::INPUT_SIDE.pow(2))
            .map(|i| {
                let x = input.x + ((i % shoreward::INPUT_SIDE) as f32 + 0.5) * shoreward::CELL;
                [20. + 0.2 * (128. - x), 20.]
            })
            .collect();
        let known = vec![true; native.len()];
        let settled = gather(&scene, &world);
        let make_chart = |s: &Snapshot| {
            shoreward::chart_with_banks(
                origin,
                &native,
                &known,
                |emit| s.visit_shore_crossings(input, &[20.], emit),
                |p, z, owner| s.bank_relief(input + p, z, owner),
            )
        };
        let (chart, sources) = make_chart(&settled);
        let (baseline, _) = make_chart(&Snapshot::default());
        assert!(chart.active && sources.heightfield_edges > 0);
        assert_eq!((sources.mesh_sources, sources.mesh_cells), (0, 0));
        assert_eq!(chart.cells, baseline.cells, "the passive rock never changes the wave field");
        let masks = settled.receiver_faces(&chart, &[20.], sources.mesh_sources);
        assert_eq!(masks, vec![1]);
        assert_eq!(
            settled.receiver_faces(&chart, &[22.], 0),
            vec![0],
            "adjacent regions have separate water planes"
        );
        // Exercise the viewer path with a metric 4 × 3 m projecting ledge built
        // out of twelve triangles, including the diagonal splits of all four
        // side faces. The reference bank slopes down to the east.
        world.objects.get_mut(front).unwrap().scale = Vec3::new(4., 3., 2.);
        let outcrop = gather(&scene, &world);
        let (mut routed, observations) = make_chart(&outcrop);
        assert_eq!((observations.mesh_sources, observations.mesh_cells), (0, 0));
        let eligible = outcrop.receiver_faces(&routed, &[20.], observations.mesh_sources);
        assert_eq!(eligible, [1]);
        let mut walls = Vec::new();
        outcrop.visit_rock_fronts(&[20.], &eligible, &mut |edge| walls.push(edge));
        assert_eq!(walls.len(), 8, "two upright triangles cut each side");
        routed.set_rock_fronts(&walls);
        assert!(routed.corner.tile_count() > 0);
        assert_eq!(routed.cells, baseline.cells, "the rock changed the incident wave chart");
        let contact = |x, y| routed.corner.sample(routed.origin, Vec2::new(x, y), 20.);
        let exposed = contact(131., 128.);
        let flank = contact(129., 129.5);
        let lee = contact(127., 128.);
        assert!(exposed.x < 0.2 && exposed.y < 0.1, "exposed {exposed:?}");
        assert!(flank.x > 1.6 && flank.y > 0.2 && flank.y < 0.7, "flank {flank:?}");
        assert!(lee.x > 4.5 && lee.y > 0.83, "lee {lee:?}");
        // A refreshed draw mask suppresses all former routes when this sole
        // receiver disappears or changes material. Clearing is a real rebuild.
        routed.survey_rock_fronts(|emit| outcrop.visit_rock_fronts(&[20.], &[0], emit));
        assert_eq!(routed.corner.sample(routed.origin, Vec2::new(129., 129.5), 20.), Vec2::ZERO);
        assert!(routed.corner.atlas_rows().is_empty());
        world.objects.get_mut(front).unwrap().scale = Vec3::ONE;
        let records = |s: &Snapshot, scene: &Scene, world: &World, masks: &[u64]| {
            let mut r = Vec::new();
            s.receiver_records(scene, world, now, masks, &mut r);
            r
        };
        assert_eq!(records(&settled, &scene, &world, &masks), vec![scene.gpu[front].faces[0].record]);
        for (x, z, label) in [(129., 20.475, "afloat"), (145., 20., "offshore"), (129., 21., "dry")] {
            world.objects.get_mut(front).unwrap().position = Vec3::new(x, 128., z);
            let s = gather(&scene, &world);
            assert!(s.receiver_faces(&chart, &[20.], 0).iter().all(|m| *m == 0), "{label}");
            assert!(
                records(&settled, &scene, &world, &masks).is_empty(),
                "edits retire the previous receiver"
            );
        }
        let object = world.objects.get_mut(front).unwrap();
        object.position = Vec3::new(129., 128., 20.);
        object.update_flags |= crate::build::edits::FLAGS_PHANTOM;
        let phantom = gather(&scene, &world);
        assert_eq!(
            phantom.receiver_faces(&chart, &[20.], 0),
            vec![1],
            "visible phantom scenery has an optical surface"
        );
        for pass in [Pass::Blend, Pass::Mask, Pass::Hidden] {
            scene.gpu[front].faces[0].pass = pass;
            assert!(gather(&scene, &world).surfaces.is_empty());
            assert!(records(&settled, &scene, &world, &masks).is_empty());
        }
        let face = &mut scene.gpu[front].faces[0];
        face.pass = Pass::Opaque;
        face.tex_id = aurora_prim::te::TRANSPARENT_TEXTURE;
        assert!(
            gather(&scene, &world).surfaces.is_empty(),
            "an invisible phantom marker has no receiver"
        );
        scene.gpu[front].faces[0].tex_id = Uuid::nil();
        world.objects.get_mut(front).unwrap().velocity.x = 1.;
        assert!(
            gather(&scene, &world).surfaces.is_empty(),
            "a moving prop never inherits the coastal rock film"
        );
        assert!(records(&settled, &scene, &world, &masks).is_empty());
    }

    #[test]
    fn long_vertical_rock_requires_its_own_nearby_footing() {
        use aurora_render::shoreward;
        let origin = Vec2::ZERO;
        let native: Vec<_> = (0..shoreward::SIDE.pow(2))
            .map(|i| {
                let x = ((i % shoreward::SIDE) as f32 + 0.5) * shoreward::CELL;
                [20. + 0.2 * (128. - x), 20.]
            })
            .collect();
        let chart = shoreward::chart(origin, &native, &vec![true; native.len()], &[]);
        assert!(chart.active);
        let wall = |x: f32, foot: f32, platform: bool, heavy: bool| {
            // The 83 m wall's midpoint is 12 m offshore. Only its near end
            // can be grounded in the surveyed bank.
            let mut v = vec![[x, 128., foot], [x + 22., 208., foot], [x + 22., 208., 23.], [x, 128., 23.]];
            let mut indices = vec![0, 1, 2, 0, 2, 3];
            if heavy {
                indices = indices.repeat(MAX_SURFACE_TRIANGLES / 2 + 1);
            }
            if platform {
                // Disconnected platform sharing the SAME draw material, above
                // datum but inside the actual swash band. Waterline-only BVH
                // visits would miss this polygon on a dense combined mesh.
                v.extend([[129., 118., 20.04], [131., 118., 20.04], [129., 120., 20.04]]);
                indices.extend([4, 5, 6]);
            }
            snapshot(v, indices, Mat4::IDENTITY, false)
        };
        let grounded = wall(129., 17., false, false);
        assert!(
            grounded.shore_crossings(origin, &[20.]).is_empty(),
            "vertical faces never produce swell"
        );
        assert_eq!(grounded.receiver_faces(&chart, &[20.], 0), [1]);
        assert_eq!(
            wall(129., 19.94, false, false).receiver_faces(&chart, &[20.], 0),
            [0],
            "floating wall"
        );
        assert_eq!(
            wall(150., 10., false, false).receiver_faces(&chart, &[20.], 0),
            [0],
            "offshore wall"
        );
        assert_eq!(
            wall(129., 17., true, false).receiver_faces(&chart, &[20.], 0),
            [0],
            "mixed bridge material"
        );
        let dense = wall(129., 17., true, true);
        assert_eq!(
            dense.receiver_faces(&chart, &[20.], 0),
            [0],
            "accelerated audit includes dry-side deck"
        );
        assert_eq!(
            wall(129., 17., false, true).receiver_faces(&chart, &[20.], 0),
            [1],
            "accelerated rock audit"
        );
    }

    #[test]
    fn subdivided_cliff_grounds_through_local_opaque_edges() {
        use aurora_render::shoreward;
        let native: Vec<_> = (0..shoreward::SIDE.pow(2))
            .map(|i| {
                let x = ((i % shoreward::SIDE) as f32 + 0.5) * shoreward::CELL;
                [20. + (128. - x) / 16., 20.]
            }).collect();
        let mut chart = shoreward::chart(Vec2::ZERO, &native, &vec![true; native.len()], &[]);
        let make = |gap: bool, isolated_deck: bool| {
            let mut vertices = Vec::new();
            let mut indices = Vec::new();
            let mut tri = |a: Vec3, b: Vec3, c: Vec3| {
                for p in [a,b,c] {
                    indices.push(vertices.len() as u16);
                    vertices.push(p.to_array());
                }
            };
            let at = |y: f32, z: f32| Vec3::new(133. + 0.05*z, y, 20.+z);
            let heights = [-0.85, -0.38, -0.20, -0.08, 0.09, 0.34, 0.90, 1.60];
            for y in 90..102 {
                let y = y as f32;
                for z in heights.windows(2) {
                    if gap && z[0] == -0.20 { continue; }
                    let a=at(y,z[0]); let b=at(y+1.,z[0]);
                    let c=at(y+1.,z[1]); let d=at(y,z[1]);
                    tri(a,b,c); tri(a,c,d);
                }
            }
            if isolated_deck {
                tri(Vec3::new(130.,90.,20.06),Vec3::new(131.,90.,20.06),Vec3::new(130.,91.,20.06));
            }
            snapshot(vertices, indices, Mat4::IDENTITY, false)
        };
        let cliff = make(false, false);
        assert!(cliff.shore_crossings(Vec2::ZERO,&[20.]).is_empty(), "mild overhang must never seed a new ocean");
        let eligible = cliff.receiver_faces(&chart,&[20.],0);
        assert_eq!(eligible, [1], "split cliff against a bank 5 m behind its face");
        assert_eq!(cliff.receiver_faces(&chart,&[25.],0), [0], "foreign water plane");
        assert_eq!(cliff.receiver_faces(&chart,&[20.,20.5],0), [1], "unrelated regional level crossing the same vertical span");
        assert_eq!(make(true,false).receiver_faces(&chart,&[20.],0), [0], "missing submerged course separates the footing");
        assert_eq!(make(false,true).receiver_faces(&chart,&[20.],0), [0], "unrelated platform shares the draw material");
        let before = chart.cells.clone();
        chart.survey_rock_fronts(|emit| cliff.visit_rock_fronts(&[20.],&eligible,emit));
        assert!(chart.corner.tile_count()>0, "an exposed straight wall still carries a measured surface normal");
        assert_eq!(chart.cells,before, "rock contact is passive");
        let response=chart.corner.sample(chart.origin,Vec2::new(133.,96.),20.);
        assert!(response.length()<0.001, "direct exposed face has no added path or shelter: {response:?}");
    }

    #[test]
    fn mesh_rim_must_rise_above_water_to_steer_swell() {
        use aurora_render::shoreward;
        let heights = vec![[5., 20.]; shoreward::INPUT_SIDE.pow(2)];
        let seen = vec![true; heights.len()];
        for (rise, steers) in [(0.005, false), (0.06, false), (0.08, false), (0.6, true)] {
            let mut pos = Vec::new();
            let mut indices = vec![0, 1, 2, 0, 2, 3];
            for (x, y) in [(-20., -8.), (20., -8.), (20., 8.), (-20., 8.)] {
                pos.push([x, y, rise]);
            }
            for (x, y) in [(-24., -12.), (24., -12.), (24., 12.), (-24., 12.)] {
                pos.push([x, y, -0.01]);
            }
            for i in 0..4 {
                let j = (i + 1) % 4;
                indices.extend([i + 4, j + 4, j, i + 4, j, i]);
            }
            let coast = snapshot(pos, indices, Mat4::from_translation(Vec3::new(0., 0., 20.)), false);
            let origin = Vec2::splat(-256.);
            let input = origin - Vec2::splat(shoreward::MARGIN as f32 * shoreward::CELL);
            let segments = coast.shore_crossings(input, &[20.]);
            assert_eq!(segments.len(), 8);
            let (chart, sources) = shoreward::chart_with_banks(
                origin,
                &heights,
                &seen,
                |emit| segments.into_iter().for_each(emit),
                |p, z, owner| coast.bank_relief(input + p, z, owner),
            );
            assert_eq!(sources.mesh_cells > 0, steers);
            assert_eq!(chart.active, steers);
        }
    }

    #[test]
    fn shoreward_mesh_waterline_crosses_a_submerged_region_but_a_dock_above_water_does_not() {
        // No dry simulator vertex anywhere. The sloping sand spans z=18..22;
        // submerged-floor probes in v7 only produced wet samples.
        let island = snapshot(
            vec![[-12., -40., 18.], [12., -40., 22.], [12., 40., 22.], [-12., 40., 18.]],
            vec![0, 1, 2, 0, 2, 3],
            Mat4::IDENTITY,
            false,
        );
        let origin = Vec2::splat(-256.0);
        let segments = island.shore_crossings(origin, &[20.]);
        assert_eq!(segments.len(), 2);
        assert!(
            segments
                .iter()
                .all(|s| (s.a.x - 256.).abs() < 0.001 && (s.b.x - 256.).abs() < 0.001)
        );
        assert!(island.sample(Vec2::new(8., 0.), 20.).is_none(), "old downward ray misses dry mesh");
        let heights = vec![[5., 20.]; aurora_render::shoreward::SIDE.pow(2)];
        let chart = aurora_render::shoreward::chart(origin, &heights, &vec![true; heights.len()], &segments);
        // The rising triangle is dry to the east. The underlying simulator
        // terrain is submerged on both sides; the real segment sets the sign.
        for (x, signed) in [(63, 2.0_f32), (64, -2.0)] {
            let value = chart.cells[64 * 128 + x][3] as u32;
            let distance = 64.0 - (value >> 8) as f32 / 128.0;
            assert!((distance - signed).abs() < 0.01 && value & 255 >= 245);
        }
        let c = chart.cells[64 * 128 + 60][3] as u32;
        assert!(
            chart.active && c & 255 > 200 && c >> 8 > 30 * 128,
            "a real crest source 14m off the mesh shore"
        );
        assert!(
            quad(Mat4::from_translation(Vec3::new(0., 0., 22.)))
                .shore_crossings(origin, &[20.])
                .is_empty(),
            "raised dock"
        );
    }

    #[test]
    fn authored_bed_far_centered_megaprim_actual_top_and_levels() {
        let floor = quad(Mat4::from_scale_rotation_translation(
            Vec3::new(1024.0, 1024.0, 1.0),
            Quat::IDENTITY,
            Vec3::new(480.0, 0.0, 5.0),
        ));
        assert_eq!(floor.sample(Vec2::ZERO, 20.0), Some(5.5));
        assert_eq!(floor.sample(Vec2::new(-40.0, 0.0), 20.0), None);
        assert_eq!(floor.sample(Vec2::ZERO, 5.0), None);
        assert_eq!(floor.sample(Vec2::ZERO, 200.0), None, "bounded depth");
        assert_eq!(combine(Some(7.0), Some(5.5), 19.0), 7.0);
        assert_eq!(combine(None, Some(5.5), 19.0), 5.5, "generated only fallback");
        assert_eq!(combine(None, None, -80.0), -80.0);
    }
    #[test]
    fn authored_bed_tilt_nonuniform_and_link_style_transform() {
        let parent = Mat4::from_rotation_translation(Quat::from_rotation_z(0.4), Vec3::new(30.0, -20.0, 3.0));
        let model = parent
            * Mat4::from_scale_rotation_translation(Vec3::new(20.0, 10.0, 2.0), Quat::from_rotation_y(0.3), Vec3::new(2.0, 3.0, 1.0));
        let floor = quad(model);
        let expected = model.transform_point3(Vec3::new(0.1, -0.1, 0.5));
        assert!((floor.sample(expected.truncate(), 20.0).expect("tilted hit") - expected.z).abs() < 1e-4);
        assert!(transformed_bounds(Mat4::from_scale(Vec3::new(1.0, 0.0, 1.0)), Vec3::ZERO, Vec3::ONE).is_none());
    }
    #[test]
    fn authored_bed_holes_stacked_and_downward_rejection() {
        // Upper downward-facing panel cannot hide the lower upward floor.
        let floor = snapshot(
            vec![
                [-4.0, -4.0, 3.0],
                [4.0, -4.0, 3.0],
                [0.0, 4.0, 3.0],
                [-4.0, -4.0, 7.0],
                [4.0, -4.0, 7.0],
                [0.0, 4.0, 7.0],
            ],
            vec![0, 1, 2, 3, 5, 4],
            Mat4::IDENTITY,
            false,
        );
        assert_eq!(floor.sample(Vec2::ZERO, 20.0), Some(3.0));
        let hole = snapshot(
            vec![
                [-4.0, -4.0, 3.0],
                [-2.0, -4.0, 3.0],
                [-3.0, 4.0, 3.0],
                [2.0, -4.0, 3.0],
                [4.0, -4.0, 3.0],
                [3.0, 4.0, 3.0],
            ],
            vec![0, 1, 2, 3, 4, 5],
            Mat4::IDENTITY,
            false,
        );
        assert_eq!(hole.sample(Vec2::ZERO, 20.0), None, "bounds do not fill hole");
        assert_eq!(hole.sample(Vec2::new(3.0, 0.0), 20.0), Some(3.0));
    }
    #[test]
    fn authored_bed_unavailable_hierarchy_unknown_then_shared_ready() {
        let p = vec![[-4.0, -4.0, 3.0], [4.0, -4.0, 3.0], [0.0, 4.0, 3.0]];
        let indices: Vec<u16> = (0..512).flat_map(|_| [0, 1, 2]).collect();
        let floor = snapshot(p, indices, Mat4::IDENTITY, false);
        assert_eq!(floor.sample(Vec2::ZERO, 20.0), None);
        let pick = floor.surfaces[0].geom.pick_faces[0].as_ref().expect("face");
        pick.accel.build(&pick.positions, &pick.indices);
        assert_eq!(floor.sample(Vec2::ZERO, 20.0), Some(3.0));
    }
    #[test]
    fn authored_bed_gather_phantom_visibility_and_motion_invalidation() {
        let (mut world, mut scene, front, back) = super::super::picking::tests::scene_with_two_objects();
        scene.gpu[back].faces.clear();
        let object = world.objects.get_mut(front).expect("floor");
        object.position = Vec3::new(480.0, 0.0, 5.0);
        object.rotation = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        object.scale = Vec3::new(1.0, 1024.0, 1024.0);
        object.update_flags |= crate::build::edits::FLAGS_PHANTOM;
        let now = Instant::now();
        let gather = |scene: &Scene, world: &World| Snapshot::gather(scene, world, Vec2::splat(-80.0), 160.0, [20.0, 20.0], now);
        let floor = gather(&scene, &world);
        assert_eq!(floor.surfaces.len(), 1, "phantom giant admitted by transformed bounds");
        assert!((floor.sample(Vec2::ZERO, 20.0).expect("real top") - 5.5).abs() < 0.001);
        assert!(floor.current(&scene, &world, now));
        world.objects.get_mut(front).expect("floor").position.z += 1.0;
        assert!(!floor.current(&scene, &world, now), "display motion invalidates snapshot");
        for pass in [Pass::Blend, Pass::Mask, Pass::MaskTwoSided, Pass::Hidden] {
            scene.gpu[front].faces[0].pass = pass;
            assert!(gather(&scene, &world).surfaces.is_empty());
        }
        scene.gpu[front].faces[0].pass = Pass::Opaque;
        scene.gpu[front].faces[0].tex_id = aurora_prim::te::WATER_EXCLUSION_TEXTURE;
        assert!(gather(&scene, &world).surfaces.is_empty());
        scene.gpu[front].faces[0].tex_id = aurora_prim::te::TRANSPARENT_TEXTURE;
        assert!(gather(&scene, &world).surfaces.is_empty());
        scene.gpu[front].faces[0].tex_id = Uuid::nil();
        scene.gpu[front].rigged = true;
        assert!(gather(&scene, &world).surfaces.is_empty());
        scene.gpu[front].rigged = false;
        scene.gpu[front].owner_avatar = Some(back);
        assert!(gather(&scene, &world).surfaces.is_empty());
    }

    #[test]
    fn authored_bed_selected_maximum_fixture_cost() {
        // Maximum admitted total triangles: 64 surfaces x 512 duplicate tris.
        // All XY bounds overlap every ray, forcing every candidate's BVH visit.
        let start = Instant::now();
        let p = vec![[-1000.0, -1000.0, 3.0], [1000.0, -1000.0, 3.0], [0.0, 1000.0, 3.0]];
        let mut floor = snapshot(p, (0..512).flat_map(|_| [0, 1, 2]).collect(), Mat4::IDENTITY, true);
        floor.surfaces = vec![floor.surfaces[0].clone(); MAX_SURFACES];
        let build = start.elapsed();
        let start = Instant::now();
        for i in 0..4096 {
            assert_eq!(floor.sample(Vec2::new((i % 64) as f32, (i / 64) as f32), 20.0), Some(3.0));
        }
        eprintln!(
            "authored bed worst selected 64 surface/32768 triangle/4096 ray fixture: prepare {build:?}, queries {:?}",
            start.elapsed()
        );
    }
}

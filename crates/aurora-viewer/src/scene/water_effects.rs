//! Visual contacts derived from displayed transforms and animated joints.
//! No messages, forces, scripts or physics changes are sent to the grid.

#[path = "water_pilings.rs"]
mod pilings;
#[path = "water_bed_grid.rs"]
mod bed_grid;
#[path = "water_rigid_entry.rs"]
mod rigid_entry;
#[path = "water_hulls.rs"]
mod water_hulls;
pub(super) use water_hulls::SectionHit;

use super::{Scene, anchors, anim, water_bed, water_contacts};
use crate::frame_par::Grain;
use crate::world::World;
use aurora_render::{WaterEffects, WaterEvent, WaterGround};
use glam::{Mat4, Vec2, Vec3};
use rayon::prelude::*;
use std::collections::{BTreeMap, HashMap};
use std::time::Instant;
use uuid::Uuid;

/// How the two periodic loops are shared with the pool's workers
/// (frame_par.rs); the costs are those of the dev profile. As plain rayon
/// loops, called from the main thread, they waited for a worker of the pool:
/// the ground heights 10 to 16 ms on a busy region, for 0.1 ms of work.
/// A row of the ground grid: 2 µs.
const GROUND_GRAIN: Grain = Grain { chunk: 4, per_helper: 8 };
/// An object of the candidate scan: 24 ns.
const SCAN_GRAIN: Grain = Grain { chunk: 512, per_helper: 8 };

#[derive(Default)]
pub struct Effects {
    pub geometry: Option<u8>,
    region: Option<u64>,
    candidates: Vec<usize>,
    hull_candidates: Vec<(usize, usize)>,
    hulls: water_hulls::Hulls,
    rigid_entries: rigid_entry::Entries,
    rigid_surface: rigid_entry::SurfaceCache,
    scan_at: Option<Instant>,
    ground_at: Option<Instant>,
    ground: WaterGround,
    coast_generation: u64,
    bed_pending: Option<crossbeam_channel::Receiver<bed_grid::Grid>>,
    bed_refresh: bool,
    beds: [Option<bed_grid::Grid>; 2],
    ground_baseline: WaterGround,
    ground_received: Vec<Option<f32>>,
    shore: super::shore_waves::Cache,
    pilings: pilings::Pilings,
    history: HashMap<(Uuid, u8), Contact>,
    events: Vec<WaterEvent>,
    impacts: Vec<crate::movement::water_jump::Impact>,
    bodies: water_contacts::Bodies,
    visible: HashMap<Uuid, u32>,
}

#[derive(Clone, Copy)]
struct Contact {
    position: Vec3,
    time: f32,
    ripple_at: f32,
    splash_at: f32,
}

impl Contact {
    fn new(position: Vec3, time: f32) -> Self {
        Self {
            position,
            time,
            ripple_at: time,
            splash_at: time - 0.5,
        }
    }
}

// Snap in global metres: 5 m and 6 m cells do not divide a 256 m simulator.
// Keep the large simulator origin in f64 and convert only the local result.
fn shore_anchor(eye: Vec2, region: (u32, u32), extent: f32) -> Vec2 {
    let origin = glam::DVec2::new(f64::from(region.0), f64::from(region.1));
    let snap = f64::from(extent) / 32.0;
    (((origin + eye.as_dvec2()) / snap).floor() * snap - origin).as_vec2()
}

fn water_at(world: &World, p: Vec3) -> Option<f32> {
    world.regions.values().find_map(|r| {
        let off = world.region_offset(r.handle)?;
        let size = Vec2::new(r.heightmap.size_x as f32, r.heightmap.size_y as f32);
        let xy = p.truncate() - off.truncate();
        (xy.cmpge(Vec2::ZERO).all() && xy.cmplt(size).all())
            .then(|| r.info.as_ref().map(|i| i.water_height))
            .flatten()
    })
}

/// The ground grid's 64 x 64 samples at their cells' centres, row by row.
fn ground_grid<T: Send>(origin: Vec2, extent: f32, sample: impl Fn(Vec2) -> T + Sync) -> Vec<T> {
    let rows: [usize; 64] = std::array::from_fn(|row| row);
    crate::frame_par::fold(&rows, GROUND_GRAIN, Vec::new, |mut heights, &row| {
        heights.extend((0..64).map(|column| sample(origin + (Vec2::new(column as f32, row as f32) + Vec2::splat(0.5)) * extent / 64.0)));
        heights
    })
    .into_iter()
    .flatten()
    .collect()
}

// Geometry and terrain can arrive while the visual wave clock is paused.
// Cache discovery follows monotonic wall time, not that animation clock.
fn cache_refresh_due(last: Option<Instant>, now: Instant, seconds: f32) -> bool {
    last.is_none_or(|at| now.saturating_duration_since(at).as_secs_f32() >= seconds)
}

// Cosmetic contacts remain available for phantom/nearby objects; only the solver's
// independent occupancy pass interprets the otherwise unused motion.z marker.
fn collect_object_contacts(settings: WaterEffects) -> bool {
    settings.interactions || settings.contact_foam
}
fn obstacle_solidity(flags: u32, center_z: f32, z_extent: f32, water: f32) -> f32 {
    // The cosmetic +/-0.2 m approach band is not a physical intersection.
    // Use the projected OBB's vertical interval, including tilted pieces.
    if flags & crate::build::edits::FLAGS_PHANTOM != 0 || !(center_z - z_extent <= water && center_z + z_extent >= water) {
        -1.0
    } else {
        0.0
    }
}

// The grid supplies physical/script flags and link transforms, but no reliable
// vessel class. Require a moving, adequately sized, solid waterline as well.
fn eligible_hull(root: &crate::world::objects::Object, part: &crate::world::objects::Object) -> bool {
    use crate::hover_tips::flag;
    let flags = root.update_flags | part.update_flags;
    root.parent_id == 0
        && !root.is_avatar()
        && !part.is_avatar()
        && !root.is_client_preview()
        && !part.is_flexible()
        && part.extra.reflection_probe.is_none()
        && flags & flag::PHANTOM == 0
        && flags & (flag::USE_PHYSICS | flag::SCRIPTED) != 0
}

/// A dry section needs a complete search of this resident linkset, even when the
/// nearest-part discovery used for ordinary wakes did not include all of it. Build
/// the list once per sampled vessel, and give up if hierarchy size is excessive.
fn hull_mesh_parts(scene: &Scene, world: &World, id: Uuid) -> Option<Vec<usize>> {
    const MAX_PARTS: usize = 192;
    let root_idx = world.objects.index_of_uuid(&id)?;
    let root = world.objects.get(root_idx)?;
    if root.parent_id != 0 || world.derender.contains(&id) || world.particles_blocked(&root.owner_id) {
        return None;
    }
    let mut pending = vec![root_idx];
    let mut parts = Vec::new();
    let mut visited = 0;
    while let Some(idx) = pending.pop() {
        visited += 1;
        let obj = world.objects.get(idx)?;
        // Seated avatars and all their worn attachments are outside the hull.
        if obj.is_avatar() {
            continue;
        }
        let children = world.objects.children_of(&obj.key);
        if visited + pending.len() + children.len() > MAX_PARTS {
            return None;
        }
        pending.extend_from_slice(children);
        if eligible_hull(root, obj)
            && !scene.too_complex.contains(&idx)
            && !world.derender.contains(&obj.full_id)
            && world.parcel_object_visible(idx)
            && crate::snapshot::isolate::object_visible(world, idx)
        {
            parts.push(idx);
        }
    }
    Some(parts)
}

impl Effects {
    fn frame_events(&mut self, time: f32, quality: u8, eye: Vec2) -> Vec<WaterEvent> {
        self.events.retain(|event| {
            let lifetime = match event.params[1] {
                water_hulls::KIND => water_hulls::LIFETIME,
                pilings::KIND => pilings::LIFETIME,
                3.0 => 0.3,       // The GPU field has already integrated the impulse.
                4.0 | 8.0 => 2.0, // Swept surface segments spread and settle in world space.
                5.0 | 6.0 => 1.6, // Sheet flight and its expanding foam rim.
                0.0 | 7.0 => 0.8,
                _ => 3.0,
            };
            (0.0..lifetime).contains(&(time - event.position[3]))
        });
        let max = [64, 96, 160, 192][quality.min(3) as usize];
        // Keep both stored history and each draw snapshot within the existing
        // budget. A transient head competes under the same rules as its next
        // committed interval, without aging other history out permanently.
        Self::limit_events(&mut self.events, max, eye);
        let mut frame = self.hulls.snapshot(&self.events);
        let mut breaking = self.hulls.contacts();
        // Reserve most of the common event budget for the established wake
        // and avatar passes, including when many boats cross the same water.
        let room = (max / 3).max(max.saturating_sub(frame.len()));
        if breaking.len() > room { breaking.drain(..breaking.len() - room); }
        Self::limit_events(&mut frame, max - breaking.len(), eye);
        frame.extend(breaking);
        frame
    }

    fn limit_events(events: &mut Vec<WaterEvent>, max: usize, eye: Vec2) {
        if events.len() > max {
            // Keep an entry's complete silhouette through its short lifetime,
            // even when many ordinary contacts fill the Low-quality history.
            events.sort_unstable_by(|a, b| {
                let priority = |e: &WaterEvent| {
                    if matches!(e.params[1], 5.0 | 6.0) {
                        2
                    } else if e.params[1] == water_hulls::KIND
                        || (Vec2::new(e.position[0], e.position[1]) - eye).abs().max_element() <= 18.0
                    {
                        1
                    } else {
                        0
                    }
                };
                priority(a).cmp(&priority(b)).then_with(|| a.position[3].total_cmp(&b.position[3]))
            });
            events.drain(..events.len() - max);
        }
    }

    fn emit_impact(&mut self, impact: crate::movement::water_jump::Impact, time: f32, settings: WaterEffects, eye: Vec2) {
        use crate::movement::water_jump::Kind;
        if !impact.position.is_finite() || !impact.speed.is_finite() {
            return;
        }
        let datum = impact.position.z;
        let xy = impact.position.truncate();
        let mut origin = impact.position;
        if settings.experimental_ocean
            && let Some([bed, level]) = self.ground.sample(xy)
        {
            if (datum - level).abs() > 0.05 { return; }
            origin.z = self.ground.visual_surface_level_from_eye(xy, eye, time, settings, level, bed);
            if origin.z <= bed { return; }
        }
        let big = impact.kind == Kind::Cannonball;
        let strength = (impact.speed * if big { 0.28 } else { 0.18 }).clamp(if big { 1.4 } else { 0.7 }, if big { 3.5 } else { 2.2 });
        if settings.interactions {
            self.events.push(WaterEvent {
                position: origin.extend(time).to_array(),
                motion: [0.0, 0.0, -impact.speed, strength],
                params: [if big { 0.85 } else { 0.38 }, 6.0, datum, 0.0],
            });
        }
        if settings.bubbles {
            self.events.push(WaterEvent {
                position: (origin - Vec3::Z * 0.22).extend(time).to_array(),
                motion: [0.0, 0.0, 0.0, 0.18],
                params: [0.06, 1.0, datum, 0.0],
            });
        }
        if settings.splashes {
            let packets = if big { 10 } else { 6 };
            let arc = std::f32::consts::TAU / packets as f32;
            for i in 0..packets {
                let angle = i as f32 * arc;
                let direction = Vec3::new(angle.cos(), angle.sin(), 0.0);
                self.events.push(WaterEvent {
                    position: origin.extend(time).to_array(),
                    motion: direction.extend(strength).to_array(),
                    params: [if big { 0.46 } else { 0.22 }, 5.0, datum, arc],
                });
            }
        }
    }

    fn emit(&mut self, id: (Uuid, u8), pos: Vec3, radius: f32, water: f32, time: f32, settings: WaterEffects) {
        if !pos.is_finite() || !water.is_finite() || !time.is_finite() || !radius.is_finite() {
            return;
        }
        let previous = self.history.get(&id).copied();
        self.history.insert(
            id,
            Contact {
                position: pos,
                time,
                ..previous.unwrap_or_else(|| Contact::new(pos, time))
            },
        );
        let Some(previous) = previous else {
            return;
        };
        let dt = time - previous.time;
        let delta = pos - previous.position;
        if !(0.001..0.5).contains(&dt) || delta.length() > 8.0 {
            self.history.insert(id, Contact::new(pos, time));
            return;
        }
        let mut velocity = delta / dt;
        if velocity.length() > 40.0 {
            velocity = velocity.normalize() * 40.0;
        }
        let speed = velocity.length();
        let surface = Vec3::new(pos.x, pos.y, water);
        let state = self.history.get_mut(&id).expect("contact inserted above");
        if settings.interactions && speed > 0.2 && time - state.ripple_at >= 0.18 {
            self.events.push(WaterEvent {
                position: surface.extend(time).to_array(),
                motion: velocity.extend((speed * 0.085).clamp(0.02, 0.85)).to_array(),
                params: [radius.clamp(0.15, 3.0), 3.0, water, 0.0],
            });
            state.ripple_at = time;
        }
        if settings.splashes && (pos.z - water).abs() <= radius.max(0.5) && velocity.z < -0.6 && time - state.splash_at >= 0.38 {
            self.events.push(WaterEvent {
                position: surface.extend(time).to_array(),
                motion: velocity.extend((velocity.z.abs() * 0.17).clamp(0.12, 1.2)).to_array(),
                params: [radius.clamp(0.15, 3.0), 0.0, water, 0.0],
            });
            state.splash_at = time;
        }
    }

    fn collect_hulls(&mut self, scene: &Scene, world: &World, now: Instant, time: f32) {
        let mut hulls = BTreeMap::new();
        for &(idx, expected_root) in &self.hull_candidates {
            let Some(part) = world.objects.get(idx) else { continue };
            let root_idx = crate::build::root_of(world, idx);
            let Some(root) = world.objects.get(root_idx) else { continue };
            // Object slots can be reused and linksets edited between scans.
            if root_idx != expected_root
                || !eligible_hull(root, part)
                || scene
                    .gpu
                    .get(idx)
                    .is_none_or(|g| g.hud || g.owner_avatar.is_some() || g.faces.is_empty())
                || scene.too_complex.contains(&idx)
                || world.derender.contains(&part.full_id)
                || world.derender.contains(&root.full_id)
                || world.particles_blocked(&root.owner_id)
                || !world.parcel_object_visible(idx)
                || !crate::snapshot::isolate::object_visible(world, idx)
            {
                continue;
            }
            let Some((p, r, _)) = Scene::object_transform(world, idx, now, 0) else {
                continue;
            };
            let Some(water) = water_at(world, p) else { continue };
            if world.ground_height(p).is_some_and(|h| h >= water - 0.08) {
                continue;
            }
            let hull = match hulls.entry(root.full_id) {
                std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::btree_map::Entry::Vacant(e) => {
                    let Some((pos, rot, _)) = Scene::object_transform(world, root_idx, now, 0) else {
                        continue;
                    };
                    e.insert(water_hulls::Hull::new(pos, rot, water))
                }
            };
            hull.add_part(p, r, part.scale.abs() * 0.5, water);
        }
        for (id, hull) in hulls {
            self.hulls.sample(id, hull, time, &mut self.events);
        }
        self.hulls.finish(time, &mut self.events);
    }

    fn update(
        &mut self,
        scene: &Scene,
        world: &World,
        eye: Vec3,
        shore_focus: Vec2,
        time: f32,
        settings: WaterEffects,
    ) -> (Vec<WaterEvent>, Vec<WaterEvent>, WaterGround) {
        if self.region != world.main_region || settings.flags() == 0 {
            let (events, hulls) = match (self.region, world.main_region) {
                (Some(old), Some(new)) if settings.enabled && settings.experimental_ocean && settings.interactions => {
                    let mut events = self.hulls.snapshot(&self.events);
                    let old = aurora_net::handle_to_origin(old);
                    let new = aurora_net::handle_to_origin(new);
                    water_hulls::rebase(&mut events, old, new, eye.truncate(), settings.range(), time);
                    (events, self.hulls.rebase_landings(old, new, eye.truncate(), settings.range(), time))
                }
                _ => Default::default(),
            };
            *self = Self {
                region: world.main_region,
                hulls,
                events,
                ..Default::default()
            };
        }
        if settings.flags() == 0 {
            return Default::default();
        }
        self.geometry = (settings.waves || settings.interactions).then_some(settings.quality);
        let now = Instant::now();
        let range = settings.range();
        let extent = range * 2.0;
        // Every FFT quality uses a global grid aligned to both the 64-square
        // bed and the simulation cells. Overlapping camera windows then have
        // bit-identical authored ray positions and can reuse their answers.
        let shore_enabled = settings.flags() & 16384 != 0;
        let snap = extent / settings.resolution().max(128) as f32 * 16.0;
        let anchor = if settings.experimental_ocean {
            shore_anchor(eye.truncate(), world.main_origin().unwrap_or_default(), extent)
        } else {
            (eye.truncate() / snap).floor() * snap
        };
        let origin = anchor - Vec2::splat(range);
        let mut changed = false;
        if self.coast_generation != scene.coast.generation
            || self.ground_baseline.extent != extent
            || self.ground_baseline.origin != origin.to_array()
            || cache_refresh_due(self.ground_at, now, 0.5)
        {
            let same_coast = self.coast_generation == scene.coast.generation;
            self.coast_generation = scene.coast.generation;
            self.ground_at = Some(now);

            let samples = ground_grid(origin, extent, |xy| {
                let p = xy.extend(0.0);
                let plane = water_at(world, p);
                let w = plane.unwrap_or(world.main_water_height());
                if scene.extend_ocean_terrain {
                    if let Some(h) = crate::world::coastal::received_ground(world, p) {
                        return (Some(h), [h, w]);
                    }
                    if let Some(bed) = scene.rendered_coastal_bed(world, p) {
                        debug_assert_eq!(bed.generation, scene.coast.generation);
                        debug_assert!(bed.water.is_finite());
                        log::trace!("coast bathymetry {:?}, generation {}", bed.provenance, bed.generation);
                        // Exterior sources exist only for the published scene mesh.
                        return (None, [bed.height, w]);
                    }
                    return (None, [w - 100.0, w]);
                }
                let h = world.ground_height(p);
                (h, [h.unwrap_or(w - 100.0), w])
            });
            let baseline = WaterGround {
                shoreward_controls: Default::default(),
                ocean_compare: Default::default(),
                ocean_far_requested: false,
                ocean_gain_layout: false,
                ocean_far_support: None,
                ocean_support: None,
                region: world.main_region.unwrap_or(0),
                origin: origin.to_array(),
                extent,
                heights: samples.iter().map(|(_, h)| *h).collect::<Vec<_>>().into(),
            };
            let received: Vec<_> = samples.iter().map(|(h, _)| *h).collect();
            changed = !same_coast
                || baseline.region != self.ground_baseline.region
                || baseline.origin != self.ground_baseline.origin
                || baseline.extent != self.ground_baseline.extent
                || baseline.heights != self.ground_baseline.heights
                || received != self.ground_received;
            if changed {
                self.ground_received = received;
                self.ground_baseline = baseline;
            }
            self.bed_refresh = true;
        }

        let base = &self.ground_baseline;
        match self.bed_pending.as_ref().map(|rx| rx.try_recv()) {
            Some(Ok(grid)) => {
                self.bed_pending = None;
                if grid.overlaps(base) {
                    // A late overlapping result still supplies valid world
                    // samples. Keep the previous window through a reversal.
                    if self.beds[0].as_ref().is_some_and(|old| old.origin != grid.origin) {
                        self.beds.swap(0, 1);
                    }
                    self.beds[0] = Some(grid);
                    changed = true;
                }
            }
            Some(Err(crossbeam_channel::TryRecvError::Disconnected)) => {
                self.bed_pending = None;
                self.bed_refresh = true;
            }
            _ => {}
        }
        let count = bed_grid::window_count(base, &self.beds);
        for grid in self.beds[..count]
            .iter_mut()
            .flatten()
            .filter(|grid| grid.valid != 0 && grid.overlaps(base))
        {
            let current = grid.snapshot.current_surfaces(scene, world, now, grid.valid);
            // Only cells previously hit by the changed surface lose their
            // authored depth. Other beaches do not blink during a prop update.
            if grid.retain_valid(current) {
                changed = true;
            }
        }
        if changed {
            let mut ground = bed_grid::compose(base, &self.ground_received, &self.beds);
            if self.ground.heights.as_ref() == ground.heights.as_ref() {
                ground.heights = self.ground.heights.clone();
            }
            self.ground = ground;
        }
        if self.bed_refresh && self.bed_pending.is_none() {
            self.bed_refresh = false;
            let levels = base.heights.clone();
            let water = levels
                .iter()
                .fold([f32::INFINITY, f32::NEG_INFINITY], |[lo, hi], h| [lo.min(h[1]), hi.max(h[1])]);
            let previous = self.beds[0].as_ref().map(|b| b.snapshot.as_ref());
            let snapshot = std::sync::Arc::new(water_bed::Snapshot::gather_bed(scene, world, origin, extent, water, now, previous));
            let region = base.region;
            let (tx, rx) = crossbeam_channel::bounded(1);
            self.bed_pending = Some(rx);
            scene.jobs.run(move || {
                let hits: Vec<_> = levels
                    .par_iter()
                    .enumerate()
                    .map(|(i, h)| {
                        let xy = origin + (Vec2::new((i % 64) as f32, (i / 64) as f32) + Vec2::splat(0.5)) * extent / 64.0;
                        snapshot.sample_hit(xy, h[1])
                    })
                    .collect();
                let valid = hits.iter().flatten().fold(0u64, |mask, (i, _)| mask | (1 << i));
                let _ = tx.send(bed_grid::Grid {
                    region,
                    origin: origin.to_array(),
                    extent,
                    water: levels,
                    hits,
                    valid,
                    snapshot,
                });
            });
        }
        self.ground.shoreward_controls = if shore_enabled && settings.macro_amplitude > 0.0 {
            self.shore.update(scene, world, shore_focus, now).map(|chart| chart.frame(now))
        } else {
            self.shore = Default::default();
            None
        };
        self.shore.cliff_impacts(scene, world, now, eye.truncate(), time, settings, &self.ground, &mut self.events);
        let ordinary_contacts = settings.flags() & (4 | 16 | 64 | 128) != 0;
        let boat_wakes = settings.experimental_ocean && settings.interactions;
        if !boat_wakes {
            self.hulls = Default::default();
            self.events.retain(|e| e.params[1] != water_hulls::KIND);
        }
        if !ordinary_contacts {
            self.events.retain(|e| e.params[1] == water_hulls::KIND);
        }
        if !ordinary_contacts && !boat_wakes {
            self.events.clear();
            self.impacts.clear();
            self.history.clear();
            return (Vec::new(), Vec::new(), self.ground.clone());
        }
        if cache_refresh_due(self.scan_at, now, 0.35) {
            self.scan_at = Some(now);
            let mut near: Vec<(f32, usize)> = crate::frame_par::filter_map_indexed(&scene.gpu, SCAN_GRAIN, |i, g| {
                let object = world.objects.get(i)?;
                if g.hud || g.owner_avatar.is_some() || object.extra.reflection_probe.is_some() {
                    return None;
                }
                let distance = g.center.truncate().distance_squared(eye.truncate());
                if distance >= range * range || (!g.is_avatar && g.faces.is_empty()) {
                    return None;
                }
                let height = object.scale.z.abs().max(if g.is_avatar { 2.0 } else { 0.0 });
                let w = water_at(world, g.center)?;
                let nearby_avatar = g.is_avatar && g.center.distance_squared(eye) < range * range;
                (nearby_avatar || (!g.is_avatar && (g.center.z - w).abs() < height * 0.5 + 8.0)).then_some((distance, i))
            });
            near.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
            self.hull_candidates.clear();
            if boat_wakes {
                // Separate the boat budget from the nearest 96 ordinary shoreline contacts.
                self.hull_candidates.extend(
                    near.iter()
                        .filter_map(|&(_, idx)| {
                            let part = world.objects.get(idx)?;
                            let root_idx = crate::build::root_of(world, idx);
                            let root = world.objects.get(root_idx)?;
                            eligible_hull(root, part).then_some((idx, root_idx))
                        })
                        .take(192),
                );
            }
            self.candidates = near.into_iter().take(96).map(|(_, i)| i).collect();
            self.visible = water_contacts::visibility(scene, world, &self.candidates);
        }
        if boat_wakes {
            self.collect_hulls(scene, world, now, time);
            if settings.vessel_foam {
                let ground = &self.ground;
                let mut drawables = HashMap::new();
                self.hulls.update_breakers_with_mesh(
                    time,
                    eye.truncate(),
                    settings.range(),
                    |xy, level| {
                        let [bed, local_level] = ground.sample(xy).unwrap_or([level - 20.0, level]);
                        if (level - local_level).abs() > 0.05 || bed >= level - 0.08 {
                            return f32::NAN;
                        }
                        ground.visual_surface_level_from_eye(xy, eye.truncate(), time, settings, level, bed)
                    },
                    |id, station, outward, level, beam| {
                        let parts = drawables.entry(id).or_insert_with(|| hull_mesh_parts(scene, world, id));
                        let Some(parts) = parts else { return SectionHit::Unavailable };
                        scene.hull_section_width(world, parts.iter().copied(), now, station.extend(level), outward, beam)
                            .unwrap_or(SectionHit::Unavailable)
                    },
                );
            } else {
                self.hulls.clear_breakers();
            }
        }
        if !ordinary_contacts {
            self.impacts.clear();
            self.history.clear();
            self.bodies.retain(time);
            let frame = self.frame_events(time, settings.quality, eye.truncate());
            return (frame, Vec::new(), self.ground.clone());
        }
        let mut contacts = Vec::new();
        let body_samples = crate::frame_par::fold(
            &self.candidates,
            Grain { chunk: 4, per_helper: 1 },
            Vec::new,
            |mut samples, &idx| {
                let Some(o) = world.objects.get(idx).filter(|o| o.is_avatar()) else {
                    return samples;
                };
                if scene.too_complex.contains(&idx)
                    || world.derender.contains(&o.full_id)
                    || world.particles_blocked(&o.full_id)
                    || !world.parcel_object_visible(idx)
                    || !crate::snapshot::isolate::object_visible(world, idx)
                {
                    return samples;
                }
                let Some((p, r, _)) = Scene::object_transform(world, idx, now, 0) else {
                    return samples;
                };
                let Some(water) = water_at(world, p) else {
                    return samples;
                };
                let Some(slot) = scene.palette_slots.get(&o.full_id) else {
                    return samples;
                };
                let base = *slot as usize * anim::PALETTE_JOINTS;
                let model = anchors::skeleton_model(world, &scene.meshes, idx, p, r, 1.0);
                let visible = self.visible.get(&o.full_id).copied().unwrap_or(0);
                for (part, name) in water_contacts::PARTS.iter().enumerate() {
                    if visible & (1 << part) == 0 {
                        continue;
                    }
                    let Some(j) = scene.avatar_lib.rig.names.get(*name) else {
                        continue;
                    };
                    let Some(joint) = scene.palettes.get(base + j) else {
                        continue;
                    };
                    let matrix = model * Mat4::from_cols_array_2d(joint);
                    let center = matrix.w_axis.truncate();
                    // Distant avatars retain sparse head air; fine contact work is
                    // confined to the camera's local water patch.
                    if part != water_contacts::PARTS.len() - 1 && (center.truncate() - eye.truncate()).abs().max_element() > 18.0 {
                        continue;
                    }
                    let water = water_at(world, center).unwrap_or(water);
                    let ground = self.ground.sample(center.truncate()).map(|p| p[0]).unwrap_or(water - 20.0);
                    let surface =
                        self.ground
                            .visual_surface_level_from_eye(center.truncate(), eye.truncate(), time, settings, water, ground);
                    samples.push(water_contacts::Sample {
                        id: o.full_id,
                        part,
                        matrix,
                        level: water,
                        surface,
                        ground,
                        carrier_z: world.water_visual_dz(&o.full_id),
                    });
                }
                samples
            },
        );
        for sample in body_samples.into_iter().flatten() {
            let before = self.events.len();
            let mut part_settings = settings;
            if (sample.matrix.w_axis.truncate().truncate() - eye.truncate()).abs().max_element() > 18.0 {
                part_settings.interactions = false;
                part_settings.splashes = false;
            }
            self.bodies.sample(sample, time, part_settings, &mut self.events);
            if self.events.len() > before {
                log::trace!(target: "aurora_viewer::water_contacts", "water part {}: center {:?}, surface {:.3}, events {:?}", water_contacts::PARTS[sample.part], sample.matrix.w_axis.truncate(), sample.surface, self.events[before..].iter().map(|e| (e.params[1], e.params[3], e.motion[3])).collect::<Vec<_>>());
            }
        }

        self.rigid_surface.begin(time);
        let mut piling_count = 0;
        for &idx in &self.candidates.clone() {
            let Some(o) = world.objects.get(idx) else {
                continue;
            };
            let owner = if o.is_avatar() { o.full_id } else { o.owner_id };
            if scene.too_complex.contains(&idx)
                || world.derender.contains(&o.full_id)
                || world.particles_blocked(&owner)
                || !world.parcel_object_visible(idx)
                || !crate::snapshot::isolate::object_visible(world, idx)
            {
                continue;
            }
            let Some((p, r, _)) = Scene::object_transform(world, idx, now, 0) else {
                continue;
            };
            let Some(water) = water_at(world, p) else {
                continue;
            };
            if !o.is_avatar() {
                if scene
                    .gpu
                    .get(idx)
                    .is_none_or(|g| g.hud || g.owner_avatar.is_some() || g.faces.is_empty())
                    || o.extra.reflection_probe.is_some()
                {
                    continue;
                }
                // Root and linked pieces participate; attachments are excluded above.
                let half = o.scale.abs() * 0.5;
                let z_extent = (r * Vec3::X).z.abs() * half.x + (r * Vec3::Y).z.abs() * half.y + (r * Vec3::Z).z.abs() * half.z;
                if settings.experimental_ocean && settings.interactions && settings.waves
                    && piling_count < pilings::MAX_SUPPORTS && (p.z - water).abs() < z_extent
                    && let Some(reach) = pilings::extent(half, r, p.truncate() - eye.truncate())
                    && scene.gpu.get(idx).is_some_and(|g| water_bed::rigid_draw_candidate(g) && g.faces.iter().any(water_bed::opaque))
                    && world.objects.get(crate::build::root_of(world, idx)).is_some_and(|root|
                        (root.update_flags | o.update_flags) & crate::build::edits::FLAGS_PHANTOM == 0)
                    && water_bed::stationary_shore(world, idx)
                    && let Some([bottom, local]) = self.ground_baseline.sample(p.truncate())
                    && (local - water).abs() < 0.01 && bottom < water - 0.025
                {
                    piling_count += 1;
                    let height = |xy: Vec2| {
                        let Some([bed, plane]) = self.ground_baseline.sample(xy) else { return f32::NAN };
                        if (plane - water).abs() >= 0.01 || bed >= water { return f32::NAN; }
                        self.ground.visual_surface_level(xy, time, settings, water, bed)
                    };
                    let section = |axis| scene.hull_section_width(world, std::iter::once(idx), now, p.truncate().extend(water), axis, reach);
                    let support = pilings::Support { position: p, rotation: r, scale: o.scale, level: water, reach };
                    if let Some(hit) = self.pilings.sample(o.full_id, time, support, height, section) {
                        log::trace!(target: "aurora_viewer::water_contacts", "piling arrival xy={:.3},{:.3} t={:.3} axis={:.3},{:.3} widths={:.3},{:.3} height={:.4}",
                            hit.position[0], hit.position[1], hit.position[3], hit.motion[0], hit.motion[1], hit.params[0], hit.params[3], hit.motion[3]);
                        self.events.push(hit);
                    }
                }
                if settings.experimental_ocean
                    && (settings.interactions || settings.splashes || settings.bubbles)
                    && let Some(gpu) = scene.gpu.get(idx).filter(|g| !g.rigged)
                    && let Some(key) = gpu.geom
                    && let Some(root) = world.objects.get(crate::build::root_of(world, idx))
                    && eligible_hull(root, o)
                    && !world.derender.contains(&root.full_id)
                    && !world.particles_blocked(&root.owner_id)
                    && let Some(geom) = scene.geom_ready(&key)
                {
                    // Material-local receiver identity survives unrelated texture streaming.
                    let mut faces = [0u64; 4];
                    for draw in &gpu.faces {
                        if matches!(draw.pass, super::Pass::Opaque | super::Pass::OpaqueTwoSided)
                            && !draw.fully_transparent()
                            && !draw.water_exclusion()
                            && draw.cmd.index_count >= 3
                        {
                            faces[usize::from(draw.te_index / 64)] |= 1 << (draw.te_index % 64);
                        }
                    }
                    let model = scene.drawn_model(gpu, o, world.visual_scale_at(idx, now), Some(key), p, r);
                    self.rigid_entries.sample(
                        o.full_id,
                        root.full_id,
                        rigid_entry::Source { geom: key, faces },
                        rigid_entry::Pose {
                            model,
                            level: water,
                            time,
                            settings,
                            wet_hint: p.z - z_extent < water,
                        },
                        || {
                            // At most ~1024 triangles distributed across the visible opaque faces.
                            let budget = (1024 / faces.iter().map(|m| m.count_ones() as usize).sum::<usize>().max(1)).max(1);
                            let points = geom
                                .pick_faces
                                .iter()
                                .take(256)
                                .enumerate()
                                .filter_map(|(i, f)| (faces[i / 64] & (1 << (i % 64)) != 0).then_some(f.as_ref()).flatten())
                                .flat_map(|face| {
                                    let tris = face.indices.as_chunks::<3>().0;
                                    tris.iter()
                                        .step_by(tris.len().div_ceil(budget).max(1))
                                        .flatten()
                                        .filter_map(|&k| face.positions.get(usize::from(k)).copied().map(Vec3::from_array))
                                });
                            rigid_entry::Profile::from_points(points)
                        },
                        |xy, frame| {
                            let [bed, datum] = self.ground.sample(xy)?;
                            if (datum - frame.level).abs() > 0.02 {
                                return None;
                            }
                            let sample = |at| {
                                let [bottom, plane] = self.ground.sample(at)?;
                                if (plane - datum).abs() > 0.02 {
                                    return None;
                                }
                                Some(self.ground.visual_surface_level_from_eye(
                                    at,
                                    eye.truncate(),
                                    frame.time,
                                    frame.settings,
                                    datum,
                                    bottom,
                                ))
                            };
                            let surface = self.rigid_surface.height(xy, frame.level, frame.time, sample)?;
                            Some((surface, bed))
                        },
                    );
                }
                if p.z - z_extent > water + 0.2 || p.z + z_extent < water - 0.2 {
                    // Keep the approach velocity for the first visible impact.
                    if !settings.experimental_ocean {
                        self.history.insert((o.full_id, 10), Contact::new(p, time - 0.02));
                    }
                    continue;
                }
                if !settings.experimental_ocean {
                    let emitted = self.events.len();
                    self.emit((o.full_id, 10), p, half.truncate().min_element().max(0.2), water, time, settings);
                    for event in &mut self.events[emitted..] {
                        event.params[3] = half.truncate().max_element().clamp(0.3, 12.0);
                    }
                }
                if collect_object_contacts(settings) && contacts.len() < 64 {
                    let axis = (r * Vec3::X).truncate().normalize_or(Vec2::X);
                    // Project the displayed 3D OBB onto the water plane. This
                    // bounds tilted pieces too; it is not a mesh-exact section.
                    let across = Vec2::new(-axis.y, axis.x);
                    let projected = |direction: Vec2| {
                        (r * Vec3::X).truncate().dot(direction).abs() * half.x
                            + (r * Vec3::Y).truncate().dot(direction).abs() * half.y
                            + (r * Vec3::Z).truncate().dot(direction).abs() * half.z
                    };
                    contacts.push(WaterEvent {
                        position: p.extend(time).to_array(),
                        motion: [axis.x, axis.y, obstacle_solidity(o.update_flags, p.z, z_extent, water), 0.0],
                        params: [projected(axis).clamp(0.1, 20.0), 2.0, water, projected(across).clamp(0.1, 20.0)],
                    });
                }
            }
        }
        self.pilings.finish(time);
        let rigid_start = self.events.len();
        self.rigid_entries.finish(
            time,
            settings,
            |id| self.hulls.has_translating_wake(id),
            |xy, level| {
                let [bed, datum] = self.ground.sample(xy)?;
                if (datum - level).abs() > 0.02 {
                    return None;
                }
                Some((
                    self.ground
                        .visual_surface_level_from_eye(xy, eye.truncate(), time, settings, datum, bed),
                    bed,
                ))
            },
            &mut self.events,
        );
        if log::log_enabled!(target: "aurora_viewer::water_contacts", log::Level::Trace) {
            for event in &self.events[rigid_start..] {
                log::trace!(target: "aurora_viewer::water_contacts", "rigid entry kind={} xyzt={:?} strength={:.3}", event.params[1], event.position, event.motion[3]);
            }
        }
        for impact in std::mem::take(&mut self.impacts) {
            self.emit_impact(impact, time, settings, eye.truncate());
        }
        self.history.retain(|_, contact| time - contact.time < 1.0);
        self.bodies.retain(time);
        let frame = self.frame_events(time, settings.quality, eye.truncate());
        (frame, contacts, self.ground.clone())
    }
}

impl Scene {
    /// Preserve two bounded buffers across frames. Reapply to current records
    /// so even a reallocated draw slot is marked before the next render.
    pub fn sync_shore_receivers(&mut self, renderer: &mut aurora_render::Renderer, world: &World) {
        let [mut last, mut next] = std::mem::take(&mut self.shore_receivers);
        next.clear();
        self.water_effects.shore.receiver_records(self, world, Instant::now(), &mut next);
        next.sort_unstable();
        for id in last.drain(..) {
            if next.binary_search(&id).is_err() {
                renderer.records.set_shore_receiver(id, false);
            }
        }
        for &id in &next {
            renderer.records.set_shore_receiver(id, true);
        }
        self.shore_receivers = [next, last];
    }

    pub fn shoreward_detection(&self) -> Option<bool> {
        self.water_effects.ground.shoreward_controls.as_ref().map(|c| c.chart.active)
    }

    pub fn avatar_water_contact(&self, world: &World) -> Option<Vec3> {
        let idx = world.objects.index_of_uuid(&world.agent_id)?;
        let (p, r, _) = Self::object_transform(world, idx, Instant::now(), 0)?;
        let base = *self.palette_slots.get(&world.agent_id)? as usize * anim::PALETTE_JOINTS;
        let model = anchors::skeleton_model(world, &self.meshes, idx, p, r, 1.0);
        ["mHead", "mFootLeft", "mFootRight", "mWristLeft", "mWristRight", "mPelvis"]
            .into_iter()
            .filter_map(|name| {
                let j = self.avatar_lib.rig.names.get(name)?;
                let matrix = self.palettes.get(base + j)?;
                let contact = model.transform_point3(Mat4::from_cols_array_2d(matrix).w_axis.truncate()) - Vec3::Z * 0.08;
                contact.is_finite().then_some(contact)
            })
            .min_by(|a, b| a.z.total_cmp(&b.z))
    }

    pub fn water_impact(&mut self, impact: crate::movement::water_jump::Impact) {
        if self.water_effects.impacts.len() < 8 {
            self.water_effects.impacts.push(impact);
        }
    }

    pub fn water_state_trace(&self, producer: u64) -> aurora_render::water_state_trace::Input {
        aurora_render::water_state_trace::Input {
            producer,
            produced_us: aurora_render::water_state_trace::clock_us(),
            mesh: self.water.trace_fft(),
            support: self.ocean_support.trace(),
        }
    }
    pub fn update_water_effects(&mut self, world: &World, eye: Vec3, shore_focus: Vec2, time: f32, settings: WaterEffects) {
        let mut effects = std::mem::take(&mut self.water_effects);
        let (events, contacts, ground) = effects.update(self, world, eye, shore_focus, time, settings);
        self.water_effects = effects;
        self.lists.water_events = events;
        self.lists.water_contacts = contacts;
        self.lists.water_ground = ground;
        // no ripples nor splashes on a hidden water (render_types.rs)
        if self.hidden_types.water {
            self.lists.water_events.clear();
            self.lists.water_contacts.clear();
        }
        let mut support = std::mem::take(&mut self.ocean_support);
        support.enabled = settings.experimental_ocean && settings.enabled;
        self.lists.water_ground.ocean_support = if support.enabled {
            support.update(self, world, eye.truncate())
        } else {
            None
        };
        self.ocean_support = support;
        // Offline opt-in only. Publish a certificate only while the complete
        // resident outer mesh also covers this frame's eye.
        let mut far = std::mem::take(&mut self.ocean_far_support);
        far.enabled = self.distant_ocean_demo;
        let certificate = far.update(self, world, eye.truncate(), settings.experimental_ocean && settings.enabled);
        self.lists.water_ground.ocean_far_support = certificate.filter(|_| self.distant_ocean_demo && self.water.distant_ready(eye));
        self.lists.water_ground.ocean_far_requested = self.distant_ocean_demo;
        self.lists.water_ground.ocean_compare = self.ocean_compare;
        self.lists.water_ground.ocean_gain_layout = self.water.gain_ready(eye);
        far.diagnose(
            eye.truncate(),
            self.water.distant_diagnostic(),
            self.water.distant_ready(eye),
            settings.flags(),
            self.lists.water_ground.ocean_far_support.is_some(),
        );
        self.ocean_far_support = far;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shore_atlas_lattice_survives_region_rebase_at_every_quality() {
        let first = (100_000 * 256, 80_000 * 256);
        let next = (first.0 + 256, first.1 - 256);
        let eye = Vec2::new(256.125, 0.875);
        let delta = Vec2::new(256.0, -256.0);
        for quality in 0..4 {
            let extent = 2.0
                * WaterEffects {
                    quality,
                    ..Default::default()
                }
                .range();
            assert_eq!(shore_anchor(eye, first, extent) - delta, shore_anchor(eye - delta, next, extent));
        }
    }

    #[test]
    fn authored_bed_grid_scroll_reversal_edit_and_region_change() {
        let base = |x: f32| WaterGround {
            origin: [x, 0.],
            extent: 256.0,
            region: 7,
            heights: vec![[-80., 20.]; 4096].into(),
            ..Default::default()
        };
        let initial = base(0.);
        let grid = |from: &WaterGround| bed_grid::Grid {
            region: from.region,
            origin: from.origin,
            extent: from.extent,
            water: from.heights.clone(),
            snapshot: Default::default(),
            valid: u64::MAX,
            hits: (0..4096).map(|i| Some((u8::from(i % 64 < 24), 19.9))).collect(),
        };
        let terrain = vec![None; 4096];
        let mut beds = [Some(grid(&initial)), None];
        let moved = base(16.);
        assert_eq!(
            bed_grid::compose(&moved, &terrain, &beds).heights[27],
            [19.9, 20.],
            "known beach retained while the next worker is pending"
        );
        assert_eq!(
            bed_grid::compose(&moved, &terrain, &beds).heights[63],
            [-80., 20.],
            "new edge still unsampled"
        );
        beds.swap(0, 1);
        beds[0] = Some(grid(&moved));
        let slot = beds[0].as_mut().unwrap();
        assert!(slot.retain_valid(1));
        assert!(!slot.retain_valid(u64::MAX), "an invalidated surface cannot reappear from old hits");
        let back = bed_grid::compose(&initial, &terrain, &beds);
        assert_eq!(back.heights[0], [19.9, 20.], "returning camera gets the cached edge");
        assert_eq!(back.heights[25], [-80., 20.], "edited prop is retired in the newer window");
        assert_eq!(back.heights[28], [19.9, 20.], "unrelated beach remains");
        let raised = WaterGround {
            heights: vec![[-80., 22.]; 4096].into(),
            ..initial.clone()
        };
        assert_eq!(bed_grid::compose(&raised, &terrain, &beds).heights[28], [-80., 22.]);
        let destination = WaterGround { region: 8, ..initial };
        assert_eq!(bed_grid::compose(&destination, &terrain, &beds).heights[28], [-80., 20.]);
    }

    #[test]
    fn authored_bed_master_off_keeps_legacy_empty_ground() {
        let lib = std::sync::Arc::new(super::super::avatar::AvatarLibrary::load());
        let scene = Scene::new(Default::default(), lib.clone());
        let world = World::new(lib);
        let mut effects = Effects::default();
        let settings = WaterEffects {
            enabled: false,
            ..Default::default()
        };
        let (_, _, ground) = effects.update(&scene, &world, Vec3::ZERO, Vec2::ZERO, 0.0, settings);
        assert!(ground.heights.is_empty());
        assert!(effects.bed_pending.is_none());
    }

    #[test]
    fn water_cache_discovery_uses_wall_time_even_when_animation_is_frozen() {
        use std::time::Duration;
        let first = Instant::now();
        assert!(cache_refresh_due(None, first, 0.35));
        assert!(!cache_refresh_due(Some(first), first, 0.35));
        assert!(!cache_refresh_due(Some(first), first + Duration::from_millis(349), 0.35));
        assert!(cache_refresh_due(Some(first), first + Duration::from_millis(350), 0.35));
        assert!(!cache_refresh_due(Some(first), first + Duration::from_millis(499), 0.5));
        assert!(cache_refresh_due(Some(first), first + Duration::from_millis(500), 0.5));
        // A synthetic earlier observation cannot underflow elapsed time.
        assert!(!cache_refresh_due(Some(first + Duration::from_secs(1)), first, 0.35));
    }
    #[test]
    fn object_occupancy_collection_and_phantom_marker_are_independent_of_foam() {
        for interactions in [false, true] {
            for contact_foam in [false, true] {
                assert_eq!(
                    collect_object_contacts(WaterEffects {
                        interactions,
                        contact_foam,
                        ..Default::default()
                    }),
                    interactions || contact_foam
                );
            }
        }
        assert_eq!(obstacle_solidity(0, 0.0, 1.0, 0.0), 0.0);
        assert_eq!(obstacle_solidity(crate::build::edits::FLAGS_PHANTOM, 0.0, 1.0, 0.0), -1.0);
    }
    #[test]
    fn water_obstacle_approach_band_does_not_block_without_plane_intersection() {
        for center in [-1.15, 1.15] {
            assert_eq!(obstacle_solidity(0, center, 1.0, 0.0), -1.0, "15 cm clearance is cosmetic only");
        }
        for center in [-1.0, -0.95, 0.95, 1.0] {
            assert_eq!(obstacle_solidity(0, center, 1.0, 0.0), 0.0, "actual OBB intersection");
        }
        assert_eq!(obstacle_solidity(0, 21.15, 1.0, 20.0), -1.0);
        assert_eq!(obstacle_solidity(0, 21.15, 1.2, 20.0), 0.0, "tilted vertical extent reaches water");
    }
    #[test]
    fn a_scan_that_found_nothing_is_not_run_again_at_the_next_frame() {
        let start = Instant::now();
        let elapsed = |ms| start + std::time::Duration::from_millis(ms);
        assert!(cache_refresh_due(None, start, 0.35));
        assert!(!cache_refresh_due(Some(start), elapsed(4), 0.35));
        assert!(!cache_refresh_due(Some(start), elapsed(300), 0.35));
        assert!(cache_refresh_due(Some(start), elapsed(400), 0.35));
    }

    #[test]
    fn the_ground_grid_is_sampled_at_its_cells_centres_row_by_row() {
        let origin = Vec2::new(100.0, -40.0);
        let grid = ground_grid(origin, 128.0, |xy| [xy.x, xy.y]);
        assert_eq!(grid.len(), 4096);
        for (i, sample) in grid.iter().enumerate() {
            let expected = origin + (Vec2::new((i % 64) as f32, (i / 64) as f32) + Vec2::splat(0.5)) * 128.0 / 64.0;
            assert_eq!(*sample, [expected.x, expected.y], "sample {i}");
        }
    }

    #[test]
    fn low_quality_keeps_entry_sheets_and_expires_spent_contact_impulses() {
        use crate::movement::water_jump::{Impact, Kind};
        let mut effects = Effects::default();
        effects.emit_impact(
            Impact {
                position: Vec3::ZERO,
                speed: 8.0,
                kind: Kind::Cannonball,
            },
            1.0,
            WaterEffects::default(), Vec2::ZERO);
        for i in 0..150 {
            effects.events.push(WaterEvent {
                position: [0.0, 0.0, 0.0, 1.02 + i as f32 * 0.0001],
                params: [0.3, 7.0, 0.0, 0.0],
                ..Default::default()
            });
        }
        for (t, x) in [(1.05, 0.0), (1.1, 0.2)] {
            let center = Vec3::new(x, 0.0, 20.0);
            let mut hull = water_hulls::Hull::new(center, glam::Quat::IDENTITY, 20.0);
            hull.add_part(center, glam::Quat::IDENTITY, Vec3::new(3.0, 1.0, 0.5), 20.0);
            effects.hulls.sample(Uuid::nil(), hull, t, &mut effects.events);
        }
        let frame = effects.frame_events(1.1, 0, Vec2::ZERO);
        assert_eq!(frame.len(), 64);
        assert_eq!(frame.iter().filter(|e| e.params[1] == 5.0).count(), 10);
        assert_eq!(frame.iter().filter(|e| e.params[1] == 6.0).count(), 1);
        assert_eq!(frame.iter().filter(|e| e.params[1] == water_hulls::KIND).count(), 1);
        assert_eq!(effects.events.len(), 64);
        assert!(effects.events.iter().all(|e| e.params[1] != water_hulls::KIND));
        effects.hulls = Default::default();
        effects.events.push(WaterEvent {
            position: [0.0, 0.0, 0.0, 1.0],
            params: [0.3, 4.0, 0.0, 0.0],
            ..Default::default()
        });
        effects.frame_events(1.4, 0, Vec2::ZERO);
        assert!(!effects.events.iter().any(|e| e.params[1] == 4.0));
        effects.frame_events(2.7, 0, Vec2::ZERO);
        assert!(effects.events.iter().all(|e| e.params[1] == 1.0));
    }

    #[test]
    fn intentional_water_entries_have_one_bounded_burst_and_independent_effect_switches() {
        use crate::movement::water_jump::{Impact, Kind};
        let impact = Impact {
            position: Vec3::new(2.0, 3.0, 20.0),
            speed: 8.0,
            kind: Kind::Cannonball,
        };
        let mut effects = Effects::default();
        effects.emit_impact(impact, 1.0, WaterEffects::default(), Vec2::ZERO);
        assert_eq!(effects.events.iter().filter(|e| e.params[1] == 5.0).count(), 10);
        assert_eq!(effects.events.iter().filter(|e| e.params[1] == 6.0).count(), 1);
        assert_eq!(effects.events.iter().filter(|e| e.params[1] == 1.0).count(), 1);
        let mut settings = WaterEffects {
            bubbles: false,
            splashes: false,
            ..Default::default()
        };
        effects.events.clear();
        effects.emit_impact(impact, 2.0, settings, Vec2::ZERO);
        assert_eq!(effects.events.len(), 1);
        assert_eq!(effects.events[0].params[1], 6.0);
        settings.interactions = false;
        effects.events.clear();
        effects.emit_impact(impact, 3.0, settings, Vec2::ZERO);
        assert!(effects.events.is_empty());
        effects.emit_impact(Impact { speed: f32::NAN, ..impact }, 3.0, WaterEffects::default(), Vec2::ZERO);
        assert!(effects.events.is_empty());
        effects.emit_impact(
            Impact {
                kind: Kind::Dive,
                ..impact
            },
            4.0,
            WaterEffects::default(), Vec2::ZERO);
        assert_eq!(effects.events.iter().filter(|e| e.params[1] == 5.0).count(), 6);
        assert!(effects.events.iter().all(|e| e.motion[3] <= 3.5));
        let dive: Vec<_> = effects.events.iter().filter(|e| e.params[1] == 5.0).collect();
        let span: f32 = dive.iter().map(|e| e.params[3]).sum();
        assert!(
            (span - std::f32::consts::TAU).abs() < 0.001,
            "one complete, non-overlapping entry sheet"
        );
        let mut cannonball = Effects::default();
        cannonball.emit_impact(impact, 4.0, WaterEffects::default(), Vec2::ZERO);
        let big = cannonball.events.iter().find(|e| e.params[1] == 5.0).unwrap();
        assert!(big.motion[3] > dive[0].motion[3] && big.params[0] > dive[0].params[0]);
    }

    #[test]
    fn object_contacts_reject_teleports_and_preserve_independent_displacement() {
        let id = (Uuid::nil(), 10);
        let mut e = Effects::default();
        let s = WaterEffects::default();
        e.emit(id, Vec3::ZERO, 0.3, 0.0, 0.0, s);
        e.emit(id, Vec3::X * 100.0, 0.3, 0.0, 0.1, s);
        assert!(e.events.is_empty());
        e.emit(id, Vec3::new(100.2, 0.0, -0.2), 0.3, 0.0, 0.3, s);
        assert!(e.events.iter().any(|e| e.params[1] == 3.0));
        assert!(e.events.iter().any(|e| e.params[1] == 0.0));
        assert!(e.events.iter().all(|e| e.params[1] != 1.0));
    }
}

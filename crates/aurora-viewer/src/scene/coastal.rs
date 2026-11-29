//! Bounded render-only coastal tile plans. A complete plan, including corners,
//! publishes geometry and CPU triangle queries together. No picking/world writes.
use super::coastal_protection::{self as protection, Snapshot, Verdict};
use super::*;
use crate::world::coastal::strips::Strip;
use crate::world::coastal::{self, BedSample, Mesh, Provenance, Rect, Source};
use glam::DVec2;
#[path = "coastal_inspection.rs"]
pub(super) mod inspection;
#[path = "coastal_strips.rs"]
mod strips;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};

struct CheckAnswer {
    generation: u64,
    meshes: Vec<Mesh>,
    verdict: Verdict,
}
struct CheckJob {
    rx: crossbeam_channel::Receiver<CheckAnswer>,
    cancel: Arc<AtomicBool>,
}
impl Drop for CheckJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

struct Chunk {
    // Shared immutable query ownership survives GPU publication retirement.
    mesh: Arc<Mesh>,
    gpu: TerrainChunk,
    top_above_water: f32,
}
impl Chunk {
    fn from_mesh(mesh: Mesh, gpu: TerrainChunk) -> Self {
        // Protection can drop triangles without compacting vertices or bounds.
        let top = mesh
            .indices
            .iter()
            .map(|&i| mesh.vertices[i as usize].pos[2])
            .fold(f32::NEG_INFINITY, f32::max);
        let top_above_water = top - mesh.water;
        Self {
            mesh: Arc::new(mesh),
            gpu,
            top_above_water,
        }
    }
}
struct Pending {
    generation: u64,
    builder: Option<coastal::Builder>,
    meshes: VecDeque<Mesh>,
    built: Vec<Chunk>,
    started: Instant,
    verified: bool,
    checking: bool,
}
#[derive(Default)]
pub(super) struct Coast {
    topology: u64,
    geometry: u64,
    anchor: Option<[i64; 2]>,
    sources: Vec<Source>,
    bed_height_limit: f64,
    occupied: Vec<Rect>,
    map_generation: Option<u64>,
    map_anchor: Option<[i64; 2]>,
    map_occupied: Vec<Rect>,
    active: Vec<Chunk>,
    strips: Vec<Chunk>,
    strip_keys: Vec<Strip>,
    strip_queue: VecDeque<Strip>,
    strips_dirty: bool,
    strip_sites: Vec<(Strip, Rect, f64)>,
    sites_dirty: bool,
    pending: Option<Pending>,
    authored: Option<Snapshot>,
    unknown: Option<&'static str>,
    pub(super) index_job: Arc<AtomicBool>,
    check: Option<CheckJob>,
    hold: Option<&'static str>,
    last_report: Option<((&'static str, usize, usize, usize), Instant)>,
    pub generation: u64,
}
fn free(chunks: impl Iterator<Item = Chunk>, renderer: &mut Renderer) {
    for c in chunks {
        renderer.free_mesh(c.gpu.alloc);
        renderer.records.free(c.gpu.record);
    }
}
impl Coast {
    fn cancel_chunks(&mut self) -> Vec<Chunk> {
        if let Some(job) = &self.check {
            job.cancel.store(true, Ordering::Relaxed);
        }
        self.pending.take().map_or_else(Vec::new, |p| p.built)
    }
    fn cancel(&mut self, renderer: &mut Renderer) {
        free(self.cancel_chunks().into_iter(), renderer);
    }
    /// Exact retained state equality; stable refusals do not advance epochs or
    /// restart work. Any change retires both render and CPU publications first.
    fn observe_authored(&mut self, scan: Result<Snapshot, &'static str>) -> Option<Vec<Chunk>> {
        let changed = match (&scan, &self.authored) {
            (Ok(next), Some(old)) => !old.same(next),
            (Err(reason), None) => self.unknown != Some(*reason),
            _ => true,
        };
        if !changed {
            return None;
        }
        // Geometry construction has no authored inputs. Keep its work while a
        // boat moves. Only the subsequent verification/upload uses this scan.
        let preparing = scan.is_ok() && self.pending.as_ref().is_some_and(|p| p.builder.is_some());
        let mut retired = if preparing { Vec::new() } else { self.cancel_chunks() };
        retired.append(&mut self.active);
        self.generation = self.generation.wrapping_add(1);
        match scan {
            Ok(snapshot) => {
                self.authored = Some(snapshot);
                self.unknown = None;
            }
            Err(reason) => {
                self.authored = None;
                self.unknown = Some(reason);
            }
        }
        Some(retired)
    }
    fn accept_check(&mut self, answer: CheckAnswer) -> Vec<Chunk> {
        if let Some(plan) = &mut self.pending
            && plan.generation == answer.generation
            && plan.checking
        {
            if answer.verdict == Verdict::Safe {
                plan.meshes = answer.meshes.into();
                plan.verified = true;
                plan.checking = false;
            } else {
                self.hold = Some(match answer.verdict {
                    Verdict::Conflict => "authored exclusions cover the entire generated bed",
                    Verdict::Unknown(reason) => reason,
                    Verdict::Safe => unreachable!(),
                });
                return self.cancel_chunks();
            }
        }
        Vec::new()
    }
    fn retire(&mut self) -> Vec<Chunk> {
        let mut old = std::mem::take(self);
        self.generation = old.generation.wrapping_add(1);
        self.last_report = old.last_report.take();
        // Keep the cancelled receiver until completion: OFF/ON cannot queue
        // a second worker while the old one still owns a complete mesh plan.
        if let Some(job) = &old.check {
            job.cancel.store(true, Ordering::Relaxed);
        }
        self.index_job = old.index_job.clone();
        self.check = old.check.take();
        let mut retired = std::mem::take(&mut old.active);
        retired.append(&mut old.strips);
        if let Some(p) = old.pending {
            retired.extend(p.built);
        }
        retired
    }
    pub(super) fn clear(&mut self, renderer: &mut Renderer) {
        free(self.retire().into_iter(), renderer);
    }
    pub(super) fn sample(&self, world: &World, p: Vec3) -> Option<BedSample> {
        let (ox, oy) = world.main_origin()?;
        if self.anchor.is_some_and(|a| a != [ox as i64, oy as i64]) {
            return None;
        }
        let global = DVec2::new(ox as f64 + p.x as f64, oy as f64 + p.y as f64);
        // Cached immutable plan footprints, with allocation-free arrival guards.
        // Ordinary atlas refresh follows sync; standalone preview queries can
        // still reject a region/map arrival before its next scene sync.
        if world.regions.values().any(|r| {
            let (x, y) = aurora_net::handle_to_origin(r.handle);
            let min = DVec2::new(x as f64, y as f64);
            Rect {
                min,
                max: min + DVec2::new(r.heightmap.size_x as f64, r.heightmap.size_y as f64),
            }
            .contains(global)
        }) {
            return None;
        }
        if self.map_generation != Some(world.map.footprint_generation)
            && world.map.sims.iter().any(|(&(x, y), r)| {
                let min = DVec2::new(x as f64 * 256.0, y as f64 * 256.0);
                Rect {
                    min,
                    max: min + DVec2::new(r.size_x as f64, r.size_y as f64),
                }
                .contains(global)
            })
        {
            return None;
        }
        if self.occupied.iter().any(|r| r.contains(global)) {
            return None;
        }
        let chunks = self.drawn();
        for c in chunks {
            if !world.regions.contains_key(&c.mesh.handle) {
                continue;
            }
            let (x, y) = aurora_net::handle_to_origin(c.mesh.handle);
            let local = (global - DVec2::new(x as f64, y as f64)).as_vec2();
            if let Some(height) = c.mesh.sample(local) {
                let water = c.mesh.water;
                let cell = ((global.x / 256.0).floor() as u32, (global.y / 256.0).floor() as u32);
                return Some(BedSample {
                    height,
                    water,
                    provenance: if global.cmpge(DVec2::ZERO).all() && world.map.null_sims.contains(&cell) {
                        Provenance::ConfirmedVoid
                    } else {
                        Provenance::Provisional
                    },
                    generation: self.generation,
                });
            }
        }
        None
    }
}
fn loaded_footprints(world: &World) -> Vec<Rect> {
    let mut rects: Vec<_> = world
        .regions
        .values()
        .map(|r| {
            let (x, y) = aurora_net::handle_to_origin(r.handle);
            let min = DVec2::new(x as f64, y as f64);
            Rect {
                min,
                max: min + DVec2::new(r.heightmap.size_x as f64, r.heightmap.size_y as f64),
            }
        })
        .collect();
    coastal::sort_footprints(&mut rects);
    rects
}
fn map_footprints(world: &World, origin: DVec2) -> Vec<Rect> {
    let mut rects: Vec<_> = world
        .map
        .sims
        .iter()
        .filter_map(|(&(x, y), r)| {
            if r.size_x == 0 || r.size_y == 0 {
                return None;
            }
            let min = DVec2::new(x as f64 * 256.0, y as f64 * 256.0);
            let rect = Rect {
                min,
                max: min + DVec2::new(r.size_x as f64, r.size_y as f64),
            };
            (rect.min.cmplt(origin + DVec2::splat(coastal::DOMAIN_HALF as f64)).all()
                && rect.max.cmpgt(origin - DVec2::splat(coastal::DOMAIN_HALF as f64)).all())
            .then_some(rect)
        })
        .collect();
    coastal::compact_footprints(&mut rects, origin);
    rects
}
fn combined_footprints(world: &World, map: &[Rect], origin: DVec2) -> Vec<Rect> {
    let mut rects = loaded_footprints(world);
    rects.extend_from_slice(map);
    coastal::compact_footprints(&mut rects, origin);
    rects
}

impl Coast {
    // Reply counters are cache hints, never publication authority. Support
    // queries between syncs must see a new map reply or main region at once.
    pub(super) fn effective_footprints(&self, world: &World) -> Option<Vec<Rect>> {
        let (x, y) = world.main_origin()?;
        let origin = DVec2::new(x as f64, y as f64);
        if self.map_generation == Some(world.map.footprint_generation) && self.map_anchor == Some([x as i64, y as i64]) {
            Some(combined_footprints(world, &self.map_occupied, origin))
        } else {
            Some(combined_footprints(world, &map_footprints(world, origin), origin))
        }
    }
}
fn source_size_supported(width: u32, height: u32) -> bool {
    width.is_multiple_of(CHUNK_CELLS) && height.is_multiple_of(CHUNK_CELLS)
}
/// A source surrounded by known regions cannot supply an exterior shoreline.
/// Keep its footprint occupied without spending one of the source slots.
fn surrounded(rect: Rect, occupied: &[Rect]) -> bool {
    [
        Rect {
            min: rect.min - DVec2::X,
            max: DVec2::new(rect.min.x, rect.max.y),
        },
        Rect {
            min: DVec2::new(rect.max.x, rect.min.y),
            max: rect.max + DVec2::X,
        },
        Rect {
            min: rect.min - DVec2::Y,
            max: DVec2::new(rect.max.x, rect.min.y),
        },
        Rect {
            min: DVec2::new(rect.min.x, rect.max.y),
            max: rect.max + DVec2::Y,
        },
    ]
    .iter()
    .all(|s| occupied.iter().any(|r| s.min.cmpge(r.min).all() && s.max.cmple(r.max).all()))
}
fn received_sources(world: &World, global: DVec2, occupied: &[Rect]) -> Vec<Source> {
    let mut handles: Vec<_> = world.regions.keys().copied().collect();
    handles.sort_by(|a, b| {
        let distance = |h: u64| {
            let r = &world.regions[&h];
            let (x, y) = aurora_net::handle_to_origin(h);
            Rect {
                min: DVec2::new(x as f64, y as f64),
                max: DVec2::new(x as f64 + r.heightmap.size_x as f64, y as f64 + r.heightmap.size_y as f64),
            }
            .distance(global)
        };
        (Some(*a) != world.main_region)
            .cmp(&(Some(*b) != world.main_region))
            .then_with(|| distance(*a).total_cmp(&distance(*b)))
            .then(a.cmp(b))
    });
    // Bound source preparation as well as draw/mesh resources. All other
    // footprints remain occupied; they can never become fictional coast.
    handles
        .into_iter()
        .filter_map(|h| {
            let r = &world.regions[&h];
            let i = r.info.as_ref()?;
            // Existing terrain build_chunk/chunk_count omit a partial
            // final32m chunk. Do not invent a floating coast attached to
            // an edge the source renderer has not actually drawn.
            // Arbitrary integer NEIGHBOR/map footprints still subtract.
            if !source_size_supported(r.heightmap.size_x, r.heightmap.size_y) {
                log::debug!("coastal source skipped: nonaligned terrain chunk extents");
                return None;
            }
            let (x, y) = aurora_net::handle_to_origin(h);
            let rect = Rect {
                min: DVec2::new(x as f64, y as f64),
                max: DVec2::new(x as f64 + r.heightmap.size_x as f64, y as f64 + r.heightmap.size_y as f64),
            };
            if rect.distance(global) > coastal::DOMAIN_HALF as f64 + coastal::SUPPORT || surrounded(rect, occupied) {
                return None;
            }
            let source = Source::new(
                h,
                &r.heightmap,
                &world.terrain_edge_heights(h),
                Composition {
                    start_height: i.terrain_start_height,
                    height_range: i.terrain_height_range,
                    origin_x: x as f64,
                    origin_y: y as f64,
                },
                i.water_height,
            );
            // A streaming neighbor reserves its footprint immediately; it can
            // supply a shelf wherever it has received adjacent edge samples.
            source.has_received_edge().then_some(source)
        })
        .take(16) // The rest still reserve their complete real footprints.
        .collect()
}
fn coast_record(surface: &SurfaceGpu, offset: Vec3) -> DrawRecord {
    let mut record = surface.record(offset);
    record.flags[0] |= flags::RENDER_ONLY_TERRAIN;
    record
}
fn fingerprint(world: &World, rects: &[Rect]) -> (u64, u64) {
    let mut topo = std::collections::hash_map::DefaultHasher::new();
    for r in rects {
        for v in [r.min.x, r.min.y, r.max.x, r.max.y] {
            v.to_bits().hash(&mut topo);
        }
    }
    let topology = topo.finish();
    let mut geom = std::collections::hash_map::DefaultHasher::new();
    topology.hash(&mut geom);
    let mut handles: Vec<_> = world.regions.keys().copied().collect();
    handles.sort_unstable();
    for h in handles {
        let r = &world.regions[&h];
        h.hash(&mut geom);
        r.terrain_revision.hash(&mut geom);
        if let Some(i) = &r.info {
            i.water_height.to_bits().hash(&mut geom);
            for v in i.terrain_start_height.into_iter().chain(i.terrain_height_range) {
                v.to_bits().hash(&mut geom);
            }
        }
    }
    (topology, geom.finish())
}
impl Scene {
    pub(super) fn ocean_support_coast(&self, world: &World) -> Option<(Vec<Arc<Mesh>>, Vec<Rect>)> {
        if !self.extend_ocean_terrain {
            return Some((Vec::new(), Vec::new()));
        }
        if !self.coast.drawn().is_empty() && self.coast.effective_footprints(world)?.as_slice() != self.coast.occupied.as_slice() {
            return None;
        }
        if self.coast.drawn().len() > coastal::MAX_CHUNKS || self.coast.occupied.len() > coastal::MAX_FOOTPRINTS {
            return None;
        }
        let meshes: Vec<_> = self
            .coast
            .drawn()
            .iter()
            .filter(|c| world.regions.contains_key(&c.mesh.handle))
            .map(|c| c.mesh.clone())
            .collect();
        if meshes.iter().map(|m| m.cpu_ledger()).sum::<usize>() > 32 * 1024 * 1024 {
            return None;
        }
        Some((meshes, self.coast.occupied.clone()))
    }

    pub fn rendered_coastal_bed(&self, world: &World, p: Vec3) -> Option<BedSample> {
        self.coast.sample(world, p)
    }
    /// Live settings status, read from the same publication used for drawing.
    pub fn coastal_status(&self) -> (&'static str, usize, usize) {
        let state = if !self.extend_ocean_terrain {
            "disabled"
        } else if self.coast.anchor.is_none() && self.coast.unknown.is_none() {
            "awaiting region"
        } else if self.coast.active.is_empty() && !self.coast.strips.is_empty() {
            "nearshore strips published"
        } else if let Some(reason) = self.coast.unknown.or(self.coast.hold) {
            reason
        } else if let Some(plan) = &self.coast.pending {
            if plan.builder.is_some() {
                "preparing coast"
            } else if !plan.verified {
                "checking authored surfaces"
            } else {
                "uploading coast"
            }
        } else if !self.coast.active.is_empty() {
            "published"
        } else {
            "no exterior mesh"
        };
        (
            state,
            self.coast.drawn().len(),
            self.coast.authored.as_ref().map_or(0, Snapshot::len),
        )
    }
    pub(super) fn sync_coast(&mut self, renderer: &mut Renderer, world: &World, _eye: Vec3) {
        self.update_coast(renderer, world);
        self.sync_coast_strips(renderer, world);
        let (state, batches, exclusions) = self.coastal_status();
        // Streaming may invalidate plans every frame. Report only changes,
        // rate-limited, but revisit the final stable result on later frames.
        let report = (state, self.coast.sources.len(), batches, exclusions);
        if self
            .coast
            .last_report
            .is_none_or(|(previous, at)| previous != report && at.elapsed() >= std::time::Duration::from_secs(2))
        {
            log::info!(
                "coastal terrain: {state}; {} region sources with received edges, {batches} published batches, {exclusions} authored exclusions",
                self.coast.sources.len()
            );
            self.coast.last_report = Some((report, Instant::now()));
        }
    }

    fn update_coast(&mut self, renderer: &mut Renderer, world: &World) {
        if !self.extend_ocean_terrain {
            if self.coast.anchor.is_some() || self.coast.authored.is_some() || self.coast.unknown.is_some() {
                self.coast.clear(renderer);
            }
            // Drain a cancelled worker once finished without queuing another.
            if self
                .coast
                .check
                .as_ref()
                .is_some_and(|j| !matches!(j.rx.try_recv(), Err(crossbeam_channel::TryRecvError::Empty)))
            {
                self.coast.check = None;
            }
            return;
        }
        let Some((ox, oy)) = world.main_origin() else {
            self.coast.clear(renderer);
            return;
        };
        let global = DVec2::new(ox as f64, oy as f64);
        let anchor = [ox as i64, oy as i64];
        // Cache map footprints for the finite water domain, not the moving camera.
        // Camera movement cannot invalidate/starve the complete seabed plan.
        if self.coast.map_generation != Some(world.map.footprint_generation) || self.coast.map_anchor != Some(anchor) {
            let map_anchor = anchor;
            self.coast.map_occupied = map_footprints(world, DVec2::new(map_anchor[0] as f64, map_anchor[1] as f64));
            self.coast.map_anchor = Some(map_anchor);
            self.coast.map_generation = Some(world.map.footprint_generation);
        }
        // Identical/no-op/disjoint replies update the cache counter only.
        // Both authored certification and topology use these effective rectangles.
        let rects = combined_footprints(world, &self.coast.map_occupied, global);
        // An origin transition changes the coordinate frame even if candidate
        // matrices happen to compare equal. Cancel before accepting old work.
        if self.coast.anchor.is_some_and(|old| old != anchor) {
            self.coast.cancel(renderer);
            if !self.coast.active.is_empty() {
                free(std::mem::take(&mut self.coast.active).into_iter(), renderer);
                self.coast.generation = self.coast.generation.wrapping_add(1);
            }
        }
        let (topology, geometry) = fingerprint(world, &rects);
        let origin_changed = self.coast.anchor != Some(anchor);
        // Interior patches and patches in an incomplete neighbor advance the
        // region-wide terrain revision. Preserve an in-flight or published bed
        // when its actual boundaries, normals and material inputs still match.
        let mut sources_changed = false;
        if self.coast.geometry != geometry || origin_changed {
            let next = received_sources(world, global, &rects);
            if self.coast.sources != next {
                self.coast.bed_height_limit = next.iter().map(Source::maximum_exterior_height).fold(f64::NEG_INFINITY, f64::max);
                self.coast.sources = next;
                sources_changed = true;
            }
            self.coast.geometry = geometry;
        }
        let scan = protection::gather(self, world, &rects, global, self.coast.bed_height_limit, |id| {
            renderer.records.get(id).copied()
        });
        let retired = self.coast.observe_authored(scan);
        let authored_changed = retired.is_some();
        if let Some(retired) = retired {
            free(retired.into_iter(), renderer);
        }
        // Poll even cancelled requests, but never publish an answer certified
        // for an earlier display state. Disconnection is an explicit refusal.
        let answer = self.coast.check.as_ref().map(|job| job.rx.try_recv());
        if let Some(Ok(answer)) = answer {
            self.coast.check = None;
            free(self.coast.accept_check(answer).into_iter(), renderer);
        } else if matches!(answer, Some(Err(crossbeam_channel::TryRecvError::Disconnected))) {
            self.coast.check = None;
            self.coast.hold = Some("authored protection worker disconnected");
            self.coast.cancel(renderer);
            free(std::mem::take(&mut self.coast.active).into_iter(), renderer);
            self.coast.generation = self.coast.generation.wrapping_add(1);
        }
        self.coast.sites_dirty |= origin_changed || sources_changed || self.coast.topology != topology;
        self.coast.strips_dirty |= self.coast.sites_dirty || authored_changed;
        if self.coast.authored.is_none() {
            return;
        }
        // A cached map footprint can survive a disconnected source region.
        // Its material records were freed by sync_terrain: remove the old
        // render/query publication even when rectangle topology is unchanged.
        if self.coast.active.iter().any(|c| !self.regions.contains_key(&c.mesh.handle)) {
            free(std::mem::take(&mut self.coast.active).into_iter(), renderer);
            self.coast.generation = self.coast.generation.wrapping_add(1);
        }
        if origin_changed || sources_changed || self.coast.topology != topology || (authored_changed && self.coast.pending.is_none()) {
            // Remove old overlaps *before* a replacement can fail to upload.
            if !self.coast.active.is_empty() {
                free(std::mem::take(&mut self.coast.active).into_iter(), renderer);
                self.coast.generation = self.coast.generation.wrapping_add(1);
            }
            self.coast.cancel(renderer);
            self.coast.hold = None;
            self.coast.topology = topology;
            self.coast.anchor = Some(anchor);
            self.coast.occupied = rects;
            if self.coast.sources.is_empty() {
                self.coast.hold = Some("awaiting a received region edge");
                return;
            }
            let domain_min = global - DVec2::splat(coastal::DOMAIN_HALF as f64);
            self.coast.pending = Some(Pending {
                generation: self.coast.generation.wrapping_add(1),
                builder: Some(coastal::Builder::new(
                    self.coast.sources.clone(),
                    self.coast.occupied.clone(),
                    domain_min,
                )),
                meshes: VecDeque::new(),
                built: Vec::new(),
                started: Instant::now(),
                verified: false,
                checking: false,
            });
        }
        for c in &self.coast.active {
            if let Some(r) = self.regions.get(&c.mesh.handle) {
                renderer.records.set_if_changed(c.gpu.record, coast_record(&r.surface, r.offset));
            }
        }
        let Some(plan) = self.coast.pending.as_mut() else { return };
        for c in &plan.built {
            if let Some(r) = self.regions.get(&c.mesh.handle) {
                renderer.records.set_if_changed(c.gpu.record, coast_record(&r.surface, r.offset));
            }
        }
        if let Some(builder) = &mut plan.builder {
            match builder.step() {
                None => return,
                Some(Err(reason)) => {
                    self.coast.hold = Some(reason);
                    self.coast.pending = None;
                    return;
                }
                Some(Ok(meshes)) => {
                    log::debug!(
                        "coast prepared {} batches / {} GPU payload bytes / {} retained CPU ledger bytes in {} frame steps",
                        meshes.len(),
                        meshes.iter().map(Mesh::payload).sum::<usize>(),
                        meshes.iter().map(Mesh::cpu_ledger).sum::<usize>(),
                        builder.steps
                    );
                    plan.meshes = meshes.into();
                    plan.builder = None;
                }
            }
        }
        if !plan.verified {
            let snapshot = self.coast.authored.as_ref().expect("complete authored scan above");
            if snapshot.is_empty() {
                plan.verified = true;
            } else if !plan.checking && self.coast.check.is_none() {
                let snapshot = snapshot.clone();
                let mut meshes: Vec<_> = plan.meshes.drain(..).collect();
                let generation = plan.generation;
                let cancel = Arc::new(AtomicBool::new(false));
                let worker_cancel = cancel.clone();
                let (tx, rx) = crossbeam_channel::bounded(1);
                self.jobs.run(move || {
                    let verdict = protection::protect(&snapshot, &mut meshes, global, &worker_cancel);
                    let _ = tx.send(CheckAnswer {
                        generation,
                        meshes,
                        verdict,
                    });
                });
                self.coast.check = Some(CheckJob { rx, cancel });
                plan.checking = true;
            }
            if !plan.verified {
                return;
            }
        }
        // No upload happens until WHOLE topology, payload and authored protection pass.
        for _ in 0..2 {
            let Some(mesh) = plan.meshes.front() else { break };
            let Some(region) = self.regions.get(&mesh.handle) else {
                self.coast.hold = Some("awaiting source terrain material");
                break;
            };
            let Some(alloc) = renderer.upload_skinned_mesh(&mesh.vertices, &mesh.frames, &mesh.indices) else {
                self.coast.hold = Some("awaiting GPU mesh capacity");
                break;
            };
            self.coast.hold = None;
            let record = renderer.records.alloc(coast_record(&region.surface, region.offset));
            let mesh = plan.meshes.pop_front().expect("front mesh exists");
            let center = (mesh.min + mesh.max) * 0.5;
            let radius = (mesh.max - mesh.min).length() * 0.5;
            plan.built.push(Chunk::from_mesh(
                mesh,
                TerrainChunk {
                    alloc,
                    record,
                    center,
                    radius,
                },
            ));
        }
        debug_assert!(self.coast.active.len() + plan.built.len() <= coastal::MAX_CHUNKS);
        if plan.meshes.is_empty() {
            let plan = self.coast.pending.take().expect("pending plan exists");
            log::debug!("coast atomic publication {} after {:?}", plan.generation, plan.started.elapsed());
            free(std::mem::replace(&mut self.coast.active, plan.built).into_iter(), renderer);
            self.coast.generation = self.coast.generation.wrapping_add(1);
        }
    }
    pub(super) fn coast_lists(&mut self, view: &CullView, shadows: bool) {
        if self.hidden_types.terrain {
            self.coastal_view = (0, None);
            return;
        }
        let mut triangles = 0usize;
        let mut highest = f32::NEG_INFINITY;
        for c in self.coast.drawn() {
            let Some(r) = self.regions.get(&c.mesh.handle) else { continue };
            let center = c.gpu.world_center(r.offset);
            let radius = c.gpu.radius;
            // The deep background shares the water domain, not object draw distance.
            let cmd = DrawCmd {
                index_count: c.gpu.alloc.index_count,
                first_index: c.gpu.alloc.index_offset,
                base_vertex: c.gpu.alloc.vertex_offset as i32,
                record: c.gpu.record,
                bounds: [0.0; 4],
            };
            if shadows {
                self.lists.terrain_shadow_casters.push(ShadowCaster {
                    cmd,
                    center,
                    radius,
                    alpha: r.surface.masked,
                });
            }
            if self.reflections {
                if r.surface.pbr {
                    self.lists.reflection_terrain_pbr.push(cmd.with_bounds(center, radius));
                } else {
                    self.lists.reflection_terrain.push(cmd.with_bounds(center, radius));
                }
            }
            if view.sphere_visible(center, radius) {
                triangles += cmd.index_count as usize / 3;
                highest = highest.max(c.top_above_water);
                if r.surface.masked {
                    self.lists.terrain_mask.push(cmd);
                } else if r.surface.pbr {
                    self.lists.terrain_pbr.push(cmd);
                } else {
                    self.lists.terrain.push(cmd);
                }
            }
        }
        self.coastal_view = (triangles, highest.is_finite().then_some(highest));
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    fn chunks(handle: u64, origin: DVec2, record: u32) -> Vec<Chunk> {
        let mut hm = terrain::Heightmap::new(32, 32);
        hm.heights.fill(12.0);
        hm.patch_received.fill(true);
        let source = Source::new(
            handle,
            &hm,
            &terrain::EdgeHeights::default(),
            Composition {
                start_height: [0.0; 4],
                height_range: [40.0; 4],
                origin_x: origin.x,
                origin_y: origin.y,
            },
            20.0,
        );
        let mut builder = coastal::Builder::new(
            vec![source.clone()],
            vec![source.rect],
            origin - DVec2::splat(coastal::DOMAIN_HALF as f64),
        );
        let meshes = loop {
            if let Some(result) = builder.step() {
                break result.unwrap();
            }
        };
        meshes
            .into_iter()
            .map(|mesh| {
                Chunk::from_mesh(
                    mesh,
                    TerrainChunk {
                        alloc: MeshAlloc {
                            vertex_offset: record,
                            vertex_count: 0,
                            index_offset: 0,
                            index_count: 0,
                        },
                        record,
                        center: Vec3::ZERO,
                        radius: 1.0,
                    },
                )
            })
            .collect()
    }
    pub(crate) fn publish_original_coast(scene: &mut Scene, world: &World) {
        let (x, y) = world.main_origin().unwrap();
        let global = DVec2::new(x as f64, y as f64);
        let occupied = scene.coast.effective_footprints(world).unwrap();
        let sources = world
            .regions
            .values()
            .map(|r| {
                let i = r.info.as_ref().unwrap();
                let (x, y) = aurora_net::handle_to_origin(r.handle);
                Source::new(
                    r.handle,
                    &r.heightmap,
                    &world.terrain_edge_heights(r.handle),
                    Composition {
                        start_height: i.terrain_start_height,
                        height_range: i.terrain_height_range,
                        origin_x: x as f64,
                        origin_y: y as f64,
                    },
                    i.water_height,
                )
            })
            .collect();
        let mut builder = coastal::Builder::new(sources, occupied.clone(), global - DVec2::splat(coastal::DOMAIN_HALF as f64));
        let meshes = loop {
            if let Some(result) = builder.step() {
                break result.unwrap();
            }
        };
        scene.coast.active = meshes
            .into_iter()
            .map(|mesh| {
                Chunk::from_mesh(
                    mesh,
                    TerrainChunk {
                        alloc: MeshAlloc {
                            vertex_offset: 0,
                            vertex_count: 0,
                            index_offset: 0,
                            index_count: 0,
                        },
                        record: 0,
                        center: Vec3::ZERO,
                        radius: 1.,
                    },
                )
            })
            .collect();
        scene.coast.occupied = occupied;
        scene.coast.map_generation = Some(world.map.footprint_generation);
        scene.coast.generation += 1;
    }
    pub(crate) fn mesh_fixture() -> Vec<Mesh> {
        chunks(0, DVec2::ZERO, 1)
            .into_iter()
            .map(|c| Arc::try_unwrap(c.mesh).unwrap_or_else(|_| panic!("fixture has sole mesh ownership")))
            .collect()
    }
    #[test]
    fn water_coast_busy_world_map_reuses_only_current_occupancy() {
        let (mut world, mut scene, _, _) = super::super::picking::tests::scene_with_two_objects();
        let (x, y) = world.main_origin().unwrap();
        let origin = DVec2::new(x as f64, y as f64);
        let sim = crate::world::worldmap::SimInfo {
            name: "mapped region".into(),
            access: 13,
            flags: 0,
            image: Uuid::nil(),
            size_x: 256,
            size_y: 256,
        };
        for dy in 2..26 {
            for dx in 2..26 {
                world.map.sims.insert((x / 256 + dx, y / 256 + dy), sim.clone());
            }
        }
        world.map.apply_blocks(vec![]);
        let fresh = scene.coast.effective_footprints(&world).unwrap();
        assert!(
            fresh.len() <= world.regions.len() + 1,
            "576 contiguous regions merge to one reservation"
        );
        scene.coast.map_occupied = map_footprints(&world, origin);
        scene.coast.map_generation = Some(world.map.footprint_generation);
        scene.coast.map_anchor = Some([x as i64, y as i64]);
        assert_eq!(fresh, scene.coast.effective_footprints(&world).unwrap());
        let east = origin + DVec2::new(280., 12.);
        assert!(!fresh.iter().any(|r| r.contains(east)));
        world.map.sims.insert((x / 256 + 1, y / 256), sim);
        world.map.apply_blocks(vec![]);
        let changed = scene.coast.effective_footprints(&world).unwrap();
        assert!(changed.iter().any(|r| r.contains(east)), "arrival visible before scene sync");
        // Equal generations from an old region still miss after rebasing.
        scene.coast.map_generation = Some(world.map.footprint_generation);
        scene.coast.map_anchor = Some([x as i64 - 256, y as i64]);
        assert_eq!(changed, scene.coast.effective_footprints(&world).unwrap());
    }

    #[test]
    fn water_ocean_support_coast_effective_reply_dependency() {
        let (mut world, mut scene, _, _) = super::super::picking::tests::scene_with_two_objects();
        scene.extend_ocean_terrain = true;
        publish_original_coast(&mut scene, &world);
        let rects = scene.coast.effective_footprints(&world).unwrap();
        let fingerprint_before = fingerprint(&world, &rects);
        let (x, y) = world.main_origin().unwrap();
        let global = DVec2::new(x as f64, y as f64);
        let record = super::super::SurfaceGpu::default().record(Vec3::ZERO);
        let authored = protection::gather(&scene, &world, &rects, global, f64::INFINITY, |_| Some(record)).unwrap();
        scene.coast.authored = Some(authored);
        let generation = scene.coast.generation;
        world.map.apply_blocks(vec![]);
        let current = scene.coast.effective_footprints(&world).unwrap();
        assert_eq!(fingerprint(&world, &current), fingerprint_before);
        let scan = protection::gather(&scene, &world, &current, global, f64::INFINITY, |_| Some(record));
        assert!(scene.coast.observe_authored(scan).is_none());
        assert_eq!(scene.coast.generation, generation);
        assert!(scene.ocean_support_coast(&world).is_some());
        // A newly occupied offshore footprint blocks capture even before sync.
        world.map.sims.insert(
            (x / 256 + 1, y / 256),
            crate::world::worldmap::SimInfo {
                name: "offline footprint".into(),
                access: 13,
                flags: 0,
                image: Uuid::nil(),
                size_x: 256,
                size_y: 256,
            },
        );
        assert_ne!(
            fingerprint(&world, &scene.coast.effective_footprints(&world).unwrap()),
            fingerprint_before
        );
        assert!(scene.ocean_support_coast(&world).is_none());
    }
    #[test]
    fn water_coast_shared_query_survives_retirement_without_copying_mesh() {
        let mut coast = Coast {
            active: chunks(0, DVec2::ZERO, 1),
            generation: 7,
            ..Default::default()
        };
        let mesh = coast.active[0].mesh.clone();
        let vertices = mesh.vertices.as_ptr();
        let xy = glam::Vec2::from_array([mesh.vertices[0].pos[0], mesh.vertices[0].pos[1]]);
        let before = mesh.sample(xy);
        assert!(before.is_some());
        assert_eq!(Arc::strong_count(&mesh), 2);
        let retired = coast.retire();
        assert_eq!(coast.generation, 8);
        assert!(coast.active.is_empty());
        drop(retired);
        assert_eq!(Arc::strong_count(&mesh), 1);
        assert_eq!(vertices, mesh.vertices.as_ptr());
        assert_eq!(before, mesh.sample(xy));
        // A retained worker query is memory-safe, not permission to publish
        // stale support: its captured generation no longer matches the scene.
        assert_ne!(coast.generation, 7);
    }

    #[test]
    fn water_coast_reset_retires_active_pending_and_cpu_preparation() {
        let mut a = chunks(1, DVec2::ZERO, 10);
        let pending = a.split_off(a.len() / 2);
        let expected = a.len() + pending.len();
        let mut coast = Coast {
            anchor: Some([0, 0]),
            generation: 9,
            active: a,
            pending: Some(Pending {
                generation: 10,
                builder: None,
                meshes: VecDeque::new(),
                built: pending,
                started: Instant::now(),
                verified: true,
                checking: false,
            }),
            ..Default::default()
        };
        assert_eq!(coast.retire().len(), expected);
        assert_eq!(coast.generation, 10);
        assert!(coast.anchor.is_none() && coast.pending.is_none() && coast.active.is_empty());
        assert!(coast.retire().is_empty());
    }
    #[test]
    fn water_coast_authored_epoch_retires_partial_upload_and_rejects_stale_worker() {
        let mut active = chunks(1, DVec2::ZERO, 1);
        let built = active.split_off(active.len() / 2);
        let expected = active.len() + built.len();
        let cancel = Arc::new(AtomicBool::new(false));
        let (_tx, rx) = crossbeam_channel::bounded(1);
        let mut coast = Coast {
            generation: 5,
            active,
            authored: Some(Snapshot::default()),
            check: Some(CheckJob {
                rx,
                cancel: cancel.clone(),
            }),
            pending: Some(Pending {
                generation: 6,
                builder: None,
                meshes: VecDeque::new(),
                built,
                started: Instant::now(),
                verified: true,
                checking: false,
            }),
            ..Default::default()
        };
        assert!(coast.observe_authored(Ok(Snapshot::default())).is_none());
        assert_eq!(coast.generation, 5);
        assert_eq!(coast.observe_authored(Err("metadata scan deadline")).unwrap().len(), expected);
        assert!(cancel.load(Ordering::Relaxed));
        assert_eq!(coast.generation, 6);
        assert!(coast.active.is_empty() && coast.pending.is_none());
        assert!(coast.observe_authored(Err("metadata scan deadline")).is_none());
        assert_eq!(coast.generation, 6);
        coast.accept_check(CheckAnswer {
            generation: 6,
            meshes: Vec::new(),
            verdict: Verdict::Safe,
        });
        assert!(coast.pending.is_none() && coast.active.is_empty());
        coast.observe_authored(Ok(Snapshot::default()));
        coast.pending = Some(Pending {
            generation: 8,
            builder: None,
            meshes: VecDeque::new(),
            built: Vec::new(),
            started: Instant::now(),
            verified: false,
            checking: true,
        });
        coast.accept_check(CheckAnswer {
            generation: 6,
            meshes: Vec::new(),
            verdict: Verdict::Safe,
        });
        assert!(!coast.pending.as_ref().unwrap().verified);
        coast.accept_check(CheckAnswer {
            generation: 8,
            meshes: Vec::new(),
            verdict: Verdict::Conflict,
        });
        assert!(coast.pending.is_none());
        assert!(coast.observe_authored(Ok(Snapshot::default())).is_none());
        coast.retire();
        assert!(coast.authored.is_none());
    }
    #[test]
    fn water_coast_authored_retirement_invalidates_water_atlas_same_update() {
        let (world, mut scene, _, _) = super::super::picking::tests::scene_with_two_objects();
        let handle = world.main_region.unwrap();
        let (ox, oy) = world.main_origin().unwrap();
        for gpu in &mut scene.gpu {
            gpu.faces.clear();
        }
        scene.extend_ocean_terrain = true;
        scene.coast.active = chunks(handle, DVec2::new(ox as f64, oy as f64), 1);
        scene.coast.occupied = loaded_footprints(&world);
        scene.coast.map_generation = Some(world.map.footprint_generation);
        scene.coast.authored = Some(Snapshot::default());
        scene.coast.generation = 9;
        let settings = aurora_render::WaterEffects::default();
        scene.update_water_effects(&world, Vec3::ZERO, glam::Vec2::ZERO, 0., settings);
        let before = scene.lists.water_ground.clone();
        assert!(before.heights.iter().any(|h| h[0] > h[1] - 99.));
        let retired = scene.coast.observe_authored(Err("opaque geometry not ready")).unwrap();
        assert!(!retired.is_empty());
        scene.update_water_effects(&world, Vec3::ZERO, glam::Vec2::ZERO, 0., settings);
        let after = &scene.lists.water_ground;
        assert!(
            before
                .heights
                .iter()
                .zip(after.heights.iter())
                .any(|(a, b)| a[0] != b[0] && b[0] == b[1] - 100.)
        );
    }
    #[test]
    fn water_coast_material_records_keep_source_flags_and_mask_state() {
        let surface = SurfaceGpu::default();
        let original = surface.record(Vec3::ZERO);
        for offset in [Vec3::ZERO, Vec3::new(256.0, -128.0, 0.0)] {
            let c = coast_record(&surface, offset);
            assert_eq!(c.flags[0], original.flags[0] | flags::RENDER_ONLY_TERRAIN);
            assert_eq!(surface.record(Vec3::ZERO).flags[0] & flags::RENDER_ONLY_TERRAIN, 0);
            assert_eq!(c.tex, original.tex);
            assert_eq!(c.flags[2], original.flags[2]);
        }
    }
    #[test]
    fn water_coast_published_query_generation_and_neighbor_arrival_defense() {
        let mut world = World::new(Arc::new(AvatarLibrary::load()));
        let info = crate::demo::events()
            .into_iter()
            .find_map(|e| {
                if let aurora_net::NetEvent::RegionHandshake(i) = e {
                    Some(i)
                } else {
                    None
                }
            })
            .unwrap();
        let handle = info.handle;
        world.apply(aurora_net::NetEvent::RegionHandshake(info.clone()));
        world.main_region = Some(handle);
        let (ox, oy) = aurora_net::handle_to_origin(handle);
        let origin = DVec2::new(ox as f64, oy as f64);
        let coast = Coast {
            active: chunks(handle, origin, 1),
            generation: 7,
            occupied: loaded_footprints(&world),
            map_generation: Some(world.map.footprint_generation),
            ..Default::default()
        };
        let p = Vec3::new(-10.25, 5.25, 0.0);
        let initial = coast.sample(&world, p).unwrap();
        assert_eq!(initial.generation, 7);
        assert_eq!(initial.provenance, Provenance::Provisional);
        world.map.null_sims.insert(((ox - 1) / 256, oy / 256));
        assert_eq!(coast.sample(&world, p).unwrap().provenance, Provenance::ConfirmedVoid);
        let mut neighbor = (*info).clone();
        neighbor.handle = handle - (256u64 << 32);
        world.apply(aurora_net::NetEvent::RegionHandshake(Arc::new(neighbor)));
        assert!(coast.sample(&world, p).is_none());
    }
    #[test]
    fn water_coast_non_aligned_source_rendering_limitation_unchanged() {
        assert!(source_size_supported(256, 512));
        assert!(source_size_supported(4096, 256));
        assert!(!source_size_supported(400, 256));
        assert!(!source_size_supported(256, 400));
    }
}

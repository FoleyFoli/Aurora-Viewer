//! Render-only support. No collision, local simulation, or terrain writes.
#[path = "ocean_support_far_state.rs"]
mod far_state;
use super::{
    Scene,
    coastal_protection::{self, SupportBound},
};
use crate::world::{
    World,
    coastal::{Mesh, Rect},
    terrain::Heightmap,
};
use aurora_render::ocean_support::{self, CELL, EXTENT, SIZE, Support};
use aurora_render::water_state_trace::Refusal;
pub(super) use far_state::FarState;
use glam::{DVec2, Vec2};
use std::sync::Arc;
const MAX_REGIONS: usize = 64;
const MAX_TERRAIN_BYTES: usize = 16 * 1024 * 1024;

/// Clipped metre samples retain original coordinate/clamp arithmetic and
/// explicit received validity. No whole4096-square region clone.
struct Window {
    offset: Vec2,
    size: [u32; 2],
    lo: [u32; 2],
    width: usize,
    heights: Vec<f32>,
    valid: Vec<u8>,
    water: f32,
}
impl Window {
    fn copy(hm: &Heightmap, offset: Vec2, origin: Vec2, water: f32, remaining: &mut usize) -> Option<Self> {
        Self::copy_extent(hm, offset, origin, EXTENT, water, remaining)
    }
    fn copy_extent(hm: &Heightmap, offset: Vec2, origin: Vec2, extent: f32, water: f32, remaining: &mut usize) -> Option<Self> {
        if !extent.is_finite() || extent < 0. {
            return None;
        }
        if hm.size_x < 2 || hm.size_y < 2 || !offset.is_finite() || !water.is_finite() {
            return None;
        }
        let lo = (origin - offset - Vec2::ONE).floor().max(Vec2::ZERO);
        let hi = (origin + Vec2::splat(extent) - offset + Vec2::ONE)
            .ceil()
            .min(Vec2::new(hm.size_x as f32 - 1., hm.size_y as f32 - 1.));
        if lo.cmpgt(hi).any() {
            return Some(Self {
                offset,
                size: [hm.size_x, hm.size_y],
                lo: [0, 0],
                width: 0,
                heights: Vec::new(),
                valid: Vec::new(),
                water,
            });
        }
        let lo = [lo.x as u32, lo.y as u32];
        let hi = [hi.x as u32, hi.y as u32];
        let width = (hi[0] - lo[0] + 1) as usize;
        let height = (hi[1] - lo[1] + 1) as usize;
        let bytes = width.checked_mul(height)?.checked_mul(5)?;
        if bytes > *remaining {
            return None;
        }
        *remaining -= bytes;
        let mut heights = Vec::with_capacity(width * height);
        let mut valid = Vec::with_capacity(width * height);
        for y in lo[1]..=hi[1] {
            let start = (y * hm.size_x + lo[0]) as usize;
            heights.extend_from_slice(hm.heights.get(start..start + width)?);
            let row = valid.len();
            valid.resize(row + width, 0);
            for px in lo[0] / 16..=hi[0] / 16 {
                let received = hm
                    .patch_received
                    .get(((y / 16) * hm.patches_x + px) as usize)
                    .copied()
                    .unwrap_or(false);
                let from = (px * 16).max(lo[0]) - lo[0];
                let to = ((px + 1) * 16).min(hi[0] + 1) - lo[0];
                valid[row + from as usize..row + to as usize].fill(u8::from(received));
            }
        }
        Some(Self {
            offset,
            size: [hm.size_x, hm.size_y],
            lo,
            width,
            heights,
            valid,
            water,
        })
    }
    fn contains(&self, p: Vec2) -> bool {
        let q = p - self.offset;
        q.cmpge(Vec2::ZERO).all() && q.cmplt(Vec2::new(self.size[0] as f32, self.size[1] as f32)).all()
    }
    fn sample(&self, p: Vec2) -> Option<[f32; 2]> {
        if !self.contains(p) || self.width == 0 {
            return None;
        }
        let q = (p - self.offset).clamp(Vec2::ZERO, Vec2::new(self.size[0] as f32 - 1.001, self.size[1] as f32 - 1.001));
        let x = q.x.floor() as u32;
        let y = q.y.floor() as u32;
        let get = |x: u32, y: u32| {
            let x = x.checked_sub(self.lo[0])? as usize;
            let y = y.checked_sub(self.lo[1])? as usize;
            if x >= self.width {
                return None;
            }
            let i = y * self.width + x;
            (self.valid.get(i) == Some(&1)).then(|| self.heights[i]).filter(|h| h.is_finite())
        };
        let a = get(x, y)?;
        let b = get(x + 1, y)?;
        let c = get(x, y + 1)?;
        let d = get(x + 1, y + 1)?;
        let fx = q.x - x as f32;
        let fy = q.y - y as f32;
        let a = a + (b - a) * fx;
        let b = c + (d - c) * fx;
        Some([a + (b - a) * fy, self.water])
    }
}
#[derive(Clone, PartialEq)]
struct Key {
    main: Option<u64>,
    coast: u64,
    map: Vec<Rect>,
    enabled: bool,
    regions: Vec<(u64, u64, u32, u32, u32)>,
}
fn key(scene: &Scene, world: &World) -> Option<Key> {
    if world.regions.len() > MAX_REGIONS {
        return None;
    }
    let mut regions = world
        .regions
        .values()
        .map(|r| {
            (
                r.handle,
                r.terrain_revision,
                r.heightmap.size_x,
                r.heightmap.size_y,
                r.info.as_ref().map_or(f32::NAN, |i| i.water_height).to_bits(),
            )
        })
        .collect::<Vec<_>>();
    regions.sort_unstable();
    Some(Key {
        main: world.main_region,
        coast: if scene.extend_ocean_terrain { scene.coast.generation } else { 0 },
        map: if scene.extend_ocean_terrain {
            scene.coast.effective_footprints(world)?
        } else {
            Vec::new()
        },
        enabled: scene.extend_ocean_terrain,
        regions,
    })
}
struct Sources {
    windows: Vec<Window>,
    meshes: Vec<Arc<Mesh>>,
    occupied: Vec<Rect>,
    global: DVec2,
    bounds: Vec<SupportBound>,
}
// The reference worker can visit 627,264 positions in its far window. A
// linear scan of 68 short, disjoint strips used the entire work allowance
// just to reject their bounds. Bin each projected axis on that same 2 m
// reference lattice. The intersection retains the original mesh order and
// exact triangle test, including clamp/rounding in source-local f32 space.
struct MeshAxes {
    x: Vec<u128>,
    y: Vec<u128>,
}
impl MeshAxes {
    fn new(src: &Sources, first: Vec2, count: usize, budget: &mut usize) -> Option<Self> {
        const {
            assert!(crate::world::coastal::MAX_CHUNKS <= u128::BITS as usize);
        }
        if src.meshes.len() > crate::world::coastal::MAX_CHUNKS {
            return None;
        }
        *budget = budget.checked_sub(count * 2 * (1 + src.meshes.len()))?;
        let mut axes = Self {
            x: vec![0; count],
            y: vec![0; count],
        };
        for (i, m) in src.meshes.iter().enumerate() {
            let (ox, oy) = aurora_net::handle_to_origin(m.handle);
            let offset = src.global - DVec2::new(ox as f64, oy as f64);
            for (j, (xb, yb)) in axes.x.iter_mut().zip(&mut axes.y).enumerate() {
                let p = (offset + (first + Vec2::splat(j as f32 * CELL)).as_dvec2()).as_vec2();
                if p.x >= m.min.x && p.x <= m.max.x {
                    *xb |= 1u128 << i;
                }
                if p.y >= m.min.y && p.y <= m.max.y {
                    *yb |= 1u128 << i;
                }
            }
        }
        Some(axes)
    }
}
impl Sources {
    fn gather(scene: &Scene, world: &World, origin: Vec2, bounds: Vec<SupportBound>) -> Option<Self> {
        let started = std::time::Instant::now();
        let (x, y) = world.main_origin()?;
        let global = DVec2::new(x as f64, y as f64);
        let (meshes, occupied) = scene.ocean_support_coast(world)?;
        let mut remaining = MAX_TERRAIN_BYTES;
        let mut windows = Vec::new();
        let mut handles = world.regions.keys().copied().collect::<Vec<_>>();
        handles.sort_unstable();
        for h in handles {
            let r = &world.regions[&h];
            windows.push(Window::copy(
                &r.heightmap,
                world.region_offset(h)?.truncate(),
                origin,
                r.info.as_ref()?.water_height,
                &mut remaining,
            )?);
        }
        if started.elapsed() > std::time::Duration::from_millis(8) {
            return None;
        }
        Some(Self {
            windows,
            meshes,
            occupied,
            global,
            bounds,
        })
    }
    fn gather_far(scene: &Scene, world: &World, origin: Vec2, bounds: Vec<SupportBound>) -> Result<Self, &'static str> {
        use aurora_render::ocean_support_far::{EXTENT as FAR_EXTENT, HALO};
        let started = std::time::Instant::now();
        let (x, y) = world.main_origin().ok_or("gather-main-origin-unknown")?;
        let (meshes, occupied) = scene.ocean_support_coast(world).ok_or("gather-coast-stale-or-budget-refused")?;
        let mut remaining = MAX_TERRAIN_BYTES;
        let mut windows = Vec::new();
        let mut handles = world.regions.keys().copied().collect::<Vec<_>>();
        handles.sort_unstable();
        for h in handles {
            let r = &world.regions[&h];
            windows.push(
                Window::copy_extent(
                    &r.heightmap,
                    world.region_offset(h).ok_or("gather-region-offset-unknown")?.truncate(),
                    origin - Vec2::splat(HALO),
                    FAR_EXTENT + 2. * HALO,
                    r.info.as_ref().ok_or("gather-region-info-unknown")?.water_height,
                    &mut remaining,
                )
                .ok_or("gather-terrain-invalid-or-byte-budget")?,
            );
        }
        if started.elapsed() > std::time::Duration::from_millis(8) {
            return Err("gather-deadline");
        }
        Ok(Self {
            windows,
            meshes,
            occupied,
            global: DVec2::new(x as f64, y as f64),
            bounds,
        })
    }
    fn reference_sample(&self, p: Vec2, mut candidates: u128, budget: &mut usize) -> Result<Option<[f32; 2]>, ()> {
        *budget = budget.checked_sub(1 + self.windows.len()).ok_or(())?;
        let mut windows = self.windows.iter().filter(|w| w.contains(p));
        if let Some(w) = windows.next() {
            return Ok(if windows.next().is_none() { w.sample(p) } else { None });
        }
        let global = self.global + p.as_dvec2();
        *budget = budget.checked_sub(self.occupied.len()).ok_or(())?;
        if self.occupied.iter().any(|r| r.contains(global)) {
            return Ok(None);
        }
        while candidates != 0 {
            let m = &self.meshes[candidates.trailing_zeros() as usize];
            candidates &= candidates - 1;
            let (ox, oy) = aurora_net::handle_to_origin(m.handle);
            *budget = budget.checked_sub(1).ok_or(())?;
            if let Some(h) = m.sample_budgeted((global - DVec2::new(ox as f64, oy as f64)).as_vec2(), budget) {
                return Ok(Some([h, m.water]));
            }
            if *budget == 0 {
                return Err(());
            }
        }
        Ok(None)
    }
    fn build_far(self, origin: Vec2) -> (Result<aurora_render::ocean_support_far::FarSupport, ()>, usize) {
        use aurora_render::ocean_support_far as far;
        let mut budget = 32_000_000usize;
        let raw_origin = origin - Vec2::splat(far::HALO) + Vec2::ONE;
        let raw_cell = (raw_origin / CELL).floor();
        let mut row = [0i32; 793];
        let Some(axes) = MeshAxes::new(&self, raw_origin, row.len() - 1, &mut budget) else {
            return (Err(()), 32_000_000 - budget);
        };
        let mut previous_y = f32::NAN;
        let result = far::build_reference(origin, |p| {
            if p.y != previous_y {
                previous_y = p.y;
                row.fill(0);
                budget = budget.checked_sub(self.bounds.len() + 792).ok_or(())?;
                let cy = (p.y / CELL).floor();
                for bound in &self.bounds {
                    let (lo, hi) = bound.exclusion_cells();
                    if cy < lo.y || cy > hi.y {
                        continue;
                    }
                    let a = (lo.x - raw_cell.x).max(0.);
                    let b = (hi.x - raw_cell.x).min(791.);
                    if a <= b {
                        row[a as usize] += 1;
                        row[b as usize + 1] -= 1;
                    }
                }
                for x in 1..792 {
                    row[x] += row[x - 1];
                }
            }
            let x = ((p.x - raw_origin.x) / CELL) as usize;
            let y = ((p.y - raw_origin.y) / CELL) as usize;
            if row[x] > 0 {
                Ok(None)
            } else {
                self.reference_sample(p, axes.x[x] & axes.y[y], &mut budget)
            }
        });
        (result, 32_000_000 - budget)
    }
    fn build(self, origin: Vec2) -> Option<Support> {
        let mut budget = 32_000_000usize;
        let started = std::time::Instant::now();
        // Bounded rectangle exclusion rasterization; no authored triangle rays.
        let stride = SIZE + 1;
        let mut exclusion = vec![0i32; stride * stride];
        for b in &self.bounds {
            // Round on the world lattice first, then subtract the integral
            // resident origin: exclusions cannot change on a cache scroll.
            let (world_lo, world_hi) = b.exclusion_cells();
            let lo = (world_lo - origin / CELL).max(Vec2::ZERO);
            let hi = (world_hi - origin / CELL).min(Vec2::splat((SIZE - 1) as f32));
            if lo.cmpgt(hi).any() {
                continue;
            }
            let x = lo.x as usize;
            let y = lo.y as usize;
            let xx = hi.x as usize + 1;
            let yy = hi.y as usize + 1;
            exclusion[y * stride + x] += 1;
            exclusion[y * stride + xx] -= 1;
            exclusion[yy * stride + x] -= 1;
            exclusion[yy * stride + xx] += 1;
        }
        for y in 0..SIZE {
            for x in 0..SIZE {
                let i = y * stride + x;
                if x > 0 {
                    exclusion[i] += exclusion[i - 1];
                }
                if y > 0 {
                    exclusion[i] += exclusion[i - stride];
                }
                if x > 0 && y > 0 {
                    exclusion[i] -= exclusion[i - stride - 1];
                }
            }
        }
        let mut bed = vec![None; SIZE * SIZE];
        let axes = MeshAxes::new(&self, origin + Vec2::splat(0.5 * CELL), SIZE, &mut budget)?;
        for y in 0..SIZE {
            for x in 0..SIZE {
                let i = y * SIZE + x;
                if exclusion[y * stride + x] > 0 {
                    continue;
                }
                let p = origin + (Vec2::new(x as f32, y as f32) + Vec2::splat(0.5)) * CELL;
                bed[i] = self.reference_sample(p, axes.x[x] & axes.y[y], &mut budget).ok()?;
            }
        }
        let controls = ocean_support::controls(&bed);
        log::debug!(
            "ocean support384 build {:?}, terrain {} bytes",
            started.elapsed(),
            self.windows.iter().map(|w| w.heights.len() * 5).sum::<usize>()
        );
        Some(Support {
            origin: origin.to_array(),
            controls,
        })
    }
}
struct Answer {
    epoch: u64,
    support: Option<Arc<Support>>,
}
#[derive(Default)]
pub(super) struct State {
    pub enabled: bool,
    bounds: Option<Vec<SupportBound>>,
    key: Option<Key>,
    epoch: u64,
    pending: Option<crossbeam_channel::Receiver<Answer>>,
    current: Option<Arc<Support>>,
    requested: Option<[f32; 2]>,
    refused: Option<[f32; 2]>,
    retry_at: Option<std::time::Instant>,
    diagnostic: aurora_render::water_state_trace::Support,
}
impl State {
    pub fn observe(&mut self, bounds: Result<Vec<SupportBound>, &'static str>) {
        self.diagnostic.events = 0;
        self.diagnostic.reason = Refusal::Unknown;
        self.diagnostic.reason_hash = 0;
        if let Err(reason) = bounds {
            self.diagnostic.events |= 256;
            self.diagnostic.reason = if reason.contains("deadline") {
                Refusal::MetadataDeadline
            } else {
                Refusal::MetadataOther
            };
            self.diagnostic.reason_hash = aurora_render::water_state_trace::hash(reason.bytes().map(u32::from));
        }
        let bounds = bounds.ok();
        let origins = [self.current.as_ref().map(|s| s.origin), self.requested];
        let relevant = |b: &&SupportBound| {
            origins.iter().all(Option::is_none)
                || origins.iter().flatten().any(|origin| {
                    // The padded bounds can round onto the first or last cell
                    // from just outside the field. Match the worker's raster.
                    let (lo, hi) = b.exclusion_cells();
                    let first = Vec2::from_array(*origin) / CELL;
                    !lo.cmpgt(first + Vec2::splat((SIZE - 1) as f32)).any() && !hi.cmplt(first).any()
                })
        };
        let changed = match (&self.bounds, &bounds) {
            (Some(old), Some(next)) => {
                !coastal_protection::same_support_exclusions(old.iter().filter(relevant), next.iter().filter(relevant))
            }
            (None, None) => false,
            _ => true,
        };
        // Retain fresh complete metadata even for disjoint changes: a future
        // scroll must build from current bounds, not the last relevant subset.
        self.bounds = bounds;
        if changed {
            self.invalidate();
        }
    }
    fn invalidate(&mut self) {
        self.diagnostic.events |= 1;
        self.epoch = self.epoch.wrapping_add(1);
        self.current = None;
        self.requested = None;
        self.refused = None;
        self.retry_at = None;
    }
    pub fn update(&mut self, scene: &Scene, world: &World, eye: Vec2) -> Option<Arc<Support>> {
        let next = key(scene, world);
        if next != self.key {
            self.key = next;
            self.invalidate();
        }
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(a) => {
                    self.pending = None;
                    if a.epoch == self.epoch {
                        if let Some(support) = a.support {
                            self.current = Some(support);
                            self.diagnostic.resident_epoch = a.epoch;
                            self.diagnostic.publication = self.diagnostic.publication.wrapping_add(1);
                            self.diagnostic.events |= 4;
                        } else {
                            // A refused camera scroll can overlap the previous certified field.
                            // Source changes clear it in invalidate(); update checks its eye coverage below.
                            self.refused = self.requested;
                            self.diagnostic.events |= 32;
                            self.diagnostic.reason = Refusal::BuildUnknown;
                        }
                    } else {
                        self.diagnostic.events |= 8;
                    }
                }
                Err(crossbeam_channel::TryRecvError::Disconnected) => {
                    self.pending = None;
                    self.diagnostic.events |= 64;
                    self.diagnostic.reason = Refusal::Disconnected;
                    self.refused = self.requested;
                    self.retry_at = Some(std::time::Instant::now() + std::time::Duration::from_millis(500));
                }
                Err(crossbeam_channel::TryRecvError::Empty) => {}
            }
        }
        if self.pending.is_none() && self.retry_at.is_some_and(|at| std::time::Instant::now() >= at) {
            self.retry_at = None;
            self.requested = None;
            self.refused = None;
        }
        if !eye.is_finite() || self.key.is_none() || self.bounds.is_none() {
            self.diagnostic.returned = false;
            if self.diagnostic.reason == Refusal::Unknown {
                self.diagnostic.reason = Refusal::InvalidSource;
            }
            return None;
        }
        let origin = (eye / 32.).floor() * 32. - Vec2::splat(EXTENT * 0.5);
        if self.pending.is_none() && self.requested != Some(origin.to_array()) && self.refused != Some(origin.to_array()) {
            self.requested = Some(origin.to_array());
            let started = std::time::Instant::now();
            if let Some(src) = Sources::gather(scene, world, origin, self.bounds.as_ref().unwrap().clone()) {
                log::debug!("ocean support snapshot {:?}", started.elapsed());
                let epoch = self.epoch;
                self.diagnostic.pending_epoch = epoch;
                self.diagnostic.pending_epoch_known = true;
                self.diagnostic.events |= 2;
                let (tx, rx) = crossbeam_channel::bounded(1);
                self.pending = Some(rx);
                scene.jobs.run(move || {
                    let support = src.build(origin).map(Arc::new);
                    let _ = tx.send(Answer { epoch, support });
                });
            } else {
                self.refused = Some(origin.to_array());
                self.diagnostic.events |= 16;
                self.diagnostic.reason = Refusal::GatherUnknown;
                // A transient copy deadline must not leave stationary water at
                // baseline forever. Structural/work-cap refusals wait for change.
                if started.elapsed() > std::time::Duration::from_millis(8) {
                    self.retry_at = Some(std::time::Instant::now() + std::time::Duration::from_millis(500));
                }
            }
        }
        let returned = self
            .current
            .as_ref()
            .filter(|s| {
                let p = eye - Vec2::from_array(s.origin);
                p.cmpge(Vec2::splat(272.)).all() && p.cmple(Vec2::splat(EXTENT - 272.)).all()
            })
            .cloned();
        self.diagnostic.returned = returned.is_some();
        if self.current.is_some() && returned.is_none() {
            self.diagnostic.events |= 128;
            if self.diagnostic.reason == Refusal::Unknown {
                self.diagnostic.reason = Refusal::Coverage;
            }
        }
        returned
    }
    pub fn trace(&self) -> aurora_render::water_state_trace::Support {
        let mut s = self.diagnostic;
        s.epoch = self.epoch;
        s.current = self.current.is_some();
        s.resident_epoch_known = s.current && self.diagnostic.publication > 0;
        s.requested_known = self.requested.is_some();
        s.refused = self.refused.is_some();
        s.refused_origin = self.refused.map_or([0; 2], |v| v.map(f32::to_bits));
        s.pending = self.pending.is_some();
        s.pending_epoch_known = s.pending && self.diagnostic.pending_epoch_known;
        s.origin = self.current.as_ref().map_or([0; 2], |v| v.origin.map(f32::to_bits));
        s.requested = self.requested.map_or([0; 2], |v| v.map(f32::to_bits));
        s
    }
}
impl Scene {
    pub(super) fn certify_ocean_support(&mut self, renderer: &aurora_render::Renderer, world: &World) {
        if !self.ocean_support.enabled {
            self.ocean_support.observe(Err("disabled"));
            self.ocean_far_support.observe(Err("disabled"));
            return;
        }
        let scan = coastal_protection::support_bounds(self, world, |id| renderer.records.get(id).copied());
        // One complete scan; both levels retain fresh complete metadata.
        self.ocean_far_support.observe(scan.clone());
        self.ocean_support.observe(scan);
    }
}

#[cfg(test)]
pub(super) fn assert_initial_strip_support(scene: &Scene, world: &World) {
    let (x, y) = world.main_origin().unwrap();
    let sources = || {
        let (meshes, occupied) = scene.ocean_support_coast(world).expect("complete 68-strip publication accepted");
        assert_eq!(meshes.len(), 68);
        Sources {
            windows: Vec::new(),
            meshes,
            occupied,
            global: DVec2::new(x as f64, y as f64),
            bounds: Vec::new(),
        }
    };
    let near = sources()
        .build(Vec2::splat(-256.))
        .expect("initial strips produce fine wave controls");
    let (far, work) = sources().build_far(Vec2::splat(-768.));
    let far = far.expect("initial strips produce far wave controls under the reference query budget");
    assert!(work < 32_000_000);
    // Both reference grids must accept deep water over a real submitted strip
    // and reject unknown empty space past the initial 128 m apron.
    assert_eq!(near.controls[192 * SIZE + 96], [20., 1.]); // (-63,129)
    assert_eq!(near.controls[192 * SIZE + 16], [0.; 2]); // (-223,129)
    assert_eq!(far.controls[112 * aurora_render::ocean_support_far::SIZE + 88], [20., 1.]); // (-60,132)
    assert_eq!(far.controls[112 * aurora_render::ocean_support_far::SIZE + 68], [0.; 2]); // (-220,132)
    eprintln!("68 published coastal meshes: far reference work {work}/32000000");
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn water_ocean_support_failed_scroll_keeps_only_valid_covered_resident() {
        let (world, scene, _, _) = super::super::picking::tests::scene_with_two_objects();
        let support = Arc::new(Support {
            origin: [-384.; 2],
            controls: vec![[20., 1.]; SIZE * SIZE].into(),
        });
        let mut state = State::default();
        state.observe(Ok(vec![]));
        state.key = key(&scene, &world);
        let queue = |state: &mut State, origin, result| {
            let (tx, rx) = crossbeam_channel::bounded(1);
            state.requested = Some(origin);
            state.pending = Some(rx);
            tx.send(Answer {
                epoch: state.epoch,
                support: result,
            })
            .unwrap();
        };
        queue(&mut state, support.origin, Some(support.clone()));
        assert!(state.update(&scene, &world, Vec2::ZERO).is_some());
        state.observe(Ok(vec![]));

        let origin = [-288., -384.];
        let eye = Vec2::new(96., 0.);
        queue(&mut state, origin, None);
        let retained = state.update(&scene, &world, eye).expect("covered original field");
        assert!(Arc::ptr_eq(&retained, &support));
        let trace = state.trace();
        assert_eq!(trace.publication, 1);
        assert_eq!(trace.refused_origin, origin.map(f32::to_bits));
        assert_eq!(trace.reason, Refusal::BuildUnknown);
        assert_eq!(trace.events & (4 | 32), 32);
        // Same snapped request throughout. The old certificate ends at x=112.
        assert!(state.update(&scene, &world, Vec2::new(113., 0.)).is_none());
        assert!(Arc::ptr_eq(&state.update(&scene, &world, eye).unwrap(), &support));
        assert!(state.pending.is_none());
        state.observe(Err("metadata scan deadline"));
        assert!(state.update(&scene, &world, eye).is_none());
        assert!(!state.trace().current);
    }

    #[test]
    fn water_ocean_support_effective_map_current_and_pending() {
        for enabled in [false, true] {
            let (mut world, mut scene, _, _) = super::super::picking::tests::scene_with_two_objects();
            scene.extend_ocean_terrain = enabled;
            let support = Arc::new(Support {
                origin: [-384.; 2],
                controls: vec![[20., 1.]; SIZE * SIZE].into(),
            });
            let mut state = State::default();
            state.observe(Ok(vec![]));
            state.key = key(&scene, &world);
            state.current = Some(support.clone());
            state.requested = Some(support.origin);
            let (tx, rx) = crossbeam_channel::bounded(1);
            state.pending = Some(rx);
            let epoch = state.epoch;
            let (ox, oy) = world.main_origin().unwrap();
            let block = |dx| aurora_net::MapBlock {
                x: (ox / 256 + dx) as u16,
                y: (oy / 256) as u16,
                name: "offline fixture".into(),
                access: 13,
                region_flags: 0,
                water_height: 20,
                agents: 0,
                map_image_id: uuid::Uuid::nil(),
                size_x: 256,
                size_y: 256,
            };
            for blocks in [vec![], vec![block(100)], vec![block(100)], vec![]] {
                world.map.apply_blocks(blocks);
                assert!(Arc::ptr_eq(&state.update(&scene, &world, Vec2::ZERO).unwrap(), &support));
                assert_eq!(state.epoch, epoch);
                assert!(state.pending.is_some());
            }
            tx.send(Answer {
                epoch,
                support: Some(support.clone()),
            })
            .unwrap();
            assert!(state.update(&scene, &world, Vec2::ZERO).is_some());
            assert!(state.pending.is_none());
            let (_tx, rx) = crossbeam_channel::bounded(1);
            state.pending = Some(rx);
            world.map.apply_blocks(vec![block(1)]);
            let result = state.update(&scene, &world, Vec2::ZERO);
            assert_eq!(result.is_none(), enabled);
            assert_eq!(state.epoch != epoch, enabled);
            if enabled {
                let arrived = state.epoch;
                world.map.apply_blocks(vec![block(1)]);
                state.update(&scene, &world, Vec2::ZERO);
                assert_eq!(state.epoch, arrived);
                let mut removed = block(1);
                removed.name.clear();
                removed.access = 255;
                world.map.apply_blocks(vec![removed]);
                state.update(&scene, &world, Vec2::ZERO);
                assert_ne!(state.epoch, arrived);
            }
        }
    }
    #[test]
    #[ignore = "local preserved numeric trajectory required"]
    fn water_ocean_support_actual_camera_lod_causal_replay() {
        use super::super::*;
        let lib = Arc::new(avatar::AvatarLibrary::load());
        let mut world = World::new(lib.clone());
        for event in crate::demo::events() {
            world.apply(event);
        }
        let mut scene = Scene::new(std::path::PathBuf::new(), lib);
        // Headless submission: real ordinary demo prim tessellation, TE records
        // and transforms; only GPU allocations are inert test handles.
        let (_, template, front, _) = picking::tests::scene_with_two_objects();
        let face_template = template.gpu[front].faces[0];
        let mut records = Vec::new();
        scene.gpu.resize_with(world.objects.len(), Default::default);
        for (index, object) in world.objects.iter() {
            if object.pcode != aurora_prim::params::LL_PCODE_VOLUME {
                continue;
            }
            // Linked rigid prims participate; only avatar-owned attachments do not.
            let mut parent = object.parent_id;
            let mut attachment = false;
            for _ in 0..32 {
                if parent == 0 {
                    break;
                }
                let Some((_, p)) = world
                    .objects
                    .iter()
                    .find(|(_, p)| p.key.region == object.key.region && p.key.local_id == parent)
                else {
                    break;
                };
                attachment |= p.is_avatar();
                parent = p.parent_id;
            }
            if attachment {
                continue;
            }
            let mesh = aurora_prim::generate_volume(&object.volume, 2.);
            let (_, min, max) = jobs::volume_to_faces(&mesh);
            let key = GeomKey::Prim {
                hash: index as u64,
                lod: 0,
            };
            let pick_faces = mesh
                .faces
                .iter()
                .map(|f| Some(picking::PickFace::new(f.positions.clone(), f.uvs.clone(), f.indices.clone())))
                .collect();
            scene.geoms.insert(
                key,
                GeomEntry {
                    refs: 1,
                    zero_since: 0,
                    state: GeomState::Ready(Arc::new(GpuGeom {
                        faces: vec![None; mesh.faces.len()],
                        min,
                        max,
                        joint_bounds: vec![],
                        pick_faces,
                    })),
                },
            );
            scene.gpu[index].geom = Some(key);
            let (pos, rot, _) = Scene::object_transform(&world, index, std::time::Instant::now(), 0).unwrap();
            let model = glam::Mat4::from_scale_rotation_translation(object.scale, rot, pos);
            for f in 0..mesh.faces.len() {
                let Some(te) = &object.te else { continue };
                if te.face(f).color[3] < 1. {
                    continue;
                }
                let record = te_record_base(model, te.face(f));
                let mut face = face_template;
                face.record = records.len() as u32;
                face.te_index = f as u8;
                records.push(record);
                scene.gpu[index].faces.push(face);
            }
        }

        let path = std::env::var("AURORA_TEST_CAMERA_REPLAY").expect("preserved trajectory path");
        let frames: Vec<serde_json::Value> = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        // Initial headless record construction used one fixed detail. Rebuild
        // every geometry cache entry using its actual production LOD scale.
        scene.geoms.clear();
        scene.extend_ocean_terrain = true;
        coastal::tests::publish_original_coast(&mut scene, &world);
        let original_key = key(&scene, &world);
        let mut state = State::default();
        let mut far_state = FarState::default();
        let mut baseline_bounds: Option<Vec<SupportBound>> = None;
        let mut baseline_epoch = 0;
        let mut previous_lods = std::collections::BTreeMap::new();
        let mut changes = 0;
        let mut bounds_changes = 0;
        let mut coincident = 0;
        let mut cell_changes = 0;
        let mut build_pairs = 0;
        let scan = |scene: &Scene| coastal_protection::support_bounds(scene, &world, |id| records.get(id as usize).copied()).unwrap();
        let f = |v: &serde_json::Value| f32::from_bits(v.as_u64().unwrap() as u32);
        for frame in &frames {
            assert!(
                key(&scene, &world) == original_key,
                "camera/LOD alone does not alter support source key"
            );
            let eye = Vec3::new(f(&frame["camera"][0]), f(&frame["camera"][1]), f(&frame["camera"][2]));
            let fov = 2. * (1. / f(&frame["proj"][5])).atan();
            let mut changed_objects = Vec::new();
            for (index, object) in world.objects.iter() {
                if scene.gpu[index].faces.is_empty() {
                    continue;
                }
                assert_eq!(object.velocity, Vec3::ZERO, "ordinary rigid source not moving");
                assert_eq!(object.angular_velocity, Vec3::ZERO, "ordinary rigid source not rotating");
                let (pos, _, _) = Scene::object_transform(&world, index, std::time::Instant::now(), 0).unwrap();
                use aurora_prim::params::{LL_PCODE_PATH_CIRCLE, LL_PCODE_PATH_LINE, LL_PCODE_PROFILE_CIRCLE};
                let path = object.volume.path.curve_type & 0xF0;
                let profile = object.volume.profile.curve_type & 0x0F;
                let bias = if path == LL_PCODE_PATH_LINE && profile == LL_PCODE_PROFILE_CIRCLE {
                    Vec3::new(0.6, 0.6, 0.)
                } else if path == LL_PCODE_PATH_CIRCLE {
                    Vec3::splat(0.6)
                } else {
                    Vec3::splat(0.5)
                };
                let lod = lod_for((bias * object.scale).length(), pos.distance(eye), 2., fov);
                if previous_lods.insert(index, lod) == Some(lod) {
                    continue;
                }
                let key = GeomKey::Prim { hash: index as u64, lod };
                scene.geoms.entry(key).or_insert_with(|| {
                    let mesh = aurora_prim::generate_volume(&object.volume, aurora_prim::volume::DETAIL_SCALES[lod as usize]);
                    let (_, min, max) = jobs::volume_to_faces(&mesh);
                    GeomEntry {
                        refs: 1,
                        zero_since: 0,
                        state: GeomState::Ready(Arc::new(GpuGeom {
                            faces: vec![None; mesh.faces.len()],
                            min,
                            max,
                            joint_bounds: vec![],
                            pick_faces: vec![],
                        })),
                    }
                });
                scene.gpu[index].geom = Some(key);
                changed_objects.push((index, object.key.local_id, lod));
            }
            let next = scan(&scene);
            far_state.observe(Ok(next.clone()));
            // Original comparator snapshot, test-local only. Production State
            // must now keep the same certified exclusion through these changes.
            let changed = baseline_bounds.as_ref().is_some_and(|old| old != &next);
            if baseline_bounds
                .as_ref()
                .is_some_and(|old| !coastal_protection::same_support_exclusions(old.iter(), next.iter()))
            {
                cell_changes += 1;
            }

            if changed {
                eprintln!(
                    "BOUND_DIFF packet={} {:?}",
                    frame["packet"],
                    coastal_protection::support_bound_differences(baseline_bounds.as_ref().unwrap(), &next)
                );
            }
            if changed {
                bounds_changes += 1;
                if build_pairs == 0 {
                    let origin = Vec2::splat(-768.);
                    let far_build = |bounds| {
                        Sources::gather_far(&scene, &world, origin, bounds)
                            .unwrap()
                            .build_far(origin)
                            .0
                            .unwrap()
                    };
                    let far_old = far_build(baseline_bounds.as_ref().unwrap().clone());
                    let far_new = far_build(next.clone());
                    assert!(
                        far_old
                            .controls
                            .iter()
                            .zip(far_new.controls.iter())
                            .all(|(a, b)| a.map(f32::to_bits) == b.map(f32::to_bits)),
                        "far controls exactsame2mcells across real LOD bound change"
                    );
                    for origin in [Vec2::splat(-384.), Vec2::new(-416., -352.)] {
                        let build = |bounds| Sources::gather(&scene, &world, origin, bounds).unwrap().build(origin).unwrap();
                        let old_support = build(baseline_bounds.as_ref().unwrap().clone());
                        let next_support = build(next.clone());
                        assert_eq!(old_support.origin, next_support.origin);
                        assert!(
                            old_support
                                .controls
                                .iter()
                                .zip(next_support.controls.iter())
                                .all(|(a, b)| a.map(f32::to_bits) == b.map(f32::to_bits)),
                            "actual terrain/coast support control bits identical across LOD bounds change and scroll"
                        );
                        assert!(next_support.controls.iter().any(|v| v[1] > 0.99), "certified gain remains active");
                        build_pairs += 1;
                    }
                }
            }
            if baseline_bounds.is_none() || changed {
                baseline_epoch += 1;
            }
            baseline_bounds = Some(next.clone());
            state.observe(Ok(next.clone()));
            assert!(
                state.bounds.as_ref().is_some_and(|fresh| fresh == &next),
                "fresh full bounds retained even when equivalent"
            );
            if changed {
                changes += 1;
            }
            let actual = frame["events"].as_u64().unwrap() & 1 != 0;
            if changed && actual {
                coincident += 1;
            }
            if changed {
                eprintln!(
                    "CAUSAL_REPLAY packet={} actual_invalidation={} lod_changes={changed_objects:?}",
                    frame["packet"], actual
                );
            }
            // Equal current/requested origins establish a stable relevance region;
            // no source key mutation, timeout, motion or stale support is injected.
            state.requested = Some([-320., -320.]);
        }
        eprintln!(
            "CAUSAL_REPLAY frames={} bounds_changes={bounds_changes} state_invalidations={changes} same_packet_actual={coincident} exclusion_cell_changes={cell_changes} production_epoch={} baseline_epoch={baseline_epoch}",
            frames.len(),
            state.epoch
        );
        assert_eq!(build_pairs, 2);
        assert_eq!(
            cell_changes, 0,
            "exact original-demo exclusion rectangles stable across camera-selected LODs"
        );
        assert_eq!(
            far_state.test_epoch(),
            1,
            "far exact-cell metadata also remains oneepoch through actualtrajectory"
        );
        assert_eq!(state.epoch, 1, "production preserves one certification across all equal exclusions");
        state.observe(Err("unknown source"));
        assert_eq!(state.epoch, 2, "unknown metadata still invalidates");
        assert!(state.bounds.is_none());
        assert_eq!(
            changes,
            if frames.len() == 1800 { 162 } else { 70 },
            "original comparator reproduces preserved-run LOD churn"
        );
    }

    fn audit_original_far_coverage(scene: &Scene, world: &World, bounds: &[SupportBound]) {
        // Current 768m snapshot at zero contains the whole original256m region.
        // Coast Arcs retain the ACTUAL submitted exact-triangle query authority.
        let src = Sources::gather(scene, world, Vec2::ZERO, bounds.to_vec()).unwrap();
        for eye in [Vec2::new(35., 110.), Vec2::splat(128.), Vec2::new(-199., 129.)] {
            let mut budget = 32_000_000usize;
            let mut count = [0usize; 4]; // known, deep, unknown, authored exclusion
            let mut ring = [[0usize; 2]; 3];
            let mut exhausted = false;
            'rows: for y in -332..=332 {
                for x in -332..=332 {
                    let p = (eye / 2.).floor() * 2. + Vec2::new(x as f32 * 2. + 1., y as f32 * 2. + 1.);
                    let r = p.distance(eye);
                    if r > 664. {
                        continue;
                    }
                    if budget < 1 {
                        exhausted = true;
                        break 'rows;
                    }
                    let global = src.global + p.as_dvec2();
                    let c = (p / CELL).floor();
                    let excluded = src.bounds.iter().any(|b| {
                        let (lo, hi) = b.exclusion_cells();
                        c.cmpge(lo).all() && c.cmple(hi).all()
                    });
                    let mut bed = None;
                    if excluded {
                        count[3] += 1;
                    } else {
                        budget = budget.checked_sub(src.windows.len()).unwrap();
                        let mut windows = src.windows.iter().filter(|w| w.contains(p));
                        if let Some(w) = windows.next() {
                            if windows.next().is_none() {
                                bed = w.sample(p);
                            }
                        } else {
                            budget = budget.checked_sub(src.occupied.len()).unwrap();
                            if !src.occupied.iter().any(|r| r.contains(global)) {
                                for m in &src.meshes {
                                    let (ox, oy) = aurora_net::handle_to_origin(m.handle);
                                    let local = (global - DVec2::new(ox as f64, oy as f64)).as_vec2();
                                    if budget == 0 {
                                        exhausted = true;
                                        break 'rows;
                                    }
                                    budget -= 1;
                                    if let Some(h) = m.sample_budgeted(local, &mut budget) {
                                        bed = Some([h, m.water]);
                                        break;
                                    }
                                    if budget == 0 {
                                        exhausted = true;
                                        break 'rows;
                                    }
                                }
                            }
                        }
                    }
                    let deep = bed.is_some_and(|[h, p]| h.is_finite() && p.is_finite() && p - h >= 10.);
                    count[if bed.is_some() { 0 } else { 2 }] += 1;
                    count[1] += usize::from(deep);
                    for (i, (a, b)) in [(256., 400.), (400., 640.), (640., 664.)].into_iter().enumerate() {
                        if r >= a && r < b {
                            ring[i][0] += 1;
                            ring[i][1] += usize::from(deep);
                        }
                    }
                }
            }
            eprintln!(
                "FAR_ORIGINAL eye={eye:?} meshes={} counts={count:?} rings256_400_640_664={ring:?} query_work={} exhausted={exhausted}",
                src.meshes.len(),
                32_000_000 - budget
            );
            assert!(!exhausted, "actual original coast must complete under unchanged query cap");
            assert!(ring[0][1] > ring[0][0] / 2, "actual generated seabed reaches400m");
            assert!(ring[1][1] > ring[1][0] / 2, "actual generated seabed reaches640m");
        }
        audit_original_far_reference(scene, world, bounds);
        far_state::tests::original_async(scene, world, bounds);
    }
    fn audit_original_far_reference(scene: &Scene, world: &World, bounds: &[SupportBound]) {
        use aurora_render::ocean_support_far as far;
        for eye in [Vec2::new(35., 110.), Vec2::splat(128.), Vec2::new(-199., 129.)] {
            let origin = (eye / far::SNAP + Vec2::splat(0.5)).floor() * far::SNAP - Vec2::splat(far::EXTENT * 0.5);
            let src = Sources::gather_far(scene, world, origin, bounds.to_vec())
                .expect("original demo far immutable snapshot within unchanged8ms/16MiB caps");
            let bytes = src
                .windows
                .iter()
                .map(|w| w.heights.capacity() * 4 + w.valid.capacity())
                .sum::<usize>();
            let start = std::time::Instant::now();
            let (result, work) = src.build_far(origin);
            let budget = 32_000_000 - work;
            eprintln!(
                "FAR_REFERENCE eye={eye:?} snapshot_bytes={bytes} query_work={} result={:?} duration={:?}",
                32_000_000 - budget,
                result.as_ref().map(|f| f.ledger),
                start.elapsed()
            );
            let field = result.expect("complete bounded reference certificate under unchanged32M work cap");
            let mut ring = [[0usize; 2]; 2];
            for y in 0..far::SIZE {
                for x in 0..far::SIZE {
                    let p = origin + (Vec2::new(x as f32, y as f32) + Vec2::splat(0.5)) * far::CELL;
                    let r = p.distance(eye);
                    for (i, (a, b)) in [(256., 400.), (400., 640.)].into_iter().enumerate() {
                        if r >= a && r < b {
                            ring[i][0] += 1;
                            ring[i][1] += usize::from(field.controls[y * far::SIZE + x][1] > 0.);
                        }
                    }
                }
            }
            eprintln!("FAR_REFERENCE_POSITIVE eye={eye:?} rings={ring:?}");
            assert!(ring.iter().all(|r| r[1] > r[0] / 2));
        }
    }
    #[test]
    fn water_ocean_support_original_demo_publication() {
        use super::super::*;
        let lib = Arc::new(avatar::AvatarLibrary::load());
        let mut world = World::new(lib.clone());
        for event in crate::demo::events() {
            world.apply(event);
        }
        let mut scene = Scene::new(std::path::PathBuf::new(), lib);
        // Headless submission: real ordinary demo prim tessellation, TE records
        // and transforms; only GPU allocations are inert test handles.
        let (_, template, front, _) = picking::tests::scene_with_two_objects();
        let face_template = template.gpu[front].faces[0];
        let mut records = Vec::new();
        scene.gpu.resize_with(world.objects.len(), Default::default);
        for (index, object) in world.objects.iter() {
            if object.pcode != aurora_prim::params::LL_PCODE_VOLUME {
                continue;
            }
            // Linked rigid prims participate; only avatar-owned attachments do not.
            let mut parent = object.parent_id;
            let mut attachment = false;
            for _ in 0..32 {
                if parent == 0 {
                    break;
                }
                let Some((_, p)) = world
                    .objects
                    .iter()
                    .find(|(_, p)| p.key.region == object.key.region && p.key.local_id == parent)
                else {
                    break;
                };
                attachment |= p.is_avatar();
                parent = p.parent_id;
            }
            if attachment {
                continue;
            }
            let mesh = aurora_prim::generate_volume(&object.volume, 2.);
            let (_, min, max) = jobs::volume_to_faces(&mesh);
            let key = GeomKey::Prim {
                hash: index as u64,
                lod: 0,
            };
            let pick_faces = mesh
                .faces
                .iter()
                .map(|f| Some(picking::PickFace::new(f.positions.clone(), f.uvs.clone(), f.indices.clone())))
                .collect();
            scene.geoms.insert(
                key,
                GeomEntry {
                    refs: 1,
                    zero_since: 0,
                    state: GeomState::Ready(Arc::new(GpuGeom {
                        faces: vec![None; mesh.faces.len()],
                        min,
                        max,
                        joint_bounds: vec![],
                        pick_faces,
                    })),
                },
            );
            scene.gpu[index].geom = Some(key);
            let (pos, rot, _) = Scene::object_transform(&world, index, std::time::Instant::now(), 0).unwrap();
            let model = glam::Mat4::from_scale_rotation_translation(object.scale, rot, pos);
            for f in 0..mesh.faces.len() {
                let Some(te) = &object.te else { continue };
                if te.face(f).color[3] < 1. {
                    continue;
                }
                let record = te_record_base(model, te.face(f));
                let mut face = face_template;
                face.record = records.len() as u32;
                face.te_index = f as u8;
                records.push(record);
                scene.gpu[index].faces.push(face);
            }
        }
        scene.extend_ocean_terrain = true;
        coastal::tests::publish_original_coast(&mut scene, &world);
        let occupied = scene.coast.effective_footprints(&world).unwrap();
        let (gx, gy) = world.main_origin().unwrap();
        let coast_scan = coastal_protection::gather(&scene, &world, &occupied, DVec2::new(gx as f64, gy as f64), f64::INFINITY, |id| {
            records.get(id as usize).copied()
        })
        .unwrap();
        assert!(coast_scan.is_empty(), "ordinary authored objects are contained in received land");
        let scan = || coastal_protection::support_bounds(&scene, &world, |id| records.get(id as usize).copied());
        let started = std::time::Instant::now();
        let bounds = scan();
        eprintln!(
            "original demo scanner {:?}, records={}, result={:?}",
            started.elapsed(),
            records.len(),
            bounds.as_ref().map(Vec::len)
        );
        let bounds = bounds.unwrap();
        assert!(!bounds.is_empty());
        // Architecture gate: query actual immutable original-demo sources, not
        // an inferred deep-water default or the coast AABB.
        audit_original_far_coverage(&scene, &world, &bounds);
        let eye = Vec2::new(35., 110.);
        let origin = (eye / 32.).floor() * 32. - Vec2::splat(EXTENT * 0.5);
        let started = std::time::Instant::now();
        let captured = Sources::gather(&scene, &world, origin, bounds.clone());
        eprintln!("original demo capture {:?}, refused={}", started.elapsed(), captured.is_none());
        assert!(captured.is_some(), "production 8ms capture budget");
        let mut state = State::default();
        state.observe(Ok(bounds));
        let publish = |state: &mut State, eye| {
            let start = std::time::Instant::now();
            loop {
                if let Some(s) = state.update(&scene, &world, eye) {
                    let desired = ((eye / 32.).floor() * 32. - Vec2::splat(EXTENT * 0.5)).to_array();
                    if s.origin == desired {
                        break s;
                    }
                }
                assert!(state.refused.is_none(), "ordinary demo source/worker refused");
                assert!(start.elapsed() < std::time::Duration::from_secs(5));
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };
        let a = publish(&mut state, eye);
        let full = a.controls.iter().filter(|c| c[1] == 1.).count();
        eprintln!("original demo published full controls={full}/{}", SIZE * SIZE);
        assert!(full > SIZE * SIZE / 4);
        let offshore = Vec2::new(-199., 129.);
        let cell = ((offshore - Vec2::from_array(a.origin)) / CELL).floor();
        assert_eq!(
            a.controls[cell.y as usize * SIZE + cell.x as usize][1],
            1.,
            "full offshore gain on original coast"
        );
        let epoch = state.epoch;
        for _ in 0..20 {
            state.observe(scan());
            assert!(Arc::ptr_eq(&state.update(&scene, &world, eye).unwrap(), &a));
            assert_eq!(state.epoch, epoch);
        }
        let b = publish(&mut state, eye + Vec2::new(32., 0.));
        assert_eq!(state.epoch, epoch);
        for y in 20..SIZE - 20 {
            for x in 36..SIZE - 20 {
                assert_eq!(a.controls[y * SIZE + x], b.controls[y * SIZE + x - 16]);
            }
        }
        scene.ocean_support = state;
        for quality in 0..4 {
            scene.update_water_effects(
                &world,
                (eye + Vec2::new(32., 0.)).extend(27.),
                eye + Vec2::new(32., 0.),
                0.,
                aurora_render::WaterEffects {
                    enabled: true,
                    experimental_ocean: true,
                    quality,
                    ..Default::default()
                },
            );
            assert!(Arc::ptr_eq(scene.lists.water_ground.ocean_support.as_ref().unwrap(), &b));
            assert_eq!(scene.ocean_support.epoch, epoch);
        }
    }
    #[test]
    fn water_ocean_support_clipped_4096_window_preserves_bilinear_validity_and_budget() {
        let mut hm = Heightmap::new(4096, 4096);
        hm.patch_received.fill(true);
        for y in 1023..1795 {
            for x in 1023..1795 {
                hm.heights[y * 4096 + x] = (x as f32 * 0.003) + (y as f32 * 0.007);
            }
        }
        let origin = Vec2::splat(1024.);
        let mut budget = MAX_TERRAIN_BYTES;
        let start = std::time::Instant::now();
        let window = Window::copy(&hm, Vec2::ZERO, origin, 20., &mut budget).unwrap();
        eprintln!("clipped4096 snapshot {:?}, {} bytes", start.elapsed(), MAX_TERRAIN_BYTES - budget);
        assert!(MAX_TERRAIN_BYTES - budget < 3_000_000);
        assert_eq!(window.heights.len(), 771 * 771);
        for p in [origin + Vec2::new(0.25, 0.75), origin + Vec2::new(767.875, 2.125)] {
            assert_eq!(window.sample(p).unwrap()[0], hm.sample(p.x, p.y));
        }
        let mut tiny = 100;
        assert!(Window::copy(&hm, Vec2::ZERO, origin, 20., &mut tiny).is_none());
        hm.patch_received[(1024 / 16) * hm.patches_x as usize + 1024 / 16] = false;
        let mut budget = MAX_TERRAIN_BYTES;
        let window = Window::copy(&hm, Vec2::ZERO, origin, 20., &mut budget).unwrap();
        assert!(window.sample(origin + Vec2::splat(0.5)).is_none());
    }
    #[test]
    fn water_ocean_support_far_only_exclusions_do_not_invalidate_near() {
        let (world, scene, _, _) = super::super::picking::tests::scene_with_two_objects();
        let mut record = super::super::SurfaceGpu::default().record(glam::Vec3::ZERO);
        record.model = glam::Mat4::IDENTITY.to_cols_array_2d();
        let mut old = coastal_protection::support_bounds(&scene, &world, |_| Some(record)).unwrap();
        old[0].min = glam::DVec3::new(500., 0., 0.);
        old[0].max = glam::DVec3::new(502., 2., 2.);
        let mut near = State {
            current: Some(Arc::new(Support {
                origin: [-384.; 2],
                controls: vec![[20., 1.]; SIZE * SIZE].into(),
            })),
            bounds: Some(old.clone()),
            ..Default::default()
        };
        let epoch = near.epoch;
        // Compare exactly the raw query domain, including the24m reference
        // halo and two extra metres for reference contributors/rounding.
        let far_relevant = |b: &&SupportBound| {
            let lo = glam::DVec2::splat(-768. - 26.);
            let hi = glam::DVec2::splat(768. + 26.);
            !b.min.truncate().cmpgt(hi).any() && !b.max.truncate().cmplt(lo).any()
        };
        let mut equivalent = old.clone();
        equivalent[0].max.x += 0.01;
        assert!(coastal_protection::same_support_exclusions(
            old.iter().filter(far_relevant),
            equivalent.iter().filter(far_relevant)
        ));
        let mut changed = old.clone();
        changed[0].max.x += 4.;
        assert!(!coastal_protection::same_support_exclusions(
            old.iter().filter(far_relevant),
            changed.iter().filter(far_relevant)
        ));
        near.observe(Ok(changed.clone()));
        assert_eq!(near.epoch, epoch, "far-only changed cells must leave fine epoch/resident alone");
        assert!(near.current.is_some());
        assert!(
            near.bounds.is_some_and(|b| b == changed),
            "future fine scroll sees fresh complete metadata"
        );
        assert!(!coastal_protection::same_support_exclusions(
            old.iter().filter(far_relevant),
            [].iter()
        ));
    }
    #[test]
    fn water_ocean_support_far_snapshot_complete_and_hard_budget() {
        use aurora_render::ocean_support_far as far;
        let mut hm = Heightmap::new(4096, 4096);
        hm.patch_received.fill(true);
        let origin = Vec2::splat(1024.);
        let mut budget = MAX_TERRAIN_BYTES;
        let a = Window::copy(&hm, Vec2::ZERO, origin, 20., &mut budget).unwrap();
        let mut budget = MAX_TERRAIN_BYTES;
        let b = Window::copy_extent(&hm, Vec2::ZERO, origin, EXTENT, 20., &mut budget).unwrap();
        assert_eq!(a.heights, b.heights);
        assert_eq!(a.valid, b.valid);
        let mut budget = MAX_TERRAIN_BYTES;
        let start = origin - Vec2::splat(far::HALO);
        let extent = far::EXTENT + 2. * far::HALO;
        let w = Window::copy_extent(&hm, Vec2::ZERO, start, extent, 20., &mut budget).unwrap();
        assert_eq!(w.heights.len(), 1587 * 1587);
        assert_eq!(MAX_TERRAIN_BYTES - budget, 1587 * 1587 * 5);
        // A second overlapping full snapshot must refuse, never raise16MiB.
        assert!(Window::copy_extent(&hm, Vec2::ZERO, start, extent, 20., &mut budget).is_none());
        eprintln!("FAR_SNAPSHOT ledger={} remaining={budget}", MAX_TERRAIN_BYTES - budget);
        let p = origin + Vec2::splat(5.);
        hm.patch_received[(p.y as usize / 16) * hm.patches_x as usize + p.x as usize / 16] = false;
        let mut budget = MAX_TERRAIN_BYTES;
        let w = Window::copy_extent(&hm, Vec2::ZERO, start, extent, 20., &mut budget).unwrap();
        assert!(w.sample(p).is_none(), "received validity cannot be inferred by far stride");
    }
    #[test]
    fn water_ocean_support_lod_pending_equivalence_and_real_change_epochs() {
        let (world, scene, _, _) = super::super::picking::tests::scene_with_two_objects();
        let mut record = super::super::SurfaceGpu::default().record(glam::Vec3::ZERO);
        record.model = glam::Mat4::IDENTITY.to_cols_array_2d();
        let old = coastal_protection::support_bounds(&scene, &world, |_| Some(record)).unwrap();
        let mut state = State::default();
        state.observe(Ok(old.clone()));
        state.key = key(&scene, &world);
        let epoch = state.epoch;
        let resident = Arc::new(Support {
            origin: [-384.; 2],
            controls: vec![[20., 1.]; SIZE * SIZE].into(),
        });
        state.current = Some(resident.clone());
        state.requested = Some(resident.origin);
        let (tx, rx) = crossbeam_channel::bounded(1);
        state.pending = Some(rx);
        let mut equivalent = old.clone();
        equivalent[0].max.z += 0.01;
        state.observe(Ok(equivalent.clone()));
        assert_eq!(state.epoch, epoch);
        assert!(Arc::ptr_eq(state.current.as_ref().unwrap(), &resident));
        assert!(state.bounds.as_ref().is_some_and(|b| b == &equivalent));
        tx.send(Answer {
            epoch,
            support: Some(resident.clone()),
        })
        .unwrap();
        assert!(Arc::ptr_eq(&state.update(&scene, &world, Vec2::ZERO).unwrap(), &resident));
        let (tx, rx) = crossbeam_channel::bounded(1);
        state.pending = Some(rx);
        let mut changed = equivalent;
        changed[0].max.x += 4.;
        state.observe(Ok(changed));
        assert_eq!(state.epoch, epoch + 1);
        assert!(state.current.is_none());
        tx.send(Answer {
            epoch,
            support: Some(resident),
        })
        .unwrap();
        assert!(state.update(&scene, &world, Vec2::ZERO).is_none());
        assert_ne!(state.trace().events & 8, 0, "stale old-cell answer rejected");
        state.observe(Err("unknown metadata"));
        assert!(state.bounds.is_none());
    }
    #[test]
    fn water_ocean_support_state_rejects_stale_and_disconnect_and_keeps_stable_certification() {
        let mut state = State::default();
        state.observe(Ok(vec![]));
        let epoch = state.epoch;
        state.observe(Ok(vec![]));
        assert_eq!(state.epoch, epoch);
        state.current = Some(Arc::new(Support {
            origin: [-384.; 2],
            controls: vec![[20., 1.]; SIZE * SIZE].into(),
        }));
        state.observe(Err("metadata refused"));
        assert!(state.current.is_none());
        assert_ne!(state.epoch, epoch);
        let epoch = state.epoch;
        state.observe(Err("metadata refused"));
        assert_eq!(state.epoch, epoch);
        // A stable refusal is not an in-flight request, and a later successful
        // certification explicitly rearms building.
        assert!(state.pending.is_none());
        state.observe(Ok(vec![]));
        assert_ne!(state.epoch, epoch);
    }
    #[test]
    fn water_ocean_support_receiver_epochs_terrain_arrival_disconnect_and_teleport() {
        let (mut world, scene, _, _) = super::super::picking::tests::scene_with_two_objects();
        let origin = [-384.; 2];
        let support = Arc::new(Support {
            origin,
            controls: vec![[20., 1.]; SIZE * SIZE].into(),
        });
        let mut state = State::default();
        state.observe(Ok(vec![]));
        state.key = key(&scene, &world);
        state.requested = Some(origin);
        let (tx, rx) = crossbeam_channel::bounded(1);
        state.pending = Some(rx);
        tx.send(Answer {
            epoch: state.epoch.wrapping_sub(1),
            support: Some(support.clone()),
        })
        .unwrap();
        assert!(state.update(&scene, &world, Vec2::ZERO).is_none());
        assert!(state.pending.is_none());
        let (tx, rx) = crossbeam_channel::bounded(1);
        state.pending = Some(rx);
        tx.send(Answer {
            epoch: state.epoch,
            support: Some(support.clone()),
        })
        .unwrap();
        assert!(Arc::ptr_eq(&state.update(&scene, &world, Vec2::ZERO).unwrap(), &support));
        let (_tx, rx) = crossbeam_channel::bounded(1);
        state.pending = Some(rx);
        assert!(Arc::ptr_eq(
            &state.update(&scene, &world, Vec2::new(32.01, -0.01)).unwrap(),
            &support
        ));
        assert!(
            state.update(&scene, &world, Vec2::splat(2000.)).is_none(),
            "teleport outside guard must not publish unknown support"
        );
        world.regions.values_mut().next().unwrap().terrain_revision += 1;
        assert!(
            state.update(&scene, &world, Vec2::ZERO).is_none(),
            "terrain invalidates positive support while worker pending"
        );
        assert!(state.current.is_none());
        let (tx, rx) = crossbeam_channel::bounded::<Answer>(1);
        drop(tx);
        state.pending = Some(rx);
        state.requested = Some(origin);
        assert!(state.update(&scene, &world, Vec2::ZERO).is_none());
        assert!(state.pending.is_none());
        assert_eq!(state.refused, Some(origin));
        assert!(state.retry_at.is_some());
        state.retry_at = Some(std::time::Instant::now() - std::time::Duration::from_secs(1));
        state.bounds = None;
        assert!(state.update(&scene, &world, Vec2::ZERO).is_none());
        assert!(state.refused.is_none() && state.requested.is_none() && state.retry_at.is_none());
        let before = state.epoch;
        world.map.footprint_generation += 1;
        state.observe(Err("source unavailable"));
        assert!(state.update(&scene, &world, Vec2::ZERO).is_none());
        assert_eq!(state.epoch, before, "an empty reply is not a changed source");
    }
    #[test]
    fn water_ocean_support_ready_sculpt_placeholder_excludes_only_its_displayed_footprint() {
        use super::super::{GeomKey, SurfaceGpu, picking::tests::scene_with_two_objects};
        use aurora_render::ocean_support_far as far;
        use glam::{Mat4, Quat, Vec3};
        let (world, mut scene, front, back) = scene_with_two_objects();
        let original = scene.gpu[front].geom.unwrap();
        let placeholder = GeomKey::SculptPlaceholder { hash: 0, lod: 0 };
        let drawn = scene.geoms.remove(&original).unwrap();
        scene.geoms.insert(placeholder, drawn);
        scene.gpu[front].geom = Some(placeholder);
        scene.gpu[back].faces.clear();
        let scan = |s: &Scene, x| {
            let mut r = SurfaceGpu::default().record(Vec3::ZERO);
            r.model =
                Mat4::from_scale_rotation_translation(Vec3::new(64., 32., 1.), Quat::IDENTITY, Vec3::new(x, 128., 900.)).to_cols_array_2d();
            coastal_protection::support_bounds(s, &world, |_| Some(r))
        };
        let bounds = scan(&scene, 0.).unwrap();
        assert_eq!(bounds.len(), 1);
        assert!(bounds[0].min.x < 0. && bounds[0].max.x > 32.);
        let mut hm = Heightmap::new(256, 256);
        hm.heights.fill(0.);
        hm.patch_received.fill(true);
        let sources = || {
            let mut budget = MAX_TERRAIN_BYTES;
            Sources {
                windows: vec![Window::copy(&hm, Vec2::ZERO, Vec2::ZERO, 20., &mut budget).unwrap()],
                global: DVec2::ZERO,
                meshes: Vec::new(),
                occupied: Vec::new(),
                bounds: bounds.clone(),
            }
        };
        // Both workers crop the box at their resident extent and reject its
        // neighborhood. The height of the displayed object cannot certify bed.
        let near = sources().build(Vec2::ZERO).unwrap();
        assert_eq!(near.controls[64 * SIZE + 12], [0.; 2]);
        assert_eq!(near.controls[64 * SIZE + 64], [20., 1.]);
        let far = sources().build_far(Vec2::ZERO).0.unwrap();
        assert_eq!(far.controls[16 * far::SIZE + 4], [0.; 2]);
        assert_eq!(far.controls[16 * far::SIZE + 16], [20., 1.]);
        let mut state = State::default();
        state.observe(scan(&scene, -40.));
        state.current = Some(Arc::new(near));
        let epoch = state.epoch;
        // Its raw box ends at -0.5 m, but rounds onto the first support cell.
        state.observe(scan(&scene, -32.5));
        assert!(state.current.is_none() && state.epoch != epoch);
        assert!(matches!(scan(&scene, f32::NAN), Err("invalid drawn model")));
        scene.geoms.remove(&placeholder);
        assert!(matches!(scan(&scene, 0.), Err("opaque geometry not ready")));
    }
    #[test]
    fn water_ocean_support_disjoint_motion_keeps_current_but_arrival_invalidates() {
        let (world, scene, _, _) = super::super::picking::tests::scene_with_two_objects();
        let scan = |x| {
            let mut record = super::super::SurfaceGpu::default().record(glam::Vec3::ZERO);
            record.model = glam::Mat4::from_translation(glam::Vec3::new(x, 0., 0.)).to_cols_array_2d();
            coastal_protection::support_bounds(&scene, &world, |_| Some(record))
        };
        let mut state = State::default();
        state.observe(scan(1000.));
        state.current = Some(Arc::new(Support {
            origin: [-384.; 2],
            controls: vec![[20., 1.]; SIZE * SIZE].into(),
        }));
        let epoch = state.epoch;
        state.observe(scan(1200.));
        assert_eq!(state.epoch, epoch);
        assert!(state.current.is_some());
        state.observe(scan(0.));
        assert_ne!(state.epoch, epoch);
        assert!(state.current.is_none());
    }
    #[test]
    fn water_ocean_support_pipeline_certifies_after_alpha_coast_before_water_publish() {
        let sync = include_str!("mod.rs");
        let alpha = sync.find("self.textures.take_alpha_changes(&mut changed)").unwrap();
        let coast = sync[alpha..].find("self.sync_coast(renderer, world, view.eye)").unwrap() + alpha;
        let cert = sync[coast..].find("self.certify_ocean_support(renderer, world)").unwrap() + coast;
        assert!(alpha < coast && coast < cert);
        let update = include_str!("water_effects.rs");
        assert!(update.contains("self.lists.water_ground.ocean_support"));
    }
    #[test]
    fn water_ocean_support_exact_coast_worker_bounded_build() {
        let meshes = super::super::coastal::tests::mesh_fixture()
            .into_iter()
            .map(Arc::new)
            .collect::<Vec<_>>();
        let ledger = meshes.iter().map(|m| m.cpu_ledger()).sum::<usize>();
        assert!(ledger <= 32 * 1024 * 1024);
        let started = std::time::Instant::now();
        let support = Sources {
            windows: vec![],
            meshes,
            occupied: vec![],
            global: DVec2::ZERO,
            bounds: vec![],
        }
        .build(Vec2::splat(-384.))
        .expect("bounded exact coast worker completes");
        eprintln!(
            "384-square exact coast worker {:?}, shared mesh ledger {} bytes",
            started.elapsed(),
            ledger
        );
        assert!(support.controls.iter().filter(|p| p[1] > 0.99).count() > SIZE * SIZE / 2);
    }
    #[test]
    fn water_ocean_support_nonuniform_unknown_and_authored_overlap_is_identical() {
        let (world, scene, _, _) = super::super::picking::tests::scene_with_two_objects();
        let mut record = super::super::SurfaceGpu::default().record(glam::Vec3::ZERO);
        record.model = glam::Mat4::IDENTITY.to_cols_array_2d();
        let bounds = coastal_protection::support_bounds(&scene, &world, |_| Some(record)).unwrap();
        let mut hm = Heightmap::new(2048, 2048);
        hm.patch_received.fill(true);
        for y in 600..1450 {
            for x in 600..1450 {
                hm.heights[y * 2048 + x] = 12. + (x as f32 - 1024.) * 0.01;
            }
        }
        hm.patch_received[64 * 128 + 70] = false;
        let build = |origin| {
            let mut remaining = MAX_TERRAIN_BYTES;
            Sources {
                windows: vec![Window::copy(&hm, Vec2::splat(-1024.), origin, 20., &mut remaining).unwrap()],
                meshes: vec![],
                occupied: vec![],
                global: DVec2::ZERO,
                bounds: bounds.clone(),
            }
            .build(origin)
            .unwrap()
        };
        let a = build(Vec2::splat(-384.));
        let b = build(Vec2::new(-416., -352.));
        let mut partial = 0;
        let mut zero = 0;
        for y in 40..330 {
            for x in 40..330 {
                let av = a.controls[y * SIZE + x];
                assert_eq!(av, b.controls[(y - 16) * SIZE + x + 16]);
                partial += usize::from(av[1] > 0. && av[1] < 1.);
                zero += usize::from(av[1] == 0.);
            }
        }
        assert!(partial > 0 && zero > 0);
        assert_eq!(
            a.controls[192 * SIZE + 192][1],
            0.,
            "authored bounds exclude rather than invent bed"
        );
    }
    #[test]
    fn water_ocean_support_worker_fixed_world_overlap_negative_snaps() {
        fn build(origin: Vec2) -> Support {
            let mut hm = Heightmap::new(2048, 2048);
            hm.patch_received.fill(true);
            hm.heights.fill(0.);
            let mut remaining = MAX_TERRAIN_BYTES;
            let windows = vec![Window::copy(&hm, Vec2::splat(-1024.), origin, 20., &mut remaining).unwrap()];
            Sources {
                windows,
                meshes: vec![],
                occupied: vec![],
                global: DVec2::ZERO,
                bounds: vec![],
            }
            .build(origin)
            .unwrap()
        }
        let start = std::time::Instant::now();
        let a = build(Vec2::splat(-384.));
        let b = build(Vec2::new(-416., -352.));
        eprintln!("two bounded support snapshot/build fixtures {:?}", start.elapsed());
        for y in 40..330 {
            for x in 40..330 {
                assert_eq!(a.controls[y * SIZE + x], b.controls[(y - 16) * SIZE + x + 16]);
                assert_eq!(a.controls[y * SIZE + x], [20., 1.]);
            }
        }
    }
}

// Characterization, not a fix or attribution to the user's video: one transient
// certification refusal clears the whole extra-height atlas until republished.
#[cfg(test)]
#[test]
fn water_postmatched_support_transient_refusal_pulse() {
    let (world, scene, _, _) = super::picking::tests::scene_with_two_objects();
    let support = Arc::new(Support {
        origin: [-384.; 2],
        controls: vec![[20., 1.]; SIZE * SIZE].into(),
    });
    let mut state = State::default();
    state.observe(Ok(vec![]));
    state.key = key(&scene, &world);
    state.current = Some(support.clone());
    state.requested = Some(support.origin);
    let (old_tx, rx) = crossbeam_channel::bounded(1);
    state.pending = Some(rx);
    let old_epoch = state.epoch;
    let mut published = vec![state.update(&scene, &world, Vec2::ZERO).is_some()];
    // This actual error is reachable via the 2ms wall-clock metadata deadline.
    // Camera/world/bounds remain unchanged throughout this protocol trace.
    state.observe(Err("metadata scan deadline"));
    assert_ne!(state.epoch, old_epoch);
    old_tx
        .send(Answer {
            epoch: old_epoch,
            support: Some(support.clone()),
        })
        .unwrap();
    published.push(state.update(&scene, &world, Vec2::ZERO).is_some());
    state.observe(Ok(vec![]));
    let (tx, rx) = crossbeam_channel::bounded(1);
    state.pending = Some(rx);
    state.requested = Some(support.origin);
    published.push(state.update(&scene, &world, Vec2::ZERO).is_some());
    tx.send(Answer {
        epoch: state.epoch,
        support: Some(support),
    })
    .unwrap();
    published.push(state.update(&scene, &world, Vec2::ZERO).is_some());
    assert_eq!(published, [true, false, false, true]);
    eprintln!(
        "POSTMATCHED certification published={published:?}; fixed world/camera/time, injected metadata deadline; stale answer rejected; recovery republishes. This proves reachability, NOT observed runtime trigger."
    );
}

#[cfg(test)]
#[test]
fn water_state_trace_actual_source_deadline_publication_and_app_metadata() {
    let (world, mut scene, _, _) = super::picking::tests::scene_with_two_objects();
    let support = Arc::new(Support {
        origin: [-384.; 2],
        controls: vec![[20., 1.]; SIZE * SIZE].into(),
    });
    let mut owned = std::mem::take(&mut scene.ocean_support);
    let state = &mut owned;
    state.observe(Ok(vec![]));
    state.key = key(&scene, &world);
    let initial = state.epoch;
    let (tx, rx) = crossbeam_channel::bounded(1);
    state.pending = Some(rx);
    state.requested = Some(support.origin);
    tx.send(Answer {
        epoch: initial,
        support: Some(support.clone()),
    })
    .unwrap();
    assert!(state.update(&scene, &world, Vec2::ZERO).is_some());
    let live = state.trace();
    assert!(live.current && live.returned && live.resident_epoch_known);
    assert_eq!(live.resident_epoch, initial);
    assert_eq!(live.publication, 1);
    let (tx, rx) = crossbeam_channel::bounded(1);
    state.pending = Some(rx);
    state.observe(Err("metadata scan deadline"));
    tx.send(Answer {
        epoch: initial,
        support: Some(support.clone()),
    })
    .unwrap();
    assert!(state.update(&scene, &world, Vec2::ZERO).is_none());
    let refused = state.trace();
    assert_eq!(refused.reason, Refusal::MetadataDeadline);
    assert_ne!(refused.reason_hash, 0);
    assert_ne!(refused.events & 8, 0);
    assert!(!refused.current);
    assert_eq!(refused.publication, 1);
    state.observe(Ok(vec![]));
    let current = state.epoch;
    let (tx, rx) = crossbeam_channel::bounded(1);
    state.pending = Some(rx);
    state.requested = Some(support.origin);
    tx.send(Answer {
        epoch: current,
        support: Some(support),
    })
    .unwrap();
    assert!(state.update(&scene, &world, Vec2::ZERO).is_some());
    let recovered = state.trace();
    assert_eq!(recovered.publication, 2);
    assert_eq!(recovered.resident_epoch, current);
    assert_eq!(recovered.reason, Refusal::Unknown);
    scene.ocean_support = owned;
    let input = scene.water_state_trace(42);
    assert_eq!(input.producer, 42);
    assert_eq!(input.support, recovered);
    assert!(!input.mesh.resident);
    let record = aurora_render::water_state_trace::Record {
        input: Some(input),
        packet: 7,
        ..Default::default()
    };
    let json = aurora_render::water_state_trace::JsonRecord(&record).to_string();
    let value: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(value["packet"], 7);
    assert_eq!(value["producer"], 42);
    assert_eq!(value["support"]["publication"], 2);
    assert_eq!(value["upload_present"], false);
}

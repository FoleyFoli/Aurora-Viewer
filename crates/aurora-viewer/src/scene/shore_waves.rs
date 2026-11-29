//! Shoreline direction uses its own fixed-metre chart so a high camera can
//! see the surf on the opposite side of a region, at every effects quality.
#[path = "water_cliff_spray.rs"]
mod cliff_spray;
use super::{Scene, water_bed::Snapshot};
use crate::world::{
    World,
    coastal::{self, Mesh, Rect},
};
use aurora_render::shoreward::{self, CELL, Chart, EXTENT, INPUT_EXTENT, INPUT_SIDE, MARGIN};
use glam::{DVec2, Vec2};
use rayon::prelude::*;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(PartialEq, Clone)]
struct Key {
    origin: Vec2,
    coast: Vec<usize>,
    extended: bool,
    map: Vec<Rect>,
    regions: Vec<(u64, u64, u32, u32, Option<u32>)>,
}

struct Inputs {
    heights: Vec<[f32; 2]>,
    valid: Vec<bool>,
    exterior: Vec<bool>,
    datum: DVec2,
    mesh: Vec<Arc<Mesh>>,
    levels: Vec<f32>,
}

fn source(world: &World, origin: Vec2, datum: DVec2, occupied: &[Rect], mesh: Vec<Arc<Mesh>>) -> Inputs {
    let input_origin = origin - Vec2::splat(MARGIN as f32 * CELL);
    let end = input_origin + Vec2::splat(INPUT_EXTENT);
    let mut regions: Vec<_> = world
        .regions
        .values()
        .filter_map(|r| {
            let a = world.region_offset(r.handle)?.truncate();
            let b = a + Vec2::new(r.heightmap.size_x as f32, r.heightmap.size_y as f32);
            (!a.cmpge(end).any() && !b.cmple(input_origin).any()).then_some((a, b, r))
        })
        .collect();
    regions.sort_by_key(|(_, _, r)| r.handle);
    let plane = world.main_water_height();
    let sample = |i| {
        let xy = point(origin, i);
        for &(min, max, region) in &regions {
            if xy.cmpge(min).all() && xy.cmplt(max).all() {
                let q = xy - min;
                let hm = &region.heightmap;
                let (x, y) = (q.x.floor() as u32, q.y.floor() as u32);
                let z = hm.received_height(x, y);
                // The snapped chart origin and 4m spacing put every sample on
                // an exact integer terrain vertex; no neighboring patch is needed.
                let w = region.info.as_ref().map(|r| r.water_height);
                return (
                    [z.unwrap_or(plane - 100.0), w.unwrap_or(plane)],
                    z.is_some_and(f32::is_finite) && w.is_some_and(f32::is_finite),
                    false,
                );
            }
        }
        // Water::sync draws the exterior surface at the main water height.
        // A region footprint awaiting data is reserved, even across a wet border.
        let exterior = xy.abs().max_element() < coastal::DOMAIN_HALF as f32 && !occupied.iter().any(|r| r.contains(datum + xy.as_dvec2()));
        ([plane - 100.0, plane], exterior && plane.is_finite(), exterior)
    };
    let samples: Vec<_> = (0..INPUT_SIDE * INPUT_SIDE).into_par_iter().map(sample).collect();
    let mut levels: Vec<_> = regions
        .iter()
        .filter_map(|(_, _, r)| r.info.as_ref().map(|i| i.water_height))
        .chain([plane])
        .filter(|v| v.is_finite())
        .collect();
    levels.sort_by(f32::total_cmp);
    levels.dedup();
    Inputs {
        heights: samples.iter().map(|s| s.0).collect(),
        valid: samples.iter().map(|s| s.1).collect(),
        exterior: samples.iter().map(|s| s.2).collect(),
        levels,
        mesh,
        datum,
    }
}

fn point(origin: Vec2, i: usize) -> Vec2 {
    origin + (Vec2::new((i % INPUT_SIDE) as f32, (i / INPUT_SIDE) as f32) + Vec2::splat(0.5 - MARGIN as f32)) * CELL
}

// One chart covers a normal 256 m region plus 128 m of surrounding water.
// Keep that tile through an ordinary orbit/pan. The 32 m overlap in the
// selection rule prevents flipping tiles when the focus straddles a border.
fn chart_origin(focus: Vec2, datum: DVec2, previous: Option<Vec2>) -> Vec2 {
    let half = Vec2::splat(EXTENT * 0.5);
    if let Some(origin) = previous
        && (focus - (origin + half)).abs().max_element() <= 160.0
    {
        return origin;
    }
    (((focus.as_dvec2() + datum) / 256.0).floor() * 256.0 + DVec2::splat(128.0) - datum).as_vec2() - half
}

struct ResultChart {
    objects: Arc<Snapshot>,
    chart: Chart,
    receiver_faces: Vec<u64>,
    summary: Summary,
    spray_sites: cliff_spray::Sites,
}

#[derive(Clone, Copy)]
struct Summary {
    sources: shoreward::SourceCounts,
    receiver_only: usize,
    corner_tiles: usize,
    received: usize,
    budget_skips: usize,
}

impl Summary {
    fn changed(self, old: Self) -> bool {
        let (current, last) = (self.sources, old.sources);
        (current.wet_cells == 0) != (last.wet_cells == 0)
            || (current.heightfield_edges == 0) != (last.heightfield_edges == 0)
            || (current.mesh_cells == 0) != (last.mesh_cells == 0)
            || (self.received == 0) != (old.received == 0)
            || self.corner_tiles != old.corner_tiles
            || self.receiver_only != old.receiver_only
            || (self.budget_skips == 0) != (old.budget_skips == 0)
            || current.wet_cells.abs_diff(last.wet_cells) > 64.max(last.wet_cells / 3)
    }
}

#[derive(Default)]
pub(super) struct Cache {
    key: Option<Key>,
    input: Option<Arc<Inputs>>,
    objects: Option<Arc<Snapshot>>,
    receiver_faces: Vec<u64>,
    spray: cliff_spray::Spray,
    pending: Option<crossbeam_channel::Receiver<ResultChart>>,
    pub chart: Option<Arc<Chart>>,
    checked: Option<Instant>,
    map_check: Option<(Vec2, u64, Vec<Rect>)>,
    summary_to_log: Option<Summary>,
    last_log: Option<(Instant, Summary)>,
}
impl Cache {
    pub(super) fn receiver_records(&self, scene: &Scene, world: &World, now: Instant, records: &mut Vec<u32>) {
        if self.chart.as_ref().is_some_and(|c| c.active)
            && let Some(snapshot) = &self.objects
        {
            snapshot.receiver_records(scene, world, now, &self.receiver_faces, records);
        }
    }

    pub(super) fn cliff_impacts(
        &mut self,
        scene: &Scene,
        world: &World,
        now: Instant,
        eye: Vec2,
        time: f32,
        settings: aurora_render::WaterEffects,
        ground: &aurora_render::WaterGround,
        events: &mut Vec<aurora_render::WaterEvent>,
    ) {
        if !settings.experimental_ocean || !settings.waves || !settings.splashes || !settings.shoreward_waves {
            self.spray.clear();
            return;
        }
        let (Some(frame), Some(snapshot)) = (ground.shoreward_controls.as_ref(), self.objects.as_ref()) else {
            self.spray.clear();
            return;
        };
        if !frame.chart.active || frame.arrival < 0.95 {
            return;
        }
        let Some((time, settings)) = self.spray.forcing(time, settings) else {
            return;
        };
        let mut checked = 0u64;
        let mut visible = 0u64;
        for site in self.spray.sites.nearest(eye) {
            let bit = 1u64 << site.source;
            if checked & bit == 0 {
                checked |= bit;
                if snapshot.spray_source_visible(scene, world, now, site.source) {
                    visible |= bit;
                }
            }
            if visible & bit == 0 {
                continue;
            }
            let loss = frame.chart.corner.sample(frame.chart.origin, site.point, site.level).y;
            let surface = |xy: Vec2| {
                let [bed, level] = ground.sample(xy)?;
                if (level - site.level).abs() > 0.01 || bed >= level - 0.008 {
                    return None;
                }
                Some(ground.visual_surface_level(xy, time, settings, level, bed))
            };
            if let Some(event) = self.spray.sample(site, time, loss, surface) {
                log::trace!(target: "aurora_viewer::water_contacts", "cliff spray xyzt={:?} strength={:.3}", event.position, event.motion[3]);
                events.push(event);
            }
        }
        self.spray.end(time);
    }

    fn report_if_due(&mut self, now: Instant) {
        let Some(summary) = self.summary_to_log else { return };
        if let Some((at, old)) = self.last_log {
            if !summary.changed(old) {
                self.summary_to_log = None;
                return;
            }
            if now.saturating_duration_since(at) < Duration::from_secs(10) {
                return;
            }
        }
        let s = summary.sources;
        log::info!(
            "water shore chart: active={}, received terrain samples={}, terrain/shelf waterline edges={}, mesh shoreline cells={}, influenced wet cells={}, mesh budget skips={}, receiver-only shoreline objects={}, rock-front tiles={}",
            s.wet_cells > 0,
            summary.received,
            s.heightfield_edges,
            s.mesh_cells,
            s.wet_cells,
            summary.budget_skips,
            summary.receiver_only,
            summary.corner_tiles
        );
        self.last_log = Some((now, summary));
        self.summary_to_log = None;
    }

    pub fn update(&mut self, scene: &Scene, world: &World, focus: Vec2, now: Instant) -> Option<Arc<Chart>> {
        self.report_if_due(now);
        let (ox, oy) = world.main_origin()?;
        let datum = DVec2::new(ox as f64, oy as f64);
        // Effects owns this cache for exactly one main region. A region change
        // drops the old receiver before the rebased coordinates are sampled.
        // Within that region a job always finishes against its immutable
        // inputs. A changing display LOD cannot veto unrelated terrain or
        // leave a newly arrived region waiting indefinitely for its first chart.
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(result) => {
                    self.pending = None;
                    // A quick pan out and back can finish a tile after the
                    // camera already returned to the resident one. Keep the
                    // better tile on screen and immediately request the new inputs.
                    let returned = self.chart.as_ref().is_some_and(|resident| {
                        resident.origin != result.chart.origin
                            && chart_origin(focus, datum, Some(resident.origin)) == resident.origin
                            && chart_origin(focus, datum, Some(result.chart.origin)) != result.chart.origin
                    });
                    if returned {
                        self.checked = None;
                    } else {
                        self.chart = Some(Arc::new(result.chart.published_after(self.chart.as_deref(), now)));
                        self.spray.sites = result.spray_sites;
                        self.spray.clear();
                        self.receiver_faces = result.receiver_faces;
                        self.objects = Some(result.objects);
                        self.summary_to_log = Some(result.summary);
                        self.report_if_due(now);
                    }
                }
                Err(crossbeam_channel::TryRecvError::Disconnected) => self.pending = None,
                Err(crossbeam_channel::TryRecvError::Empty) => return self.chart.clone(),
            }
        }
        if self
            .checked
            .is_some_and(|at| now.saturating_duration_since(at) < Duration::from_millis(750))
        {
            return self.chart.clone();
        }
        let origin = chart_origin(focus, datum, self.key.as_ref().map(|k| k.origin));
        self.checked = Some(now);
        let input_origin = origin - Vec2::splat(MARGIN as f32 * CELL);
        let end = input_origin + Vec2::splat(INPUT_EXTENT);
        let min = datum + input_origin.as_dvec2();
        let max = datum + end.as_dvec2();
        let overlaps = |a: DVec2, b: DVec2| a.cmplt(max).all() && b.cmpgt(min).all();
        let mut regions: Vec<_> = world
            .regions
            .values()
            .filter_map(|r| {
                let (x, y) = aurora_net::handle_to_origin(r.handle);
                let a = DVec2::new(x as f64, y as f64);
                overlaps(a, a + DVec2::new(r.heightmap.size_x as f64, r.heightmap.size_y as f64)).then_some((
                    r.handle,
                    r.terrain_revision,
                    r.heightmap.size_x,
                    r.heightmap.size_y,
                    r.info.as_ref().map(|i| i.water_height.to_bits()),
                ))
            })
            .collect();
        regions.sort_unstable();
        let map_generation = world.map.footprint_generation;
        if self.map_check.as_ref().is_none_or(|(o, g, _)| *o != origin || *g != map_generation) {
            let mut map: Vec<_> = world
                .map
                .sims
                .iter()
                .filter_map(|(&(x, y), s)| {
                    let a = DVec2::new(x as f64 * 256.0, y as f64 * 256.0);
                    let b = a + DVec2::new(s.size_x as f64, s.size_y as f64);
                    overlaps(a, b).then_some(Rect { min: a, max: b })
                })
                .collect();
            map.sort_by(|a, b| a.min.x.total_cmp(&b.min.x).then(a.min.y.total_cmp(&b.min.y)));
            self.map_check = Some((origin, map_generation, map));
        }
        let map = &self.map_check.as_ref().expect("initialized above").2;
        let mesh: Vec<_> = scene
            .ocean_support_coast(world)
            .into_iter()
            .flat_map(|pair| pair.0)
            .filter(|m| {
                let (x, y) = aurora_net::handle_to_origin(m.handle);
                let a = DVec2::new(x as f64, y as f64);
                overlaps(a + m.min.truncate().as_dvec2(), a + m.max.truncate().as_dvec2())
            })
            .collect();
        let key = Key {
            origin,
            coast: mesh.iter().map(|m| Arc::as_ptr(m) as usize).collect(),
            extended: scene.extend_ocean_terrain,
            map: map.clone(),
            regions,
        };
        let mut inputs_changed = false;
        if self.key.as_ref() != Some(&key) {
            let input = source(world, origin, datum, map, mesh);
            inputs_changed = self.key.as_ref().is_none_or(|k| k.origin != origin || k.coast != key.coast)
                || self
                    .input
                    .as_ref()
                    .is_none_or(|old| old.heights != input.heights || old.valid != input.valid || old.exterior != input.exterior);
            if inputs_changed {
                self.input = Some(Arc::new(input));
            }
            self.key = Some(key);
        }
        let input = self.input.as_ref()?.clone();
        let water = [*input.levels.first()?, *input.levels.last()?];
        let objects = Arc::new(Snapshot::gather_shore(
            scene,
            world,
            input_origin,
            INPUT_EXTENT,
            water,
            now,
            self.objects.as_deref().unwrap_or(&Snapshot::default()),
        ));
        if !inputs_changed && self.objects.as_ref().is_some_and(|s| s.same_shore(&objects)) {
            return self.chart.clone();
        }
        // Keep the published, spatially bounded field while terrain streams or
        // the focus crosses a tile. The header and its data swap together.
        let (tx, rx) = crossbeam_channel::bounded(1);
        self.pending = Some(rx);
        scene.jobs.run(move || {
            let mut heights = input.heights.clone();
            heights.par_iter_mut().enumerate().for_each(|(i, h)| {
                if input.exterior[i] {
                    for m in &input.mesh {
                        let (x, y) = aurora_net::handle_to_origin(m.handle);
                        let p = (input.datum + point(origin, i).as_dvec2() - DVec2::new(x as f64, y as f64)).as_vec2();
                        if let Some(z) = m.sample(p) {
                            h[0] = z;
                            break;
                        }
                    }
                }
            });
            let (mut chart, sources) = shoreward::chart_with_banks(
                origin,
                &heights,
                &input.valid,
                |emit| objects.visit_shore_crossings(input_origin, &input.levels, emit),
                |p, z, owner| objects.bank_relief(input_origin + p, z, owner),
            );
            let receiver_faces = objects.receiver_faces(&chart, &input.levels, sources.mesh_sources);
            let mut spray_sites = cliff_spray::Sites::default();
            chart.survey_rock_fronts(|emit| objects.visit_rock_faces(&input.levels, &receiver_faces, &mut |edge, normal_z| {
                spray_sites.segment(edge, normal_z, origin);
                emit(edge);
            }));
            spray_sites.retain_surveyed(&chart);
            let receiver_only = receiver_faces
                .iter()
                .enumerate()
                .filter(|(i, faces)| **faces != 0 && sources.mesh_sources & (1u64 << i) == 0)
                .count();
            let summary = Summary {
                sources,
                receiver_only,
                corner_tiles: chart.corner.tile_count(),
                received: input
                    .valid
                    .iter()
                    .zip(&input.exterior)
                    .filter(|(valid, exterior)| **valid && !**exterior)
                    .count(),
                budget_skips: objects.omitted,
            };
            let _ = tx.send(ResultChart {
                chart,
                objects,
                receiver_faces,
                spray_sites,
                summary,
            });
        });
        self.chart.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aurora_render::shoreward::SIDE;
    fn beach(world: &mut World, handle: u64, level: f32, north_facing: bool, shoreline: f32) {
        let mut patches = Vec::new();
        for y in 0..16 {
            for x in 0..16 {
                let heights = (0..256)
                    .map(|i| {
                        let along = if north_facing { 16 * y + i / 16 } else { 16 * x + i % 16 };
                        level + (along as f32 - shoreline) * 0.25
                    })
                    .collect();
                patches.push(aurora_net::terrain::TerrainPatch { x, y, size: 16, heights });
            }
        }
        world.apply(aurora_net::NetEvent::Terrain { handle, patches });
    }

    fn finish(cache: &mut Cache, scene: &Scene, world: &World, focus: Vec2, now: Instant) -> Arc<Chart> {
        // Publish through the same frame entry point; no arbitrary timing of a pool job.
        let deadline = Instant::now() + Duration::from_secs(30);
        while cache.pending.as_ref().is_some_and(|r| r.is_empty()) {
            assert!(Instant::now() < deadline, "chart worker timeout");
            std::thread::sleep(Duration::from_millis(2));
        }
        cache.update(scene, world, focus, now).expect("published shoreline")
    }

    fn cell(chart: &Chart, p: Vec2) -> [f32; 4] {
        let xy = ((p - chart.origin) * (SIDE as f32 / EXTENT)).floor().as_uvec2();
        chart.cells[xy.y as usize * SIDE + xy.x as usize]
    }

    #[test]
    fn shoreward_diagnostics_coalesce_streaming_and_preserve_the_latest_transition() {
        let mut cache = Cache::default();
        let start = Instant::now();
        let first = Summary {
            sources: shoreward::SourceCounts::default(),
            received: 0,
            budget_skips: 0,
            receiver_only: 0,
            corner_tiles: 0,
        };
        cache.summary_to_log = Some(first);
        cache.report_if_due(start);
        assert_eq!(cache.last_log.unwrap().0, start);
        let ready = Summary {
            sources: shoreward::SourceCounts {
                wet_cells: 200,
                mesh_cells: 30,
                heightfield_edges: 0,
                mesh_sources: 0,
            },
            received: 4096,
            budget_skips: 0,
            receiver_only: 0,
            corner_tiles: 0,
        };
        cache.summary_to_log = Some(ready);
        cache.report_if_due(start + Duration::from_secs(2));
        assert!(cache.summary_to_log.is_some());
        cache.report_if_due(start + Duration::from_secs(10));
        assert_eq!(cache.last_log.unwrap().1.sources.mesh_cells, 30);
        let mut small_change = ready;
        small_change.sources.wet_cells += 25;
        cache.summary_to_log = Some(small_change);
        cache.report_if_due(start + Duration::from_secs(30));
        assert_eq!(cache.last_log.unwrap().0, start + Duration::from_secs(10));
        assert!(cache.summary_to_log.is_none());
        cache.summary_to_log = Some(first);
        cache.report_if_due(start + Duration::from_secs(31));
        assert_eq!(cache.last_log.unwrap().1.sources.wet_cells, 0);
    }

    #[test]
    fn shoreward_fixed_coast_survives_camera_pans_and_streaming_replacements() {
        let (mut world, scene, _, _) = super::super::picking::tests::scene_with_two_objects();
        let handle = world.main_region.unwrap();
        let level = world.main_water_height();
        beach(&mut world, handle, level, false, 228.0);
        let focus = Vec2::splat(128.0);
        let probe = Vec2::new(202.0, 130.0);
        let start = Instant::now();
        let mut cache = Cache::default();
        assert!(cache.update(&scene, &world, focus, start).is_none());
        let first = finish(&mut cache, &scene, &world, focus, start);
        let before = cell(&first, probe);
        assert!(first.active && before[3] as u32 & 255 > 200);
        for (n, p) in [Vec2::new(256., 138.), Vec2::new(225., 180.), Vec2::new(32., 40.)]
            .into_iter()
            .enumerate()
        {
            let chart = cache.update(&scene, &world, p, start + Duration::from_secs(n as u64 + 1)).unwrap();
            assert!(Arc::ptr_eq(&first, &chart), "ordinary pan rebuilt the field");
        }
        // A changed terrain patch on a different part of this island used to
        // withdraw the entire chart until its slow replacement was available.
        world.apply(aurora_net::NetEvent::Terrain {
            handle,
            patches: vec![aurora_net::terrain::TerrainPatch {
                x: 0,
                y: 0,
                size: 16,
                heights: vec![level - 1.0; 256],
            }],
        });
        let now = start + Duration::from_secs(4);
        let kept = cache
            .update(&scene, &world, focus, now)
            .expect("terrain streaming must retain published water");
        assert!(Arc::ptr_eq(&kept, &first) && cache.pending.is_some());
        let next = finish(&mut cache, &scene, &world, focus, now);
        assert!(!Arc::ptr_eq(&first, &next));
        assert_eq!(cell(&next, probe), before);
        // Cross an actual tile boundary; the water in the overlap uses the
        // same four-metre world lattice, including its signed distance/strength.
        let neighboring_focus = Vec2::new(291., 128.);
        let now = start + Duration::from_secs(5);
        assert!(Arc::ptr_eq(&next, &cache.update(&scene, &world, neighboring_focus, now).unwrap()));
        let adjacent = finish(&mut cache, &scene, &world, neighboring_focus, now);
        assert_ne!(next.origin, adjacent.origin);
        assert_eq!(cell(&adjacent, probe), before);
        // Turn back before an outstanding tile is ready. Its result must not
        // replace the resident tile underneath the camera that has returned.
        let now = start + Duration::from_secs(6);
        assert!(Arc::ptr_eq(&adjacent, &cache.update(&scene, &world, focus, now).unwrap()));
        let kept = finish(&mut cache, &scene, &world, neighboring_focus, now);
        assert!(Arc::ptr_eq(&kept, &adjacent));
    }

    #[test]
    fn adjacent_charts_use_real_bathymetry_beyond_the_gpu_tile() {
        let (mut world, scene, _, _) = super::super::picking::tests::scene_with_two_objects();
        let handle = world.main_region.unwrap();
        let level = world.main_water_height();
        beach(&mut world, handle, level, false, 188.0);
        let start = Instant::now();
        let mut cache = Cache::default();
        let focus = Vec2::splat(128.0);
        let other = Vec2::new(292., 128.);
        assert!(cache.update(&scene, &world, focus, start).is_none());
        let first = finish(&mut cache, &scene, &world, focus, start);
        let p = Vec2::new(154., 130.);
        let wet = cell(&first, p);
        assert!(wet[3] as u32 & 255 >= 250);
        let later = start + Duration::from_secs(1);
        assert!(Arc::ptr_eq(&first, &cache.update(&scene, &world, other, later).unwrap()));
        let next = finish(&mut cache, &scene, &world, other, later);
        assert_ne!(first.origin, next.origin);
        assert_eq!(
            wet,
            cell(&next, p),
            "same real surf 26 m inside the new tile, 34 m off a valid beach"
        );
    }

    #[test]
    fn shoreward_teleport_rebuilds_at_same_local_camera_coordinates_after_delayed_terrain() {
        let (mut world, mut scene, _, _) = super::super::picking::tests::scene_with_two_objects();
        let settings = aurora_render::WaterEffects {
            enabled: true,
            waves: true,
            experimental_ocean: true,
            shoreward_waves: true,
            ..Default::default()
        };
        let focus = Vec2::splat(128.0);
        let eye = glam::Vec3::new(110., 128., 65.);
        let handle = world.main_region.unwrap();
        let level = world.main_water_height();
        let mut info = (**world.regions[&handle].info.as_ref().unwrap()).clone();
        beach(&mut world, handle, level, false, 228.0);
        let wait_active = |world: &World, scene: &mut Scene| {
            let deadline = Instant::now() + Duration::from_secs(30);
            loop {
                scene.update_water_effects(world, eye, focus, 0., settings);
                if let Some(c) = &scene.lists.water_ground.shoreward_controls
                    && c.chart.active
                {
                    break c.chart.clone();
                }
                assert!(Instant::now() < deadline, "destination did not publish");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let departure = wait_active(&world, &mut scene);
        // Orbit well outside the old camera-eye window while looking at the same shore.
        for moved in [eye + glam::Vec3::X * 400., eye - glam::Vec3::Y * 350., eye] {
            scene.update_water_effects(&world, moved, focus, 0., settings);
            assert!(Arc::ptr_eq(
                &departure,
                &scene.lists.water_ground.shoreward_controls.as_ref().unwrap().chart
            ));
        }
        let (x, y) = world.main_origin().unwrap();
        let destination = aurora_net::origin_to_handle(x + 8192, y + 4096);
        world.apply(aurora_net::NetEvent::TeleportFinished {
            handle: destination,
            flying: false,
        });
        world.apply(aurora_net::NetEvent::MainRegionChanged { handle: destination });
        scene.update_water_effects(&world, eye, focus, 0., settings);
        assert!(
            scene.lists.water_ground.shoreward_controls.is_none(),
            "departure chart leaked across rebasing"
        );
        assert_eq!(scene.lists.water_ground.region, destination);
        info.handle = destination;
        info.water_height = level + 7.0;
        world.apply(aurora_net::NetEvent::RegionHandshake(Arc::new(info)));
        beach(&mut world, destination, level + 7.0, true, 228.0);
        let arrival = wait_active(&world, &mut scene);
        assert!(!Arc::ptr_eq(&departure, &arrival));
        let east = Vec2::new(202., 130.);
        let north = Vec2::new(130., 202.);
        assert_eq!(cell(&arrival, north)[1], level + 7.0);
        assert!(cell(&departure, east)[3] > cell(&departure, north)[3]);
        assert!(
            cell(&arrival, north)[3] > cell(&arrival, east)[3],
            "retained source island direction"
        );
    }

    #[test]
    fn shoreward_private_region_exterior_water_and_unreceived_neighbor_have_different_provenance() {
        let (mut world, _, _, _) = super::super::picking::tests::scene_with_two_objects();
        let handle = world.main_region.unwrap();
        let (x, y) = world.main_origin().unwrap();
        let datum = DVec2::new(x as f64, y as f64);
        let origin = Vec2::splat(-128.0);
        let region = world.regions.get_mut(&handle).unwrap();
        let mut neighbor = (**region.info.as_ref().unwrap()).clone();
        let level = neighbor.water_height;
        region.heightmap.heights.fill(level + 2.0);
        region.heightmap.patch_received.fill(true);
        let outside = (64 + MARGIN) * INPUT_SIDE + 26 + MARGIN; // x=-22 m, beyond the west border.
        let inside = (64 + MARGIN) * INPUT_SIDE + 34 + MARGIN;
        let outside_chart = 64 * SIDE + 26;
        let started = Instant::now();
        for _ in 0..8 {
            std::hint::black_box(source(&world, origin, datum, &[], vec![]));
        }
        eprintln!("shoreward padded input, native region, mean {:?}", started.elapsed() / 8);
        let baseline = source(&world, origin, datum, &[], vec![]);
        assert!(baseline.exterior[outside] && baseline.valid[outside]);
        assert!(!baseline.exterior[inside] && baseline.heights[inside][0] > level);
        let c = shoreward::chart_with_margin(origin, &baseline.heights, &baseline.valid, &[]);
        assert!(c.active && (c.cells[outside_chart][3] as u32 & 255) > 200);
        let reserve = Rect {
            min: datum - DVec2::new(256.0, 0.0),
            max: datum + DVec2::new(0.0, 256.0),
        };
        let reserved = source(&world, origin, datum, &[reserve], vec![]);
        assert!(!reserved.valid[outside], "map-only neighbor");
        neighbor.handle = aurora_net::origin_to_handle(x - 256, y);
        neighbor.is_main = false;
        world.apply(aurora_net::NetEvent::RegionHandshake(Arc::new(neighbor)));
        let pending = source(&world, origin, datum, &[], vec![]);
        assert!(!pending.valid[outside] && !pending.exterior[outside]);
        let c = shoreward::chart_with_margin(origin, &pending.heights, &pending.valid, &[]);
        assert_eq!(c.cells[outside_chart][3], 0.0);
    }
}

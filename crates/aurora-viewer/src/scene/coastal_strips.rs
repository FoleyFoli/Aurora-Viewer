//! Independently uploaded shoreline and submerged apron meshes. A changing
//! object or terrain patch retires only strips whose local inputs changed.
use super::*;
use crate::world::coastal::strips::{SEGMENT, Strip};

fn overlap(a: Rect, b: Rect) -> bool {
    a.min.cmplt(b.max).all() && a.max.cmpgt(b.min).all()
}

// Terrain inputs are independent of moving objects. Build this small cache only
// on real edge/topology changes; a moving boat only rechecks local bounds.
fn sites(sources: &[Source], occupied: &[Rect]) -> Vec<(Strip, Rect, f64)> {
    let mut per_source = Vec::new();
    for src in sources {
        let mut parts = Vec::new();
        let reach = DVec2::splat(coastal::strips::REACH as f64);
        let broad = Rect {
            min: src.rect.min - reach,
            max: src.rect.max + reach,
        };
        let nearby: Vec<_> = occupied.iter().filter(|r| overlap(broad, **r)).collect();
        let n = src.edge.iter().map(Vec::len).max().unwrap_or(0);
        let corners = (0..4).filter_map(|corner| Strip::corner(src, corner));
        let edges = (0..n.saturating_sub(1))
            .step_by(SEGMENT)
            .flat_map(|t| (0..4).filter_map(move |side| Strip::candidate(src, side, t)));
        for (mut strip, rect, ceiling) in edges.chain(corners) {
            for &r in &nearby {
                strip.exclude(rect, *r);
            }
            if strip.empty() {
                continue;
            }
            parts.push((strip, rect, ceiling));
            if parts.len() == coastal::ACTIVE_CHUNKS * 4 {
                break;
            }
        }
        per_source.push(parts.into_iter());
    }
    // Interleave exposed sources on a connected estate; a single large region
    // must not consume the entire immediate publication budget. A cardinal
    // edge with actual streamed samples takes precedence over a radial corner.
    let mut sites = Vec::new();
    loop {
        let old = sites.len();
        for parts in &mut per_source {
            if let Some(part) = parts.next() {
                sites.push(part);
            }
        }
        if sites.len() == old || sites.len() >= coastal::ACTIVE_CHUNKS * 4 {
            break;
        }
    }
    sites.truncate(coastal::ACTIVE_CHUNKS * 4);
    sites.sort_by_key(|(s, _, _)| s.side >= 4);
    sites
}

fn eligible(sites: &[(Strip, Rect, f64)], snapshot: &Snapshot, origin: DVec2) -> Vec<Strip> {
    let mut selected = Vec::new();
    let mut extents: Vec<Rect> = Vec::new();
    for &(mut strip, rect, ceiling) in sites {
        for exclusion in snapshot.exclusions(ceiling, origin) {
            strip.exclude(rect, exclusion);
        }
        for (other, &r) in selected.iter().zip(&extents) {
            strip.exclude_drawn(rect, other, r);
        }
        if strip.empty() {
            continue;
        }
        selected.push(strip);
        extents.push(rect);
        if selected.len() == coastal::MAX_CHUNKS {
            break;
        }
    }
    selected
}

impl Coast {
    pub(super) fn drawn(&self) -> &[Chunk] {
        if self.active.is_empty() { &self.strips } else { &self.active }
    }

    fn clear_strips(&mut self, renderer: &mut Renderer) {
        if !self.strips.is_empty() {
            free(self.strips.drain(..), renderer);
            if self.active.is_empty() {
                self.generation = self.generation.wrapping_add(1);
            }
        }
        self.strip_keys.clear();
        self.strip_queue.clear();
    }
}

impl Scene {
    pub(super) fn sync_coast_strips(&mut self, renderer: &mut Renderer, world: &World) {
        let c = &mut self.coast;
        let origin = world.main_origin().map(|(x, y)| [x as i64, y as i64]);
        if !self.extend_ocean_terrain || c.anchor.is_none() || origin != c.anchor || c.authored.is_none() {
            c.clear_strips(renderer);
            c.strips_dirty = true;
            return;
        }
        if c.sites_dirty {
            c.strip_sites = sites(&c.sources, &c.occupied);
            c.sites_dirty = false;
        }
        if c.strips_dirty {
            let [x, y] = c.anchor.unwrap();
            let wanted = eligible(&c.strip_sites, c.authored.as_ref().unwrap(), DVec2::new(x as f64, y as f64));
            for i in (0..c.strip_keys.len()).rev() {
                if !wanted.contains(&c.strip_keys[i]) || !self.regions.contains_key(&c.strip_keys[i].handle) {
                    c.strip_keys.swap_remove(i);
                    free(std::iter::once(c.strips.swap_remove(i)), renderer);
                    if c.active.is_empty() {
                        c.generation = c.generation.wrapping_add(1);
                    }
                }
            }
            c.strip_queue = wanted.into_iter().filter(|strip| !c.strip_keys.contains(strip)).collect();
            c.strips_dirty = false;
        }
        // A handful of small regions can appear together on arrival. Do not
        // spend a whole frame tessellating and uploading all their borders.
        if !c.active.is_empty() {
            return;
        }
        let started = Instant::now();
        for _ in 0..4.min(c.strip_queue.len()) {
            let strip = c.strip_queue.pop_front().unwrap();
            let Some(region) = self.regions.get(&strip.handle) else {
                c.strip_queue.push_back(strip);
                continue;
            };
            let Some(source) = c.sources.iter().find(|s| s.handle == strip.handle) else {
                continue;
            };
            let mesh = strip.mesh(source);
            if mesh.indices.is_empty() {
                continue;
            }
            let Some(alloc) = renderer.upload_skinned_mesh(&mesh.vertices, &mesh.frames, &mesh.indices) else {
                c.strip_queue.push_front(strip);
                break;
            };
            let record = renderer.records.alloc(coast_record(&region.surface, region.offset));
            let center = (mesh.min + mesh.max) * 0.5;
            let radius = (mesh.max - mesh.min).length() * 0.5;
            c.strips.push(Chunk::from_mesh(
                mesh,
                TerrainChunk {
                    alloc,
                    record,
                    center,
                    radius,
                },
            ));
            c.strip_keys.push(strip);
            if c.active.is_empty() {
                c.generation = c.generation.wrapping_add(1);
            }
            if started.elapsed() >= std::time::Duration::from_millis(1) {
                break;
            }
        }
        for chunk in &c.strips {
            if let Some(r) = self.regions.get(&chunk.mesh.handle) {
                renderer
                    .records
                    .set_if_changed(chunk.gpu.record, coast_record(&r.surface, r.offset));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aurora_net::{NetEvent, terrain::TerrainPatch};

    #[test]
    fn water_coast_teleport_publishes_destination_edge_after_first_packet() {
        let (mut world, mut scene, _, _) = super::super::super::picking::tests::scene_with_two_objects();
        let from = world.main_region.unwrap();
        let (x, y) = world.main_origin().unwrap();
        let mut info = (**world.regions[&from].info.as_ref().unwrap()).clone();
        let destination = (u64::from(x + 131072) << 32) | u64::from(y);
        info.handle = destination;
        info.water_height = 20.;
        scene.coast.anchor = Some([i64::from(x), i64::from(y)]);
        world.apply(NetEvent::MainRegionChanged { handle: destination });
        world.apply(NetEvent::RegionHandshake(Arc::new(info)));
        let origin = DVec2::new(f64::from(x + 131072), f64::from(y));
        let received = || TerrainPatch {
            x: 0,
            y: 6,
            size: 16,
            heights: vec![23.; 256],
        };
        assert!(received_sources(&world, origin, &loaded_footprints(&world)).is_empty());
        world.apply(NetEvent::Terrain {
            handle: destination,
            patches: vec![received()],
        });
        let sources = received_sources(&world, origin, &loaded_footprints(&world));
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].handle, destination);
        let occupied = loaded_footprints(&world);
        let sites = sites(&sources, &occupied);
        let selected = eligible(&sites, &Snapshot::default(), origin);
        assert_eq!(selected.len(), 1);
        let mesh = selected[0].mesh(&sources[0]);
        assert!(mesh.indices.len() >= 3 * 100);
        let at = Vec3::new(-6.25, 104.5, 21.);
        let z = mesh.sample(at.truncate()).unwrap();
        assert!(
            z > 20. && z < 23.,
            "the high attachment really reaches past the sim and above water: {z}"
        );
        assert!(mesh.sample(Vec3::new(-3., 112.5, 0.).truncate()).is_none());
        let offshore_z = mesh.sample(glam::Vec2::new(-16., 104.5)).unwrap();
        let center = (mesh.min + mesh.max) * 0.5;
        let radius = (mesh.max - mesh.min).length() * 0.5;
        let vertices = mesh.vertices.len() as u32;
        let indices = mesh.indices.len() as u32;
        scene.coast.strips = vec![Chunk::from_mesh(
            mesh,
            TerrainChunk {
                alloc: MeshAlloc {
                    vertex_offset: 0,
                    vertex_count: vertices,
                    index_offset: 0,
                    index_count: indices,
                },
                record: 0,
                center,
                radius,
            },
        )];
        assert!(
            scene.coast.sample(&world, at).is_none(),
            "old origin cannot publish into destination"
        );
        scene.coast.anchor = Some([i64::from(x + 131072), i64::from(y)]);
        scene.coast.occupied = occupied;
        assert_eq!(scene.coast.sample(&world, at).unwrap().height, z);
        scene.extend_ocean_terrain = true;
        assert!(matches!(
            scene.coastal_edge_ground(&world, glam::Vec2::new(0., 104.5)),
            Some((0, super::super::inspection::EdgeGround::Height(h))) if (h - (offshore_z - 20.)).abs() < 1e-5
        ));
        scene.regions.insert(
            destination,
            RegionGpu {
                chunks: Default::default(),
                surface: SurfaceGpu::default(),
                offset: Vec3::ZERO,
            },
        );
        let camera = |p: Vec3| CullView::new(Mat4::from_translation(-p), p, 720., 1.0);
        scene.coast_lists(&camera(center), false);
        let submitted: u32 = scene
            .lists
            .terrain
            .iter()
            .chain(&scene.lists.terrain_pbr)
            .chain(&scene.lists.terrain_mask)
            .map(|cmd| cmd.index_count)
            .sum();
        assert_eq!(submitted, indices);
        assert_eq!(scene.coastal_view, ((indices / 3) as usize, Some(3.0)));
        scene.coast_lists(&camera(center + Vec3::X * 1000.), false);
        assert_eq!(scene.coastal_view, (0, None), "out-of-view shelf must not count as submitted");
    }

    #[test]
    fn water_coast_connected_estate_reserves_interior_and_keeps_perimeter_sources() {
        let (mut world, _, _, _) = super::super::super::picking::tests::scene_with_two_objects();
        let main = world.main_region.unwrap();
        let info = (**world.regions[&main].info.as_ref().unwrap()).clone();
        let (x, y) = world.main_origin().unwrap();
        let start = [x + 65536, y + 65536];
        let handle = |i: u32, j: u32| (u64::from(start[0] + i * 256) << 32) | u64::from(start[1] + j * 256);
        world.apply(NetEvent::MainRegionChanged { handle: handle(2, 2) });
        for i in 0..5 {
            for j in 0..5 {
                let mut info = info.clone();
                info.handle = handle(i, j);
                world.apply(NetEvent::RegionHandshake(Arc::new(info)));
                let patches = [(0, 6), (15, 6), (6, 0), (6, 15)].map(|(x, y)| TerrainPatch {
                    x,
                    y,
                    size: 16,
                    heights: vec![21.; 256],
                });
                world.apply(NetEvent::Terrain {
                    handle: handle(i, j),
                    patches: patches.into(),
                });
            }
        }
        let origin = DVec2::new(f64::from(start[0] + 512), f64::from(start[1] + 512));
        let occupied = loaded_footprints(&world);
        let sources = received_sources(&world, origin, &occupied);
        assert_eq!(sources.len(), 16);
        assert!(!sources.iter().any(|s| s.handle == handle(2, 2)));
        let edge = sites(&sources, &occupied);
        let chosen = eligible(&edge, &Snapshot::default(), origin);
        assert_eq!(chosen.len(), 20, "five exterior strips along each outer side");
    }

    #[test]
    fn water_coast_initial_publication_feeds_both_ocean_support_grids() {
        let (world, mut scene, _, _) = super::super::super::picking::tests::scene_with_two_objects();
        let handle = world.main_region.unwrap();
        let (x, y) = world.main_origin().unwrap();
        let origin = DVec2::new(x as f64, y as f64);
        let mut hm = terrain::Heightmap::new(256, 256);
        hm.patch_received.fill(true);
        hm.heights.fill(10.);
        let source = Source::new(
            handle,
            &hm,
            &terrain::EdgeHeights::default(),
            Composition {
                origin_x: origin.x,
                origin_y: origin.y,
                start_height: [0.; 4],
                height_range: [40.; 4],
            },
            20.,
        );
        scene.extend_ocean_terrain = true;
        scene.coast.occupied = scene.coast.effective_footprints(&world).unwrap();
        let sites = sites(std::slice::from_ref(&source), &scene.coast.occupied);
        scene.coast.strips = eligible(&sites, &Snapshot::default(), origin)
            .into_iter()
            .map(|strip| {
                let mesh = strip.mesh(&source);
                let alloc = MeshAlloc {
                    vertex_offset: 0,
                    vertex_count: mesh.vertices.len() as u32,
                    index_offset: 0,
                    index_count: mesh.indices.len() as u32,
                };
                Chunk::from_mesh(
                    mesh,
                    TerrainChunk {
                        alloc,
                        record: 0,
                        center: Vec3::ZERO,
                        radius: 1.,
                    },
                )
            })
            .collect();
        assert_eq!(scene.coast.drawn().len(), 68);
        super::super::super::ocean_support::assert_initial_strip_support(&scene, &world);
    }

    #[test]
    fn water_coast_streaming_strips_keep_all_sides_and_only_retire_local_conflicts() {
        let mut hm = terrain::Heightmap::new(256, 256);
        hm.patch_received.fill(true);
        hm.heights.fill(19.5);
        let source = Source::new(
            1,
            &hm,
            &terrain::EdgeHeights::default(),
            Composition {
                origin_x: 4096.,
                origin_y: 2560.,
                start_height: [0.; 4],
                height_range: [40.; 4],
            },
            20.,
        );
        let origin = source.rect.min;
        let s = sites(std::slice::from_ref(&source), &[source.rect]);
        let clear = eligible(&s, &Snapshot::default(), origin);
        assert_eq!(clear.len(), 68);
        let exclude = |x: f64| {
            let mut snapshot = Snapshot::default();
            snapshot.protect_bounds(glam::DVec3::new(x, 10., 12.), glam::DVec3::new(x + 2., 12., 26.));
            eligible(&s, &snapshot, origin)
        };
        let boat = exclude(-10.);
        assert_eq!(boat.len(), 68);
        assert_eq!(boat, exclude(-9.5));
        let dock_strip = boat.iter().find(|s| s.side == 0 && s.start == 0).unwrap().mesh(&source);
        assert!(dock_strip.sample(glam::Vec2::new(-10.25, 11.5)).is_none());
        for d in [1.5, 15.5, 30.5] {
            assert!(dock_strip.sample(glam::Vec2::new(-d, 11.5)).is_some());
        }

        for (side, xy) in [(0, [-12.25, 40.5]), (1, [268.25, 40.5]), (2, [40.5, -12.25]), (3, [40.5, 268.25])] {
            let strip = clear.iter().find(|s| s.start == 32 && s.side == side).unwrap();
            let mesh = strip.mesh(&source);
            let p = glam::Vec2::from_array(xy);
            assert!((18.0..19.5).contains(&mesh.sample(p).unwrap()));
            assert!(!mesh.indices.is_empty());
        }
        let east = Rect {
            min: origin + DVec2::new(256., 0.),
            max: origin + DVec2::new(512., 256.),
        };
        let after = sites(std::slice::from_ref(&source), &[source.rect, east]);
        let after = eligible(&after, &Snapshot::default(), origin);
        assert_eq!(after.len(), 52);
        assert!(after.iter().all(|s| s.side != 1));
    }
}

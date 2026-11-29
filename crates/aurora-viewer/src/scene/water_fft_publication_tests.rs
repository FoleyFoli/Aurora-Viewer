//! Actual FftWater publication with real headless arena/record mirrors. Only failure injection is mocked.
use super::*;
use aurora_render::{
    arena::{GeometryArena, RecordStore},
    wgpu,
    upload::UploadQueue,
    writes::GpuWrites,
};
struct Gpu {
    device: wgpu::Device,
    arena: GeometryArena,
    records: RecordStore,
    writes: GpuWrites,
    uploads: UploadQueue,
    live: HashMap<u32, MeshAlloc>,
    calls: usize,
    fail: Option<usize>,
    templates: usize,
    freed: Vec<MeshAlloc>,
}
impl Gpu {
    fn new() -> Self {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let instance = wgpu::Instance::default();
        let adapter = rt.block_on(instance.request_adapter(&Default::default())).unwrap();
        let (device, _) = rt.block_on(adapter.request_device(&Default::default())).unwrap();
        eprintln!("publication real headless arena {:?}", adapter.get_info());
        let arena = GeometryArena::new(&device, device.limits().max_buffer_size);
        let records = RecordStore::new(&device);
        let uploads = UploadQueue::new(&device, true);
        Self {
            device,
            arena,
            records,
            writes: Default::default(),
            uploads,
            live: HashMap::new(),
            calls: 0,
            fail: None,
            templates: 0,
            freed: vec![],
        }
    }
    fn quad(&mut self) -> MeshAlloc {
        let (v, i) = mesh_data(1, 1);
        self.upload_mesh(&v, &i).unwrap()
    }
    fn fail_after(&mut self, n: usize) {
        self.fail = Some(self.calls + n);
    }
}
impl Resources for Gpu {
    fn upload_mesh(&mut self, v: &[Vertex], i: &[u16]) -> Option<MeshAlloc> {
        self.calls += 1;
        if self.fail == Some(self.calls) {
            self.fail = None;
            return None;
        }
        let m = self.arena.alloc(&self.device, &mut self.writes, &mut self.uploads, v, None, i)?;
        assert!(self.live.insert(m.vertex_offset, m).is_none());
        if v.len() == 65 * 65 || v.len() == 129 * 129 {
            self.templates += 1;
        }
        Some(m)
    }
    fn free_mesh(&mut self, m: MeshAlloc) {
        assert_eq!(self.live.remove(&m.vertex_offset), Some(m), "free must use FULL owned allocation");
        self.arena.free(m);
        self.freed.push(m);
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
fn region(w: f32, h: f32, z: f32) -> Vec<Tile> {
    vec![Tile {
        origin: Vec3::new(0., 0., z),
        size: Vec2::new(w, h),
        record: 0,
        mesh: None,
        patches: vec![],
    }]
}
fn assert_emergency(w: &FftWater, g: &Gpu, regions: &[Tile], height: f32, quad: MeshAlloc) {
    let mut tiles = owned_tiles(&sources(regions, height, false));
    tiles.extend(horizon_tiles(regions, height));
    assert!(w.key.is_none() && !w.distant_ready && w.trace.resident);
    assert_eq!(w.draws.len(), tiles.len());
    assert_eq!(w.trace.draws as usize, tiles.len());
    assert_eq!(w.trace.dense, 0);
    assert_eq!(g.records.live() as usize, tiles.len(), "no unused stale candidate records");
    for (d, t) in w.draws.iter().zip(&tiles) {
        assert_eq!(d.rect.origin, t.origin);
        assert_eq!(d.rect.size, t.size);
        assert_eq!(d.mesh, quad);
        let r = g.records.get(d.record).unwrap();
        assert_eq!(r.flags, [0, 0, 0, reusable::EMERGENCY_FLAT_MODE]);
        assert_eq!(
            r.model,
            (Mat4::from_translation(t.origin) * Mat4::from_scale(t.size.extend(1.))).to_cols_array_2d()
        );
    }
}
#[test]
fn water_reusable_production_fault_startup_partial_stage_and_missing_quad() {
    let (_, scene, _, _) = super::super::super::picking::tests::scene_with_two_objects();
    let mut g = Gpu::new();
    let quad = g.quad();
    let eye = Vec3::new(128., 128., 22.);
    let regions = region(256., 256., 20.);
    for nth in [1, 2] {
        let mut w = FftWater::default();
        g.fail_after(nth);
        let before = g.live.len();
        w.sync(&mut g, &regions, 20., false, 1, eye, 0, false, &scene.jobs, Some(quad));
        assert_emergency(&w, &g, &regions, 20., quad);
        assert_eq!(g.live.len(), before, "new staged uploads all freed");
        w.sync(&mut g, &regions, 20., false, 1, eye, 0, false, &scene.jobs, Some(quad));
        assert!(w.key.is_some() && !w.distant_ready);
        for draw in &w.draws {
            let expected = if draw.rect.dense { REFINED_MODE } else { 0 };
            assert_eq!(g.records.get(draw.record).unwrap().flags[3], expected);
        }
        w.clear(&mut g);
        assert_eq!(g.live.len(), 1);
    }
    let mut startup = FftWater {
        template_work: reusable::Work::prepared(),
        ..Default::default()
    };
    g.fail_after(3); // Both templates uploaded; the first required near allocation fails.
    startup.sync(&mut g, &regions, 20., false, 1, eye, 0, true, &scene.jobs, Some(quad));
    assert_emergency(&startup, &g, &regions, 20., quad);
    assert_eq!(g.live.len(), 3);
    startup.sync(&mut g, &regions, 20., false, 1, eye, 0, true, &scene.jobs, Some(quad));
    assert!(startup.distant_ready);
    startup.clear(&mut g);
    assert_eq!(g.live.len(), 1);
    let mut w = FftWater::default();
    g.fail_after(1);
    w.sync(&mut g, &regions, 20., false, 1, eye, 0, false, &scene.jobs, None);
    assert!(w.key.is_none() && w.draws.is_empty() && !w.trace.resident && !w.distant_ready);
    w.clear(&mut g);
    assert!(g.live.contains_key(&quad.vertex_offset));
    g.free_mesh(quad);
}
#[test]
fn water_reusable_production_fault_source_quality_and_teleport_recovery() {
    let (_, scene, _, _) = super::super::super::picking::tests::scene_with_two_objects();
    let mut g = Gpu::new();
    let quad = g.quad();
    let initial = region(256., 256., 20.);
    let eye = Vec3::new(128., 128., 22.);
    for scenario in 0..3 {
        let mut w = FftWater {
            template_work: reusable::Work::prepared(),
            ..Default::default()
        };
        w.sync(&mut g, &initial, 20., false, 1, eye, 0, true, &scene.jobs, Some(quad));
        assert!(w.distant_ready);
        let regions = if scenario == 0 {
            region(257., 319., 23.)
        } else {
            region(256., 256., 21.)
        };
        let next_eye = if scenario == 2 { Vec3::new(-2304., 4096., 24.) } else { eye };
        let quality = if scenario == 0 { 0 } else { 3 };
        g.fail_after(1);
        let live_before = g.live.len();
        w.sync(&mut g, &regions, 21., false, 2, next_eye, quality, true, &scene.jobs, Some(quad));
        assert_emergency(&w, &g, &regions, 21., quad);
        assert_eq!(live_before, g.live.len());
        w.sync(&mut g, &regions, 21., false, 2, next_eye, quality, true, &scene.jobs, Some(quad));
        assert!(w.key.is_some() && w.distant_ready);
        assert!(
            w.draws
                .iter()
                .all(|d| g.records.get(d.record).unwrap().flags[3] != reusable::EMERGENCY_FLAT_MODE)
        );
        if scenario == 2 {
            g.fail_after(1);
            w.sync(&mut g, &regions, 21., false, 3, next_eye, 2, true, &scene.jobs, None);
            assert!(
                w.draws.is_empty() && w.key.is_none() && !w.trace.resident && !w.distant_ready,
                "no borrowed quad means invalidate stale live water"
            );
            w.sync(&mut g, &regions, 21., false, 3, next_eye, 2, true, &scene.jobs, Some(quad));
            assert!(w.distant_ready);
        }
        w.clear(&mut g);
        assert_eq!(g.live.len(), 1, "borrowed quad never freed");
    }
    g.free_mesh(quad);
}
#[test]
fn water_reusable_production_fault_second_template_upload_uses_current_baseline() {
    let (_, scene, _, _) = super::super::super::picking::tests::scene_with_two_objects();
    let mut g = Gpu::new();
    let quad = g.quad();
    let mut w = FftWater {
        template_work: reusable::Work::prepared(),
        ..Default::default()
    };
    let regions = region(256., 256., 20.);
    let eye = Vec3::new(128., 128., 22.);
    g.fail_after(2);
    w.sync(&mut g, &regions, 20., false, 1, eye, 0, true, &scene.jobs, Some(quad));
    assert!(w.key.is_some() && !w.distant_ready);
    for draw in &w.draws {
        let expected = if draw.rect.dense { REFINED_MODE } else { 0 };
        assert_eq!(g.records.get(draw.record).unwrap().flags[3], expected);
    }
    assert!(g.freed.iter().any(|m| m.vertex_count == 65 * 65 && m.index_count == 64 * 64 * 6));
    w.sync(&mut g, &regions, 20., false, 1, eye, 0, true, &scene.jobs, Some(quad));
    assert!(w.distant_ready);
    w.clear(&mut g);
    assert_eq!(g.live.len(), 1);
    assert!(
        g.freed
            .iter()
            .any(|m| m.vertex_count == 129 * 129 && m.index_count == 128 * 128 * 6)
    );
    g.free_mesh(quad);
}
#[test]
#[ignore = "requires preserved recorded camera fixtures"]
fn water_reusable_production_recorded_publication_upload_counts() {
    let (_, scene, _, _) = super::super::super::picking::tests::scene_with_two_objects();
    let mut g = Gpu::new();
    let quad = g.quad();
    let regions = region(256., 256., 20.);
    for var in ["AURORA_TEST_CAMERA_REPLAY", "AURORA_TEST_CAMERA_PREVIOUS"] {
        let frames: Vec<serde_json::Value> = serde_json::from_slice(&std::fs::read(std::env::var(var).unwrap()).unwrap()).unwrap();
        let before = g.templates;
        let mut w = FftWater {
            template_work: reusable::Work::prepared(),
            ..Default::default()
        };
        let start = std::time::Instant::now();
        for f in &frames {
            let eye = Vec3::new(
                f32::from_bits(f["camera"][0].as_u64().unwrap() as u32),
                f32::from_bits(f["camera"][1].as_u64().unwrap() as u32),
                22.,
            );
            w.sync(&mut g, &regions, 20., false, 1, eye, 1, true, &scene.jobs, Some(quad));
            assert!(w.distant_ready);
            assert_eq!(g.templates - before, 2);
            g.writes.clear();
        }
        eprintln!(
            "REUSABLE_PUBLICATION var={var} frames={} template_uploads={} camera_template_uploads=0 total={:?}",
            frames.len(),
            g.templates - before,
            start.elapsed()
        );
        w.clear(&mut g);
        assert_eq!(g.live.len(), 1);
    }
    g.free_mesh(quad);
}

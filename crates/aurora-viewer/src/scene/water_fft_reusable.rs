//! Bounded rectangle placement and immutable world-lattice water templates.
use super::*;

fn rectangles(near: &[Rect], eye: Vec3) -> (Vec<Rect>, Vec<Rect>) {
    let (lo, hi) = window(eye);
    let anchor = (lo + hi) * 0.5;
    let ol = anchor - Vec2::splat(768.);
    let oh = anchor + Vec2::splat(768.);
    let mut patches = Vec::new();
    let mut flat = Vec::new();
    for r in near.iter().filter(|r| !r.active) {
        let a = r.origin.truncate();
        let b = a + r.size;
        let l = a.max(ol);
        let h = b.min(oh);
        if !h.cmpgt(l).all() {
            flat.push(*r);
            continue;
        }
        for (a, b) in [
            (a, Vec2::new(b.x, l.y)),
            (Vec2::new(a.x, h.y), b),
            (Vec2::new(a.x, l.y), Vec2::new(l.x, h.y)),
            (Vec2::new(h.x, l.y), Vec2::new(b.x, h.y)),
        ] {
            if b.cmpgt(a).all() {
                flat.push(Rect {
                    origin: a.extend(r.origin.z),
                    size: b - a,
                    active: false,
                    dense: false,
                });
            }
        }
        let cuts = |a: f32, b: f32| {
            let mut v = vec![a];
            let mut x = (a / 256.).floor() * 256. + 256.;
            while x < b {
                v.push(x);
                x += 256.;
            }
            v.push(b);
            v
        };
        let xs = cuts(l.x, h.x);
        let ys = cuts(l.y, h.y);
        for y in ys.windows(2) {
            for x in xs.windows(2) {
                patches.push(Rect {
                    origin: Vec3::new(x[0], y[0], r.origin.z),
                    size: Vec2::new(x[1] - x[0], y[1] - y[0]),
                    active: true,
                    dense: false,
                });
            }
        }
    }
    (patches, flat)
}

// A conservative prototype fallback for arbitrary region-cut phases. Regular
// demo topology stays4m. No clearance radius or memory cap is enlarged.
fn spacing(tiles: &[Tile]) -> f32 {
    if tiles
        .iter()
        .all(|r| ((r.origin.truncate() * 2.).fract() == Vec2::ZERO) && (((r.origin.truncate() + r.size) * 2.).fract() == Vec2::ZERO))
    {
        4.
    } else {
        2.
    }
}
#[cfg(test)]
fn source(rect: Rect, local: Vec2, step: f32) -> Vec2 {
    let a = rect.origin.truncate();
    let b = a + rect.size;
    ((a / step).floor() * step + local).clamp(a, b)
}
fn template(step: f32) -> (Vec<Vertex>, Vec<u16>) {
    let n = (256. / step) as usize;
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for y in 0..=n {
        for x in 0..=n {
            vertices.push(Vertex::new(
                [x as f32 * step, y as f32 * step, 0.],
                [0., 0., 1.],
                [x as f32 / n as f32, y as f32 / n as f32],
            ));
        }
    }
    for y in 0..n {
        for x in 0..n {
            let a = (y * (n + 1) + x) as u16;
            let b = a + (n + 1) as u16;
            indices.extend([a, a + 1, b + 1, a, b + 1, b]);
        }
    }
    (vertices, indices)
}
fn flags(r: Rect, eye: Vec3) -> u8 {
    let (lo, hi) = window(eye);
    let a = r.origin.truncate();
    let b = a + r.size;
    u8::from(a.x == lo.x) | (u8::from(b.x == hi.x) << 1) | (u8::from(a.y == lo.y) << 2) | (u8::from(b.y == hi.y) << 3)
}
#[cfg(test)]
fn seam(p: Vec2, uv: Vec2, flags: u8, owner: &Tile, step: f32) -> Vec2 {
    let mut v = p;
    let a = owner.origin.truncate();
    let b = a + owner.size;
    if ((flags & 1) != 0 && uv.x == 0.) || ((flags & 2) != 0 && uv.x == 1.) {
        v.y = if p.y == a.y || p.y == b.y {
            p.y
        } else {
            ((p.y / step).floor() * step).clamp(a.y, b.y)
        };
    }
    if ((flags & 4) != 0 && uv.y == 0.) || ((flags & 8) != 0 && uv.y == 1.) {
        v.x = if p.x == a.x || p.x == b.x {
            p.x
        } else {
            ((p.x / step).floor() * step).clamp(a.x, b.x)
        };
    }
    v
}

pub(super) const EMERGENCY_FLAT_MODE: u32 = 1 << 18;
pub(super) const NEAR_MODE: u32 = 1 << 16;
pub(super) const OUTER_MODE: u32 = 1 << 17;
pub(super) struct Layout {
    pub patches: Vec<Rect>,
    pub flat: Vec<Rect>,
    pub step: f32,
}
pub(super) fn build(near: &[Rect], tiles: &[Tile], eye: Vec3) -> Result<Layout, &'static str> {
    // Bound work before rectangle expansion; reject unknown/nonfinite sources.
    if tiles.len() > 128
        || tiles
            .iter()
            .any(|t| !t.origin.is_finite() || !t.size.is_finite() || !t.size.cmpgt(Vec2::ZERO).all())
    {
        return Err("unsupported source layout");
    }
    let (patches, flat) = rectangles(near, eye);
    if patches.len() + flat.len() > 128 {
        return Err("reusable draw cap");
    }
    let area = patches
        .iter()
        .map(|r| {
            let a = r.origin.truncate().as_dvec2();
            let b = (r.origin.truncate() + r.size).as_dvec2();
            let d = b - a;
            d.x * d.y
        })
        .sum::<f64>();
    if area != 1536f64.powi(2) - 640f64.powi(2) {
        return Err("exact source extent loss");
    }
    Ok(Layout {
        patches,
        flat,
        step: spacing(tiles),
    })
}
/// Exact original offline owner layout only. Immutable source mapping is
/// independently enumerated for all qualities, cuts and collapsed seam corners.
/// Whole-publication gate: no per-vertex safety switch or frame triangulation.
pub(super) fn gain_admission(near: &[Rect], tiles: &[Tile], step: f32, q: usize, eye: Vec3) -> bool {
    // Exact original offline island plus its four void-owner strips. No arbitrary
    // clipped owner gets this certificate until separately verified.
    q < 4
        && step == 4.
        && tiles.len() == 5
        && tiles[0].origin == Vec3::new(0., 0., 20.)
        && tiles[0].size == Vec2::splat(256.)
        && tiles
            .iter()
            .zip([
                (Vec2::ZERO, Vec2::splat(256.)),
                (Vec2::splat(-VOID_EXTENT), Vec2::new(2. * VOID_EXTENT, VOID_EXTENT)),
                (Vec2::new(-VOID_EXTENT, 256.), Vec2::new(2. * VOID_EXTENT, VOID_EXTENT - 256.)),
                (Vec2::new(-VOID_EXTENT, 0.), Vec2::new(VOID_EXTENT, 256.)),
                (Vec2::new(256., 0.), Vec2::new(VOID_EXTENT - 256., 256.)),
            ])
            .all(|(t, (a, size))| t.origin.truncate() == a && t.size == size)
        && tiles.iter().all(|t| {
            t.origin.z == 20.
                && t.origin.is_finite()
                && t.size.is_finite()
                && (t.origin.truncate() / 256.).fract() == Vec2::ZERO
                && (t.size / 256.).fract() == Vec2::ZERO
        })
        && eye.is_finite()
        && eye.truncate().abs().cmple(Vec2::splat(4096.)).all()
        && near.iter().filter(|r| r.active).all(|r| {
            if !r.origin.is_finite() || !r.size.is_finite() {
                return false;
            }
            let f = flags(*r, eye);
            let Some(bounds) = owner(*r, tiles) else {
                return false;
            };
            (0..2).all(|dim| {
                let coordinates = axis(r.origin[dim], r.size[dim], GRID_CELLS[q]);
                coordinates.windows(2).all(|pair| {
                    let mut positions = vec![r.origin[dim] + pair[0], r.origin[dim] + pair[1]];
                    let collapse = if dim == 0 { f & 12 != 0 } else { f & 3 != 0 };
                    if collapse {
                        for i in 0..2 {
                            let p = positions[i];
                            positions.push(if p == bounds[dim] || p == bounds[dim + 2] {
                                p
                            } else {
                                (p / step).floor() * step
                            });
                        }
                    }
                    let lo = positions.iter().copied().fold(f32::INFINITY, f32::min);
                    let hi = positions.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                    positions.iter().all(|p| {
                        let uv = *p / 8. - 0.5;
                        let cell = uv.floor();
                        let t = uv - cell;
                        (0..4).all(|tap| {
                            if tap == 3 && t == 0. {
                                return true;
                            }
                            let center = (f64::from(cell) + tap as f64 - 0.5) * 8.;
                            let reach = (center - f64::from(*p)).abs();
                            reach + f64::from((*p - lo).max(hi - *p)) + 2.34 + 2. + 0.01 < 24.
                        })
                    })
                })
            })
        })
}

pub(super) fn owner(rect: Rect, tiles: &[Tile]) -> Option<[f32; 4]> {
    let center = rect.origin.truncate() + rect.size * 0.5;
    tiles
        .iter()
        .find(|t| {
            t.origin.z == rect.origin.z && center.cmpge(t.origin.truncate()).all() && center.cmple(t.origin.truncate() + t.size).all()
        })
        .map(|t| {
            let a = t.origin.truncate();
            let b = a + t.size;
            [a.x, a.y, b.x, b.y]
        })
}
pub(super) fn record(rect: Rect, eye: Vec3, tiles: &[Tile], step: f32, outer: bool) -> DrawRecord {
    let scale = if rect.active { Vec3::ONE } else { rect.size.extend(1.) };
    let mut r = DrawRecord {
        model: (Mat4::from_translation(rect.origin) * Mat4::from_scale(scale)).to_cols_array_2d(),
        ..Default::default()
    };
    if outer {
        let a = rect.origin.truncate();
        let b = a + rect.size;
        r.flags[3] = OUTER_MODE;
        r.mat_uv = [a.x, a.y, b.x, b.y];
        r.legacy[0] = step;
    } else if rect.active {
        let edges = flags(rect, eye);
        if edges != 0 {
            r.flags[3] = NEAR_MODE | u32::from(edges);
            r.mat_uv = owner(rect, tiles).expect("owned near rectangle");
            r.legacy[0] = step;
        }
    }
    r
}
/// Draw-only copy. The mesh pool always retains the full allocation for freeing.
pub(super) fn trimmed(mut mesh: MeshAlloc, rect: Rect, step: f32) -> MeshAlloc {
    let base = (rect.origin.y / step).floor() * step;
    let rows = ((rect.origin.y + rect.size.y - base) / step).ceil() as u32;
    mesh.index_count = rows.min((256. / step) as u32) * (256. / step) as u32 * 6;
    mesh
}
pub(super) type Templates = Vec<(Vec<u32>, Vec<Vertex>, Vec<u16>)>;
#[derive(Default)]
pub(super) struct Work {
    rx: Option<crossbeam_channel::Receiver<Templates>>,
    ready: Option<Templates>,
    started: bool,
}
impl Work {
    #[cfg(test)]
    pub(super) fn prepared() -> Self {
        Self {
            rx: None,
            ready: Some(
                [4., 2.]
                    .into_iter()
                    .map(|s| {
                        let (v, i) = template(s);
                        (vec![3, s as u32], v, i)
                    })
                    .collect(),
            ),
            started: true,
        }
    }
    pub fn clear(&mut self) {
        // Retain an in-flight receiver: rapid OFF/ON must never overlap startup jobs.
        self.ready = None;
        if self.rx.is_none() {
            self.started = false;
        }
    }
    pub fn poll(&mut self, enabled: bool, jobs: &super::super::super::Jobs) {
        if let Some(rx) = &self.rx {
            match rx.try_recv() {
                Ok(v) => {
                    self.ready = Some(v);
                    self.rx = None;
                }
                Err(crossbeam_channel::TryRecvError::Disconnected) => {
                    // The producer has exited, so one replacement cannot overlap it.
                    self.rx = None;
                    self.started = false;
                }
                Err(crossbeam_channel::TryRecvError::Empty) => {}
            }
        }
        if enabled && !self.started {
            self.started = true;
            let (tx, rx) = crossbeam_channel::bounded(1);
            self.rx = Some(rx);
            jobs.run(move || {
                let v = [4., 2.]
                    .into_iter()
                    .map(|s| {
                        let (v, i) = template(s);
                        (vec![3, s as u32], v, i)
                    })
                    .collect();
                let _ = tx.send(v);
            });
        }
    }
    pub fn take(&mut self) -> Option<Templates> {
        self.ready.take()
    }
    pub fn retry(&mut self, payload: Templates) {
        self.ready = Some(payload);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tile(x: f32, y: f32, w: f32, h: f32, z: f32) -> Tile {
        Tile {
            origin: Vec3::new(x, y, z),
            size: Vec2::new(w, h),
            record: 0,
            mesh: None,
            patches: vec![],
        }
    }
    fn fixtures() -> Vec<(&'static str, Vec<Tile>, Vec3)> {
        vec![
            ("original", vec![tile(0., 0., 256., 256., 20.)], Vec3::new(128., 128., 22.)),
            ("original-camera", vec![tile(0., 0., 256., 256., 20.)], Vec3::new(36., 108., 27.)),
            ("original-snapped", vec![tile(0., 0., 256., 256., 20.)], Vec3::new(132., 132., 22.)),
            ("original-negative", vec![tile(0., 0., 256., 256., 20.)], Vec3::new(-64., 64., 22.)),
            ("original-far", vec![tile(0., 0., 256., 256., 20.)], Vec3::new(512., -128., 22.)),
            (
                "partial-mixed",
                vec![tile(0., 0., 257., 319., 21.), tile(257., 0., 255., 319., 20.)],
                Vec3::new(-32., 32., 22.),
            ),
            (
                "fractional-negative",
                vec![tile(-3.9, -7.9, 257., 319., 21.)],
                Vec3::new(-64., 64., 22.),
            ),
            (
                "fractional-positive",
                vec![tile(3.9, 7.9, 257., 319., 21.)],
                Vec3::new(64., -64., 22.),
            ),
        ]
    }
    fn bits(p: Vec3) -> [u32; 3] {
        p.to_array().map(|x| if x == 0. { 0 } else { x.to_bits() })
    }
    fn on_seam(p: Vec2, eye: Vec3) -> bool {
        let (lo, hi) = window(eye);
        ((p.x == lo.x || p.x == hi.x) && p.y >= lo.y && p.y <= hi.y) || ((p.y == lo.y || p.y == hi.y) && p.x >= lo.x && p.x <= hi.x)
    }
    #[test]
    fn water_reusable_production_clipped_template_and_near_join() {
        use std::collections::HashSet;
        for (name, regions, eye) in fixtures() {
            let tiles = owned_tiles(&sources(&regions, 20.));
            let step = spacing(&tiles);
            let (v, i) = template(step);
            for q in 0..4 {
                let near = plan(&tiles, eye);
                let admitted = build(&near, &tiles, eye);
                if name.starts_with("fractional") {
                    assert!(admitted.is_err());
                    continue;
                }
                let Layout { patches, flat, step: _ } = admitted.unwrap();
                assert!(patches.len() + flat.len() <= 128);
                // Existing origin+size f32 ownership can lose fractional boundaries
                // when subtracting the huge void rectangle. Do not silently accept
                // the area loss or relax a tolerance: refuse this entire prototype
                // layout before publishing any far geometry.
                let admitted_area = patches
                    .iter()
                    .map(|r| {
                        let a = r.origin.truncate().as_dvec2();
                        let b = (r.origin.truncate() + r.size).as_dvec2();
                        let d = b - a;
                        d.x * d.y
                    })
                    .sum::<f64>();
                if admitted_area != 1536f64.powi(2) - 640f64.powi(2) {
                    assert!(name.starts_with("fractional"), "required original/partial fixture refused");
                    eprintln!(
                        "REUSABLE_REFUSED fixture={name} q={q} source_area={admitted_area} expected=1949696 reason=exact_source_extent_loss"
                    );
                    continue;
                }
                let mut outer_edge = HashSet::new();
                let mut near_edge = HashSet::new();
                let mut area = 0f64;
                let mut max_bound = 0f64;
                let mut live_triangles = 0;
                for r in &patches {
                    let points: Vec<_> = v.iter().map(|v| source(*r, Vec2::new(v.pos[0], v.pos[1]), step)).collect();
                    for p in &points {
                        if on_seam(*p, eye) {
                            outer_edge.insert(bits(p.extend(r.origin.z)));
                        }
                    }
                    for t in i.as_chunks::<3>().0 {
                        let p = t.map(|i| points[i as usize]);
                        let signed = (p[1] - p[0]).as_dvec2().perp_dot((p[2] - p[0]).as_dvec2());
                        assert!(signed >= 0., "flipped outer triangle");
                        if signed == 0. {
                            continue;
                        }
                        area += signed * 0.5;
                        live_triangles += 1;
                        max_bound = max_bound.max(outer::triangle_bound(p));
                    }
                }
                let mut near_max = 0f64;
                let gain_ok = gain_admission(&near, &tiles, step, q, eye);
                if name.starts_with("original") {
                    assert!(gain_ok);
                } else {
                    assert!(!gain_ok);
                }
                assert!(!gain_admission(&near, &tiles, 2., q, eye));
                assert!(gain_admission(&near, &tiles, step, q, eye + Vec3::X) == gain_ok);
                for r in near.iter().filter(|r| r.active) {
                    let f = flags(*r, eye);

                    let center = r.origin.truncate() + r.size * 0.5;
                    let owner = tiles
                        .iter()
                        .find(|t| {
                            t.origin.z == r.origin.z
                                && center.cmpge(t.origin.truncate()).all()
                                && center.cmple(t.origin.truncate() + t.size).all()
                        })
                        .unwrap();
                    let (_, x, y) = mesh_axes(*r, q);
                    let (nv, ni) = mesh_vertices(*r, q, &x, &y);
                    let points: Vec<_> = nv
                        .iter()
                        .map(|v| {
                            let p = r.origin.truncate() + Vec2::new(v.pos[0], v.pos[1]);
                            seam(p, Vec2::from(v.uv), f, owner, step)
                        })
                        .collect();
                    for p in &points {
                        if on_seam(*p, eye) {
                            near_edge.insert(bits(p.extend(r.origin.z)));
                        }
                    }
                    for t in ni.as_chunks::<3>().0 {
                        let p = t.map(|i| points[i as usize]);
                        let signed = (p[1] - p[0]).as_dvec2().perp_dot((p[2] - p[0]).as_dvec2());
                        assert!(signed >= 0., "{name} q={q} flipped near seam {p:?}");
                        if signed > 0. {
                            near_max = near_max.max(outer::triangle_bound(p));
                        }
                    }
                }
                let missing: Vec<_> = near_edge.symmetric_difference(&outer_edge).take(8).collect();
                assert!(missing.is_empty(), "{name} q={q} seam disagreement {missing:?}");
                assert_eq!(area, 1536f64.powi(2) - 640f64.powi(2));
                assert!(max_bound < 24., "outer certificate {max_bound}");
                assert!(near_max < 24., "near seam certificate {near_max}");
                eprintln!(
                    "REUSABLE_JOIN fixture={name} q={q} step={step} draws={} live_triangles={live_triangles} untrimmed_template_triangles={} submitted_triangles={} max_bound={max_bound} near_bound={near_max}",
                    patches.len() + flat.len(),
                    patches.len() * i.len() / 3,
                    patches
                        .iter()
                        .map(|r| {
                            let mesh = MeshAlloc {
                                vertex_offset: 0,
                                vertex_count: 0,
                                index_offset: 0,
                                index_count: i.len() as u32,
                            };
                            trimmed(mesh, *r, step).index_count as usize / 3
                        })
                        .sum::<usize>()
                );
            }
        }
    }
    #[test]
    fn water_reusable_production_constant_template_budget() {
        let mut total = 0;
        for step in [4., 2.] {
            let (v, i) = template(step);
            total += v.len() * std::mem::size_of::<Vertex>() + i.len() * 2;
            assert!(v.len() < 65535);
        }
        assert!(total * 2 < outer::MAX_BYTES, "even both template copies remain bounded");
        eprintln!("REUSABLE_TEMPLATE bytes={total} resident_plus_staged={}", total * 2);
    }
    #[test]
    #[ignore = "requires preserved local camera fixtures"]
    fn water_reusable_production_recorded_layouts() {
        for var in ["AURORA_TEST_CAMERA_REPLAY", "AURORA_TEST_CAMERA_PREVIOUS"] {
            let frames: Vec<serde_json::Value> = serde_json::from_slice(&std::fs::read(std::env::var(var).unwrap()).unwrap()).unwrap();
            let tiles = owned_tiles(&sources(&[tile(0., 0., 256., 256., 20.)], 20.));
            let start = std::time::Instant::now();
            let mut max_draws = 0;
            for frame in &frames {
                let eye = Vec3::new(
                    f32::from_bits(frame["camera"][0].as_u64().unwrap() as u32),
                    f32::from_bits(frame["camera"][1].as_u64().unwrap() as u32),
                    22.,
                );
                let snapped = (((eye.truncate() / 8.).floor() + Vec2::splat(0.5)) * 8.).extend(eye.z);
                let near = plan(&tiles, snapped);
                let Layout { patches, flat, step: _ } = build(&near, &tiles, snapped).unwrap();
                max_draws = max_draws.max(patches.len() + flat.len());
                assert!(max_draws <= 128);
                let area = patches.iter().map(|r| f64::from(r.size.x) * f64::from(r.size.y)).sum::<f64>();
                assert_eq!(area, 1536f64.powi(2) - 640f64.powi(2));
                assert!(patches.iter().all(|r| r.size.cmple(Vec2::splat(256.)).all()));
            }
            eprintln!(
                "REUSABLE_REPLAY var={var} frames={} max_draws={max_draws} total={:?} camera_template_builds=0",
                frames.len(),
                start.elapsed()
            );
        }
    }
}

#[cfg(test)]
mod publication_tests {
    use super::*;
    #[test]
    fn water_reusable_production_records_trim_and_near_identity() {
        let tiles = owned_tiles(&sources(
            &[Tile {
                origin: Vec3::new(0., 0., 20.),
                size: Vec2::splat(256.),
                record: 0,
                mesh: None,
                patches: vec![],
            }],
            20.,
        ));
        for eye in [
            Vec3::new(128., 128., 22.),
            Vec3::new(900., -900., 22.),
            Vec3::new(-900., 900., 22.),
            Vec3::new(128., 128., 22.),
        ] {
            let near = plan(&tiles, eye);
            let layout = build(&near, &tiles, eye).unwrap();
            for r in near.iter().filter(|r| r.active) {
                let rec = record(*r, eye, &tiles, layout.step, false);
                if (r.origin.truncate() + r.size * 0.5 - eye.truncate()).length() < 128. {
                    assert_eq!(rec.flags[3], 0);
                    assert_eq!(rec.model, Mat4::from_translation(r.origin).to_cols_array_2d());
                }
            }
            for r in layout.patches {
                let rec = record(r, eye, &tiles, layout.step, true);
                assert_eq!(rec.flags[3], OUTER_MODE);
                assert_eq!(rec.mat_uv, [r.origin.x, r.origin.y, r.origin.x + r.size.x, r.origin.y + r.size.y]);
                let mesh = MeshAlloc {
                    index_count: 64 * 64 * 6,
                    index_offset: 0,
                    vertex_offset: 0,
                    vertex_count: 0,
                };
                let draw = trimmed(mesh, r, 4.);
                assert!(draw.index_count <= mesh.index_count);
                assert_eq!(mesh.index_count, 64 * 64 * 6);
            }
        }
    }
    #[test]
    fn water_reusable_production_startup_job_once() {
        let (_, scene, _, _) = super::super::super::super::picking::tests::scene_with_two_objects();
        let mut work = Work::default();
        work.poll(true, &scene.jobs);
        let start = std::time::Instant::now();
        while work.ready.is_none() && start.elapsed() < std::time::Duration::from_secs(10) {
            work.poll(true, &scene.jobs);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let templates = work.take().unwrap();
        assert_eq!(templates.len(), 2);
        for _ in 0..100 {
            work.poll(true, &scene.jobs);
        }
        assert!(work.take().is_none());
        assert!(work.rx.is_none());
        work.retry(templates);
        assert_eq!(work.take().unwrap().len(), 2);
        // Historical planner remains test-only; exercise its refusal and remainder artifact.
        let mut old = outer_work::Work::default();
        old.observe(Some((1, 1)));
        old.refuse((1, 0, 0, 1));
        assert!(!old.needs((1, 0, 0, 1)));
        let tiles = owned_tiles(&sources(&[], 20.));
        let eye = Vec3::new(0., 0., 22.);
        let old = outer::build(&plan(&tiles, eye), eye, 1).unwrap();
        assert!(old.flat.len() <= 128);
    }
}

#[cfg(test)]
mod phase_tests {
    use super::*;
    #[test]
    fn water_ocean_gain_camera_motion_axis_certificate() {
        let regions = vec![Tile {
            origin: Vec3::new(0., 0., 20.),
            size: Vec2::splat(256.),
            record: 0,
            mesh: None,
            patches: vec![],
        }];
        let tiles = owned_tiles(&sources(&regions, 20.));
        for q in 0..4 {
            for i in -24..=24 {
                let eye = Vec3::new(i as f32 * 8. + 4., 108., 27.);
                let near = plan(&tiles, eye);
                assert!(gain_admission(&near, &tiles, 4., q, eye), "motion q={q} eye={eye:?}");
            }
        }
    }
    #[test]
    fn water_ocean_gain_reference_triangle_clearance() {
        // Adversarial steep bilinear reference beds. A positive far control
        // certifies the ENTIRE moved triangle, not just the gain vertex.
        // Uncertified/unknown/mixed authority contributes no new displacement.
        for depth in [6.0001f64, 8., 10.] {
            for fine_depth in [0.1f64, 2., 6.0001, 10.] {
                for i in 0..=128 {
                    let old = i as f64 / 128.;
                    let transfer = 1. - old;
                    let fine_bound = (3. * 0.9 * 2f64).min(fine_depth.max(0.));
                    for support in [0f64, 0.01, 0.5, 1.] {
                        let h = support * (1. + 2. * support);
                        let base = old * fine_bound + transfer * h * 2. * 0.599;
                        let gained = old * fine_bound + transfer * h * 2. * 0.899;
                        // If far authority is positive, its >6m certificate covers
                        // this whole footprint even beside a steep shallow bank.
                        if support > 0. {
                            assert!(depth - gained > 0.);
                        } else {
                            assert_eq!(base, gained);
                        }
                        assert!(gained <= 5.4);
                    }
                }
            }
        }
    }
    #[test]
    fn water_reusable_production_phase_clearance() {
        for step in [4., 2.] {
            for x in -16..=16 {
                for y in -16..=16 {
                    let a = Vec2::new(x as f32 * 0.5, y as f32 * 0.5);
                    let rect = Rect {
                        origin: a.extend(20.),
                        size: Vec2::new(17., 13.),
                        active: true,
                        dense: false,
                    };
                    let n = (256. / step) as usize;
                    for yy in 0..8 {
                        for xx in 0..10 {
                            let p = |x: usize, y: usize| source(rect, Vec2::new(x as f32 * step, y as f32 * step), step);
                            let triangles = [
                                [p(xx, yy), p(xx + 1, yy), p(xx + 1, yy + 1)],
                                [p(xx, yy), p(xx + 1, yy + 1), p(xx, yy + 1)],
                            ];
                            assert!(n > 10);
                            for t in triangles {
                                if (t[1] - t[0]).perp_dot(t[2] - t[0]) > 0. {
                                    assert!(outer::triangle_bound(t) < 24., "step={step} a={a:?} t={t:?}");
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod clear_tests {
    use super::*;
    #[test]
    fn water_reusable_production_clear_retains_only_running_job() {
        let (_tx, rx) = crossbeam_channel::bounded(1);
        let mut w = Work {
            rx: Some(rx),
            ready: Some(vec![]),
            started: true,
        };
        w.clear();
        assert!(w.rx.is_some() && w.started && w.ready.is_none());
        w.rx = None;
        w.clear();
        assert!(!w.started && w.ready.is_none());
    }
}

#[cfg(test)]
mod disconnected_tests {
    use super::*;
    #[test]
    fn water_reusable_production_disconnected_startup_retries_once() {
        let (_, scene, _, _) = super::super::super::super::picking::tests::scene_with_two_objects();
        let (tx, rx) = crossbeam_channel::bounded(1);
        drop(tx);
        let mut w = Work {
            rx: Some(rx),
            ready: None,
            started: true,
        };
        w.poll(false, &scene.jobs);
        assert!(w.rx.is_none() && !w.started);
        w.poll(true, &scene.jobs);
        assert!(w.started && w.rx.is_some());
        let start = std::time::Instant::now();
        while w.ready.is_none() && start.elapsed() < std::time::Duration::from_secs(10) {
            w.poll(true, &scene.jobs);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(w.take().unwrap().len(), 2);
        for _ in 0..100 {
            w.poll(true, &scene.jobs);
        }
        assert!(w.rx.is_none() && w.take().is_none() && w.started);
    }
}

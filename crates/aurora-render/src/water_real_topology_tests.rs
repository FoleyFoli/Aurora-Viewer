//! Test-only offline topology, copied verbatim and source-identity guarded.
use crate::Vertex;
use glam::{Mat4, Vec2, Vec3};
const VOID_CELLS: i32 = 4;
const VOID_EXTENT: f32 = 16384.0;
const FFT_HORIZON_EXTENT: f32 = 1_048_576.0;
const SUPPORT_HALF: f32 = 320.0;
const LOCAL_SIZE: f32 = 8.0;
const LOCAL_RADIUS: f32 = 12.0;
const GRID_CELLS: [usize; 4] = [32, 48, 64, 96];
const LOCAL_CELLS: [usize; 4] = GRID_CELLS;
const REFINED_MODE: u32 = 1 << 19;
struct Tile {
    origin: Vec3,
    size: Vec2,
    record: u32,
    mesh: Option<()>,
    patches: Vec<()>,
}
#[derive(Clone, Copy)]
struct Rect {
    origin: Vec3,
    size: Vec2,
    active: bool,
    dense: bool,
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
fn mesh_data(n: usize, edge: usize) -> (Vec<Vertex>, Vec<u16>) {
    let mut vertices = Vec::with_capacity((n + 1) * (n + 1));
    for y in 0..=n {
        for x in 0..=n {
            let (u, v) = mesh_uv(x, y, n, edge);
            vertices.push(Vertex::new([u, v, 0.0], [0.0, 0.0, 1.0], [u, v]));
        }
    }
    let mut indices = Vec::with_capacity(n * n * 6);
    for y in 0..n {
        for x in 0..n {
            let i = (y * (n + 1) + x) as u16;
            let j = i + (n + 1) as u16;
            indices.extend_from_slice(&[i, i + 1, j + 1, i, j + 1, j]);
        }
    }
    (vertices, indices)
}
fn local_is_dense(eye: Vec3, origin: Vec3, size: Vec2) -> bool {
    eye.distance(origin + size.extend(0.0) * 0.5) < LOCAL_RADIUS
}
fn mesh_uv(x: usize, y: usize, n: usize, edge: usize) -> (f32, f32) {
    let u = x as f32 / n as f32;
    let v = y as f32 / n as f32;
    if x == 0 || x == n || y == 0 || y == n {
        ((u * edge as f32).round() / edge as f32, (v * edge as f32).round() / edge as f32)
    } else {
        (u, v)
    }
}
pub(super) fn geometry(eye: Vec3, vp: Mat4) -> (Vec<Vertex>, Vec<u32>, Vec<crate::DrawRecord>, Vec<(u32, u32, u32)>) {
    geometry_quality(eye, vp, 1)
}
pub(super) fn geometry_quality(
    eye: Vec3,
    vp: Mat4,
    quality: usize,
) -> (Vec<Vertex>, Vec<u32>, Vec<crate::DrawRecord>, Vec<(u32, u32, u32)>) {
    let region = Tile {
        origin: Vec3::new(0.0, 0.0, 20.0),
        size: Vec2::splat(256.0),
        record: 0,
        patches: Vec::new(),
        mesh: None,
    };
    let snap = (eye.truncate() / LOCAL_SIZE).floor();
    let topology_eye = ((snap + Vec2::splat(0.5)) * LOCAL_SIZE).extend(eye.z);
    // The copied constructor-only fields are intentionally not renderer records here.
    assert_eq!(region.record, 0);
    assert!(region.patches.is_empty() && region.mesh.is_none());
    let regions = [region];
    let tiles = owned_tiles(&sources(&regions, 20.0, false));
    let mut rects = plan(&tiles, topology_eye);
    rects.extend(horizon_tiles(&regions, 20.0).iter().map(|t| Rect {
        origin: t.origin,
        size: t.size,
        active: false,
        dense: false,
    }));
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    let mut records = Vec::new();
    let mut draws = Vec::new();
    // Literal CullView reverse-Z frustum and FftWater::draws sphere test.
    let m = vp.transpose();
    let r0 = m.x_axis;
    let r1 = m.y_axis;
    let r2 = m.z_axis;
    let r3 = m.w_axis;
    let norm = |p: glam::Vec4| p / p.truncate().length().max(1e-6);
    let planes = [
        norm(r3 + r0),
        norm(r3 - r0),
        norm(r3 + r1),
        norm(r3 - r1),
        norm(r3 - r2),
        glam::Vec4::new(0.0, 0.0, 0.0, 1.0),
    ];
    let dense_origins: Vec<_> = rects.iter().filter(|rect| rect.dense).map(|rect| rect.origin).collect();
    for rect in rects {
        let (_, x, y) = mesh_axes(rect, quality);
        let (v, i) = mesh_vertices(rect, quality, &x, &y);
        let base = vertices.len() as u32;
        let first = indices.len() as u32;
        vertices.extend(v);
        indices.extend(i.into_iter().map(|j| base + u32::from(j)));
        let scale = if rect.active { Vec3::ONE } else { rect.size.extend(1.0) };
        let record = records.len() as u32;
        records.push(crate::DrawRecord {
            flags: [0, 0, 0, if rect.dense { refined_flags(rect.origin, &dense_origins) } else { 0 }],
            model: (Mat4::from_translation(rect.origin) * Mat4::from_scale(scale)).to_cols_array_2d(),
            ..Default::default()
        });
        let center = rect.origin + rect.size.extend(0.0) * 0.5;
        let radius = rect.size.length() * 0.5 + 6.2;
        if planes.iter().all(|p| p.truncate().dot(center) + p.w >= -radius) {
            draws.push((first, indices.len() as u32 - first, record));
        }
    }
    (vertices, indices, records, draws)
}
#[test]
fn water_real_topology_source_identity() {
    let source = include_str!("../../aurora-viewer/src/scene/water_fft_mesh.rs").replace("\r\n", "\n");
    let water = include_str!("../../aurora-viewer/src/scene/water.rs").replace("\r\n", "\n");
    let me = include_str!("water_real_topology_tests.rs").replace("\r\n", "\n");
    let compact = |s: &str| s.split_whitespace().collect::<String>();
    fn extract<'a>(s: &'a str, n: &str) -> &'a str {
        let a = s.find(&format!("fn {n}(")).or_else(|| s.find(&format!("fn {n}<"))).unwrap();
        let b = a + s[a..].find('{').unwrap();
        let mut depth = 1;
        let mut end = b + 1;
        while depth > 0 {
            let c = s.as_bytes()[end];
            if c == b'{' {
                depth += 1;
            }
            if c == b'}' {
                depth -= 1;
            }
            end += 1;
        }
        &s[a..end]
    }
    let crlf = source.replace("\n", "\r\n");
    assert_eq!(compact(extract(&source, "plan")), compact(extract(&crlf, "plan")));
    assert!(compact(&me).contains(&compact(extract(&source, "window"))));
    assert!(compact(&me).contains(&compact(extract(&source, "cuts"))));
    assert!(compact(&me).contains(&compact(extract(&source, "sources"))));
    for name in ["background_tile", "uncovered", "owned_tiles", "horizon_tiles", "refined_flags"] {
        assert_eq!(compact(extract(&me, name)), compact(extract(&source, name)), "{name}");
    }
    let extent = source.lines().find(|line| line.starts_with("const FFT_HORIZON_EXTENT:")).unwrap();
    assert!(me.lines().any(|line| line == extent));
    assert!(compact(&me).contains(&compact(extract(&source, "plan"))));
    assert!(compact(&me).contains(&compact(extract(&source, "plan_at"))));
    assert!(compact(&me).contains(&compact(extract(&source, "axis"))));
    assert!(compact(&me).contains(&compact(extract(&source, "mesh_axes"))));
    assert!(compact(&me).contains(&compact(extract(&source, "mesh_vertices"))));
    assert!(compact(&me).contains(&compact(extract(&water, "mesh_data"))));
    assert!(compact(&me).contains(&compact(extract(&water, "local_is_dense"))));
    assert!(compact(&me).contains(&compact(extract(&water, "mesh_uv"))));
}

#[test]
fn water_real_topology_draws_horizon_beyond_the_old_void() {
    let eye = Vec3::new(37., -51., 276.);
    let bearing = Vec2::new(0.6, 0.8);
    let vp = glam::camera::rh::proj::directx::perspective_infinite_reverse(60_f32.to_radians(), 16. / 9., 0.1)
        * glam::camera::rh::view::look_at_mat4(eye, eye + bearing.extend(0.), Vec3::Z);
    let (vertices, indices, records, draws) = geometry_quality(eye, vp, 0);
    let mut area = 0.;
    let mut count = 0;
    for rec in &records {
        let model = Mat4::from_cols_array_2d(&rec.model);
        let size = Vec2::new(model.x_axis.x, model.y_axis.y);
        if size.max_element() > 2. * VOID_EXTENT {
            assert_eq!(model.w_axis.z, 20.);
            assert!(size.cmpgt(Vec2::ZERO).all());
            area += f64::from(size.x) * f64::from(size.y);
            count += 1;
        }
    }
    assert_eq!(count, 4);
    assert_eq!(
        area,
        (2. * f64::from(FFT_HORIZON_EXTENT)).powi(2) - (2. * f64::from(VOID_EXTENT)).powi(2)
    );
    for far in [VOID_EXTENT - 1., VOID_EXTENT, VOID_EXTENT + 1., 100_001., FFT_HORIZON_EXTENT * 0.9] {
        // Cross the old north seam, away from the corner or quad diagonal.
        let point = Vec2::new(eye.x + (far - eye.y) * bearing.x / bearing.y, far);
        let mut hits = 0;
        for &(first, count, record) in &draws {
            let model = Mat4::from_cols_array_2d(&records[record as usize].model);
            // Dense mesh records have unit scale and cannot span this far ray.
            if model.x_axis.x == 1. && model.y_axis.y == 1. {
                continue;
            }
            let origin = model.w_axis.truncate().truncate();
            let end = origin + Vec2::new(model.x_axis.x, model.y_axis.y);
            if point.cmpge(origin).all() && point.cmplt(end).all() {
                assert_eq!(count, 6);
                let mut corners = 0u8;
                for &index in &indices[first as usize..(first + count) as usize] {
                    let [x, y, z] = vertices[index as usize].pos;
                    assert_eq!(z, 0.);
                    assert!([0., 1.].contains(&x) && [0., 1.].contains(&y));
                    corners |= 1 << ((x as u8) + 2 * (y as u8));
                }
                assert_eq!(corners, 15);
                hits += 1;
            }
        }
        assert_eq!(hits, 1, "replay coverage at y={far}");
    }
}

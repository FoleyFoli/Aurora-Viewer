//! Conforming4m outer meshes. Cell-edge union propagates refinement; every
//! ACTUAL rounded source triangle is independently certified before upload.
use super::*;
use std::collections::HashMap;
const MAX_CELLS: usize = 262144;
pub(super) const MAX_BYTES: usize = 4 * 1024 * 1024;
#[derive(Clone)]
pub(super) struct Layout {
    pub rect: Rect,
    pub key: Vec<u32>,
    pub displaced: bool,
}
pub(super) struct Payload {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u16>,
}
#[derive(Clone, Copy, Default, Debug)]
pub(super) struct Ledger {
    pub draws: usize,
    pub bytes: usize,
    pub vertices: usize,
    pub triangles: usize,
    pub passes: usize,
    pub max_bound: f64,
}
pub(super) struct Plan {
    pub layouts: Vec<Layout>,
    pub flat: Vec<Rect>,
    pub payloads: HashMap<Vec<u32>, Payload>,
    pub ledger: Ledger,
}
#[derive(Clone, Copy)]
struct Cell {
    a: Vec2,
    b: Vec2,
    patch: usize,
}
type Edges = HashMap<u32, Vec<f32>>;
fn insert(map: &mut Edges, k: f32, v: f32) {
    map.entry(k.to_bits()).or_default().push(v);
}
fn finish(map: &mut Edges) {
    for v in map.values_mut() {
        v.sort_by(f32::total_cmp);
        v.dedup();
    }
}
fn points(map: &Edges, k: f32, a: f32, b: f32) -> &[f32] {
    let v = &map[&k.to_bits()];
    &v[v.partition_point(|x| *x < a)..v.partition_point(|x| *x <= b)]
}

fn grid(a: f32, b: f32, step: f32) -> Vec<f32> {
    let mut out = vec![a];
    let mut p = (a / step).floor() * step + step;
    while p < b {
        out.push(p);
        p += step;
    }
    out.push(b);
    out
}
fn edges(cells: &[Cell], near: &[Rect], q: usize, lo: Vec2, hi: Vec2) -> (Edges, Edges) {
    let (mut vx, mut hy) = (Edges::new(), Edges::new());
    for c in cells {
        for x in [c.a.x, c.b.x] {
            insert(&mut vx, x, c.a.y);
            insert(&mut vx, x, c.b.y);
        }
        for y in [c.a.y, c.b.y] {
            insert(&mut hy, y, c.a.x);
            insert(&mut hy, y, c.b.x);
        }
    }
    for r in near.iter().filter(|r| r.active) {
        let a = r.origin.truncate();
        let b = a + r.size;
        for x in [lo.x, hi.x] {
            if a.x == x || b.x == x {
                for p in axis(a.y, r.size.y, GRID_CELLS[q]) {
                    insert(&mut vx, x, seam_position(a.y, r.size.y, p));
                }
            }
        }
        for y in [lo.y, hi.y] {
            if a.y == y || b.y == y {
                for p in axis(a.x, r.size.x, GRID_CELLS[q]) {
                    insert(&mut hy, y, seam_position(a.x, r.size.x, p));
                }
            }
        }
    }
    finish(&mut vx);
    finish(&mut hy);
    (vx, hy)
}
fn boundary(c: Cell, v: &Edges, h: &Edges) -> Vec<Vec2> {
    let mut p = Vec::with_capacity(8);
    for x in points(h, c.a.y, c.a.x, c.b.x).iter().copied() {
        p.push(Vec2::new(x, c.a.y));
    }
    for y in points(v, c.b.x, c.a.y, c.b.y).iter().copied().skip(1) {
        p.push(Vec2::new(c.b.x, y));
    }
    for x in points(h, c.b.y, c.a.x, c.b.x).iter().copied().rev().skip(1) {
        p.push(Vec2::new(x, c.b.y));
    }
    let left = points(v, c.a.x, c.a.y, c.b.y);
    let n = left.len();
    for y in left.iter().copied().rev().skip(1).take(n.saturating_sub(2)) {
        p.push(Vec2::new(c.a.x, y));
    }
    p
}
/// Same f32 phase/floor and positive cubic taps as the shader; arithmetic after
/// phase detection is f64. Explicit1cm outward allowance, strict24m comparison.
pub(super) fn triangle_bound(p: [Vec2; 3]) -> f64 {
    let lo = p[0].min(p[1]).min(p[2]);
    let hi = p[0].max(p[1]).max(p[2]);
    if p.iter().all(|v| (*v / 4.).fract() == Vec2::ZERO) && (hi - lo).cmple(Vec2::splat(4.)).all() {
        return 12. + f64::from((hi - lo).max_element()) + 2.34 + 2. + 0.01;
    }
    let mut worst = 0f64;
    for v in p {
        for axis in 0..2 {
            let uv = v[axis] / 8. - 0.5;
            let base = uv.floor();
            let t = uv - base;
            let u = 1. - t;
            let weights = [
                u * u * u / 6.,
                (3. * t * t * t - 6. * t * t + 4.) / 6.,
                (-3. * t * t * t + 3. * t * t + 3. * t + 1.) / 6.,
                t * t * t / 6.,
            ];
            for (i, w) in weights.into_iter().enumerate() {
                if w > 0. {
                    let center = (f64::from(base) + i as f64 - 1. + 0.5) * 8.;
                    let reach = (center - f64::from(v[axis])).abs();
                    let span = (f64::from(v[axis]) - f64::from(lo[axis]))
                        .abs()
                        .max((f64::from(hi[axis]) - f64::from(v[axis])).abs());
                    worst = worst.max(reach + span + 2.34 + 2. + 0.01);
                }
            }
        }
    }
    worst
}
fn triangles<'a>(c: Cell, ring: &'a [Vec2]) -> impl Iterator<Item = [Vec2; 3]> + 'a {
    let center = (c.a + c.b) * 0.5;
    let count = if ring.len() == 4 { 2 } else { ring.len() };
    (0..count).map(move |i| {
        if ring.len() == 4 {
            [ring[0], ring[i + 1], ring[i + 2]]
        } else {
            [center, ring[i], ring[(i + 1) % ring.len()]]
        }
    })
}

fn split(a: f32, b: f32, q: usize, near: bool) -> Option<f32> {
    let mid = (a + b) * 0.5;
    if !near {
        return (mid > a && mid < b).then_some(mid);
    }
    axis(a, b - a, GRID_CELLS[q])
        .into_iter()
        .map(|p| a + p)
        .filter(|p| *p > a && *p < b)
        .min_by(|x, y| (x - mid).abs().total_cmp(&(y - mid).abs()))
}
pub(super) fn build(near: &[Rect], eye: Vec3, q: usize) -> Result<Plan, &'static str> {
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
        let mut add_flat = |a: Vec2, b: Vec2| {
            if b.cmpgt(a).all() {
                flat.push(Rect {
                    origin: a.extend(r.origin.z),
                    size: b - a,
                    active: false,
                    dense: false,
                });
            }
        };
        if !h.cmpgt(l).all() {
            flat.push(*r);
            continue;
        }
        add_flat(a, Vec2::new(b.x, l.y));
        add_flat(Vec2::new(a.x, h.y), b);
        add_flat(Vec2::new(a.x, l.y), Vec2::new(l.x, h.y));
        add_flat(Vec2::new(h.x, l.y), Vec2::new(b.x, h.y));
        let xs = grid(l.x, h.x, 256.);
        let ys = grid(l.y, h.y, 256.);
        for yy in ys.windows(2) {
            for xx in xs.windows(2) {
                patches.push(Rect {
                    origin: Vec3::new(xx[0], yy[0], r.origin.z),
                    size: Vec2::new(xx[1] - xx[0], yy[1] - yy[0]),
                    active: true,
                    dense: false,
                });
            }
        }
    }
    if patches.len() > 128 {
        return Err("outer draw cap");
    }
    let mut cells = Vec::new();
    for (patch, r) in patches.iter().enumerate() {
        let a = r.origin.truncate();
        let b = a + r.size;
        let xs = grid(a.x, b.x, 4.);
        let ys = grid(a.y, b.y, 4.);
        for yy in ys.windows(2) {
            for xx in xs.windows(2) {
                cells.push(Cell {
                    a: Vec2::new(xx[0], yy[0]),
                    b: Vec2::new(xx[1], yy[1]),
                    patch,
                });
            }
        }
    }
    let mut ledger = Ledger {
        draws: patches.len(),
        ..Default::default()
    };
    for pass in 0..8 {
        if cells.len() > MAX_CELLS {
            return Err("outer cell cap");
        }
        let (mut v, mut h) = edges(&cells, near, q, lo, hi);
        let mut refined = Vec::new();
        let mut bad = false;
        for c in &cells {
            let ring = boundary(*c, &v, &h);
            let r = patches[c.patch];
            let actual = |p: Vec2| r.origin.truncate() + (p - r.origin.truncate());
            if triangles(*c, &ring).any(|p| triangle_bound(p.map(actual)) >= 24.) {
                bad = true;
                let on_vertical = c.a.x == lo.x || c.b.x == lo.x || c.a.x == hi.x || c.b.x == hi.x;
                let on_horizontal = c.a.y == lo.y || c.b.y == lo.y || c.a.y == hi.y || c.b.y == hi.y;
                let sx = split(c.a.x, c.b.x, q, on_horizontal);
                let sy = split(c.a.y, c.b.y, q, on_vertical);
                let mut xs = vec![c.a.x];
                if let Some(x) = sx {
                    xs.push(x);
                }
                xs.push(c.b.x);
                let mut ys = vec![c.a.y];
                if let Some(y) = sy {
                    ys.push(y);
                }
                ys.push(c.b.y);
                if xs.len() == 2 && ys.len() == 2 {
                    return Err("outer refinement stalled");
                }
                for yy in ys.windows(2) {
                    for xx in xs.windows(2) {
                        if refined.len() >= MAX_CELLS {
                            return Err("outer refined cell cap");
                        }
                        refined.push(Cell {
                            a: Vec2::new(xx[0], yy[0]),
                            b: Vec2::new(xx[1], yy[1]),
                            patch: c.patch,
                        });
                    }
                }
            } else {
                if refined.len() >= MAX_CELLS {
                    return Err("outer refined cell cap");
                }
                refined.push(*c);
            }
        }
        if bad {
            cells = refined;
            continue;
        }
        ledger.passes = pass + 1;
        // Include flat continuation corners before edge triangulation; its
        // triangles lie entirely outside the640m envelope and have no positive
        // distant coefficient, but still share all boundary endpoints.
        for r in &flat {
            let a = r.origin.truncate();
            let b = a + r.size;
            for x in [a.x, b.x] {
                insert(&mut v, x, a.y);
                insert(&mut v, x, b.y);
            }
            for y in [a.y, b.y] {
                insert(&mut h, y, a.x);
                insert(&mut h, y, b.x);
            }
        }
        finish(&mut v);
        finish(&mut h);
        let mut output = Vec::new();
        let mut payloads: HashMap<Vec<u32>, Payload> = HashMap::new();
        let mut regular_shapes: HashMap<[u32; 2], Vec<u32>> = HashMap::new();
        for (patch, r) in patches.iter().copied().enumerate() {
            // Regular world4m patches have identical local payloads. The first
            // proof pass already certified every cell; verify no edge-union or
            // refinement added vertices before reusing a shape's complete mesh.
            let regular = (r.origin.truncate() / 4.).fract() == Vec2::ZERO
                && (r.size / 4.).fract() == Vec2::ZERO
                && cells.iter().filter(|c| c.patch == patch).all(|c| {
                    c.b - c.a == Vec2::splat(4.)
                        && points(&h, c.a.y, c.a.x, c.b.x).len() == 2
                        && points(&h, c.b.y, c.a.x, c.b.x).len() == 2
                        && points(&v, c.a.x, c.a.y, c.b.y).len() == 2
                        && points(&v, c.b.x, c.a.y, c.b.y).len() == 2
                });
            let shape = r.size.to_array().map(f32::to_bits);
            if regular && let Some(key) = regular_shapes.get(&shape) {
                let p = &payloads[key];
                ledger.vertices += p.vertices.len();
                ledger.triangles += p.indices.len() / 3;
                ledger.max_bound = ledger.max_bound.max(20.35);
                output.push(Layout {
                    rect: r,
                    key: key.clone(),
                    displaced: true,
                });
                continue;
            }
            let mut vertices = Vec::new();
            let mut indices = Vec::new();
            let mut unique = HashMap::new();
            for c in cells.iter().filter(|c| c.patch == patch) {
                let ring = boundary(*c, &v, &h);
                for tri in triangles(*c, &ring) {
                    let actual = tri.map(|p| r.origin.truncate() + (p - r.origin.truncate()));
                    let bound = triangle_bound(actual);
                    if bound >= 24. {
                        return Err("outer final triangle proof");
                    }
                    ledger.max_bound = ledger.max_bound.max(bound);
                    for p in tri {
                        let local = p - r.origin.truncate();
                        let k = local.to_array().map(f32::to_bits);
                        let index = if let Some(i) = unique.get(&k) {
                            *i
                        } else {
                            if vertices.len() >= 65535 {
                                return Err("outer u16 cap");
                            }
                            let i = vertices.len() as u16;
                            vertices.push(Vertex::new(
                                [local.x, local.y, 0.],
                                [0., 0., 1.],
                                [local.x / r.size.x, local.y / r.size.y],
                            ));
                            unique.insert(k, i);
                            i
                        };
                        indices.push(index);
                    }
                }
            }
            ledger.vertices += vertices.len();
            ledger.triangles += indices.len() / 3;
            let mut h1 = 0xcbf29ce484222325u64;
            let mut h2 = 0x9e3779b97f4a7c15u64;
            for word in vertices
                .iter()
                .flat_map(|v| v.pos[..2].iter().map(|v| v.to_bits()))
                .chain(indices.iter().map(|i| u32::from(*i)))
            {
                h1 = (h1 ^ u64::from(word)).wrapping_mul(0x100000001b3);
                h2 = (h2.wrapping_add(u64::from(word))).rotate_left(23).wrapping_mul(0x9e3779b185ebca87);
            }
            let key = vec![
                3,
                vertices.len() as u32,
                indices.len() as u32,
                h1 as u32,
                (h1 >> 32) as u32,
                h2 as u32,
                (h2 >> 32) as u32,
            ];
            if regular {
                regular_shapes.insert(shape, key.clone());
            }
            if !payloads.contains_key(&key) {
                ledger.bytes += vertices.len() * std::mem::size_of::<Vertex>() + indices.len() * 2;
                if ledger.bytes > MAX_BYTES {
                    return Err("outer mesh byte cap");
                }
                payloads.insert(key.clone(), Payload { vertices, indices });
            }
            output.push(Layout {
                rect: r,
                key,
                displaced: true,
            });
        }
        for mut r in flat.drain(..) {
            let a = r.origin.truncate();
            let b = a + r.size;
            let ring = boundary(Cell { a, b, patch: 0 }, &v, &h);
            let center = (a + b) * 0.5;
            let mut vertices = Vec::new();
            for p in std::iter::once(center).chain(ring.iter().copied()) {
                let p = p - a;
                vertices.push(Vertex::new([p.x, p.y, 0.], [0., 0., 1.], [p.x / r.size.x, p.y / r.size.y]));
            }
            if vertices.len() > 65535 {
                return Err("flat continuation vertex cap");
            }
            let mut indices = Vec::new();
            for i in 0..ring.len() {
                indices.extend_from_slice(&[0, (i + 1) as u16, ((i + 1) % ring.len() + 1) as u16]);
            }
            let mut key = vec![4, vertices.len() as u32, indices.len() as u32];
            key.extend(vertices.iter().flat_map(|v| v.pos[..2].iter().map(|p| p.to_bits())));
            ledger.vertices += vertices.len();
            ledger.triangles += indices.len() / 3;
            if !payloads.contains_key(&key) {
                ledger.bytes += vertices.len() * std::mem::size_of::<Vertex>() + indices.len() * 2;
                if ledger.bytes > MAX_BYTES {
                    return Err("flat continuation mesh byte cap");
                }
                payloads.insert(key.clone(), Payload { vertices, indices });
            }
            r.active = true;
            output.push(Layout {
                rect: r,
                key,
                displaced: false,
            });
        }
        if output.len() > 128 {
            return Err("outer plus flat draw cap");
        }
        ledger.draws = output.len();
        return Ok(Plan {
            layouts: output,
            flat,
            payloads,
            ledger,
        });
    }
    Err("outer refinement pass cap")
}

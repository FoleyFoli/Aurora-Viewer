//! Local footing for a large cliff split into short rendered triangles.
//! Called only after the single-triangle certificate fails.
use super::{CLIFF_CONTACT, MAX_SURFACE_TRIANGLES, waterline};
use crate::scene::picking::PickFace;
use aurora_render::shoreward::{Chart, SIDE as CHART_SIDE};
use glam::{Mat4, Vec2, Vec3};
use std::collections::{HashMap, HashSet};

const DEPTH: f32 = 4.0;
const HEIGHT: f32 = 1.44;
const SIDE: f32 = 0.70; // The column diagonal stays within one metre of the waterline.
const MIN_UP: f32 = -0.20;
type Key = [i32; 3];

struct Triangle {
    p: [Vec3; 3],
    neighbours: [Option<usize>; 3],
}

fn key(p: Vec3) -> Key {
    (1000.0 * p).round().as_ivec3().to_array()
}

// Clip a segment to a convex column. A shared mesh edge can carry a path to
// the next triangle only where that edge is submerged and inside the column.
fn clip(a: Vec3, b: Vec3, lo: Vec3, hi: Vec3) -> Option<[Vec3; 2]> {
    let d = b - a;
    let mut first = 0.0f32;
    let mut last = 1.0f32;
    for j in 0..3 {
        if d[j].abs() < 1e-8 {
            if a[j] < lo[j] || a[j] > hi[j] {
                return None;
            }
        } else {
            let v = (lo[j] - a[j]) / d[j];
            let w = (hi[j] - a[j]) / d[j];
            first = first.max(v.min(w));
            last = last.min(v.max(w));
        }
    }
    (first <= last).then(|| [a + first * d, a + last * d])
}

fn bed_contact(chart: &Chart, p: Vec3, level: f32) -> bool {
    p.z < level - 0.005
        && chart
            .receiver_bank_bed(p.truncate(), level, CLIFF_CONTACT)
            .is_some_and(|bed| bed <= level + 0.015 && p.z <= bed + 0.015)
}

fn local_foot(
    chart: &Chart,
    triangles: &[Triangle],
    start: usize,
    xy: Vec2,
    level: f32,
    budget: &mut usize,
    seen: &mut [usize],
    mark: usize,
) -> bool {
    let lo = (xy - SIDE).extend(level - DEPTH);
    let hi = (xy + SIDE).extend(level + 0.001);
    let mut pending = vec![start];
    seen[start] = mark;
    while let Some(i) = pending.pop() {
        if *budget < 3 {
            return false;
        }
        *budget -= 3;
        let t = &triangles[i];
        for side in 0..3 {
            let a = t.p[side];
            let b = t.p[(side + 1) % 3];
            if let Some([p, q]) = clip(a, b, lo, hi) {
                if bed_contact(chart, p, level) || bed_contact(chart, q, level) {
                    return true;
                }
                if let Some(n) = t.neighbours[side]
                    && seen[n] != mark
                {
                    seen[n] = mark;
                    pending.push(n);
                }
            }
        }
        // A large triangle can cover the entire column without an edge near
        // the bottom. Trace its lower horizontal section back into the column.
        if let Some(bed) = chart.receiver_bank_bed(xy, level, CLIFF_CONTACT) {
            let z = (bed - 0.010).min(level - 0.006);
            if let Some([a, b]) = waterline(t.p, z)
                && let Some([p, q]) = clip(a.extend(z), b.extend(z), lo, hi)
                && (bed_contact(chart, p, level) || bed_contact(chart, q, level))
            {
                return true;
            }
        }
    }
    false
}

fn at_level(face: &PickFace, model: Mat4, chart: &Chart, level: f32, budget: &mut usize) -> Result<bool, ()> {
    let mut triangles = Vec::new();
    let mut unique = HashSet::new();
    let mut uncertain = false;
    let mut visit = |indices: &[u16]| {
        if uncertain {
            return;
        }
        if *budget == 0 {
            uncertain = true;
            return;
        }
        *budget -= 1;
        // Repeated index triples describe a single oriented patch. Keeping
        // them as neighbours would manufacture a non-manifold bank edge.
        let a = [indices[0], indices[1], indices[2]];
        let b = [indices[1], indices[2], indices[0]];
        let c = [indices[2], indices[0], indices[1]];
        if !unique.insert(a.min(b).min(c)) {
            return;
        }
        let mut p = [Vec3::ZERO; 3];
        for (i, v) in indices.iter().enumerate() {
            let Some(pos) = face.positions.get(*v as usize) else {
                uncertain = true;
                return;
            };
            p[i] = model.transform_point3(Vec3::from_array(*pos));
        }
        let low = p[0].z.min(p[1].z).min(p[2].z);
        let high = p[0].z.max(p[1].z).max(p[2].z);
        if high < level - DEPTH || low > level + HEIGHT {
            return;
        }
        let normal = (p[1] - p[0]).cross(p[2] - p[0]);
        let length = normal.length();
        if !length.is_finite() || length < 1e-8 || normal.z < MIN_UP * length {
            return;
        }
        if normal.z > 0.80 * length {
            // An unrelated pier deck sharing the draw material must stay dry.
            if high >= level - 0.22 {
                uncertain = true;
            }
            return;
        }
        if triangles.len() >= MAX_SURFACE_TRIANGLES {
            uncertain = true;
            return;
        }
        triangles.push(Triangle {
            p,
            neighbours: [None; 3],
        });
    };
    if face.indices.len() / 3 > MAX_SURFACE_TRIANGLES {
        face.accel
            .get_or_build(&face.positions, &face.indices)
            .visit_water_band(model.row(2), &[level], [-DEPTH, HEIGHT], &face.indices, visit);
    } else {
        for tri in face.indices.chunks_exact(3) {
            visit(tri);
        }
    }
    if uncertain {
        return Err(());
    }
    if triangles.is_empty() {
        return Ok(false);
    }

    let mut edges = HashMap::<(Key, Key), (usize, usize)>::new();
    for i in 0..triangles.len() {
        for side in 0..3 {
            let a = key(triangles[i].p[side]);
            let b = key(triangles[i].p[(side + 1) % 3]);
            let edge = if a < b { (a, b) } else { (b, a) };
            if let Some(&(n, s)) = edges.get(&edge) {
                // Non-manifold seams cannot certify a specific receiver.
                if n == i || triangles[n].neighbours[s].is_some() {
                    return Err(());
                }
                triangles[i].neighbours[side] = Some(n);
                triangles[n].neighbours[s] = Some(i);
            } else {
                edges.insert(edge, (i, side));
            }
        }
    }
    let mut visited = vec![false; triangles.len()];
    let mut seen = vec![0usize; triangles.len()];
    let mut mark = 0;
    let mut admitted = false;
    for start in 0..triangles.len() {
        if visited[start] {
            continue;
        }
        let mut stack = vec![start];
        visited[start] = true;
        let mut grounded = false;
        let mut in_band = false;
        while let Some(i) = stack.pop() {
            let triangle = &triangles[i];
            for n in triangle.neighbours.into_iter().flatten() {
                if !visited[n] {
                    visited[n] = true;
                    stack.push(n);
                }
            }
            if triangle.p.iter().all(|p| p.z < level - 0.22) {
                continue;
            }
            in_band = true;
            let Some([a, b]) = waterline(triangle.p, level) else {
                continue;
            };
            let lo = chart.origin.extend(level);
            let hi = (chart.origin + chart.extent).extend(level);
            let Some([a, b]) = clip(a.extend(level), b.extend(level), lo, hi) else {
                continue;
            };
            let count = a.distance(b).ceil().max(1.) as usize;
            if *budget < count + 1 {
                return Err(());
            }
            *budget -= count + 1;
            for j in 0..=count {
                let xy = a.lerp(b, j as f32 / count as f32).truncate();
                if !chart
                    .receiver_bank_bed(xy, level, CLIFF_CONTACT)
                    .is_some_and(|bed| bed <= level + 0.015)
                {
                    continue;
                }
                mark += 1;
                if !local_foot(chart, &triangles, i, xy, level, budget, &mut seen, mark) {
                    return Err(());
                }
                grounded = true;
            }
        }
        if in_band && !grounded {
            return Err(());
        }
        admitted |= grounded;
    }
    Ok(admitted)
}

pub(super) fn grounded(face: &PickFace, model: Mat4, chart: &Chart, levels: &[f32], budget: &mut usize) -> bool {
    if !chart.active || chart.cells.len() != CHART_SIDE.pow(2) {
        return false;
    }
    let mut local_levels = Vec::new();
    if levels.len() > 1 {
        let center = face.bounds.center;
        let half = face.bounds.half;
        let Some((lo, hi)) = super::transformed_bounds(model, center - half, center + half) else {
            return false;
        };
        let grid = |p: Vec3| ((p.truncate() - chart.origin) * (CHART_SIDE as f32 / chart.extent)).floor();
        let lo = grid(lo).max(Vec2::ZERO).as_ivec2();
        let hi = grid(hi).min(Vec2::splat((CHART_SIDE - 1) as f32)).as_ivec2();
        for y in lo.y..=hi.y {
            for x in lo.x..=hi.x {
                if *budget == 0 {
                    return false;
                }
                *budget -= 1;
                let key = chart.cells[y as usize * CHART_SIDE + x as usize][1];
                if !local_levels.contains(&key) {
                    local_levels.push(key);
                }
            }
        }
    }
    let mut admitted = false;
    for &level in levels {
        if levels.len() > 1 && !local_levels.contains(&level) {
            continue;
        }
        match at_level(face, model, chart, level, budget) {
            Ok(wet) => admitted |= wet,
            Err(()) => return false,
        }
    }
    admitted
}

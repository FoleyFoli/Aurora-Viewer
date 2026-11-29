//! Local travel around connected, grounded rock waterlines. The broad wave chart
//! is immutable here. All geometry is baked on its worker when the coast changes.
use super::{CELL, Chart, Crossing, SIDE, smooth};
use glam::Vec2;
use std::collections::{BTreeMap, BTreeSet};

const SUB: usize = 8; // 0.5 m spacing
const PADDED: usize = SUB + 2; // one quadratic-filter sample on either side
const MAX_TILES: usize = 512;
const MAX_EDGES: usize = 512;
const MAX_SURVEY_EDGES: usize = 16_384;
const MAX_EDGES_PER_TILE: usize = 96;
const MAX_TILE_EDGE_REFERENCES: usize = 16_384;
const REACH: f32 = 3.25;
pub const CORNER_ATLAS_HEIGHT: u32 = (65 + SIDE * 2 + (MAX_TILES * PADDED * PADDED).div_ceil(SIDE)) as u32;

#[derive(Debug, Default)]
pub struct CornerField {
    // First SIDE² elements map coarse cells to densely stored 10×10 tiles.
    // An empty field uses zero CPU memory and clears the GPU header on upload.
    texels: Vec<[f32; 4]>,
    tiles: usize,
}

type Key = (i32, i32);
fn key(p: Vec2) -> Key {
    let v = (p * 256.).round().as_ivec2();
    (v.x, v.y)
}
fn point(k: Key) -> Vec2 {
    Vec2::new(k.0 as f32, k.1 as f32) / 256.
}

#[derive(Clone, Copy)]
struct BankEdge {
    a: Vec2,
    b: Vec2,
    outward: Vec2,
    length: f32,
    start: f32,
    end: f32,
    direct: bool,
    loss: f32,
    level: f32,
}
impl BankEdge {
    fn nearest(self, p: Vec2) -> (f32, f32) {
        let ab = self.b - self.a;
        let t = ((p - self.a).dot(ab) / (self.length * self.length)).clamp(0., 1.);
        ((p - (self.a + t * ab)).length_squared(), t)
    }
}

// The source graph uses the actual water-plane intersections of the visible
// triangles. Weld only millimetre-scale differences from shared vertex cuts.
// An open or closed chain is valid. A junction, inconsistent winding, or an
// incomplete survey cannot invent a path to a neighbouring disconnected face.
fn connected_routes(chart: &Chart, visit: impl FnOnce(&mut dyn FnMut(Crossing))) -> Vec<Vec<BankEdge>> {
    let mut objects = BTreeMap::<(u8, u32), BTreeSet<(Key, Key)>>::new();
    let mut stored_edges = 0;
    visit(&mut |line| {
        if stored_edges > MAX_SURVEY_EDGES || !line.a.is_finite() || !line.b.is_finite() || !line.level.is_finite() {
            return;
        }
        let edge = (key(line.a), key(line.b));
        if edge.0 == edge.1 {
            return;
        }
        let group = objects.entry((line.source, line.level.to_bits())).or_default();
        if group.len() <= MAX_EDGES && group.insert(edge) {
            stored_edges += 1;
        }
    });
    // A pathological rebuild keeps the analytic shoreline. Do not expose an
    // arbitrary first-arrived portion of an over-budget multi-region survey.
    if stored_edges > MAX_SURVEY_EDGES {
        return Vec::new();
    }
    let mut routes = Vec::new();
    for ((_, level), group) in objects {
        if group.len() > MAX_EDGES {
            continue;
        }
        let level = f32::from_bits(level);
        let mut adjacent = BTreeMap::<Key, Vec<Key>>::new();
        for &(a, b) in &group {
            adjacent.entry(a).or_default().push(b);
            adjacent.entry(b).or_default().push(a);
        }
        let mut remaining: BTreeSet<Key> = adjacent.keys().copied().collect();
        while let Some(&seed) = remaining.first() {
            let mut component = BTreeSet::new();
            let mut pending = vec![seed];
            while let Some(node) = pending.pop() {
                if remaining.remove(&node) {
                    component.insert(node);
                    pending.extend(&adjacent[&node]);
                }
            }
            if component.len() < 2 || component.iter().any(|n| adjacent[n].len() > 2) {
                continue;
            }
            let seed = component.iter().copied().find(|n| adjacent[n].len() == 1).unwrap_or(seed);
            let mut nodes = vec![seed];
            let mut prev = None;
            let mut node = seed;
            while let Some(&next) = adjacent[&node].iter().find(|&&n| Some(n) != prev) {
                nodes.push(next);
                if next == seed {
                    break;
                }
                prev = Some(node);
                node = next;
            }
            if nodes.windows(2).all(|s| group.contains(&(s[1], s[0]))) {
                nodes.reverse();
            }
            if !nodes.windows(2).all(|s| group.contains(&(s[0], s[1]))) {
                continue;
            }
            if let Some(route) = route(chart, &nodes, level) {
                routes.push(route);
            }
        }
    }
    routes
}

fn route(chart: &Chart, nodes: &[Key], level: f32) -> Option<Vec<BankEdge>> {
    // The broad chart already knows the seaward side of the active bank.
    // Its signed-distance gradient works on both native terrain and a mesh
    // beach over a flat simulator floor. Average by length so tessellation
    // density on one rock face cannot rotate the incident direction.
    let mut offshore = Vec2::ZERO;
    let mut perimeter = 0.;
    for pair in nodes.windows(2) {
        let a = point(pair[0]);
        let b = point(pair[1]);
        let length = a.distance(b);
        perimeter += length;
        let p = 0.5 * (a + b);
        let distance = |v| chart.receiver_bank_sample(v, level, 18.).map(|sample| sample.y);
        if let (Some(w), Some(e), Some(s), Some(n)) = (
            distance(p - CELL * Vec2::X),
            distance(p + CELL * Vec2::X),
            distance(p - CELL * Vec2::Y),
            distance(p + CELL * Vec2::Y),
        ) {
            let gradient = Vec2::new(e - w, n - s) / (2. * CELL);
            if gradient.length_squared() > 0.16 {
                offshore += length * gradient.normalize();
            }
        }
    }
    if offshore.length() < 0.35 * perimeter {
        return None;
    }
    offshore = offshore.normalize();
    let mut edges: Vec<_> = nodes
        .windows(2)
        .map(|pair| {
            let a = point(pair[0]);
            let b = point(pair[1]);
            let ab = b - a;
            BankEdge {
                a,
                b,
                outward: ab.normalize().perp(),
                length: ab.length(),
                start: 0.,
                end: 0.,
                direct: false,
                loss: 0.,
                level,
            }
        })
        .collect();
    // A straight exposed wall has zero additional travel, but the drawn
    // receiver still needs the measured normal at this waterline.
    let arc: Vec<_> = std::iter::once(0.)
        .chain(edges.iter().scan(0., |s, e| {
            *s += e.length;
            Some(*s)
        }))
        .collect();
    let total = *arc.last()?;
    if total < 1.1 {
        return None;
    }
    let closed = nodes[0] == *nodes.last()?;
    let mut sources = Vec::new();
    for i in 0..edges.len() {
        let e = edges[i];
        let incident = e.outward.dot(offshore);
        let p = (e.a + e.b) * 0.5 + 0.01 * e.outward;
        // A sea-facing wall behind another arm of this same connected rock
        // does not receive a direct incident lap just because its normal aligns.
        let occluded = incident > 0.0
            && edges.iter().enumerate().any(|(j, wall)| {
                if i == j {
                    return false;
                }
                let d = wall.b - wall.a;
                let det = offshore.perp_dot(d);
                if det.abs() < 1e-6 {
                    return false;
                }
                let q = wall.a - p;
                let t = q.perp_dot(d) / det;
                let u = q.perp_dot(offshore) / det;
                t > 0.01 && (0.0..=1.0).contains(&u)
            });
        let direct = incident > 0.58 && !occluded;
        edges[i].direct = direct;
        let facing = if occluded { -1. } else { incident };
        edges[i].loss = 0.96 * (1. - smooth(-0.85, 0.80, facing));
        if direct {
            sources.push(arc[i]);
            sources.push(arc[i + 1]);
        }
    }
    if sources.is_empty() {
        return None;
    }
    let arrival = |s: f32| {
        sources
            .iter()
            .map(|&root| {
                let along = (s - root).abs();
                if closed { along.min(total - along) } else { along }
            })
            .fold(f32::INFINITY, f32::min)
    };
    for (i, e) in edges.iter_mut().enumerate() {
        e.start = arrival(arc[i]);
        e.end = arrival(arc[i + 1]);
    }
    Some(edges)
}

impl CornerField {
    pub fn tile_count(&self) -> usize {
        self.tiles
    }
    pub fn atlas_rows(&self) -> &[[f32; 4]] {
        &self.texels
    }
    pub(super) fn build(chart: &Chart, visit: impl FnOnce(&mut dyn FnMut(Crossing))) -> Self {
        if !chart.active {
            return Self::default();
        }
        let mut routes = connected_routes(chart, visit);
        // Accept each component whole. In a crowded tile, capacity exhaustion
        // drops a component rather than cutting a straight line through one.
        routes.sort_by_key(|r| (key(r[0].a), key(r[0].b), r[0].level.to_bits()));
        let mut buckets = BTreeMap::<usize, Vec<BankEdge>>::new();
        let mut stored_references = 0;
        'component: for edges in routes {
            let mut new_tiles = 0;
            let mut new_references = 0;
            let mut additions = BTreeMap::<usize, Vec<BankEdge>>::new();
            for e in edges {
                let a = (e.a - chart.origin) / CELL;
                let b = (e.b - chart.origin) / CELL;
                // Clip long spanning walls before stepping along them.
                let mut start: f32 = 0.;
                let mut end: f32 = 1.;
                for axis in 0..2 {
                    let delta = b[axis] - a[axis];
                    if delta.abs() < 1e-7 {
                        if !(-2.0..SIDE as f32 + 2.).contains(&a[axis]) {
                            end = -1.;
                        }
                    } else {
                        let lo = (-2. - a[axis]) / delta;
                        let hi = (SIDE as f32 + 2. - a[axis]) / delta;
                        start = start.max(lo.min(hi));
                        end = end.min(lo.max(hi));
                    }
                }
                if end < start {
                    continue;
                }
                let aa = a.lerp(b, start);
                let bb = a.lerp(b, end);
                let steps = (bb - aa).abs().max_element().ceil().max(1.) as usize;
                let mut tiles = BTreeSet::new();
                for j in 0..=steps {
                    let cell = aa.lerp(bb, j as f32 / steps as f32).floor().as_ivec2();
                    for y in (cell.y - 2).max(0)..=(cell.y + 2).min(SIDE as i32 - 1) {
                        for x in (cell.x - 2).max(0)..=(cell.x + 2).min(SIDE as i32 - 1) {
                            let centre = chart.origin + CELL * (Vec2::new(x as f32, y as f32) + 0.5);
                            if e.nearest(centre).0 <= (REACH + 4.0).powi(2) {
                                tiles.insert(y as usize * SIDE + x as usize);
                            }
                        }
                    }
                }
                for cell in tiles {
                    if !additions.contains_key(&cell) && !buckets.contains_key(&cell) {
                        new_tiles += 1;
                    }
                    new_references += 1;
                    let added = additions.entry(cell).or_default();
                    if buckets.len() + new_tiles > MAX_TILES
                        || stored_references + new_references > MAX_TILE_EDGE_REFERENCES
                        || added.len() + buckets.get(&cell).map_or(0, Vec::len) >= MAX_EDGES_PER_TILE
                    {
                        continue 'component;
                    }
                    added.push(e);
                }
            }
            stored_references += new_references;
            for (cell, mut edges) in additions {
                buckets.entry(cell).or_default().append(&mut edges);
            }
        }
        if buckets.is_empty() {
            return Self::default();
        }
        let tiles = buckets.len();
        let mut texels = Vec::with_capacity((SIDE * SIDE + tiles * PADDED * PADDED).next_multiple_of(SIDE));
        texels.resize(SIDE * SIDE, [0.; 4]);
        for (cell, edges) in buckets {
            let post = chart.cells[cell];
            let level = post[1];
            let first = texels.len() - SIDE * SIDE;
            let origin = chart.origin + CELL * Vec2::new((cell % SIDE) as f32, (cell / SIDE) as f32);
            texels[cell] = [(1 + first) as f32, level, 0., 0.];
            // A chart can straddle two simulators with distinct water planes,
            // or an unknown patch. Fade toward the actual edge of each untrusted
            // cell so a missing map tile cannot leave a line of blue water.
            let mut invalid = Vec::new();
            let cx = (cell % SIDE) as i32;
            let cy = (cell / SIDE) as i32;
            for y in (cy - 2).max(0)..=(cy + 2).min(SIDE as i32 - 1) {
                for x in (cx - 2).max(0)..=(cx + 2).min(SIDE as i32 - 1) {
                    let neighbour = chart.cells[y as usize * SIDE + x as usize];
                    if neighbour[1] != level || neighbour[3] as u32 & 255 == 0 {
                        invalid.push(chart.origin + CELL * Vec2::new(x as f32 + 0.5, y as f32 + 0.5));
                    }
                }
            }
            for y in 0..PADDED {
                for x in 0..PADDED {
                    let p = origin + (Vec2::new(x as f32, y as f32) - 0.5) * (CELL / SUB as f32);
                    let mut best = REACH * REACH;
                    let mut value = [0.; 4];
                    let uncertain = invalid
                        .iter()
                        .map(|&centre| ((p - centre).abs() - Vec2::splat(CELL * 0.5)).max(Vec2::ZERO).length_squared())
                        .fold(4.0, f32::min);
                    // Reserve half a metre for the quadratic footprint so both
                    // the value and its derivative reach zero by a plane step.
                    let survey_weight = smooth(0.5, 2.0, uncertain.sqrt());
                    for &e in &edges {
                        if e.level != level {
                            continue;
                        }
                        let (d2, t) = e.nearest(p);
                        if d2 >= best {
                            continue;
                        }
                        best = d2;
                        let local = p - chart.origin;
                        let border = local.min(Vec2::splat(chart.extent) - local).min_element();
                        let weight = survey_weight * (1. - smooth(0.38, REACH, d2.sqrt())) * smooth(0., 12., border);
                        let travel = if e.direct {
                            0.
                        } else {
                            (e.start + t * e.length).min(e.end + (1. - t) * e.length)
                        };
                        // Bound the residence time of the secondary front even on
                        // a very long wall; the main incident train still passes.
                        value = [weight * travel.min(9.), weight * e.loss, weight * e.outward.x, weight * e.outward.y];
                    }
                    texels.push(value);
                }
            }
        }
        texels.resize(texels.len().next_multiple_of(SIDE), [0.; 4]);
        Self { texels, tiles }
    }

    pub fn sample(&self, origin: Vec2, p: Vec2, level: f32) -> Vec2 {
        if self.texels.is_empty() {
            return Vec2::ZERO;
        }
        let q = (p - origin) / CELL;
        if !q.is_finite() || q.min_element() < 0. || q.max_element() >= SIDE as f32 {
            return Vec2::ZERO;
        }
        let cell = q.floor().as_uvec2();
        let h = self.texels[cell.y as usize * SIDE + cell.x as usize];
        if h[0] < 1. || h[1] != level {
            return Vec2::ZERO;
        }
        let fine = q.fract() * SUB as f32;
        let i = fine.floor().as_uvec2();
        let f = fine.fract() - 0.5;
        let basis = |a: f32| [0.5 * (0.5 - a).powi(2), 0.75 - a * a, 0.5 * (0.5 + a).powi(2)];
        let mut value = Vec2::ZERO;
        for (y, wy) in basis(f.y).into_iter().enumerate() {
            for (x, wx) in basis(f.x).into_iter().enumerate() {
                let address = SIDE * SIDE + h[0] as usize - 1 + (i.y as usize + y) * PADDED + i.x as usize + x;
                let a = self.texels[address];
                value += wx * wy * Vec2::new(a[0], a[1]);
            }
        }
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // Always rebuild the original steering chart from the sampled native bank.
    fn bank(shift: Vec2) -> Chart {
        let heights: Vec<_> = (0..SIDE * SIDE)
            .map(|i| {
                let x = (i % SIDE) as f32 * CELL + CELL * 0.5;
                [20. + (x - 256.) * 0.125, 20.]
            })
            .collect();
        super::super::chart(shift, &heights, &vec![true; heights.len()], &[])
    }
    fn outline(shift: Vec2) -> Vec<Crossing> {
        // A four-metre rock grounded on the reference shoreline. Clockwise
        // segments present their outward face to the water on the left.
        let corners = [(-3., -2.), (-3., 2.), (1., 2.), (1., -2.)];
        (0..4)
            .map(|i| {
                let p = |n: usize| Vec2::new(corners[n].0 + 256., corners[n].1 + 256.) + shift;
                Crossing {
                    a: p(i),
                    b: p((i + 1) % 4),
                    level: 20.,
                    source: 0,
                }
            })
            .collect()
    }
    #[test]
    fn grounded_corner_uses_connected_route_and_loses_energy_in_lee() {
        let mut c = bank(Vec2::ZERO);
        let before = c.cells.clone();
        c.set_rock_fronts(&outline(Vec2::ZERO));
        assert!(c.corner.tile_count() > 0 && c.corner.tile_count() < 64);
        assert_eq!(before, c.cells);
        let sample = |x: f32, y: f32| c.corner.sample(c.origin, Vec2::new(x + 256., y + 256.), 20.);
        let front = sample(-3., 0.);
        let side = sample(-1., 2.);
        let lee = sample(1., 0.);
        eprintln!(
            "surveyed corner {} tiles; front {front:?}, flank {side:?}, lee {lee:?}",
            c.corner.tile_count()
        );
        assert!(front.x < 0.15 && front.y < 0.10);
        assert!((side.x - 2.).abs() < 0.2 && side.y > 0.2 && side.y < 0.7);
        assert!(lee.x > 4.8 && lee.y > 0.85);
        assert_eq!(sample(-15., 0.), Vec2::ZERO);
        assert_eq!(c.corner.sample(c.origin, Vec2::splat(256.), 23.), Vec2::ZERO);
        assert_eq!(c.corner.sample(c.origin, Vec2::splat(8192.), 20.), Vec2::ZERO);
        let d = 0.001;
        for y in [250., 252., 256., 260., 264.] {
            let p = Vec2::new(256., y);
            let s = |dx| c.corner.sample(c.origin, p + Vec2::X * dx, 20.);
            assert!(s(d).distance(s(-d)) < 0.02, "discontinuous tile edge at {p}");
            assert!(
                ((s(d) - s(0.)) - (s(0.) - s(-d))).length() < 0.00005,
                "discontinuous derivative at {p}"
            );
        }
    }
    #[test]
    fn front_is_region_rebase_independent_and_does_not_link_distant_ends() {
        let mut a = bank(Vec2::ZERO);
        let mut b = bank(Vec2::new(-256., 256.));
        let mut shape = outline(a.origin);
        shape.reverse();
        a.set_rock_fronts(&shape);
        b.set_rock_fronts(&outline(b.origin));
        assert_eq!(a.corner.atlas_rows(), b.corner.atlas_rows());
        let mut invalid = outline(a.origin);
        invalid.push(Crossing {
            a: invalid[0].a,
            b: invalid[2].a,
            level: 20.,
            source: 0,
        });
        a.set_rock_fronts(&invalid);
        assert!(
            a.corner.atlas_rows().is_empty(),
            "branching mesh must not invent a connected perimeter"
        );
        let mut flat = super::super::chart(Vec2::ZERO, &vec![[18., 20.]; SIDE * SIDE], &vec![true; SIDE * SIDE], &[]);
        flat.set_rock_fronts(&shape);
        assert!(flat.corner.atlas_rows().is_empty());
    }
    #[test]
    fn mesh_beach_over_flat_seabed_recovers_shore_direction_and_bounds_crowded_corners() {
        let shore = Crossing {
            a: Vec2::new(256., 220.),
            b: Vec2::new(256., 292.),
            level: 20.,
            source: 1,
        };
        let mut c = super::super::chart(Vec2::ZERO, &vec![[18., 20.]; SIDE * SIDE], &vec![true; SIDE * SIDE], &[shore]);
        let walls = outline(Vec2::ZERO);
        c.set_rock_fronts(&walls);
        assert!(c.corner.tile_count() > 0);
        let side = c.corner.sample(c.origin, Vec2::new(255., 258.), 20.);
        assert!((side.x - 2.).abs() < 0.2 && side.y > 0.2 && side.y < 0.7);
        // Entire connected outline withheld when a tight tile would need more
        // than its bounded audit budget. No partial, truncated shore effect.
        let split: Vec<_> = walls
            .iter()
            .flat_map(|wall| {
                (0..32).map(move |i| Crossing {
                    a: wall.a.lerp(wall.b, i as f32 / 32.),
                    b: wall.a.lerp(wall.b, (i + 1) as f32 / 32.),
                    ..*wall
                })
            })
            .collect();
        c.set_rock_fronts(&split);
        assert!(c.corner.atlas_rows().is_empty());
    }
    #[test]
    fn mixed_water_plane_fades_before_its_tile_boundary() {
        let mut c = bank(Vec2::ZERO);
        // Northern neighbour starts at y=264 m and has its own water plane.
        for post in &mut c.cells[66 * SIDE..] {
            post[1] = 21.;
        }
        c.set_rock_fronts(&outline(Vec2::new(0., 2.)));
        assert!(c.corner.tile_count() > 0);
        let sample = |y| c.corner.sample(c.origin, Vec2::new(256., y), 20.);
        assert!(sample(262.).x > 0.7);
        assert!(sample(263.).x < sample(262.).x);
        assert!(sample(263.998).length() < 0.0001 && sample(264.001) == Vec2::ZERO);
    }
}

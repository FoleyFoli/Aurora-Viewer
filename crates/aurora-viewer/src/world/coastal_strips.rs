//! Small exterior mesh publications that can be drawn while the full offshore
//! plan is being refined. Only adjacent, actually received metre samples join.
use super::{Mesh, Rect, Source, profile_to};
use aurora_render::{Vertex, pack_snorm, pack_terrain_frame};
use glam::{DVec2, Vec3};
use std::{
    collections::BTreeMap,
    hash::{Hash, Hasher},
};

pub(crate) const SEGMENT: usize = 16;
// Carry the initial mesh beyond the longest 120 m foreshore and below water.
pub(crate) const REACH: usize = 128;
const CELL: usize = 4;
const COLS: usize = REACH / CELL;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Strip {
    pub handle: u64,
    pub side: usize,
    pub start: usize,
    signature: u64,
    // One bit per four-metre square, indexed in increasing global X/Y.
    cells: [u64; COLS],
}

fn point(s: &Source, side: usize, t: usize, d: usize) -> DVec2 {
    let (t, d) = (t as f64, d as f64);
    match side {
        0 => DVec2::new(s.rect.min.x - d, s.rect.min.y + t),
        1 => DVec2::new(s.rect.max.x + d, s.rect.min.y + t),
        2 => DVec2::new(s.rect.min.x + t, s.rect.min.y - d),
        _ => DVec2::new(s.rect.min.x + t, s.rect.max.y + d),
    }
}

impl Strip {
    fn fill(rect: Rect) -> [u64; COLS] {
        let size = (rect.max - rect.min).as_uvec2() / CELL as u32;
        let mut cells = [0; COLS];
        cells[..size.x as usize].fill((1u64 << size.y) - 1);
        cells
    }

    /// Subtract a footprint just where it crosses actual candidate cells.
    /// Touching the source's region boundary has no interior intersection.
    pub fn exclude(&mut self, rect: Rect, occupied: Rect) {
        let min = rect.min.max(occupied.min);
        let max = rect.max.min(occupied.max);
        if !min.cmplt(max).all() {
            return;
        }
        let lo = ((min - rect.min) / CELL as f64).floor().as_uvec2();
        let hi = ((max - rect.min) / CELL as f64).ceil().as_uvec2();
        let bits = ((1u64 << hi.y) - 1) & !((1u64 << lo.y) - 1);
        for col in &mut self.cells[lo.x as usize..hi.x as usize] {
            *col &= !bits;
        }
    }
    // Opposing regions can share an exterior quadrant. Reserve only cells
    // that the first source can really emit (including its exclusions).
    pub fn exclude_drawn(&mut self, rect: Rect, drawn: &Self, other: Rect) {
        if !rect.min.cmplt(other.max).all() || !rect.max.cmpgt(other.min).all() {
            return;
        }
        for (x, &bits) in drawn.cells.iter().enumerate() {
            let mut column = bits;
            while column != 0 {
                let y = column.trailing_zeros();
                let n = (column >> y).trailing_ones();
                let min = other.min + DVec2::new(x as f64, f64::from(y)) * CELL as f64;
                self.exclude(
                    rect,
                    Rect {
                        min,
                        max: min + DVec2::new(1.0, f64::from(n)) * CELL as f64,
                    },
                );
                column &= !(((1u64 << n) - 1) << y);
            }
        }
    }
    pub fn empty(&self) -> bool {
        self.cells.iter().all(|col| *col == 0)
    }

    pub fn corner(source: &Source, which: usize) -> Option<(Self, Rect, f64)> {
        let east = which & 1 != 0;
        let north = which & 2 != 0;
        let sides = [usize::from(east), 2 + usize::from(north)];
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        let mut ceiling = f64::NEG_INFINITY;
        for (&side, at_end) in sides.iter().zip([north, east]) {
            let n = source.edge[side].len();
            let i = if at_end { n - 1 } else { 0 };
            source.edge[side][if at_end { i - 1 } else { 1 }]?;
            let v = source.edge[side][i]?;
            v.map(f32::to_bits).hash(&mut hash);
            source.grade[side][i].to_bits().hash(&mut hash);
            ceiling = ceiling.max(f64::from(v[0]));
        }
        source.water.to_bits().hash(&mut hash);
        for f in source.comp.start_height.into_iter().chain(source.comp.height_range) {
            if !f.is_finite() {
                return None;
            }
            f.to_bits().hash(&mut hash);
        }
        if !source.water.is_finite() || !ceiling.is_finite() {
            return None;
        }
        let at = DVec2::new(
            if east { source.rect.max.x } else { source.rect.min.x },
            if north { source.rect.max.y } else { source.rect.min.y },
        );
        let far = at + DVec2::new(if east { 1. } else { -1. }, if north { 1. } else { -1. }) * REACH as f64;
        let rect = Rect {
            min: at.min(far),
            max: at.max(far),
        };
        Some((
            Self {
                handle: source.handle,
                side: 4 + which,
                start: 0,
                signature: hash.finish(),
                cells: Self::fill(rect),
            },
            rect,
            ceiling,
        ))
    }

    pub fn candidate(source: &Source, side: usize, start: usize) -> Option<(Self, Rect, f64)> {
        let edge = source.edge[side].get(start..=start + SEGMENT)?;
        if !source.water.is_finite()
            || !source
                .comp
                .start_height
                .into_iter()
                .chain(source.comp.height_range)
                .all(f32::is_finite)
        {
            return None;
        }
        if !edge.windows(2).any(|row| row[0].is_some() && row[1].is_some()) {
            return None;
        }
        let a = point(source, side, start, 0);
        let b = point(source, side, start + SEGMENT, REACH);
        let rect = Rect {
            min: a.min(b),
            max: a.max(b),
        };
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        for f in source
            .comp
            .start_height
            .into_iter()
            .chain(source.comp.height_range)
            .chain([source.water])
        {
            f.to_bits().hash(&mut hash);
        }
        for (&height, normal) in edge.iter().zip(&source.boundary_normals[side][start..=start + SEGMENT]) {
            height.map(|h| h.map(f32::to_bits)).hash(&mut hash);
            normal.to_array().map(f32::to_bits).hash(&mut hash);
        }
        for grade in &source.grade[side][start..=start + SEGMENT] {
            grade.to_bits().hash(&mut hash);
        }
        let ceiling = edge.iter().flatten().map(|h| f64::from(h[0])).fold(f64::NEG_INFINITY, f64::max);
        let mut cells = Self::fill(rect);
        // Do not claim a gap from an unreceived terrain patch on behalf of
        // this source when a second received source can fill that quadrant.
        for lane in 0..SEGMENT / CELL {
            if edge[lane * CELL..=(lane + 1) * CELL]
                .windows(2)
                .any(|e| e[0].is_some() && e[1].is_some())
            {
                continue;
            }
            if side < 2 {
                for col in &mut cells {
                    *col &= !(1u64 << lane);
                }
            } else {
                cells[lane] = 0;
            }
        }
        ceiling.is_finite().then_some((
            Self {
                handle: source.handle,
                side,
                start,
                signature: hash.finish(),
                cells,
            },
            rect,
            ceiling,
        ))
    }

    pub fn mesh(self, source: &Source) -> Mesh {
        if self.side >= 4 {
            return self.corner_mesh(source);
        }
        let (side, start) = (self.side, self.start);
        let first = point(source, side, start, 0);
        let far = point(source, side, start + SEGMENT, REACH);
        let domain_min = first.min(far);
        let mut mesh = Mesh {
            handle: source.handle,
            water: source.water,
            origin: source.rect.min,
            domain_min,
            vertices: Vec::new(),
            frames: Vec::new(),
            indices: Vec::new(),
            cells: BTreeMap::new(),
            min: Vec3::splat(f32::INFINITY),
            max: Vec3::splat(f32::NEG_INFINITY),
        };
        // The same signed height and first derivative meet the stream's seam.
        // A shared datum keeps adjacent partial strips continuous.
        let deep = source.water - 128.;
        let mut grid = [[None; SEGMENT + 1]; REACH / 4 + 1];
        for (row, verts) in grid.iter_mut().enumerate() {
            let d = row * 4;
            for (i, slot) in verts.iter_mut().enumerate() {
                let t = start + i;
                let Some([h, slope]) = source.edge[side][t] else { continue };
                let p = (point(source, side, t, d) - source.rect.min).as_vec2();
                let height = |distance: f32| profile_to(h, slope, source.grade[side][t], source.water, distance, deep.min(h - 4.));
                let z = height(d as f32);
                let dz = (height(d as f32 + 0.25) - height((d as f32 - 0.25).max(0.))) / if d == 0 { 0.25 } else { 0.5 };
                let seam = source.boundary_normals[side][t];
                let outward = [Vec3::NEG_X, Vec3::X, Vec3::NEG_Y, Vec3::Y][side];
                let along = if side < 2 { Vec3::Y } else { Vec3::X };
                let dz_along = -seam.dot(along) / seam.z.max(0.01);
                let normal = if d == 0 {
                    seam
                } else {
                    (Vec3::Z - outward * dz - along * dz_along).normalize_or(Vec3::Z)
                };
                let tangent = (Vec3::X - normal * normal.x).normalize_or(Vec3::Y);
                let pos = p.extend(z);
                let mut vertex = Vertex::new(pos.to_array(), normal.to_array(), source.composition(p, z));
                vertex.normal[3] = pack_snorm(1.);
                *slot = Some(mesh.vertices.len() as u16);
                mesh.vertices.push(vertex);
                mesh.frames.push(pack_terrain_frame(normal, tangent));
                mesh.min = mesh.min.min(pos);
                mesh.max = mesh.max.max(pos);
            }
        }
        for (row, grids) in grid.windows(2).enumerate() {
            for along in (0..SEGMENT).step_by(4) {
                let p = point(source, side, start + along, row * 4);
                let q = point(source, side, start + along + 4, row * 4 + 4);
                let cell = p.min(q) - domain_min;
                if !self.covered(cell) {
                    continue;
                }
                let begin = mesh.indices.len();
                for i in along..along + 4 {
                    if let [Some(a), Some(b), Some(c), Some(d)] = [grids[0][i], grids[0][i + 1], grids[1][i], grids[1][i + 1]] {
                        if matches!(side, 0 | 3) {
                            mesh.indices.extend([a, b, c, b, d, c]);
                        } else {
                            mesh.indices.extend([a, c, b, b, c, d]);
                        }
                    }
                }
                if mesh.indices.len() > begin {
                    mesh.cells.insert([cell.x as i64, cell.y as i64, 4], [begin, mesh.indices.len()]);
                }
            }
        }
        mesh
    }
    fn covered(&self, cell: DVec2) -> bool {
        let c = cell.as_uvec2() / CELL as u32;
        self.cells[c.x as usize] & (1 << c.y) != 0
    }

    // The cardinal strips meet on the axes. Fill their exterior quadrant
    // from the same radial corner profile used in the refined mesh.
    fn corner_mesh(&self, source: &Source) -> Mesh {
        let (_, rect, peak) = Self::corner(source, self.side - 4).expect("received corner");
        let deep = (source.water - 128.).min(peak as f32 - 4.);
        let mut mesh = Mesh {
            handle: source.handle,
            water: source.water,
            origin: source.rect.min,
            domain_min: rect.min,
            vertices: Vec::with_capacity((COLS + 1).pow(2)),
            frames: Vec::with_capacity((COLS + 1).pow(2)),
            indices: Vec::new(),
            cells: BTreeMap::new(),
            min: Vec3::splat(f32::INFINITY),
            max: Vec3::splat(f32::NEG_INFINITY),
        };
        for y in 0..=COLS {
            for x in 0..=COLS {
                let p = rect.min + DVec2::new(x as f64, y as f64) * CELL as f64;
                let z = source.profile(p, deep).expect("corner is inside offshore support");
                let slope =
                    |axis| (source.profile(p + axis * 0.25, deep).unwrap_or(z) - source.profile(p - axis * 0.25, deep).unwrap_or(z)) * 2.;
                let normal = Vec3::new(-slope(DVec2::X), -slope(DVec2::Y), 1.).normalize_or(Vec3::Z);
                let tangent = (Vec3::X - normal * normal.x).normalize_or(Vec3::Y);
                let xy = (p - source.rect.min).as_vec2();
                let pos = xy.extend(z);
                let mut v = Vertex::new(pos.to_array(), normal.to_array(), source.composition(xy, z));
                v.normal[3] = pack_snorm(1.);
                mesh.vertices.push(v);
                mesh.frames.push(pack_terrain_frame(normal, tangent));
                mesh.min = mesh.min.min(pos);
                mesh.max = mesh.max.max(pos);
                if x < COLS && y < COLS && self.covered(p - rect.min) {
                    let a = (y * (COLS + 1) + x) as u16;
                    let c = a + (COLS + 1) as u16;
                    let begin = mesh.indices.len();
                    mesh.indices.extend([a, a + 1, c, a + 1, c + 1, c]);
                    mesh.cells
                        .insert([(x * CELL) as i64, (y * CELL) as i64, CELL as i64], [begin, begin + 6]);
                }
            }
        }
        mesh
    }
}

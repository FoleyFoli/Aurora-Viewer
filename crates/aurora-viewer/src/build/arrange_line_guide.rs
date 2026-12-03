//! The edit path still defines spacing and tangents. Its visible and pickable
//! guide is split at the edges of the one-metre terrain triangles.
use super::placer_surface::{SurfaceMode, terrain};
use crate::world::World;
use glam::Vec3;
use std::ops::Deref;

#[derive(Default)]
pub(super) struct GuidePath {
    points: Vec<Vec3>,
    // Map a hit on a subdivided legacy segment back to its control span.
    pub(super) edges: Vec<usize>,
}

impl Deref for GuidePath {
    type Target = [Vec3];
    fn deref(&self) -> &[Vec3] {
        &self.points
    }
}

impl GuidePath {
    pub(super) fn new(world: &World, poly: &[Vec3], anchors: &[Vec3], mode: Option<SurfaceMode>) -> Self {
        let raw = || Self {
            points: poly.to_vec(),
            edges: (0..poly.len().saturating_sub(1)).collect(),
        };
        if mode == Some(SurfaceMode::Terrain) {
            return Self::sampled(poly, |_, p| terrain(world, p).map(|hit| hit.point.z));
        }
        if !mode.is_some_and(SurfaceMode::scene) || poly.len() < 2 || anchors.len() < 2 {
            return raw();
        }
        // Curves pass through their endpoints but generally not their control
        // handles. Classify each actual span from its original pins, so a
        // deck at one end of a continuous line does not flatten distant land.
        let grounded: Vec<_> = anchors
            .iter()
            .map(|p| terrain(world, *p).is_some_and(|h| (h.point.z - p.z).abs() <= 0.08))
            .collect();
        if grounded.iter().all(|ground| !*ground) {
            return raw();
        }
        if grounded.iter().all(|ground| *ground) {
            return Self::sampled(poly, |_, p| terrain(world, p).map(|hit| hit.point.z));
        }
        let mut spans = vec![false; poly.len() - 1];
        let (mut first_edge, mut first_anchor) = (0, 0);
        for (edge, end) in poly.iter().skip(1).enumerate() {
            if let Some(next) = anchors[first_anchor + 1..].iter().position(|a| a.abs_diff_eq(*end, 0.001)) {
                let last_anchor = first_anchor + 1 + next;
                if grounded[first_anchor..=last_anchor].iter().all(|g| *g) {
                    spans[first_edge..=edge].fill(true);
                }
                first_anchor = last_anchor;
                first_edge = edge + 1;
            }
        }
        Self::sampled(poly, |edge, p| {
            let ground = terrain(world, p).map(|h| h.point.z);
            if spans[edge] {
                ground
            } else {
                Some(ground.map_or(p.z, |z| p.z.max(z)))
            }
        })
    }

    fn sampled(poly: &[Vec3], sample: impl Fn(usize, Vec3) -> Option<f32>) -> Self {
        // A gap marks missing terrain. Painter3d's world-line clipper and
        // path hit testing both reject segments adjacent to a nonfinite point.
        let project = |edge, p: Vec3| Vec3::new(p.x, p.y, sample(edge, p).unwrap_or(f32::NAN));
        let mut guide = Self::default();
        let Some(&first) = poly.first() else { return guide };
        guide.points.push(project(0, first));
        let mut cuts = Vec::new();
        for (edge, pair) in poly.windows(2).enumerate() {
            let [a, b] = [pair[0], pair[1]];
            cuts.clear();
            // x = k, y = k, and x - y = k describe every triangle edge.
            // The guard bounds work for oversized paths imported from disk.
            for (start, end) in [(a.x, b.x), (a.y, b.y), (a.x - a.y, b.x - b.y)] {
                let lo = start.min(end).floor();
                let hi = start.max(end).ceil();
                if hi - lo > 4096. {
                    continue;
                }
                for i in 1..((hi - lo) as usize) {
                    let t = (lo + i as f32 - start) / (end - start);
                    if t > 0. && t < 1. {
                        cuts.push(t);
                    }
                }
            }
            cuts.sort_unstable_by(f32::total_cmp);
            cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-7);
            let first_index = guide.points.len() - 1;
            for t in cuts.iter().copied().chain(std::iter::once(1.)) {
                let point = project(edge, a.lerp(b, t));
                let n = guide.points.len();
                if n > first_index + 1 {
                    // Flat terrain and coplanar faces share one draw segment.
                    let from = guide.points[n - 2];
                    let chord = point - from;
                    let middle = guide.points[n - 1] - from;
                    if middle.cross(chord).length_squared() <= 1e-10 * chord.length_squared() {
                        guide.points[n - 1] = point;
                        continue;
                    }
                }
                guide.points.push(point);
                guide.edges.push(edge);
            }
        }
        guide
    }
}

/// Cached independently of draft status and member poses. A Make Live receipt
/// changes the journal revision without changing other rows' displayed paths.
pub(super) struct SavedGuide {
    pub(super) number: u64,
    pub(super) first_join: Option<super::arrange_line::snapping::Join>,
    pub(super) last_join: Option<super::arrange_line::snapping::Join>,
    mode: super::arrange_line::LineMode,
    leading_spans: u8,
    smooth: bool,
    surface: SurfaceMode,
    anchors: Vec<[f32; 3]>,
    pub(super) path: GuidePath,
    pub(super) nodes: Vec<Vec3>,
}
impl SavedGuide {
    pub(super) fn matches(&self, row: &super::local_draft::SavedLine) -> bool {
        self.mode == row.mode
            && self.leading_spans == row.leading_spans
            && self.smooth == row.smooth
            && self.surface == row.surface_mode()
            && self.anchors == row.anchors
    }
    pub(super) fn new(world: &World, off: Vec3, row: &super::local_draft::SavedLine) -> Self {
        use super::arrange_line_geometry::{LineMode, Path};
        let anchors: Vec<_> = row.anchors.iter().map(|v| off + Vec3::from_array(*v)).collect();
        let nodes = anchors
            .iter()
            .enumerate()
            .filter(|(i, _)| {
                *i == 0
                    || *i + 1 == anchors.len()
                    || row.mode == LineMode::Legacy
                    || ((row.mode == LineMode::Continuous || *i <= usize::from(row.leading_spans) * 2) && *i % 2 == 0)
            })
            .map(|(_, p)| *p)
            .collect();
        let raw = Path::with_prefix(row.mode, &anchors, row.smooth, row.leading_spans);
        use super::arrange_line::snapping::Join;
        // An endpoint connects to its nearest span, never the entire chain.
        let first_ends_at = if row.leading_spans > 0 || row.mode == LineMode::Continuous {
            3.min(anchors.len())
        } else {
            anchors.len()
        };
        let last_starts_at = match row.mode {
            LineMode::Continuous => anchors.len().saturating_sub(3),
            _ => (usize::from(row.leading_spans) * 2).min(anchors.len()),
        };
        let (first_join, last_join) = if row.mode == LineMode::Legacy {
            let samples = if row.smooth && anchors.len() > 2 {
                super::arrange_line_geometry::LEGACY_SUBDIVISIONS + 1
            } else {
                2
            };
            let n = samples.min(raw.points.len());
            (
                Join::legacy_span(&raw.points[..n], true),
                Join::legacy_span(&raw.points[raw.points.len() - n..], false),
            )
        } else {
            (
                Join::at_end(&anchors[..first_ends_at], true),
                Join::at_end(&anchors[last_starts_at..], false),
            )
        };
        Self {
            number: row.number,
            first_join,
            last_join,
            mode: row.mode,
            leading_spans: row.leading_spans,
            smooth: row.smooth,
            surface: row.surface_mode(),
            anchors: row.anchors.clone(),
            path: GuidePath::new(world, &raw.points, &anchors, Some(row.surface_mode())),
            nodes,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scene_builder_guide_tracks_ridge_cell_diagonal_and_keeps_legacy_span_index() {
        // In this folded grid each surface is piecewise planar. The first
        // segment crosses the A-D diagonal strictly inside the cell.
        let z = |p: Vec3| Some((p.x - p.y).abs() + (p.x - 1.).abs());
        let a = Vec3::new(0.1, 0.7, 20.);
        let b = Vec3::new(1.7, 0.7, 35.);
        let c = Vec3::new(2.1, 0.7, 45.);
        let guide = GuidePath::sampled(&[a, b, c], |_, p| z(p));
        assert_eq!(guide.edges, [0, 0, 0, 1]);
        for pair in guide.windows(2) {
            let mid = pair[0].midpoint(pair[1]);
            assert!((mid.z - z(mid).unwrap()).abs() < 1e-5);
        }
        let reverse = GuidePath::sampled(&[c, b, a], |_, p| z(p));
        assert!(guide.iter().zip(reverse.iter().rev()).all(|(a, b)| a.abs_diff_eq(*b, 1e-5)));
    }
    #[test]
    fn scene_builder_mixed_guide_keeps_the_deck_and_drapes_a_separate_ground_span() {
        let (mut world, _, _, _) = super::super::placement_group::tests::fixture(1);
        let region = world.main_region.unwrap();
        let map = &mut world.regions.get_mut(&region).unwrap().heightmap;
        for y in 64..=65 {
            map.heights[(y * map.size_x + 65) as usize] = 3.;
        }
        let points = [Vec3::new(64., 64.25, 0.), Vec3::new(66., 64.25, 0.), Vec3::new(68., 64.25, 8.)];
        let g = GuidePath::new(&world, &points, &points, Some(SurfaceMode::Scene));
        assert_eq!(g.first().copied(), Some(points[0]));
        assert_eq!(g.last().copied(), Some(points[2]));
        assert!(g.iter().any(|p| p.abs_diff_eq(Vec3::new(65., 64.25, 3.), 0.0001)));
        assert!(g.edges.iter().any(|e| *e == 1));
        let free = GuidePath::new(&world, &points, &points, None);
        assert_eq!(&free[..], &points);
    }
    #[test]
    fn scene_builder_surface_height_uses_the_rendered_triangle_on_each_side_of_the_diagonal() {
        let (mut world, _, _, _) = super::super::placement_group::tests::fixture(1);
        let map = &mut world.regions.get_mut(&world.main_region.unwrap()).unwrap().heightmap;
        for (x, y, z) in [(64, 64, 0.), (65, 64, 0.), (64, 65, 0.), (65, 65, 4.)] {
            map.heights[(y * map.size_x + x) as usize] = z;
        }
        for (fx, fy, height, normal) in [
            (0.75, 0.25, 1., Vec3::new(0., -4., 1.)),
            (0.25, 0.5, 1., Vec3::new(-4., 0., 1.)),
            (0.5, 0.5, 2., Vec3::new(0., -4., 1.)),
        ] {
            let hit = terrain(&world, Vec3::new(64. + fx, 64. + fy, 20.)).unwrap();
            assert!((hit.point.z - height).abs() < 1e-5);
            assert!(hit.normal.abs_diff_eq(normal.normalize(), 1e-5));
        }
    }
}

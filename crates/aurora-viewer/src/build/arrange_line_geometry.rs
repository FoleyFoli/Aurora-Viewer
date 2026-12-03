//! Region-space paths for Arrange. Control points and asset spacing are independent.
use super::geom::Cam;
use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};

pub(super) const LEGACY_SUBDIVISIONS: usize = 16;
pub(crate) const MAX_CONTROLS: usize = 32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum LineMode {
    /// Build 19 stored an interpolated path or a polyline through the anchors.
    #[default]
    Legacy,
    Straight,
    Curve,
    Complex,
    Continuous,
}

impl LineMode {
    pub(crate) fn valid_count(self, n: usize) -> bool {
        match self {
            Self::Legacy => (2..=MAX_CONTROLS).contains(&n),
            Self::Straight => n == 2,
            Self::Curve => n == 3,
            Self::Complex => n == 4,
            Self::Continuous => (3..=MAX_CONTROLS).contains(&n) && n % 2 == 1,
        }
    }
}

pub(super) fn legacy_polyline(points: &[Vec3], smooth: bool) -> Vec<Vec3> {
    if !smooth || points.len() < 3 {
        return points.to_vec();
    }
    let mut out = Vec::with_capacity(1 + (points.len() - 1) * LEGACY_SUBDIVISIONS);
    out.push(points[0]);
    for i in 0..points.len() - 1 {
        let a = points[i.saturating_sub(1)];
        let b = points[i];
        let c = points[i + 1];
        let d = points[(i + 2).min(points.len() - 1)];
        for j in 1..=LEGACY_SUBDIVISIONS {
            let t = j as f32 / LEGACY_SUBDIVISIONS as f32;
            out.push((2. * b + (-a + c) * t + (2. * a - 5. * b + 4. * c - d) * t * t + (-a + 3. * b - 3. * c + d) * t * t * t) * 0.5);
        }
    }
    out
}

/// Circular-arc cubic stretched along its two guide legs. A right angle
/// produces a quarter ellipse; an exact reversal collapses both end handles.
pub(super) fn basic_controls(start: Vec3, guide: Vec3, end: Vec3) -> [Vec3; 4] {
    let incoming = guide - start;
    let outgoing = end - guide;
    let dot = incoming.normalize_or_zero().dot(outgoing.normalize_or_zero()).clamp(-1., 1.);
    let half_cos = ((1. + dot) * 0.5).sqrt();
    let fraction = (4. / 3.) * half_cos / (1. + half_cos);
    [start, start + incoming * fraction, end - outgoing * fraction, end]
}

#[derive(Default)]
pub(super) struct Path {
    pub points: Vec<Vec3>,
    /// One incoming and one outgoing curve derivative per flattened edge.
    directions: Vec<[Vec3; 2]>,
}

impl Path {
    fn push_edge(&mut self, end: Vec3, from: Vec3, to: Vec3) {
        self.points.push(end);
        self.directions.push([from, to]);
    }

    fn segment(&mut self, points: &[Vec3]) {
        match points {
            [a, b] => self.push_edge(*b, *b - *a, *b - *a),
            [a, guide, end] => self.cubic(basic_controls(*a, *guide, *end), 0),
            [a, b, c, d] => self.cubic([*a, *b, *c, *d], 0),
            _ => {}
        }
    }

    fn cubic(&mut self, [a, b, c, d]: [Vec3; 4], depth: u8) {
        // Distance to the finite chord also catches collinear reversals and closed loops.
        // Length excess catches reversals inside a chord with nonmonotonic handles.
        let chord = d - a;
        let deviation = |handle: Vec3| {
            let t = ((handle - a).dot(chord) / chord.length_squared().max(f32::EPSILON)).clamp(0., 1.);
            (a + chord * t).distance_squared(handle)
        };
        let tolerance = 0.0025;
        if depth == 12
            || (deviation(b).max(deviation(c)) <= tolerance * tolerance
                && a.distance(b) + b.distance(c) + c.distance(d) - chord.length() <= tolerance)
        {
            self.push_edge(d, b - a, d - c);
            return;
        }
        let ab = a.midpoint(b);
        let bc = b.midpoint(c);
        let cd = c.midpoint(d);
        let abc = ab.midpoint(bc);
        let bcd = bc.midpoint(cd);
        let mid = abc.midpoint(bcd);
        self.cubic([a, ab, abc, mid], depth + 1);
        self.cubic([mid, bcd, cd, d], depth + 1);
    }

    #[cfg(test)]
    pub fn new(mode: LineMode, controls: &[Vec3], smooth: bool) -> Self {
        Self::with_prefix(mode, controls, smooth, 0)
    }

    /// A chain can finish its last span with a different construction method.
    /// Earlier continuous spans share their endpoints with the next span.
    pub fn with_prefix(mode: LineMode, controls: &[Vec3], smooth: bool, leading_spans: u8) -> Self {
        let Some(first) = controls.first() else { return Self::default() };
        let mut path = Self {
            points: vec![*first],
            directions: vec![],
        };
        let mut controls = controls;
        for _ in 0..leading_spans {
            let Some(span) = controls.get(..3) else { return path };
            path.segment(span);
            controls = &controls[2..];
        }
        match mode {
            LineMode::Legacy => {
                let poly = legacy_polyline(controls, smooth);
                for edge in poly.windows(2) {
                    path.segment(edge);
                }
            }
            LineMode::Continuous => {
                let mut i = 0;
                while i + 1 < controls.len() {
                    path.segment(&controls[i..(i + 3).min(controls.len())]);
                    i += 2;
                }
            }
            _ => path.segment(controls),
        }
        path
    }

    pub fn length(&self) -> f32 {
        self.points.windows(2).map(|p| p[0].distance(p[1])).sum()
    }

    /// Walk once, carrying the distance through joins. A last partial interval is left
    /// empty. Existing groups and legacy documents can request fitted endpoint spacing.
    pub fn stops(&self, count: usize, spacing: f32) -> (Vec<Vec3>, Vec<Vec3>) {
        let mut stops = Vec::with_capacity(count);
        let mut tangents = Vec::with_capacity(count);
        let mut distance_before = 0.;
        let mut edge = 0;
        let mut lengths = self.points.windows(2).map(|p| p[0].distance(p[1]));
        let Some(mut length) = lengths.next() else {
            return (stops, tangents);
        };
        for n in 0..count {
            let distance = n as f32 * spacing;
            while edge + 1 < self.directions.len() && (length == 0. || distance >= distance_before + length) {
                distance_before += length;
                edge += 1;
                length = lengths.next().unwrap_or_default();
            }
            let a = self.points[edge];
            let b = self.points[edge + 1];
            let t = ((distance - distance_before) / length.max(f32::EPSILON)).clamp(0., 1.);
            stops.push(a.lerp(b, t));
            let [start, end] = self.directions[edge];
            let chord = (b - a).normalize_or(Vec3::X);
            tangents.push(start.lerp(end, t).normalize_or(chord));
        }
        (stops, tangents)
    }
}

#[cfg(test)]
pub(super) fn polyline_for(mode: LineMode, controls: &[Vec3], legacy_smooth: bool) -> Vec<Vec3> {
    Path::new(mode, controls, legacy_smooth).points
}

/// Find the nearest visible stroke segment and recover its world-space hit.
fn projected_path_hit(cam: &Cam, poly: &[Vec3], cursor: (f32, f32), radius: f32) -> Option<(usize, Vec3, f32)> {
    let cursor = Vec2::from(cursor);
    let screen = |clip| {
        let p = cam.clip_to_screen(clip);
        Vec2::new(p.x * cam.ppp, p.y * cam.ppp)
    };
    poly.windows(2)
        .enumerate()
        .filter_map(|(i, edge)| {
            let [mut a, mut b] = [edge[0], edge[1]];
            if !a.is_finite() || !b.is_finite() {
                return None;
            }
            let (mut ca, mut cb) = (cam.clip(a), cam.clip(b));
            // A long straight may pass through the camera plane. Its entire visible
            // portion remains selectable even if one control point is behind the eye.
            const NEAR_W: f32 = 0.01;
            if ca.w <= NEAR_W && cb.w <= NEAR_W {
                return None;
            }
            if ca.w < NEAR_W {
                let t = (NEAR_W - ca.w) / (cb.w - ca.w);
                a = a.lerp(b, t);
                ca = ca.lerp(cb, t);
            } else if cb.w < NEAR_W {
                let t = (NEAR_W - cb.w) / (ca.w - cb.w);
                b = b.lerp(a, t);
                cb = cb.lerp(ca, t);
            }
            let start = screen(ca);
            let delta = screen(cb) - start;
            let t = ((cursor - start).dot(delta) / delta.length_squared().max(f32::EPSILON)).clamp(0., 1.);
            let distance = (start + delta * t).distance(cursor);
            // Screen-space interpolation needs the two clip depths to recover the
            // corresponding world-space point when looking along a hedge or fence.
            let frac = t * ca.w / ((1. - t) * cb.w + t * ca.w);
            (distance <= radius).then_some((i, a.lerp(b, frac), distance))
        })
        .min_by(|a, b| a.2.total_cmp(&b.2))
}

pub(super) fn path_hit(cam: &Cam, poly: &[Vec3], cursor: (f32, f32), radius: f32) -> Option<(usize, f32)> {
    projected_path_hit(cam, poly, cursor, radius).map(|(index, _, distance)| (index, distance))
}

pub(super) fn snap_path(cam: &Cam, poly: &[Vec3], cursor: (f32, f32), radius: f32) -> Option<(Vec3, f32)> {
    projected_path_hit(cam, poly, cursor, radius).map(|(_, at, distance)| (at, distance))
}

/// Constrain the outgoing control leg to the nearest perpendicular in plan view.
/// Height remains the picked surface height. Either side of the pivot is valid.
pub(super) fn right_angle(before: Vec3, pivot: Vec3, point: Vec3, tolerance_degrees: f32) -> Option<Vec3> {
    let incoming = (pivot - before).truncate().try_normalize()?;
    let outgoing = (point - pivot).truncate();
    let direction = outgoing.try_normalize()?;
    if incoming.dot(direction).abs() > tolerance_degrees.to_radians().sin() {
        return None;
    }
    let normal = incoming.perp();
    Some((pivot.truncate() + normal * normal.dot(outgoing)).extend(point.z))
}

/// Keep a new span on the forward ray of the previous end tangent in plan view.
pub(super) fn forward_tangent(start: Vec3, guide: Vec3, join: Vec3, point: Vec3, tolerance_degrees: f32) -> Option<Vec3> {
    let [a, b, c, _] = basic_controls(start, guide, join);
    // When an endpoint derivative vanishes, the first distinct control gives
    // the direction of travel arbitrarily close to that endpoint.
    let incoming = [c, b, a].into_iter().find(|p| *p != join)?;
    let incoming = (join - incoming).truncate().try_normalize()?;
    let outgoing = (point - join).truncate();
    if incoming.dot(outgoing.try_normalize()?) < tolerance_degrees.to_radians().cos() {
        return None;
    }
    Some((join.truncate() + incoming * incoming.dot(outgoing)).extend(point.z))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arrange_line_curve_uses_tangent_arc_and_complex_uses_explicit_cubic() {
        let p = [Vec3::ZERO, Vec3::Y * 8., Vec3::new(8., 8., 0.), Vec3::X * 8.];
        let arc = polyline_for(LineMode::Curve, &p[..3], false);
        let diag = 8. / 2_f32.sqrt();
        assert!(arc.iter().any(|q| q.abs_diff_eq(Vec3::new(8. - diag, diag, 0.), 0.001)));
        assert!(!arc.contains(&p[1]));
        let cubic = polyline_for(LineMode::Complex, &p, false);
        assert!(cubic.iter().any(|q| q.abs_diff_eq(Vec3::new(4., 6., 0.), 0.001)));
        assert_eq!(cubic.last(), Some(&p[3]));
    }

    #[test]
    fn arrange_line_arc_matches_unequal_right_angle_and_handles_flat_or_collapsed_guides() {
        let p = [Vec3::ZERO, Vec3::X * 296., Vec3::new(296., 240., 0.)];
        let arc = Path::new(LineMode::Curve, &p, false);
        assert!((arc.length() - 422.12).abs() < 1.);
        assert!(arc.stops(1, 5.).1[0].abs_diff_eq(Vec3::X, 0.0001));
        for p in [
            [Vec3::ZERO, Vec3::X, Vec3::new(2., 0.0001, 0.)],
            [Vec3::ZERO, Vec3::X, Vec3::X * 0.5],
            [Vec3::ZERO, Vec3::ZERO, Vec3::X],
            [Vec3::ONE; 3],
        ] {
            let path = Path::new(LineMode::Curve, &p, false);
            assert!((path.length() - p[0].distance(p[2])).abs() < 0.0001);
            assert!(path.points.iter().all(|v| v.is_finite()));
            assert_eq!(path.points.last(), Some(&p[2]));
        }
    }

    #[test]
    fn arrange_line_spacing_carries_through_joins_and_leaves_remainder() {
        let p = [Vec3::ZERO, Vec3::X, Vec3::X * 2., Vec3::new(2., 2., 0.), Vec3::new(2., 4., 0.)];
        let chain = Path::new(LineMode::Continuous, &p, false);
        let (centres, tangents) = chain.stops(3, 2.5);
        assert_eq!(centres, vec![p[0], Vec3::new(2., 0.5, 0.), Vec3::new(2., 3., 0.)]);
        assert_eq!(tangents, vec![Vec3::X, Vec3::Y, Vec3::Y]);
        assert_eq!(chain.length(), 6.);
        assert_eq!(chain.points.iter().filter(|v| **v == p[2]).count(), 1);
    }

    #[test]
    fn arrange_line_short_curve_and_wide_spacing_use_tangent_at_start() {
        let curve = Path::new(LineMode::Curve, &[Vec3::ZERO, Vec3::Y, Vec3::ONE], false);
        let (centres, tangents) = curve.stops(1, 40.);
        assert_eq!(centres, vec![Vec3::ZERO]);
        assert!(tangents[0].abs_diff_eq(Vec3::Y, 0.0001));
    }

    #[test]
    fn arrange_line_continuous_tangent_uses_forward_curve_direction_and_keeps_height() {
        let a = Vec3::ZERO;
        let b = Vec3::X * 6.;
        let join = b + Vec3::Y * 4.;
        let near = join + Vec3::new(0.1, 5., 2.);
        assert_eq!(forward_tangent(a, b, join, near, 5.), Some(Vec3::new(6., 9., 2.)));
        assert!(forward_tangent(a, b, join, join - Vec3::Y, 5.).is_none());
        assert!(forward_tangent(a, b, b + Vec3::Z, near, 5.).is_none());
        assert!(forward_tangent(a, a, a, near, 5.).is_none());
        // A folded-back basic handle can collapse to a straight from A to C.
        let joined = Vec3::X * 3.;
        assert_eq!(forward_tangent(a, b, joined, b, 5.), Some(b));
    }

    #[test]
    fn arrange_line_angle_snap_uses_local_heading_and_keeps_elevation() {
        let pivot = Vec3::new(4., 4., 2.);
        let at = Vec3::new(7., 1.1, 8.);
        let snapped = right_angle(Vec3::ZERO, pivot, at, 5.).unwrap();
        assert!(pivot.truncate().dot((snapped - pivot).truncate()).abs() < 0.0001);
        assert_eq!(snapped.z, at.z);
        assert!(right_angle(Vec3::ZERO, pivot, Vec3::new(8., 4., 0.), 5.).is_none());
        assert!(right_angle(pivot, pivot, at, 5.).is_none());
    }

    #[test]
    fn arrange_line_snap_respects_perspective_depth() {
        let eye = Vec3::ZERO;
        let vp = glam::Mat4::from_cols(glam::Vec4::X, glam::Vec4::Y, -glam::Vec4::W, glam::Vec4::Z);
        let cam = Cam::new(eye, -Vec3::Z, vp, 1., 800., 800., 1.);
        let a = Vec3::new(-1., 0., -2.);
        let b = Vec3::new(5., 0., -10.);
        let cursor = cam.project_px(a.lerp(b, 1. / 6.)).unwrap();
        let (snap, _) = snap_path(&cam, &[a, b], cursor, 5.).unwrap();
        assert!(snap.abs_diff_eq(a.lerp(b, 1. / 6.), 0.0001));
        assert!(snap_path(&cam, &[a, b], (cursor.0, cursor.1 + 10.), 5.).is_none());
        let behind = Vec3::new(-2., 0., 2.);
        let on_stroke = behind.lerp(b, 0.65);
        let cursor = cam.project_px(on_stroke).unwrap();
        assert!(snap_path(&cam, &[behind, b], cursor, 5.).unwrap().0.abs_diff_eq(on_stroke, 0.002));
    }
}

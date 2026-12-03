//! The endpoint, tangent and length all belong to the same authored span. A
//! repaired/draped display guide may have very different length on rough land.
use super::{Draft, LineMode, LineSnapKind, SavedGuide, Vec3};
use crate::build::{
    arrange_line_geometry::{basic_controls, span_length},
    geom::Cam,
};
use glam::Vec2;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum AngleStep {
    Off,
    Right,
    #[default]
    Diagonal,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Guides {
    pub angle: AngleStep,
    pub length: bool,
    pub previous: bool,
    pub step: f32,
}

impl Default for Guides {
    fn default() -> Self {
        Self {
            angle: AngleStep::Diagonal,
            length: true,
            previous: true,
            step: 1.,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct LengthMark {
    pub(super) metres: f32,
    pub(super) previous: bool,
}

#[derive(Clone, Copy)]
pub(in crate::build) struct Join {
    direction: Vec3,
    length: f32,
}

impl Join {
    pub(in crate::build) fn legacy_span(points: &[Vec3], reverse: bool) -> Option<Self> {
        let (endpoint, neighbour) = if reverse {
            (points.first()?, points[1..].iter().find(|p| *p != &points[0])?)
        } else {
            (points.last()?, points.iter().rev().find(|p| *p != points.last().unwrap())?)
        };
        Some(Self {
            direction: (*endpoint - *neighbour).normalize_or_zero(),
            length: points.windows(2).map(|pair| pair[0].distance(pair[1])).sum(),
        })
    }

    // The direction points into the endpoint even when extending backwards
    // from a saved row's first control. Skip coincident Bezier end handles.
    pub(in crate::build) fn at_end(controls: &[Vec3], reverse: bool) -> Option<Self> {
        let endpoint = if reverse { controls.first()? } else { controls.last()? };
        let raw = match controls {
            [a, b] => [*a, *a, *b, *b],
            [a, b, c] => basic_controls(*a, *b, *c),
            [a, b, c, d] => [*a, *b, *c, *d],
            _ => return None,
        };
        let toward = if reverse {
            [raw[1], raw[2], raw[3]]
        } else {
            [raw[2], raw[1], raw[0]]
        };
        let before = toward.into_iter().find(|p| p != endpoint)?;
        Some(Self {
            direction: (*endpoint - before).normalize_or_zero(),
            length: span_length(controls),
        })
    }
}

fn turn_angle(before: Vec3, pivot: Vec3, at: Vec3, step: AngleStep, allow_forward: bool) -> Option<(Vec3, LineSnapKind)> {
    let interval: f32 = match step {
        AngleStep::Off => return None,
        AngleStep::Right => 90.,
        AngleStep::Diagonal => 45.,
    };
    let incoming = (pivot - before).truncate().try_normalize()?;
    let outgoing = (at - pivot).truncate();
    let direction = outgoing.try_normalize()?;
    let angle = incoming.perp_dot(direction).atan2(incoming.dot(direction)).to_degrees();
    let snapped = (angle / interval).round() * interval;
    let kind = match snapped.abs() as u16 {
        0 if allow_forward => LineSnapKind::Tangent,
        45 => LineSnapKind::FortyFive,
        90 => LineSnapKind::RightAngle,
        135 => LineSnapKind::OneThirtyFive,
        _ => return None,
    };
    if (angle - snapped).abs() > 5. {
        return None;
    }
    let axis = match kind {
        LineSnapKind::Tangent => incoming,
        LineSnapKind::RightAngle => incoming.perp(),
        _ => Vec2::from_angle(snapped.to_radians()).rotate(incoming),
    };
    Some(((pivot.truncate() + axis * axis.dot(outgoing)).extend(at.z), kind))
}

/// Slide only the endpoint along the final handle's ray. This preserves the
/// picked height and any simultaneous angle guide. A curve's arc length need
/// not be monotonic globally (e.g. a folded cubic), so solve only a local,
/// bracketed root within the magnetic capture distance.
fn fit_length(pinned: &[Vec3], tip: Vec3, target: f32, current: f32, reach: f32) -> Option<Vec3> {
    let pivot = *pinned.last()?;
    let vector = (tip - pivot).truncate();
    let radius = vector.length();
    let direction = vector.try_normalize()?;
    let at = |r: f32| (pivot.truncate() + direction * r).extend(tip.z);
    if pinned.len() == 1 {
        let horizontal_sq = target * target - (tip.z - pivot.z).powi(2);
        let corrected = horizontal_sq.sqrt();
        return (corrected.is_finite() && (corrected - radius).abs() <= reach).then(|| at(corrected));
    }
    if (current - target).abs() <= 0.0001 {
        return Some(tip);
    }
    let mut controls = [Vec3::ZERO; 4];
    controls[..pinned.len()].copy_from_slice(pinned);
    let mut residual = |r| {
        controls[pinned.len()] = at(r);
        span_length(&controls[..=pinned.len()]) - target
    };
    // Try the most natural direction first; a nearly folded curve can have
    // its nearest root on the other side of the cursor.
    let sign = (target - current).signum();
    for side in [sign, -sign] {
        let (mut lo, mut hi) = (radius, (radius + side * reach).max(0.));
        let mut a = current - target;
        let mut b = residual(hi);
        if a.signum() == b.signum() && b.abs() > 0.0001 {
            continue;
        }
        for _ in 0..16 {
            // Regula falsi converges quickly for ordinary spans. The central
            // clamp also guarantees progress near a horizontal derivative.
            let t = (a / (a - b)).clamp(0.1, 0.9);
            let r = lo + t * (hi - lo);
            let v = residual(r);
            if v.abs() <= 0.0001 {
                return Some(at(r));
            }
            if a.signum() == v.signum() {
                lo = r;
                a = v;
            } else {
                hi = r;
                b = v;
            }
        }
        let best = if a.abs() < b.abs() { (lo, a) } else { (hi, b) };
        if best.1.abs() < 0.0005 {
            return Some(at(best.0));
        }
    }
    None
}

/// Saved leading spans always use the Continuous three-control construction,
/// even when the resident subsequently finishes the row with another shape.
fn control_span(mode: LineMode, leading: u8, index: usize) -> Option<(usize, LineMode)> {
    if index == 0 || mode == LineMode::Legacy {
        return None;
    }
    let prefix = usize::from(leading) * 2;
    Some(if index <= prefix || mode == LineMode::Continuous {
        ((index - 1) / 2 * 2, LineMode::Continuous)
    } else {
        (prefix, mode)
    })
}

impl Draft {
    fn connected_join(&self, start: usize) -> Option<Join> {
        if start >= 2 {
            return Join::at_end(&self.points[start - 2..=start], false);
        }
        let first = *self.points.first()?;
        self.cached_paths
            .iter()
            .filter(|(id, _)| self.saved.as_ref().is_none_or(|s| s.id != **id))
            .filter_map(|(_, guide)| Some((guide.number, guide.join_at(first)?)))
            .max_by_key(|(n, _)| *n)
            .map(|(_, join)| join)
    }

    pub(super) fn construction_axes(&self, index: usize) -> Option<(Vec3, Vec3, bool)> {
        let (start, mode) = control_span(self.mode, self.leading_spans, index)?;
        let pinned = self.points.get(start..index)?;
        if pinned.len() == 1 {
            let join = self.connected_join(start)?;
            let pivot = self.points[start];
            return Some((pivot - join.direction * join.length, pivot, true));
        }
        match (mode, pinned) {
            (LineMode::Curve | LineMode::Continuous | LineMode::Complex, [.., before, pivot]) => Some((*before, *pivot, false)),
            _ => None,
        }
    }

    pub(super) fn construction_target(
        &self,
        cam: &Cam,
        hit: Vec3,
        index: usize,
        last_mark: Option<LengthMark>,
    ) -> Option<(Vec3, LineSnapKind, Option<LengthMark>)> {
        let (start, mode) = control_span(self.mode, self.leading_spans, index)?;
        let pinned = self.points.get(start..index)?;
        let angle = self
            .construction_axes(index)
            .and_then(|(before, pivot, join)| turn_angle(before, pivot, hit, self.guides.angle, join));
        let at = angle.map_or(hit, |(p, _)| p);
        let base = angle.map(|(p, kind)| (p, kind, None));
        let n = pinned.len();
        // A repeat click can finish a basic or complex construction with
        // fewer controls. While drawing, its visible tip therefore measures
        // the same straight/basic path that the repeat click would commit.
        // Dragging an existing bend handle still only adjusts that handle.
        let repeatable_tip = self.drawing && index == self.points.len() && (n == 1 || (mode == LineMode::Complex && n == 2));
        if !(mode.valid_count(n + 1) || repeatable_tip) || (!self.guides.length && !self.guides.previous) {
            return base;
        }
        let mut span = [Vec3::ZERO; 4];
        span[..n].copy_from_slice(pinned);
        span[n] = at;
        let current = span_length(&span[..=n]);
        let step = self.guides.step.clamp(0.01, 256.);
        let regular = self.guides.length.then(|| LengthMark {
            metres: (current / step).round() * step,
            previous: false,
        });
        let previous = self
            .guides
            .previous
            .then(|| self.connected_join(start))
            .flatten()
            .map(|j| LengthMark {
                metres: j.length,
                previous: true,
            });
        let (x, y) = cam.project_px(at)?;
        let mut best: Option<(f32, Vec3, LengthMark)> = None;
        for mark in [previous, regular].into_iter().flatten() {
            let held = Some(mark) == last_mark;
            let fraction = if held { 0.25 } else { 0.16 };
            // Never cover every interval at distant zoom levels. Close up,
            // pixel-space capture and release distances keep slow drags smooth.
            let reach = (step * fraction).min(0.35);
            if mark.metres < 0.02 || (mark.metres - current).abs() > reach {
                continue;
            }
            let Some(point) = fit_length(pinned, at, mark.metres, current, reach * 2.) else {
                continue;
            };
            let Some((px, py)) = cam.project_px(point) else { continue };
            let gap = (px - x).hypot(py - y) / cam.ppp;
            let pixel_limit = if held { 10. } else { 6. };
            if gap <= pixel_limit && best.is_none_or(|(prior, _, _)| gap + 0.01 < prior) {
                best = Some((gap, point, mark));
            }
        }
        best.map(|(_, point, mark)| (point, angle.map_or(LineSnapKind::Length, |(_, k)| k), Some(mark)))
            .or(base)
    }
}

impl SavedGuide {
    fn join_at(&self, at: Vec3) -> Option<Join> {
        if self.nodes.first().is_some_and(|p| p.abs_diff_eq(at, 0.001)) {
            self.first_join
        } else if self.nodes.last().is_some_and(|p| p.abs_diff_eq(at, 0.001)) {
            self.last_join
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrange_line_continuous_tangent_uses_forward_curve_direction_and_keeps_height() {
        let forward_tangent = |a, b, c, p| {
            let join = Join::at_end(&[a, b, c], false)?;
            turn_angle(c - join.direction * join.length, c, p, AngleStep::Right, true)
                .filter(|(_, kind)| *kind == LineSnapKind::Tangent)
                .map(|(p, _)| p)
        };
        let a = Vec3::ZERO;
        let b = Vec3::X * 6.;
        let join = b + Vec3::Y * 4.;
        let near = join + Vec3::new(0.1, 5., 2.);
        assert_eq!(forward_tangent(a, b, join, near), Some(Vec3::new(6., 9., 2.)));
        assert!(forward_tangent(a, b, join, join - Vec3::Y).is_none());
        assert!(forward_tangent(a, b, b + Vec3::Z, near).is_none());
        assert!(forward_tangent(a, a, a, near).is_none());
        // A folded-back basic handle can collapse to a straight from A to C.
        let joined = Vec3::X * 3.;
        assert_eq!(forward_tangent(a, b, joined, b), Some(b));
    }

    #[test]
    fn arrange_line_angle_snap_uses_local_heading_and_keeps_elevation() {
        let right_angle = |a, b, p| turn_angle(a, b, p, AngleStep::Right, false).map(|(p, _)| p);
        let pivot = Vec3::new(4., 4., 2.);
        let at = Vec3::new(7., 1.1, 8.);
        let snapped = right_angle(Vec3::ZERO, pivot, at).unwrap();
        assert!(pivot.truncate().dot((snapped - pivot).truncate()).abs() < 0.0001);
        assert_eq!(snapped.z, at.z);
        assert!(right_angle(Vec3::ZERO, pivot, Vec3::new(8., 4., 0.)).is_none());
        assert!(right_angle(pivot, pivot, at).is_none());
    }

    #[test]
    fn scene_builder_mixed_rows_keep_earlier_spans_curve_guides() {
        for tail in [LineMode::Straight, LineMode::Complex] {
            // Two completed spans share endpoints at indices 0, 2 and 4.
            for (i, start) in [(1, 0), (2, 0), (3, 2), (4, 2)] {
                let (at, shape) = control_span(tail, 2, i).unwrap();
                assert_eq!((at, shape), (start, LineMode::Continuous));
                assert_eq!(shape.valid_count(i - start + 1), i % 2 == 0);
            }
            assert_eq!(control_span(tail, 2, 5), Some((4, tail)));
        }
    }

    #[test]
    fn scene_builder_curve_length_matches_the_placement_path_including_height() {
        for pinned in [
            vec![Vec3::ZERO, Vec3::new(2., 0., 0.5)],
            vec![Vec3::ZERO, Vec3::X, Vec3::new(2., 1., 0.5)],
        ] {
            let tip = Vec3::new(2., 3.1, 1.);
            let mut controls = pinned.clone();
            controls.push(tip);
            let length = span_length(&controls);
            let target = length - 0.10;
            let fit = fit_length(&pinned, tip, target, length, 0.4).unwrap();
            *controls.last_mut().unwrap() = fit;
            assert!((span_length(&controls) - target).abs() < 0.0005);
            assert!(fit.x == tip.x && fit.z == tip.z);
            assert!(fit.distance(controls[0]) < target - 0.02);
            let forward = Join::at_end(&controls, false).unwrap();
            let reverse = Join::at_end(&controls, true).unwrap();
            assert!((forward.length - target).abs() < 0.0005 && forward.length == reverse.length);
        }
    }
}

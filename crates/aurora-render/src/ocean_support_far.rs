//! Conservative CPU preparation for the offline opt-in far eligibility level.
//! The independent lifecycle and conforming mesh gate GPU publication; fine
//! controls and their original texture coordinates remain unchanged.
//!
//! Clearance contract is ONLY against the existing bilinear2m reference bed:
//! any positive output has every contributing reference sample known/finite,
//! one exact plane, depth>6 in the24m continuous square about that control.
//! Full physical source terrain between2m samples is not certified by this API.
//! A consumer must match the draw plane exactly and gate ALL displacement XYZ.
//! Fixed4m world-lattice triangles are covered by the tested influence bound;
//! off-lattice seam/cut triangles must pass the phase-aware per-triangle
//! footprint proof in the viewer outer planner (including displacement and
//! reference-corner reach). Arbitrary4m cut fans are NOT implicitly certified.
use glam::Vec2;
use std::sync::Arc;
pub const SIZE: usize = 192;
pub const CELL: f32 = 8.;
pub const EXTENT: f32 = SIZE as f32 * CELL;
pub const SNAP: f32 = 128.;
/// Continuous reference-bed footprint. Its bilinear contributors reach25m
/// because the2m reference samples are odd and coarse centers are4mod8.
pub const HALO: f32 = 24.;
const RAW: usize = 792;
const WIDTH: usize = 26;
#[derive(Debug)]
pub struct FarSupport {
    pub origin: [f32; 2],
    pub controls: Arc<[[f32; 2]]>,
    pub ledger: Ledger,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ledger {
    pub reference_queries: usize,
    /// Exact payload capacity held simultaneously by this reducer; excludes
    /// caller-owned immutable source snapshots and allocator headers.
    pub peak_payload_bytes: usize,
}
#[derive(Clone, Copy)]
struct Range([f32; 4]);
impl Range {
    const EMPTY: Self = Self([f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, 1.]);
    const UNKNOWN: Self = Self([0.; 4]);
    fn sample(v: Option<[f32; 2]>) -> Self {
        match v {
            Some([h, p]) if h.is_finite() && p.is_finite() && (p - h).is_finite() => Self([p - h, p, p, 1.]),
            _ => Self::UNKNOWN,
        }
    }
    fn merge(&mut self, b: Self) {
        self.0[0] = self.0[0].min(b.0[0]);
        self.0[1] = self.0[1].min(b.0[1]);
        self.0[2] = self.0[2].max(b.0[2]);
        self.0[3] = self.0[3].min(b.0[3]);
    }
    fn control(self) -> [f32; 2] {
        if self.0[3] == 0. || self.0[1] != self.0[2] {
            return [0.; 2];
        }
        let t = ((self.0[0] - 6.) / 4.).clamp(0., 1.);
        [self.0[1], t * t * (3. - 2. * t)]
    }
}
/// Complete streaming reference reduction. Every needed2m sample is queried;
/// callback Err refuses the WHOLE field (e.g. source query cap exhausted).
/// Unknown is never interpolated into positive eligibility. Origin must be a
/// world128m snap. Fine-grid callbacks must use the production2m exclusion helper.
/// Consumers may use a control ONLY for its exact draw plane. This function
/// does not certify arbitrary terrain between reference samples or publish GPU
/// validity, nor supply a source-Key/epoch lifecycle by itself.
pub fn build_reference<E>(origin: Vec2, mut sample: impl FnMut(Vec2) -> Result<Option<[f32; 2]>, E>) -> Result<FarSupport, E> {
    assert!(origin.is_finite() && (origin / SNAP).fract() == Vec2::ZERO);
    let mut row = vec![Range::UNKNOWN; RAW];
    let mut ring = vec![Range::UNKNOWN; WIDTH * SIZE];
    let mut out = vec![[0.; 2]; SIZE * SIZE];
    let mut ledger = Ledger {
        reference_queries: 0,
        peak_payload_bytes: row.capacity() * std::mem::size_of::<Range>()
            + ring.capacity() * std::mem::size_of::<Range>()
            + out.capacity() * 8,
    };
    for y in 0..RAW {
        for (x, v) in row.iter_mut().enumerate() {
            let p = origin - Vec2::splat(HALO) + (Vec2::new(x as f32, y as f32) + Vec2::splat(0.5)) * 2.;
            *v = Range::sample(sample(p)?);
            ledger.reference_queries += 1;
        }
        for x in 0..SIZE {
            let mut v = Range::EMPTY;
            for b in &row[1 + x * 4..1 + x * 4 + WIDTH] {
                v.merge(*b);
            }
            ring[(y % WIDTH) * SIZE + x] = v;
        }
        // Output control y has center origin+4+8*y. Its contributors are
        // center±25m on the exact global2m lattice, no skipped cells.
        if y >= WIDTH && (y - WIDTH).is_multiple_of(4) {
            let oy = (y - WIDTH) / 4;
            if oy < SIZE {
                for x in 0..SIZE {
                    let mut v = Range::EMPTY;
                    for yy in y + 1 - WIDTH..=y {
                        v.merge(ring[(yy % WIDTH) * SIZE + x]);
                    }
                    out[oy * SIZE + x] = v.control();
                }
            }
        }
    }
    // Converting Vec to Arc may temporarily retain both payloads. Charge both.
    ledger.peak_payload_bytes += out.len() * 8;
    Ok(FarSupport {
        origin: origin.to_array(),
        controls: out.into(),
        ledger,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn water_ocean_far_streaming_deep_unknown_mixed_and_exact_ledger() {
        let origin = Vec2::splat(-768.);
        let field = build_reference(origin, |_| Ok::<_, ()>(Some([0., 20.]))).unwrap();
        assert!(field.controls.iter().all(|v| *v == [20., 1.]));
        assert_eq!(field.ledger.reference_queries, 792 * 792);
        assert_eq!(field.ledger.peak_payload_bytes, 792 * 16 + 26 * 192 * 16 + 2 * 192 * 192 * 8);
        for bad in [None, Some([20., 20.]), Some([0., 21.]), Some([f32::NAN, 20.])] {
            let p = origin + Vec2::splat(5.);
            let f = build_reference(origin, |q| Ok::<_, ()>(if q == p { bad } else { Some([0., 20.]) })).unwrap();
            // Exhaustive direct rectangle oracle for all output cells.
            for y in 0..SIZE {
                for x in 0..SIZE {
                    let c = origin + (Vec2::new(x as f32, y as f32) + Vec2::splat(0.5)) * CELL;
                    let affected = (p - c).abs().cmple(Vec2::splat(25.)).all();
                    assert_eq!(f.controls[y * SIZE + x][1], if affected { 0. } else { 1. });
                }
            }
        }
        for (depth, expected) in [(0., 0.), (6., 0.), (8., 0.5), (10., 1.), (100., 1.)] {
            let f = build_reference(origin, |_| Ok::<_, ()>(Some([20. - depth, 20.]))).unwrap();
            assert!(f.controls.iter().all(|v| *v == [20., expected]));
        }
        let mut calls = 0;
        assert!(
            build_reference(origin, |_| {
                calls += 1;
                if calls == 100 { Err(()) } else { Ok(Some([0., 20.])) }
            })
            .is_err()
        );
        assert_eq!(calls, 100);
    }
    #[test]
    fn water_ocean_far_reference_overlap_is_world_fixed() {
        let sample = |p: Vec2| Ok::<_, ()>(if p.x > 100. && p.y < -10. { None } else { Some([p.x.sin(), 20.]) });
        let a = build_reference(Vec2::splat(-768.), sample).unwrap();
        let b = build_reference(Vec2::new(-640., -768.), sample).unwrap();
        for y in 0..SIZE {
            for x in 16..SIZE {
                assert_eq!(a.controls[y * SIZE + x], b.controls[y * SIZE + x - 16]);
            }
        }
    }
}

#[cfg(test)]
mod clearance_tests {
    use super::*;
    const MAX_HORIZONTAL: f32 = 0.9 * 2. * 2. * 0.65;
    const MAX_VERTICAL: f32 = 0.9 * 2. * crate::ocean::BROAD_HEIGHT_GAIN;
    fn weights(t: f32) -> [f32; 4] {
        let u = 1. - t;
        [
            u * u * u / 6.,
            (3. * t * t * t - 6. * t * t + 4.) / 6.,
            (-3. * t * t * t + 3. * t * t + 3. * t + 1.) / 6.,
            t * t * t / 6.,
        ]
    }
    #[test]
    fn water_ocean_far_positive_controls_cover_moved_triangles_reference_corners() {
        // Two sufficient footprint bounds. The production outer planner also
        // proves each actual irregular triangle with its precise cubic phase;
        // arbitrary4m cut fans are still NOT covered by these sufficient bounds.
        for vertex in (-64..64).map(|i| i as f32 * 4.) {
            let pos = vertex / 8. - 0.5;
            for (j, w) in weights(pos.fract().rem_euclid(1.)).into_iter().enumerate() {
                if w == 0. {
                    continue;
                }
                let center = (pos.floor() + j as f32 - 1. + 0.5) * 8.;
                let bound = (center - vertex).abs() + 4. + MAX_HORIZONTAL + 2.;
                assert!(bound < HALO, "fixed4lattice bound={bound}");
            }
        }
        for i in -6400..6400 {
            let vertex = i as f32 / 37.;
            let pos = vertex / 8. - 0.5;
            for (j, w) in weights(pos - pos.floor()).into_iter().enumerate() {
                if w == 0. {
                    continue;
                }
                let center = (pos.floor() + j as f32 - 1. + 0.5) * 8.;
                let bound = (center - vertex).abs() + 2. + MAX_HORIZONTAL + 2.;
                assert!(bound < HALO, "irregular2m bound={bound}");
            }
        }
        // All-positive exact draw-plane controls certify depth>6 across the
        // complete local reference-bed contributor set. Any convex triangle
        // interpolation of bounded vertices stays below5.4m downward excursion.
        const {
            assert!(MAX_VERTICAL < 6.);
        }
        assert!((MAX_VERTICAL * MAX_VERTICAL + MAX_HORIZONTAL * MAX_HORIZONTAL).sqrt() < 6.2);
        // This counterexample is WHY the topology condition is explicit.
        const {
            assert!(16. + 4. + MAX_HORIZONTAL + 2. > HALO);
        }
    }
}

/// Offline diagnostic throttle: one record per stage per second at most, and
/// unchanged-state summaries every ten seconds. No formatting on suppression.
#[derive(Default)]
pub struct Diagnostic {
    last: Option<std::time::Instant>,
    state: Option<&'static str>,
    suppressed: u64,
}
impl Diagnostic {
    pub fn record(&mut self, enabled: bool, state: &'static str) -> Option<u64> {
        if !enabled {
            return None;
        }
        self.at(enabled, state, std::time::Instant::now())
    }
    fn at(&mut self, enabled: bool, state: &'static str, now: std::time::Instant) -> Option<u64> {
        if !enabled {
            return None;
        }
        let interval = if self.state == Some(state) { 10 } else { 1 };
        if self.last.is_some_and(|last| now.duration_since(last).as_secs() < interval) {
            self.suppressed = self.suppressed.saturating_add(1);
            return None;
        }
        self.last = Some(now);
        self.state = Some(state);
        Some(std::mem::take(&mut self.suppressed))
    }
}
/// Count only on changed publication, with at most eight exact plane groups.
pub fn diagnostic_controls(s: &FarSupport) -> (usize, Vec<(f32, usize)>, usize) {
    let mut total = 0;
    let mut groups: Vec<(f32, usize)> = Vec::new();
    let mut overflow = 0;
    for &[plane, gain] in s.controls.iter() {
        if plane.is_finite() && gain.is_finite() && gain > 0. {
            total += 1;
            if let Some(g) = groups.iter_mut().find(|g| g.0 == plane) {
                g.1 += 1;
            } else if groups.len() < 8 {
                groups.push((plane, 1));
            } else {
                overflow += 1;
            }
        }
    }
    (total, groups, overflow)
}
#[cfg(test)]
mod diagnostic_tests {
    use super::*;
    #[test]
    fn water_ocean_diagnostic_rate_and_baseline_bounds() {
        let mut d = Diagnostic::default();
        let now = std::time::Instant::now();
        assert_eq!(d.at(false, "baseline", now), None);
        assert_eq!(d.at(true, "pending", now), Some(0));
        for _ in 0..1000 {
            assert_eq!(d.at(true, "ready", now), None);
        }
        assert_eq!(d.at(true, "ready", now + std::time::Duration::from_secs(1)), Some(1000));
        assert_eq!(d.at(true, "ready", now + std::time::Duration::from_secs(10)), None);
        assert_eq!(d.at(true, "ready", now + std::time::Duration::from_secs(11)), Some(1));
    }
    #[test]
    fn water_ocean_diagnostic_plane_groups_are_bounded() {
        let s = FarSupport {
            origin: [0.; 2],
            controls: (0..20).map(|i| [i as f32, 1.]).collect::<Vec<_>>().into(),
            ledger: Default::default(),
        };
        let (positive, groups, overflow) = diagnostic_controls(&s);
        assert_eq!((positive, groups.len(), overflow), (20, 8, 12));
    }
}

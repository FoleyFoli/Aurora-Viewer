//! Piecewise-linear retiming of selected native EEP appearance channels. Both
//! EEP's numeric interpolation and each segment of the clock map are linear,
//! so the mapped authored keys plus the four clock anchors describe the
//! target curve exactly, even across midnight.
use super::{FitError, MAX_FRAMES, MINUTES, OVERLAP, Phase, SkyFrame, Timing, interval, loop_distance, measure};
use glam::Vec3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LightingChannels {
    pub lighting: bool,
    pub stars: bool,
    pub dawn: bool,
    pub dusk: bool,
}

impl Default for LightingChannels {
    fn default() -> Self {
        Self {
            lighting: false,
            stars: false,
            dawn: true,
            dusk: true,
        }
    }
}

const COMPONENTS: usize = 17;
type Values = [f32; COMPONENTS];

fn values(sky: &SkyFrame) -> Values {
    let [sr, sg, sb] = sky.sunlight.to_array();
    let [ar, ag, ab] = sky.ambient.to_array();
    let [hr, hg, hb] = sky.blue_horizon.to_array();
    let [dr, dg, db] = sky.blue_density.to_array();
    [
        sr,
        sg,
        sb,
        ar,
        ag,
        ab,
        hr,
        hg,
        hb,
        dr,
        dg,
        db,
        sky.haze_density,
        sky.haze_horizon,
        sky.density_multiplier,
        sky.distance_multiplier,
        sky.star_brightness,
    ]
}

fn interpolate(a: Values, b: Values, w: f32) -> Values {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * w)
}

fn sample(curve: &[(f32, Values)], t: f32) -> Values {
    let (a, b, w) = interval(curve, t).expect("a fitted lighting curve has authored values");
    if w == 0. {
        curve[a].1
    } else {
        interpolate(curve[a].1, curve[b].1, w)
    }
}

pub(super) fn events_for(frames: &[(f32, SkyFrame)]) -> Option<[f32; 4]> {
    // A segment resting at either threshold has no unique crossing time.
    for i in 0..frames.len() {
        let a = frames[i].1;
        let b = frames[(i + 1) % frames.len()].1;
        let z = [
            a.sun_direction().z,
            (a.sun_rotation.slerp(b.sun_rotation, 0.5) * Vec3::X).z,
            b.sun_direction().z,
        ];
        if [0., (-6f32).to_radians().sin()]
            .into_iter()
            .any(|limit| z.iter().all(|h| (h - limit).abs() < 1e-6))
        {
            return None;
        }
    }
    let (events, counts) = measure(frames);
    if counts != [1; 4] {
        return None;
    }
    let ordered = events.map(|v| v.expect("one crossing"));
    unwrap_events(ordered).map(|_| ordered)
}

// Increasing positions relative to dawn, including the next dawn. Cyclically
// unsorted, duplicate, or crossed handles would wrap more or less than once.
fn unwrap_events(events: [f32; 4]) -> Option<[f32; 5]> {
    if !events.iter().all(|t| t.is_finite() && (0.0..1.0).contains(t)) {
        return None;
    }
    let mut out = [0.; 5];
    out[0] = events[0];
    for i in 1..=4 {
        let width = (events[i % 4] - events[i - 1]).rem_euclid(1.);
        if width < 1e-6 {
            return None;
        }
        out[i] = out[i - 1] + width;
    }
    if (out[4] - out[0] - 1.).abs() > 1e-5 {
        return None;
    }
    out[4] = out[0] + 1.;
    Some(out)
}

fn remap(time: f32, from: &[f32; 5], to: &[f32; 5]) -> f32 {
    let t = from[0] + (time - from[0]).rem_euclid(1.);
    let i = from[1..4].partition_point(|p| *p <= t);
    let w = (t - from[i]) / (from[i + 1] - from[i]);
    (to[i] + (to[i + 1] - to[i]) * w).rem_euclid(1.)
}

pub(super) struct LightingCurve {
    channels: LightingChannels,
    points: Vec<(f32, Values)>,
    weights: Values,
    original_clock: [f32; 5],
    proposed_clock: [f32; 5],
}

impl LightingCurve {
    pub(super) fn new(
        frames: &[(f32, SkyFrame)],
        timing: Timing,
        channels: LightingChannels,
        manual: Option<[i32; 4]>,
    ) -> Result<Self, FitError> {
        let old = if let Some(minutes) = manual {
            if minutes.iter().any(|v| !(0..MINUTES).contains(v)) {
                return Err(FitError::LightingOverlap);
            }
            minutes.map(|v| v as f32 / MINUTES as f32)
        } else {
            events_for(frames).ok_or(FitError::AmbiguousLighting)?
        };
        let requested = timing.events();
        let new = std::array::from_fn(|i| {
            let active = if i < 2 { channels.dawn } else { channels.dusk };
            // A round-trip through native quaternions can move a crossing by a
            // fraction of a second. Keep an already aligned anchor exact on
            // repeated Apply at the one-minute authoring precision.
            if active && super::loop_distance(old[i], requested[i]) * MINUTES as f32 * 60. > 0.5 {
                requested[i]
            } else {
                old[i]
            }
        });
        let from = unwrap_events(old).ok_or(FitError::LightingOverlap)?;
        let to = unwrap_events(new).ok_or(FitError::LightingOverlap)?;

        let authored: Vec<_> = frames.iter().map(|(t, sky)| (*t, values(sky))).collect();
        let weights = std::array::from_fn(|i| {
            let enabled = if i == COMPONENTS - 1 { channels.stars } else { channels.lighting };
            if !enabled {
                return 0.;
            }
            let (lo, hi) = authored
                .iter()
                .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), (_, v)| (lo.min(v[i]), hi.max(v[i])));
            let span = hi - lo;
            if span > 1e-6 * hi.abs().max(lo.abs()).max(1e-4) {
                1. / span
            } else {
                0.
            }
        });
        // Keep original values at each mapped authored knot (no extra LLSD
        // parse). Insert the clock's slope breaks only for a nonidentity warp.
        let mut points = authored.clone();
        if old != new {
            for (t, _) in &mut points {
                *t = remap(*t, &from, &to);
            }
            for i in 0..4 {
                if !points.iter().any(|(t, _)| super::loop_distance(*t, new[i]) < 1e-7) {
                    points.push((new[i], sample(&authored, old[i])));
                }
            }
            points.sort_by(|a, b| a.0.total_cmp(&b.0));
        }
        Ok(Self {
            channels,
            points,
            weights,
            original_clock: from,
            proposed_clock: to,
        })
    }
    pub(super) fn original_time(&self, t: f32) -> f32 {
        if self.original_clock == self.proposed_clock {
            t
        } else {
            remap(t, &self.proposed_clock, &self.original_clock)
        }
    }
    pub(super) fn assign(&self, t: f32, sky: &mut SkyFrame) -> bool {
        let before = values(sky);
        let v = sample(&self.points, t);
        if self.channels.lighting {
            sky.sunlight = Vec3::from_slice(&v[0..3]);
            sky.ambient = Vec3::from_slice(&v[3..6]);
            sky.blue_horizon = Vec3::from_slice(&v[6..9]);
            sky.blue_density = Vec3::from_slice(&v[9..12]);
            sky.haze_density = v[12];
            sky.haze_horizon = v[13];
            sky.density_multiplier = v[14];
            sky.distance_multiplier = v[15];
        }
        if self.channels.stars {
            sky.star_brightness = v[16];
        }
        values(sky) != before
    }
    fn error(&self, a: Values, b: Values) -> f32 {
        a.iter()
            .zip(b)
            .zip(self.weights)
            .map(|((x, y), w)| (x - y).abs() * w)
            .fold(0., f32::max)
    }
    // Evaluate at every warped authoring knot, including those between legal
    // grid positions. Pure point sampling can miss a whole compressed night.
    fn segment_cost(&self, a: (f32, f64), b: (f32, f64), phase: &Phase) -> f32 {
        let span = (b.0 - a.0).rem_euclid(1.);
        let va = sample(&self.points, a.0);
        let vb = sample(&self.points, b.0);
        let mut cost = 0.;
        for (t, value) in &self.points {
            let dt = (*t - a.0).rem_euclid(1.);
            if dt > 0. && dt < span {
                cost += self.error(*value, interpolate(va, vb, dt / span)).powi(2);
            }
        }
        // Price an angular miss as well: moving a support a few minutes away
        // from the civil threshold is fine; collapsing an ordered arc isn't.
        let phase_span = b.1 - a.1 + if b.0 <= a.0 { 360. } else { 0. };
        let mut angular_error = 0f64;
        for i in 1..8 {
            let w = i as f64 / 8.;
            // Phase::at is periodic and unwrapped, so the midnight sample
            // can be queried on the following turn without a discontinuity.
            let expected = phase.at(a.0 + w as f32 * span);
            angular_error = angular_error.max((a.1 + w * phase_span - expected).abs());
        }
        cost + (angular_error as f32 / 38.).powi(2) + (((phase_span - 140.).max(0.) / 20.).powi(2) as f32)
    }
    /// Choose the support positions together. Adjusting one key at a time
    /// gets stuck when a compressed night packs neighbors at minimum spacing.
    /// Required anchors split the cyclic search into small independent arcs;
    /// the dynamic program shares the twenty-key budget across all of them.
    pub(super) fn refine(
        &self,
        times: &mut Vec<(f32, f64)>,
        authored: &[(f32, aurora_llsd::Llsd)],
        candidates: &[f32],
        phase: &Phase,
        events: [f32; 4],
    ) {
        if self.weights.iter().all(|w| *w == 0.) {
            return;
        }
        let required: Vec<_> = times
            .iter()
            .copied()
            .filter(|(t, _)| {
                authored.iter().any(|k| k.0 == *t) || [events[1], events[2]].iter().any(|e| loop_distance(*e, *t) < 12. / 1440.)
            })
            .collect();
        let mut nodes: Vec<_> = required.iter().map(|point| (*point, true)).collect();
        for &t in candidates {
            if required.iter().all(|k| loop_distance(t, k.0) + 1e-7 >= OVERLAP) {
                nodes.push(((t, phase.at(t)), false));
            }
        }
        let start = required[0];
        nodes.sort_by(|a, b| (a.0.0 - start.0).rem_euclid(1.).total_cmp(&(b.0.0 - start.0).rem_euclid(1.)));
        nodes.push((start, true));
        let mut path = vec![[(f32::INFINITY, 0usize); MAX_FRAMES + 1]; nodes.len()];
        path[0][0].0 = 0.;
        for end in 1..nodes.len() {
            for begin in (0..end).rev() {
                let (a, b) = (nodes[begin].0, nodes[end].0);
                if (b.0 - a.0).rem_euclid(1.) + 1e-7 >= OVERLAP || (nodes[begin].1 && nodes[end].1) {
                    // A conservative shortest arc margin guards crowded or
                    // very asymmetric schedules. Retain the original fit in
                    // cases where the candidate grid cannot furnish a path.
                    let delta = b.1 - a.1 + if b.0 <= a.0 { 360. } else { 0. };
                    if delta < 172. {
                        let cost = self.segment_cost(a, b, phase) + if nodes[end].1 { 0. } else { 0.001 };
                        for count in 1..=MAX_FRAMES {
                            let score = path[begin][count - 1].0 + cost;
                            if score < path[end][count].0 {
                                path[end][count] = (score, begin);
                            }
                        }
                    }
                }
                if nodes[begin].1 {
                    break;
                }
            }
        }
        let mut node = nodes.len() - 1;
        let (count, score) = path[node]
            .iter()
            .enumerate()
            .skip(3)
            .min_by(|a, b| a.1.0.total_cmp(&b.1.0))
            .unwrap();
        if !score.0.is_finite() {
            return;
        }
        let mut best = Vec::with_capacity(count);
        for k in (1..=count).rev() {
            node = path[node][k].1;
            best.push(nodes[node].0);
        }
        best.sort_by(|a, b| a.0.total_cmp(&b.0));
        // When appearance and rotation compete for the final key, the
        // four orbit crossings retain the original editor's five-minute
        // requirement. The subsequent native quaternion playback remains
        // authoritative. Keep the orbit-only support layout as fallback.
        if let Some(angles) = super::solve(&best, phase, events)
            && events.iter().all(|&e| {
                let desired = angles[0] + (phase.at(e) - angles[0]).rem_euclid(360.);
                let a = angles.partition_point(|x| *x <= desired).saturating_sub(1);
                let b = (a + 1) % best.len();
                let width = angles[b] - angles[a] + if b == 0 { 360. } else { 0. };
                let w = (desired - angles[a]) / width;
                let crossing = (best[a].0 + w as f32 * (best[b].0 - best[a].0).rem_euclid(1.)).rem_euclid(1.);
                loop_distance(crossing, e) * MINUTES as f32 <= 5.
            })
        {
            *times = best;
        }
    }
    pub(super) fn playback_error(&self, frames: &[(f32, SkyFrame)]) -> f32 {
        let baked: Vec<_> = frames.iter().map(|(t, s)| (*t, values(s))).collect();
        // The extrema of the difference of two piecewise-linear curves occur
        // at the union of their knots. This includes narrow one-minute looks.
        self.points
            .iter()
            .chain(&baked)
            .map(|(t, _)| self.error(sample(&self.points, *t), sample(&baked, *t)))
            .fold(0., f32::max)
    }
}

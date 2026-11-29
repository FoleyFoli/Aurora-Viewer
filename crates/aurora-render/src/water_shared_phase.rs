//! Integrate the recurring shared water track, independently of login time and frame cadence.
//! Server edits replace the schedule; the simulator does not publish a historical edit timeline.
use super::{DEFAULT_MACRO, DEFAULT_MICRO, Steering, WaveFamily, WaveFrame, WaveRuntime, amplitude, steering};
use glam::{DVec3, Vec2};

const SLICES: usize = 512;
const PERIOD: f32 = 4096.0;
// An arbitrary, common UTC origin. Nearby dates retain ample f64 precision.
const ORIGIN: f64 = 1_735_689_600.0;

#[derive(Clone, Debug)]
pub(super) struct Schedule {
    key: u64,
    length: f64,
    // Integral of (clock rate, normal-map X speed, normal-map Y speed) per family.
    points: Vec<f64>,
    retained_heading: Vec<[Vec2; 2]>,
    prefix: Vec<[DVec3; 2]>,
    slopes: Vec<[DVec3; 2]>,
}

fn live_steering(vector: Vec2, reference: Vec2) -> Steering {
    let mut s = Steering::from_eep(vector, reference, Vec2::X, true);
    let (_, speed) = steering(vector, reference, Vec2::X);
    // Zero authored speed freezes this family. Fade the FFT speed continuously into stillness.
    let moving = (speed / 0.08).min(1.0);
    s.rate *= moving;
    s.scroll_velocity *= moving;
    s
}

impl Schedule {
    fn new(key: u64, length: f64, sample: &impl Fn(f64) -> (Vec2, Vec2), key_times: Vec<f64>) -> Self {
        let mut points: Vec<_> = (0..=SLICES).map(|i| i as f64 * length / SLICES as f64).collect();
        // Include actual EEP keyframes, particularly the two ends of a still-water interval.
        points.extend(
            key_times
                .into_iter()
                .filter(|t| t.is_finite())
                .map(|t| (t - ORIGIN).rem_euclid(length)),
        );
        points.sort_by(f64::total_cmp);
        points.dedup();
        let nodes: Vec<_> = points
            .iter()
            .map(|t| {
                let (a, b) = sample(ORIGIN + t.rem_euclid(length));
                [live_steering(a, DEFAULT_MACRO), live_steering(b, DEFAULT_MICRO)]
            })
            .collect();
        let mut previous = std::array::from_fn(|j| nodes.iter().rev().find(|n| n[j].rate > 0.0).map_or(Vec2::X, |n| n[j].rotation));
        let retained_heading = nodes
            .iter()
            .map(|n| {
                for j in 0..2 {
                    if n[j].rate > 0.0 {
                        previous[j] = n[j].rotation;
                    }
                }
                previous
            })
            .collect();
        let slopes: Vec<_> = nodes
            .into_iter()
            .map(|n| n.map(|s| DVec3::new(s.rate, s.scroll_velocity.x, s.scroll_velocity.y)))
            .collect();
        let mut prefix = vec![[DVec3::ZERO; 2]; points.len()];
        for i in 0..points.len() - 1 {
            let width = points[i + 1] - points[i];
            prefix[i + 1] = std::array::from_fn(|j| prefix[i][j] + (slopes[i][j] + slopes[i + 1][j]) * (0.5 * width));
        }
        Self {
            key,
            length,
            points,
            retained_heading,
            prefix,
            slopes,
        }
    }
    fn value(&self, unix: f64) -> ([DVec3; 2], [Vec2; 2]) {
        let elapsed = unix - ORIGIN;
        let cycles = (elapsed / self.length).floor();
        let position = elapsed.rem_euclid(self.length);
        let last = self.points.len() - 1;
        let i = self.points.partition_point(|p| *p <= position).saturating_sub(1).min(last - 1);
        let width = self.points[i + 1] - self.points[i];
        let dt = position - self.points[i];
        let t = (dt / width).clamp(0.0, 1.0);
        let values = std::array::from_fn(|j| {
            let initial = self.slopes[i][j];
            cycles * self.prefix[last][j] + self.prefix[i][j] + dt * (initial + 0.5 * t * (self.slopes[i + 1][j] - initial))
        });
        (values, self.retained_heading[i])
    }
}

/// Nonnegative clocks belong to the original renderer and deterministic fixtures.
/// Shared clocks encode a bounded time; integer harmonics meet at either end.
pub(crate) fn angular_phase(omega: f32, clock: f32) -> f32 {
    if clock >= 0.0 {
        return omega * clock;
    }
    let t = -clock - 1.0;
    let centered = if t > PERIOD * 0.5 { t - PERIOD } else { t };
    let harmonic = (omega * (PERIOD / std::f32::consts::TAU) + 0.5).floor();
    ((centered / PERIOD) * harmonic).rem_euclid(1.0) * std::f32::consts::TAU
}

impl WaveRuntime {
    pub fn advance_shared(
        &mut self,
        unix: f64,
        schedule: (u64, f64),
        sample: impl Fn(f64) -> (Vec2, Vec2),
        key_times: impl FnOnce() -> Vec<f64>,
        strengths: [f32; 2],
    ) -> WaveFrame {
        let (key, length) = schedule;
        let length = if length.is_finite() && length >= 1.0 { length } else { 14_400.0 };
        if self.shared.as_ref().is_none_or(|s| s.key != key || s.length != length) {
            self.shared = Some(Schedule::new(key, length, &sample, key_times()));
        }
        let directions = sample(unix);
        let (values, paused_headings) = self.shared.as_ref().expect("shared schedule initialized above").value(unix);
        let families: [WaveFamily; 2] = std::array::from_fn(|i| {
            let (v, reference) = [(directions.0, DEFAULT_MACRO), (directions.1, DEFAULT_MICRO)][i];
            let s = live_steering(v, reference);
            let heading = if s.rate == 0.0 { paused_headings[i] } else { s.rotation };
            WaveFamily {
                rotations: [heading.x, heading.y, heading.x, heading.y],
                state: [
                    -(1.0 + values[i].x.rem_euclid(f64::from(PERIOD)) as f32),
                    amplitude(strengths[i] * s.gain),
                    0.0,
                    s.neutral as f32,
                ],
            }
        });
        self.shared_scroll = Some(values.map(|p| Vec2::new(p.y.rem_euclid(200.0) as f32, p.z.rem_euclid(200.0) as f32)));
        self.last = None;
        self.families = None;
        self.frame = WaveFrame {
            macro_wave: families[0],
            micro_wave: families[1],
        };
        self.frame
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_wave_login_pause_and_periodic_dispersion() {
        let t = ORIGIN + 73_165_474.25;
        let sample = |unix: f64| {
            let f = ((unix - ORIGIN).rem_euclid(14400.0) / 14400.0) as f32;
            (DEFAULT_MACRO * ((f - 0.5) * std::f32::consts::TAU).cos().max(0.0), DEFAULT_MICRO)
        };
        let mut a = WaveRuntime::default();
        a.advance_shared(t - 1500.0, (1, 14400.0), sample, Vec::new, [1.0; 2]);
        let frame = a.advance_shared(t, (1, 14400.0), sample, Vec::new, [1.0; 2]);
        let mut b = WaveRuntime::default();
        assert_eq!(frame, b.advance_shared(t, (91, 14400.0), sample, Vec::new, [1.0; 2]));
        assert_eq!(a.normal_scroll(), b.normal_scroll());
        let still = |_: f64| (Vec2::ZERO, Vec2::ZERO);
        let fixed = a.advance_shared(t, (2, 14400.0), still, Vec::new, [1.0; 2]);
        assert_eq!(a.advance_shared(t + 100.0, (2, 14400.0), still, Vec::new, [1.0; 2]), fixed);
        let probe = |clock| angular_phase(3.179, clock).sin();
        assert!((probe(-1.0005) - probe(-4096.9995)).abs() < 0.005);
        assert_eq!(angular_phase(3.179, 7.25), 3.179 * 7.25);
    }
    #[test]
    fn shared_wave_authored_zero_plateau_preserves_heading_and_phase() {
        let duration = 1000.0;
        let retained = Vec2::from_angle(1.7);
        let motion = |t: f64| {
            let phase = (t - ORIGIN).rem_euclid(duration);
            let speed = if phase < 75.3 {
                ((75.3 - phase) / 40.0).min(1.0)
            } else if phase < 91.3 {
                0.0
            } else {
                ((phase - 91.3) / 20.0).min(1.0)
            };
            (retained.rotate(DEFAULT_MACRO) * speed as f32, DEFAULT_MICRO)
        };
        let mut r = WaveRuntime::default();
        let mut at = |t: f64| {
            r.advance_shared(ORIGIN + t, (1, duration), motion, || vec![ORIGIN + 75.3, ORIGIN + 91.3], [1.0; 2])
                .macro_wave
        };
        let initial = at(75.301);
        assert_eq!(initial, at(84.0));
        assert_eq!(initial, at(91.299));
        assert!((initial.rotations[0] - retained.x).abs() < 1e-5 && (initial.rotations[1] - retained.y).abs() < 1e-5);
    }
}

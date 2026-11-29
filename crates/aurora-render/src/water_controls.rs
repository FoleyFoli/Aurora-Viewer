//! Environment wave vectors control the heading and relative speed of the local model.
//! In FFT mode their magnitude also weights travelling headings and bounded sea strength.
//! The viewer advances one runtime and passes its immutable snapshot to every
//! CPU/GPU consumer. The simulator's water plane is not changed.
#[path = "water_shared_phase.rs"]
mod shared;
pub(crate) use shared::angular_phase;

use bytemuck::{Pod, Zeroable};
use glam::{DVec2, Vec2};

pub const DEFAULT_MACRO: Vec2 = Vec2::new(1.05, -0.42);
pub const DEFAULT_MICRO: Vec2 = Vec2::new(1.11, -1.16);
const TRANSITION: f64 = 0.35;
const STRENGTH_TIME: f64 = 0.15;
// Ignore sub-degree drift until it accumulates, rather than restarting a blend
// for each tiny day-cycle interpolation step.
const DIRECTION_DISTANCE: f32 = 0.01;

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct WaveFamily {
    /// Old and new (cos,sin) rotations, relative to the standard EEP vector.
    pub rotations: [f32; 4],
    /// Integrated clock, amplitude, rotation blend, fraction of directionally spread FFT modes.
    pub state: [f32; 4],
}
impl WaveFamily {
    pub fn at(time: f32) -> Self {
        Self {
            rotations: [1.0, 0.0, 1.0, 0.0],
            state: [finite_time(time), 1.0, 0.0, 0.0],
        }
    }
}
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct WaveFrame {
    pub macro_wave: WaveFamily,
    pub micro_wave: WaveFamily,
}
impl WaveFrame {
    pub fn at(time: f32) -> Self {
        Self {
            macro_wave: WaveFamily::at(time),
            micro_wave: WaveFamily::at(time),
        }
    }
    pub fn with_amplitudes(mut self, macro_amplitude: f32, micro_amplitude: f32) -> Self {
        self.macro_wave.state[1] = amplitude(macro_amplitude);
        self.micro_wave.state[1] = amplitude(micro_amplitude);
        self
    }
}
impl Default for WaveFrame {
    fn default() -> Self {
        Self::at(0.0)
    }
}
pub fn amplitude(value: f32) -> f32 {
    if value.is_finite() { value.clamp(0.0, 2.0) } else { 1.0 }
}
fn finite_time(time: f32) -> f32 {
    if time.is_finite() { time.max(0.0) } else { 0.0 }
}
fn steering(vector: Vec2, reference: Vec2, retained: Vec2) -> (Vec2, f64) {
    if !vector.is_finite() {
        return (retained, 0.0);
    }
    let vector = vector.clamp(Vec2::splat(-20.0), Vec2::splat(20.0));
    if vector == reference {
        return (Vec2::X, 1.0);
    }
    let length = vector.length();
    if length <= 1e-6 {
        return (retained, 0.0);
    }
    let unit = vector / length;
    let base = reference.normalize();
    (
        Vec2::new(base.dot(unit), base.perp_dot(unit)).normalize_or(Vec2::X),
        f64::from(length / reference.length()),
    )
}
#[derive(Clone, Copy)]
struct Steering {
    rotation: Vec2,
    rate: f64,
    neutral: f64,
    gain: f32,
    scroll_velocity: DVec2,
}

impl Steering {
    fn from_eep(vector: Vec2, reference: Vec2, retained: Vec2, fft: bool) -> Self {
        let (rotation, magnitude) = steering(vector, reference, retained);
        let influence = magnitude / (1.0 + magnitude);
        let (rate, neutral) = if fft {
            (0.75 + 0.5 * influence, 1.0 - influence)
        } else {
            (magnitude, 0.0)
        };
        let unit = rotation.rotate(reference.normalize()).as_dvec2();
        let scroll_velocity = unit * f64::from(reference.length()) * (2.0 * influence).min(1.0) * rate * 0.5;
        Self {
            rotation,
            rate,
            neutral,
            gain: if fft { 0.85 + 0.30 * influence as f32 } else { 1.0 },
            scroll_velocity,
        }
    }
}

#[derive(Debug, Clone)]
struct FamilyRuntime {
    old: Vec2,
    new: Vec2,
    pending: Vec2,
    elapsed: f64,
    clock: f64,
    speed: f64,
    strength: f64,
    neutral: f64,
    scroll: DVec2,
    scroll_velocity: DVec2,
}
impl FamilyRuntime {
    fn new(time: f32, steering: Steering, strength: f32) -> Self {
        Self {
            old: steering.rotation,
            new: steering.rotation,
            pending: steering.rotation,
            elapsed: TRANSITION,
            clock: f64::from(time) * steering.rate,
            speed: steering.rate,
            strength: f64::from(amplitude(strength * steering.gain)),
            neutral: steering.neutral,
            scroll: (steering.scroll_velocity * f64::from(time)).rem_euclid(DVec2::splat(200.0)),
            scroll_velocity: steering.scroll_velocity,
        }
    }
    fn advance(&mut self, dt: f64, steering: Steering, strength: f32) -> WaveFamily {
        self.clock += dt * self.speed;
        self.speed = steering.rate;
        // 200 is a common texture period for scroll scales 0.055, 0.13 and 0.10.
        self.scroll = (self.scroll + self.scroll_velocity * dt).rem_euclid(DVec2::splat(200.0));
        self.scroll_velocity = steering.scroll_velocity;
        self.neutral += (steering.neutral - self.neutral) * (-(-dt / 0.35).exp_m1());
        if (steering.neutral - self.neutral).abs() < 1e-6 {
            self.neutral = steering.neutral;
        }
        let target = steering.rotation;
        self.pending = target;
        self.elapsed = (self.elapsed + dt).min(TRANSITION);
        if self.elapsed >= TRANSITION {
            self.old = self.new;
            if self.pending.distance(self.new) > DIRECTION_DISTANCE {
                self.new = self.pending;
                self.elapsed = 0.0;
            }
        }
        let wanted = f64::from(amplitude(strength * steering.gain));
        self.strength += (wanted - self.strength) * (-(-dt / STRENGTH_TIME).exp_m1());
        // Exact zero after a bounded tail avoids permanently paying for an
        // effectively disabled layer. This is far below a visible height.
        if (wanted - self.strength).abs() < 1e-7 {
            self.strength = wanted;
        }
        self.frame()
    }
    fn frame(&self) -> WaveFamily {
        let t = (self.elapsed / TRANSITION) as f32;
        let blend = if self.old == self.new { 0.0 } else { t * t * (3.0 - 2.0 * t) };
        WaveFamily {
            rotations: [self.old.x, self.old.y, self.new.x, self.new.y],
            state: [
                self.clock.min(f64::from(f32::MAX)) as f32,
                self.strength as f32,
                blend,
                self.neutral as f32,
            ],
        }
    }
}
/// Constant-memory, two-endpoint transitions. Rapid edits only replace the
/// pending target; a live blended field is never mistaken for one spectrum.
/// A pending direction is reached within two 350 ms transitions after edits
/// settle. Strength smoothing and speed integration are independent of them.
#[derive(Debug, Clone, Default)]
pub struct WaveRuntime {
    shared: Option<shared::Schedule>,
    shared_scroll: Option<[Vec2; 2]>,
    last: Option<f32>,
    families: Option<[FamilyRuntime; 2]>,
    frame: WaveFrame,
}
impl WaveRuntime {
    pub fn advance(&mut self, time: f32, macro_vector: Vec2, micro_vector: Vec2, macro_amplitude: f32, micro_amplitude: f32) -> WaveFrame {
        self.advance_model(time, macro_vector, micro_vector, macro_amplitude, micro_amplitude, false)
    }
    /// Only FFT water reinterprets the environment's vectors as bounded local sea states.
    pub fn advance_model(
        &mut self,
        time: f32,
        macro_vector: Vec2,
        micro_vector: Vec2,
        macro_amplitude: f32,
        micro_amplitude: f32,
        fft: bool,
    ) -> WaveFrame {
        self.shared = None;
        self.shared_scroll = None;
        let time = if time.is_finite() {
            time.max(0.0)
        } else {
            self.last.unwrap_or(0.0)
        };
        let dt = self.last.map_or(0.0, |last| (f64::from(time) - f64::from(last)).max(0.0));
        self.last = Some(time);
        let vectors = [macro_vector, micro_vector];
        let amplitudes = [macro_amplitude, micro_amplitude];
        let references = [DEFAULT_MACRO, DEFAULT_MICRO];
        let targets: [Steering; 2] = std::array::from_fn(|i| {
            let retained = self.families.as_ref().map_or(Vec2::X, |families| families[i].pending);
            Steering::from_eep(vectors[i], references[i], retained, fft)
        });
        let families = self
            .families
            .get_or_insert_with(|| std::array::from_fn(|i| FamilyRuntime::new(time, targets[i], amplitudes[i])));
        self.frame = WaveFrame {
            macro_wave: families[0].advance(dt, targets[0], amplitudes[0]),
            micro_wave: families[1].advance(dt, targets[1], amplitudes[1]),
        };
        self.frame
    }
    pub fn normal_scroll(&self) -> Option<[Vec2; 2]> {
        self.shared_scroll.or_else(|| {
            self.families
                .as_ref()
                .map(|families| [families[0].scroll.as_vec2(), families[1].scroll.as_vec2()])
        })
    }
    pub fn frame(&self) -> WaveFrame {
        self.frame
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn step(runtime: &mut WaveRuntime, t: f32, large: Vec2, small: Vec2) -> WaveFrame {
        runtime.advance(t, large, small, 1.0, 1.0)
    }
    #[test]
    fn water_controls_default_clock_matches_absolute_time() {
        let mut runtime = WaveRuntime::default();
        for t in [17.25, 17.26, 200.0, 3600.0, 86400.0] {
            assert_eq!(step(&mut runtime, t, DEFAULT_MACRO, DEFAULT_MICRO), WaveFrame::at(t));
        }
        assert_eq!(std::mem::size_of::<WaveFrame>(), 64);
    }
    #[test]
    fn water_controls_speed_is_not_strength_and_edit_does_not_rephase() {
        let mut runtime = WaveRuntime::default();
        let a = step(&mut runtime, 1000.0, DEFAULT_MACRO, DEFAULT_MICRO);
        let b = step(&mut runtime, 1000.0, DEFAULT_MACRO * 2.0, DEFAULT_MICRO);
        assert_eq!(a, b);
        let c = step(&mut runtime, 1000.5, DEFAULT_MACRO * 2.0, DEFAULT_MICRO);
        assert_eq!(c.macro_wave.state[0], 1001.0);
        assert_eq!(c.micro_wave.state[0], 1000.5);
        assert_eq!(c.macro_wave.state[1], 1.0);
    }
    #[test]
    fn water_controls_zero_stops_all_family_phases_and_restart_is_continuous() {
        let mut runtime = WaveRuntime::default();
        let before = step(&mut runtime, 7.0, -DEFAULT_MACRO, DEFAULT_MICRO);
        let stop = step(&mut runtime, 7.0, Vec2::ZERO, DEFAULT_MICRO);
        assert_eq!(before.macro_wave, stop.macro_wave);
        let frozen = step(&mut runtime, 10.0, Vec2::ZERO, DEFAULT_MICRO);
        assert_eq!(frozen.macro_wave, stop.macro_wave);
        let resume = step(&mut runtime, 10.0, -DEFAULT_MACRO, DEFAULT_MICRO);
        assert_eq!(resume.macro_wave, frozen.macro_wave);
        assert_eq!(step(&mut runtime, 11.0, -DEFAULT_MACRO, DEFAULT_MICRO).macro_wave.state[0], 8.0);
    }
    #[test]
    fn water_controls_rapid_edits_do_not_restart_active_endpoints() {
        let mut runtime = WaveRuntime::default();
        step(&mut runtime, 0.0, DEFAULT_MACRO, DEFAULT_MICRO);
        let initial = step(&mut runtime, 0.01, -DEFAULT_MACRO, DEFAULT_MICRO);
        let other = Vec2::new(-DEFAULT_MACRO.y, DEFAULT_MACRO.x);
        let changed = step(&mut runtime, 0.1, other, DEFAULT_MICRO);
        assert_eq!(initial.macro_wave.rotations, changed.macro_wave.rotations);
        assert!(changed.macro_wave.state[2] > initial.macro_wave.state[2]);
        let next = step(&mut runtime, 0.4, other, DEFAULT_MICRO);
        assert_eq!(&next.macro_wave.rotations[..2], &initial.macro_wave.rotations[2..]);
        assert_eq!(next.macro_wave.state[2], 0.0);
        let settled = step(&mut runtime, 0.8, other, DEFAULT_MICRO);
        assert_eq!(&settled.macro_wave.rotations[..2], &settled.macro_wave.rotations[2..]);
    }
    #[test]
    fn water_controls_day_cycle_drift_keeps_bounded_transitions() {
        let mut runtime = WaveRuntime::default();
        let mut previous = step(&mut runtime, 0.0, DEFAULT_MACRO, DEFAULT_MICRO);
        let mut endpoints = 0;
        for i in 1..=600 {
            let angle = i as f32 * 0.0001;
            let rotated = Vec2::from_angle(angle).rotate(DEFAULT_MACRO);
            let frame = step(&mut runtime, i as f32 / 60.0, rotated, DEFAULT_MICRO);
            if frame.macro_wave.rotations != previous.macro_wave.rotations {
                endpoints += 1;
            }
            previous = frame;
        }
        assert!(endpoints < 20, "tiny edits must not restart every frame: {endpoints}");
    }
    fn displayed_height(frame: WaveFrame, point: Vec2) -> f32 {
        crate::water_effects::surface_level(
            point,
            0.0,
            crate::WaterEffects {
                wave_frame: Some(frame),
                quality: 3,
                ..Default::default()
            },
            20.0,
            0.0,
        )
    }
    #[test]
    fn water_controls_direction_endpoints_are_continuous_in_world_space() {
        let mut runtime = WaveRuntime::default();
        let before = step(&mut runtime, 9.0, DEFAULT_MACRO, DEFAULT_MICRO);
        let start = step(&mut runtime, 9.0, -DEFAULT_MACRO, DEFAULT_MICRO);
        for point in [Vec2::ZERO, Vec2::new(100.0, -73.0), Vec2::new(-2000.0, 1100.0)] {
            assert_eq!(displayed_height(before, point), displayed_height(start, point));
        }
        // A completed old/new blend and its collapsed single endpoint are
        // the same surface, including inverse-height queries.
        let mut end = start;
        end.macro_wave.state[2] = 1.0;
        let mut collapsed = end;
        collapsed.macro_wave.rotations[0] = end.macro_wave.rotations[2];
        collapsed.macro_wave.rotations[1] = end.macro_wave.rotations[3];
        collapsed.macro_wave.state[2] = 0.0;
        for point in [Vec2::ZERO, Vec2::new(100.0, -73.0), Vec2::new(-2000.0, 1100.0)] {
            assert!((displayed_height(end, point) - displayed_height(collapsed, point)).abs() < 1e-5);
        }
    }
    #[test]
    fn water_controls_strength_smoothing_is_cadence_independent() {
        let run = |hz: u32| {
            let mut runtime = WaveRuntime::default();
            runtime.advance(0.0, DEFAULT_MACRO, DEFAULT_MICRO, 1.0, 1.0);
            for i in 1..=hz {
                runtime.advance(i as f32 / hz as f32, DEFAULT_MACRO, DEFAULT_MICRO, 2.0, 0.0);
            }
            runtime.frame()
        };
        let a = run(30);
        for hz in [60, 144] {
            let b = run(hz);
            assert!((a.macro_wave.state[1] - b.macro_wave.state[1]).abs() < 1e-6);
            assert!((a.micro_wave.state[1] - b.micro_wave.state[1]).abs() < 1e-6);
            assert_eq!(a.macro_wave.state[0], b.macro_wave.state[0]);
        }
    }
    #[test]
    fn water_controls_zero_crossing_preserves_phase_and_negative_direction() {
        let mut runtime = WaveRuntime::default();
        step(&mut runtime, 0.0, DEFAULT_MACRO, DEFAULT_MICRO);
        let a = step(&mut runtime, 1.0, DEFAULT_MACRO * 0.01, DEFAULT_MICRO);
        let b = step(&mut runtime, 1.0, Vec2::ZERO, DEFAULT_MICRO);
        let c = step(&mut runtime, 1.0, -DEFAULT_MACRO, DEFAULT_MICRO);
        assert_eq!(a.macro_wave.state[0], b.macro_wave.state[0]);
        assert_eq!(b.macro_wave.state[0], c.macro_wave.state[0]);
        assert!(c.macro_wave.rotations[2] < -0.999);
        assert_eq!(c.macro_wave.state[2], 0.0);
        assert_eq!(a.micro_wave, c.micro_wave);
    }
    #[test]
    fn water_controls_finite_strengths_and_bad_clock_are_bounded() {
        let mut runtime = WaveRuntime::default();
        let a = runtime.advance(2.0, DEFAULT_MACRO, DEFAULT_MICRO, -1.0, 9.0);
        assert_eq!(a.macro_wave.state[1], 0.0);
        assert_eq!(a.micro_wave.state[1], 2.0);
        let b = runtime.advance(f32::NAN, Vec2::splat(f32::NAN), DEFAULT_MICRO, f32::NAN, f32::INFINITY);
        for x in bytemuck::cast_slice::<WaveFrame, f32>(&[b]) {
            assert!(x.is_finite());
        }
        assert_eq!(a.macro_wave.state[0], b.macro_wave.state[0]);
        assert_eq!(amplitude(f32::NAN), 1.0);
        assert_eq!(amplitude(f32::INFINITY), 1.0);
    }
}

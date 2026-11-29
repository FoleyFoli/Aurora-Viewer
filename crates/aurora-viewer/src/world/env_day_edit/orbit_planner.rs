//! Bake an ordered solar orbit into native EEP rotations. Nothing in the planner's
//! timing model is serialized. Every fit is measured using the saved keys' SLERP.
mod lighting;
use super::{DayDoc, INCREMENT, MAX_FRAMES, OVERLAP, TRACK_GROUND, TRACKS, loop_distance, sky_tools::interval};
use crate::world::{
    eep::SkyFrame,
    env_edit::{Rights, SettingsDoc},
};
use aurora_llsd::Llsd;
use glam::{Quat, Vec3};
pub use lighting::LightingChannels;
use lighting::{LightingCurve, events_for};

pub const MINUTES: i32 = 1440;
const PEAK: f64 = 48.0;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoonOrbit {
    #[default]
    Opposite,
    Evening,
    Keep,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timing {
    pub sunrise: i32,
    pub daylight: i32,
    pub dawn: i32,
    pub dusk: i32,
    pub moon: MoonOrbit,
}

impl Default for Timing {
    fn default() -> Self {
        Self::preset(75, MoonOrbit::Opposite)
    }
}

impl Timing {
    pub fn preset(percent: i32, moon: MoonOrbit) -> Self {
        let daylight = MINUTES * percent / 100;
        Self {
            sunrise: (MINUTES - daylight) / 2,
            daylight,
            dawn: 60,
            dusk: 60,
            moon,
        }
    }
    pub fn events(self) -> [f32; 4] {
        let sunset = self.sunrise + self.daylight;
        [self.sunrise - self.dawn, self.sunrise, sunset, sunset + self.dusk].map(|m| m.rem_euclid(MINUTES) as f32 / MINUTES as f32)
    }
    pub fn daylight_limit(self) -> i32 {
        MINUTES - self.dawn - self.dusk - 1
    }
    /// A pointer moves continuously through midnight and stops at adjacent
    /// events. Clock entry below can explicitly select either side of midnight.
    pub fn drag_handle(&mut self, index: usize, minute: i32) {
        let sunset = (self.sunrise + self.daylight).rem_euclid(MINUTES);
        let current = match index {
            0 => self.sunrise - self.dawn,
            1 => self.sunrise,
            2 => sunset,
            3 => sunset + self.dusk,
            _ => return,
        };
        let delta = (minute - current + MINUTES / 2).rem_euclid(MINUTES) - MINUTES / 2;
        match index {
            0 => self.dawn = (self.dawn - delta).clamp(1, MINUTES - self.daylight - self.dusk - 1),
            1 => {
                self.daylight = (self.daylight - delta).clamp(1, self.daylight_limit());
                self.sunrise = (sunset - self.daylight).rem_euclid(MINUTES);
            }
            2 => self.daylight = (self.daylight + delta).clamp(1, self.daylight_limit()),
            _ => self.dusk = (self.dusk + delta).clamp(1, MINUTES - self.daylight - self.dawn - 1),
        }
    }
    pub fn set_handle(&mut self, index: usize, minute: i32) {
        let sunset = (self.sunrise + self.daylight).rem_euclid(MINUTES);
        let time = minute.rem_euclid(MINUTES);
        match index {
            0 => {
                self.dawn = (self.sunrise - time)
                    .rem_euclid(MINUTES)
                    .clamp(1, MINUTES - self.daylight - self.dusk - 1)
            }
            1 => {
                self.daylight = (sunset - time).rem_euclid(MINUTES).clamp(1, self.daylight_limit());
                self.sunrise = (sunset - self.daylight).rem_euclid(MINUTES);
            }
            2 => self.daylight = (time - self.sunrise).rem_euclid(MINUTES).clamp(1, self.daylight_limit()),
            3 => {
                self.dusk = (time - sunset)
                    .rem_euclid(MINUTES)
                    .clamp(1, MINUTES - self.daylight - self.dawn - 1)
            }
            _ => {}
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FitError {
    Empty,
    KeyLimit,
    Midnight,
    Restricted,
    Crowded,
    Timing,
    AmbiguousLighting,
    LightingOverlap,
}

struct Phase {
    origin: f64,
    times: [f64; 7],
    degrees: [f64; 7],
    slopes: [f64; 6],
}

impl Phase {
    fn new(t: Timing) -> Self {
        let daylight = t.daylight as f64;
        let dusk = daylight + t.dusk as f64;
        let dawn = 1440.0 - t.dawn as f64;
        let times = [0., daylight / 2., daylight, dusk, (dusk + dawn) / 2., dawn, 1440.];
        let civil = (6f64.to_radians().sin() / PEAK.to_radians().sin()).asin().to_degrees();
        let degrees = [0., 90., 180., 180. + civil, 270., 360. - civil, 360.];
        let widths: [f64; 6] = std::array::from_fn(|i| times[i + 1] - times[i]);
        let secants: [f64; 6] = std::array::from_fn(|i| (degrees[i + 1] - degrees[i]) / widths[i]);
        // Periodic monotone cubic Hermite slopes in angular phase. The actual
        // EEP interpolation after sampling is piecewise SLERP.
        let slopes = std::array::from_fn(|i| {
            let j = (i + 5) % 6;
            let (a, b) = (2. * widths[i] + widths[j], widths[i] + 2. * widths[j]);
            (a + b) / (a / secants[j] + b / secants[i])
        });
        Self {
            origin: t.sunrise as f64,
            times,
            degrees,
            slopes,
        }
    }
    fn at(&self, time: f32) -> f64 {
        let dt = time as f64 * 1440. - self.origin;
        let minute = dt.rem_euclid(1440.);
        let i = self.times[1..].partition_point(|x| *x <= minute).min(5);
        let h = self.times[i + 1] - self.times[i];
        let u = (minute - self.times[i]) / h;
        let u2 = u * u;
        let u3 = u * u2;
        360. * (dt / 1440.).floor()
            + (2. * u3 - 3. * u2 + 1.) * self.degrees[i]
            + (u3 - 2. * u2 + u) * h * self.slopes[i]
            + (-2. * u3 + 3. * u2) * self.degrees[i + 1]
            + (u3 - u2) * h * self.slopes[(i + 1) % 6]
    }
}

fn attitude(degrees: f64) -> Quat {
    let tilt = (90. - PEAK).to_radians() as f32;
    Quat::from_axis_angle(Vec3::new(0., tilt.cos(), tilt.sin()), -(degrees.to_radians() as f32))
}

// Historical WindLight skies translate sunlight into LLColor4. The fourth
// real follows native LLSD array interpolation even though Aurora renders RGB.
fn sunlight_alpha(color: &Llsd) -> Option<f64> {
    match color.as_array() {
        [r, g, b, Llsd::Real(alpha)]
            if (*alpha as f32).is_finite()
                && [r, g, b]
                    .into_iter()
                    .all(|v| matches!(v, Llsd::Integer(_)) || matches!(v, Llsd::Real(x) if (*x as f32).is_finite())) =>
        {
            Some(*alpha)
        }
        _ => None,
    }
}

// A support key may subdivide continuously interpolated fields. A texture,
// unhandled setting, or a vector's non-edited tail changing here could shift
// a handoff on another viewer. Keep those intervals intact.
fn held(map: &Llsd) -> Llsd {
    fn strip(fields: &mut aurora_llsd::Map, nested: bool) {
        fields.retain(|k, v| match k.as_str() {
            "legacy_haze" if !nested => {
                if let Llsd::Map(h) = v {
                    strip(h, true);
                    !h.is_empty()
                } else {
                    true
                }
            }
            "sunlight_color" if !nested && sunlight_alpha(v).is_some() => {
                // Keep an explicit marker so a missing alpha, malformed value
                // or nonstandard array length still protects the interval.
                *v = Llsd::new_array();
                true
            }
            "ambient" | "blue_horizon" | "blue_density" | "glow" | "sunlight_color" | "cloud_color" | "cloud_pos_density1"
            | "cloud_pos_density2" | "cloud_scroll_rate" => {
                let n = if k == "cloud_scroll_rate" { 2 } else { 3 };
                if let Llsd::Array(values) = v {
                    if values.len() > n {
                        *values = values.split_off(n);
                        true
                    } else {
                        false
                    }
                } else {
                    true
                }
            }
            "sun_rotation"
            | "moon_rotation"
            | "haze_density"
            | "haze_horizon"
            | "density_multiplier"
            | "distance_multiplier"
            | "max_y"
            | "gamma"
            | "star_brightness"
            | "cloud_scale"
            | "cloud_shadow"
            | "cloud_variance"
            | "sun_scale"
            | "moon_scale"
            | "moon_brightness"
            | "moisture_level"
            | "droplet_radius"
            | "ice_level"
            | "name" => false,
            "reflection_probe_ambiance" => {
                *v = Llsd::Undef;
                true
            }
            _ => true,
        });
    }
    let mut held = map.clone();
    if let Llsd::Map(m) = &mut held {
        strip(m, false)
    }
    held
}

pub struct OrbitFit {
    pub keys: Vec<(f32, Llsd)>,
    pub added: Vec<f32>,
    frames: Vec<(f32, SkyFrame)>,
    /// Maximum selected-channel error as a fraction of its authored range.
    pub lighting_error: Option<f32>,
    pub measured: [Option<f32>; 4],
    pub valid: bool,
}
impl OrbitFit {
    pub fn sky_keys(&self) -> &[(f32, SkyFrame)] {
        &self.frames
    }
    pub fn sky_at(&self, t: f32) -> SkyFrame {
        let (a, b, w) = interval(&self.frames, t).expect("a fitted orbit has keys");
        self.frames[a].1.lerp(&self.frames[b].1, w)
    }
    pub fn rotations(&self, t: f32) -> [Quat; 2] {
        let (a, b, w) = interval(&self.frames, t).expect("a fitted orbit has keys");
        let (a, b) = (&self.frames[a].1, &self.frames[b].1);
        [a.sun_rotation.slerp(b.sun_rotation, w), a.moon_rotation.slerp(b.moon_rotation, w)]
    }
    pub fn directions(&self, t: f32) -> [Vec3; 2] {
        self.rotations(t).map(|q| (q * Vec3::X).normalize_or(Vec3::Z))
    }
}

fn support_times(
    source: &[(f32, Llsd)],
    blocked: &[bool],
    phase: &Phase,
    events: [f32; 4],
    lighting: Option<&LightingCurve>,
) -> Vec<(f32, f64)> {
    let mut times: Vec<_> = source.iter().map(|(t, _)| (*t, phase.at(*t))).collect();
    let candidates: Vec<_> = (0..200)
        .map(|i| i as f32 * INCREMENT)
        .filter(|t| {
            let (prev, _, _) = interval(source, *t).unwrap();
            !blocked[prev]
        })
        .collect();
    let free = |t: f32, keys: &[(f32, f64)]| keys.iter().all(|(a, _)| loop_distance(*a, t) + 1e-7 >= OVERLAP);
    let insert = |t: f32, keys: &mut Vec<(f32, f64)>| {
        let i = keys.partition_point(|k| k.0 < t);
        keys.insert(i, (t, phase.at(t)))
    };
    for event in [events[1], events[2], events[0], events[3]] {
        if times.len() >= MAX_FRAMES || times.iter().any(|(t, _)| loop_distance(*t, event) < 12. / 1440.) {
            continue;
        }
        let closest = candidates
            .iter()
            .copied()
            .filter(|t| free(*t, &times) && loop_distance(*t, event) < OVERLAP)
            .min_by(|a, b| loop_distance(*a, event).total_cmp(&loop_distance(*b, event)));
        if let Some(t) = closest {
            insert(t, &mut times)
        }
    }
    while times.len() < MAX_FRAMES {
        let mut best = None;
        let mut weight = 1.5;
        for &t in &candidates {
            if !free(t, &times) {
                continue;
            }
            let (a, b, w) = interval(&times, t).unwrap();
            let last = times[b].1 + if b <= a { 360. } else { 0. };
            let first = times[a].1;
            let span = last - first;
            let desired = phase.at(t) + if t < times[a].0 { 360. } else { 0. };
            let w = w as f64;
            let error = (first + w * span - desired).abs() + (span - 100.).max(0.) * 2. * w.min(1. - w);
            let near = events.iter().map(|e| loop_distance(*e, t) * 1440.).fold(f32::INFINITY, f32::min) as f64;
            let score = error * (1. + 0.7 * (-(near / 55.).powi(2)).exp());
            if score > weight {
                weight = score;
                best = Some(t)
            }
        }
        let Some(t) = best else { break };
        insert(t, &mut times);
    }
    if let Some(curve) = lighting {
        curve.refine(&mut times, source, &candidates, phase, events);
    }
    times
}

// Fit both civil (-6°) crossings and both center-on-horizon crossings to
// linear orbital phase playback, constraining each native shortest arc.
fn solve(times: &[(f32, f64)], phase: &Phase, events: [f32; 4]) -> Option<Vec<f64>> {
    let n = times.len();
    if n < 3 {
        return None;
    }
    let base = times.iter().map(|k| k.1).collect::<Vec<_>>();
    let mut angles = base.clone();
    let equations = events.map(|t| {
        let (a, b, w) = interval(times, t).unwrap();
        let w = w as f64;
        let aim = phase.at(t) + if t < times[a].0 { 360. } else { 0. } - if b <= a { w * 360. } else { 0. };
        (a, b, 1. - w, w, aim)
    });
    for _ in 0..700 {
        let mut error = 0f64;
        for &(a, b, p, q, aim) in &equations {
            let residual = aim - (p * angles[a] + q * angles[b]);
            let step = residual / (p * p + q * q);
            angles[a] += p * step;
            angles[b] += q * step;
            error = error.max(residual.abs());
        }
        for i in 0..n {
            let j = (i + 1) % n;
            let span = angles[j] - angles[i] + if j == 0 { 360. } else { 0. };
            let adjust = span.clamp(0.05, 172.) - span;
            angles[i] -= adjust / 2.;
            angles[j] += adjust / 2.;
            error = error.max(adjust.abs());
        }
        if error < 1e-7 {
            break;
        }
    }
    let forward = |v: &Vec<f64>| {
        (0..n).all(|i| {
            let j = (i + 1) % n;
            let span = v[j] - v[i] + if j == 0 { 360. } else { 0. };
            (0.0001..179.9).contains(&span)
        })
    };
    if forward(&angles) {
        Some(angles)
    } else if forward(&base) {
        Some(base)
    } else {
        None
    }
}

impl DayDoc {
    pub fn lighting_events(&self, track: usize) -> Option<[f32; 4]> {
        if !(TRACK_GROUND..TRACKS).contains(&track) {
            return None;
        }
        let source = &self.tracks[track];
        if source.is_empty() || (source.first()?.0 == 0. && source.last()?.0 == 1.) {
            return None;
        }
        let frames: Vec<_> = source
            .iter()
            .map(|(t, k)| Some((*t, SettingsDoc::from_llsd(k.clone())?.sky())))
            .collect::<Option<_>>()?;
        events_for(&frames)
    }
    pub fn plan_orbit(&self, track: usize, t: Timing, allow_copy: bool) -> Result<OrbitFit, FitError> {
        self.plan_aligned_orbit(track, t, allow_copy, LightingChannels::default(), None)
    }

    pub fn plan_aligned_orbit(
        &self,
        track: usize,
        t: Timing,
        allow_copy: bool,
        channels: LightingChannels,
        source_events: Option<[i32; 4]>,
    ) -> Result<OrbitFit, FitError> {
        if !(TRACK_GROUND..TRACKS).contains(&track) || self.tracks[track].is_empty() {
            return Err(FitError::Empty);
        }
        let source = &self.tracks[track];
        if source.len() > MAX_FRAMES {
            return Err(FitError::KeyLimit);
        }
        if source.first().unwrap().0 == 0. && source.last().unwrap().0 == 1. {
            return Err(FitError::Midnight);
        }
        if !(0..MINUTES).contains(&t.sunrise) || t.dawn <= 0 || t.dusk <= 0 || t.daylight <= 0 || t.daylight + t.dawn + t.dusk >= MINUTES {
            return Err(FitError::Timing);
        }
        if !Rights::from_flags(self.flags()).modify || source.iter().any(|k| !Rights::from_flags(k.1["flags"].as_u32()).modify) {
            return Err(FitError::Restricted);
        }
        let frames: Vec<SkyFrame> = source
            .iter()
            .map(|k| SettingsDoc::from_llsd(k.1.clone()).map(|d| d.sky()).ok_or(FitError::Empty))
            .collect::<Result<_, _>>()?;
        let lighting = if (channels.lighting || channels.stars) && (channels.dawn || channels.dusk) {
            // Retiming copies the existing authored values into other keys.
            if !allow_copy
                || !Rights::from_flags(self.flags()).copy
                || source.iter().any(|(_, k)| !Rights::from_flags(k["flags"].as_u32()).copy)
            {
                return Err(FitError::Restricted);
            }
            let timed: Vec<_> = source.iter().zip(&frames).map(|((t, _), sky)| (*t, *sky)).collect();
            Some(LightingCurve::new(&timed, t, channels, source_events)?)
        } else {
            None
        };
        let signature: Vec<_> = source.iter().map(|k| held(&k.1)).collect();
        let blocked: Vec<_> = (0..source.len())
            .map(|i| {
                let j = (i + 1) % source.len();
                !allow_copy
                    || !Rights::from_flags(self.flags() | source[i].1["flags"].as_u32() | source[j].1["flags"].as_u32()).copy
                    || signature[i] != signature[j]
            })
            .collect();
        let phase = Phase::new(t);
        let events = t.events();
        let times = support_times(source, &blocked, &phase, events, lighting.as_ref());
        let angles = solve(&times, &phase, events).ok_or(FitError::Crowded)?;
        let mut fit = OrbitFit {
            keys: vec![],
            added: vec![],
            frames: vec![],
            lighting_error: None,
            measured: [None; 4],
            valid: false,
        };
        for (&(time, _), angle) in times.iter().zip(angles) {
            let (a, b, w) = interval(source, time).unwrap();
            let original = source[a].0 == time;
            let mut frame = SettingsDoc::from_llsd(source[a].1.clone()).ok_or(FitError::Empty)?;
            let before = frames[a];
            let mut after = if original { before } else { before.lerp(&frames[b], w) };
            if let Some(curve) = &lighting
                && curve.assign(time, &mut after)
                && Rights::from_flags(self.flags() | frame.flags()).transfer
            {
                // A key can later be saved as a standalone sky. Preserve its
                // own transfer rights without importing no-transfer source
                // values into a key with looser rights.
                let (left, right, mix) = interval(source, curve.original_time(time)).unwrap();
                let blocked = |i: usize| !Rights::from_flags(source[i].1["flags"].as_u32()).transfer;
                if (mix < 1. && blocked(left)) || (mix > 0. && blocked(right)) {
                    return Err(FitError::Restricted);
                }
            }
            after.sun_rotation = attitude(angle);
            after.moon_rotation = match t.moon {
                MoonOrbit::Keep => after.moon_rotation,
                MoonOrbit::Opposite => attitude(angle + 180.),
                MoonOrbit::Evening => attitude(angle + 210.),
            };
            frame.edit_sky(&before, &after);
            if !original {
                fit.added.push(time)
            }
            let mut map = frame.into_llsd();
            if !original && let Llsd::Map(m) = &mut map {
                m.remove("name");
                if let (Some(left), Some(right)) = (
                    sunlight_alpha(&source[a].1["sunlight_color"]),
                    sunlight_alpha(&source[b].1["sunlight_color"]),
                ) && left != right
                    && let Some(Llsd::Array(color)) = m.get_mut("sunlight_color")
                {
                    let w = f64::from(w);
                    color[3] = Llsd::Real(left * (1. - w) + right * w);
                }
            }
            // Decode the serialized data used by other EEP viewers for the
            // validation and the preview, including native quaternion defaults.
            let saved = SettingsDoc::from_llsd(map.clone()).ok_or(FitError::Empty)?.sky();
            fit.frames.push((time, saved));
            fit.keys.push((time, map));
        }
        fit.lighting_error = lighting.map(|curve| curve.playback_error(&fit.frames));
        let (crossings, count) = measure(&fit.frames);
        fit.measured = crossings;
        fit.valid = count == [1; 4]
            && crossings
                .iter()
                .zip(events)
                .all(|(a, b)| a.is_some_and(|v| loop_distance(v, b) * 1440. <= 5.));
        Ok(fit)
    }
}

// Include all native keys and extrema. A short span between two existing keys
// can cross a threshold twice even when its two endpoints are on the same side.
fn measure(keys: &[(f32, SkyFrame)]) -> ([Option<f32>; 4], [usize; 4]) {
    let altitude_z = |p: f32| {
        let (a, b, w) = interval(keys, p).expect("sky track contains keys");
        (keys[a].1.sun_rotation.slerp(keys[b].1.sun_rotation, w) * Vec3::X)
            .normalize_or(Vec3::Z)
            .z
    };
    let mut samples = (0..=720).map(|i| i as f32 / 720.).collect::<Vec<_>>();
    for i in 0..keys.len() {
        let (t0, s0) = keys[i];
        let (mut t1, s1) = keys[(i + 1) % keys.len()];
        if t1 <= t0 {
            t1 += 1.;
        }
        samples.push(t0);
        let mut delta = (s1.sun_rotation * s0.sun_rotation.conjugate()).normalize();
        if delta.w < 0. {
            delta = -delta;
        }
        let (axis, angle) = delta.to_axis_angle();
        if angle < 1e-6 {
            continue;
        }
        // Rotate the authored ray about the native shortest-arc axis. Its
        // vertical component is C + A*cos(theta) + B*sin(theta); include all
        // extrema so close crossings in an arbitrary imported orbit survive.
        let ray = s0.sun_direction();
        let a = ray.z - axis.z * axis.dot(ray);
        let b = axis.cross(ray).z;
        let extremum = b.atan2(a).rem_euclid(std::f32::consts::PI);
        if extremum > 0. && extremum < angle {
            let fraction = extremum / angle;
            samples.push((t0 + fraction * (t1 - t0)).rem_euclid(1.));
        }
    }
    samples.sort_unstable_by(f32::total_cmp);
    samples.dedup();

    let mut events = [None; 4];
    let mut count = [0; 4];
    let mut before = altitude_z(0.);
    for pair in samples.windows(2) {
        let (begin, end) = (pair[0], pair[1]);
        let after = altitude_z(end);
        for (threshold, up, down) in [((-6f32).to_radians().sin(), 0, 3), (0., 1, 2)] {
            let rising = before < threshold && after >= threshold;
            if !rising && !(before >= threshold && after < threshold) {
                continue;
            }
            let index = if rising { up } else { down };
            let (mut a, mut b) = (begin, end);
            for _ in 0..17 {
                let mid = (a + b) * 0.5;
                if (altitude_z(mid) >= threshold) == rising {
                    b = mid
                } else {
                    a = mid
                }
            }
            count[index] += 1;
            events[index] = Some(((a + b) * 0.5).rem_euclid(1.));
        }
        before = after;
    }
    (events, count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::env_day_edit::TRACK_WATER;
    use crate::world::env_edit::FLAG_NOMOD;

    fn settings_only(mut sky: Llsd) -> Llsd {
        if let Llsd::Map(m) = &mut sky {
            m.remove("sun_rotation");
            m.remove("moon_rotation");
        }
        sky
    }

    #[test]
    fn presets_and_midnight_crossings_survive_native_playback() {
        let root = DayDoc::temperate_equinox();
        for percent in [50, 75, 80] {
            for moon in [MoonOrbit::Opposite, MoonOrbit::Evening, MoonOrbit::Keep] {
                for adjust in [false, true] {
                    let mut timing = Timing::preset(percent, moon);
                    if adjust {
                        timing.sunrise = 1350;
                        timing.dawn = 38;
                        timing.dusk = 72;
                    }
                    let fit = root.plan_orbit(TRACK_GROUND, timing, true).expect("an editable ground sky");
                    assert!(fit.valid, "{timing:?} measured {:?}", fit.measured);
                    assert!(fit.keys.len() <= MAX_FRAMES);
                    for &time in &fit.added {
                        assert!((time / INCREMENT - (time / INCREMENT).round()).abs() < 1e-4);
                        assert!(
                            fit.keys
                                .iter()
                                .all(|(k, _)| *k == time || loop_distance(*k, time) >= OVERLAP - 1e-6)
                        );
                    }
                    for (time, key) in &root.tracks[TRACK_GROUND] {
                        let new = &fit.keys.iter().find(|k| k.0 == *time).expect("keep every authored key").1;
                        assert_eq!(settings_only(new.clone()), settings_only(key.clone()));
                        if moon == MoonOrbit::Keep {
                            assert_eq!(new["moon_rotation"], key["moon_rotation"]);
                        }
                    }
                    let mut applied = root.clone();
                    applied.tracks[TRACK_GROUND] = fit.keys.clone();
                    let serialized = applied.to_asset();
                    let reloaded = DayDoc::from_asset(&serialized).unwrap();
                    assert_eq!(root.tracks[TRACK_WATER], reloaded.tracks[TRACK_WATER]);
                    let original = root.day();
                    let day = reloaded.day();
                    let mut daylight = 0;
                    for minute in 0..1440 {
                        let t = minute as f32 / 1440.;
                        let actual = day.sky_at(t, 0);
                        let [sun, moon_dir] = fit.directions(t);
                        assert!(sun.distance(actual.sun_direction()) < 1e-5, "native Sun at {minute}");
                        assert!(moon_dir.distance(actual.moon_direction()) < 1e-5, "native Moon at {minute}");
                        if moon == MoonOrbit::Keep {
                            assert!(moon_dir.distance(original.sky_at(t, 0).moon_direction()) < 1e-5);
                        }
                        if moon == MoonOrbit::Opposite {
                            assert!(moon_dir.distance(-sun) < 1e-5);
                        }
                        if moon == MoonOrbit::Evening {
                            assert!((moon_dir.dot(sun) - 210_f32.to_radians().cos()).abs() < 1e-5);
                        }
                        daylight += i32::from(sun.z > 0.);
                    }
                    assert!((daylight - timing.daylight).abs() <= 2, "{timing:?}, {daylight}");
                }
            }
        }
    }

    #[test]
    fn supports_keep_opaque_settings_and_texture_handoffs_in_place() {
        let mut doc = DayDoc::temperate_equinox();
        let frames = &mut doc.tracks[TRACK_GROUND];
        for (_, key) in frames.iter_mut() {
            key.insert("extension", 17);
        }
        frames[0].1.insert("cloud_id", uuid::Uuid::new_v4());
        frames[2].1.insert("extension", 18);
        let original = doc.clone();
        let fit = doc.plan_orbit(TRACK_GROUND, Timing::default(), true).unwrap();
        assert_eq!(doc, original);
        for i in 0..original.tracks[TRACK_GROUND].len() {
            let track = &original.tracks[TRACK_GROUND];
            let same = held(&track[i].1) == held(&track[(i + 1) % track.len()].1);
            for &t in &fit.added {
                let (a, _, _) = interval(track, t).unwrap();
                if a == i {
                    assert!(same);
                    assert_eq!(fit.keys.iter().find(|k| k.0 == t).unwrap().1["extension"], track[i].1["extension"]);
                }
            }
        }
    }

    #[test]
    fn restricted_full_and_ambiguous_tracks_do_not_gain_keys() {
        let mut doc = DayDoc::temperate_equinox();
        let timing = Timing::default();
        let nocopy = doc.plan_orbit(TRACK_GROUND, timing, false).unwrap();
        assert!(nocopy.added.is_empty());
        let key = doc.tracks[TRACK_GROUND][0].1.clone();
        doc.tracks[TRACK_GROUND] = (0..MAX_FRAMES).map(|i| (i as f32 / MAX_FRAMES as f32, key.clone())).collect();
        let full = doc.plan_orbit(TRACK_GROUND, timing, true).unwrap();
        assert!(full.added.is_empty());
        assert!(full.valid);
        doc.tracks[TRACK_GROUND][0].1.insert("flags", FLAG_NOMOD);
        assert!(matches!(doc.plan_orbit(TRACK_GROUND, timing, true), Err(FitError::Restricted)));
        doc.tracks[TRACK_GROUND] = vec![(0., key.clone()), (1., key)];
        assert!(matches!(doc.plan_orbit(TRACK_GROUND, timing, true), Err(FitError::Midnight)));
        assert!(matches!(doc.plan_orbit(TRACK_WATER, timing, true), Err(FitError::Empty)));
    }
    #[test]
    fn crossed_pointer_handles_stop_at_their_neighbor() {
        let mut t = Timing {
            sunrise: 5,
            daylight: 30,
            dawn: 15,
            dusk: 15,
            moon: MoonOrbit::Keep,
        };
        t.drag_handle(0, 6);
        assert_eq!(t.dawn, 1);
        t.drag_handle(3, 34);
        assert_eq!(t.dusk, 1);
        t.drag_handle(1, 36);
        assert_eq!((t.sunrise, t.daylight), (34, 1));
        t.drag_handle(2, 33);
        assert_eq!(t.daylight, 1);
        t.drag_handle(1, 1439);
        assert_eq!((t.sunrise, t.daylight), (1439, 36));
    }
    #[test]
    fn handles_cross_midnight_and_keep_room_for_twilight() {
        let mut timing = Timing {
            sunrise: 1390,
            daylight: 600,
            dawn: 30,
            dusk: 45,
            moon: MoonOrbit::Keep,
        };
        timing.set_handle(1, 10);
        assert_eq!((timing.sunrise, timing.daylight), (10, 540));
        timing.set_handle(0, 1435);
        assert_eq!(timing.dawn, 15);
        timing.set_handle(3, 640);
        assert_eq!(timing.dusk, 90);
        timing.set_handle(2, 5);
        assert_eq!(timing.daylight, timing.daylight_limit());
        for h in 0..4 {
            for t in [0, 1, 1439, 1440] {
                timing.set_handle(h, t);
                assert!(timing.dawn + timing.daylight + timing.dusk < MINUTES);
            }
        }
    }
}

#[cfg(test)]
mod lighting_tests;

//! A representative solar day in a local east/north/up frame. The Moon has
//! its own transit and declination. The resulting asset repeats every EEP day.
#[cfg(test)]
use super::{MAX_FRAMES, OVERLAP, loop_distance, snap};
use glam::{Quat, Vec3};
use std::f32::consts::TAU;

#[derive(Clone, Copy, Debug)]
pub struct Orbits {
    pub latitude: f32,
    pub sun_declination: f32,
    pub moon_declination: f32,
    pub noon: f32,
    pub moon_lag: f32,
}

impl Default for Orbits {
    fn default() -> Self {
        Self {
            latitude: 42.0,
            sun_declination: 0.0,
            moon_declination: 0.0,
            noon: 12.0,
            moon_lag: 12.0,
        }
    }
}

impl Orbits {
    fn body(self, moon: bool) -> (f32, f32) {
        if moon {
            ((self.noon + self.moon_lag) / 24.0, self.moon_declination.to_radians())
        } else {
            (self.noon / 24.0, self.sun_declination.to_radians())
        }
    }

    /// Rotate the entire frame around the celestial pole. With adjacent
    /// keys less than half a day apart, stock quaternion slerp reproduces
    /// this arc exactly, including a small circle at nonzero declination.
    pub fn attitude(self, pos: f32, moon: bool) -> Quat {
        let (transit, declination) = self.body(moon);
        let (sl, cl) = self.latitude.to_radians().sin_cos();
        let pole = Vec3::new(0.0, cl, sl);
        Quat::from_axis_angle(pole, TAU * (transit - 0.25 - pos)) * Quat::from_axis_angle(Vec3::new(0.0, -sl, cl), declination)
    }

    /// Geometric centre crossings, in fractions of the day. At a grazing
    /// transit the body touches this elevation without crossing it.
    #[cfg(test)]
    pub fn crossings(self, elevation: f32, moon: bool) -> Option<[f32; 2]> {
        let (transit, dec) = self.body(moon);
        let (sl, cl) = self.latitude.to_radians().sin_cos();
        let amplitude = cl * dec.cos();
        if amplitude <= 1e-6 {
            return None;
        }
        let cosine = (elevation.to_radians().sin() - sl * dec.sin()) / amplitude;
        if cosine.abs() >= 1.0 {
            return None;
        }
        let dt = cosine.acos() / TAU;
        Some([(transit - dt).rem_euclid(1.0), (transit + dt).rem_euclid(1.0)])
    }

    #[cfg(test)]
    pub fn key_times(self) -> Vec<f32> {
        let mut keys = Vec::with_capacity(MAX_FRAMES);
        let mut add = |t: f32| {
            let t = snap(t.rem_euclid(1.0)).rem_euclid(1.0);
            if keys.len() < MAX_FRAMES && keys.iter().all(|&p| loop_distance(p, t) >= OVERLAP) {
                keys.push(t);
            }
        };
        for moon in [false, true] {
            if let Some([rise, set]) = self.crossings(0.0, moon) {
                add(rise);
                add(set);
            }
        }
        // Keep the full arc unambiguous, including in a polar day or night.
        let noon = self.noon / 24.0;
        for i in 0..4 {
            add(noon + i as f32 / 4.0);
        }
        for (elevation, moon) in [(-12., false), (12., false), (6., true), (-6., true), (-6., false), (6., false)] {
            if let Some([rise, set]) = self.crossings(elevation, moon) {
                add(rise);
                add(set);
            }
        }
        for i in 0..4 {
            add(noon + (i as f32 + 0.5) / 4.0);
        }
        keys.sort_by(f32::total_cmp);
        keys
    }
}

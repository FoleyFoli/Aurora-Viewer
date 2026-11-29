//! Short wavelets scattered by compact, stationary, opaque supports.
//! A rising crossing is observed on the shared visual water surface. Four short
//! rays at that waterline measure the two flanks before an event may be born.
use super::{SectionHit, WaterEvent};
use glam::{Quat, Vec2, Vec3};
use std::collections::HashMap;
use uuid::Uuid;

pub(super) const KIND: f32 = 12.0;
const SAMPLE: f32 = 1.0 / 12.0;
pub(super) const LIFETIME: f32 = 2.0;
pub(super) const MAX_SUPPORTS: usize = 12;

#[derive(Clone, Copy)]
pub(super) struct Support {
    pub position: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
    pub level: f32,
    pub reach: f32,
}

#[derive(Default)]
pub(super) struct Pilings {
    tracked: HashMap<Uuid, Track>,
}

struct Track {
    support: Support,
    seen: f32,
    sampled: f32,
    head: f32,
    armed: bool,
    birth: f32,
}

impl Pilings {
    pub(super) fn finish(&mut self, time: f32) {
        self.tracked.retain(|_, track| track.seen == time);
    }

    pub(super) fn sample(
        &mut self,
        id: Uuid,
        time: f32,
        support: Support,
        height: impl Fn(Vec2) -> f32,
        section: impl Fn(Vec2) -> Option<SectionHit>,
    ) -> Option<WaterEvent> {
        let center = support.position.truncate();
        let track = self.tracked.entry(id).or_insert(Track {
            support,
            seen: time,
            sampled: f32::NEG_INFINITY,
            head: 0.0,
            armed: false,
            birth: f32::NEG_INFINITY,
        });
        let previous = track.support;
        let moved = previous.position.distance_squared(support.position) > 0.002_f32.powi(2)
            || previous.rotation.dot(support.rotation).abs() < 0.99999
            || previous.scale != support.scale
            || previous.level != support.level;
        if moved {
            // Remember the last *resting* transform so slow scripted movement
            // cannot be hidden by differences between consecutive draw frames.
            track.support = support;
            track.sampled = f32::NEG_INFINITY;
            track.armed = false;
        }
        track.seen = time;
        let dt = time - track.sampled;
        if (0.0..SAMPLE).contains(&dt) {
            return None;
        }
        let h = height(center) - support.level;
        let old = track.head;
        track.head = h;
        track.sampled = time;
        if !h.is_finite() || !(SAMPLE..=0.30).contains(&dt) {
            track.armed = h < -0.003;
            return None;
        }
        if h < -0.003 {
            track.armed = true;
        }
        if !track.armed || h < 0.0 || old >= 0.0 {
            return None;
        }
        track.armed = false;
        let rise = (h - old) / dt;
        if rise < 0.012 || time - track.birth < 0.38 {
            return None;
        }

        // At a rising zero crossing, propagation of a travelling crest is in
        // the direction of decreasing height. Use the local nearshore field:
        // the EEP direction can point away from land on the opposing bank.
        let step = (support.reach * 0.25).clamp(0.12, 0.35);
        let x = Vec2::X * step;
        let y = Vec2::Y * step;
        let slope = Vec2::new(height(center + x) - height(center - x), height(center + y) - height(center - y)) / (2.0 * step);
        if !slope.is_finite() || slope.length_squared() < 0.002_f32.powi(2) {
            return None;
        }
        let dir = -slope.normalize();
        let side = dir.perp();
        let mut distances = [0.0; 4];
        for (width, axis) in distances.iter_mut().zip([dir, -dir, side, -side]) {
            let SectionHit::Width(hit) = section(axis)? else { return None };
            if !hit.is_finite() || !(0.025..=1.5).contains(&hit) {
                return None;
            }
            *width = hit;
        }
        let [fore, aft, left, right] = distances;
        let a = 0.5 * (fore + aft);
        let b = 0.5 * (left + right);
        let center = center + dir * (0.5 * (fore - aft)) + side * (0.5 * (left - right));
        let size = (a * b).sqrt();
        let birth = time - dt * (h / (h - old)).clamp(0.0, 1.0);
        track.birth = birth;
        let speed = (0.45 + 0.48 * (9.81 * size).sqrt()).clamp(0.50, 1.7);
        let amplitude = (rise * (0.052 + 0.042 * size.sqrt())).min(0.045).min(size * 0.17);
        Some(WaterEvent {
            position: center.extend(support.level).extend(birth).to_array(),
            motion: [dir.x, dir.y, speed, amplitude],
            params: [a, KIND, support.level, b],
        })
    }
}

pub(super) fn extent(half: Vec3, rotation: Quat, delta: Vec2) -> Option<f32> {
    if !delta.is_finite() || delta.abs().max_element() > 17.5 || !half.is_finite() || !rotation.is_finite() {
        return None;
    }
    let xy = (rotation * Vec3::X).truncate().abs() * half.x
        + (rotation * Vec3::Y).truncate().abs() * half.y
        + (rotation * Vec3::Z).truncate().abs() * half.z;
    let reach = xy.length();
    (xy.min_element() >= 0.025 && xy.max_element() <= 1.5 && half.min_element() > 0.0).then_some(reach)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aurora_render::{WaterEffects, WaterGround};
    use std::f32::consts::TAU;

    fn support() -> Support {
        Support {
            position: Vec3::new(13., 9., 20.),
            rotation: Quat::IDENTITY,
            scale: Vec3::new(0.3, 0.4, 3.),
            level: 20.0,
            reach: 0.26,
        }
    }

    fn course(fps: usize, dry: bool, frozen: bool) -> Vec<WaterEvent> {
        let mut p = Pilings::default();
        let s = support();
        let mut result = Vec::new();
        for i in 0..=fps * 8 {
            let t = i as f32 / fps as f32;
            let local = if frozen { 0.7 } else { t };
            // Direction set by an oblique swell at the support, independent of camera.
            let h = |xy: Vec2| 20.0 + 0.085 * (TAU * local / 2.37 - (xy - s.position.truncate()).dot(Vec2::new(0.7, 0.3)) - 0.75).sin();
            if let Some(e) = p.sample(Uuid::nil(), t, s, h, |dir| {
                if dry {
                    Some(SectionHit::Dry)
                } else {
                    Some(SectionHit::Width(if dir.x > 0.0 { 0.13 } else { 0.18 }))
                }
            }) {
                result.push(e);
            }
            p.finish(t);
        }
        result
    }

    #[test]
    fn piling_arrivals_follow_the_incident_surface_and_preserve_silent_controls() {
        let low = course(30, false, false);
        let high = course(144, false, false);
        assert_eq!(low.len(), 4);
        assert_eq!(high.len(), low.len());
        for (a, b) in low.iter().zip(high.iter()) {
            assert!((a.position[3] - b.position[3]).abs() < 0.003);
            assert!(Vec2::from_array([a.motion[0], a.motion[1]]).dot(Vec2::new(0.7, 0.3).normalize()) > 0.999);
            assert!(a.motion[3] > 0.005 && a.motion[3] < 0.04);
            assert_eq!(a.params[1], KIND);
        }
        assert!(course(60, true, false).is_empty());
        assert!(course(60, false, true).is_empty());
        assert!(extent(Vec3::splat(8.), Quat::IDENTITY, Vec2::ZERO).is_none());
        assert!(extent(Vec3::new(0.1, 0.1, 3.), Quat::IDENTITY, Vec2::ZERO).is_some());
    }

    #[test]
    fn live_fft_height_launches_post_contacts_and_fixed_phase_stays_silent() {
        let mut p = Pilings::default();
        let mut fixed = Pilings::default();
        let ground = WaterGround::default();
        let mut hits = 0;
        let s = support();
        let settings = WaterEffects {
            experimental_ocean: true,
            shoreward_waves: true,
            macro_amplitude: 2.0,
            contact_foam: false,
            ..Default::default()
        };
        for i in 0..=300 {
            let t = i as f32 / 15.;
            let h = |xy| ground.visual_surface_level(xy, t, settings, s.level, 7.);
            let at_rest = |xy| ground.visual_surface_level(xy, 1.3, settings, s.level, 7.);
            let shape = |_: Vec2| Some(SectionHit::Width(0.15));
            hits += usize::from(p.sample(Uuid::nil(), t, s, h, shape).is_some());
            assert!(fixed.sample(Uuid::nil(), t, s, at_rest, shape).is_none());
        }
        assert!(hits >= 2);
    }
}

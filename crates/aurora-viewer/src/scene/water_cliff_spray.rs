//! Sparse contact spray from already qualified, steep, opaque waterline cuts.
use aurora_render::{WaterEffects, WaterEvent, shoreward::Crossing};
use glam::Vec2;
use std::collections::{BTreeMap, HashMap};

type Key = (i32, i32, u32);
#[derive(Clone, Copy)]
pub(super) struct Site {
    key: Key,
    pub(super) point: Vec2,
    pub(super) outward: Vec2,
    pub(super) level: f32,
    pub(super) source: u8,
}
#[derive(Default)]
pub(super) struct Sites(BTreeMap<Key, Site>);

impl Sites {
    pub(super) fn segment(&mut self, edge: Crossing, normal_z: f32, origin: Vec2) {
        // A bluff's sloped front already has swash. Only steep walls can throw
        // this secondary fan. Positions lie exactly on certified triangle cuts.
        if normal_z.abs() > 0.44 {
            return;
        }
        let direction = edge.b - edge.a;
        let Some(tangent) = direction.try_normalize() else { return };
        let outward = tangent.perp();
        let axis = usize::from(direction.y.abs() > direction.x.abs());
        let start = edge.a[axis].min(edge.b[axis]).max(origin[axis]);
        let end = edge.a[axis].max(edge.b[axis]).min(origin[axis] + aurora_render::shoreward::EXTENT);
        // Each four-metre interval has a repeatable offset. Subdivision does
        // not change its anchors and sequential sites avoid ruler-straight spacing.
        let first = (start / 4.).floor() as i32;
        let last = (end / 4.).floor() as i32;
        for i in first..=last {
            let mut seed = ((i as u32) & 63).wrapping_add(389 * axis as u32 + 11).wrapping_mul(0x9e3779b9);
            seed = (seed ^ (seed >> 16)).wrapping_mul(0x85ebca6b);
            let offset = 0.7 + 2.6 * ((seed >> 16) as f32 / 65535.);
            let t = (i as f32 * 4. + offset - edge.a[axis]) / direction[axis];
            if !(0.0..=1.0).contains(&t) {
                continue;
            }
            let point = edge.a + t * direction;
            if (point - origin).min_element() < 0. || (point - origin).max_element() > aurora_render::shoreward::EXTENT {
                continue;
            }
            let q = (point * 64.).round().as_ivec2();
            let key = (q.x, q.y, edge.level.to_bits());
            let site = Site {
                key,
                point,
                outward,
                level: edge.level,
                source: edge.source,
            };
            self.0
                .entry(key)
                .and_modify(|old| {
                    if (site.source, site.outward.x.to_bits(), site.outward.y.to_bits())
                        < (old.source, old.outward.x.to_bits(), old.outward.y.to_bits())
                    {
                        *old = site
                    }
                })
                .or_insert(site);
            if self.0.len() > 2048 {
                self.0.pop_last();
            }
        }
    }
    pub(super) fn retain_surveyed(&mut self, chart: &aurora_render::shoreward::Chart) {
        use aurora_render::shoreward::{CELL, SIDE};
        let headers = chart.corner.atlas_rows();
        self.0.retain(|_, site| {
            let cell = ((site.point - chart.origin) / CELL).floor();
            if !cell.is_finite() || cell.min_element() < 0.0 || cell.max_element() >= SIDE as f32 {
                return false;
            }
            let i = cell.as_uvec2();
            headers
                .get(i.y as usize * SIDE + i.x as usize)
                .is_some_and(|h| h[0] >= 1.0 && h[1] == site.level)
                && chart.receiver_bank_bed(site.point, site.level, 8.0).is_some()
        });
    }
    pub(super) fn nearest(&self, eye: Vec2) -> Vec<Site> {
        let mut list: Vec<_> = self
            .0
            .values()
            .filter(|s| s.point.distance_squared(eye) < 18.0_f32.powi(2))
            .copied()
            .collect();
        list.sort_unstable_by(|a, b| {
            a.point
                .distance_squared(eye)
                .total_cmp(&b.point.distance_squared(eye))
                .then(a.key.cmp(&b.key))
        });
        list.truncate(6);
        list
    }
}
#[derive(Default)]
pub(super) struct Spray {
    pub(super) sites: Sites,
    tracks: HashMap<Key, (f32, f32, bool)>,
    last: Option<f32>,
}
impl Spray {
    // Reconstruct the same twelve fixed forcing samples per second of
    // wave phase at every display rate, including independent login clocks.
    pub(super) fn forcing(&mut self, time: f32, settings: WaterEffects) -> Option<(f32, WaterEffects)> {
        let mut frame = settings.resolved_wave_frame(time);
        let clock = frame.macro_wave.state[0];
        let phase = if clock < 0.0 { -clock - 1.0 } else { clock };
        let sampled = (phase * 12.0).floor() / 12.0;
        if self.last == Some(sampled) {
            return None;
        }
        self.last = Some(sampled);
        frame.macro_wave.state[0] = if clock < 0.0 { -1.0 - sampled } else { sampled };
        let micro = frame.micro_wave.state[0];
        frame.micro_wave.state[0] = if micro < 0.0 {
            -1.0 - ((-micro - 1.0) * 12.0).floor() / 12.0
        } else {
            (micro * 12.0).floor() / 12.0
        };
        Some((
            time - (phase - sampled),
            WaterEffects {
                wave_frame: Some(frame),
                ..settings
            },
        ))
    }
    pub(super) fn clear(&mut self) {
        self.tracks.clear();
        self.last = None;
    }
    pub(super) fn end(&mut self, time: f32) {
        self.tracks.retain(|_, v| v.0 == time);
    }
    pub(super) fn sample(&mut self, site: Site, time: f32, loss: f32, mut surface: impl FnMut(Vec2) -> Option<f32>) -> Option<WaterEvent> {
        if loss > 0.29 {
            return None;
        }
        let p = site.point + site.outward * 0.035;
        let z = surface(p)?;
        let h = z - site.level;
        let prev = self.tracks.entry(site.key).or_insert((time, h, h < 0.012));
        let (old_t, old, armed) = *prev;
        *prev = (time, h, armed || h < 0.012);
        let dt = time - old_t;
        if !(0.001..0.35).contains(&dt) {
            prev.2 = h < 0.012;
            return None;
        }
        // Judge the incoming *rise*, not max ocean height. At 4.5 cm up the
        // wall only a significant moving face may throw spray. Calm laps drain.
        let trigger = 0.045;
        if h < trigger || old >= trigger || !prev.2 {
            return None;
        }
        prev.2 = false;
        let rise = (h - old) / dt;
        if rise < 0.105 {
            return None;
        }
        // A rising wave travelling into this wall rises earlier on the water
        // side. Reject outgoing waves and waves sliding parallel to the face.
        let upstream = (surface(p + site.outward * 0.42)? - z) / 0.42;
        if upstream < 0.008 {
            return None;
        }
        let power = ((rise - 0.07) * 1.35 + upstream * 0.30).clamp(0.06, 0.85);
        let birth = time - dt * ((h - trigger) / (h - old)).clamp(0., 1.);
        let direction = site.outward * (0.5 + power);
        Some(WaterEvent {
            position: [p.x, p.y, site.level + trigger, birth],
            motion: [direction.x, direction.y, 0., power],
            params: [(0.10 + 0.20 * power).min(0.25), 7., site.level, 0.],
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn wall(a: f32, b: f32) -> Crossing {
        Crossing {
            a: Vec2::new(40., a),
            b: Vec2::new(40., b),
            level: 20.,
            source: 0,
        }
    }
    fn events(site: Site, fps: u32, amplitude: f32, direction: f32, loss: f32, wet: bool) -> Vec<WaterEvent> {
        let mut spray = Spray::default();
        let mut out = Vec::new();
        for i in 0..=fps * 12 {
            let t = i as f32 / fps as f32;
            let Some((t, _)) = spray.forcing(t, WaterEffects::default()) else {
                continue;
            };
            if let Some(e) = spray.sample(site, t, loss, |q| {
                wet.then(|| 20. + amplitude * (2.7 * t + direction * (q - site.point).dot(site.outward) - 0.8).sin())
            }) {
                out.push(e);
            }
            spray.end(t);
        }
        out
    }
    #[test]
    fn anchored_cliff_spray_requires_a_fast_exposed_incoming_front() {
        let mut a = Sites::default();
        let mut b = Sites::default();
        a.segment(wall(10., 30.), 0., Vec2::ZERO);
        for (x, y) in [(22., 30.), (10., 14.), (14., 22.)] {
            b.segment(wall(x, y), 0., Vec2::ZERO);
        }
        assert_eq!(a.0.keys().collect::<Vec<_>>(), b.0.keys().collect::<Vec<_>>());
        let site = a.nearest(Vec2::new(40., 18.))[0];
        let both = [events(site, 30, 0.15, 0.7, 0., true), events(site, 144, 0.15, 0.7, 0., true)];
        assert!(both[0].len() >= 4);
        assert_eq!(both[0].len(), both[1].len());
        for (x, y) in both[0].iter().zip(&both[1]) {
            assert!((x.position[3] - y.position[3]).abs() < 0.004);
            assert!(x.motion[0] < 0. && x.params[1] == 7. && x.position[2] > 20.);
        }
        for (am, dir, loss, wet) in [
            (0.02, 0.7, 0., true),
            (0.15, -0.7, 0., true),
            (0.15, 0.7, 0.82, true),
            (0.15, 0.7, 0., false),
            (0., 0.7, 0., true),
        ] {
            assert!(events(site, 60, am, dir, loss, wet).is_empty());
        }
        let mut flat = Sites::default();
        flat.segment(wall(10., 30.), 0.75, Vec2::ZERO);
        assert!(flat.0.is_empty());
    }
}

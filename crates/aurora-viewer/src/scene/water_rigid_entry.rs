//! Swept water entry of visible rigid linksets. A small support hull follows the displayed
//! geometry. All pieces vote for one first strike and one continuing load per root.
use aurora_render::{WaterEffects, WaterEvent};
use glam::{Mat4, Vec2, Vec3};
use std::collections::{BTreeMap, HashMap};
use uuid::Uuid;

const N: usize = 8;
fn corner(i: usize) -> Vec3 {
    Vec3::new(
        if i & 1 == 0 { -1. } else { 1. },
        if i & 2 == 0 { -1. } else { 1. },
        if i & 4 == 0 { -1. } else { 1. },
    )
}

#[derive(Clone, Copy)]
pub(super) struct Profile([Vec3; N]);
impl Profile {
    /// Each support is an actual indexed point from a drawn opaque triangle. Sparse,
    /// complex shapes are approximated by the support hull, never by the entire linkset box.
    pub(super) fn from_points(points: impl Iterator<Item = Vec3>) -> Option<Self> {
        let mut score = [f32::NEG_INFINITY; N];
        let mut support = [Vec3::ZERO; N];
        let directions = std::array::from_fn::<_, N, _>(corner);
        for p in points.filter(|p| p.is_finite()) {
            for (i, n) in directions.iter().enumerate() {
                let v = p.dot(*n);
                if v > score[i] {
                    score[i] = v;
                    support[i] = p;
                }
            }
        }
        score[0].is_finite().then_some(Self(support))
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Source {
    pub geom: super::super::GeomKey,
    pub faces: [u64; 4],
}
#[derive(Clone, Copy)]
pub(super) struct Pose {
    pub model: Mat4,
    pub level: f32,
    pub time: f32,
    pub settings: WaterEffects,
    pub wet_hint: bool,
}

struct Part {
    root: Uuid,
    source: Source,
    profile: Option<Option<Profile>>,
    pose: Pose,
    wet: bool,
    seen_at: f32,
}
#[derive(Clone, Copy)]
struct Loading {
    point: Vec3,
    velocity: Vec3,
    direction: Vec2,
    speed: f32,
    radius: f32,
    arrival: f32,
    level: f32,
}
#[derive(Default)]
struct Group {
    was_wet: bool,
    strike: Option<Loading>,
    drag: Option<Loading>,
}
#[derive(Default)]
pub(super) struct Entries {
    parts: HashMap<Uuid, Part>,
    groups: BTreeMap<Uuid, Group>,
    last: HashMap<Uuid, [f32; 2]>,
}
impl Entries {
    pub(super) fn sample(
        &mut self,
        id: Uuid,
        root: Uuid,
        source: Source,
        pose: Pose,
        profile: impl FnOnce() -> Option<Profile>,
        mut water: impl FnMut(Vec2, Pose) -> Option<(f32, f32)>,
    ) {
        if !pose.model.is_finite() || !pose.time.is_finite() || !pose.level.is_finite() {
            self.parts.remove(&id);
            return;
        }
        if source.faces == [0; 4] {
            self.parts.remove(&id);
            return;
        }
        let group = self.groups.entry(root).or_default();
        if self.parts.get(&id).is_none_or(|old| old.source != source || old.root != root) {
            // A cold/idle part has no measured motion. Wait for a pair of poses
            // before touching the CPU mesh or evaluating the ocean spectrum.
            self.parts.insert(
                id,
                Part {
                    root,
                    source,
                    profile: None,
                    pose,
                    wet: pose.wet_hint,
                    seen_at: pose.time,
                },
            );
            group.was_wet |= pose.wet_hint;
            return;
        }
        let part = self.parts.get_mut(&id).unwrap();
        part.seen_at = pose.time;
        let old = part.pose;
        let dt = pose.time - old.time;
        if (0.0..1.0 / 32.0).contains(&dt) && old.model != pose.model {
            group.was_wet |= part.wet;
            return;
        }
        part.pose = pose;
        if old.model == pose.model {
            group.was_wet |= part.wet;
            return;
        }
        if !(0.0005..=0.25).contains(&dt) || (old.level - pose.level).abs() > 0.02 {
            part.wet = false;
            return;
        }
        // Resizing and discontinuous/dead-reckoned jumps are not motion through water.
        for (a, b) in [
            (old.model.x_axis, pose.model.x_axis),
            (old.model.y_axis, pose.model.y_axis),
            (old.model.z_axis, pose.model.z_axis),
        ] {
            if (a.length() - b.length()).abs() > 0.01 * a.length().max(0.1) {
                return;
            }
        }
        let Some(profile) = *part.profile.get_or_insert_with(profile) else {
            return;
        };
        let a = profile.0.map(|p| old.model.transform_point3(p));
        let b = profile.0.map(|p| pose.model.transform_point3(p));
        if (0..N).any(|i| a[i].distance(b[i]) > (42.0 * dt + 0.035).min(7.0)) {
            return;
        }
        let mut lower = b[0];
        let mut upper = b[0];
        for &p in &b[1..] {
            lower = lower.min(p);
            upper = upper.max(p);
        }
        let span = upper - lower;
        if span.max_element() < 0.05 || span.max_element() > 32.0 {
            return;
        }
        // A sample may start entirely above and end entirely under. Keep the previous
        // surface at the previous pose, including the previous shared wave phase.
        let mut signed_a = [f32::INFINITY; N];
        let mut signed_b = [f32::INFINITY; N];
        let mut surface_b = [0.0; N];
        let mut crossing = [f32::INFINITY; N];
        let mut first = f32::INFINITY;
        for i in 0..N {
            let (Some((sa, bed_a)), Some((sb, bed_b))) = (water(a[i].truncate(), old), water(b[i].truncate(), pose)) else {
                continue;
            };
            if ![sa, sb, bed_a, bed_b].into_iter().all(f32::is_finite) {
                continue;
            }
            signed_a[i] = (a[i].z - sa).max(bed_a - sa + 0.005);
            signed_b[i] = (b[i].z - sb).max(bed_b - sb + 0.005);
            surface_b[i] = sb;
            // Reject a wave rising past a suspended object that has no relative
            // material motion. Ambient wave/post interaction is handled separately.
            if signed_a[i] >= 0.0 && signed_b[i] < 0.0 && a[i].distance(b[i]) > 0.06 * dt {
                crossing[i] = signed_a[i] / (signed_a[i] - signed_b[i]);
                first = first.min(crossing[i]);
            }
        }
        group.was_wet |= signed_a.iter().any(|x| *x < 0.0);
        part.wet = signed_b.iter().any(|x| *x < 0.0);
        let section_area = span.x * span.y;
        if first.is_finite() {
            let mut point = Vec3::ZERO;
            let mut velocity = Vec3::ZERO;
            let mut normal_speed = 0.0;
            let mut count = 0;
            for i in 0..N {
                if (crossing[i] - first) * dt <= 0.008 {
                    let p = a[i].lerp(b[i], crossing[i]);
                    // Ascending terrain changes the allowance for wetness; use the actual water Z.
                    let Some((surface, bed)) = water(p.truncate(), pose) else {
                        continue;
                    };
                    if bed >= surface - 0.004 {
                        continue;
                    }
                    point += p.with_z(surface);
                    velocity += (b[i] - a[i]) / dt;
                    normal_speed += ((signed_a[i] - signed_b[i]) / dt).min(a[i].distance(b[i]) / dt);
                    count += 1;
                }
            }
            if count > 0 {
                let inv = 1.0 / count as f32;
                let point = point * inv;
                let velocity = velocity * inv;
                let radius = (section_area * (count as f32 / 4.0).min(1.0) / std::f32::consts::PI)
                    .sqrt()
                    .clamp(0.09, 1.8);
                let offset = point.truncate() - ((lower + upper) * 0.5).truncate();
                let direction =
                    (velocity.truncate() + offset * (-velocity.z).max(0.0) / span.truncate().length().max(0.1)).normalize_or_zero();
                let strike = Loading {
                    point,
                    velocity,
                    direction,
                    speed: normal_speed * inv,
                    radius,
                    arrival: old.time + first * dt,
                    level: pose.level,
                };
                if group.strike.is_none_or(|s| {
                    strike.arrival < s.arrival - 0.002 || ((strike.arrival - s.arrival).abs() <= 0.002 && radius > s.radius)
                }) {
                    group.strike = Some(strike);
                }
            }
        }
        // Intersect the edges of the eight-support approximation with the displaced
        // waterline. A rotating long object can have substantial tip velocity while
        // its root remains stationary. Keep one leading, moving contact per body.
        if !part.wet {
            return;
        }
        let center = (lower + upper) * 0.5;
        let mut best = f32::NEG_INFINITY;
        let mut load = None;
        for i in 0..N {
            for axis in [1, 2, 4] {
                let j = i ^ axis;
                if j <= i || !signed_b[i].is_finite() || !signed_b[j].is_finite() || (signed_b[i] < 0.0) == (signed_b[j] < 0.0) {
                    continue;
                }
                let t = signed_b[i] / (signed_b[i] - signed_b[j]);
                let p = b[i].lerp(b[j], t);
                let vel = ((b[i] - a[i]).lerp(b[j] - a[j], t)) / dt;
                let speed = vel.truncate().length();
                if speed < 0.12 {
                    continue;
                }
                let dir = vel.truncate() / speed;
                let score = speed * (1.0 + 0.40 * (p - center).truncate().dot(dir) / span.truncate().length().max(0.05));
                if score > best {
                    best = score;
                    load = Some(Loading {
                        point: p.with_z(surface_b[i] * (1.0 - t) + surface_b[j] * t),
                        velocity: vel,
                        direction: dir,
                        speed,
                        radius: (0.18 * section_area.sqrt()).clamp(0.09, 0.9),
                        arrival: pose.time,
                        level: pose.level,
                    });
                }
            }
        }
        if let Some(load) = load
            && group.drag.is_none_or(|other| load.speed * load.radius > other.speed * other.radius)
        {
            group.drag = Some(load);
        }
    }

    pub(super) fn finish(
        &mut self,
        time: f32,
        settings: WaterEffects,
        moving_hull: impl Fn(Uuid) -> bool,
        mut surface: impl FnMut(Vec2, f32) -> Option<(f32, f32)>,
        events: &mut Vec<WaterEvent>,
    ) {
        let push = |events: &mut Vec<WaterEvent>, p: Vec3, motion: Vec3, strength: f32, radius: f32, kind: f32, datum: f32, extra: f32| {
            events.push(WaterEvent {
                position: p.extend(time).to_array(),
                motion: motion.extend(strength).to_array(),
                params: [radius, kind, datum, extra],
            });
        };
        // A hidden, unloaded or budget-culled part cannot supply a swept interval
        // across the time it was absent; the next sighting starts a fresh pose.
        self.parts.retain(|_, part| part.seen_at == time);
        self.last
            .retain(|_, times| times.iter().any(|last| (0.0..2.0).contains(&(time - last))));
        for (id, group) in std::mem::take(&mut self.groups) {
            let times = self.last.entry(id).or_insert([f32::NEG_INFINITY; 2]);
            if !group.was_wet
                && let Some(mut s) = group.strike
                && s.speed >= 0.08
                && time - times[0] >= 0.45
            {
                // Exact launch Z after all parts have selected one strike. A gap
                // between water planes or a bank occupying this point cancels it.
                let Some((height, bed)) = surface(s.point.truncate(), s.level) else {
                    continue;
                };
                if !height.is_finite() || !bed.is_finite() || bed >= height - 0.004 {
                    continue;
                }
                s.point.z = height;
                let strength = (s.speed * (0.10 + 0.14 * s.radius.sqrt()) + 0.015 * s.speed * s.speed).clamp(0.015, 3.2);
                let hard = s.speed > 1.6 && strength > 0.38;
                if settings.interactions {
                    push(
                        events,
                        s.point,
                        s.velocity,
                        strength,
                        s.radius,
                        if hard { 6. } else { 3. },
                        s.level,
                        0.,
                    );
                }
                if settings.splashes && hard {
                    let sectors = if strength > 1.0 { 6 } else { 4 };
                    let span = if s.direction.length_squared() > 0.5 {
                        3.9
                    } else {
                        std::f32::consts::TAU
                    };
                    let arc = span / sectors as f32;
                    let mid = s.direction.to_angle();
                    for k in 0..sectors {
                        let angle = mid + arc * (k as f32 + 0.5) - span * 0.5;
                        let dir = Vec2::from_angle(angle);
                        let gain = 0.80 + 0.20 * dir.dot(s.direction);
                        push(events, s.point, dir.extend(0.), strength * gain, s.radius * 0.72, 5., s.level, arc);
                    }
                }
                if settings.bubbles && hard {
                    push(
                        events,
                        s.point - Vec3::Z * (s.radius * 0.25).min(0.25),
                        s.velocity,
                        0.18,
                        s.radius.min(0.15),
                        1.,
                        s.level,
                        0.,
                    );
                }
                times[0] = time;
                times[1] = time;
            } else if let Some(s) = group.drag
                && settings.interactions
                && !moving_hull(id)
                && time - times[1] >= 0.105
            {
                // The hull path already owns continued translation of a qualifying boat.
                // A rotating piece can still load the surface even at zero root speed.
                let elapsed = (time - times[1]).min(0.105);
                let pressure = (0.14 * s.speed * s.speed / (1.0 + 0.28 * s.speed * s.speed) * s.radius.sqrt()).clamp(0.008, 0.7);
                push(
                    events,
                    s.point,
                    s.velocity,
                    pressure,
                    s.radius,
                    4.,
                    s.level,
                    (s.speed * elapsed).min(1.8),
                );
                times[1] = time;
            }
        }
    }
}

/// Coarse water heights for moving shape tests share a sparse world grid. Two
/// samples per node retain the previous pose's surface and allow short temporal
/// interpolation. The launch point uses a full-resolution wave query instead.
#[derive(Default)]
pub(super) struct SurfaceCache {
    nodes: HashMap<(i32, i32, u32), [(f32, f32); 2]>,
    frame: f32,
    new_queries: u8,
}
impl SurfaceCache {
    pub(super) fn begin(&mut self, time: f32) {
        if !(0.0..0.3).contains(&(time - self.frame)) {
            self.nodes.clear();
        }
        self.nodes.retain(|_, n| time - n[1].0 < 0.5);
        self.frame = time;
        self.new_queries = 0;
    }
    pub(super) fn height(&mut self, xy: Vec2, level: f32, time: f32, mut measure: impl FnMut(Vec2) -> Option<f32>) -> Option<f32> {
        let p = xy / 2.0;
        let cell = p.floor();
        let f = p - cell;
        let diagonal = f.x + f.y > 1.0;
        let corners = if diagonal {
            [(Vec2::ONE, f.x + f.y - 1.0), (Vec2::X, 1.0 - f.y), (Vec2::Y, 1.0 - f.x)]
        } else {
            [(Vec2::ZERO, 1.0 - f.x - f.y), (Vec2::X, f.x), (Vec2::Y, f.y)]
        };
        let mut height = 0.0;
        for (offset, weight) in corners {
            if weight <= 1e-6 {
                continue;
            }
            let at = cell + offset;
            let key = (at.x as i32, at.y as i32, level.to_bits());
            let previous = self.nodes.get(&key).copied();
            if previous.is_none_or(|v| time - v[1].0 >= 0.094) && self.new_queries < 8 {
                self.new_queries += 1;
                let value = measure(at * 2.0)?;
                if !value.is_finite() {
                    return None;
                }
                let newest = (time, value);
                self.nodes.insert(key, [previous.map_or(newest, |v| v[1]), newest]);
            }
            // When many fresh objects stream in, defer an unsupported sample.
            // Never use an invented water plane to launch an impact.
            let [a, b] = *self.nodes.get(&key)?;
            if time - b.0 > 0.24 {
                return None;
            }
            let dt = b.0 - a.0;
            let prediction = if dt > 1e-4 {
                let rate = ((b.1 - a.1) / dt).clamp(-2.5, 2.5);
                b.1 + (time - b.0).clamp(-dt, 0.075) * rate
            } else {
                b.1
            };
            height += prediction * weight;
        }
        Some(height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Quat;
    const ROOT_ID: Uuid = Uuid::from_u128(123);
    fn source() -> Source {
        Source {
            geom: super::super::super::GeomKey::Prim { hash: 1, lod: 1 },
            faces: [1, 0, 0, 0],
        }
    }
    fn shape() -> Option<Profile> {
        Profile::from_points((0..N).map(|i| corner(i) * Vec3::new(2.2, 0.9, 0.625)))
    }
    fn settings() -> WaterEffects {
        WaterEffects {
            experimental_ocean: true,
            ..Default::default()
        }
    }
    fn pose(time: f32, at: Vec3, rot: Quat) -> Pose {
        Pose {
            settings: settings(),
            model: Mat4::from_rotation_translation(rot, at),
            time,
            level: 20.0,
            wet_hint: at.z < 20.0,
        }
    }
    fn run_case(fps: u32, speed: f32, copies: usize, hull: bool, bed: f32) -> Vec<WaterEvent> {
        let mut entries = Entries::default();
        let mut events = Vec::new();
        for frame in 0..=fps * 4 {
            let t = frame as f32 / fps as f32;
            let drop = ((t - 0.3).max(0.) * speed).min(3.35);
            let center = Vec3::new(0.26 * drop, 0., 21.42 - drop);
            for k in 0..copies {
                entries.sample(
                    Uuid::from_u128(1000 + k as u128),
                    ROOT_ID,
                    source(),
                    pose(t, center, Quat::from_rotation_y(12f32.to_radians())),
                    shape,
                    |_, _| Some((20.0, bed)),
                );
            }
            entries.finish(t, settings(), |_| hull, |_, level| Some((level, bed)), &mut events);
        }
        events
    }
    #[test]
    fn nose_strike_slow_entry_and_duplicate_link_geometry() {
        let fast = run_case(60, 6., 1, false, 17.5);
        let slow = run_case(60, 0.32, 1, false, 17.5);
        let hits = |events: &[WaterEvent], kind: f32| events.iter().filter(|e| e.params[1] == kind).count();
        assert_eq!(hits(&fast, 6.), 1);
        assert_eq!(hits(&fast, 5.), 6);
        assert_eq!(hits(&slow, 3.), 1);
        assert_eq!(hits(&slow, 5.), 0);
        let entry = fast.iter().find(|e| e.params[1] == 6.).unwrap();
        assert!(entry.position[0] > 1.9 && entry.position[1].abs() < 0.001 && (entry.position[2] - 20.).abs() < 0.001);
        let quiet = slow.iter().find(|e| e.params[1] == 3.).unwrap();
        assert!(quiet.motion[3] < entry.motion[3] * 0.15);
        let splash_direction: Vec2 = fast
            .iter()
            .filter(|e| e.params[1] == 5.)
            .map(|e| Vec2::from_array([e.motion[0], e.motion[1]]) * e.motion[3])
            .sum();
        assert!(splash_direction.x > 1.0 && splash_direction.y.abs() < 0.01);
        let copy = run_case(60, 6., 5, false, 17.5);
        for (a, b) in fast.iter().zip(&copy) {
            assert_eq!(a.position, b.position);
            assert_eq!(a.motion, b.motion);
            assert_eq!(a.params, b.params);
        }
        assert_eq!(fast.len(), copy.len());
        let hull = run_case(60, 6., 1, true, 17.5);
        assert_eq!(hits(&hull, 4.), 0);
        assert_eq!(hits(&hull, 6.), 1);
        assert_eq!(hits(&hull, 5.), 6);
        assert!(run_case(60, 6., 1, false, 21.).is_empty());
    }
    #[test]
    fn crossings_between_samples_use_surface_pose_and_ignore_teleports() {
        for delta in [-0.85, -2.8, -40.] {
            let mut entries = Entries::default();
            let mut events = Vec::new();
            for (t, z) in [(0., 21.1), (0.10, 21.1 + delta)] {
                entries.sample(ROOT_ID, ROOT_ID, source(), pose(t, Vec3::Z * z, Quat::IDENTITY), shape, |_, _| {
                    Some((20.35, 10.))
                });
                entries.finish(t, settings(), |_| false, |_, _| Some((20.35, 10.)), &mut events);
            }
            if delta == -40. {
                assert!(events.is_empty());
            } else {
                let e = events.iter().find(|e| e.params[1] == 6.).expect("swept event above nominal datum");
                assert_eq!(e.position[2], 20.35);
                assert_eq!(e.params[2], 20.);
            }
        }
        // A crest moving over an idle body belongs to static contact. Never
        // relabel wave rise as a rigid-body slam or send boat-style translation.
        let mut entries = Entries::default();
        let mut events = Vec::new();
        for k in 0..60 {
            let t = k as f32 / 30.;
            entries.sample(
                ROOT_ID,
                ROOT_ID,
                source(),
                pose(t, Vec3::Z * 20.5, Quat::IDENTITY),
                shape,
                |_, frame| Some((20. + frame.time.sin() * 0.7, 10.)),
            );
            entries.finish(t, settings(), |_| false, |_, _| Some((20., 14.)), &mut events);
        }
        assert!(events.is_empty());
    }
    #[test]
    fn rotation_drives_local_waterline_load_at_fixed_root() {
        let mut entries = Entries::default();
        let mut events = Vec::new();
        for i in 0..=60 {
            let t = i as f32 / 30.;
            entries.sample(
                ROOT_ID,
                ROOT_ID,
                source(),
                pose(t, Vec3::Z * 20.1, Quat::from_rotation_z(1.7 * t)),
                shape,
                |_, _| Some((20., 14.)),
            );
            entries.finish(t, settings(), |_| false, |_, _| Some((20.35, 10.)), &mut events);
        }
        let loads = events.iter().filter(|e| e.params[1] == 4.).collect::<Vec<_>>();
        assert!(loads.len() >= 8 && loads.iter().all(|e| e.position[0].hypot(e.position[1]) > 1.5 && e.motion[3] > 0.1));
        assert!(events.iter().all(|e| e.params[1] != 6. && e.params[1] != 5.));
    }
    #[test]
    fn tilted_car_contact_is_consistent_across_rates() {
        let mut hits = Vec::new();
        for fps in [20, 30, 60, 144] {
            let events = run_case(fps, 6., 1, false, 17.5);
            let hit = events.iter().find(|e| e.params[1] == 6.).unwrap();
            hits.push(hit.position);
            assert!((hit.motion[2] + 6.).abs() < 0.001);
        }
        for h in &hits[1..] {
            assert!((h[0] - hits[0][0]).abs() < 0.001 && (h[3] - hits[0][3]).abs() <= 0.051);
        }
    }
    #[test]
    fn hidden_or_transparent_frame_cannot_bridge_a_stale_impact() {
        for hidden in [false, true] {
            let mut entries = Entries::default();
            let mut events = Vec::new();
            for (i, z) in [21.0, 20.75, 20.5, 20.0].into_iter().enumerate() {
                let t = i as f32 * 0.04;
                if !hidden || i != 2 {
                    let mut src = source();
                    if i == 2 {
                        src.faces = [0; 4];
                    }
                    entries.sample(ROOT_ID, ROOT_ID, src, pose(t, Vec3::Z * z, Quat::IDENTITY), shape, |_, _| {
                        Some((20., 14.))
                    });
                }
                entries.finish(t, settings(), |_| false, |_, _| Some((20., 14.)), &mut events);
            }
            assert!(events.is_empty());
        }
    }

    #[test]
    fn stationary_parts_avoid_geometry_and_water_samples_and_queries_are_bounded() {
        let mut entries = Entries::default();
        let mut cache = SurfaceCache::default();
        let mut events = Vec::new();
        for i in 0..50 {
            let t = i as f32 / 60.;
            entries.sample(
                ROOT_ID,
                ROOT_ID,
                source(),
                pose(t, Vec3::Z * 20.1, Quat::IDENTITY),
                || panic!("no profile read for a stationary object"),
                |_, _| panic!("no water query for idle body"),
            );
            entries.finish(t, settings(), |_| false, |_, _| panic!("no refined sample"), &mut events);
            cache.begin(t);
            let mut calls = 0;
            for k in 0..50 {
                let xy = Vec2::new(k as f32 * 2.1, 0.4);
                let _ = cache.height(xy, 20., t, |p| {
                    calls += 1;
                    Some(20. + 0.03 * p.x + 0.05 * t)
                });
            }
            assert!(calls <= 8);
        }
        assert!(events.is_empty());
    }
    fn ocean_case(center: Vec2, eye: Vec2, speed: f32, frames: usize) -> (Vec<WaterEvent>, usize, usize, usize) {
        use aurora_render::WaterGround;
        let ocean = WaterGround {
            region: 1,
            origin: [center.x - 64., center.y - 64.],
            extent: 128.,
            heights: vec![[17.5, 20.]; 4096].into(),
            ..Default::default()
        };
        let live = WaterEffects {
            experimental_ocean: true,
            shoreward_waves: true,
            macro_amplitude: 2.,
            micro_amplitude: 1.,
            ..Default::default()
        };
        let full = |xy, t| ocean.visual_surface_level_from_eye(xy, eye, t, live, 20., 17.5);
        let mut cache = SurfaceCache::default();
        let mut entries = Entries::default();
        let mut events = Vec::new();
        let mut refined = 0usize;
        let mut queries = 0usize;
        let mut peak_queries = 0usize;
        for i in 0..=frames {
            let t = i as f32 / 60.;
            let drop = ((t - 0.3).max(0.) * speed).min(3.35);
            let mut frame = pose(
                t,
                Vec3::new(center.x + 0.26 * drop, center.y, 21.42 - drop),
                Quat::from_rotation_y(12f32.to_radians()),
            );
            frame.settings = live;
            cache.begin(t);
            let mut measured = 0;
            entries.sample(ROOT_ID, ROOT_ID, source(), frame, shape, |xy, frame| {
                cache
                    .height(xy, 20., frame.time, |p| {
                        measured += 1;
                        Some(full(p, frame.time))
                    })
                    .map(|h| (h, 17.5))
            });
            queries += measured;
            peak_queries = peak_queries.max(measured);
            entries.finish(
                t,
                live,
                |_| false,
                |p, _| {
                    refined += 1;
                    Some((full(p, t), 17.5))
                },
                &mut events,
            );
        }
        for h in events.iter().filter(|h| h.params[1] == 6. || h.params[1] == 3.) {
            let xy = Vec2::new(h.position[0], h.position[1]);
            let surface = full(xy, h.position[3]);
            assert!((h.position[2] - surface).abs() < 0.0001 && h.params[2] == 20.);
        }
        (events, queries, peak_queries, refined)
    }
    #[test]
    fn production_fft_car_entry_height_is_refined_at_first_contact() {
        let (events, queries, peak_queries, refined) = ocean_case(Vec2::ZERO, Vec2::ZERO, 6., 90);
        let hit: Vec<_> = events.iter().filter(|e| e.params[1] == 6.).collect();
        assert_eq!(hit.len(), 1);
        assert_eq!(refined, 1);
        let h = hit[0];
        assert!(peak_queries <= 8);
        eprintln!(
            "moving ocean at car strike: hit {:?}; strength {}; {queries} cached-height evaluations, {refined} refined, peak {peak_queries} broad evaluations, 91 frames",
            h.position, h.motion[3]
        );
    }
    #[test]
    #[ignore = "Exports controlled rigid-entry event records for the production-shader replay"]
    fn export_rigid_entry_replay() {
        use std::fmt::Write;
        let dir = std::path::PathBuf::from(std::env::var_os("AURORA_RIGID_REPLAY").expect("output directory"));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, speed, world) in [
            ("fast", 6., false),
            ("slow", 0.32, false),
            ("fast-world", 6.0, true),
            ("slow-world", 0.32, true),
        ] {
            let events = if world {
                let (events, queries, peak, refined) = ocean_case(Vec2::new(120.0, 172.4), Vec2::new(125.6, 166.8), speed, 240);
                eprintln!(
                    "{name}: {} events; {queries} cached-height evaluations, {refined} refined, {peak} peak; first {:?}",
                    events.len(),
                    events.first().map(|e| (e.position, e.params, e.motion))
                );
                events
            } else {
                run_case(60, speed, 1, false, 17.5)
            };
            let mut csv = String::new();
            for e in events {
                let row = e
                    .position
                    .into_iter()
                    .chain(e.motion)
                    .chain(e.params)
                    .map(|v| v.to_string())
                    .collect::<Vec<_>>()
                    .join(",");
                writeln!(&mut csv, "{row}").unwrap();
            }
            std::fs::write(dir.join(format!("{name}.csv")), csv).unwrap();
        }
    }
}

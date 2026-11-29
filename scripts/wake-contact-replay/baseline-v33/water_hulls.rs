//! A boat leaves a sequence of short swept waterline segments. Each segment
//! keeps the position and direction it had at emission, including through turns.

use aurora_render::WaterEvent;
use glam::{Quat, Vec2, Vec3};
use std::collections::BTreeMap;
use uuid::Uuid;

pub(super) const KIND: f32 = 9.0;
pub(super) const LIFETIME: f32 = 7.0;

/// Keep the old water's disturbed surface in the same global metres while
/// crossing to an adjacent simulator. The new region starts fresh emitters.
pub(super) fn rebase(events: &mut Vec<WaterEvent>, old: (u32, u32), new: (u32, u32), eye: Vec2, range: f32, time: f32) {
    let offset = Vec2::new(
        (i64::from(old.0) - i64::from(new.0)) as f32,
        (i64::from(old.1) - i64::from(new.1)) as f32,
    );
    events.retain_mut(|event| {
        if event.params[1] != KIND || !(0.0..LIFETIME).contains(&(time - event.position[3])) {
            return false;
        }
        let position = Vec2::new(event.position[0], event.position[1]) + offset;
        if (position - eye).abs().max_element() > range + 48.0 {
            return false;
        }
        event.position[0] = position.x;
        event.position[1] = position.y;
        true
    });
}

/// Section of the contacting solid parts of a linkset, in horizontal axes
/// attached to its root. A raised deck or a purely submerged piece has no cut.
#[derive(Clone, Copy)]
pub(super) struct Hull {
    root: Vec2,
    axis: Vec2,
    lo: Vec2,
    hi: Vec2,
    draft: f32,
    level: f32,
}

impl Hull {
    pub(super) fn new(root: Vec3, rotation: Quat, level: f32) -> Self {
        let x = (rotation * Vec3::X).truncate();
        let y = (rotation * Vec3::Y).truncate();
        let axis = if x.length_squared() > 0.01 {
            x.normalize()
        } else {
            y.perp().normalize_or(Vec2::X)
        };
        Self {
            root: root.truncate(),
            axis,
            lo: Vec2::splat(f32::INFINITY),
            hi: Vec2::splat(f32::NEG_INFINITY),
            draft: 0.0,
            level,
        }
    }

    /// Clip the twelve edges of the displayed bounding box to the water
    /// plane. This avoids treating the full span of a tilted mast as hull.
    pub(super) fn add_part(&mut self, center: Vec3, rotation: Quat, half: Vec3, level: f32) {
        if (level - self.level).abs() > 0.05 || !center.is_finite() || !rotation.is_finite() || !half.is_finite() {
            return;
        }
        let axes = [
            rotation * Vec3::X * half.x,
            rotation * Vec3::Y * half.y,
            rotation * Vec3::Z * half.z,
        ];
        let extent = axes.iter().map(|a| a.z.abs()).sum::<f32>();
        let draft = level - (center.z - extent);
        if draft < 0.08 || center.z + extent < level + 0.01 {
            return;
        }
        self.draft = self.draft.max(draft);
        let corner = center - axes[0] - axes[1] - axes[2];
        for (i, axis) in axes.iter().enumerate() {
            if axis.z.abs() < 0.00001 {
                continue;
            }
            for j in 0..4 {
                let p = corner + axes[(i + 1) % 3] * ((j & 1) * 2) as f32 + axes[(i + 2) % 3] * (j & 2) as f32;
                let f = (level - p.z) / (2.0 * axis.z);
                if (0.0..=1.0).contains(&f) {
                    let xy = (p + axis * (2.0 * f)).truncate() - self.root;
                    let local = Vec2::new(xy.dot(self.axis), xy.dot(self.axis.perp()));
                    self.lo = self.lo.min(local);
                    self.hi = self.hi.max(local);
                }
            }
        }
    }

    fn center(self) -> Vec2 {
        let c = (self.lo + self.hi) * 0.5;
        self.root + self.axis * c.x + self.axis.perp() * c.y
    }

    fn half(self) -> Vec2 {
        (self.hi - self.lo) * 0.5
    }

    fn valid(self) -> bool {
        let half = self.half();
        self.lo.is_finite() && self.hi.is_finite() && half.max_element() >= 1.1 && half.min_element() >= 0.35
    }

    fn segment(self, previous: Vec2, end: Vec2, elapsed: f32, birth: f32) -> Option<WaterEvent> {
        let delta = end - previous;
        let travel = delta.length();
        if elapsed <= 0.0 || travel < 0.0001 {
            return None;
        }
        let velocity = delta / elapsed;
        let speed_sq = velocity.length_squared();
        if !(0.1..=900.0).contains(&speed_sq) {
            return None;
        }
        let direction = delta / travel;
        let projections = Vec2::new(direction.dot(self.axis).abs(), direction.dot(self.axis.perp()).abs());
        let length = self.half().dot(projections).clamp(0.6, 18.0);
        let beam = self.half().dot(Vec2::new(projections.y, projections.x)).clamp(0.35, 7.0);
        let loading = speed_sq / (speed_sq + 0.65 * 9.81 * length);
        let amplitude = (0.16 + 0.15 * beam).min(0.40) * loading * (self.draft / (0.40 * beam)).clamp(0.0, 1.0);
        Some(WaterEvent {
            position: [end.x, end.y, self.level, birth],
            motion: [velocity.x, velocity.y, length, amplitude],
            params: [beam, KIND, self.level, travel],
        })
    }
}

#[derive(Clone, Copy)]
struct Trail {
    hull: Hull,
    time: f32,
    start: Vec2,
    start_time: f32,
    direction: Vec2,
}

impl Trail {
    fn new(hull: Hull, time: f32) -> Self {
        Self {
            hull,
            time,
            start: hull.center(),
            start_time: time,
            direction: Vec2::ZERO,
        }
    }

    fn head(&self) -> Option<WaterEvent> {
        self.hull
            .segment(self.start, self.hull.center(), self.time - self.start_time, self.time)
    }

    fn advance(&mut self, hull: Hull, time: f32, events: &mut Vec<WaterEvent>) {
        let dt = time - self.time;
        if dt == 0.0 {
            return;
        }
        let root_delta = hull.root - self.hull.root;
        let previous = self.hull.center();
        let current = hull.center();
        let delta = current - previous;
        let travel = delta.length();
        // A parcel/region level change, teleport, stale frame or selection
        // change must never connect two unrelated waterlines. Check the root
        // independently: rolling in place or moving a child cannot tow a wake.
        if !(0.0..=0.35).contains(&dt)
            || (hull.level - self.hull.level).abs() > 0.05
            || root_delta.length() > (30.0 * dt).min(6.0)
            || travel > (30.0 * dt).min(6.0)
        {
            events.extend(self.head());
            *self = Self::new(hull, time);
            return;
        }
        if root_delta.length_squared() < (0.35 * dt).powi(2) || travel < 0.35 * dt {
            events.extend(self.head());
            *self = Self::new(hull, time);
            return;
        }
        let direction = delta / travel;
        if self.direction != Vec2::ZERO && direction.dot(self.direction) < 0.80 {
            events.extend(self.head());
            self.start = previous;
            self.start_time = self.time;
        }
        // Interpolate segment endpoints on a time lattice. A slow render
        // frame can span more than one, without changing total path length.
        let period = (2.0 * dt / travel).clamp(0.075, 0.20);
        while self.start_time + period <= time {
            let birth = self.start_time + period;
            // At large f32 clock values adding a period may cease to advance.
            if birth <= self.start_time {
                break;
            }
            let t = ((birth - self.time) / dt).clamp(0.0, 1.0);
            let end = previous + t * delta;
            if let Some(segment) = hull.segment(self.start, end, birth - self.start_time, birth) {
                events.push(segment);
            }
            self.start = end;
            self.start_time = birth;
        }
        self.hull = hull;
        self.time = time;
        self.direction = direction;
    }
}

#[derive(Default)]
pub(super) struct Hulls {
    history: BTreeMap<Uuid, Trail>,
}

impl Hulls {
    pub(super) fn sample(&mut self, id: Uuid, hull: Hull, time: f32, events: &mut Vec<WaterEvent>) {
        if !time.is_finite() || !hull.valid() {
            if let Some(trail) = self.history.remove(&id) {
                events.extend(trail.head());
            }
            return;
        }
        match self.history.entry(id) {
            std::collections::btree_map::Entry::Occupied(mut slot) => slot.get_mut().advance(hull, time, events),
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert(Trail::new(hull, time));
            }
        }
    }

    /// Historical intervals are immutable. Render the distance since each
    /// last interval as a replaceable head, once per frame. Only advance(),
    /// finish() and contact loss can transfer that distance into history.
    pub(super) fn snapshot(&self, history: &[WaterEvent]) -> Vec<WaterEvent> {
        let mut frame = Vec::with_capacity(history.len() + self.history.len());
        frame.extend_from_slice(history);
        frame.extend(self.history.values().filter_map(Trail::head));
        frame
    }

    pub(super) fn finish(&mut self, time: f32, events: &mut Vec<WaterEvent>) {
        // Removing a boat from view, disabling interaction, or lifting it out
        // of the water ends its emitter. Existing world-space segments fade.
        self.history.retain(|_, trail| {
            if trail.time == time {
                return true;
            }
            events.extend(trail.head());
            false
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hull(p: Vec2, heading: f32) -> Hull {
        let rot = Quat::from_rotation_z(heading);
        let center = p.extend(20.0);
        let mut h = Hull::new(center, rot, 20.0);
        h.add_part(center, rot, Vec3::new(3.0, 1.0, 0.6), 20.0);
        h
    }

    #[test]
    fn one_hull_emits_a_frame_rate_independent_path_and_stops_at_rest() {
        for hz in [15, 30, 60, 144] {
            let mut boats = Hulls::default();
            let mut events = Vec::new();
            for i in 0..=4 * hz {
                let t = i as f32 / hz as f32;
                boats.sample(Uuid::nil(), hull(Vec2::X * (4.0 * t.min(3.0)), 0.0), t, &mut events);
                boats.finish(t, &mut events);
            }
            let length: f32 = events.iter().map(|e| e.params[3]).sum();
            assert!((length - 12.0).abs() < 0.015, "hz={hz} length={length}");
            assert!(events.iter().all(|e| (e.motion[0] - 4.0).abs() < 0.003 && e.position[3] <= 3.001));
            assert!(
                events
                    .iter()
                    .all(|e| (e.params[0] - 1.0).abs() < 0.001 && (e.motion[2] - 3.0).abs() < 0.001 && e.motion[3] > 0.10)
            );
        }
    }

    #[test]
    fn draw_snapshot_reaches_the_hull_through_commits_turns_and_stops() {
        for hz in [15, 60, 144, 240] {
            let mut boats = Hulls::default();
            let mut history = Vec::new();
            let turn = hz / 2;
            let stop = hz + hz / 3;
            for i in 0..=stop + hz {
                let t = i as f32 / hz as f32;
                let x = i.min(turn) as f32 * 3.0 / hz as f32;
                let y = (i.min(stop) - i.min(turn)) as f32 * 3.0 / hz as f32;
                let p = Vec2::new(x, y);
                let heading = if i > turn { std::f32::consts::FRAC_PI_2 } else { 0.0 };
                boats.sample(Uuid::nil(), hull(p, heading), t, &mut history);
                boats.finish(t, &mut history);
                let frame = boats.snapshot(&history);
                let distance: f32 = frame.iter().map(|e| e.params[3]).sum();
                assert!((distance - x - y).abs() < 0.0002, "hz={hz} frame={i} drawn={distance}");
                assert!(frame.len() <= history.len() + 1);
                if i > 0 {
                    let tip = frame.last().unwrap();
                    assert!(p.distance(Vec2::new(tip.position[0], tip.position[1])) < 0.0002);
                    assert!((tip.position[3] - i.min(stop) as f32 / hz as f32).abs() < 0.0001);
                }
                if i > stop {
                    assert_eq!(frame.len(), history.len(), "stationary hull must not refresh a head");
                }
            }
        }
    }

    #[test]
    fn losing_contact_seals_the_last_visible_head_once_and_never_bridges_a_gap() {
        for end in ["disappeared", "invalid", "teleport", "stale"] {
            let mut boats = Hulls::default();
            let mut history = Vec::new();
            let id = Uuid::nil();
            boats.sample(id, hull(Vec2::ZERO, 0.0), 0.0, &mut history);
            boats.sample(id, hull(Vec2::X * 0.3, 0.0), 0.1, &mut history);
            let old = boats.snapshot(&history);
            assert!(history.is_empty());
            assert_eq!(old.len(), 1);
            match end {
                "disappeared" => boats.finish(0.15, &mut history),
                "invalid" => boats.sample(id, Hull::new(Vec3::ZERO, Quat::IDENTITY, 20.0), 0.15, &mut history),
                "teleport" => boats.sample(id, hull(Vec2::splat(40.0), 0.0), 0.15, &mut history),
                _ => boats.sample(id, hull(Vec2::X * 0.6, 0.0), 0.6, &mut history),
            }
            boats.finish(0.7, &mut history);
            boats.sample(id, hull(Vec2::splat(30.0), 0.0), 0.8, &mut history);
            let final_frame = boats.snapshot(&history);
            assert_eq!(history.len(), 1, "{end}");
            assert_eq!(final_frame.len(), 1, "{end}");
            assert_eq!(final_frame[0].position, old[0].position, "{end}");
            assert_eq!(final_frame[0].motion, old[0].motion, "{end}");
            assert_eq!(final_frame[0].params, old[0].params, "{end}");
        }
    }

    #[test]
    fn rebase_preserves_visible_history_and_drops_it_after_distant_teleports() {
        let h = hull(Vec2::new(254., 20.), 0.);
        let e = h.segment(Vec2::new(254., 20.), Vec2::new(255., 20.), 0.25, 2.).unwrap();
        let mut events = vec![e];
        let origin = (25_600_256, 25_600_512);
        let adjacent = (25_600_512, 25_600_512);
        rebase(&mut events, origin, adjacent, Vec2::new(1., 20.), 80., 2.5);
        assert_eq!(events[0].position, [-1., 20., 20., 2.]);
        assert_eq!(events[0].motion, e.motion);
        rebase(&mut events, adjacent, (400_000, 500_000), Vec2::ZERO, 80., 2.6);
        assert!(events.is_empty());
    }

    #[test]
    fn old_track_survives_turn_and_reentry_never_bridges_a_gap() {
        let mut boats = Hulls::default();
        let mut events = Vec::new();
        for i in 0..=20 {
            let t = i as f32 * 0.1;
            let pos = Vec2::new(3.0 * t.min(1.0), 3.0 * (t - 1.0).max(0.0));
            boats.sample(
                Uuid::nil(),
                hull(pos, if i > 10 { std::f32::consts::FRAC_PI_2 } else { 0.0 }),
                t,
                &mut events,
            );
        }
        assert!(events.iter().any(|e| e.motion[0] > 2.9 && e.motion[1].abs() < 0.001));
        assert!(events.iter().any(|e| e.motion[1] > 2.9 && e.motion[0].abs() < 0.001));
        assert!(events.iter().all(|e| e.position[0] <= 3.001 && e.position[1] <= 3.001));
        let historical = boats.snapshot(&events).len();
        boats.finish(2.05, &mut events);
        boats.sample(Uuid::nil(), hull(Vec2::splat(60.0), 0.0), 2.1, &mut events);
        boats.sample(Uuid::nil(), hull(Vec2::splat(100.0), 0.0), 2.2, &mut events);
        boats.sample(Uuid::nil(), hull(Vec2::splat(100.0), 0.0), 2.3, &mut events);
        assert_eq!(events.len(), historical);
    }

    #[test]
    fn clipped_waterline_combines_linked_pieces_and_rejects_dry_submerged_or_small_objects() {
        let mut h = Hull::new(Vec3::ZERO, Quat::IDENTITY, 20.0);
        for z in [24.0, 16.0] {
            h.add_part(Vec3::new(0.0, 0.0, z), Quat::IDENTITY, Vec3::new(3.0, 1.0, 0.5), 20.0);
        }
        assert!(!h.valid());
        h.add_part(Vec3::new(0.0, 0.0, 20.0), Quat::IDENTITY, Vec3::splat(0.2), 20.0);
        assert!(!h.valid());
        h.add_part(
            Vec3::new(0.0, 0.0, 20.0),
            Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
            Vec3::new(10.0, 0.15, 0.15),
            20.0,
        );
        assert!(!h.valid(), "a mast's vertical length cannot become its waterline length");
        for y in [-1.0, 1.0] {
            h.add_part(Vec3::new(0.0, y, 20.0), Quat::IDENTITY, Vec3::new(4.0, 0.30, 0.5), 20.0);
        }
        assert!(h.valid());
        let e = h.segment(Vec2::ZERO, Vec2::X, 0.2, 0.2).unwrap();
        assert!((e.params[0] - 1.3).abs() < 0.001 && (e.motion[2] - 4.0).abs() < 0.001);
    }
}

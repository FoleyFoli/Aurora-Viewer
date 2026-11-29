//! A boat leaves a sequence of short swept waterline segments. Each segment
//! keeps the position and direction it had at emission, including through turns.

use aurora_render::WaterEvent;
use glam::{Quat, Vec2, Vec3};
use std::collections::BTreeMap;
use uuid::Uuid;

pub(super) const KIND: f32 = 9.0;
pub(super) const LIFETIME: f32 = 7.0;
pub(super) const BREAKER: f32 = 10.0;
pub(super) const LANDING: f32 = 11.0;
const LANDING_LIFE: f32 = 0.85;
// The GPU waits past half an interval before launching from its frozen midpoint.
const LANDING_INTERVAL: f32 = 0.115;
const DIAGONALS: [Vec2; 4] = [Vec2::new(1., 1.), Vec2::new(-1., 1.), Vec2::new(-1., -1.), Vec2::new(1., -1.)];

fn ramp(x: f32, low: f32, high: f32) -> f32 {
    let t = ((x - low) / (high - low)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Keep the old water's disturbed surface in the same global metres while
/// crossing to an adjacent simulator. The new region starts fresh emitters.
pub(super) fn rebase(events: &mut Vec<WaterEvent>, old: (u32, u32), new: (u32, u32), eye: Vec2, range: f32, time: f32) {
    let offset = Vec2::new(
        (i64::from(old.0) - i64::from(new.0)) as f32,
        (i64::from(old.1) - i64::from(new.1)) as f32,
    );
    events.retain_mut(|event| {
        let life = match event.params[1] {
            KIND => LIFETIME,
            LANDING => LANDING_LIFE,
            _ => return false,
        };
        if !(0.0..life).contains(&(time - event.position[3])) {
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
    // Four more support planes bound the oblique sections of the actual
    // waterline cuts. Never use the span of a whole tilted linkset.
    diagonal: [f32; 4],
    bottom: Vec3,
    bottom_normal: Vec3,
    bottom_area: f32,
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
            diagonal: [f32::NEG_INFINITY; 4],
            bottom: root,
            bottom_normal: Vec3::Z,
            bottom_area: 0.0,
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
        // The broadest participating solid supplies a local chine-plane proxy.
        // Select its upward-facing box face in world space; many linksets use
        // a rotated child or a nonstandard root axis.
        let mut face = 0;
        for i in 1..3 {
            if axes[i].normalize_or_zero().z.abs() > axes[face].normalize_or_zero().z.abs() {
                face = i;
            }
        }
        let area = axes[(face + 1) % 3].truncate().perp_dot(axes[(face + 2) % 3].truncate()).abs();
        if area > self.bottom_area {
            let upward = axes[face] * axes[face].z.signum();
            self.bottom_area = area;
            self.bottom = center - 0.65 * upward;
            self.bottom_normal = upward.normalize_or(Vec3::Z);
        }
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
                    for (bound, n) in self.diagonal.iter_mut().zip(DIAGONALS) {
                        *bound = bound.max(local.dot(n));
                    }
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

    fn local_dir(self, world: Vec2) -> Vec2 {
        Vec2::new(world.dot(self.axis), world.dot(self.axis.perp()))
    }

    // Intersect a transverse probe with the eight waterline support planes.
    // A single broad mesh supplies only its bounding box, so inset the root
    // slightly. Actual narrow/tapering sections limit the root independently.
    fn side_root(self, course: Vec2, length: f32, beam: f32, side: f32) -> Option<Vec2> {
        let along = self.local_dir(course);
        let out = along.perp() * side;
        let center = (self.lo + self.hi) * 0.5;
        let station = center + 0.42 * length * along;
        let mut extent = beam;
        let mut near = 0.0_f32;
        for (n, bound) in [
            (Vec2::X, self.hi.x),
            (-Vec2::X, -self.lo.x),
            (Vec2::Y, self.hi.y),
            (-Vec2::Y, -self.lo.y),
            (DIAGONALS[0], self.diagonal[0]),
            (DIAGONALS[1], self.diagonal[1]),
            (DIAGONALS[2], self.diagonal[2]),
            (DIAGONALS[3], self.diagonal[3]),
        ] {
            let d = out.dot(n);
            if d > 1e-4 {
                extent = extent.min((bound - station.dot(n)) / d);
            } else if d < -1e-4 {
                near = near.max((bound - station.dot(n)) / d);
            } else if station.dot(n) > bound + 0.001 {
                return None;
            }
        }
        if extent - near < 0.08 {
            return None;
        }
        Some(self.center() + 0.42 * length * course + (near + 0.91 * (extent - near)) * (side * course.perp()))
    }

    fn probe_height(self, xy: Vec2) -> f32 {
        self.bottom.z - (xy - self.bottom.truncate()).dot(self.bottom_normal.truncate()) / self.bottom_normal.z.max(0.5)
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
    velocity: Vec2,
    // Remember the inferred bow through a stop; no grid protocol identifies
    // a boat's bow or even its class. Reverse speed cannot launch bow spray.
    bow: Vec2,
    breaker: Breaking,
}

#[derive(Clone, Copy, Default)]
struct Breaking {
    current: [Option<WaterEvent>; 2],
    anchor: [Option<WaterEvent>; 2],
    target: [f32; 2],
    strength: [f32; 2],
    depth: [f32; 2],
    surface_offset: [f32; 2],
    // Distances in the moving boat's forward/outboard frame. Never retain
    // a ray hit in region space between the relatively infrequent queries.
    mesh: [Option<MeshSection>; 2],
    last_probe: Option<f32>,
    last_update: Option<f32>,
}

/// A dry section is known to have no wet flank at this station. This is
/// different from missing resident triangles or an exhausted ray budget.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum SectionHit {
    Unavailable,
    Dry,
    Width(f32),
}

#[derive(Clone, Copy)]
struct MeshSection {
    center_width: f32,
    // Relative to the measured center, at -span and +span along the course.
    end_offsets: [Option<f32>; 2],
}

impl MeshSection {
    fn sample(
        id: Uuid,
        station: Vec2,
        forward: Vec2,
        outward: Vec2,
        beam: f32,
        span: f32,
        base_level: f32,
        center_level: f32,
        surface: &mut impl FnMut(Vec2, f32) -> f32,
        section: &mut impl FnMut(Uuid, Vec2, Vec2, f32, f32) -> SectionHit,
    ) -> Option<Self> {
        let mut hit = |p: Vec2, z: f32| {
            if !z.is_finite() {
                return SectionHit::Unavailable;
            }
            match section(id, p, outward, z, beam) {
                SectionHit::Width(w) if !w.is_finite() || w < 0.0 || w > 1.35 * beam + 0.10 => SectionHit::Unavailable,
                SectionHit::Width(w) if w < 0.04 => SectionHit::Dry,
                other => other,
            }
        };
        let SectionHit::Width(center_width) = hit(station, center_level) else {
            return None;
        };
        let mut end_offsets = [None; 2];
        for (offset, along) in end_offsets.iter_mut().zip([-span, span]) {
            let end = station + along * forward;
            let level = surface(end + center_width * outward, base_level);
            match hit(end, level) {
                // Keep a measured wet center on a heeling boat even when the
                // chine rises clear of the water at an end. The sheet finishes
                // at the last measured wet station instead of bridging air.
                SectionHit::Dry => (),
                SectionHit::Width(w) if (w - center_width).abs() <= 2.0 * span + 0.10 => *offset = Some(w - center_width),
                // An incomplete query cannot prove that the section is dry.
                // A large transverse jump may come from a detached float.
                _ => return None,
            }
        }
        Some(Self { center_width, end_offsets })
    }

    fn wet_ends(self) -> [bool; 2] {
        self.end_offsets.map(|offset| offset.is_some())
    }

    fn gpu_shape(self) -> f32 {
        // Store one exact integer in binary32. The GPU sign-extends each
        // twelve-bit field separately. Zero means no mesh section; one is
        // a measured straight section, including a corrected center.
        // Reserve the most-negative code for a confirmed dry half-span.
        let [aft, fore] = self.end_offsets.map(|offset| {
            let steps = offset.map_or(-2048, |m| (m / 0.004).round().clamp(-2047.0, 2047.0) as i32);
            (steps as u32) & 0xfff
        });
        (1 + (aft | (fore << 12))) as f32
    }
}

impl Trail {
    fn new(hull: Hull, time: f32) -> Self {
        Self {
            hull,
            time,
            start: hull.center(),
            start_time: time,
            direction: Vec2::ZERO,
            velocity: Vec2::ZERO,
            bow: Vec2::ZERO,
            breaker: Breaking::default(),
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
            let bow = self.bow;
            *self = Self::new(hull, time);
            self.bow = bow;
            return;
        }
        let direction = delta / travel;
        if self.direction != Vec2::ZERO && direction.dot(self.direction) < 0.80 {
            self.breaker = Default::default();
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
        self.velocity = if self.direction.dot(direction) < 0.80 {
            delta / dt
        } else {
            self.velocity.lerp(delta / dt, 1.0 - (-dt / 0.09).exp())
        };
        let course = hull.local_dir(direction);
        if self.bow == Vec2::ZERO && self.velocity.length_squared() > 1.0 {
            let half = hull.half();
            let axis = if half.x >= half.y { Vec2::X } else { Vec2::Y };
            if axis.dot(course).abs() > 0.70 {
                self.bow = axis * axis.dot(course).signum();
            }
        }
        self.hull = hull;
        self.time = time;
        self.direction = direction;
    }
}

// When a sheet lands, keep its air in the water at that world position.
// A midpoint and integrated length let the stamp shader reconstruct continuous
// deposition without duplicating the endpoint every viewer frame.
fn landing(a: WaterEvent, b: WaterEvent) -> Option<WaterEvent> {
    let point = |e: WaterEvent| {
        let v = Vec2::from_array([e.motion[0], e.motion[1]]).normalize_or_zero();
        let reach = (0.48 * e.params[0]).clamp(0.16, 0.80) * (0.45 + 0.55 * e.motion[3]);
        Vec2::from_array([e.position[0], e.position[1]]) + reach * (v.perp() * e.motion[2] - 0.50 * v)
    };
    let start = point(a);
    let end = point(b);
    let length = end.distance(start);
    let dt = b.position[3] - a.position[3];
    if !(0.0..=0.35).contains(&dt) || dt <= 0.0 || length < 0.0001 || length > 30.0 * dt + 0.30 {
        return None;
    }
    let center = (start + end) * 0.5;
    let velocity = (end - start) / dt;
    Some(WaterEvent {
        position: [
            center.x,
            center.y,
            (a.position[2] + b.position[2]) * 0.5,
            (a.position[3] + b.position[3]) * 0.5,
        ],
        motion: [velocity.x, velocity.y, b.motion[2], (a.motion[3] + b.motion[3]) * 0.5],
        params: [b.params[0], LANDING, b.params[2], length],
    })
}

impl Breaking {
    fn pending(self) -> impl Iterator<Item = WaterEvent> {
        self.anchor.into_iter().zip(self.current).filter_map(|(a, b)| landing(a?, b?))
    }
}

#[derive(Default)]
pub(super) struct Hulls {
    history: BTreeMap<Uuid, Trail>,
    landed: Vec<WaterEvent>,
}

impl Hulls {
    pub(super) fn has_translating_wake(&self, id: Uuid) -> bool {
        self.history.get(&id).is_some_and(|t| t.velocity.length_squared() >= 0.35 * 0.35)
    }

    pub(super) fn sample(&mut self, id: Uuid, hull: Hull, time: f32, events: &mut Vec<WaterEvent>) {
        if !time.is_finite() || !hull.valid() {
            if let Some(trail) = self.history.remove(&id) {
                events.extend(trail.head());
                self.landed.extend(trail.breaker.pending());
            }
            return;
        }
        match self.history.entry(id) {
            std::collections::btree_map::Entry::Occupied(mut slot) => {
                let trail = slot.get_mut();
                let previous = trail.breaker;
                trail.advance(hull, time, events);
                if previous.last_update.is_some() && trail.breaker.last_update.is_none() {
                    self.landed.extend(previous.pending());
                }
            }
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert(Trail::new(hull, time));
            }
        }
    }

    /// The nearest moving waterlines receive two independent, temporally
    /// filtered contact samples. Height queries use the viewer's CPU macro-wave
    /// approximation at 10 Hz, never a per-frame GPU readback.
    #[allow(dead_code)] // Baseline for the offline courses and bounding-box fixtures.
    pub(super) fn update_breakers(&mut self, time: f32, eye: Vec2, range: f32, surface: impl FnMut(Vec2, f32) -> f32) {
        self.update_breakers_with_mesh(time, eye, range, surface, |_, _, _, _, _| SectionHit::Unavailable);
    }

    pub(super) fn update_breakers_with_mesh(
        &mut self,
        time: f32,
        eye: Vec2,
        range: f32,
        mut surface: impl FnMut(Vec2, f32) -> f32,
        mut section: impl FnMut(Uuid, Vec2, Vec2, f32, f32) -> SectionHit,
    ) {
        self.landed.retain(|e| (0.0..LANDING_LIFE).contains(&(time - e.position[3])));
        let mut active: Vec<_> = self
            .history
            .iter_mut()
            .filter_map(|(id, trail)| {
                let dist = eye.distance_squared(trail.hull.center());
                if trail.velocity.length_squared() < 0.8 * 0.8 || dist >= range * range {
                    self.landed.extend(trail.breaker.pending());
                    trail.breaker = Default::default();
                    return None;
                }
                Some((dist, *id, trail))
            })
            .collect();
        active.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (index, (dist, id, trail)) in active.into_iter().enumerate() {
            if index >= 6 {
                self.landed.extend(trail.breaker.pending());
                trail.breaker = Default::default();
                continue;
            }
            let speed = trail.velocity.length();
            let direction = trail.velocity / speed;
            let course = trail.hull.local_dir(direction);
            let shape = trail.hull.half();
            let length = shape.dot(course.abs()).clamp(0.6, 18.0);
            let beam = shape.dot(Vec2::new(course.y.abs(), course.x.abs())).clamp(0.35, 7.0);
            let drive = ramp(speed, 0.8, 3.5)
                * ramp(speed / (9.81 * 2.0 * length).sqrt(), 0.18, 0.88)
                * ramp(course.dot(trail.bow), 0.35, 0.82)
                * (1.0 - ramp(dist.sqrt(), range * 0.78, range));
            let b = &mut trail.breaker;
            if drive <= 0.005 {
                self.landed.extend(b.pending());
                *b = Default::default();
                continue;
            }
            let dt = b.last_update.map_or(0.016, |prev| (time - prev).clamp(0.0, 0.35));
            let probe_dt = b.last_probe.map(|prev| time - prev);
            let sample = probe_dt.is_none_or(|d| d >= 0.099);
            for (i, side) in [1.0, -1.0].into_iter().enumerate() {
                let Some(fallback_root) = trail.hull.side_root(direction, length, beam, side) else {
                    if let (Some(a), Some(c)) = (b.anchor[i], b.current[i]) {
                        self.landed.extend(landing(a, c));
                    }
                    b.current[i] = None;
                    b.anchor[i] = None;
                    b.strength[i] = 0.0;
                    b.mesh[i] = None;
                    continue;
                };
                let outward = side * direction.perp();
                let station = trail.hull.center() + 0.42 * length * direction;
                if sample {
                    let level = trail.hull.level;
                    let previous_root = b.mesh[i].map_or(fallback_root, |m| station + outward * m.center_width);
                    let mut surface_z = surface(previous_root, level);
                    let measured = if dist < 62.0 * 62.0 {
                        MeshSection::sample(
                            id,
                            station,
                            direction,
                            outward,
                            beam,
                            (0.28 * length).clamp(0.24, 1.6),
                            level,
                            surface_z,
                            &mut surface,
                            &mut section,
                        )
                    } else {
                        None
                    };
                    if b.mesh[i].map(MeshSection::wet_ends) != measured.map(MeshSection::wet_ends) {
                        // Resident mesh or immersion changes footprint class.
                        // Seal the old interval before seeding its replacement.
                        if let (Some(a), Some(c)) = (b.anchor[i].take(), b.current[i]) {
                            self.landed.extend(landing(a, c));
                        }
                    }
                    b.mesh[i] = measured;
                    let root = measured.map_or(fallback_root, |m| station + outward * m.center_width);
                    if root.distance_squared(previous_root) > 0.02 * 0.02 {
                        surface_z = surface(root, level);
                    }
                    let surface = surface_z;
                    let depth = surface - trail.hull.probe_height(root);
                    b.surface_offset[i] = if surface.is_finite() { surface - trail.hull.level } else { 0.0 };
                    let entry = probe_dt.map_or(0.0, |d| ((depth - b.depth[i]) / d.max(0.04)).clamp(-2.0, 2.0));
                    let wet = ramp(depth, -0.035 * beam, 0.42 * beam);
                    b.target[i] = if depth.is_finite() {
                        wet * (0.82 + 0.18 * (entry / (9.81 * beam).sqrt()).clamp(-1.0, 1.0))
                    } else {
                        0.0
                    };
                    b.depth[i] = if depth.is_finite() { depth } else { 0.0 };
                }
                let prior = b.strength[i];
                let strength = prior + (drive * b.target[i] - prior) * (1.0 - (-dt / 0.085).exp());
                b.strength[i] = strength;
                if strength < 0.005 {
                    if let (Some(a), Some(c)) = (b.anchor[i], b.current[i]) {
                        self.landed.extend(landing(a, c));
                    }
                    b.current[i] = None;
                    b.anchor[i] = None;
                    continue;
                }
                let root = b.mesh[i].map_or(fallback_root, |m| station + outward * m.center_width);
                let target_level = trail.hull.level + b.surface_offset[i];
                let level = b.current[i].map_or(target_level, |e| {
                    e.position[2] + (target_level - e.position[2]) * (1.0 - (-dt / 0.065).exp())
                });
                let event = WaterEvent {
                    position: [root.x, root.y, level, time],
                    motion: [trail.velocity.x, trail.velocity.y, side, strength],
                    params: [beam, BREAKER, trail.hull.level, length],
                };
                b.current[i] = Some(event);
                let anchor = b.anchor[i].get_or_insert(event);
                if time - anchor.position[3] >= LANDING_INTERVAL {
                    self.landed.extend(landing(*anchor, event));
                    *anchor = event;
                }
            }
            b.last_update = Some(time);
            if sample {
                b.last_probe = Some(time);
            }
        }
    }

    /// Moving contact roots cannot cross the region boundary, but foam that
    /// already landed keeps its global position across an adjacent crossing.
    pub(super) fn rebase_landings(&self, old: (u32, u32), new: (u32, u32), eye: Vec2, range: f32, time: f32) -> Self {
        let mut landed = self.contacts();
        rebase(&mut landed, old, new, eye, range, time);
        Self {
            landed,
            ..Default::default()
        }
    }

    pub(super) fn clear_breakers(&mut self) {
        self.landed.clear();
        for t in self.history.values_mut() {
            t.breaker = Default::default();
        }
    }

    pub(super) fn contacts(&self) -> Vec<WaterEvent> {
        let mut contacts = self.landed.clone();
        contacts.extend(self.history.values().flat_map(|t| t.breaker.pending()));
        // Live sheets have priority when the frame event pool is saturated.
        for trail in self.history.values() {
            for (event, section) in trail.breaker.current.into_iter().zip(trail.breaker.mesh) {
                if let Some(mut event) = event {
                    // Only the live GPU record reuses Z. The internal anchor
                    // and current record retain true height for future drops.
                    event.position[2] = section.map_or(0.0, MeshSection::gpu_shape);
                    contacts.push(event);
                }
            }
        }
        contacts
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
            self.landed.extend(trail.breaker.pending());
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
    fn break_faces_follow_local_roll_and_release_their_landing_trail() {
        fn sample(roll: f32, wave: impl Fn(Vec2) -> f32) -> (Hulls, Vec<WaterEvent>) {
            let mut hulls = Hulls::default();
            let mut events = Vec::new();
            for i in 0..=60 {
                let t = i as f32 / 60.;
                let root = Vec3::new(9.0 * t, 0.0, 19.86);
                let tilt = Quat::from_rotation_x(roll);
                let mut h = Hull::new(root, tilt, 20.0);
                h.add_part(root, tilt, Vec3::new(3.0, 1.1, 0.35), 20.0);
                hulls.sample(Uuid::nil(), h, t, &mut events);
                hulls.finish(t, &mut events);
                hulls.update_breakers(t, root.truncate(), 80., |p, level| level + wave(p));
            }
            (hulls, events)
        }
        let strengths = |h: &Hulls| {
            let current: Vec<_> = h.contacts().into_iter().filter(|e| e.params[1] == BREAKER).collect();
            assert_eq!(current.len(), 2);
            assert!(current[0].motion[2] > 0. && current[1].motion[2] < 0.);
            [current[0].motion[3], current[1].motion[3]]
        };
        let (flat, _) = sample(0., |_| 0.);
        let symmetric = strengths(&flat);
        assert!((symmetric[0] - symmetric[1]).abs() < 1e-5 && symmetric[0] > 0.45);
        let (rolled, _) = sample(0.22, |_| 0.);
        let heel = strengths(&rolled);
        assert!(heel[1] > heel[0] + 0.15, "heel changes immersion: {heel:?}");
        let (mut waves, mut events) = sample(0., |p| (0.17 * p.y).clamp(-0.2, 0.2));
        let swell = strengths(&waves);
        assert!(swell[0] > swell[1] + 0.15, "query both sides: {swell:?}");
        let last = waves.contacts().into_iter().filter(|e| e.params[1] == LANDING).count();
        waves.finish(1.02, &mut events);
        assert_eq!(waves.contacts().len(), last);
        waves.update_breakers(2.0, Vec2::ZERO, 80., |_, level| level);
        assert!(waves.contacts().is_empty(), "deposited air must expire after contact loss");
    }

    #[test]
    fn mesh_breakers_follow_each_moving_flank_and_keep_world_height_for_spray() {
        let mut hulls = Hulls::default();
        let mut history = Vec::new();
        let heading = 0.73_f32;
        let forward = Vec2::from_angle(heading);
        let mut queries = 0;
        let mut probe_frames = Vec::new();
        for i in 0..61 {
            let t = i as f32 / 60.0;
            let center = t * 7.0 * forward;
            hulls.sample(Uuid::nil(), hull(center, heading), t, &mut history);
            hulls.finish(t, &mut history);
            let before = queries;
            hulls.update_breakers_with_mesh(
                t,
                center,
                80.0,
                |_, level| level + 0.13,
                |id, station, outward, z, beam| {
                    assert_eq!(id, Uuid::nil());
                    assert!((z - 20.13).abs() < 1e-4 && (beam - 1.0).abs() < 1e-4);
                    let along = (station - center).dot(forward) - 0.42 * 3.0;
                    let side = outward.dot(forward.perp());
                    assert!((side.abs() - 1.0).abs() < 1e-4);
                    queries += 1;
                    SectionHit::Width(0.70 - 0.10 * side - 0.20 * along - 0.08 * along * along)
                },
            );
            if queries != before {
                assert_eq!(queries - before, 6);
                probe_frames.push(i);
            }
            let contacts = hulls.contacts();
            let live: Vec<_> = contacts.iter().filter(|e| e.params[1] == BREAKER).collect();
            if i < 8 {
                continue;
            }
            assert_eq!(live.len(), 2);
            for e in live {
                let local = Vec2::new(e.position[0], e.position[1]) - center;
                let sign = e.motion[2];
                assert!(
                    (local.dot(forward) - 1.26).abs() < 2e-4,
                    "roots must move on every frame between probes"
                );
                assert!((local.dot(forward.perp()) * sign - (0.70 - 0.10 * sign)).abs() < 2e-4);
                let packed = e.position[2] as u32 - 1;
                let unpack = |v: u32| ((v << 20) as i32 >> 20) as f32 * 0.004;
                let aft = unpack(packed);
                let fore = unpack(packed >> 12);
                for (measured, along) in [(aft, -0.84), (fore, 0.84)] {
                    let expected = -0.20 * along - 0.08 * along * along;
                    assert!((measured - expected).abs() <= 0.0021);
                }
            }
            if i >= 15 {
                let drops: Vec<_> = contacts.iter().filter(|e| e.params[1] == LANDING).collect();
                assert!(!drops.is_empty());
                assert!(drops.iter().all(|e| (e.position[2] - 20.13).abs() < 1e-4));
            }
        }
        assert!((9..=11).contains(&probe_frames.len()));
        assert!(probe_frames.windows(2).all(|w| w[1] - w[0] >= 6));
        let straight = MeshSection {
            center_width: 0.44,
            end_offsets: [Some(0.0); 2],
        };
        assert_eq!(straight.gpu_shape(), 1.0);
        let upper = MeshSection {
            center_width: 0.44,
            end_offsets: [Some(-0.004); 2],
        };
        assert_eq!(upper.gpu_shape(), 16_777_216.0);
    }

    #[test]
    fn dry_half_spans_keep_the_measured_center_and_never_bridge_a_change_of_footprint() {
        let mut boats = Hulls::default();
        let mut history = Vec::new();
        let mut seen = [false; 4];
        for frame in 0..=90 {
            let time = frame as f32 / 60.0;
            let center = time * 7.0 * Vec2::X;
            boats.sample(Uuid::nil(), hull(center, 0.0), time, &mut history);
            let phase = (frame / 18).min(3) as usize;
            let width = if phase.is_multiple_of(2) { 0.35 } else { 0.80 };
            boats.update_breakers_with_mesh(
                time,
                center,
                80.0,
                |_, l| l,
                |_, at, _, _, _| {
                    let along = at.x - center.x - 1.26;
                    if along < -0.4 && phase & 1 != 0 {
                        SectionHit::Dry
                    } else if along > 0.4 && phase & 2 != 0 {
                        SectionHit::Width(0.022)
                    } else {
                        SectionHit::Width(width - 0.12 * along)
                    }
                },
            );
            if frame < 8 {
                continue;
            }
            for event in boats.contacts() {
                if event.params[1] == LANDING {
                    // When the port/starboard footprints jump laterally the
                    // old landing interval must not span into the new one.
                    assert!(event.motion[1].abs() < 2.0, "lateral bridge at frame {frame}: {event:?}");
                    assert!((event.position[2] - 20.0).abs() < 1e-5);
                } else if frame % 18 >= 7 {
                    let packed = event.position[2] as u32 - 1;
                    let halves = [packed & 0xfff, (packed >> 12) & 0xfff];
                    assert_eq!(halves[0] == 0x800, phase & 1 != 0);
                    assert_eq!(halves[1] == 0x800, phase & 2 != 0);
                    assert!((event.position[1].abs() - width).abs() < 1e-4);
                    seen[phase] = true;
                }
            }
        }
        assert!(seen.into_iter().all(|observed| observed));
        let clamped = MeshSection {
            center_width: 1.0,
            end_offsets: [Some(-100.0), None],
        };
        let packed = clamped.gpu_shape() as u32 - 1;
        assert_eq!(packed & 0xfff, 0x801, "out-of-range width must not alias dry");
        assert_eq!(packed >> 12, 0x800);
    }

    #[test]
    fn incomplete_or_distant_mesh_sections_use_the_whole_bounds_fallback() {
        for variant in 0..4 {
            let mut legacy = Hulls::default();
            let mut probed = Hulls::default();
            let mut a = Vec::new();
            let mut b = Vec::new();
            let mut rays = 0;
            for i in 0..31 {
                let t = i as f32 / 60.0;
                let p = t * 8.0 * Vec2::X;
                let eye = if variant == 3 { p + Vec2::Y * 68.0 } else { p };
                legacy.sample(Uuid::nil(), hull(p, 0.0), t, &mut a);
                probed.sample(Uuid::nil(), hull(p, 0.0), t, &mut b);
                legacy.update_breakers(t, eye, 80.0, |_, l| l);
                probed.update_breakers_with_mesh(
                    t,
                    eye,
                    80.0,
                    |_, l| l,
                    |_, station, _, _, _| {
                        rays += 1;
                        if station.x - p.x > 1.6 {
                            match variant {
                                0 => SectionHit::Unavailable,
                                1 => SectionHit::Width(f32::NAN),
                                _ => SectionHit::Width(10.0),
                            }
                        } else {
                            SectionHit::Width(0.57)
                        }
                    },
                );
                let left = legacy.contacts();
                let right = probed.contacts();
                assert_eq!(left.len(), right.len());
                for (l, r) in left.iter().zip(right) {
                    assert_eq!((l.position, l.motion, l.params), (r.position, r.motion, r.params));
                    if r.params[1] == BREAKER {
                        assert_eq!(r.position[2], 0.0);
                    }
                }
            }
            assert_eq!(rays == 0, variant == 3);
            assert!(probed.contacts().iter().any(|e| e.params[1] == BREAKER));
        }
    }

    #[test]
    fn a_reversing_boat_or_teleport_never_tows_a_sheet_across_the_gap() {
        let mut hulls = Hulls::default();
        let mut events = Vec::new();
        let mut x = 0.0;
        for i in 0..120 {
            let t = i as f32 / 60.0;
            let dx = match i {
                0..=49 => 0.15,
                50..=65 => 0.0,
                66..=100 => -0.15,
                101 => 45.0,
                _ => 0.0,
            };
            x += dx;
            let p = Vec2::new(x, 0.0);
            hulls.sample(Uuid::nil(), hull(p, 0.), t, &mut events);
            hulls.finish(t, &mut events);
            hulls.update_breakers(t, p, 80.0, |_, l| l);
            if i > 50 {
                assert!(hulls.contacts().iter().all(|e| e.params[1] != BREAKER && e.params[3] < 3.5));
            }
        }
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

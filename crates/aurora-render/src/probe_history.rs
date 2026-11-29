//! The environment shared by the six faces and the history of filtered cubes.
use crate::types::{FrameParams, ProbeCapture, SkyParams, WaterParams};
use glam::Vec3;
use std::time::{Duration, Instant};

/// Freeze the EEP, waterline and curvature anchor. The face projection, draw
/// records, local lamps and their projector textures still belong to this frame.
#[derive(Clone, Copy)]
pub(crate) struct Environment {
    sky: SkyParams,
    water: WaterParams,
    sun_dir: Vec3,
    sun_visible: f32,
    sun_color: Vec3,
    sky_zenith: Vec3,
    sky_horizon: Vec3,
    ground_color: Vec3,
    fog_color: Vec3,
    fog_density: f32,
    exposure: f32,
    time: f32,
    shadows: bool,
    shadow_intensity: f32,
    water_height: f32,
    void_water_extent: f32,
    hide_water: bool,
    camera_pos: Vec3,
    curvature: Option<f32>,
}

impl Environment {
    pub(crate) fn of(f: &FrameParams) -> Self {
        Self {
            sky: f.sky,
            water: f.water,
            sun_dir: f.sun_dir,
            sun_visible: f.sun_visible,
            sun_color: f.sun_color,
            sky_zenith: f.sky_zenith,
            sky_horizon: f.sky_horizon,
            ground_color: f.ground_color,
            fog_color: f.fog_color,
            fog_density: f.fog_density,
            exposure: f.exposure,
            time: f.time,
            shadows: f.shadows,
            shadow_intensity: f.shadow_intensity,
            water_height: f.water_height,
            void_water_extent: f.void_water_extent,
            hide_water: f.hide_water,
            camera_pos: f.camera_pos,
            curvature: f.curvature,
        }
    }

    pub(crate) fn apply(self, f: &mut FrameParams) {
        f.sky = self.sky;
        f.water = self.water;
        f.sun_dir = self.sun_dir;
        f.sun_visible = self.sun_visible;
        f.sun_color = self.sun_color;
        f.sky_zenith = self.sky_zenith;
        f.sky_horizon = self.sky_horizon;
        f.ground_color = self.ground_color;
        f.fog_color = self.fog_color;
        f.fog_density = self.fog_density;
        f.exposure = self.exposure;
        f.time = self.time;
        f.shadows = self.shadows;
        f.shadow_intensity = self.shadow_intensity;
        f.water_height = self.water_height;
        f.void_water_extent = self.void_water_extent;
        f.hide_water = self.hide_water;
        f.camera_pos = self.camera_pos;
        f.curvature = self.curvature;
    }
}

/// The GPU has one scratch cube. Face zero replaces any unfinished capture.
/// Do not publish scratch faces left by another slot or by a dropped frame.
pub(crate) struct Series<E> {
    first: ProbeCapture,
    next: u32,
    environment: E,
}

impl<E: Clone> Series<E> {
    pub(crate) fn face(active: &mut Option<Self>, c: ProbeCapture, start: impl FnOnce() -> E) -> Option<(ProbeCapture, E)> {
        if c.face == 0 {
            *active = Some(Self {
                first: c,
                next: 0,
                environment: start(),
            });
        }
        let series = active.as_mut()?;
        if c.slot != series.first.slot
            || c.face != series.next
            || c.face > 5
            || c.finish != (c.face == 5)
            || c.resident != series.first.resident
        {
            *active = None;
            return None;
        }
        let result = (
            ProbeCapture {
                face: c.face,
                finish: c.finish,
                ..series.first
            },
            series.environment.clone(),
        );
        series.next += 1;
        if c.finish {
            *active = None;
        }
        Some(result)
    }
}

pub const HISTORY_CUBES: u32 = 4;
const FADE_TIME: Duration = Duration::from_millis(240);

/// Both textures use this same logical-to-physical mapping. A replacement
/// filters directly into a free physical cube. Its predecessor can therefore
/// be sampled through all roughness mips without a texture copy.
#[derive(Clone)]
pub(crate) struct History {
    region: Option<u64>,
    started: Option<Instant>,
    spare_count: u32,
    cubes: Vec<Cube>,
    free: Vec<u32>,
    fades: Vec<Fade>,
}

#[derive(Clone)]
struct Cube {
    physical: u32,
    ready: bool,
}

#[derive(Clone)]
struct Fade {
    slot: u32,
    previous: u32,
    pending: Option<u32>,
    start: Instant,
    duration: Duration,
}

impl History {
    pub(crate) fn new(logical: u32, physical: u32) -> Self {
        Self {
            region: None,
            started: None,
            spare_count: physical - logical,
            cubes: (0..logical).map(|physical| Cube { physical, ready: false }).collect(),
            free: (logical..physical).collect(),
            fades: Vec::with_capacity((physical - logical) as usize),
        }
    }

    /// The region handle identifies this frame's coordinate system. Even if
    /// face zero was skipped during a teleport, an old slot cannot reappear.
    pub(crate) fn rebase(&mut self, region: Option<u64>) -> bool {
        if self.region == region {
            return false;
        }
        self.region = region;
        self.started = None;
        for cube in &mut self.cubes {
            cube.ready = false;
        }
        for fade in self.fades.drain(..) {
            self.free.push(fade.previous);
            self.free.extend(fade.pending);
        }
        true
    }

    pub(crate) fn share(&mut self, source: &Self) {
        self.region = source.region;
        self.cubes.clone_from(&source.cubes);
        self.free.clone_from(&source.free);
        self.fades.clone_from(&source.fades);
    }

    pub(crate) fn begin_capture(&mut self, now: Instant) {
        self.started = Some(now);
    }

    pub(crate) fn advance(&mut self, now: Instant, enhanced: bool) {
        self.fades.retain_mut(|fade| {
            if enhanced && now.saturating_duration_since(fade.start) < fade.duration {
                return true;
            }
            self.free.push(fade.previous);
            let Some(next) = fade.pending.take() else { return false };
            let cube = &mut self.cubes[fade.slot as usize];
            fade.previous = std::mem::replace(&mut cube.physical, next);
            fade.start = now;
            if !enhanced {
                self.free.push(fade.previous);
            }
            enhanced
        });
    }

    pub(crate) fn forget(&mut self, slot: u32) {
        self.cubes[slot as usize].ready = false;
        if let Some(i) = self.fades.iter().position(|fade| fade.slot == slot) {
            let fade = self.fades.swap_remove(i);
            self.free.push(fade.previous);
            self.free.extend(fade.pending);
        }
    }

    pub(crate) fn ready(&self, slot: u32) -> bool {
        self.cubes.get(slot as usize).is_some_and(|cube| cube.ready)
    }

    /// Called after the frame's sampling metadata has been uploaded. The
    /// current frame still sees the completed predecessor while the new cube
    /// filters. The next frame can sample both. A device with no spare layers
    /// keeps the original direct publication.
    pub(crate) fn publish(&mut self, c: ProbeCapture, enhanced: bool, now: Instant) -> Option<u32> {
        // At high frame rates several cubes may complete in 240 ms. Keep a
        // normal run inside the available history budget with room for jitter.
        let duration = self.started.take().map_or(FADE_TIME, |start| {
            now.saturating_duration_since(start)
                .mul_f32(self.spare_count as f32 * 0.8)
                .clamp(Duration::from_millis(1), FADE_TIME)
        });
        let cube = &mut self.cubes[c.slot as usize];
        if c.resident && cube.ready && enhanced {
            if let Some(fade) = self.fades.iter_mut().find(|fade| fade.slot == c.slot) {
                // Keep both visible endpoints intact. Further recaptures
                // replace the queued result until this transition finishes.
                // With every spare occupied, keep the current pair, then the
                // scheduler's next recapture can supply the next generation.
                if fade.pending.is_none() {
                    fade.pending = self.free.pop();
                }
                return fade.pending;
            }
            if let Some(next) = self.free.pop() {
                let previous = std::mem::replace(&mut cube.physical, next);
                self.fades.push(Fade {
                    slot: c.slot,
                    previous,
                    pending: None,
                    start: now,
                    duration,
                });
            }
        }
        cube.ready = true;
        Some(cube.physical)
    }

    pub(crate) fn sample(&self, slot: u32, now: Instant) -> [u32; 4] {
        let current = self.cubes[slot as usize].physical;
        if let Some(fade) = self.fades.iter().find(|fade| fade.slot == slot) {
            let t = (now.saturating_duration_since(fade.start).as_secs_f32() / fade.duration.as_secs_f32()).clamp(0.0, 1.0);
            let weight = 1.0 - t * t * (3.0 - 2.0 * t);
            [current, fade.previous, weight.to_bits(), 0]
        } else {
            [current, 0, 0, 0]
        }
    }
}

#[cfg(test)]
pub(crate) fn test_capture(slot: u32, face: u32, resident: bool) -> ProbeCapture {
    ProbeCapture {
        slot,
        origin: Vec3::new(face as f32, 2.0, 3.0),
        near: 1.0,
        reach: 64.0,
        face,
        sky_only: slot == 0,
        resident,
        finish: face == 5,
        light_scale: 1.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_capture_freezes_face_zero_and_discards_broken_sequences() {
        let mut active = None;
        for face in 0..6 {
            let c = test_capture(3, face, true);
            let (actual, sky) = Series::face(&mut active, c, || SkyParams {
                sun_dir: Vec3::splat(face as f32),
                moon_brightness: face as f32,
                ..Default::default()
            })
            .unwrap();
            assert_eq!(actual.origin.x, 0.0);
            assert_eq!(actual.face, face);
            assert_eq!(actual.finish, face == 5);
            assert_eq!(sky.sun_dir, Vec3::ZERO);
            assert_eq!(sky.moon_brightness, 0.0);
        }
        assert!(active.is_none());
        let mut active = None;
        for faces in [[(1, 0), (1, 2)], [(1, 0), (2, 1)], [(1, 0), (1, 5)]] {
            assert!(Series::face(&mut active, test_capture(faces[0].0, faces[0].1, true), || 1).is_some());
            assert!(Series::face(&mut active, test_capture(faces[1].0, faces[1].1, true), || 2).is_none());
        }
        Series::face(&mut active, test_capture(0, 0, true), || 1);
        Series::face(&mut active, test_capture(0, 0, false), || 9);
        assert_eq!(Series::face(&mut active, test_capture(0, 1, false), || 3).unwrap().1, 9);
    }

    #[test]
    fn probe_history_queues_overlapping_updates_without_disturbing_visible_cubes() {
        let now = Instant::now();
        let mut h = History::new(1, 3);
        assert!(h.rebase(Some(42)));
        h.publish(test_capture(0, 5, false), true, now);
        let c = test_capture(0, 5, true);
        assert_eq!(h.publish(c, true, now), Some(2));
        assert_eq!(h.publish(c, true, now), Some(1));
        let mid = now + FADE_TIME / 2;
        // A newer completed result coalesces into the hidden cube.
        assert_eq!(h.publish(c, true, mid), Some(1));
        assert_eq!(h.sample(0, mid), [2, 0, 0.5f32.to_bits(), 0]);
        let end = now + FADE_TIME;
        h.advance(end, true);
        assert_eq!(h.sample(0, end), [1, 2, 1.0f32.to_bits(), 0]);
        assert_eq!(h.sample(0, end + FADE_TIME / 2), [1, 2, 0.5f32.to_bits(), 0]);
        assert!(!h.rebase(Some(42)));
        assert!(h.rebase(Some(43)));
        assert!(!h.ready(0));
        assert_eq!(h.free.len(), 2);
        assert!(h.fades.is_empty());
    }

    #[test]
    fn probe_history_tracks_identity_across_recycling_and_mode_switch() {
        let start = Instant::now();
        let mut h = History::new(2, 3);
        let c = test_capture(0, 5, false);
        assert!(!h.ready(0));
        assert_eq!(h.publish(c, true, start), Some(0));
        assert!(h.ready(0));
        assert_eq!(h.sample(0, start), [0; 4]);
        let c = ProbeCapture { resident: true, ..c };
        assert_eq!(h.publish(c, true, start), Some(2));
        assert_eq!(h.sample(0, start), [2, 0, 1.0f32.to_bits(), 0]);
        assert_eq!(h.sample(0, start + FADE_TIME / 2), [2, 0, 0.5f32.to_bits(), 0]);
        // All array layers in use. A new slot must never pick another probe's predecessor.
        let other = test_capture(1, 5, false);
        assert_eq!(h.publish(other, true, start), Some(1));
        assert_eq!(h.publish(ProbeCapture { resident: true, ..other }, true, start), Some(1));
        h.advance(start, false);
        assert_eq!(h.sample(0, start), [2, 0, 0, 0]);
        assert_eq!(h.publish(c, false, start), Some(2));
        assert_eq!(h.publish(c, true, start), Some(0));
        h.forget(0);
        assert!(!h.ready(0));
        assert_eq!(h.sample(0, start), [0; 4]);
        h.publish(test_capture(0, 5, false), true, start);
        assert_eq!(h.sample(0, start), [0; 4]);
        h.publish(c, true, start);
        h.advance(start + FADE_TIME, true);
        assert_eq!(h.sample(0, start + FADE_TIME)[2], 0);

        let mut full = History::new(2, 2);
        full.publish(c, true, start);
        assert_eq!(full.publish(c, true, start), Some(0));
        assert_eq!(full.sample(0, start), [0; 4]);
        assert_eq!(crate::probes::physical_slots(42, 256), 42);
        assert_eq!(crate::probes::physical_slots(32, 256), 36);
        assert_eq!(crate::probes::physical_slots(40, 256), 42);
    }
}

//! Authoring commands write ordinary EEP keys and never install a playback rule.
use super::{DayDoc, MAX_FRAMES, TRACK_GROUND, TRACKS, loop_distance, orbits::Orbits};
use crate::world::eep::SkyFrame;
use crate::world::env_edit::SettingsDoc;
use aurora_llsd::Llsd;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkyTool {
    Equinox,
    Stars,
    Fill,
}

/// Bracket a playhead using the same endpoint and midnight convention as DayCycle::sky_at.
pub fn interval<T>(track: &[(f32, T)], pos: f32) -> Option<(usize, usize, f32)> {
    if track.is_empty() {
        return None;
    }
    let next = track.partition_point(|(t, _)| *t <= pos) % track.len();
    let prev = (next + track.len() - 1) % track.len();
    let (a, b) = (track[prev].0, track[next].0);
    let span = if b > a { b - a } else { 1.0 - a + b };
    let elapsed = if pos >= a { pos - a } else { 1.0 - a + pos };
    Some((prev, next, (elapsed / span.max(1e-6)).clamp(0.0, 1.0)))
}

pub(super) fn stars(sky: &SkyFrame) -> f32 {
    let elevation = sky.sun_direction().z.clamp(-1.0, 1.0).asin().to_degrees();
    let twilight = ((-elevation - 3.0) / 15.0).clamp(0.0, 1.0);
    let moon = sky.moon_brightness.clamp(0., 1.) * sky.moon_direction().z.max(0.);
    let target = 0.8 * twilight * twilight * (3.0 - 2.0 * twilight) * (1.0 - 0.55 * moon);
    // Invert the legacy/EEP star response once per authored key.
    let (mut lo, mut hi) = (0.0, 100.0);
    for _ in 0..20 {
        let mid = (lo + hi) * 0.5;
        let norm = mid / 450.0;
        if 8.0 * norm * norm * (3.0 - 2.0 * norm) < target {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    ((lo + hi) * 50.0).round() / 100.0
}

impl DayDoc {
    pub fn effective_sky(&self, track: usize) -> usize {
        (TRACK_GROUND..=track.clamp(TRACK_GROUND, TRACKS - 1))
            .rev()
            .find(|t| !self.tracks[*t].is_empty())
            .unwrap_or(TRACK_GROUND)
    }

    pub fn apply_sky_tool(&mut self, track: usize, tool: SkyTool) -> bool {
        if !(TRACK_GROUND..TRACKS).contains(&track) || self.tracks[track].is_empty() {
            return false;
        }
        if tool == SkyTool::Fill {
            return self.fill_sky(track);
        }
        let mut changed = false;
        let orbit = Orbits::default();
        for (time, map) in &mut self.tracks[track] {
            let Some(mut doc) = SettingsDoc::from_llsd(map.clone()) else {
                continue;
            };
            let sky = doc.sky();
            let mut edited = sky;
            match tool {
                SkyTool::Equinox => {
                    edited.sun_rotation = orbit.attitude(*time, false);
                    edited.moon_rotation = orbit.attitude(*time, true);
                }
                SkyTool::Stars => edited.star_brightness = stars(&sky),
                SkyTool::Fill => unreachable!(),
            }
            if doc.edit_sky(&sky, &edited) {
                *map = doc.into_llsd();
                changed = true;
            }
        }
        changed
    }

    fn fill_sky(&mut self, track: usize) -> bool {
        let day = self.day();
        let original = &day.sky_tracks[track - 1];
        let mut candidates = Vec::new();
        for step in 0..200 {
            let t = super::snap(step as f32 / 200.);
            let Some((a, b, _)) = interval(original, t) else {
                return false;
            };
            let l = original[a].1;
            let r = original[b].1;
            if [l.cloud_id, l.sun_id, l.moon_id, l.rainbow_id, l.halo_id] != [r.cloud_id, r.sun_id, r.moon_id, r.rainbow_id, r.halo_id] {
                continue;
            }
            let sample = day.sky_at(t, track - 1);
            let altitude = |z: f32| z.clamp(-1., 1.).asin().to_degrees();
            let weight = 1.
                + 0.72 * (-(altitude(sample.sun_direction().z) / 13.).powi(2)).exp()
                + 0.42 * (-(altitude(sample.moon_direction().z) / 10.).powi(2)).exp();
            candidates.push((t, a, b, weight));
        }
        let sources = self.tracks[track].clone();
        let initial = sources.len();
        while self.tracks[track].len() < MAX_FRAMES {
            let choice = candidates
                .iter()
                .filter_map(|&(t, a, b, w)| {
                    let gap = self.tracks[track].iter().map(|(v, _)| loop_distance(t, *v)).fold(1.0, f32::min);
                    (gap >= super::OVERLAP).then_some((gap * w, t, a, b))
                })
                .max_by(|a, b| a.0.total_cmp(&b.0));
            let Some((_, t, a, b)) = choice else { break };
            let Some(mut doc) = SettingsDoc::from_llsd(sources[a].1.clone()) else {
                break;
            };
            let sky = day.sky_at(t, track - 1);
            doc.edit_sky(&original[a].1, &sky);
            // edit_sky handles native inspector fields; optical parameters use their dedicated setters.
            for (key, value) in [
                (crate::world::env_edit::MOISTURE_LEVEL, sky.moisture_level),
                (crate::world::env_edit::DROPLET_RADIUS, sky.droplet_radius),
                (crate::world::env_edit::ICE_LEVEL, sky.ice_level),
            ] {
                if doc.extra(key) != value {
                    doc.set_extra(key, value);
                }
            }
            let flags = doc.flags() | sources[b].1["flags"].as_u32();
            if flags != doc.flags() {
                doc.set_flags(flags);
            }
            let mut map = doc.into_llsd();
            if let Llsd::Map(m) = &mut map {
                m.remove("name");
            }
            self.insert(track, t, map);
        }
        self.tracks[track].len() > initial
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tools_edit_only_the_selected_native_track_and_preserve_source_data() {
        let mut d = DayDoc::temperate_equinox();
        let ground = d.tracks[1].clone();
        let water = d.tracks[0].clone();
        d.tracks[2] = ground.clone();
        for (_, m) in &mut d.tracks[2] {
            m.insert("star_brightness", 499f32);
            m.insert("opaque_extra", "keep");
        }
        assert!(d.apply_sky_tool(2, SkyTool::Stars));
        let light = d.day().sky_at(0.5, 1);
        let dark = d.day().sky_at(0., 1);
        assert!(light.star_brightness < 0.01 && dark.star_brightness > 1.);
        assert!(d.apply_sky_tool(2, SkyTool::Fill));
        assert_eq!(d.tracks[2].len(), 20);
        for (t, map) in &d.tracks[2] {
            assert_eq!(map["opaque_extra"].as_str(), "keep");
            assert!(
                d.tracks[2]
                    .iter()
                    .all(|(s, _)| s == t || loop_distance(*s, *t) >= super::super::OVERLAP)
            );
        }
        assert!(!d.apply_sky_tool(0, SkyTool::Stars));
        assert_eq!(water, d.tracks[0]);
        assert_eq!(ground, d.tracks[1]);
        let saved = DayDoc::from_asset(&d.to_asset()).unwrap();
        assert_eq!(saved.tracks, d.tracks);
        assert_eq!(saved.effective_sky(4), 2);
        let (a, b, r) = interval(&[(0.2, ()), (0.8, ())], 0.).unwrap();
        assert_eq!((a, b), (1, 0));
        assert!((r - 0.5).abs() < 1e-5);
    }
}

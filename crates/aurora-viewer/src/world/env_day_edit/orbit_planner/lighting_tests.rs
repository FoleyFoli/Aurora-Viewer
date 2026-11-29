use super::*;
use crate::world::env_edit::FLAG_NOCOPY;

fn both() -> LightingChannels {
    LightingChannels {
        lighting: true,
        stars: true,
        ..Default::default()
    }
}
fn example() -> DayDoc {
    let mut doc = DayDoc::temperate_equinox();
    // Deliberately distinct authored looks at the two crossings.
    for (t, map) in &mut doc.tracks[TRACK_GROUND] {
        let mut key = SettingsDoc::from_llsd(map.clone()).unwrap();
        let sky = key.sky();
        let proximity = |pos| (1. - loop_distance(*t, pos) / 0.08).max(0.);
        let sunset = proximity(0.75);
        let sunrise = proximity(0.25);
        let edited = SkyFrame {
            sunlight: Vec3::new(0.2 + sunset * 0.75, 0.4, 0.2 + sunrise * 0.7),
            haze_density: 0.2 + 0.7 * sunset,
            cloud_color: Vec3::splat(0.3 + *t * 0.5),
            star_brightness: 43. + 11. * sunset + 4. * sunrise,
            ..sky
        };
        key.edit_sky(&sky, &edited);
        *map = key.into_llsd();
        map.insert("custom_preserved", "private sky data");
        if *t == 0.5 {
            map.insert("cloud_id", uuid::Uuid::new_v4());
        }
    }
    doc.tracks[2] = doc.tracks[TRACK_GROUND].clone();
    doc
}

#[test]
fn legacy_sunlight_alpha_keeps_its_original_curve_and_array_shape() {
    let mut doc = DayDoc::temperate_equinox();
    for (time, frame) in &mut doc.tracks[TRACK_GROUND] {
        let mut rgba = frame["sunlight_color"].as_array()[..3].to_vec();
        rgba.push(Llsd::Real(0.5 + 0.4 * (f64::from(*time) * 12.).cos()));
        frame.insert("sunlight_color", Llsd::Array(rgba));
    }
    let source = &doc.tracks[TRACK_GROUND];
    let alpha_at = |track: &[(f32, Llsd)], time| {
        let (a, b, w) = interval(track, time).unwrap();
        let value = |i: usize| track[i].1["sunlight_color"].at(3).as_f64();
        value(a) * (1. - f64::from(w)) + value(b) * f64::from(w)
    };
    let timing = Timing::preset(80, MoonOrbit::Keep);
    for groups in [LightingChannels::default(), both()] {
        let fit = doc.plan_aligned_orbit(TRACK_GROUND, timing, true, groups, None).unwrap();
        assert!(fit.valid && !fit.added.is_empty());
        let mut applied = doc.clone();
        applied.tracks[TRACK_GROUND] = fit.keys;
        let reloaded = DayDoc::from_asset(&applied.to_asset()).unwrap();
        let track = &reloaded.tracks[TRACK_GROUND];
        for (time, original) in source {
            let saved = &track.iter().find(|k| k.0 == *time).unwrap().1;
            assert_eq!(saved["sunlight_color"].at(3), original["sunlight_color"].at(3));
        }
        assert!(track.iter().all(|(_, key)| key["sunlight_color"].len() == 4));
        for minute in 0..MINUTES {
            let t = minute as f32 / MINUTES as f32;
            assert!((alpha_at(source, t) - alpha_at(track, t)).abs() < 2e-7, "minute {minute}");
        }
    }

    // Only four-component native real-alpha sunlight can share this marker.
    let signature = held(&source[0].1);
    let original = &source[0].1["sunlight_color"].as_array();
    for tail in [
        vec![],
        vec![Llsd::Integer(1)],
        vec!["1".into()],
        vec![Llsd::Real(f64::INFINITY)],
        vec![1.0.into(), 2.0.into()],
    ] {
        let mut changed = source[0].1.clone();
        changed.insert("sunlight_color", Llsd::Array([original[..3].to_vec(), tail].concat()));
        assert_ne!(signature, held(&changed));
    }
    let mut changed = source[0].1.clone();
    if let Llsd::Map(m) = &mut changed {
        m.remove("sunlight_color");
    }
    assert_ne!(signature, held(&changed));
}

#[test]
fn authored_dawn_and_sunset_follow_long_days_through_save_and_playback() {
    let original = example();
    let old_day = original.day();
    let old_rise = old_day.sky_at(0.25, 0);
    let old_set = old_day.sky_at(0.75, 0);
    let events = original.lighting_events(TRACK_GROUND).unwrap();
    assert!(loop_distance(events[1], 0.25) < 1e-5 && loop_distance(events[2], 0.75) < 1e-5);
    for percent in [75, 80] {
        let timing = Timing::preset(percent, MoonOrbit::Keep);
        let current = original.plan_orbit(TRACK_GROUND, timing, true).unwrap();
        let fit = original.plan_aligned_orbit(TRACK_GROUND, timing, true, both(), None).unwrap();
        assert!(fit.valid && fit.keys.len() <= MAX_FRAMES);
        let [_, sunrise, sunset, _] = timing.events();
        let rise = fit.sky_at(sunrise);
        let set = fit.sky_at(sunset);
        assert!(current.sky_at(sunset).sunlight.x < 0.3);
        assert!(
            rise.sunlight.distance(old_rise.sunlight) < 1e-3,
            "{percent}% rise {:?}",
            rise.sunlight
        );
        assert!(set.sunlight.distance(old_set.sunlight) < 1e-3 && (set.haze_density - old_set.haze_density).abs() < 1e-3);
        assert!((set.star_brightness - old_set.star_brightness).abs() < 0.01);
        assert!(fit.sky_at(0.75).sunlight.x < set.sunlight.x - 0.1);
        let mut applied = original.clone();
        applied.tracks[TRACK_GROUND] = fit.keys.clone();
        let saved = DayDoc::from_asset(&applied.to_asset()).unwrap();
        assert_eq!(saved.tracks[0], original.tracks[0]);
        assert_eq!(saved.tracks[2], original.tracks[2]);
        let reopened = saved.day();
        for minute in 0..MINUTES {
            let time = minute as f32 / MINUTES as f32;
            let reference = old_day.sky_at(time, 0);
            let sky = reopened.sky_at(time, 0);
            let preview = fit.sky_at(time);
            assert!(sky.sunlight.distance(preview.sunlight) < 1e-5);
            assert!((sky.star_brightness - preview.star_brightness).abs() < 1e-3);
            assert!(sky.sun_direction().distance(preview.sun_direction()) < 1e-5);
            assert_eq!(reference.cloud_id, sky.cloud_id);
            assert!(sky.cloud_color.distance(reference.cloud_color) < 1e-5);
            assert!(sky.moon_direction().distance(reference.moon_direction()) < 1e-5);
        }
        assert!(fit.keys.iter().all(|(_, v)| v["custom_preserved"].as_str() == "private sky data"));
        assert!(fit.lighting_error.unwrap().is_finite());
    }
}

#[test]
fn channel_groups_and_unselected_twilight_keep_their_own_clocks() {
    let doc = example();
    let day = doc.day();
    let timing = Timing::preset(80, MoonOrbit::Keep);
    let stars = doc
        .plan_aligned_orbit(
            TRACK_GROUND,
            timing,
            true,
            LightingChannels {
                stars: true,
                ..Default::default()
            },
            None,
        )
        .unwrap();
    let prev_stars = day.sky_at(0.75, 0).star_brightness;
    assert!((stars.sky_at(0.9).star_brightness - prev_stars).abs() < 1e-3);
    for minute in 0..MINUTES {
        let t = minute as f32 / MINUTES as f32;
        assert!(stars.sky_at(t).sunlight.distance(day.sky_at(t, 0).sunlight) < 1e-5);
    }
    let dusk = doc
        .plan_aligned_orbit(
            TRACK_GROUND,
            timing,
            true,
            LightingChannels {
                lighting: true,
                dawn: false,
                ..Default::default()
            },
            None,
        )
        .unwrap();
    assert!(dusk.sky_at(0.25).sunlight.distance(day.sky_at(0.25, 0).sunlight) < 1e-5);
    assert!(dusk.sky_at(0.9).sunlight.distance(day.sky_at(0.75, 0).sunlight) < 1e-4);
    for minute in 0..MINUTES {
        let t = minute as f32 / MINUTES as f32;
        assert!((dusk.sky_at(t).star_brightness - day.sky_at(t, 0).star_brightness).abs() < 1e-4);
    }
    let dawn = doc
        .plan_aligned_orbit(
            TRACK_GROUND,
            timing,
            true,
            LightingChannels {
                lighting: true,
                dusk: false,
                ..Default::default()
            },
            None,
        )
        .unwrap();
    assert!(dawn.sky_at(0.1).sunlight.distance(day.sky_at(0.25, 0).sunlight) < 1e-4);
    assert!(dawn.sky_at(0.75).sunlight.distance(day.sky_at(0.75, 0).sunlight) < 1e-5);
}

#[test]
fn ambiguous_orbits_accept_explicit_original_times_including_midnight() {
    let mut doc = example();
    for (_, key) in &mut doc.tracks[TRACK_GROUND] {
        key.insert("sun_rotation", crate::world::eep::llsd_quat(Quat::IDENTITY));
    }
    let target = Timing {
        sunrise: 1300,
        daylight: 600,
        dawn: 45,
        dusk: 35,
        moon: MoonOrbit::Opposite,
    };
    assert!(doc.lighting_events(TRACK_GROUND).is_none());
    assert!(matches!(
        doc.plan_aligned_orbit(TRACK_GROUND, target, true, both(), None),
        Err(FitError::AmbiguousLighting)
    ));
    let original = [1300, 1360, 540, 610];
    let fit = doc.plan_aligned_orbit(TRACK_GROUND, target, true, both(), Some(original)).unwrap();
    assert!(fit.valid && fit.lighting_error.unwrap() < 1.);
    assert!(fit.sky_at(0.).ambient.distance(fit.sky_at(1.).ambient) < 1e-5);
    for invalid in [[1300, 1300, 540, 610], [1300, 540, 1360, 100], [1300, 1440, 540, 610]] {
        assert!(matches!(
            doc.plan_aligned_orbit(TRACK_GROUND, target, true, both(), Some(invalid)),
            Err(FitError::LightingOverlap)
        ));
    }
    let mixed = LightingChannels { dusk: false, ..both() };
    assert!(matches!(
        doc.plan_aligned_orbit(
            TRACK_GROUND,
            Timing::preset(80, MoonOrbit::Keep),
            true,
            mixed,
            Some([20, 50, 60, 100])
        ),
        Err(FitError::LightingOverlap)
    ));
}

#[test]
fn repeat_at_same_timing_is_identity_for_original_light_settings_and_copy_rights_are_enforced() {
    let mut doc = example();
    let t = Timing::preset(75, MoonOrbit::Opposite);
    let first = doc.plan_aligned_orbit(TRACK_GROUND, t, true, both(), None).unwrap();
    doc.tracks[TRACK_GROUND] = first.keys.clone();
    let second = doc.plan_aligned_orbit(TRACK_GROUND, t, true, both(), None).unwrap();
    assert_eq!(first.keys, second.keys, "applying an already aligned clock must be idempotent");
    assert!(second.lighting_error.unwrap() < 1e-5);
    assert!(matches!(
        doc.plan_aligned_orbit(TRACK_GROUND, t, false, both(), None),
        Err(FitError::Restricted)
    ));
    doc.tracks[TRACK_GROUND][0].1.insert("flags", FLAG_NOCOPY);
    assert!(matches!(
        doc.plan_aligned_orbit(TRACK_GROUND, t, true, both(), None),
        Err(FitError::Restricted)
    ));
    assert!(doc.plan_orbit(TRACK_GROUND, t, false).is_ok());
}

#[test]
fn full_track_reports_the_saved_residual_including_at_an_unsampled_light_peak() {
    let mut doc = DayDoc::temperate_equinox();
    let day = doc.day();
    let cloud = uuid::Uuid::new_v4();
    doc.tracks[TRACK_GROUND] = (0..MAX_FRAMES)
        .map(|i| {
            let t = i as f32 / MAX_FRAMES as f32;
            let mut sky = day.sky_at(t, 0);
            sky.star_brightness = if i == 15 { 100. } else { 0. };
            if i % 2 == 0 {
                sky.cloud_id = cloud;
            }
            (t, sky.settings_llsd())
        })
        .collect();
    let target = Timing {
        sunrise: 161,
        daylight: 1165,
        dawn: 50,
        dusk: 52,
        moon: MoonOrbit::Keep,
    };
    let fit = doc
        .plan_aligned_orbit(
            TRACK_GROUND,
            target,
            true,
            LightingChannels {
                stars: true,
                ..Default::default()
            },
            Some([300, 360, 1080, 1140]),
        )
        .unwrap();
    assert_eq!(fit.keys.len(), MAX_FRAMES);
    assert!(fit.added.is_empty());
    for ((t, old), (new_t, new)) in doc.tracks[TRACK_GROUND].iter().zip(&fit.keys) {
        assert_eq!(t, new_t);
        assert_eq!(old["cloud_id"], new["cloud_id"]);
    }
    let anchors = target.events();
    let source: [f32; 4] = [300., 360., 1080., 1140.].map(|m| m / 1440.);
    let previous = doc.day();
    let mut worst = 0f32;
    // Reference the analytic target independently of LightingCurve's knots.
    for tick in 0..28_800 {
        let time = tick as f32 / 28_800.;
        let i = (0..4)
            .find(|i| (time - anchors[*i]).rem_euclid(1.) < (anchors[(i + 1) % 4] - anchors[*i]).rem_euclid(1.))
            .unwrap();
        let j = (i + 1) % 4;
        let part = (time - anchors[i]).rem_euclid(1.) / (anchors[j] - anchors[i]).rem_euclid(1.);
        let src = (source[i] + part * (source[j] - source[i]).rem_euclid(1.)).rem_euclid(1.);
        let ideal = previous.sky_at(src, 0).star_brightness;
        worst = worst.max((ideal - fit.sky_at(time).star_brightness).abs() / 100.);
    }
    let exact = fit.lighting_error.unwrap();
    assert!(exact > 0.1 && (exact - worst).abs() < 0.002, "exact {exact} dense {worst}");
}

#[test]
fn imported_multi_sunrise_cycle_needs_explicit_reference_and_supports_the_midnight_key() {
    let mut doc = example();
    let pole = Vec3::Y;
    for (t, key) in &mut doc.tracks[TRACK_GROUND] {
        key.insert(
            "sun_rotation",
            crate::world::eep::llsd_quat(Quat::from_axis_angle(pole, -std::f32::consts::TAU * 2. * (*t - 0.25))),
        );
    }
    assert!(doc.lighting_events(TRACK_GROUND).is_none());
    let (_, midnight) = doc.tracks[TRACK_GROUND].remove(0);
    doc.tracks[TRACK_GROUND].push((1., midnight));
    let timing = Timing::preset(80, MoonOrbit::Keep);
    let fit = doc
        .plan_aligned_orbit(TRACK_GROUND, timing, true, both(), Some([330, 360, 1080, 1110]))
        .unwrap();
    assert!(fit.valid && fit.keys.last().unwrap().0 == 1.);
    assert!(fit.keys[0].0 > 0.);
    assert!((fit.sky_at(0.).star_brightness - fit.sky_at(1.).star_brightness).abs() < 1e-5);
    assert!((fit.sky_at(0.9).star_brightness - doc.day().sky_at(0.75, 0).star_brightness).abs() < 1e-3);
}

#[test]
fn alignment_keeps_no_transfer_light_out_of_transferable_standalone_keys() {
    let mut doc = example();
    let t = Timing::preset(80, MoonOrbit::Opposite);
    doc.tracks[TRACK_GROUND]
        .iter_mut()
        .find(|k| k.0 == 0.75)
        .unwrap()
        .1
        .insert("flags", crate::world::env_edit::FLAG_NOTRANS);
    assert!(matches!(
        doc.plan_aligned_orbit(TRACK_GROUND, t, true, both(), None),
        Err(FitError::Restricted)
    ));
    for (_, key) in &mut doc.tracks[TRACK_GROUND] {
        key.insert("flags", crate::world::env_edit::FLAG_NOTRANS);
    }
    let fit = doc.plan_aligned_orbit(TRACK_GROUND, t, true, both(), None).unwrap();
    assert!(fit.valid && fit.keys.iter().all(|k| !Rights::from_flags(k.1["flags"].as_u32()).transfer));
}

//! Metre-based optical references built from ordinary offline prim updates.
//! These are authored calibration shapes, not a reconstruction of grid assets.

use aurora_net::objects::ObjectUpdate;
use aurora_prim::params::{
    LL_PCODE_PATH_CIRCLE, LL_PCODE_PATH_LINE, LL_PCODE_PROFILE_CIRCLE, LL_PCODE_PROFILE_CIRCLE_HALF, LL_PCODE_PROFILE_SQUARE,
};
use glam::{Quat, Vec3};

const WATER_Z: f32 = 20.0;
const HULL: Vec3 = Vec3::new(47.0, 128.0, WATER_Z);
const DOCK: Vec3 = Vec3::new(38.0, 130.0, 20.4);
const MANNEQUIN_FEET: Vec3 = Vec3::new(37.5, 130.5, 20.65);

pub(super) fn enabled(mode: &str) -> bool {
    mode.split(':').any(|part| part == "scale")
}

pub(super) fn camera(mode: &str) -> Option<(Vec3, Vec3)> {
    if enabled(mode) && mode.split(':').any(|part| part == "submerged-edge") {
        return Some((HULL + Vec3::new(-4.8, -5.2, 2.25), HULL + Vec3::new(-1.2, -0.25, -0.30)));
    }
    enabled(mode).then_some((Vec3::new(42.0, 115.0, 23.0), Vec3::new(44.0, 130.0, 20.6)))
}

pub(super) fn objects(mode: &str) -> Option<Vec<ObjectUpdate>> {
    enabled(mode).then(|| {
        if mode.split(':').any(|part| part == "submerged-edge") {
            let mut objects = reference_objects(true);
            let volume = super::super::shape(LL_PCODE_PATH_LINE, LL_PCODE_PROFILE_SQUARE, 100, 0, 0);
            // Two matte receivers under the warm freeboard, one detached to expose
            // the open-water silhouette and one thin enough to show detail loss.
            for (id, offset, size) in [
                (99690, Vec3::new(-1.1, -1.15, -0.77), Vec3::new(1.70, 0.30, 0.65)),
                (99691, Vec3::new(-2.65, -1.05, -0.72), Vec3::new(0.18, 0.28, 0.78)),
            ] {
                objects.push(super::super::prim(
                    id,
                    HULL + offset,
                    Quat::IDENTITY,
                    size,
                    volume,
                    super::super::te([0.08, 0.10, 0.11, 1.0], 0, false, 0.0),
                    Default::default(),
                    "",
                ));
            }
            objects
        } else {
            reference_objects(false)
        }
    })
}

pub(super) fn reference_objects(hull_only: bool) -> Vec<ObjectUpdate> {
    use super::super::{prim, shape, te};
    let box_shape = shape(LL_PCODE_PATH_LINE, LL_PCODE_PROFILE_SQUARE, 100, 0, 0);
    let oval = shape(LL_PCODE_PATH_LINE, LL_PCODE_PROFILE_CIRCLE, 100, 0, 0);
    let sphere = shape(LL_PCODE_PATH_CIRCLE, LL_PCODE_PROFILE_CIRCLE_HALF, 100, 0, 0);
    let mut objects = Vec::new();
    let mut add = |id, position, scale, volume, color| {
        objects.push(prim(
            id,
            position,
            Quat::IDENTITY,
            scale,
            volume,
            te(color, 0, false, 0.0),
            Default::default(),
            "",
        ));
    };
    // A stationary 6.0 m x 2.2 m hull. Above-water parts stay inside this
    // footprint; the coloured lower hull makes the visible waterline clear.
    add(
        99600,
        HULL + Vec3::new(0.0, 0.0, -0.18),
        Vec3::new(6.0, 2.2, 0.5),
        oval,
        [0.42, 0.045, 0.035, 1.0],
    );
    let rail = shape(LL_PCODE_PATH_LINE, LL_PCODE_PROFILE_CIRCLE, 100, 42500, 0);
    add(
        99601,
        HULL + Vec3::Z * 0.36,
        Vec3::new(6.0, 2.2, 0.6),
        rail,
        [0.82, 0.76, 0.62, 1.0],
    );
    add(
        99602,
        HULL + Vec3::Z * 0.10,
        Vec3::new(5.0, 1.65, 0.12),
        oval,
        [0.15, 0.09, 0.055, 1.0],
    );
    add(
        99603,
        HULL + Vec3::new(1.65, 0.0, 0.65),
        Vec3::new(2.3, 1.8, 0.10),
        oval,
        [0.82, 0.76, 0.62, 1.0],
    );
    add(
        99604,
        HULL + Vec3::new(-1.55, 0.0, 0.39),
        Vec3::new(0.65, 1.55, 0.32),
        box_shape,
        [0.51, 0.12, 0.085, 1.0],
    );
    add(
        99605,
        HULL + Vec3::new(0.35, 0.0, 0.93),
        Vec3::new(0.08, 1.75, 0.52),
        box_shape,
        [0.19, 0.28, 0.32, 1.0],
    );
    if hull_only {
        return objects;
    }
    // A small jetty gives both an adjacent human scale and a reflection edge.
    add(99610, DOCK, Vec3::new(4.0, 6.0, 0.5), box_shape, [0.28, 0.17, 0.09, 1.0]);
    for (index, x, y) in [(0, -1.7, -2.7), (1, 1.7, -2.7), (2, -1.7, 2.7), (3, 1.7, 2.7)] {
        add(
            99611 + index,
            DOCK + Vec3::new(x, y, -1.2),
            Vec3::new(0.22, 0.22, 3.0),
            box_shape,
            [0.14, 0.08, 0.045, 1.0],
        );
    }
    // Standing silhouette, exactly 1.80 m from the soles to the head crown.
    for (id, offset, scale, volume) in [
        (99620, Vec3::new(-0.13, 0.0, 0.43), Vec3::new(0.17, 0.22, 0.86), box_shape),
        (99621, Vec3::new(0.13, 0.0, 0.43), Vec3::new(0.17, 0.22, 0.86), box_shape),
        (99622, Vec3::new(0.0, 0.0, 1.17), Vec3::new(0.47, 0.27, 0.64), box_shape),
        (99623, Vec3::new(0.0, 0.0, 1.50), Vec3::new(0.13, 0.13, 0.12), box_shape),
        (99624, Vec3::new(0.0, 0.0, 1.66), Vec3::new(0.25, 0.25, 0.28), sphere),
        (99625, Vec3::new(-0.31, 0.0, 1.13), Vec3::new(0.13, 0.17, 0.73), box_shape),
        (99626, Vec3::new(0.31, 0.0, 1.13), Vec3::new(0.13, 0.17, 0.73), box_shape),
    ] {
        add(id, MANNEQUIN_FEET + offset, scale, volume, [0.63, 0.57, 0.48, 1.0]);
    }
    // Alternating one-metre sections along the dock edge, plus a 1.8 m
    // vertical staff with 20 cm sections next to the human reference.
    for i in 0..4 {
        let color = if i % 2 == 0 {
            [0.84, 0.84, 0.81, 1.0]
        } else {
            [0.06, 0.07, 0.08, 1.0]
        };
        add(
            99630 + i,
            DOCK + Vec3::new(-1.5 + i as f32, -3.01, 0.10),
            Vec3::new(1.0, 0.05, 0.18),
            box_shape,
            color,
        );
    }
    for i in 0..9 {
        let color = if i % 2 == 0 {
            [0.84, 0.84, 0.81, 1.0]
        } else {
            [0.06, 0.07, 0.08, 1.0]
        };
        add(
            99640 + i,
            MANNEQUIN_FEET + Vec3::new(-0.8, 0.0, 0.10 + i as f32 * 0.20),
            Vec3::new(0.09, 0.09, 0.20),
            box_shape,
            color,
        );
    }
    // Static contrast at several distances makes reflection scale readable.
    add(
        99650,
        Vec3::new(34.0, 145.0, 22.0),
        Vec3::new(12.0, 3.0, 8.0),
        box_shape,
        [0.23, 0.19, 0.15, 1.0],
    );
    for i in 0..5 {
        let color = if i % 2 == 0 {
            [0.10, 0.12, 0.14, 1.0]
        } else {
            [0.72, 0.68, 0.58, 1.0]
        };
        add(
            99660 + i,
            Vec3::new(49.0 + i as f32, 143.0, 21.5),
            Vec3::new(0.25, 0.25, 4.0),
            box_shape,
            color,
        );
    }
    objects
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn submerged_edge_scene_exposes_two_depths_and_keeps_the_eye_above_water() {
        let mode = "medium:ocean:fft:scale:submerged-edge:interactive";
        let parts = objects(mode).unwrap();
        assert_eq!(parts.len(), 8);
        assert!(parts[6..].iter().all(|p| p.position.z + p.scale.z * 0.5 < WATER_Z));
        assert!(parts[6].scale.x > 5.0 * parts[7].scale.x);
        let (eye, target) = camera(mode).unwrap();
        assert!(eye.z > WATER_Z && target.z < WATER_Z);
        assert!(camera("medium:submerged-edge").is_none());
    }

    #[test]
    fn water_scale_fixture_has_measured_stationary_subjects() {
        let objects = objects("medium:fft:scale").expect("scale fixture");
        let hull = objects.iter().find(|object| object.local_id == 99600).unwrap();
        assert_eq!(hull.scale, Vec3::new(6.0, 2.2, 0.5));
        let human: Vec<_> = objects.iter().filter(|object| (99620..=99626).contains(&object.local_id)).collect();
        let feet = human
            .iter()
            .map(|object| object.position.z - object.scale.z * 0.5)
            .reduce(f32::min)
            .unwrap();
        let crown = human
            .iter()
            .map(|object| object.position.z + object.scale.z * 0.5)
            .reduce(f32::max)
            .unwrap();
        assert!((crown - feet - 1.8).abs() < 1e-5);
        assert!((feet - (DOCK.z + 0.25)).abs() < 1e-5);
        assert!(
            objects
                .iter()
                .all(|object| object.velocity == Vec3::ZERO && object.angular_velocity == Vec3::ZERO)
        );
        let mut ids: Vec<_> = objects.iter().map(|object| object.local_id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), objects.len());
    }

    #[test]
    fn water_scale_fixture_is_explicit_and_camera_keeps_metric_scale() {
        for mode in ["medium", "medium:coupling", "medium:scale-off", "medium:ocean:coast"] {
            assert!(objects(mode).is_none());
            assert!(camera(mode).is_none());
        }
        assert_eq!(camera("medium:fft:scale"), camera("medium:fft:scale:still:interactive"));
        let (eye, target) = camera("medium:fft:scale").unwrap();
        assert!(eye.z > WATER_Z && target.z > WATER_Z);
        assert!(eye.distance(HULL) < 20.0);
    }
}

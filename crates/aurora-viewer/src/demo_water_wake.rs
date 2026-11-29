//! A physical linkset on a closed course in the offline lagoon. It reaches
//! the water collector via ordinary object and terse movement updates.
use super::super::{prim, shape, te};
use crate::{
    build::edits::FLAGS_USE_PHYSICS,
    world::{World, objects::ObjKey},
};
use aurora_net::{
    NetEvent,
    objects::{ObjectUpdate, TerseUpdate},
};
use aurora_prim::params::{LL_PCODE_PATH_LINE, LL_PCODE_PROFILE_CIRCLE};
use glam::{Quat, Vec2, Vec3};
use std::{
    f32::consts::{FRAC_PI_2, PI},
    sync::OnceLock,
};

const HULL_ID: u32 = 99600;
const STRAIGHT: f32 = 22.0;
const RADIUS: f32 = 7.0;
const MOVE: f32 = 14.0;
const HOLD: f32 = 10.0;
const RAMP: f32 = 2.0;

pub(super) fn enabled(mode: &str) -> bool {
    mode.split(':').any(|part| part == "boat-wake")
}

pub(super) fn camera() -> (Vec3, Vec3) {
    (Vec3::new(55.5, 175.0, 31.0), Vec3::new(23.0, 179.0, 20.0))
}

#[derive(Debug, Clone, Copy)]
struct Pose {
    center: Vec2,
    heading: f32,
    speed: f32,
    yaw_rate: f32,
}

fn pose(time: f32) -> Pose {
    let half_length = STRAIGHT + PI * RADIUS;
    let half_time = MOVE + HOLD;
    let t = time.rem_euclid(2.0 * half_time);
    let u = (t % half_time).min(MOVE);
    let cruise = half_length / (MOVE - RAMP);
    let (travel, speed) = if u < RAMP {
        (0.5 * cruise * u * u / RAMP, cruise * u / RAMP)
    } else if u <= MOVE - RAMP {
        (cruise * (u - 0.5 * RAMP), cruise)
    } else {
        let remaining = MOVE - u;
        (half_length - 0.5 * cruise * remaining * remaining / RAMP, cruise * remaining / RAMP)
    };
    // Rotate the same line and semicircle 180 degrees for the return leg.
    let (xy, yaw, yaw_rate) = if travel <= STRAIGHT {
        (Vec2::new(RADIUS, travel - 0.5 * STRAIGHT), FRAC_PI_2, 0.0)
    } else {
        let turn = (travel - STRAIGHT) / RADIUS;
        (
            Vec2::new(RADIUS * turn.cos(), 0.5 * STRAIGHT + RADIUS * turn.sin()),
            FRAC_PI_2 + turn,
            speed / RADIUS,
        )
    };
    let return_leg = t >= half_time;
    Pose {
        center: Vec2::new(21.0, 175.0) + if return_leg { -xy } else { xy },
        heading: yaw + if return_leg { PI } else { 0.0 },
        speed,
        yaw_rate,
    }
}

fn drive_pose(time: f32, fast: bool) -> Pose {
    if fast { speed_pose(time, 2.0) } else { pose(time) }
}

// Change cruise speed without changing the course or the ten-second hold.
fn speed_pose(time: f32, rate: f32) -> Pose {
    let moving = MOVE / rate;
    let half = moving + HOLD;
    let t = time.rem_euclid(2.0 * half);
    let u = t % half;
    let phase = if u < moving { rate * u } else { MOVE + u - moving };
    let mut p = pose(if t >= half { MOVE + HOLD + phase } else { phase });
    p.speed *= rate;
    p.yaw_rate *= rate;
    p
}

// Frames zero through 119 establish the observer, sky and initial swell.
const RECORD_PREROLL: f32 = 2.0;
fn reference_pose(time: f32, mph: f32) -> Pose {
    let cruise = (STRAIGHT + PI * RADIUS) / (MOVE - RAMP);
    speed_pose((time - RECORD_PREROLL).max(0.0), mph * 0.44704 / cruise)
}

// Repeatable inward bank of the test boat through its semicircular turns.
// Suppressing roll at the ends keeps the straight/turn join continuous.
fn contact_heel(p: Pose) -> f32 {
    let turn = (p.heading - FRAC_PI_2).rem_euclid(PI);
    let acceleration = p.speed * p.yaw_rate;
    -acceleration.atan2(9.81).clamp(-0.30, 0.30) * turn.sin().powi(2)
}

pub(super) fn record_camera() -> (Vec3, Vec3) {
    (Vec3::new(33.0, 146.0, 37.0), Vec3::new(21.0, 179.0, 20.0))
}

fn fixtures(p: Pose, level: f32, rotation: Quat) -> Vec<ObjectUpdate> {
    // Reuse the six-metre scale-reference boat, with its lower hull as root.
    let mut objects = super::scale::reference_objects(true);
    let original_root = objects[0].position;
    for child in &mut objects[1..] {
        child.parent_id = HULL_ID;
        child.position -= original_root;
    }
    let hull = &mut objects[0];
    hull.update_flags |= FLAGS_USE_PHYSICS;
    hull.position = p.center.extend(level - 0.18);
    hull.rotation = rotation;
    hull.velocity = hull.rotation * Vec3::X * p.speed;
    hull.angular_velocity = Vec3::Z * p.yaw_rate;

    let cylinder = shape(LL_PCODE_PATH_LINE, LL_PCODE_PROFILE_CIRCLE, 100, 0, 0);
    for (id, z, height, diameter, color) in [
        (99680, -0.2, 5.0, 0.55, [0.32, 0.19, 0.10, 1.0]),
        (99681, 2.15, 0.32, 0.57, [0.88, 0.81, 0.63, 1.0]),
    ] {
        objects.push(prim(
            id,
            Vec3::new(24.7, 181.0, level + z),
            Quat::IDENTITY,
            Vec3::new(diameter, diameter, height),
            cylinder,
            te(color, 0, false, 0.0),
            Default::default(),
            "",
        ));
    }
    objects
}

fn chase_view(p: Pose, level: f32, low_bow: bool) -> (Vec3, Vec3) {
    let forward = Vec2::from_angle(p.heading);
    let starboard = Vec2::new(forward.y, -forward.x);
    if low_bow {
        let eye = p.center + 8.0 * forward + 7.0 * starboard;
        let target = p.center - 2.0 * forward;
        return (eye.extend(level + 2.15), target.extend(level + 0.15));
    }
    let eye = p.center - 15.0 * forward + 4.5 * starboard;
    let target = p.center - 3.25 * forward;
    (eye.extend(level + 6.2), target.extend(level + 0.1))
}

/// The chase camera and the terse update use the same pose and water level.
pub(super) fn update(world: &mut World, time: f32, mode: &str) -> Option<(Vec3, Vec3)> {
    let handle = world.main_region?;
    let info = world.regions.get(&handle)?.info.as_ref()?;
    let level = info.water_height;
    static EPOCH: OnceLock<f32> = OnceLock::new();
    let has = |word| mode.split(':').any(|part| part == word);
    let p = if has("boat-7mph") {
        reference_pose(time, 7.0)
    } else if has("boat-21mph") {
        reference_pose(time, 21.0)
    } else {
        drive_pose(time - EPOCH.get_or_init(|| time), has("fast-boat"))
    };
    let view = if has("side-view") {
        let forward = Vec2::from_angle(p.heading);
        let eye = p.center + forward * 1.5 + forward.perp() * 8.0;
        (eye.extend(level + 1.25), p.center.extend(level + 0.18))
    } else {
        chase_view(p, level, has("bow-view"))
    };
    let roll = if has("heeled") { contact_heel(p) } else { 0.0 };
    let rotation = Quat::from_rotation_z(p.heading) * Quat::from_rotation_x(roll);
    let key = ObjKey {
        region: handle,
        local_id: HULL_ID,
    };
    if world.objects.index_of(&key).is_none() {
        world.apply(NetEvent::ObjectUpdates {
            handle,
            objects: fixtures(p, level, rotation),
        });
        return Some(view);
    }
    world.apply(NetEvent::TerseUpdates {
        handle,
        updates: vec![TerseUpdate {
            local_id: HULL_ID,
            state: 0,
            is_avatar: false,
            foot_plane: None,
            position: p.center.extend(level - 0.18),
            velocity: rotation * Vec3::X * p.speed,
            rotation,
            acceleration: Vec3::ZERO,
            angular_velocity: Vec3::Z * p.yaw_rate,
            texture_entry: None,
        }],
    });
    Some(view)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn test_boat_banks_inward_only_during_turns() {
        let mut sample = pose(0.0);
        sample.speed = 9.38;
        sample.yaw_rate = sample.speed / RADIUS;
        assert_eq!(contact_heel(sample), 0.0);
        sample.heading += FRAC_PI_2;
        assert!((contact_heel(sample) + 0.30).abs() < 1.0e-5);
        sample.yaw_rate = 0.0;
        assert_eq!(contact_heel(sample), 0.0);
    }

    #[test]
    fn boat_moves_turns_and_rests_without_resetting_its_trail() {
        let start = pose(0.0);
        assert_eq!(start.center, Vec2::new(28.0, 164.0));
        for second in 14..24 {
            let held = pose(second as f32);
            assert_eq!(held.speed, 0.0);
            assert!(held.center.distance(Vec2::new(14.0, 186.0)) < 0.001);
        }
        for i in 0..4800 {
            let t = i as f32 * 0.01;
            let a = pose(t);
            let b = pose(t + 0.01);
            let v = (b.center - a.center) / 0.01;
            assert!(v.distance(Vec2::from_angle(a.heading) * a.speed) < 0.04, "time {t}");
        }
        assert_eq!(start.center, pose(48.0).center);
        assert!(pose(9.0).yaw_rate > 0.0);
    }
    #[test]
    fn fast_demo_keeps_velocity_in_sync_and_waits_at_the_turn() {
        for (fast_time, normal_time) in [(2.5, 5.0), (5.0, 10.0), (18.0, 26.0)] {
            let fast = drive_pose(fast_time, true);
            let normal = pose(normal_time);
            assert_eq!(fast.center, normal.center);
            assert_eq!(fast.speed, 2.0 * normal.speed);
            assert_eq!(fast.yaw_rate, 2.0 * normal.yaw_rate);
        }
        for t in [7.0, 10.0, 16.99] {
            let stopped = drive_pose(t, true);
            assert_eq!(stopped.speed, 0.0);
            assert_eq!(stopped.center, pose(MOVE).center);
        }
    }

    #[test]
    fn measured_speed_runs_share_a_course_and_hold_at_the_end() {
        let cruise = (STRAIGHT + PI * RADIUS) / (MOVE - RAMP);
        for mph in [7.0, 21.0] {
            let speed = mph * 0.44704;
            let rate = speed / cruise;
            let p = |course_time| reference_pose(RECORD_PREROLL + course_time, mph);
            assert_eq!(reference_pose(0.0, mph).center, pose(0.0).center);
            assert_eq!(reference_pose(1.95, mph).speed, 0.0);
            for phase in [4.0, 6.0, 9.0, 10.0] {
                let t = phase / rate;
                let a = p(t);
                assert!(a.center.distance(pose(phase).center) < 0.001);
                assert!((a.speed - speed).abs() < 0.001);
                let measured = (p(t + 0.001).center - p(t - 0.001).center) / 0.002;
                assert!(measured.distance(Vec2::from_angle(a.heading) * speed) < 0.03);
            }
            let stop = MOVE / rate;
            for t in [stop + 0.1, stop + 5.0, stop + 9.9] {
                assert!(p(t).center.distance(pose(MOVE).center) < 0.001);
                assert!(p(t).speed < 0.001);
            }
            assert!(p(stop + HOLD + 0.3).speed > 0.0);
        }
    }

    #[test]
    fn stern_camera_tracks_the_hull_through_the_turn_and_stays_still_during_the_hold() {
        for t in [0.0, 5.75, 10.0, 14.0, 21.5, 32.0] {
            let p = pose(t);
            let (eye, target) = chase_view(p, 23.0, false);
            let forward = Vec2::from_angle(p.heading);
            let delta = eye.truncate() - p.center;
            assert!((delta.dot(forward) + 15.0).abs() < 0.001);
            assert!((delta.dot(-forward.perp()) - 4.5).abs() < 0.001);
            assert!((target.truncate() + forward * 3.25).distance(p.center) < 0.001);
            assert_eq!((eye.z, target.z), (29.2, 23.1));
            let (bow_eye, bow_target) = chase_view(p, 23.0, true);
            let bow_offset = bow_eye.truncate() - p.center;
            assert!((bow_offset.dot(forward) - 8.0).abs() < 0.001);
            assert!((bow_offset.dot(-forward.perp()) - 7.0).abs() < 0.001);
            assert_eq!((bow_eye.z, bow_target.z), (25.15, 23.15));
        }
        assert_eq!(chase_view(pose(14.0), 20.0, false), chase_view(pose(21.5), 20.0, false));
    }

    #[test]
    fn wake_fixture_drives_one_physical_linkset_past_a_fixed_piling() {
        let p = pose(4.0);
        let objects = fixtures(p, 20.0, Quat::from_rotation_z(p.heading));
        assert_eq!(objects.len(), 8);
        assert_eq!(objects[0].local_id, HULL_ID);
        assert_ne!(objects[0].update_flags & FLAGS_USE_PHYSICS, 0);
        assert_eq!(objects[0].scale, Vec3::new(6.0, 2.2, 0.5));
        assert!(objects[1..6].iter().all(|o| o.parent_id == HULL_ID));
        assert!(objects[6..].iter().all(|o| o.parent_id == 0 && o.velocity == Vec3::ZERO));
    }
}

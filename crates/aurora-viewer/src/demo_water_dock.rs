//! Offline dock and linked vehicle. The same scene collectors used on the grid
//! receive ordinary objects, animated skeleton poses and terse transform updates.
use super::super::{action_avatar, prim, shape, te};
use crate::{
    build::edits::FLAGS_USE_PHYSICS,
    world::{World, objects::ObjKey},
};
use aurora_net::{
    NetEvent,
    objects::{ObjectUpdate, TerseUpdate},
};
use aurora_prim::params::{LL_PCODE_PATH_LINE, LL_PCODE_PROFILE_CIRCLE, LL_PCODE_PROFILE_SQUARE};
use glam::{Quat, Vec3};
use std::sync::Arc;
use uuid::Uuid;

const AVATAR: u32 = 99710;
const CAR: u32 = 99720;
const PIER: u32 = 99700;

pub(super) fn enabled(mode: &str) -> bool {
    mode.split(':').any(|part| part == "dock-contact")
}

pub(super) fn view(mode: &str) -> (Vec3, Vec3) {
    if mode.contains("car-") {
        (Vec3::new(120.5, 164.6, 22.8), Vec3::new(115.6, 170.0, 20.04))
    } else {
        (Vec3::new(121.0, 169.0, 21.7), Vec3::new(118.0, 173.6, 20.12))
    }
}

pub(super) fn bed(x: f32, level: f32) -> f32 {
    let shelf = ((x - 117.) / 2.).clamp(0., 1.);
    level + ((x - 120.1) / 4.5 - 1.35 * (1. - shelf * shelf * (3. - 2. * shelf))).clamp(-6., 2.5)
}

fn solid(id: u32, pos: Vec3, scale: Vec3, rotation: Quat, round: bool, color: [f32; 4]) -> ObjectUpdate {
    let profile = if round { LL_PCODE_PROFILE_CIRCLE } else { LL_PCODE_PROFILE_SQUARE };
    prim(
        id,
        pos,
        rotation,
        scale,
        shape(LL_PCODE_PATH_LINE, profile, 100, 0, 0),
        te(color, 0, false, 0.),
        Default::default(),
        "",
    )
}

fn pier(level: f32) -> Vec<ObjectUpdate> {
    let mut objects = vec![solid(
        PIER,
        Vec3::new(116.5, 175.0, level + 1.13),
        Vec3::new(1.2, 5.5, 0.20),
        Quat::IDENTITY,
        false,
        [0.46, 0.30, 0.20, 1.],
    )];
    for (i, (x, y, d)) in [
        (115.99, 172.65, 0.23),
        (117.01, 172.65, 0.32),
        (115.99, 177.35, 0.23),
        (117.01, 177.35, 0.32),
    ]
    .into_iter()
    .enumerate()
    {
        let mut post = solid(
            PIER + 1 + i as u32,
            Vec3::new(x, y, level - 0.65) - objects[0].position,
            Vec3::new(d, d, 3.45),
            Quat::IDENTITY,
            true,
            [0.31, 0.19, 0.095, 1.],
        );
        post.parent_id = PIER;
        objects.push(post);
    }
    objects
}

fn car(position: Vec3, rotation: Quat) -> Vec<ObjectUpdate> {
    let mut body = solid(CAR, position, Vec3::new(4.4, 1.8, 0.62), rotation, false, [0.18, 0.32, 0.43, 1.]);
    body.update_flags |= FLAGS_USE_PHYSICS;
    let mut parts = vec![
        body,
        solid(
            CAR + 1,
            Vec3::new(-0.18, 0., 0.49),
            Vec3::new(2.25, 1.60, 0.61),
            Quat::IDENTITY,
            false,
            [0.27, 0.36, 0.39, 1.],
        ),
    ];
    for (i, (x, y)) in [(-1.36, -0.85), (-1.36, 0.85), (1.35, -0.85), (1.35, 0.85)].into_iter().enumerate() {
        parts.push(solid(
            CAR + 2 + i as u32,
            Vec3::new(x, y, -0.28),
            Vec3::new(0.66, 0.66, 0.23),
            Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
            true,
            [0.12, 0.12, 0.13, 1.],
        ));
    }
    for part in &mut parts[1..] {
        part.parent_id = CAR;
    }
    parts
}

fn car_pose(time: f32, level: f32, slow: bool) -> (Vec3, Vec3, Quat) {
    let duration = if slow { 7.5 } else { 0.85 };
    let t = time.rem_euclid(9.0 + duration);
    let progress = ((t - 3.) / duration).clamp(0., 1.);
    // Keep the leading end seaward of the shallow shelf and clear of the deck.
    let start = Vec3::new(114.2, 170., level + 2.2);
    let delta = Vec3::new(2.4, 0., -3.25);
    // The last five seconds lift the fixture clear; history naturally ends
    // while airborne. Position is continuous at the cycle boundary.
    if t >= 4. + duration {
        let rise = ((t - 4. - duration) / 5.).clamp(0., 1.);
        return (start + delta * (1. - rise), -delta / 5., Quat::from_rotation_y(0.21));
    }
    let moving = t > 3. && t < 3. + duration;
    (
        start + delta * progress,
        if moving { delta / duration } else { Vec3::ZERO },
        Quat::from_rotation_y(0.21),
    )
}

pub(super) fn update(world: &mut World, time: f32, mode: &str) {
    let Some(handle) = world.main_region else { return };
    let Some(level) = world.regions.get(&handle).and_then(|r| r.info.as_ref()).map(|r| r.water_height) else {
        return;
    };
    if world
        .objects
        .index_of(&ObjKey {
            region: handle,
            local_id: PIER,
        })
        .is_none()
    {
        world.apply(NetEvent::ObjectUpdates {
            handle,
            objects: pier(level),
        });
    }
    let vehicle = mode.contains("car-");
    let id = if vehicle { CAR } else { AVATAR };
    let (pos, vel, rot) = if vehicle {
        car_pose(time, level, mode.contains("car-slow"))
    } else if mode.contains("parts-hands") {
        (Vec3::new(118.9, 173., level - 0.27), Vec3::ZERO, Quat::IDENTITY)
    } else {
        let phase = time * 0.63;
        (
            Vec3::new(119. + 0.72 * phase.sin(), 173., level + 0.66),
            Vec3::X * 0.454 * phase.cos(),
            Quat::IDENTITY,
        )
    };
    if world
        .objects
        .index_of(&ObjKey {
            region: handle,
            local_id: id,
        })
        .is_none()
    {
        let objects = if vehicle {
            car(pos, rot)
        } else {
            let mut actor = action_avatar(false);
            actor.local_id = id;
            actor.full_id = Uuid::from_u128(id as u128);
            actor.position = pos;
            actor.rotation = rot;
            if let Some(textures) = actor.texture_entry.as_mut()
                && let Some(skirt) = Arc::make_mut(textures).faces.get_mut(19)
            {
                skirt.texture = crate::scene::avatar::IMG_INVISIBLE;
            }
            vec![actor]
        };
        world.apply(NetEvent::ObjectUpdates { handle, objects });
        if !vehicle {
            world.apply(NetEvent::AvatarAnimations {
                sources: Vec::new(),
                avatar: Uuid::from_u128(id as u128),
                anims: vec![(super::CONTACT_ANIM, 1)],
            });
        }
    } else {
        world.apply(NetEvent::TerseUpdates {
            handle,
            updates: vec![TerseUpdate {
                local_id: id,
                state: 0,
                is_avatar: !vehicle,
                foot_plane: None,
                position: pos,
                velocity: vel,
                rotation: rot,
                acceleration: Vec3::ZERO,
                angular_velocity: Vec3::ZERO,
                texture_entry: None,
            }],
        });
    }
}

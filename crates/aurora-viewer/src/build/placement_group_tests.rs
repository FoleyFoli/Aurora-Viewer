use super::*;
use crate::ui::context::flags::{OBJECT_MODIFY, OBJECT_MOVE};

fn floor(x: f32) -> f32 {
    (x - 96.).max(0.) * 0.25
}
fn source(n: usize) -> Vec3 {
    let x = 64. + 2. * (n % 10) as f32;
    Vec3::new(x, 64. + 2. * (n / 10) as f32, floor(x) + 0.5)
}
fn id(n: usize) -> Uuid {
    Uuid::from_u128(0xABC1_0000_0000_0000 + n as u128)
}
pub(in crate::build) fn fixture(count: usize) -> (World, Scene, PlacementGroup, Vec<usize>) {
    use std::sync::Arc;
    let (mut world, scene, front, _) = crate::scene::picking::tests::indexed_scene_with_two_objects();
    let model = super::super::replace::demo_update(world.objects.get(front).unwrap());
    let handle = world.main_region.unwrap();
    let mut objs = Vec::new();
    for n in 0..=count {
        let mut o = model.clone();
        o.full_id = id(n);
        o.local_id = 500_000 + n as u32;
        o.parent_id = if n == count { 500_000 } else { 0 };
        o.position = if n == count { Vec3::X } else { source(n) };
        o.scale = Vec3::ONE;
        o.rotation = Quat::IDENTITY;
        o.update_flags = OBJECT_MOVE | OBJECT_MODIFY | OBJECT_YOU_OWNER;
        o.owner_id = world.agent_id;
        objs.push(o);
    }
    world.apply(aurora_net::NetEvent::ObjectUpdates { handle, objects: objs });
    world.parcel = Some(Arc::new(aurora_net::ParcelInfo {
        local_id: 91,
        owner_id: world.agent_id,
        sim_total_prims: 200,
        sim_max_prims: 800,
        bitmap: vec![255; 512],
        ..Default::default()
    }));
    let map = &mut world.regions.get_mut(&handle).unwrap().heightmap;
    for py in 0..16 {
        for px in 0..16 {
            let h: Vec<_> = (0..256).map(|i| floor((px * 16 + i % 16) as f32)).collect();
            map.apply_patch(px, py, 16, &h);
        }
    }
    let indices: Vec<_> = (0..=count).map(|i| world.objects.index_of_uuid(&id(i)).unwrap()).collect();
    let mut g = PlacementGroup::default();
    for &i in &indices[..count] {
        assert!(g.select(&world, Some(i), true))
    }
    (world, scene, g, indices)
}

#[test]
fn continuous_group_preview_moves_fifty_roots_locally_and_commits_three_packets() {
    let (world, scene, mut group, indices) = fixture(50);
    let start = Instant::now();
    let before = group.snapshot(&world);
    assert_eq!(before.len(), 51);
    assert!(group.begin_at(&world, start, source(0)));
    group.scale = 1.25;
    for frame in 0..61 {
        let ray = (Vec3::new(64. + frame as f32 * 0.5, 64., 40.), Vec3::NEG_Z);
        assert!(group.update(&world, &scene, ray, 80., SurfaceMode::Terrain, true, start));
        assert_eq!(group.poses().len(), 51);
    }
    assert_eq!(before, group.snapshot(&world));
    let poses = group.poses();
    let at = |i| {
        poses
            .iter()
            .find(|(index, _, _)| *index == i)
            .unwrap()
            .2
            .to_scale_rotation_translation()
    };
    let (_, left, _) = at(indices[0]);
    let (_, right, _) = at(indices[9]);
    assert!((left * Vec3::Z).abs_diff_eq(Vec3::Z, 0.001));
    assert!((right * Vec3::Z).abs_diff_eq(Vec3::new(-0.25, 0., 1.).normalize(), 0.001));
    assert!((at(indices[0]).2.distance(at(indices[50]).2) - 1.25).abs() < 0.001);
    let commands = group.commit_result(&world).unwrap();
    let mut ids = HashSet::new();
    let mut counts = Vec::new();
    for cmd in commands {
        let BuildCmd::Transform { updates, .. } = cmd else {
            panic!("unexpected simulator command")
        };
        assert!(
            updates
                .iter()
                .all(|u| u.linked && u.uniform && u.scale.is_some() && ids.insert(u.local_id))
        );
        counts.push(updates.len());
    }
    assert_eq!(counts, [24, 24, 2]);
    assert_eq!(ids.len(), 50);
    assert!(!ids.contains(&500_050));
    assert_eq!(group.count(), 50);
    assert!(!group.active());
}

#[test]
fn unchanged_lift_and_cancel_preserve_installed_objects_and_adjustments_are_explicit() {
    let (world, scene, mut group, ids) = fixture(2);
    let now = Instant::now();
    let source = group.snapshot(&world);
    assert!(group.begin_at(&world, now, Vec3::new(64., 64., 10.)));
    assert!(group.update(
        &world,
        &scene,
        (Vec3::new(85., 64., 50.), Vec3::NEG_Z),
        80.,
        SurfaceMode::Terrain,
        false,
        now
    ));
    assert_eq!(group.target_snapshot(), source);
    assert!(group.commit_result(&world).unwrap().is_empty());
    assert!(group.begin(&world, now));
    group.rotation = 90.;
    group.offset = 1.;
    group.scale = 2.;
    assert!(group.update_in_place(&world, &scene, SurfaceMode::Terrain, false, now));
    for (n, y) in [(0, 62.), (1, 66.)] {
        let root = group.poses().iter().find(|(index, _, _)| *index == ids[n]).unwrap().2;
        let (size, q, p) = root.to_scale_rotation_translation();
        assert!(size.abs_diff_eq(Vec3::splat(2.), 0.001));
        assert!((q * Vec3::X).abs_diff_eq(Vec3::Y, 0.001));
        assert!(p.abs_diff_eq(Vec3::new(65., y, 2.), 0.001), "{p:?}");
    }
    group.cancel();
    assert!(group.poses().is_empty());
    assert_eq!(source, group.snapshot(&world));
    assert_eq!([group.offset, group.rotation, group.scale], [0., 0., 1.]);
    group.randomize_scale(125, 125);
    assert_eq!(group.scale, 1.25);
}

#[test]
fn shared_scope_still_requires_effective_move_and_modify_and_rechecks_before_apply() {
    let (mut world, scene, mut group, ids) = fixture(2);
    let now = Instant::now();
    group.clear();
    world.objects.get_mut(ids[1]).unwrap().update_flags = OBJECT_MOVE;
    assert!(!group.select(&world, Some(ids[1]), false));
    group.set_shared(&world, true);
    assert!(group.select(&world, Some(ids[1]), false));
    assert!(!group.can_scale(&world));
    assert!(group.begin(&world, now));
    group.scale = 2.;
    assert!(!group.update_in_place(&world, &scene, SurfaceMode::Terrain, false, now));
    assert_eq!(group.issue, Some(GroupIssue::Scale));
    assert!(group.commit_result(&world).is_err());
    group.cancel();
    assert!(group.select(&world, Some(ids[0]), true));
    assert!(group.begin(&world, now));
    group.offset = 1.;
    assert!(group.update_in_place(&world, &scene, SurfaceMode::Terrain, false, now));
    world.objects.get_mut(ids[1]).unwrap().update_flags = 0;
    assert!(group.commit_result(&world).is_err());
    group.set_shared(&world, false);
    assert_eq!(group.count(), 1);
    assert!(!group.active());
}

#[test]
fn changed_linked_child_and_unresolved_parcel_cancel_the_whole_commit() {
    let (mut world, scene, mut group, ids) = fixture(2);
    let now = Instant::now();
    assert!(group.begin(&world, now));
    group.offset = 0.1;
    assert!(group.update_in_place(&world, &scene, SurfaceMode::Terrain, false, now));
    world.objects.get_mut(ids[2]).unwrap().position += Vec3::X;
    assert!(matches!(group.commit_result(&world), Err(GroupIssue::Changed)));
    group.cancel();
    assert!(group.begin(&world, now));
    group.attach_to_cursor();
    let route = (Vec3::new(400., 400., 100.), Vec3::NEG_Z);
    assert!(!group.update(&world, &scene, route, 200., SurfaceMode::Terrain, false, now));
    assert!(group.commit_result(&world).is_err());
}

#[test]
fn rapid_second_gesture_waits_only_for_the_edited_linkset_and_all_scaled_children() {
    let (mut world, scene, mut group, ids) = fixture(2);
    let now = Instant::now();
    assert!(group.select(&world, Some(ids[0]), false));
    assert!(group.begin(&world, now));
    group.scale = 1.5;
    assert!(group.update_in_place(&world, &scene, SurfaceMode::Terrain, false, now));
    let target = group.target_snapshot().to_vec();
    assert!(!group.commit_result(&world).unwrap().is_empty());
    assert!(!group.begin(&world, now));
    assert_eq!(group.issue, Some(GroupIssue::AwaitingEcho));
    assert!(group.select(&world, Some(ids[1]), false));
    assert!(group.begin(&world, now));
    group.cancel();
    assert!(group.select(&world, Some(ids[0]), false));
    for (id, key, pos, rot, size) in target {
        let index = world.objects.index_of(&key).unwrap();
        let o = world.objects.get_mut(index).unwrap();
        assert_eq!(o.full_id, id);
        o.position = pos;
        o.rotation = rot;
        o.scale = size;
        if index == ids[0] {
            assert!(!group.begin(&world, now));
        }
    }
    assert!(group.begin(&world, now));
    group.offset = 1.;
    assert!(group.update_in_place(&world, &scene, SurfaceMode::Terrain, false, now));
    assert!(!group.commit_result(&world).unwrap().is_empty());
    assert!(!group.begin(&world, now));
    // A simulator rejection or missing echo must not lock out further edits.
    assert!(group.begin(&world, Instant::now() + ECHO_TIMEOUT));
}

fn position(group: &PlacementGroup, id: Uuid) -> Vec3 {
    group.target_snapshot().iter().find(|row| row.0 == id).unwrap().2
}

#[test]
fn free_group_at_a_corner_keeps_spacing_children_and_packet_targets() {
    let (world, scene, mut group, indices) = fixture(2);
    let now = Instant::now();
    let down = |x, y| (Vec3::new(x, y, 50.), Vec3::NEG_Z);
    assert!(group.begin_at(&world, now, source(0)));
    assert!(group.update(&world, &scene, down(64., 64.), 100., None, false, now));
    assert!(group.update(&world, &scene, down(350., 300.), 100., None, false, now));
    let a = position(&group, id(0));
    let b = position(&group, id(1));
    assert!(b.x < 256. && b.x > 255.99);
    assert!(a.y < 256. && a.y > 255.99);
    assert!((b - a).abs_diff_eq(source(1) - source(0), 0.0001));
    assert_eq!(position(&group, id(2)), Vec3::X);
    assert!(
        group
            .poses()
            .iter()
            .find(|p| p.0 == indices[2])
            .unwrap()
            .2
            .w_axis
            .truncate()
            .abs_diff_eq(a + Vec3::X, 0.0001)
    );

    // Still past the east edge, pulling back south slides the entire row.
    assert!(group.update(&world, &scene, down(350., 88.), 100., None, false, now));
    assert!(position(&group, id(1)).abs_diff_eq(Vec3::new(b.x, 88., b.z), 0.0001));
    let targets = [position(&group, id(0)), position(&group, id(1))];
    let commands = group.commit_result(&world).unwrap();
    let [BuildCmd::Transform { updates, .. }] = commands.as_slice() else {
        panic!("one group packet")
    };
    assert_eq!(updates.len(), 2);
    for (update, expected) in updates.iter().zip(targets) {
        assert!(update.position.unwrap().abs_diff_eq(expected, 0.0001));
        assert!(update.linked && update.scale.is_none());
    }
    assert_eq!(world.objects.get(indices[0]).unwrap().position, source(0));
}

#[test]
fn different_member_heights_get_one_vertical_limit_for_the_formation() {
    let (mut world, scene, mut group, indices) = fixture(2);
    let now = Instant::now();
    world.objects.get_mut(indices[0]).unwrap().position.z = 4090.;
    world.objects.get_mut(indices[1]).unwrap().position.z = 4094.;
    assert!(group.begin(&world, now));
    group.offset = 50.;
    assert!(group.update_in_place(&world, &scene, None, false, now));
    assert_eq!(position(&group, id(0)).z, 4092.);
    assert_eq!(position(&group, id(1)).z, 4096.);
    group.cancel();
    world.objects.get_mut(indices[0]).unwrap().position.z = 1.;
    world.objects.get_mut(indices[1]).unwrap().position.z = 5.;
    assert!(group.begin(&world, now));
    group.offset = -100.;
    assert!(group.update_in_place(&world, &scene, None, false, now));
    let a = position(&group, id(0));
    let b = position(&group, id(1));
    assert!((a.z + 0.5 * Vec3::ONE.length()).abs() < 0.0001);
    assert!((b - a).abs_diff_eq(Vec3::new(2., 0., 4.), 0.0001));
}

#[test]
fn changing_from_free_to_terrain_previews_grounding_and_free_restores_installed_pose() {
    let (mut world, scene, mut group, indices) = fixture(2);
    let now = Instant::now();
    world.objects.get_mut(indices[0]).unwrap().position.z = 15.;
    world.objects.get_mut(indices[1]).unwrap().position.z = 22.;
    let before = group.snapshot(&world);
    assert!(group.begin(&world, now));
    group.align();
    assert!(group.update_in_place(&world, &scene, SurfaceMode::Terrain, false, now));
    assert!((position(&group, id(0)).z - 0.5).abs() < 0.001);
    assert!((position(&group, id(1)).z - 0.5).abs() < 0.001);
    assert!(group.update_in_place(&world, &scene, None, false, now));
    assert_eq!(group.target_snapshot(), before.as_slice());
    assert!(group.commit_result(&world).unwrap().is_empty());
}

#[test]
fn formation_too_wide_for_its_region_and_blocked_parcel_refuse_all_packets() {
    let (mut world, scene, mut group, ids) = fixture(2);
    let now = Instant::now();
    world.objects.get_mut(ids[0]).unwrap().position.x = 5.;
    world.objects.get_mut(ids[1]).unwrap().position.x = 248.;
    assert!(group.begin(&world, now));
    group.scale = 2.;
    assert!(!group.update_in_place(&world, &scene, None, false, now));
    assert_eq!(group.issue, Some(GroupIssue::Region));
    assert!(group.commit_result(&world).is_err());
    group.cancel();
    world.parcel = None;
    assert!(group.begin(&world, now));
    assert!(group.update(&world, &scene, (Vec3::new(20., 64., 40.), Vec3::NEG_Z), 100., None, false, now));
    assert!(!group.update(&world, &scene, (Vec3::new(40., 64., 40.), Vec3::NEG_Z), 100., None, false, now));
    assert_eq!(group.issue, Some(GroupIssue::Parcel));
    assert!(group.commit_result(&world).is_err());
}

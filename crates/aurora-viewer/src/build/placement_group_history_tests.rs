use super::*;
use crate::build::placement_group::tests::fixture;
use crate::build::placer_surface::SurfaceMode;
use crate::ui::context::flags::{OBJECT_MODIFY, OBJECT_MOVE};

fn make_step(scale: f32) -> (World, Step, Vec<usize>) {
    let (world, scene, mut group, indices) = fixture(2);
    let before = group.snapshot(&world);
    let now = Instant::now();
    assert!(group.begin(&world, now));
    group.offset = 0.5;
    group.scale = scale;
    assert!(group.update_in_place(&world, &scene, SurfaceMode::Terrain, false, now));
    let members = before
        .into_iter()
        .zip(group.target_snapshot())
        .map(|((id, key, pos, rot, scale), (_, _, ap, ar, az))| Member {
            key,
            id,
            parent: world.objects.get(world.objects.index_of(&key).unwrap()).unwrap().parent_id,
            before: Pose { pos, rot, scale },
            after: Pose {
                pos: *ap,
                rot: *ar,
                scale: *az,
            },
        })
        .collect();
    let packets = group
        .commit_result(&world)
        .unwrap()
        .into_iter()
        .map(|c| {
            if let BuildCmd::Transform { handle, updates } = c {
                (handle, updates)
            } else {
                panic!("expected transform")
            }
        })
        .collect();
    let agent = world.agent_id;
    (
        world,
        Step {
            when: now,
            agent,
            members,
            packets,
        },
        indices,
    )
}

fn reflect(world: &mut World, step: &Step, after: bool) {
    for m in &step.members {
        let p = if after { m.after } else { m.before };
        let index = world.objects.index_of(&m.key).unwrap();
        let o = world.objects.get_mut(index).unwrap();
        o.position = p.pos;
        o.rotation = p.rot;
        o.scale = p.scale;
    }
}

fn make_full(world: &mut World) {
    let parcel = std::sync::Arc::make_mut(world.parcel.as_mut().unwrap());
    parcel.sim_total_prims = parcel.sim_max_prims;
}

#[test]
fn undo_and_redo_keep_original_changed_fields_and_current_scope() {
    let (mut world, step, indices) = make_step(1.);
    reflect(&mut world, &step, true);
    world.objects.get_mut(indices[1]).unwrap().update_flags = OBJECT_MOVE;
    assert!(matches!(step.commands(&world, false, false), Err(GroupIssue::Permission)));
    let source_agent = world.agent_id;
    world.agent_id = Uuid::new_v4();
    assert!(matches!(step.commands(&world, false, true), Err(GroupIssue::Permission)));
    world.agent_id = source_agent;
    for redo in [false, true] {
        reflect(&mut world, &step, !redo);
        let cmds = step.commands(&world, redo, true).unwrap();
        let [BuildCmd::Transform { updates, .. }] = cmds.as_slice() else {
            panic!("one region command expected")
        };
        assert_eq!(updates.len(), 2);
        for u in updates {
            let m = step.members.iter().find(|m| m.key.local_id == u.local_id).unwrap();
            assert_eq!(u.position, Some(if redo { m.after.pos } else { m.before.pos }));
            assert!(u.rotation.is_none() && u.scale.is_none() && u.linked && !u.uniform);
        }
    }
}

#[test]
fn history_rejects_changed_children_uuid_parent_and_topology() {
    let (mut world, mut step, ids) = make_step(1.);
    reflect(&mut world, &step, true);
    world.objects.get_mut(ids[2]).unwrap().position += Vec3::Y;
    assert!(matches!(step.commands(&world, false, false), Err(GroupIssue::Changed)));
    reflect(&mut world, &step, true);
    let m = step.members.iter_mut().find(|m| m.parent != 0).unwrap();
    m.id = Uuid::new_v4();
    assert!(matches!(step.commands(&world, false, false), Err(GroupIssue::Changed)));
    let (mut world, mut step, _) = make_step(1.);
    reflect(&mut world, &step, true);
    let child = step.members.iter().position(|m| m.parent != 0).unwrap();
    step.members[child].parent += 1;
    assert!(matches!(step.commands(&world, false, false), Err(GroupIssue::Changed)));
    // A newly attached child is not covered by the saved record set.
    step.members.remove(child);
    assert!(matches!(step.commands(&world, false, false), Err(GroupIssue::Changed)));
}

#[test]
fn history_blocks_growth_on_full_land_but_accepts_shrink_with_modify() {
    let (mut world, step, ids) = make_step(0.5);
    make_full(&mut world);
    reflect(&mut world, &step, true);
    assert!(matches!(step.commands(&world, false, false), Err(GroupIssue::Scale)));
    reflect(&mut world, &step, false);
    assert!(step.commands(&world, true, false).is_ok());
    world.objects.get_mut(ids[1]).unwrap().update_flags = OBJECT_MOVE;
    assert!(matches!(step.commands(&world, true, true), Err(GroupIssue::Permission)));
    world.objects.get_mut(ids[1]).unwrap().update_flags |= OBJECT_MODIFY;
    assert!(step.commands(&world, true, true).is_ok());
}

#[test]
fn scene_builder_select_body_drag_commits_existing_roots_on_release_in_a_draft_session() {
    use crate::build::{BuildSettings, Mods, Tool, geom::Cam};
    for count in [1, 2] {
        let (mut world, scene, group, indices) = fixture(count);
        let mut tool = BuildTool::default();
        tool.open_build(Tool::ObjectPlacer);
        tool.use_memory_draft(&world);
        tool.enter_arrange_select(&world);
        tool.placement_group = group;
        tool.placement_group.enabled = true;
        tool.placement_group_input.surface = Some(SurfaceMode::Terrain);
        let at = world.objects.get(indices[0]).unwrap().position;
        let eye = at + 24. * Vec3::Z;
        world.agent.position = eye;
        let proj = glam::camera::rh::proj::directx::perspective_infinite_reverse(1., 1., 0.1);
        let view = glam::camera::rh::view::look_at_mat4(eye, at, Vec3::Y);
        tool.cam = Cam::new(eye, at, proj * view, 1., 600., 600., 1.);
        let settings = BuildSettings::default();
        let mods = Mods::default();
        if count == 2 {
            // Choosing Scene Surface in the panel leaves an alignment preview
            // open. The next drag on the selected body must still be accepted.
            tool.placement_group_input.surface = Some(SurfaceMode::Scene);
            assert!(tool.begin_group_panel_edit(&world));
            tool.placement_group.align();
            tool.placement_group_hover(&world, &settings, Some(&scene), (300., 300.), false);
        }
        tool.placement_group_press(&world, &settings, Some(indices[0]), Some(at), (300., 300.), mods);
        tool.placement_group_hover(&world, &settings, Some(&scene), (325., 300.), false);
        assert!(tool.placement_group.active());
        assert!(tool.out.is_empty());
        tool.placement_group_release(&world, &settings, Some(&scene), (350., 300.), mods);
        assert!(!tool.placement_group.active());
        assert!(!tool.placement_group_input.carrying());
        assert_eq!(tool.placement_group.count(), count);
        let step = tool.object_placer.history.groups.undo.back().expect("one undoable move");
        assert_eq!(step.packets.iter().map(|(_, updates)| updates.len()).sum::<usize>(), count);
        assert_eq!(tool.out.len(), 1);
        reflect(&mut world, step, true);
        assert!(tool.undo_selected_live_group(&world, false));
        assert_eq!(tool.object_placer.history.groups.redo.len(), 1);
        assert!(tool.draft_book.as_ref().unwrap().entries().is_empty());
    }
}

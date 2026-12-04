// Runs in object_placer::tests. Harness pumps Aurora's normal BuildCmds
// through its local simulator, capturing actual rez/transform/delete counts.
fn saved_entries(h: &mut Harness, count: usize) -> Vec<uuid::Uuid> {
    use crate::build::local_draft::DraftEntry;
    h.tool.use_memory_draft(&h.world);
    let entries = (0..count)
        .map(|n| {
            DraftEntry::new(
                if n % 2 == 0 { h.first } else { h.second },
                (h.point + Vec3::new(n as f32 * 1.25, 0., n as f32 * 0.25)).to_array(),
                Quat::from_rotation_z(0.25 + n as f32 * 0.1).to_array(),
                [1.; 3],
                None,
            )
        })
        .collect();
    // Persist ordinary inventory placements through the Direct/Brush entry point.
    h.tool.set_draft_aims(&h.world, entries);
    assert!(h.tool.save_draft_aims(&h.world, None));
    h.tool.draft_book.as_ref().unwrap().entries().iter().map(|e| e.id).collect()
}

fn draft_frame(h: &mut Harness) {
    h.now += Duration::from_millis(100);
    h.tool.advance_draft_publish(&h.world, &BuildSettings::default(), None, h.now);
    h.pump(None);
}

#[test]
fn arrange_local_draft_live_line_journals_before_place_and_retires_only_its_confirmed_members() {
    use crate::build::local_draft::DraftStatus;
    let (mut h, scene, settings) = draft_gesture_fixture();
    h.tool.local_mode = false;
    h.tool.draft_session.held = false;
    h.tool.begin_arrange_line(&h.world);
    let mods = Mods::default();
    let click = |tool: &mut BuildTool, px| {
        tool.arrange_down(&h.world, &settings, &scene, px, mods);
        tool.arrange_up(&h.world, &settings, Some(&scene), px, mods);
    };
    for px in [(280., 360.), (361., 360.)] {
        click(&mut h.tool, px);
    }
    let other = h.tool.active_line_id().unwrap();
    h.tool.begin_new_line(&h.world);
    for px in [(300., 300.), (407., 300.)] {
        click(&mut h.tool, px);
    }
    let chosen = h.tool.active_line_id().unwrap();
    let book = h.tool.draft_book.as_ref().unwrap();
    let members = book.line(chosen).unwrap().members.clone();
    let others = book.line(other).unwrap().members.clone();
    assert!(members.len() > 1);
    let total = book.entries().len();
    assert_eq!(total, members.len() + others.len());
    for _ in 0..10 {
        draft_frame(&mut h);
    }
    assert!(!h.tool.draft_publishing());
    assert_eq!(h.sends, 0);
    h.tool.apply_arrange_line(&h.world, &scene);
    h.tool.apply_arrange_line(&h.world, &scene);
    assert!(h.tool.draft_publishing());
    assert_eq!(h.tool.draft_book.as_ref().unwrap().entries().len(), total);
    let mut partial = false;
    for _ in 0..500 {
        draft_frame(&mut h);
        h.tool.line_refresh(&h.world, &scene);
        let book = h.tool.draft_book.as_ref().unwrap();
        let confirmed = book.summary().published;
        if confirmed > 0 && confirmed < members.len() {
            partial = true;
            assert!(book.line(chosen).is_some());
            assert!(h.tool.arrange_line.as_ref().unwrap().frozen);
        }
        if confirmed == members.len() {
            break;
        }
    }
    let book = h.tool.draft_book.as_ref().unwrap();
    assert!(partial);
    assert_eq!(book.summary().published, members.len());
    assert!(book.line(chosen).is_none());
    assert!(book.line(other).is_some());
    assert!(others.iter().all(|id| book.entry(*id).unwrap().status == DraftStatus::Local));
    assert_eq!(book.entries().len(), total);
    assert_eq!(h.sends + h.duplicates, members.len());
}

#[test]
fn arrange_local_draft_twenty_objects_and_anchor_changes_do_not_send_world_mutations() {
    let mut h = Harness::new();
    saved_entries(&mut h, 20);
    let original = h.tool.draft_book.as_ref().unwrap().entries().to_vec();
    for step in 0..100 {
        let mut moving = original.clone();
        for entry in &mut moving {
            entry.position[1] += step as f32 * 0.01;
        }
        h.tool.set_draft_aims(&h.world, moving);
        let mut drawn = vec![];
        h.tool.arrange_preview_instances(&h.world, &mut drawn);
        assert_eq!(drawn.len(), 40);
        draft_frame(&mut h);
    }
    assert_eq!(h.tool.draft_book.as_ref().unwrap().entries(), original.as_slice());
    assert_eq!((h.sends, h.transforms.len(), h.deletes.len()), (0, 0, 0));
}

#[test]
fn arrange_local_draft_finalize_preserves_item_and_region_pose_for_every_copy() {
    use crate::build::local_draft::DraftStatus;
    let mut h = Harness::new();
    let ids = saved_entries(&mut h, 3);
    h.tool.publish_region_draft(&h.world);
    for _ in 0..300 {
        let completed = h.tool.draft_book.as_ref().unwrap().summary().published;
        draft_frame(&mut h);
        assert!(h.sends + h.duplicates <= completed + 1);
        if !h.tool.draft_publishing() {
            break;
        }
    }
    let book = h.tool.draft_book.as_ref().unwrap();
    assert_eq!(book.summary().published, 3, "{} {}", h.tool.status, h.tool.draft_session.notice);
    let mut roots = HashSet::new();
    for id in ids {
        let e = book.entry(id).unwrap();
        let DraftStatus::Published(root) = e.status else {
            panic!("missing world receipt")
        };
        assert!(roots.insert(root));
        let obj = h.world.objects.get(h.world.objects.index_of_uuid(&root).unwrap()).unwrap();
        assert!(obj.position.abs_diff_eq(Vec3::from_array(e.position), 0.002));
        assert!(obj.rotation.dot(Quat::from_array(e.rotation)).abs() >= 0.99999);
        assert_eq!(obj.key.region, h.world.main_region.unwrap());
        assert_eq!(h.tool.props[&root].item_id, e.item);
    }
    h.tool.publish_region_draft(&h.world);
    draft_frame(&mut h);
    assert_eq!((h.sends, h.duplicates), (2, 1));
    assert!(h.deletes.is_empty());
}

#[test]
fn arrange_local_draft_refuses_exhausted_parcel_without_placing_any_copy() {
    let mut h = Harness::new();
    saved_entries(&mut h, 2);
    let parcel = Arc::make_mut(h.world.parcel.as_mut().unwrap());
    parcel.sim_total_prims = parcel.sim_max_prims;
    h.tool.publish_region_draft(&h.world);
    for _ in 0..200 {
        draft_frame(&mut h);
    }
    assert!(!h.tool.draft_publishing());
    assert_eq!(h.sends, 0);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().summary().local, 2);
    assert!(h.transforms.is_empty() && h.deletes.is_empty());
}

#[test]
fn arrange_local_draft_no_rez_retry_after_lost_reply() {
    use crate::build::local_draft::DraftStatus;
    let mut h = Harness::new();
    let id = saved_entries(&mut h, 2)[0];
    h.tool.publish_region_draft(&h.world);
    // Drop only the simulator reply to the first real rez command.
    let mut dropped = 0;
    for _ in 0..24 {
        h.now += Duration::from_millis(100);
        h.tool.advance_draft_publish(&h.world, &BuildSettings::default(), None, h.now);
        h.tool.out.retain(|cmd| {
            if matches!(cmd, NetCommand::Build(BuildCmd::RezInventory(_))) {
                dropped += 1;
                false
            } else {
                true
            }
        });
        h.pump(None);
        if dropped > 0 {
            break;
        }
    }
    assert_eq!(dropped, 1);
    for _ in 0..180 {
        draft_frame(&mut h);
    }
    assert!(!h.tool.draft_publishing());
    assert_eq!(h.tool.draft_book.as_ref().unwrap().entry(id).unwrap().status, DraftStatus::InFlight);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().summary().published, 1);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().summary().local, 0);
    let transforms = h.transforms.len();
    h.tool.publish_region_draft(&h.world);
    for _ in 0..20 {
        draft_frame(&mut h);
    }
    assert_eq!((h.sends, h.transforms.len(), h.deletes.len()), (1, transforms, 0));
}

#[test]
fn scene_builder_clear_during_a_lost_birth_retires_the_marker_when_its_receipt_expires() {
    let mut h = Harness::new();
    let ids = saved_entries(&mut h, 2);
    h.tool.publish_region_draft(&h.world);
    let mut sent = false;
    for _ in 0..24 {
        h.now += Duration::from_millis(100);
        h.tool.advance_draft_publish(&h.world, &BuildSettings::default(), None, h.now);
        h.tool.out.retain(|cmd| {
            if matches!(cmd, NetCommand::Build(BuildCmd::RezInventory(_))) {
                sent = true;
                false
            } else {
                true
            }
        });
        h.pump(None);
        if sent {
            break;
        }
    }
    assert!(sent && h.tool.draft_publishing());
    assert!(h.tool.clear_local_placements(&h.world));
    assert!(h.tool.draft_publishing(), "an already-sent receipt may still finish");
    for _ in 0..320 {
        draft_frame(&mut h);
    }
    assert!(!h.tool.draft_publishing());
    assert!(h.tool.draft_session.notice.is_empty());
    let book = h.tool.draft_book.as_mut().unwrap();
    assert!(book.entries().is_empty());
    book.undo().unwrap();
    assert!(book.entry(ids[0]).is_none() && book.entry(ids[1]).is_some());
    assert_eq!((h.sends, h.duplicates, h.deletes.len()), (0, 0, 0));
}

#[test]
fn arrange_local_draft_interrupted_on_region_change_never_places_remaining_objects() {
    let mut h = Harness::new();
    saved_entries(&mut h, 3);
    h.tool.publish_region_draft(&h.world);
    for _ in 0..24 {
        draft_frame(&mut h);
        if h.sends == 1 {
            break;
        }
    }
    assert_eq!(h.sends, 1);
    let home = h.world.main_region.take().unwrap();
    h.tool.select_draft_region(&h.world, false);
    assert!(!h.tool.draft_publishing());
    h.world.main_region = Some(home);
    for _ in 0..180 {
        draft_frame(&mut h);
    }
    assert_eq!(h.sends, 1);
    assert!(h.transforms.is_empty() && h.deletes.is_empty());
}

#[test]
fn arrange_local_draft_external_rez_before_parcel_reply_keeps_all_entries_local() {
    let mut h = Harness::new();
    saved_entries(&mut h, 2);
    h.tool.publish_region_draft(&h.world);
    h.tool.advance_draft_publish(&h.world, &BuildSettings::default(), None, h.now);
    assert!(
        h.tool
            .out
            .iter()
            .any(|cmd| matches!(cmd, NetCommand::Build(BuildCmd::ParcelRequest { .. })))
    );
    assert!(!h.tool.placer_waiting_for_identity());

    // Native inventory placement may send its own selected rez in this gap.
    // The original parcel response must never be allowed to release our rez.
    h.tool.external_placement_rez(h.world.main_region);
    h.pump(None);
    for _ in 0..200 {
        draft_frame(&mut h);
    }
    assert!(!h.tool.draft_publishing());
    let summary = h.tool.draft_book.as_ref().unwrap().summary();
    assert_eq!((summary.local, summary.in_flight, summary.published), (2, 0, 0));
    assert_eq!((h.sends, h.transforms.len(), h.deletes.len()), (0, 0, 0));
}

#[test]
fn scene_builder_brush_erase_during_make_live_cancels_unsent_placements() {
    use crate::build::{local_draft::DraftEntry, placer_surface::SurfaceHit};
    let (mut h, scene, settings) = draft_gesture_fixture();
    let entry = |point: Vec3| DraftEntry::new(h.first, point.to_array(), Quat::IDENTITY.to_array(), [1.; 3], None);
    let erased = entry(h.point);
    let other = entry(h.point + 7. * Vec3::X);
    h.tool
        .draft_book
        .as_mut()
        .unwrap()
        .add_grouped(Uuid::new_v4(), vec![erased.clone(), other.clone()])
        .unwrap();
    h.tool.set_brush_enabled(&h.world, true);
    h.tool.publish_local_entries(&h.world, &[erased.id, other.id]);
    h.tool.advance_draft_publish(&h.world, &settings, Some(&scene), h.now);
    assert!(h.tool.draft_publishing());
    assert!(h.tool.begin_brush_erase());
    let hit = SurfaceHit {
        point: h.point,
        normal: Vec3::Z,
        target: None,
    };
    h.tool.erase_brush_point(&h.world, &settings, &scene, hit, true);
    assert!(h.tool.arrange_brush.erasing);
    assert!(!h.tool.entry_queued_for_publish(erased.id));
    assert!(h.tool.entry_queued_for_publish(other.id));
    h.tool.end_brush_erase();
    for _ in 0..200 {
        draft_frame(&mut h);
    }
    assert_eq!(h.sends + h.duplicates, 1);
    let book = h.tool.draft_book.as_ref().unwrap();
    assert!(book.entry(erased.id).is_none());
    assert_eq!(book.summary().published, 1);
    assert!(h.deletes.is_empty());
}

#[test]
fn arrange_local_gestures_eraser_stays_in_layer_and_skips_direct_unknown_and_world_roots() {
    use crate::build::local_draft::DraftEntry;
    use crate::build::placer_surface::SurfaceHit;
    let (mut h, scene, settings) = draft_gesture_fixture();
    let at = h.point;
    let make = |offset: Vec3| DraftEntry::new(h.first, (at + offset).to_array(), Quat::IDENTITY.to_array(), [1.; 3], None);
    let a = make(Vec3::ZERO);
    let b = make(Vec3::X * 4.);
    let upper = make(Vec3::Z * 3.);
    let direct = make(Vec3::ZERO);
    let pending = make(Vec3::ZERO);
    let published = make(Vec3::ZERO);
    let book = h.tool.draft_book.as_mut().unwrap();
    book.add(vec![direct.clone()]).unwrap();
    book.add_grouped(
        Uuid::new_v4(),
        vec![a.clone(), b.clone(), upper.clone(), pending.clone(), published.clone()],
    )
    .unwrap();
    book.begin_publish(pending.id).unwrap();
    book.begin_publish(published.id).unwrap();
    book.confirm_publish(published.id, Uuid::new_v4()).unwrap();
    h.tool.set_brush_enabled(&h.world, true);
    assert!(h.tool.begin_brush_erase());
    h.tool.arrange_brush.radius = 1.5;
    let mut hit = SurfaceHit {
        point: at,
        normal: Vec3::Z,
        target: None,
    };
    h.tool.erase_brush_point(&h.world, &settings, &scene, hit, false);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().entries().len(), 6);
    h.tool.erase_brush_point(&h.world, &settings, &scene, hit, true);
    hit.point.x += 6.;
    h.tool.erase_brush_point(&h.world, &settings, &scene, hit, false);
    h.tool.brush_blocked();
    let book = h.tool.draft_book.as_mut().unwrap();
    assert_eq!(
        book.entries().iter().map(|e| e.id).collect::<Vec<_>>(),
        [direct.id, upper.id, pending.id, published.id]
    );
    book.undo().unwrap();
    assert_eq!(book.entries().len(), 6);
    assert!(book.entry(a.id).is_some() && book.entry(b.id).is_some());
    assert!(h.tool.out.is_empty());
}

#[test]
fn arrange_local_gestures_eraser_moves_only_confirmed_owned_brush_copies_to_trash_and_retracks_undo() {
    use crate::build::local_draft::{DraftEntry, DraftStatus};
    use crate::build::placer_surface::SurfaceHit;
    let (mut h, scene, settings) = draft_gesture_fixture();
    let fresh = || DraftEntry::new(h.first, h.point.to_array(), Quat::IDENTITY.to_array(), [1.; 3], None);
    let direct = fresh();
    let paint = fresh();
    let foreign = fresh();
    let locked = fresh();
    let book = h.tool.draft_book.as_mut().unwrap();
    book.add(vec![direct.clone()]).unwrap();
    book.add_grouped(Uuid::new_v4(), vec![paint.clone(), foreign.clone(), locked.clone()])
        .unwrap();
    h.tool.publish_region_draft(&h.world);
    for _ in 0..300 {
        draft_frame(&mut h);
        if !h.tool.draft_publishing() {
            break;
        }
    }
    let book = h.tool.draft_book.as_ref().unwrap();
    let roots: Vec<_> = [direct.id, paint.id, foreign.id, locked.id]
        .iter()
        .map(|&id| {
            let DraftStatus::Published(root) = book.entry(id).unwrap().status else {
                panic!("missing publication")
            };
            root
        })
        .collect();
    let locked_index = h.world.objects.index_of_uuid(&roots[3]).unwrap();
    h.world.objects.get_mut(locked_index).unwrap().update_flags &= !crate::ui::context::flags::OBJECT_MOVE;
    let wrong_owner = Uuid::new_v4();
    h.tool.props.get_mut(&roots[2]).unwrap().owner_id = wrong_owner;
    // Evict the target properties to exercise the asynchronous ownership check after mouse-up.
    h.tool.props.remove(&roots[1]);
    // The mouse path starts its property timeout on the real input clock.
    h.now = Instant::now();
    h.tool.local_mode = false;
    h.tool.set_brush_enabled(&h.world, true);
    assert!(h.tool.begin_brush_erase());
    let point = SurfaceHit {
        point: h.point,
        normal: Vec3::Z,
        target: None,
    };
    h.tool.erase_brush_point(&h.world, &settings, &scene, point, true);
    h.tool.brush_blocked();
    assert!(h.deletes.is_empty());
    h.pump(None);
    for _ in 0..20 {
        h.now += Duration::from_millis(200);
        h.tool.advance_brush_removals(&h.world, &settings, h.now);
        h.pump(None);
        h.tool.advance_placement_history(&h.world, &settings, h.now);
    }
    assert_eq!(h.deletes.len(), 1, "{}", h.tool.status);
    assert!(h.world.objects.index_of_uuid(&roots[0]).is_some());
    assert!(h.world.objects.index_of_uuid(&roots[1]).is_none());
    assert!(h.world.objects.index_of_uuid(&roots[2]).is_some());
    assert!(h.world.objects.index_of_uuid(&roots[3]).is_some());

    pump_placement_history(&mut h, crate::keybinds::EditHistory::Undo);
    let DraftStatus::Published(replaced) = h.tool.draft_book.as_ref().unwrap().entry(paint.id).unwrap().status else {
        panic!()
    };
    assert_ne!(replaced, roots[1], "{}", h.tool.status);
    assert!(h.world.objects.index_of_uuid(&replaced).is_some());
}

#[test]
fn arrange_line_panel_edits_change_saved_asset_poses_once_and_keep_the_control_path() {
    let (mut h, scene, settings) = draft_gesture_fixture();
    h.tool.begin_arrange_line(&h.world);
    h.tool.object_placer.follow_slope = false;
    h.tool.object_placer.random_rotation = false;
    for px in [(300., 300.), (420., 300.)] {
        h.tool.arrange_down(&h.world, &settings, &scene, px, Mods::default());
        h.tool.arrange_up(&h.world, &settings, Some(&scene), px, Mods::default());
    }
    let id = last_saved_line(&h.tool);
    h.tool.select_saved_line(&h.world, id);
    let book = h.tool.draft_book.as_ref().unwrap();
    let original = book.line(id).unwrap().clone();
    let first_id = original.members[0];
    let before = book.entry(first_id).unwrap().clone();
    let a = Vec3::from_array(original.anchors[0]);
    let b = Vec3::from_array(original.anchors[1]);
    let axis = (b - a).normalize();
    let left = Vec3::Z.cross(axis).normalize();
    let line = h.tool.arrange_line.as_mut().unwrap();
    line.yaw_deg = 90.;
    line.lateral = 1.25;
    line.height = -0.35;
    h.tool.set_line_spacing(2.75);
    h.tool.line_refresh(&h.world, &scene);
    let preview = h.tool.line_aim_entries().to_vec();
    assert!(preview.len() > 2);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().entry(first_id).unwrap(), &before);
    h.tool.finish_line_spacing(&h.world);
    let book = h.tool.draft_book.as_ref().unwrap();
    let saved = book.line(id).unwrap().clone();
    assert_eq!(saved.anchors, original.anchors);
    assert_eq!(
        (saved.spacing, saved.yaw_deg, saved.lateral, saved.height),
        (2.75, 90., 1.25, -0.35)
    );
    assert_eq!(saved.members[0], first_id);
    let first = book.entry(first_id).unwrap();
    let shift = Vec3::from_array(first.position) - Vec3::from_array(before.position);
    assert!(shift.abs_diff_eq(1.25 * left - 0.35 * Vec3::Z, 0.002), "{shift:?}");
    assert!(Quat::from_array(first.rotation).abs_diff_eq(
        Quat::from_rotation_z(std::f32::consts::FRAC_PI_2) * Quat::from_array(before.rotation),
        0.001
    ));
    for (n, member) in saved.members.iter().enumerate() {
        let entry = book.entry(*member).unwrap();
        assert_eq!(entry.position, preview[n].position);
        assert_eq!(entry.rotation, preview[n].rotation);
        let delta = Vec3::from_array(entry.position) - Vec3::from_array(first.position);
        assert!((delta.dot(axis) - n as f32 * 2.75).abs() < 0.002);
    }
    h.tool.begin_new_line(&h.world);
    h.tool.select_saved_line(&h.world, id);
    let line = h.tool.arrange_line.as_ref().unwrap();
    assert_eq!((line.spacing, line.yaw_deg, line.lateral, line.height), (2.75, 90., 1.25, -0.35));
    h.tool.draft_book.as_mut().unwrap().undo().unwrap();
    h.tool.line_refresh(&h.world, &scene);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().line(id), Some(&original));
    assert!(h.tool.out.is_empty());
}

#[test]
fn arrange_local_make_live_snapshots_selection_and_never_queues_a_member_twice() {
    let mut h = Harness::new();
    let ids = saved_entries(&mut h, 6);
    let unrelated = h
        .world
        .objects
        .iter()
        .find(|(_, o)| o.parent_id == 0 && !o.is_avatar())
        .unwrap()
        .1
        .key;
    h.tool.selection = vec![unrelated];
    h.tool.publish_local_entries(&h.world, &[ids[0], ids[2], ids[2]]);
    h.tool.publish_local_entries(&h.world, &[ids[0], ids[4]]);
    for _ in 0..300 {
        draft_frame(&mut h);
    }
    let book = h.tool.draft_book.as_ref().unwrap();
    assert_eq!((book.summary().published, book.summary().local), (3, 3));
    assert_eq!((h.sends, h.duplicates), (1, 2));
    for id in [ids[1], ids[3], ids[5]] {
        assert_eq!(book.entry(id).unwrap().status, crate::build::local_draft::DraftStatus::Local);
    }
}

#[test]
fn arrange_local_duplicate_lost_reply_keeps_marker_and_never_resubmits_from_inventory() {
    let mut h = Harness::new();
    let ids = saved_entries(&mut h, 3);
    h.tool.publish_local_entries(&h.world, &[ids[0], ids[2], ids[1]]);
    let mut lost = 0;
    for _ in 0..300 {
        h.now += Duration::from_millis(100);
        h.tool.advance_draft_publish(&h.world, &BuildSettings::default(), None, h.now);
        for cmd in std::mem::take(&mut h.tool.out) {
            if let NetCommand::Build(
                copy @ BuildCmd::Duplicate {
                    placement_source: Some(_), ..
                },
            ) = &cmd
            {
                assert!(h.tool.dispatch_draft_copy(&h.world, &BuildSettings::default(), copy, true));
                assert!(
                    !h.tool.dispatch_draft_copy(&h.world, &BuildSettings::default(), copy, false),
                    "a previously dispatched command must never reset the durable marker"
                );
                lost += 1;
            } else {
                h.tool.out.push(cmd);
            }
        }
        h.pump(None);
    }
    let summary = h.tool.draft_book.as_ref().unwrap().summary();
    assert_eq!(
        (lost, h.sends, summary.published, summary.in_flight, summary.local),
        (1, 2, 2, 1, 0)
    );
    // Allow the late observer to expire, then retire the old marker.
    for _ in 0..250 {
        draft_frame(&mut h);
    }
    assert!(h.tool.clear_local_placements(&h.world));
    let book = h.tool.draft_book.as_mut().unwrap();
    let summary = book.summary();
    assert_eq!((summary.published, summary.in_flight, summary.local), (2, 0, 0));
    assert_eq!(book.summary().local, 0);
    assert!(h.deletes.is_empty());
}

#[test]
fn arrange_local_copy_permission_change_uses_inventory_for_the_next_slot() {
    let mut h = Harness::new();
    let ids = saved_entries(&mut h, 3);
    h.tool.publish_local_entries(&h.world, &[ids[0], ids[2]]);
    for _ in 0..300 {
        draft_frame(&mut h);
        if let crate::build::local_draft::DraftStatus::Published(root) = h.tool.draft_book.as_ref().unwrap().entry(ids[0]).unwrap().status
            && let Some(index) = h.world.objects.index_of_uuid(&root)
        {
            h.world.objects.get_mut(index).unwrap().update_flags &= !crate::ui::context::flags::OBJECT_COPY;
        }
    }
    assert_eq!(
        (h.sends, h.duplicates, h.tool.draft_book.as_ref().unwrap().summary().published),
        (2, 0, 2)
    );
}

#[test]
fn arrange_local_place_and_brush_stay_local_until_explicit_publication() {
    let (mut h, scene, settings) = draft_gesture_fixture();
    let cursor = (300., 300.);
    let mods = Mods::default();
    h.tool.arrange_down(&h.world, &settings, &scene, cursor, mods);
    assert!(!h.tool.draft_publishing());
    h.tool.arrange_up(&h.world, &settings, Some(&scene), cursor, mods);
    assert!(!h.tool.draft_publishing());
    h.tool.publish_region_draft(&h.world);
    for _ in 0..160 {
        draft_frame(&mut h);
    }
    assert_eq!(h.tool.draft_book.as_ref().unwrap().summary().published, 1);
    h.tool.set_brush_enabled(&h.world, true);
    h.tool.arrange_brush.density = 1;
    h.tool.arrange_brush.spacing = 1.;
    h.tool.arrange_down(&h.world, &settings, &scene, cursor, mods);
    h.tool.arrange_hover(&h.world, &settings, Some(&scene), (406., 300.), mods, false);
    let stroke = h.tool.draft_book.as_ref().unwrap().summary().local;
    assert!(stroke > 1);
    assert!(!h.tool.draft_publishing());
    h.tool.arrange_up(&h.world, &settings, Some(&scene), (406., 300.), mods);
    assert!(!h.tool.draft_publishing());
    h.tool.publish_region_draft(&h.world);
    for _ in 0..500 {
        draft_frame(&mut h);
    }
    assert_eq!(h.tool.draft_book.as_ref().unwrap().summary().published, 1 + stroke);
}

#[test]
fn arrange_local_duplicate_rechecks_member_versions_at_dispatch_and_falls_back_only_when_unsent() {
    for allowed in [true, false] {
        let mut h = Harness::new();
        let ids = saved_entries(&mut h, 3);
        h.tool.publish_local_entries(&h.world, &[ids[0], ids[2]]);
        let settings = BuildSettings::default();
        let mut declined = 0;
        for _ in 0..300 {
            h.now += Duration::from_millis(100);
            h.tool.advance_draft_publish(&h.world, &settings, None, h.now);
            for cmd in std::mem::take(&mut h.tool.out) {
                if let NetCommand::Build(
                    copy @ BuildCmd::Duplicate {
                        placement_source: Some(source),
                        ..
                    },
                ) = &cmd
                {
                    if allowed {
                        let index = h.world.objects.index_of_uuid(source).unwrap();
                        // Same position, size, UUID and copy permissions. A fresh
                        // full update after staging makes the linkset stale.
                        h.world.objects.get_mut(index).unwrap().full_update_serial += 1;
                    }
                    assert!(!h.tool.dispatch_draft_copy(&h.world, &settings, copy, allowed));
                    assert_eq!(h.tool.draft_book.as_ref().unwrap().summary().in_flight, 0);
                    declined += 1;
                } else {
                    h.tool.out.push(cmd);
                }
            }
            h.pump(None);
        }
        let s = h.tool.draft_book.as_ref().unwrap().summary();
        assert_eq!(declined, 1);
        assert_eq!(
            (s.published, s.in_flight, h.sends, h.duplicates),
            if allowed { (2, 0, 2, 0) } else { (1, 0, 1, 0) }
        );
    }
}

#[test]
fn arrange_saved_line_compares_sources_and_spacing_before_publishing_the_final_members_once() {
    let (mut h, scene, settings) = draft_gesture_fixture();
    h.tool.leave_arrange_select();
    h.tool.object_placer.sources.select(&h.world.inventory, h.first);
    h.tool.begin_arrange_line(&h.world);
    for cursor in [(270., 300.), (410., 300.)] {
        h.tool.arrange_down(&h.world, &settings, &scene, cursor, Mods::default());
        h.tool.arrange_up(&h.world, &settings, Some(&scene), cursor, Mods::default());
    }
    let id = last_saved_line(&h.tool);
    let original = h.tool.draft_book.as_ref().unwrap().line(id).unwrap().clone();
    // A Build 21 journal did not record the inline-tree flag and must
    // keep its legacy pack/link behavior when reopened after upgrade.
    let mut legacy = serde_json::to_value(original.source.unwrap()).unwrap();
    legacy.as_object_mut().unwrap().remove("inline_source");
    let restored: crate::build::local_draft::LineSource = serde_json::from_value(legacy).unwrap();
    assert_eq!(restored, original.source.unwrap());
    h.tool.enter_arrange_select(&h.world);
    assert!(h.tool.edit_selected_local_line(&h.world, id));
    assert!(h.tool.arrange_selecting());
    h.tool.finish_local_line_edit(&h.world, &scene);
    assert!(!h.tool.draft_publishing(), "inspecting an untouched row is not a completed edit");

    assert!(h.tool.edit_selected_local_line(&h.world, id));
    h.tool.object_placer.sources.select_inline(&h.world.inventory, h.second);
    h.tool.line_refresh(&h.world, &scene);
    h.tool.set_line_spacing(original.spacing * 2.);
    h.tool.line_refresh(&h.world, &scene);
    h.tool.finish_line_spacing(&h.world);
    let updated = h.tool.draft_book.as_ref().unwrap().line(id).unwrap().clone();
    assert_eq!(updated.anchors, original.anchors);
    assert!(updated.slots.iter().all(|slot| slot.item == h.second));
    assert!(updated.members.len() < original.members.len());
    assert_eq!(h.tool.active_line_id(), Some(id));
    assert!(h.tool.arrange_selecting());
    assert!(!h.tool.draft_publishing());
    assert!(h.tool.out.is_empty());
    // A blocked replacement may never publish the previously saved candidate.
    h.tool.object_placer.max_li = Some(1);
    h.tool.object_placer.allow_unmeasured = false;
    h.tool.line_refresh(&h.world, &scene);
    h.tool.finish_local_line_edit(&h.world, &scene);
    assert_eq!(h.tool.active_line_id(), Some(id));
    assert!(!h.tool.draft_publishing());
    h.tool.object_placer.max_li = None;
    h.tool.object_placer.allow_unmeasured = true;
    h.tool.line_refresh(&h.world, &scene);
    h.tool.finish_local_line_edit(&h.world, &scene);
    h.tool.finish_local_line_edit(&h.world, &scene);
    assert_eq!(h.tool.active_line_id(), None);
    assert!(h.tool.arrange_selecting());
    assert!(!h.tool.draft_publishing());
    h.tool.publish_local_entries(&h.world, &updated.members);
    assert!(updated.members.iter().all(|id| h.tool.entry_queued_for_publish(*id)));
    for _ in 0..500 {
        draft_frame(&mut h);
        if !h.tool.draft_publishing() {
            break;
        }
    }
    assert_eq!(h.sends + h.duplicates, updated.members.len());
    assert_eq!(h.tool.draft_book.as_ref().unwrap().summary().published, updated.members.len());
}

#[test]
fn scene_builder_eyedropper_from_a_selected_line_enters_place_without_replacing_its_members() {
    let (mut h, scene, settings) = draft_gesture_fixture();
    h.tool.leave_arrange_select();
    h.tool.object_placer.sources.select(&h.world.inventory, h.first);
    h.tool.begin_arrange_line(&h.world);
    for cursor in [(270., 300.), (410., 300.)] {
        h.tool.arrange_down(&h.world, &settings, &scene, cursor, Mods::default());
        h.tool.arrange_up(&h.world, &settings, Some(&scene), cursor, Mods::default());
    }
    let id = last_saved_line(&h.tool);
    let book = h.tool.draft_book.as_ref().unwrap();
    let original = book.line(id).unwrap().clone();
    let entries = book.entries().to_vec();
    h.tool.enter_arrange_select(&h.world);
    assert!(h.tool.edit_selected_local_line(&h.world, id));
    assert!(h.tool.arrange_selecting());
    assert_eq!(h.tool.active_line_id(), Some(id));

    h.tool.arrange_sample_begin(&h.world);
    h.tool.use_sample(&h.world, h.second);
    h.tool.line_refresh(&h.world, &scene);
    assert_eq!(h.tool.scene_builder_tool(), crate::build::SceneBuilderTool::Place);
    assert_eq!(h.tool.object_placer.sources.current_item(&h.world), Some(h.second));
    assert!(!h.tool.arrange_sample_busy());
    assert_eq!(h.tool.active_line_id(), None);
    let book = h.tool.draft_book.as_ref().unwrap();
    assert_eq!(book.line(id), Some(&original));
    assert_eq!(book.entries(), &entries);
    assert!(!h.tool.draft_publishing());
    assert!(h.tool.out.is_empty());
}

#[test]
fn arrange_random_line_keeps_realized_slots_when_cycling_the_folder_indicator() {
    let (mut h, scene, settings) = draft_gesture_fixture();
    h.tool.leave_arrange_select();
    h.tool.object_placer.sources.random = true;
    h.tool.object_placer.sources.select_inline(&h.world.inventory, h.source);
    h.tool.object_placer.sources.refresh(&mut h.world.inventory);
    h.tool.object_placer.sources.apply_filter(vec![h.first, h.second]);
    h.tool.begin_arrange_line(&h.world);
    let start = (270., 300.);
    let end = (410., 300.);
    h.tool.arrange_down(&h.world, &settings, &scene, start, Mods::default());
    h.tool.arrange_up(&h.world, &settings, Some(&scene), start, Mods::default());
    h.tool.arrange_hover(&h.world, &settings, Some(&scene), end, Mods::default(), false);
    let items = |tool: &BuildTool| tool.line_aim_entries().iter().map(|entry| entry.item).collect::<Vec<_>>();
    let projected = items(&h.tool);
    assert!(projected.len() > 1);
    let current = h.tool.object_placer.sources.current_item(&h.world).unwrap();
    let other = if current == h.first { h.second } else { h.first };
    h.tool.object_placer.sources.choose_member(&h.world.inventory, other);
    h.tool.line_refresh(&h.world, &scene);
    assert_eq!(items(&h.tool), projected, "cycling cannot reroll even a tentative first slot");
    h.tool.arrange_down(&h.world, &settings, &scene, end, Mods::default());
    h.tool.arrange_up(&h.world, &settings, Some(&scene), end, Mods::default());
    let id = last_saved_line(&h.tool);
    let saved = h.tool.draft_book.as_ref().unwrap().line(id).unwrap().clone();
    assert!(
        saved
            .source
            .is_some_and(|recipe| recipe.random && recipe.inline_source && recipe.row == h.source)
    );
    h.tool.enter_arrange_select(&h.world);
    assert!(h.tool.edit_selected_local_line(&h.world, id));
    h.tool.object_placer.sources.refresh(&mut h.world.inventory);
    h.tool.object_placer.sources.apply_filter(vec![h.first, h.second]);
    let current = h.tool.object_placer.sources.current_item(&h.world).unwrap();
    let next = if current == h.first { h.second } else { h.first };
    h.tool.object_placer.sources.choose_member(&h.world.inventory, next);
    assert_eq!(h.tool.object_placer.sources.current_item(&h.world), Some(next));
    let revision = h.tool.draft_book.as_ref().unwrap().revision();
    h.tool.line_refresh(&h.world, &scene);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().revision(), revision);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().line(id), Some(&saved));
    h.tool.select_saved_line(&h.world, id);
    assert_eq!(
        h.tool.object_placer.sources.current_item(&h.world),
        Some(next),
        "reloading the same guide preserves the focused member"
    );
    // Choosing a row explicitly replaces this line and disables Random, including
    // when the clicked object is the folder's already-focused member.
    h.tool.object_placer.sources.select_inline(&h.world.inventory, next);
    h.tool.object_placer.sources.refresh(&mut h.world.inventory);
    h.tool.object_placer.sources.apply_filter(vec![next]);
    h.tool.line_refresh(&h.world, &scene);
    let replacement = h.tool.draft_book.as_ref().unwrap().line(id).unwrap();
    assert_eq!(replacement.anchors, saved.anchors);
    assert_eq!(replacement.members, saved.members);
    assert!(replacement.source.is_some_and(|recipe| !recipe.random && recipe.row == next));
    assert!(replacement.slots.iter().all(|slot| slot.item == next));
}

#[test]
fn arrange_new_straight_and_continuous_stay_local_at_their_own_completion_points() {
    use crate::build::arrange_line::LineMode;
    for mode in [LineMode::Straight, LineMode::Continuous] {
        let (mut h, scene, settings) = draft_gesture_fixture();
        h.tool.leave_arrange_select();
        h.tool.object_placer.sources.select(&h.world.inventory, h.first);
        h.tool.begin_arrange_line(&h.world);
        h.tool.set_line_mode(&h.world, mode);
        for cursor in [(280., 300.), (384., 300.)] {
            h.tool.arrange_down(&h.world, &settings, &scene, cursor, Mods::default());
            h.tool.arrange_up(&h.world, &settings, Some(&scene), cursor, Mods::default());
        }
        if mode == LineMode::Continuous {
            let end = (384., 395.);
            h.tool.arrange_down(&h.world, &settings, &scene, end, Mods::default());
            h.tool.arrange_up(&h.world, &settings, Some(&scene), end, Mods::default());
            assert!(h.tool.active_line_id().is_some(), "completed first span is local");
            assert!(!h.tool.draft_publishing());
            h.tool.finish_continuous_line(&h.world);
        }
        let book = h.tool.draft_book.as_ref().unwrap();
        let row = book.lines().next().unwrap();
        assert!(row.members.iter().all(|id| !h.tool.entry_queued_for_publish(*id)));
        assert!(h.tool.active_line_id().is_none());
        assert_eq!(h.tool.arrange_line.as_ref().unwrap().mode, mode);
    }
}

#[test]
fn arrange_publish_reuses_the_best_unchanged_donor_across_separate_batches() {
    use crate::build::local_draft::DraftStatus;
    let mut h = Harness::new();
    let ids = saved_entries(&mut h, 9);
    let book = h.tool.draft_book.as_mut().unwrap();
    let rotation = book.entry(ids[0]).unwrap().rotation;
    let mut third = book.entry(ids[4]).unwrap().clone();
    third.rotation = rotation;
    book.update(third).unwrap();
    let mut sources = Vec::new();
    let mut roots = Vec::new();
    for (batch, id) in [ids[0], ids[2], ids[4], ids[6]].into_iter().enumerate() {
        if batch == 3 {
            // Invalidate the two most recent sources. The original remains.
            for root in &roots[1..] {
                let i = h.world.objects.index_of_uuid(root).unwrap();
                h.world.objects.get_mut(i).unwrap().full_update_serial += 1;
            }
        }
        h.tool.publish_local_entries(&h.world, &[id]);
        for _ in 0..80 {
            h.now += Duration::from_millis(100);
            h.tool.advance_draft_publish(&h.world, &BuildSettings::default(), None, h.now);
            sources.extend(h.tool.out.iter().filter_map(|cmd| match cmd {
                NetCommand::Build(BuildCmd::Duplicate { placement_source, .. }) => *placement_source,
                _ => None,
            }));
            h.pump(None);
            if !h.tool.draft_publishing() {
                break;
            }
        }
        let DraftStatus::Published(root) = h.tool.draft_book.as_ref().unwrap().entry(id).unwrap().status else {
            panic!("batch {batch} did not finish");
        };
        roots.push(root);
    }
    // Exact rotation beats more recent tree B; original A remains available
    // even after C and B each receive an unrelated full update.
    assert_eq!(sources, [roots[0], roots[0], roots[0]]);
    assert_eq!((h.sends, h.duplicates), (1, 3));
}

#[test]
fn arrange_publish_only_overlaps_a_verified_duplicate_with_room_on_the_same_parcel() {
    for roomy in [true, false] {
        let mut h = Harness::new();
        let ids = saved_entries(&mut h, 5);
        h.tool.publish_local_entries(&h.world, &[ids[0]]);
        for _ in 0..80 {
            draft_frame(&mut h);
        }
        if !roomy {
            let parcel = Arc::make_mut(h.world.parcel.as_mut().unwrap());
            parcel.sim_max_prims = parcel.sim_total_prims + UNMEASURED_HEADROOM;
            h.tool.object_placer.parcel.invalidate();
        }
        h.tool.publish_local_entries(&h.world, &[ids[2], ids[4]]);
        let mut delayed = None;
        let mut max_flight = 0;
        for tick in 0..130 {
            h.now += Duration::from_millis(100);
            h.tool.advance_draft_publish(&h.world, &BuildSettings::default(), None, h.now);
            if delayed.is_none()
                && tick < 50
                && let Some(i) = h
                    .tool
                    .out
                    .iter()
                    .position(|cmd| matches!(cmd, NetCommand::Build(BuildCmd::Cap { cap, .. }) if cap == "GetObjectCost"))
            {
                delayed = Some(h.tool.out.remove(i));
            }
            max_flight = max_flight.max(h.tool.draft_book.as_ref().unwrap().summary().in_flight);
            if tick == 50 {
                h.tool.out.push(delayed.take().expect("expected cost request"));
            }
            h.pump(None);
        }
        let summary = h.tool.draft_book.as_ref().unwrap().summary();
        assert_eq!(max_flight, if roomy { 2 } else { 1 });
        assert_eq!((h.sends, h.duplicates, summary.published, summary.in_flight), (1, 2, 3, 0));
    }
}

fn pending_cache_removal(h: &mut Harness, scene: &mut Scene) -> (Uuid, NetCommand) {
    let item = h.first;
    h.tool.object_placer.sources.select(&h.world.inventory, item);
    h.tool.object_placer.sources.refresh(&mut h.world.inventory);
    let (temporary, _) = wait_for_auto_sample(h, scene, item);
    scene.install_test_arrange_template(item);
    let mut removal = None;
    for _ in 0..24 {
        h.now += Duration::from_millis(100);
        h.tool.update_placer_receipt(&h.world, h.now);
        h.tool.advance_preparation(&h.world, &BuildSettings::default(), Some(scene), h.now);
        if let Some(i) = h
            .tool
            .out
            .iter()
            .position(|cmd| matches!(cmd, NetCommand::Build(BuildCmd::DeRez { .. })))
        {
            removal = Some(h.tool.out.remove(i));
        }
        h.pump(None);
        if removal.is_some() {
            break;
        }
    }
    let removal = removal.expect("the cache sent its verified removal");
    assert!(h.tool.preparing_previews());
    assert_eq!(h.sends, 1);
    (temporary, removal)
}

#[test]
fn scene_builder_make_live_waits_for_cache_removal_only_when_its_capacity_is_needed() {
    for roomy in [false, true] {
        let (mut h, mut scene, _) = batch_fixture();
        h.world.agent.position = h.point + Vec3::Z;
        let ids = saved_entries(&mut h, 1);
        let (temporary, removal) = pending_cache_removal(&mut h, &mut scene);
        if !roomy {
            let parcel = Arc::make_mut(h.world.parcel.as_mut().unwrap());
            parcel.sim_max_prims = parcel.sim_total_prims + UNMEASURED_HEADROOM;
            h.tool.object_placer.parcel.invalidate();
        }
        h.tool.publish_local_entries(&h.world, &ids);
        for _ in 0..18 {
            h.now += Duration::from_millis(100);
            h.tool.advance_preparation(&h.world, &BuildSettings::default(), Some(&scene), h.now);
            h.tool
                .advance_draft_publish(&h.world, &BuildSettings::default(), Some(&scene), h.now);
            h.pump(None);
        }
        assert!(h.world.objects.index_of_uuid(&temporary).is_some());
        assert_eq!(
            h.sends,
            if roomy { 2 } else { 1 },
            "Make Live should reserve capacity for the known temporary root"
        );
        h.tool.out.push(removal);
        h.pump(None);
        for _ in 0..60 {
            h.now += Duration::from_millis(100);
            h.tool.advance_preparation(&h.world, &BuildSettings::default(), Some(&scene), h.now);
            h.tool
                .advance_draft_publish(&h.world, &BuildSettings::default(), Some(&scene), h.now);
            h.pump(None);
        }
        assert!(h.world.objects.index_of_uuid(&temporary).is_none());
        assert_eq!(h.tool.draft_book.as_ref().unwrap().summary().published, 1);
        assert_eq!(h.sends, 2);
    }
}

#[test]
fn scene_builder_make_live_overlaps_repeated_verified_scale_but_serializes_a_new_stretch() {
    use crate::build::local_draft::DraftStatus;

    for repeated in [true, false] {
        let mut h = Harness::new();
        let ids = saved_entries(&mut h, 7);
        let scale = [1.125, 0.9, 1.0];
        let other = [1.125, 0.9, 1.2];
        let book = h.tool.draft_book.as_mut().unwrap();
        for (slot, size) in [(2, scale), (4, scale), (6, if repeated { scale } else { other })] {
            let mut entry = book.entry(ids[slot]).unwrap().clone();
            entry.scale = size;
            book.update(entry).unwrap();
        }
        for &id in &[ids[0], ids[2]] {
            h.tool.publish_local_entries(&h.world, &[id]);
            for _ in 0..80 {
                draft_frame(&mut h);
            }
            assert!(
                matches!(
                    h.tool.draft_book.as_ref().unwrap().entry(id).unwrap().status,
                    DraftStatus::Published(_)
                ),
                "warming dimensions failed: {} {}",
                h.tool.status,
                h.tool.draft_session.notice
            );
        }
        let authored = h.tool.object_placer.samples[&h.first].authored_size;
        assert!(
            h.tool.object_placer.samples[&h.first]
                .quote(authored * Vec3::from_array(scale))
                .is_some()
        );
        h.tool.publish_local_entries(&h.world, &[ids[4], ids[6]]);
        let mut costs = Vec::new();
        let mut peak = 0;
        for tick in 0..120 {
            h.now += Duration::from_millis(100);
            h.tool.advance_draft_publish(&h.world, &BuildSettings::default(), None, h.now);
            if tick < 20 {
                let mut queued = std::mem::take(&mut h.tool.out);
                for cmd in queued.drain(..) {
                    if matches!(&cmd, NetCommand::Build(BuildCmd::Cap { cap, .. }) if cap == "GetObjectCost") {
                        costs.push(cmd);
                    } else {
                        h.tool.out.push(cmd);
                    }
                }
            } else if tick == 20 {
                assert!(!costs.is_empty());
                h.tool.out.append(&mut costs);
            }
            peak = peak.max(h.tool.draft_book.as_ref().unwrap().summary().in_flight);
            h.pump(None);
        }
        assert_eq!(peak, if repeated { 2 } else { 1 });
        for slot in [4, 6] {
            let entry = h.tool.draft_book.as_ref().unwrap().entry(ids[slot]).unwrap();
            let DraftStatus::Published(root) = entry.status else {
                panic!("unconfirmed scaled placement")
            };
            let object = h.world.objects.get(h.world.objects.index_of_uuid(&root).unwrap()).unwrap();
            assert!(same_dimensions(object.scale, authored * Vec3::from_array(entry.scale)));
        }
    }
}

#[test]
fn scene_builder_overlaps_four_measured_placements_across_two_originals() {
    let mut h = Harness::new();
    let ids = saved_entries(&mut h, 6);
    h.tool.publish_local_entries(&h.world, &ids[..2]);
    for _ in 0..100 {
        draft_frame(&mut h);
    }
    assert_eq!(h.tool.draft_book.as_ref().unwrap().summary().published, 2);
    let pool = h.tool.object_placer.parcel.display_parcel().unwrap().1;
    let (observed, sampled) = h.tool.draft_pool_usage(pool).unwrap();
    let baseline = h.tool.draft_reserved_usage(pool, observed.used, sampled);
    let reserved: i32 = ids[2..]
        .iter()
        .map(|id| {
            let entry = h.tool.draft_book.as_ref().unwrap().entry(*id).unwrap();
            let sample = &h.tool.object_placer.samples[&entry.item];
            sample.quote(sample.authored_size).unwrap() as i32
        })
        .sum();
    h.tool.publish_local_entries(&h.world, &ids[2..]);
    let mut costs = Vec::new();
    let mut max_flight = 0;
    let mut checked_shared_reservation = false;
    for tick in 0..180 {
        h.now += Duration::from_millis(100);
        h.tool.advance_draft_publish(&h.world, &BuildSettings::default(), None, h.now);
        if tick < 55 {
            while let Some(i) = h
                .tool
                .out
                .iter()
                .position(|cmd| matches!(cmd, NetCommand::Build(BuildCmd::Cap { cap, .. }) if cap == "GetObjectCost"))
            {
                costs.push(h.tool.out.remove(i));
            }
        } else if tick == 55 {
            h.tool.out.append(&mut costs);
        }
        max_flight = max_flight.max(h.tool.draft_book.as_ref().unwrap().summary().in_flight);
        if h.tool.draft_book.as_ref().unwrap().summary().in_flight == 4 {
            let (observed, sampled) = h.tool.draft_pool_usage(pool).unwrap();
            let projected = h.tool.draft_reserved_usage(pool, observed.used, sampled);
            assert!(
                projected >= baseline + reserved,
                "four outstanding jobs share an accumulated floor, not four independent baselines"
            );
            assert_eq!(
                h.tool.draft_reserved_usage(pool, projected, sampled),
                projected,
                "a simulator total that already counts the reservations must not add them again"
            );
            checked_shared_reservation = true;
        }
        h.pump(None);
    }
    assert_eq!(
        max_flight, 4,
        "all four measured placements can make progress before the first LI reply"
    );
    assert!(
        checked_shared_reservation,
        "the regression must observe all four simultaneous reservations"
    );
    let summary = h.tool.draft_book.as_ref().unwrap().summary();
    assert_eq!((summary.in_flight, summary.published, h.sends, h.duplicates), (0, 6, 2, 4));
}

#[test]
fn scene_builder_three_hundred_entries_pipeline_disjoint_duplicates_and_confirm_exact_poses() {
    use crate::build::local_draft::{DraftEntry, DraftStatus};
    let (mut h, _scene, _) = batch_fixture();
    h.tool.use_memory_draft(&h.world);
    let mut entries = Vec::new();
    for n in 0..300 {
        let position = h.point + Vec3::new((n % 20) as f32 * 0.5, (n / 20) as f32 * 0.5, 0.);
        entries.push(DraftEntry::new(
            if n % 2 == 0 { h.first } else { h.second },
            position.to_array(),
            Quat::from_rotation_z((n % 5) as f32 * 0.25).to_array(),
            [1.; 3],
            None,
        ));
    }
    h.tool.draft_book.as_mut().unwrap().add(entries).unwrap();
    h.tool.publish_region_draft(&h.world);
    let mut deferred = std::collections::VecDeque::new();
    let mut outstanding = 0;
    let mut parcel_queries = 0;
    let mut elapsed = 0;
    for tick in 0..5000 {
        // A synthetic 20 Hz viewer; return the duplicate's first world update
        // after 600 ms. Reverse each frame's available events for independent
        // ordering; all identity/property, transform and cost code is real.
        h.now += Duration::from_millis(50);
        let mut ready = Vec::new();
        while deferred.front().is_some_and(|(at, _)| *at <= tick) {
            let (_, events) = deferred.pop_front().unwrap();
            ready.push(events);
        }
        for events in ready.into_iter().rev() {
            for event in events {
                h.world.apply(event);
            }
        }
        h.tool.advance_draft_publish(&h.world, &Default::default(), None, h.now);
        for cmd in std::mem::take(&mut h.tool.out) {
            match cmd {
                NetCommand::Build(
                    copy @ BuildCmd::Duplicate {
                        placement_source: Some(_), ..
                    },
                ) => {
                    assert!(h.tool.dispatch_draft_copy(&h.world, &Default::default(), &copy, true));
                    h.duplicates += 1;
                    deferred.push_back((tick + 12, h.sim.reply(&h.world, &copy)));
                }
                other => {
                    parcel_queries += usize::from(matches!(&other, NetCommand::Build(BuildCmd::ParcelRequest { .. })));
                    h.tool.out.push(other);
                }
            }
        }
        outstanding = outstanding.max(deferred.len());
        h.pump(None);
        elapsed = tick + 1;
        if !h.tool.draft_publishing() {
            break;
        }
    }
    let book = h.tool.draft_book.as_ref().unwrap();
    assert_eq!(
        (h.sends, h.duplicates, book.summary().published),
        (2, 298, 300),
        "{}",
        h.tool.draft_session.notice
    );
    let mut roots = HashSet::new();
    for e in book.entries() {
        let DraftStatus::Published(root) = e.status else {
            panic!("missing confirmation")
        };
        assert!(roots.insert(root));
        let o = h.world.objects.get(h.world.objects.index_of_uuid(&root).unwrap()).unwrap();
        assert!(o.position.abs_diff_eq(Vec3::from_array(e.position), 0.002));
        assert!(o.rotation.dot(Quat::from_array(e.rotation)).abs() >= 0.99999);
    }
    assert_eq!(
        outstanding, 6,
        "six landed sends should await independent simulator births together"
    );
    eprintln!("300-item DemoSim: {elapsed} x 50 ms ticks, {outstanding} peak unanswered births, {parcel_queries} parcel requests");
}

#[test]
fn scene_builder_delayed_duplicate_and_reversed_replies_keep_each_root_at_its_saved_pose() {
    use crate::build::local_draft::DraftStatus;
    for coincident in [false, true] {
        let mut h = Harness::new();
        let ids = saved_entries(&mut h, 5);
        if coincident {
            let book = h.tool.draft_book.as_mut().unwrap();
            let mut near = book.entry(ids[4]).unwrap().clone();
            near.position = book.entry(ids[2]).unwrap().position;
            near.position[0] += 0.075; // overlapping 5 cm birth tolerances
            book.update(near).unwrap();
        }
        h.tool.publish_local_entries(&h.world, &ids[..1]);
        for _ in 0..60 {
            draft_frame(&mut h);
        }
        h.tool.publish_local_entries(&h.world, &[ids[2], ids[4]]);
        let mut delayed = None;
        let mut release = 0;
        let mut delayed_root = None;
        for tick in 0..120 {
            h.now += Duration::from_millis(100);
            h.tool.advance_draft_publish(&h.world, &BuildSettings::default(), None, h.now);
            if delayed_root.is_none()
                && let Some(i) = h
                    .tool
                    .out
                    .iter()
                    .position(|cmd| matches!(cmd, NetCommand::Build(BuildCmd::Duplicate { .. })))
                && let NetCommand::Build(copy) = h.tool.out.remove(i)
            {
                assert!(h.tool.dispatch_draft_copy(&h.world, &Default::default(), &copy, true));
                let events = h.sim.reply(&h.world, &copy);
                let NetEvent::ObjectUpdates { objects, .. } = &events[0] else {
                    panic!("missing duplicate birth")
                };
                delayed_root = Some(objects[0].full_id);
                h.duplicates += 1;
                delayed = Some(events);
                release = tick + 12;
            }
            h.pump(None);
            if tick == release
                && let Some(events) = delayed.take()
            {
                assert_eq!(h.duplicates, if coincident { 1 } else { 2 }, "coincident births must serialize");
                for event in events {
                    h.world.apply(event);
                }
            }
        }
        let book = h.tool.draft_book.as_ref().unwrap();
        assert_eq!(book.entry(ids[2]).unwrap().status, DraftStatus::Published(delayed_root.unwrap()));
        let DraftStatus::Published(other) = book.entry(ids[4]).unwrap().status else {
            panic!("missing second birth")
        };
        assert_ne!(Some(other), delayed_root);
        assert_eq!((h.sends, h.duplicates), (1, 2));
    }
}

#[test]
fn arrange_brush_repeated_strokes_respect_saved_spacing_and_right_release_restores_paint() {
    let (mut h, scene, settings) = draft_gesture_fixture();
    let center = (300., 300.);
    h.tool.set_brush_enabled(&h.world, true);
    h.tool.arrange_brush.density = 1;
    let paint = |h: &mut Harness| {
        h.tool.arrange_down(&h.world, &settings, &scene, center, Mods::default());
        h.tool.arrange_up(&h.world, &settings, Some(&scene), center, Mods::default());
    };
    paint(&mut h);
    paint(&mut h);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().entries().len(), 1);
    h.tool.brush_erase_press(&h.world, &settings, &scene, center);
    assert!(h.tool.arrange_brush.erasing);
    h.tool.end_brush_erase();
    assert!(!h.tool.arrange_brush.erasing);
    assert!(h.tool.draft_book.as_ref().unwrap().entries().is_empty());
    paint(&mut h);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().entries().len(), 1);
    h.tool.arrange_brush.avoid_crowding = false;
    paint(&mut h);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().entries().len(), 2);
}

#[test]
fn arrange_brush_modifier_anchors_preview_and_honors_cancel() {
    let (mut h, scene, s) = draft_gesture_fixture();
    h.tool.set_brush_enabled(&h.world, true);
    h.tool.arrange_brush.density = 1;
    h.tool
        .arrange_hover(&h.world, &s, Some(&scene), (300., 300.), Mods::default(), false);
    assert!(h.tool.begin_brush_adjustment(PlacementAdjustment::Offset));
    let anchor = h.tool.brush_adjusting_at().unwrap();
    h.tool.brush_adjust_by(0., -40.);
    h.tool
        .arrange_hover(&h.world, &s, Some(&scene), (415., 300.), Mods::default(), false);
    assert_eq!(h.tool.brush_adjusting_at(), Some(anchor));
    assert!((h.tool.arrange_brush.height - 1.).abs() < 0.001);
    assert!(h.tool.draft_book.as_ref().unwrap().entries().is_empty());
    h.tool.finish_brush_adjustment(true);
    assert_eq!(h.tool.arrange_brush.height, 0.);
    for (mode, delta) in [(PlacementAdjustment::Rotation, (40., 0.)), (PlacementAdjustment::Scale, (0., -40.))] {
        assert!(h.tool.begin_brush_adjustment(mode));
        h.tool.brush_adjust_by(delta.0, delta.1);
        h.tool.finish_brush_adjustment(false);
    }
    assert_eq!((h.tool.arrange_brush.spacing, h.tool.arrange_brush.radius), (2.5, 4.));
}

#[test]
fn arrange_publish_overlap_stop_teleport_and_external_land_use_preserve_in_flight_receipts() {
    #[derive(Clone, Copy, PartialEq)]
    enum Action {
        Stop,
        Teleport,
        Fill,
        LostSecondReply,
    }
    for action in [Action::Stop, Action::Teleport, Action::Fill, Action::LostSecondReply] {
        let mut h = Harness::new();
        let ids = saved_entries(&mut h, 7);
        h.tool.publish_local_entries(&h.world, &[ids[0]]);
        for _ in 0..60 {
            draft_frame(&mut h);
        }
        h.tool.publish_local_entries(&h.world, &[ids[2], ids[4], ids[6]]);
        let mut cost_request = None;
        let mut acted = false;
        let mut sent_before_fill = 0;
        for _ in 0..220 {
            h.now += Duration::from_millis(100);
            h.tool.advance_draft_publish(&h.world, &BuildSettings::default(), None, h.now);
            if !acted
                && cost_request.is_none()
                && let Some(i) = h
                    .tool
                    .out
                    .iter()
                    .position(|cmd| matches!(cmd, NetCommand::Build(BuildCmd::Cap { cap, .. }) if cap == "GetObjectCost"))
            {
                cost_request = Some(h.tool.out.remove(i));
                if action == Action::Fill {
                    let parcel = Arc::make_mut(h.world.parcel.as_mut().unwrap());
                    // Land is already one LI over capacity once the simulator
                    // counts all commands that have passed admission this tick.
                    let dispatched = h
                        .tool
                        .out
                        .iter()
                        .filter(|c| matches!(c, NetCommand::Build(BuildCmd::Duplicate { .. } | BuildCmd::RezInventory(_))))
                        .count();
                    sent_before_fill = h.sends + h.duplicates + dispatched;
                    parcel.sim_total_prims = parcel.sim_max_prims - sent_before_fill as i32 + 1;
                    h.tool.object_placer.parcel.invalidate();
                    acted = true;
                    h.tool.out.push(cost_request.take().unwrap());
                }
            }
            if !acted
                && action == Action::LostSecondReply
                && h.duplicates == 1
                && let Some(i) = h
                    .tool
                    .out
                    .iter()
                    .position(|cmd| matches!(cmd, NetCommand::Build(BuildCmd::Duplicate { .. })))
                && let NetCommand::Build(copy) = h.tool.out.remove(i)
            {
                // The durable send actually leaves the viewer, but no world
                // update ever identifies it. The earlier validated copy must
                // finish, while this entry remains uncertain with no retry.
                assert!(h.tool.dispatch_draft_copy(&h.world, &BuildSettings::default(), &copy, true));
                acted = true;
                h.tool.out.push(cost_request.take().unwrap());
            }
            h.pump(None);
            if !acted && h.duplicates == 2 {
                assert_eq!(h.tool.draft_book.as_ref().unwrap().summary().in_flight, 2);
                if action == Action::Teleport {
                    h.tool.select_draft_region(&h.world, false);
                } else {
                    h.tool.stop_draft_queue();
                }
                acted = true;
                h.tool.out.push(cost_request.take().expect("missing first duplicate's deferred LI"));
                h.pump(None);
            }
        }
        assert!(acted);
        assert!(!h.tool.draft_publishing());
        assert!(h.deletes.is_empty());
        if action == Action::Teleport {
            assert_eq!((h.sends, h.duplicates), (1, 2));
            assert!(h.tool.draft_book.is_none());
        } else if action == Action::LostSecondReply {
            use crate::build::local_draft::DraftStatus;
            let book = h.tool.draft_book.as_ref().unwrap();
            let summary = book.summary();
            // The next disjoint copy was already committed to the wire before
            // its predecessor timed out. Each retains its independent journal row.
            assert_eq!(book.entry(ids[4]).unwrap().status, DraftStatus::InFlight);
            for slot in [0, 2, 6] {
                assert!(matches!(book.entry(ids[slot]).unwrap().status, DraftStatus::Published(_)));
            }
            assert_eq!((summary.published, summary.in_flight, summary.local), (3, 1, 3));
            assert_eq!((h.sends, h.duplicates), (1, 2));
        } else {
            let summary = h.tool.draft_book.as_ref().unwrap().summary();
            assert_eq!(summary.in_flight, 0);
            let published = if action == Action::Fill { sent_before_fill } else { 3 };
            assert_eq!(summary.published, published);
            assert_eq!(summary.local, 7 - published);
            assert_eq!(h.sends + h.duplicates, published);
        }
    }
}

#[test]
fn arrange_make_live_elevated_root_uses_received_land_then_moves_the_identified_copy() {
    use crate::build::local_draft::DraftStatus;
    let (mut h, scene, _) = batch_fixture();
    let id = saved_entries(&mut h, 1)[0];
    let book = h.tool.draft_book.as_mut().unwrap();
    let mut entry = book.entry(id).unwrap().clone();
    let target = Vec3::from_array(entry.position) + Vec3::Z * 25.;
    entry.position = target.to_array();
    book.update(entry).unwrap();
    let land = crate::build::placer_surface::terrain(&h.world, target).unwrap().point;
    h.tool.cam.eye = target + Vec3::X * 3.;
    h.tool.publish_local_entries(&h.world, &[id]);
    let mut births = 0;
    for _ in 0..150 {
        h.now += Duration::from_millis(100);
        h.tool
            .advance_draft_publish(&h.world, &BuildSettings::default(), Some(&scene), h.now);
        for command in &h.tool.out {
            if let NetCommand::Build(BuildCmd::RezInventory(rez)) = command {
                assert!(rez.target.is_nil());
                assert_eq!(rez.ray_start.truncate(), target.truncate());
                assert_eq!(rez.ray_end.truncate(), target.truncate());
                assert!(rez.ray_start.z > land.z && rez.ray_end.z <= land.z);
                let book = h.tool.draft_book.as_ref().unwrap();
                assert_eq!(book.entry(id).unwrap().status, DraftStatus::InFlight);
                assert_eq!(book.birth_contact(id), Some((land.to_array(), None)));
                births += 1;
            }
        }
        h.pump(None);
        if !h.tool.draft_publishing() {
            break;
        }
    }
    assert_eq!(births, 1);
    let book = h.tool.draft_book.as_ref().unwrap();
    assert_eq!(book.birth_contact(id), None);
    let DraftStatus::Published(root) = book.entry(id).unwrap().status else {
        panic!("missing publication: {}", h.tool.draft_session.notice);
    };
    let index = h.world.objects.index_of_uuid(&root).unwrap();
    assert!(h.world.objects.get(index).unwrap().position.abs_diff_eq(target, 0.002));
}

#[test]
fn arrange_make_live_no_received_support_keeps_the_entry_local_without_sending() {
    let mut h = Harness::new();
    let id = saved_entries(&mut h, 1)[0];
    let region = h.world.regions.get_mut(&h.world.main_region.unwrap()).unwrap();
    region.heightmap = crate::world::terrain::Heightmap::new(256, 256);
    h.tool.publish_local_entries(&h.world, &[id]);
    for _ in 0..25 {
        draft_frame(&mut h);
    }
    assert_eq!(h.sends, 0);
    assert!(!h.tool.draft_publishing());
    assert_eq!(h.tool.draft_book.as_ref().unwrap().summary().local, 1);
    assert_eq!(h.tool.draft_session.notice, aurora_i18n::tr!("arrange-draft-birth-surface"));
}

#[test]
fn arrange_make_live_refusal_reports_the_alert_and_requires_inspection_before_retry() {
    let mut h = Harness::new();
    let id = saved_entries(&mut h, 1)[0];
    let alert = "Can't rez object: failed to calculate rez position.";
    h.tool.publish_local_entries(&h.world, &[id]);
    let mut births = 0;
    for _ in 0..40 {
        h.now += Duration::from_millis(100);
        h.tool.advance_draft_publish(&h.world, &BuildSettings::default(), None, h.now);
        h.tool.out.retain(|cmd| {
            if matches!(cmd, NetCommand::Build(BuildCmd::RezInventory(_))) {
                births += 1;
                false
            } else {
                true
            }
        });
        h.pump(None);
        if births == 1 {
            h.world.apply(NetEvent::Alert { message: alert.into() });
            break;
        }
    }
    draft_frame(&mut h);
    assert_eq!(births, 1);
    assert_eq!(h.tool.draft_session.notice, alert);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().summary().in_flight, 1);
    assert!(!h.tool.can_make_live(&h.world));
    assert!(!h.tool.draft_publishing());
    assert_eq!(h.sends + h.duplicates, 0);
}

#[test]
fn arrange_make_live_targets_the_mesh_and_accepts_a_birth_at_its_collision_base() {
    use crate::build::local_draft::DraftStatus;
    let (mut h, scene, _) = batch_fixture();
    // The indexed mesh fixture draws one -X face. Rotate that face upwards and
    // stretch its local X so that the displayed top is 30 m above its physical base.
    let support = crate::demo::action_id(970);
    let index = h.world.objects.index_of_uuid(&support).unwrap();
    let centre = h.point + Vec3::Z * 35.;
    let object = h.world.objects.get_mut(index).unwrap();
    object.position = centre;
    object.rotation = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
    object.scale = Vec3::new(30., 8., 8.);
    let target = centre + Vec3::Z * 16.;
    let base_z = centre.z - 15.;
    h.point = target;
    h.tool.cam.eye = target + Vec3::Z * 4.;
    let id = saved_entries(&mut h, 1)[0];
    h.tool.publish_local_entries(&h.world, &[id]);
    let mut births = 0;
    for _ in 0..150 {
        h.now += Duration::from_millis(100);
        h.tool
            .advance_draft_publish(&h.world, &BuildSettings::default(), Some(&scene), h.now);
        for command in &mut h.tool.out {
            if let NetCommand::Build(BuildCmd::RezInventory(rez)) = command {
                assert_eq!(rez.target, support, "expected named mesh support");
                assert!(rez.ray_end.z > base_z + 25.);
                assert!(2. * rez.ray_end.z - rez.ray_start.z < base_z);
                let (upper, lower) = h.tool.draft_book.as_ref().unwrap().birth_contact(id).unwrap();
                assert!(upper[2] >= rez.ray_end.z && lower.unwrap() <= base_z);
                // The offline sim uses ray_end for its birth. Emulate the region
                // replying from the thin collision surface, well below the drawn top.
                rez.ray_end.z = base_z;
                births += 1;
            }
        }
        h.pump(None);
        if !h.tool.draft_publishing() {
            break;
        }
    }
    assert_eq!(births, 1);
    let book = h.tool.draft_book.as_ref().unwrap();
    let DraftStatus::Published(id) = book.entry(id).unwrap().status else {
        panic!("did not confirm mesh-base birth: {}", h.tool.draft_session.notice);
    };
    let object = h.world.objects.get(h.world.objects.index_of_uuid(&id).unwrap()).unwrap();
    assert!(object.position.abs_diff_eq(target, 0.002));
}

#[test]
fn arrange_saved_transform_reopens_without_rerolling_members_and_undo_restores_poses() {
    let (mut h, scene, settings) = draft_gesture_fixture();
    h.tool.begin_arrange_line(&h.world);
    for px in [(300., 300.), (415., 300.)] {
        h.tool.arrange_down(&h.world, &settings, &scene, px, Mods::default());
        h.tool.arrange_up(&h.world, &settings, Some(&scene), px, Mods::default());
    }
    let id = last_saved_line(&h.tool);
    h.tool.select_saved_line(&h.world, id);
    let book = h.tool.draft_book.as_ref().unwrap();
    let original = book.line(id).unwrap().clone();
    let old_entries: Vec<_> = original.members.iter().map(|id| book.entry(*id).unwrap().clone()).collect();
    assert!(old_entries.len() >= 2);
    let model = LayoutTransform {
        random_rotation: true,
        ..Default::default()
    };
    h.tool.arrange_line.as_mut().unwrap().transform = model;
    h.tool.line_setting_changed();
    h.tool.line_refresh(&h.world, &scene);
    let book = h.tool.draft_book.as_ref().unwrap();
    let edited = book.line(id).unwrap().clone();
    assert_eq!(edited.transform, Some(model));
    assert_eq!(edited.members, original.members);
    for old in &old_entries {
        let new = book.entry(old.id).unwrap();
        assert_eq!(new.item, old.item);
        assert_eq!(new.scale, old.scale);
        assert_ne!(new.rotation, old.rotation);
    }
    let encoded = serde_json::to_vec(&edited).unwrap();
    let decoded: crate::build::local_draft::SavedLine = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(decoded, edited);
    h.tool.begin_new_line(&h.world);
    h.tool.select_saved_line(&h.world, id);
    assert_eq!(h.tool.arrange_line.as_ref().unwrap().transform, model);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().line(id), Some(&edited));
    h.tool.draft_book.as_mut().unwrap().undo().unwrap();
    h.tool.line_refresh(&h.world, &scene);
    let book = h.tool.draft_book.as_ref().unwrap();
    assert_eq!(book.line(id), Some(&original));
    for old in &old_entries {
        assert_eq!(book.entry(old.id), Some(old));
    }
}

#[test]
fn scene_builder_late_land_impact_confirms_the_same_journaled_world_object() {
    let mut h = Harness::new();
    let id = saved_entries(&mut h, 1)[0];
    h.tool.publish_local_entries(&h.world, &[id]);
    let mut costs = Vec::new();
    let mut identity = None;
    for tick in 0..270 {
        h.now += Duration::from_millis(100);
        h.tool.advance_draft_publish(&h.world, &BuildSettings::default(), None, h.now);
        if tick < 210 {
            for cmd in std::mem::take(&mut h.tool.out) {
                if matches!(&cmd, NetCommand::Build(BuildCmd::Cap { cap, .. }) if cap == "GetObjectCost") {
                    costs.push(cmd);
                } else {
                    h.tool.out.push(cmd);
                }
            }
        } else if tick == 210 {
            assert!(!costs.is_empty() && h.tool.draft_publishing());
            identity = h.tool.draft_book.as_ref().unwrap().identified_root(id);
            assert!(identity.is_some(), "the UUID must survive the old common 15-second deadline");
            h.tool.out.append(&mut costs);
        }
        h.pump(None);
    }
    assert_eq!(h.sends + h.duplicates, 1);
    assert_eq!(
        h.tool.draft_book.as_ref().unwrap().entry(id).unwrap().status,
        crate::build::local_draft::DraftStatus::Published(identity.unwrap())
    );
}

#[test]
fn scene_builder_cold_resized_source_is_measured_after_ready_sibling_then_published() {
    use crate::build::local_draft::DraftStatus;
    let (mut h, mut scene, _) = batch_fixture();
    h.world.agent.position = h.point + Vec3::Z;
    let ids = saved_entries(&mut h, 2);
    let book = h.tool.draft_book.as_mut().unwrap();
    let mut cold = book.entry(ids[0]).unwrap().clone();
    cold.scale = [1.125, 0.9, 1.];
    book.update(cold.clone()).unwrap();
    // A render template can outlive its measurement. The user is browsing a
    // different source: the measurement must use precisely the saved original.
    scene.install_test_arrange_template(h.first);
    scene.install_test_arrange_template(h.second);
    h.tool.object_placer.sources.select(&h.world.inventory, h.second);
    h.tool.object_placer.sources.refresh(&mut h.world.inventory);
    h.tool.publish_local_entries(&h.world, &ids);
    let mut saw_ready_first = false;
    for _ in 0..340 {
        h.now += Duration::from_millis(100);
        h.tool.update_placer_receipt(&h.world, h.now);
        h.tool.advance_preparation(&h.world, &BuildSettings::default(), Some(&scene), h.now);
        h.tool
            .advance_draft_publish(&h.world, &BuildSettings::default(), Some(&scene), h.now);
        h.pump(None);
        let book = h.tool.draft_book.as_ref().unwrap();
        saw_ready_first |= matches!(book.entry(ids[1]).unwrap().status, DraftStatus::Published(_))
            && book.entry(ids[0]).unwrap().status == DraftStatus::Local;
        if !h.tool.draft_publishing() {
            break;
        }
    }
    assert!(saw_ready_first);
    let DraftStatus::Published(root) = h.tool.draft_book.as_ref().unwrap().entry(ids[0]).unwrap().status else {
        panic!("missing resized placement: {} / {}", h.tool.status, h.tool.draft_session.notice);
    };
    let sample = &h.tool.object_placer.samples[&cold.item];
    let obj = h.world.objects.get(h.world.objects.index_of_uuid(&root).unwrap()).unwrap();
    assert!(same_dimensions(obj.scale, sample.authored_size * Vec3::from_array(cold.scale)));
    assert_eq!(
        (h.sends + h.duplicates, h.deletes.len()),
        (3, 1),
        "one measurement, two final objects"
    );
}

#[test]
fn scene_builder_clear_dismisses_unconfirmed_entries_without_a_world_command() {
    let mut h = Harness::new();
    let ids = saved_entries(&mut h, 2);
    let book = h.tool.draft_book.as_mut().unwrap();
    book.begin_publish(ids[1]).unwrap();
    let root = Uuid::new_v4();
    book.identify_publish(ids[1], root).unwrap();
    assert!(h.tool.clear_local_placements(&h.world));
    let mut drawn = Vec::new();
    h.tool.arrange_preview_instances(&h.world, &mut drawn);
    assert!(drawn.is_empty());
    let book = h.tool.draft_book.as_ref().unwrap();
    assert!(book.entry(ids[1]).is_none());
    assert_eq!(book.summary().in_flight, 0);
    assert_eq!(book.summary().local, 0);
    assert!(!h.tool.can_make_live(&h.world));
    assert_eq!((h.sends, h.duplicates, h.deletes.len()), (0, 0, 0));
}

#[test]
fn scene_builder_old_unconfirmed_row_holds_only_its_conflicting_birth() {
    use crate::build::local_draft::DraftStatus;
    for known in [false, true] {
        let mut h = Harness::new();
        let ids = saved_entries(&mut h, 4);
        let book = h.tool.draft_book.as_mut().unwrap();
        let original = book.entry(ids[0]).unwrap().clone();
        let mut coincident = book.entry(ids[2]).unwrap().clone();
        coincident.position = original.position;
        book.update(coincident).unwrap();
        book.begin_publish_at(ids[0], original.position, None).unwrap();
        let preserved_root = known.then(Uuid::new_v4);
        if let Some(root) = preserved_root {
            book.identify_publish(ids[0], root).unwrap();
        }
        // The blocked sibling is first, and the old Submit is included in this
        // explicit request. Neither may be sent. Both independent rows finish.
        h.tool.publish_local_entries(&h.world, &[ids[2], ids[0], ids[1], ids[3]]);
        for _ in 0..180 {
            draft_frame(&mut h);
        }
        let book = h.tool.draft_book.as_ref().unwrap();
        assert_eq!(book.entry(ids[0]).unwrap().status, DraftStatus::InFlight);
        assert_eq!(book.identified_root(ids[0]), preserved_root);
        assert_eq!(book.entry(ids[2]).unwrap().status, DraftStatus::Local);
        assert!(matches!(book.entry(ids[1]).unwrap().status, DraftStatus::Published(_)));
        assert!(matches!(book.entry(ids[3]).unwrap().status, DraftStatus::Published(_)));
        assert_eq!((h.sends + h.duplicates, h.deletes.len()), (2, 0));
        assert!(!h.tool.draft_publishing());
        assert_eq!(
            h.tool.draft_session.notice,
            aurora_i18n::tr!("build-placer-batch-review", confirmed = 2, unconfirmed = 0, local = 1)
        );
    }
}

#[test]
fn scene_builder_late_inventory_birth_confirms_once_after_independent_rows_finish() {
    use crate::build::local_draft::DraftStatus;
    let mut h = Harness::new();
    let ids = saved_entries(&mut h, 4);
    h.tool.publish_local_entries(&h.world, &[ids[0], ids[1], ids[3]]);
    let mut delayed = None;
    let mut root = None;
    for tick in 0..240 {
        h.now += Duration::from_millis(100);
        h.tool.advance_draft_publish(&h.world, &BuildSettings::default(), None, h.now);
        if root.is_none()
            && let Some(i) = h
                .tool
                .out
                .iter()
                .position(|cmd| matches!(cmd, NetCommand::Build(BuildCmd::RezInventory(_))))
            && let NetCommand::Build(rez) = h.tool.out.remove(i)
        {
            let events = h.sim.reply(&h.world, &rez);
            let NetEvent::ObjectUpdates { objects, .. } = &events[0] else {
                panic!("missing inventory birth")
            };
            root = Some(objects[0].full_id);
            delayed = Some(events);
            h.sends += 1;
        }
        h.pump(None);
        if tick == 180 {
            let book = h.tool.draft_book.as_ref().unwrap();
            assert_eq!(
                book.summary().published,
                2,
                "both independent placements finish before the late update"
            );
            assert_eq!(book.entry(ids[0]).unwrap().status, DraftStatus::InFlight);
            assert!(!h.tool.draft_publishing());
            assert_eq!(h.tool.draft_session.review_count(book), 0);
            assert!(
                !h.tool.draft_session.can_review(book.entry(ids[0]).unwrap()),
                "this receipt can still confirm"
            );
            assert!(h.tool.can_make_live(&h.world), "unsubmitted siblings remain available");
            let pool = (h.world.main_region.unwrap(), h.world.agent_id, 0);
            let other_pool = (pool.0, Uuid::from_u128(920_003), 0);
            assert_eq!(
                h.tool.unresolved_publications_in_pool(pool),
                1,
                "a late receipt still makes its owner pool provisional"
            );
            assert_eq!(
                h.tool.unresolved_publications_in_pool(other_pool),
                0,
                "a known receipt must not make another owner's pool uncertain"
            );
            assert_eq!(
                h.tool.publication_progress(&h.world).unwrap(),
                aurora_i18n::tr!(
                    "arrange-live-waiting-replies",
                    count = 1,
                    name = super::super::object_placer_source::label(&h.world.inventory, book.entry(ids[0]).unwrap().item)
                )
            );
            for event in delayed.take().unwrap() {
                h.world.apply(event);
            }
        }
    }
    let book = h.tool.draft_book.as_ref().unwrap();
    assert_eq!(book.entry(ids[0]).unwrap().status, DraftStatus::Published(root.unwrap()));
    assert_eq!(book.summary().published, 3);
    assert_eq!((h.sends + h.duplicates, h.deletes.len()), (3, 0));
    assert!(h.tool.draft_session.notice.is_empty());
    assert_eq!(
        h.tool
            .unresolved_publications_in_pool((h.world.main_region.unwrap(), h.world.agent_id, 0)),
        0
    );
}

#[test]
fn scene_builder_unconfirmed_inventory_charge_prevents_overbooking_the_parcel() {
    let mut h = Harness::new();
    let ids = saved_entries(&mut h, 2);
    h.tool.draft_book.as_mut().unwrap().begin_publish(ids[0]).unwrap();
    let parcel = Arc::make_mut(h.world.parcel.as_mut().unwrap());
    parcel.sim_max_prims = parcel.sim_total_prims + UNMEASURED_HEADROOM;
    h.tool.publish_region_draft(&h.world);
    for _ in 0..40 {
        draft_frame(&mut h);
    }
    let summary = h.tool.draft_book.as_ref().unwrap().summary();
    assert_eq!((summary.local, summary.in_flight, summary.published), (1, 1, 0));
    assert_eq!((h.sends, h.duplicates), (0, 0));
}

#[test]
fn scene_builder_removed_warm_sample_still_separates_distant_same_originals() {
    use crate::build::local_draft::DraftStatus;
    let mut h = Harness::new();
    let ids = saved_entries(&mut h, 3);
    let folder = std::env::temp_dir().join(format!("aurora-source-extent-{}", Uuid::new_v4()));
    h.tool.load_object_measurements(&folder, h.world.agent_id, "fixture");
    h.tool.object_info.bounds(
        &h.world.inventory.items[&h.first],
        Vec3::ONE,
        Quat::IDENTITY,
        Vec3::splat(-0.5),
        Vec3::splat(0.5),
        false,
    );
    assert!(!h.tool.object_placer.samples.contains_key(&h.first));
    let book = h.tool.draft_book.as_mut().unwrap();
    let mut separated = book.entry(ids[2]).unwrap().clone();
    separated.position[0] += 15.;
    book.update(separated).unwrap();
    book.begin_publish(ids[0]).unwrap();
    h.tool.publish_local_entries(&h.world, &[ids[2]]);
    for _ in 0..60 {
        draft_frame(&mut h);
    }
    let book = h.tool.draft_book.as_ref().unwrap();
    assert_eq!(book.entry(ids[0]).unwrap().status, DraftStatus::InFlight);
    assert!(matches!(book.entry(ids[2]).unwrap().status, DraftStatus::Published(_)));
    assert_eq!(h.sends, 1);
    assert!(crate::saves::wait(Duration::from_secs(5)));
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn scene_builder_make_live_seeds_a_repeated_original_before_draining_known_copies() {
    let mut h = Harness::new();
    let ids = saved_entries(&mut h, 7);
    // A, A, A, B, B. The two unselected rows never enter the dispatcher.
    h.tool.publish_local_entries(&h.world, &[ids[0], ids[2], ids[4], ids[1], ids[3]]);
    let mut births = Vec::new();
    for _ in 0..250 {
        let before = (h.sends, h.duplicates);
        draft_frame(&mut h);
        if h.sends > before.0 {
            births.push("inventory");
        }
        if h.duplicates > before.1 {
            births.push("duplicate");
        }
        if !h.tool.draft_publishing() {
            break;
        }
    }
    assert_eq!(births, ["inventory", "inventory", "duplicate", "duplicate", "duplicate"]);
    let summary = h.tool.draft_book.as_ref().unwrap().summary();
    assert_eq!((summary.published, summary.local, summary.in_flight), (5, 2, 0));
}

#[test]
fn scene_builder_make_live_passes_a_nearby_copy_to_use_a_disjoint_destination() {
    use crate::build::local_draft::DraftStatus;
    let mut h = Harness::new();
    let ids = saved_entries(&mut h, 7);
    let book = h.tool.draft_book.as_mut().unwrap();
    let mut neighbor = book.entry(ids[4]).unwrap().clone();
    neighbor.position = book.entry(ids[2]).unwrap().position;
    neighbor.position[0] += 0.075;
    book.update(neighbor).unwrap();
    h.tool.publish_local_entries(&h.world, &ids[..1]);
    for _ in 0..60 {
        draft_frame(&mut h);
    }
    h.tool.publish_local_entries(&h.world, &[ids[2], ids[4], ids[6]]);
    let mut first_reply = None;
    let mut release = None;
    for tick in 0..160 {
        h.now += Duration::from_millis(100);
        h.tool.advance_draft_publish(&h.world, &Default::default(), None, h.now);
        if release.is_none()
            && let Some(i) = h
                .tool
                .out
                .iter()
                .position(|cmd| matches!(cmd, NetCommand::Build(BuildCmd::Duplicate { .. })))
            && let NetCommand::Build(copy) = h.tool.out.remove(i)
        {
            assert!(h.tool.dispatch_draft_copy(&h.world, &Default::default(), &copy, true));
            first_reply = Some(h.sim.reply(&h.world, &copy));
            h.duplicates += 1;
            release = Some(tick + 12);
        }
        h.pump(None);
        if release == Some(tick) {
            let book = h.tool.draft_book.as_ref().unwrap();
            assert_eq!(book.entry(ids[4]).unwrap().status, DraftStatus::Local);
            assert_ne!(book.entry(ids[6]).unwrap().status, DraftStatus::Local);
            assert_eq!(h.duplicates, 2);
            for event in first_reply.take().unwrap() {
                h.world.apply(event);
            }
        }
    }
    assert!(release.is_some());
    assert_eq!((h.sends, h.duplicates), (1, 3));
    let book = h.tool.draft_book.as_ref().unwrap();
    let mut roots = HashSet::new();
    for id in [ids[0], ids[2], ids[4], ids[6]] {
        let row = book.entry(id).unwrap();
        let DraftStatus::Published(root) = row.status else {
            panic!("missing copy")
        };
        assert!(roots.insert(root));
        let o = h.world.objects.get(h.world.objects.index_of_uuid(&root).unwrap()).unwrap();
        assert!(o.position.abs_diff_eq(Vec3::from_array(row.position), 0.002));
    }
}

#[test]
fn scene_builder_make_live_selects_a_ready_sibling_during_cache_cleanup() {
    use crate::build::local_draft::DraftStatus;
    let (mut h, mut scene, _) = batch_fixture();
    let settings = BuildSettings::default();
    h.world.agent.position = h.point + Vec3::Z;
    let ids = saved_entries(&mut h, 2);
    let book = h.tool.draft_book.as_mut().unwrap();
    let mut cold = book.entry(ids[1]).unwrap().clone();
    cold.scale = [1.125, 1., 1.];
    book.update(cold).unwrap();
    let (temporary, removal) = pending_cache_removal(&mut h, &mut scene);
    // Separate submissions leave the still-unmeasured B ahead of ready A.
    h.tool.publish_local_entries(&h.world, &ids[1..]);
    h.tool.publish_local_entries(&h.world, &ids[..1]);
    for _ in 0..18 {
        h.now += Duration::from_millis(100);
        h.tool.advance_preparation(&h.world, &settings, Some(&scene), h.now);
        h.tool.advance_draft_publish(&h.world, &settings, Some(&scene), h.now);
        h.pump(None);
    }
    let book = h.tool.draft_book.as_ref().unwrap();
    assert_ne!(book.entry(ids[0]).unwrap().status, DraftStatus::Local);
    assert_eq!(book.entry(ids[1]).unwrap().status, DraftStatus::Local);
    assert!(h.world.objects.index_of_uuid(&temporary).is_some());
    assert_eq!(h.sends, 2, "only the warmup and the ready final placement have been sent");

    h.tool.out.push(removal);
    h.pump(None);
    scene.install_test_arrange_template(h.second);
    for _ in 0..340 {
        h.now += Duration::from_millis(100);
        h.tool.update_placer_receipt(&h.world, h.now);
        h.tool.advance_preparation(&h.world, &settings, Some(&scene), h.now);
        h.tool.advance_draft_publish(&h.world, &settings, Some(&scene), h.now);
        h.pump(None);
    }
    assert!(h.world.objects.index_of_uuid(&temporary).is_none());
    assert_eq!(h.tool.draft_book.as_ref().unwrap().summary().published, 2);
}

#[test]
fn scene_builder_clear_draft_preserves_unconfirmed_recovery_and_undo_restores_only_local_entries() {
    use crate::build::local_draft::DraftEntry;
    let (mut h, _scene, _settings) = draft_gesture_fixture();
    let entries: Vec<_> = (0..3)
        .map(|i| DraftEntry::new(h.first, [i as f32, 0., 0.], [0., 0., 0., 1.], [1.; 3], Some(1)))
        .collect();
    let ids: Vec<_> = entries.iter().map(|entry| entry.id).collect();
    let book = h.tool.draft_book.as_mut().unwrap();
    book.add(entries).unwrap();
    book.begin_publish(ids[0]).unwrap();
    book.confirm_publish(ids[0], Uuid::new_v4()).unwrap();
    book.begin_publish(ids[1]).unwrap();
    let original = book.entries().to_vec();
    assert!(h.tool.clear_local_drafts_only(&h.world));
    let book = h.tool.draft_book.as_mut().unwrap();
    assert!(book.entry(ids[2]).is_none());
    assert_eq!(book.entry(ids[0]), Some(&original[0]));
    assert_eq!(book.entry(ids[1]), Some(&original[1]));
    assert_eq!(book.summary().in_flight, 1);
    book.undo().unwrap();
    assert_eq!(book.entries(), original);
    assert_eq!(book.summary().in_flight, 1);
}

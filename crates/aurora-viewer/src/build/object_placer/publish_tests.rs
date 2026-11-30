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
    h.tool.advance_draft_publish(&h.world, &BuildSettings::default(), h.now);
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
        h.tool.advance_draft_publish(&h.world, &BuildSettings::default(), h.now);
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
    assert_eq!(h.tool.draft_book.as_ref().unwrap().summary().local, 1);
    h.tool.publish_region_draft(&h.world);
    for _ in 0..20 {
        draft_frame(&mut h);
    }
    assert_eq!((h.sends, h.transforms.len(), h.deletes.len()), (0, 0, 0));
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
    h.tool.advance_draft_publish(&h.world, &BuildSettings::default(), h.now);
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
    assert!(h.tool.toggle_brush_eraser());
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
    assert!(h.tool.toggle_brush_eraser());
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
        h.tool.advance_draft_publish(&h.world, &BuildSettings::default(), h.now);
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
        (1, 1, 1, 1, 1)
    );
    assert!(h.tool.clear_local_placements(&h.world));
    let book = h.tool.draft_book.as_mut().unwrap();
    let summary = book.summary();
    assert_eq!((summary.published, summary.in_flight, summary.local), (1, 1, 0));
    book.undo().unwrap();
    assert_eq!(book.summary().local, 1);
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
fn arrange_local_finalize_after_edits_submits_direct_release_and_completed_brush_only() {
    let (mut h, scene, settings) = draft_gesture_fixture();
    let cursor = (300., 300.);
    let mods = Mods::default();
    h.tool.set_finalize_after_edits(true);
    h.tool.arrange_down(&h.world, &settings, &scene, cursor, mods);
    assert!(!h.tool.draft_publishing());
    h.tool.arrange_up(&h.world, &settings, Some(&scene), cursor, mods);
    assert!(h.tool.draft_publishing());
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
    assert!(h.tool.draft_publishing());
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
            h.tool.advance_draft_publish(&h.world, &settings, h.now);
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
fn arrange_saved_line_compares_sources_and_spacing_before_finish_queues_the_final_members_once() {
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
    h.tool.set_finalize_after_edits(true);
    h.tool.enter_arrange_select(&h.world);
    assert!(h.tool.edit_selected_local_line(&h.world, id));
    assert!(h.tool.arrange_selecting());
    h.tool.finish_local_line_edit(&h.world, &scene);
    assert!(!h.tool.draft_publishing(), "inspecting an untouched row is not a completed edit");

    assert!(h.tool.edit_selected_local_line(&h.world, id));
    h.tool.use_sample(&h.world, h.second);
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
    // Choosing a row explicitly *does* replace this line, including when the
    // clicked object happens to be the folder's already-focused member.
    h.tool.object_placer.sources.select_inline(&h.world.inventory, next);
    h.tool.object_placer.sources.refresh(&mut h.world.inventory);
    h.tool.object_placer.sources.apply_filter(vec![next]);
    h.tool.line_refresh(&h.world, &scene);
    let replacement = h.tool.draft_book.as_ref().unwrap().line(id).unwrap();
    assert_eq!(replacement.anchors, saved.anchors);
    assert_eq!(replacement.members, saved.members);
    assert!(replacement.source.is_some_and(|recipe| recipe.random && recipe.row == next));
    assert!(replacement.slots.iter().all(|slot| slot.item == next));
}

#[test]
fn arrange_new_straight_and_continuous_publish_at_their_own_completion_points() {
    use crate::build::arrange_line::LineMode;
    for mode in [LineMode::Straight, LineMode::Continuous] {
        let (mut h, scene, settings) = draft_gesture_fixture();
        h.tool.leave_arrange_select();
        h.tool.object_placer.sources.select(&h.world.inventory, h.first);
        h.tool.set_finalize_after_edits(true);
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
        assert!(row.members.iter().all(|id| h.tool.entry_queued_for_publish(*id)));
        assert!(h.tool.active_line_id().is_none());
        assert_eq!(h.tool.arrange_line.as_ref().unwrap().mode, mode);
    }
}

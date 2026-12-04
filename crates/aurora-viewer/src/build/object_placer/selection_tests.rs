// Selection and transform gestures across editable lines and independent objects.
#[test]
fn scene_builder_parcel_selection_does_not_expand_into_the_rest_of_a_line() {
    let (mut h, scene, settings) = draft_gesture_fixture();
    h.tool.begin_arrange_line(&h.world);
    for point in [(300., 300.), (415., 300.)] {
        h.tool.arrange_down(&h.world, &settings, &scene, point, Mods::default());
        h.tool.arrange_up(&h.world, &settings, Some(&scene), point, Mods::default());
    }
    let line = h.tool.draft_book.as_ref().unwrap().lines().next().unwrap().clone();
    assert!(line.members.len() >= 2);
    let member = line.members[0];
    assert!(h.tool.select_exact_local_drafts(&h.world, &[member, member]));
    assert!(h.tool.arrange_selecting());
    assert_eq!(h.tool.selected_draft_ids(), [member]);
    assert_eq!(h.tool.single_selected_local_line(), None);
    assert_eq!(h.tool.selected_local_lines().count(), 0);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().line(line.id), Some(&line));
    // A stale popup must neither replace the selection nor select its subset.
    assert!(!h.tool.select_exact_local_drafts(&h.world, &[line.members[1], Uuid::new_v4()]));
    assert_eq!(h.tool.selected_draft_ids(), [member]);
}

#[test]
fn arrange_whole_line_selection_moves_the_guide_and_each_member_once_with_an_independent_object() {
    let (mut h, mut scene, mut settings) = draft_gesture_fixture();
    settings.snap = false;
    h.tool.leave_arrange_select();
    let click = |tool: &mut BuildTool, scene: &Scene, point, mods| {
        tool.arrange_down(&h.world, &settings, scene, point, mods);
        tool.arrange_up(&h.world, &settings, Some(scene), point, mods);
    };
    let normal = Mods::default();
    let shift = Mods { shift: true, ..normal };
    let ctrl = Mods { ctrl: true, ..normal };
    let bench_cursor = (280., 366.);
    click(&mut h.tool, &scene, bench_cursor, normal);
    let bench = h.tool.draft_book.as_ref().unwrap().entries()[0].clone();
    h.tool.begin_arrange_line(&h.world);
    for p in [(280., 300.), (405., 300.)] {
        click(&mut h.tool, &scene, p, normal);
    }
    let book = h.tool.draft_book.as_ref().unwrap();
    let row = book.lines().next().unwrap().clone();
    assert!(row.members.len() >= 2);
    let original = book.entries().to_vec();
    let off = h.world.region_offset(h.world.main_region.unwrap()).unwrap();
    let project = |id| {
        h.tool
            .cam
            .project_px(off + Vec3::from_array(book.entry(id).unwrap().position))
            .unwrap()
    };
    let first = project(row.members[0]);
    let second = project(row.members[1]);
    h.tool.enter_arrange_select(&h.world);
    scene.load_test_arrange_instances(&h.world, &h.tool);
    h.tool.arrange_hover(&h.world, &settings, Some(&scene), first, normal, false);
    assert_eq!(h.tool.hovered_local_line(), Some(row.id));
    assert!(h.tool.selected_draft_ids().is_empty());
    click(&mut h.tool, &scene, first, normal);
    assert!(h.tool.arrange_selecting());
    assert_eq!(h.tool.single_selected_local_line(), Some(row.id));
    assert_eq!(h.tool.selected_draft_ids(), row.members);
    assert_eq!(h.tool.active_line_id(), Some(row.id));
    click(&mut h.tool, &scene, second, shift);
    assert_eq!(h.tool.selected_draft_ids(), row.members);
    click(&mut h.tool, &scene, bench_cursor, shift);
    assert_eq!(h.tool.selected_draft_ids().len(), row.members.len() + 1);
    assert_eq!(h.tool.active_line_id(), None);
    let replacement = if row.slots[0].item == h.first { h.second } else { h.first };
    // Browsing another asset keeps Select and its formation. An eyedropper
    // match intentionally enters Place, so it is a different interaction.
    h.tool.object_placer.sources.select_inline(&h.world.inventory, replacement);
    assert_eq!(h.tool.object_placer.sources.current_item(&h.world), Some(replacement));
    h.tool.line_refresh(&h.world, &scene);
    assert!(h.tool.arrange_selecting());
    assert_eq!(h.tool.selected_draft_ids().len(), row.members.len() + 1);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().line(row.id), Some(&row));
    click(&mut h.tool, &scene, second, ctrl);
    assert_eq!(h.tool.selected_draft_ids(), vec![bench.id]);
    let box_start = (first.0.min(second.0) - 12., first.1.min(second.1) - 12.);
    let box_end = (first.0.max(second.0) + 12., first.1.max(second.1) + 12.);
    for modifier in [shift, ctrl, shift] {
        h.tool.arrange_down(&h.world, &settings, &scene, box_start, modifier);
        h.tool.arrange_hover(&h.world, &settings, Some(&scene), box_end, modifier, false);
        assert_eq!(h.tool.preview_box_lines().collect::<Vec<_>>(), vec![row.id]);
        assert!(row.members.iter().all(|id| h.tool.arrange_local_highlighted(*id)));
        // Before release, the preview changes while journal selection is untouched.
        assert_eq!(h.tool.selected_draft_ids().contains(&row.members[0]), modifier.ctrl);
        h.tool.arrange_up(&h.world, &settings, Some(&scene), box_end, modifier);
        assert_eq!(
            h.tool.selected_draft_ids().len(),
            if modifier.ctrl { 1 } else { 1 + row.members.len() }
        );
    }

    // Relative precision edits operate on the same captured formation and guide.
    assert!(h.tool.request_local_formation(Some([2.5, 35., 100.])));
    h.tool.arrange_hover(&h.world, &settings, Some(&scene), bench_cursor, normal, true);
    let book = h.tool.draft_book.as_mut().unwrap();
    let raised = book.entry(bench.id).unwrap();
    assert!((raised.position[2] - bench.position[2] - 2.5).abs() < 0.002);
    assert_ne!(raised.rotation, bench.rotation);
    let raised_row = book.line(row.id).unwrap();
    assert_eq!(raised_row.members, row.members);
    for (a, b) in raised_row.anchors.iter().zip(&row.anchors) {
        assert!((a[2] - b[2] - 2.5).abs() < 0.002);
    }
    book.undo().unwrap();
    assert_eq!(book.line(row.id), Some(&row));
    assert_eq!(book.entries(), original.as_slice());

    // Moving from the selected bench body carries both targets with the same delta.
    // The group gizmo is centred between the bench and the hedges.
    let dest = (bench_cursor.0 + 36., bench_cursor.1 - 16.);
    h.tool.arrange_down(&h.world, &settings, &scene, bench_cursor, normal);
    h.tool.arrange_hover(&h.world, &settings, Some(&scene), dest, normal, false);
    assert!(h.tool.local_carry_active());
    assert_eq!(h.tool.draft_book.as_ref().unwrap().entries(), original.as_slice());
    // A release captured by a floater or a focus change ends a mouse drag.
    h.tool.suspend_arrange_pointer();
    h.tool.arrange_up(&h.world, &settings, Some(&scene), dest, normal);
    assert!(!h.tool.local_carry_active());
    assert_eq!(h.tool.draft_book.as_ref().unwrap().entries(), original.as_slice());
    assert_eq!(h.tool.selected_draft_ids().len(), row.members.len() + 1);

    h.tool.arrange_down(&h.world, &settings, &scene, bench_cursor, normal);
    h.tool.arrange_hover(&h.world, &settings, Some(&scene), dest, normal, false);
    h.tool.arrange_up(&h.world, &settings, Some(&scene), dest, normal);
    let book = h.tool.draft_book.as_mut().unwrap();
    let delta = Vec3::from_array(book.entry(bench.id).unwrap().position) - Vec3::from_array(bench.position);
    assert!(delta.length() > 0.1);
    for e in &original {
        assert!((Vec3::from_array(book.entry(e.id).unwrap().position) - Vec3::from_array(e.position)).abs_diff_eq(delta, 0.003));
    }
    book.undo().unwrap();
    assert_eq!(book.line(row.id), Some(&row));
    assert_eq!(book.entries(), original.as_slice());

    // A button-initiated carry is dropped only by an actual world click,
    // including after a camera gesture or an unmatched mouse release.
    assert!(h.tool.arm_arrange_local_move());
    h.tool.arrange_hover(&h.world, &settings, Some(&scene), dest, normal, false);
    assert!(h.tool.local_carry_active());
    h.tool.arrange_up(&h.world, &settings, Some(&scene), dest, normal);
    assert!(h.tool.local_carry_active());
    h.tool.suspend_draft_transform();
    h.tool.arrange_up(&h.world, &settings, Some(&scene), dest, normal);
    assert!(h.tool.local_carry_active());
    assert!(h.tool.cancel_arrange_local_gesture());

    // Pick an actual native handle. The bounding centre depends on the group's objects.
    let grab = (270..415)
        .step_by(2)
        .flat_map(|x| (286..377).step_by(2).map(move |y| (x as f32, y as f32)))
        .find(|p| h.tool.draft_gizmo_down(&h.world, &settings, &scene, *p))
        .expect("group Move handle");
    h.tool
        .draft_gizmo_hover(&h.world, &settings, Some(&scene), (grab.0 + 34., grab.1 + 24.), false);
    let before_revision = h.tool.draft_book.as_ref().unwrap().revision();
    assert!(h.tool.draft_gizmo_up(&h.world, Some(&scene), false));
    let book = h.tool.draft_book.as_mut().unwrap();
    let delta = Vec3::from_array(book.entry(bench.id).unwrap().position) - Vec3::from_array(bench.position);
    assert!(delta.length() > 0.05);
    assert_eq!(book.revision(), before_revision + 1);
    let moved = book.line(row.id).unwrap();
    assert_eq!(moved.members, row.members);
    for (new, old) in moved.anchors.iter().zip(&row.anchors) {
        assert!((Vec3::from_array(*new) - Vec3::from_array(*old)).abs_diff_eq(delta, 0.002));
    }
    for entry in &original {
        let moved = Vec3::from_array(book.entry(entry.id).unwrap().position);
        assert!((moved - Vec3::from_array(entry.position)).abs_diff_eq(delta, 0.002));
    }
    book.undo().unwrap();
    assert_eq!(book.line(row.id), Some(&row));
    assert_eq!(book.entries(), original.as_slice());

    // Real handles use uniform corners for groups. A prepared copyable,
    // modifiable single prim can stretch, and an unknown one cannot.
    for entry in &original {
        h.tool.object_placer.samples.insert(
            entry.item,
            Sample {
                asset: h.world.inventory.items[&entry.item].asset_id,
                root: Uuid::new_v4(),
                authored_rotation: Quat::IDENTITY,
                authored_size: Vec3::ONE,
                shown_size: Vec3::ONE,
                quotes: Default::default(),
                fresh_rez: true,
                prepared_scale: Some(PlacementScale::Ready),
            },
        );
        assert!(h.tool.object_placer.draft_scalable(&h.world, entry.item));
    }
    let chord = Mods {
        ctrl: true,
        shift: true,
        ..normal
    };
    h.tool.arrange_hover(&h.world, &settings, Some(&scene), bench_cursor, chord, false);
    assert_eq!(h.tool.draft_gizmo_mode(), super::super::EditMode::Stretch);
    h.tool.arrange_hover(&h.world, &settings, Some(&scene), bench_cursor, normal, false);
    assert_eq!(h.tool.draft_gizmo_mode(), super::super::EditMode::Move);
    for mode in [super::super::EditMode::Rotate, super::super::EditMode::Stretch] {
        h.tool.set_draft_gizmo_mode(mode);
        let grab = (190..440)
            .step_by(2)
            .flat_map(|x| (230..418).step_by(2).map(move |y| (x as f32, y as f32)))
            .find(|p| h.tool.draft_gizmo_down(&h.world, &settings, &scene, *p))
            .expect("group rotation or stretch handle");
        h.tool
            .draft_gizmo_hover(&h.world, &settings, Some(&scene), (grab.0 + 26., grab.1 + 18.), false);
        assert!(h.tool.draft_gizmo_up(&h.world, Some(&scene), false));
        let book = h.tool.draft_book.as_mut().unwrap();
        let edited = book.line(row.id).unwrap();
        assert_eq!(edited.members, row.members);
        assert_ne!(edited.anchors, row.anchors);
        let first = book.entry(row.members[0]).unwrap();
        if mode == super::super::EditMode::Rotate {
            assert_ne!(first.rotation, original.iter().find(|e| e.id == first.id).unwrap().rotation);
            assert_eq!(edited.spacing, row.spacing);
        } else {
            let factor = edited.spacing / row.spacing;
            assert!((factor - 1.).abs() > 0.0001);
            for slot in &edited.slots {
                assert!((slot.scale[0] - factor).abs() < 0.001);
            }
            let endpoints = edited.anchors.clone();
            let last = h.tool.cam.project_px(off + Vec3::from_array(*endpoints.last().unwrap())).unwrap();
            let to = (last.0 + 32., last.1 - 16.);
            h.tool.leave_arrange_select();
            assert!(h.tool.edit_arrange_line_member(&h.world, row.members[0]));
            h.tool.arrange_down(&h.world, &settings, &scene, last, normal);
            h.tool.arrange_hover(&h.world, &settings, Some(&scene), to, normal, false);
            h.tool.arrange_up(&h.world, &settings, Some(&scene), to, normal);
            let book = h.tool.draft_book.as_mut().unwrap();
            let reshaped = book.line(row.id).unwrap();
            assert_ne!(reshaped.anchors, endpoints);
            assert!(
                reshaped
                    .members
                    .iter()
                    .all(|id| (book.entry(*id).unwrap().scale[0] - factor).abs() < 0.001)
            );
            book.undo().unwrap();
            assert_eq!(book.line(row.id).unwrap().anchors, endpoints);
        }
        let book = h.tool.draft_book.as_mut().unwrap();
        book.undo().unwrap();
        assert_eq!(book.line(row.id), Some(&row));
    }
}

#[test]
fn arrange_existing_selection_carry_uses_place_adjustments_and_drops_once() {
    let (mut h, mut scene, settings) = draft_gesture_fixture();
    let normal = Mods::default();
    let start = (280., 340.);
    h.tool.arrange_down(&h.world, &settings, &scene, start, normal);
    h.tool.arrange_up(&h.world, &settings, Some(&scene), start, normal);
    h.tool.enter_arrange_select(&h.world);
    scene.load_test_arrange_instances(&h.world, &h.tool);
    h.tool.arrange_down(&h.world, &settings, &scene, start, normal);
    h.tool.arrange_up(&h.world, &settings, Some(&scene), start, normal);
    let before = h.tool.draft_book.as_ref().unwrap().entries()[0].clone();
    let revision = h.tool.draft_book.as_ref().unwrap().revision();
    h.tool.object_placer.samples.insert(
        before.item,
        Sample {
            asset: h.world.inventory.items[&before.item].asset_id,
            root: Uuid::new_v4(),
            authored_rotation: Quat::IDENTITY,
            authored_size: Vec3::ONE,
            shown_size: Vec3::ONE,
            quotes: Default::default(),
            fresh_rez: true,
            prepared_scale: Some(PlacementScale::Ready),
        },
    );
    let aim = (320., 320.);
    let hover = |h: &mut Harness, at, mods| h.tool.arrange_hover(&h.world, &settings, Some(&scene), at, mods, false);
    assert!(h.tool.arm_arrange_local_move());
    hover(&mut h, aim, normal);
    let shift = Mods { shift: true, ..normal };
    let ctrl = Mods { ctrl: true, ..normal };
    let both = Mods {
        ctrl: true,
        shift: true,
        ..normal
    };
    hover(&mut h, aim, shift);
    let high = (320., 300.);
    hover(&mut h, high, shift);
    hover(&mut h, high, normal);
    hover(&mut h, high, ctrl);
    let turn = (340., 300.);
    hover(&mut h, turn, ctrl);
    hover(&mut h, turn, normal);
    hover(&mut h, turn, both);
    assert_eq!(h.tool.draft_gizmo_mode(), super::super::EditMode::Stretch);
    let large = (340., 280.);
    hover(&mut h, large, both);
    hover(&mut h, large, shift);
    hover(&mut h, large, normal);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().entries(), std::slice::from_ref(&before));
    h.tool.arrange_down(&h.world, &settings, &scene, large, normal);
    h.tool.arrange_up(&h.world, &settings, Some(&scene), large, normal);
    assert!(!h.tool.local_carry_active());
    assert_eq!(h.tool.selected_draft_ids(), [before.id]);
    let book = h.tool.draft_book.as_mut().unwrap();
    assert_eq!(book.revision(), revision + 1);
    assert_eq!(book.entries().len(), 1);
    let placed = book.entry(before.id).unwrap();
    assert!((placed.position[2] - before.position[2] - 0.2).abs() < 0.003);
    assert!(
        Quat::from_array(placed.rotation)
            .dot(Quat::from_rotation_z(-10_f32.to_radians()) * Quat::from_array(before.rotation))
            .abs()
            > 0.99999
    );
    assert!(Vec3::from_array(placed.scale).abs_diff_eq(Vec3::from_array(before.scale) * 1.1, 1e-4));
    book.undo().unwrap();
    assert_eq!(book.entry(before.id), Some(&before));
}

#[test]
fn scene_builder_local_group_scene_surface_lands_each_member_on_its_own_slope() {
    let (mut h, mut scene, settings) = draft_gesture_fixture();
    let click = |h: &mut Harness, scene: &Scene, p, mods| {
        h.tool.arrange_down(&h.world, &settings, scene, p, mods);
        h.tool.arrange_up(&h.world, &settings, Some(scene), p, mods);
    };
    let plain = Mods::default();
    let a = (266., 333.);
    let b = (358., 333.);
    click(&mut h, &scene, a, plain);
    click(&mut h, &scene, b, plain);
    h.tool.enter_arrange_select(&h.world);
    scene.load_test_arrange_instances(&h.world, &h.tool);
    click(&mut h, &scene, a, plain);
    click(&mut h, &scene, b, Mods { shift: true, ..plain });
    let ids = h.tool.selected_draft_ids();
    assert_eq!(ids.len(), 2);
    let original = h.tool.draft_book.as_ref().unwrap().entries().to_vec();
    let map = &mut h.world.regions.get_mut(&h.world.main_region.unwrap()).unwrap().heightmap;
    for y in 112..160 {
        for x in 112..160 {
            map.heights[(y * map.size_x + x) as usize] = 32. + (x as f32 - 146.).max(0.) * 0.5;
        }
    }
    h.tool.placement_group_input.surface = Some(SurfaceMode::Scene);
    h.tool.placement_group_input.follow_slope = true;
    assert!(h.tool.begin_local_carry(&h.world, &settings, &scene, a, false));
    let dest = (a.0 + 82., a.1);
    h.tool.arrange_hover(&h.world, &settings, Some(&scene), dest, plain, false);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().entries(), &original);
    // The far member's support changes while the pointer remains on flat land.
    // Release must sample it again even inside the stationary hover interval.
    let map = &mut h.world.regions.get_mut(&h.world.main_region.unwrap()).unwrap().heightmap;
    for y in 112..160 {
        for x in 147..160 {
            map.heights[(y * map.size_x + x) as usize] += 3.;
        }
    }
    h.tool.arrange_up(&h.world, &settings, Some(&scene), dest, plain);
    let book = h.tool.draft_book.as_mut().unwrap();
    let first = book.entry(ids[0]).unwrap();
    let second = book.entry(ids[1]).unwrap();
    assert!(first.position[0] < 146. && second.position[0] > 147.);
    assert!(second.position[2] - first.position[2] > 3.5);
    assert!((Quat::from_array(first.rotation) * Vec3::Z).abs_diff_eq(Vec3::Z, 1e-4));
    let uphill = Vec3::new(-0.5, 0., 1.).normalize();
    assert!((Quat::from_array(second.rotation) * Vec3::Z).abs_diff_eq(uphill, 1e-4));
    let span = original[1].position[0] - original[0].position[0];
    assert!((second.position[0] - first.position[0] - span).abs() < 0.01);
    book.undo().unwrap();
    assert_eq!(book.entries(), &original);
    assert!(h.tool.out.is_empty());
}

#[test]
fn scene_builder_selection_li_counts_repeated_placements_and_unknowns() {
    use crate::build::local_draft::DraftEntry;
    let (mut h, _scene, _) = draft_gesture_fixture();
    let item = Uuid::new_v4();
    let entry = |cost| DraftEntry::new(item, [0.; 3], [0., 0., 0., 1.], [1.; 3], cost);
    let entries = vec![entry(Some(3)), entry(Some(3)), entry(None)];
    let ids: Vec<_> = entries.iter().map(|e| e.id).collect();
    h.tool.draft_book.as_mut().unwrap().add(entries).unwrap();
    assert_eq!(h.tool.arrange_selection_li(&h.world, &ids), (6, 1));
    assert_eq!(h.tool.arrange_selection_li(&h.world, &ids[..1]), (3, 0));
    assert_eq!(h.tool.arrange_selection_li(&h.world, &[]), (0, 0));
}

#[test]
fn scene_builder_mixed_resize_permissions_lock_only_the_restricted_members_and_never_scale_a_subset() {
    let (mut h, mut scene, settings) = draft_gesture_fixture();
    let plain = Mods::default();
    let points = [(266., 333.), (358., 333.)];
    let click = |h: &mut Harness, scene: &Scene, point, mods| {
        h.tool.arrange_down(&h.world, &settings, scene, point, mods);
        h.tool.arrange_up(&h.world, &settings, Some(scene), point, mods);
    };
    for (point, item) in points.into_iter().zip([h.first, h.second]) {
        h.tool.use_sample(&h.world, item);
        click(&mut h, &scene, point, plain);
    }
    let original = h.tool.draft_book.as_ref().unwrap().entries().to_vec();
    assert_eq!(original.len(), 2);
    assert_ne!(original[0].item, original[1].item);
    for entry in &original {
        h.tool.object_placer.samples.insert(
            entry.item,
            Sample {
                asset: h.world.inventory.items[&entry.item].asset_id,
                root: Uuid::new_v4(),
                authored_rotation: Quat::IDENTITY,
                authored_size: Vec3::ONE,
                shown_size: Vec3::ONE,
                quotes: Default::default(),
                fresh_rez: true,
                prepared_scale: Some(PlacementScale::Ready),
            },
        );
    }
    h.tool.enter_arrange_select(&h.world);
    scene.load_test_arrange_instances(&h.world, &h.tool);
    click(&mut h, &scene, points[0], plain);
    click(&mut h, &scene, points[1], Mods { shift: true, ..plain });
    let selected = h.tool.selected_draft_ids();
    assert_eq!(selected.len(), 2);
    assert!(h.tool.local_selection_scalable(&h.world));
    h.world.inventory.items.get_mut(&original[1].item).unwrap().owner_mask &= !crate::world::inventory::actions::MODIFY;
    assert!(!h.tool.local_selection_scalable(&h.world));
    assert_eq!(h.tool.draft_scale_locks(&h.world), [(original[1].id, PlacementScale::Restricted)]);
    h.tool.arrange_hover(
        &h.world,
        &settings,
        Some(&scene),
        points[0],
        Mods {
            ctrl: true,
            shift: true,
            ..plain
        },
        false,
    );
    assert_eq!(h.tool.draft_gizmo_mode(), super::super::EditMode::Move);
    assert_eq!(h.tool.selected_draft_ids(), selected);
    let revision = h.tool.draft_book.as_ref().unwrap().revision();
    assert!(h.tool.request_local_formation(Some([0., 0., 150.])));
    h.tool.arrange_hover(&h.world, &settings, Some(&scene), points[0], plain, true);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().entries(), &original);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().revision(), revision);
    // Permission to stretch is independent of whole-object positioning.
    assert!(h.tool.request_local_formation(Some([1., 15., 100.])));
    h.tool.arrange_hover(&h.world, &settings, Some(&scene), points[0], plain, true);
    let book = h.tool.draft_book.as_ref().unwrap();
    assert_eq!(book.revision(), revision + 1);
    for entry in &original {
        let moved = book.entry(entry.id).unwrap();
        assert_eq!(moved.scale, entry.scale);
        assert_ne!(moved.rotation, entry.rotation);
    }
}

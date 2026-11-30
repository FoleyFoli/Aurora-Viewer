// Selection and transform gestures across editable lines and independent objects.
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
    h.tool.use_sample(&h.world, replacement);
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
        h.tool.arrange_up(&h.world, &settings, Some(&scene), box_end, modifier);
        assert_eq!(
            h.tool.selected_draft_ids().len(),
            if modifier.ctrl { 1 } else { 1 + row.members.len() }
        );
    }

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

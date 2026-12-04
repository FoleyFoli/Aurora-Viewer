// Runs with the real camera, pointer handlers, surface checks and local journal.
fn click_line_guide(h: &mut Harness, scene: &Scene, s: &BuildSettings, cursor: (f32, f32)) {
    h.tool.arrange_down(&h.world, s, scene, cursor, Mods::default());
    h.tool.arrange_up(&h.world, s, Some(scene), cursor, Mods::default());
}

#[test]
fn arrange_complex_repeat_saves_the_visible_basic_or_straight_shape_and_remembers_complex() {
    use crate::build::arrange_line::{LineMode, LineSnapKind};
    let (mut h, scene, settings) = draft_gesture_fixture();
    h.tool.leave_arrange_select();
    h.tool.object_placer.sources.select(&h.world.inventory, h.first);
    h.tool.begin_arrange_line(&h.world);
    h.tool.set_line_mode(&h.world, LineMode::Curve);
    let (start, bend, end) = ((265., 310.), (345., 298.), (375., 222.));
    for point in [start, bend, end] {
        click_line_guide(&mut h, &scene, &settings, point);
    }
    let book = h.tool.draft_book.as_ref().unwrap();
    let basic = book.line(last_saved_line(&h.tool)).unwrap().clone();
    let controls: Vec<_> = basic.anchors.iter().copied().map(Vec3::from_array).collect();
    let length = crate::build::arrange_line_geometry::Path::with_prefix(basic.mode, &controls, false, 0).length();
    assert!(
        (length - length.round()).abs() < 0.001,
        "the chosen tip must exercise length snapping"
    );
    let positions: Vec<_> = basic.members.iter().map(|id| book.entry(*id).unwrap().position).collect();
    // Repeat the exact coordinates without selecting or snapping to the first guide.
    h.tool.draft_book.as_mut().unwrap().undo().unwrap();
    h.tool.set_line_mode(&h.world, LineMode::Complex);
    h.tool.arrange_line.as_mut().unwrap().snap_lines = false;
    for point in [start, bend, end] {
        click_line_guide(&mut h, &scene, &settings, point);
    }
    let nearby = (end.0 + 3., end.1 + 1.);
    h.tool
        .arrange_hover(&h.world, &settings, Some(&scene), nearby, Mods::default(), false);
    assert_eq!(h.tool.arrange_line.as_ref().unwrap().snapped, Some(LineSnapKind::BasicCurve));
    click_line_guide(&mut h, &scene, &settings, nearby);
    let book = h.tool.draft_book.as_ref().unwrap();
    let collapsed = book.line(last_saved_line(&h.tool)).unwrap();
    let collapsed_id = collapsed.id;
    assert_eq!(collapsed.mode, LineMode::Curve);
    assert_eq!(collapsed.anchors, basic.anchors);
    assert_eq!(
        collapsed
            .members
            .iter()
            .map(|id| book.entry(*id).unwrap().position)
            .collect::<Vec<_>>(),
        positions
    );
    assert_eq!(h.tool.arrange_line.as_ref().unwrap().mode, LineMode::Complex);
    let (start, bend) = ((265., 380.), (345., 368.));
    for point in [start, bend] {
        click_line_guide(&mut h, &scene, &settings, point);
    }
    let endpoints: Vec<_> = h.tool.arrange_line.as_ref().unwrap().points.iter().map(|p| p.to_array()).collect();
    click_line_guide(&mut h, &scene, &settings, (bend.0 + 2., bend.1));
    let book = h.tool.draft_book.as_ref().unwrap();
    let straight = book.line(last_saved_line(&h.tool)).unwrap();
    assert_eq!(straight.mode, LineMode::Straight);
    assert_eq!(straight.anchors, endpoints);
    // Looking at another saved recipe, switching tools and returning all
    // preserve the explicit preferred new-line mode.
    h.tool.select_saved_line(&h.world, collapsed_id);
    assert_eq!(h.tool.arrange_line.as_ref().unwrap().mode, LineMode::Curve);
    assert!(h.tool.escape_line(&h.world));
    assert!(!h.tool.escape_line(&h.world));
    h.tool.enter_arrange_select(&h.world);
    h.tool.leave_arrange_select();
    h.tool.begin_arrange_line(&h.world);
    assert_eq!(h.tool.arrange_line.as_ref().unwrap().mode, LineMode::Complex);
    let mut prefs: BuildSettings = serde_json::from_str("{}").unwrap();
    assert_eq!(prefs.arrange_line_shape, LineMode::Straight);
    prefs.arrange_line_shape = h.tool.preferred_line_shape;
    let restored: BuildSettings = serde_json::from_str(&serde_json::to_string(&prefs).unwrap()).unwrap();
    assert_eq!(restored.arrange_line_shape, LineMode::Complex);
}

#[test]
fn arrange_continuous_forward_tangent_then_repeat_endpoint_keeps_the_completed_row_local() {
    use crate::build::arrange_line::{LineMode, LineSnapKind};
    let (mut h, scene, settings) = draft_gesture_fixture();
    h.tool.leave_arrange_select();
    h.tool.object_placer.sources.select(&h.world.inventory, h.first);
    h.tool.begin_arrange_line(&h.world);
    h.tool.set_line_mode(&h.world, LineMode::Continuous);
    h.tool.arrange_line.as_mut().unwrap().snap_lines = false;
    // Isolate the tangent: the reverse ray may independently match a length.
    let guides = &mut h.tool.arrange_line.as_mut().unwrap().guides;
    guides.length = false;
    guides.previous = false;
    let (start, bend, end) = ((265., 320.), (350., 320.), (350., 250.));
    for cursor in [start, bend, end] {
        click_line_guide(&mut h, &scene, &settings, cursor);
    }
    let id = h.tool.active_line_id().unwrap();
    let line = h.tool.draft_book.as_ref().unwrap().line(id).unwrap().clone();
    assert!(!h.tool.draft_publishing());
    let next = (352., 185.);
    h.tool
        .arrange_hover(&h.world, &settings, Some(&scene), next, Mods::default(), false);
    let guide = h.tool.arrange_line.as_ref().unwrap();
    assert_eq!(guide.snapped, Some(LineSnapKind::Tangent));
    let incoming = (guide.points[2] - guide.points[1]).truncate().normalize();
    let outgoing = (guide.tentative.unwrap() - guide.points[2]).truncate().normalize();
    assert!(incoming.dot(outgoing) > 0.99999);
    h.tool.arrange_line.as_mut().unwrap().guides.angle = crate::build::arrange_line::snapping::AngleStep::Off;
    h.tool
        .arrange_hover(&h.world, &settings, Some(&scene), next, Mods::default(), false);
    assert_eq!(h.tool.arrange_line.as_ref().unwrap().snapped, None);
    h.tool.arrange_line.as_mut().unwrap().guides.angle = crate::build::arrange_line::snapping::AngleStep::Diagonal;
    h.tool
        .arrange_hover(&h.world, &settings, Some(&scene), (351., 285.), Mods::default(), false);
    assert_eq!(h.tool.arrange_line.as_ref().unwrap().snapped, None, "reverse ray remains free");
    click_line_guide(&mut h, &scene, &settings, end);
    assert!(h.tool.active_line_id().is_none());
    assert_eq!(h.tool.arrange_line.as_ref().unwrap().mode, LineMode::Continuous);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().line(id).unwrap().anchors, line.anchors);
    assert!(line.members.iter().all(|id| !h.tool.entry_queued_for_publish(*id)));
}

#[test]
fn arrange_escape_in_continuous_discards_only_unfinished_span_and_never_publishes() {
    use crate::build::arrange_line::LineMode;
    let (mut h, scene, settings) = draft_gesture_fixture();
    h.tool.leave_arrange_select();
    h.tool.object_placer.sources.select(&h.world.inventory, h.first);
    h.tool.begin_arrange_line(&h.world);
    h.tool.set_line_mode(&h.world, LineMode::Continuous);
    for cursor in [(265., 320.), (350., 320.), (350., 250.), (345., 190.)] {
        click_line_guide(&mut h, &scene, &settings, cursor);
    }
    let id = h.tool.active_line_id().unwrap();
    assert_eq!(h.tool.arrange_line.as_ref().unwrap().points.len(), 4);
    let saved = h.tool.draft_book.as_ref().unwrap().line(id).unwrap().clone();
    assert_eq!(saved.anchors.len(), 3);
    assert!(h.tool.escape_line(&h.world));
    assert!(!h.tool.escape_line(&h.world), "idle Line hands the next Escape back to Select");
    assert!(h.tool.arrange_line.as_ref().unwrap().points.is_empty());
    assert_eq!(h.tool.draft_book.as_ref().unwrap().line(id), Some(&saved));
    assert!(!h.tool.draft_publishing());
}

#[test]
fn arrange_switch_mid_curve_retains_pins_and_switching_back_restores_the_handles() {
    use crate::build::arrange_line::LineMode;
    let (mut h, scene, settings) = draft_gesture_fixture();
    h.tool.leave_arrange_select();
    h.tool.object_placer.sources.select(&h.world.inventory, h.first);
    h.tool.begin_arrange_line(&h.world);
    h.tool.set_line_mode(&h.world, LineMode::Curve);
    for pt in [(265., 310.), (345., 298.)] {
        click_line_guide(&mut h, &scene, &settings, pt);
    }
    let entered = h.tool.arrange_line.as_ref().unwrap().points.clone();
    assert_eq!(entered.len(), 2);
    h.tool.set_line_mode(&h.world, LineMode::Complex);
    assert_eq!(h.tool.arrange_line.as_ref().unwrap().points, entered);
    click_line_guide(&mut h, &scene, &settings, (375., 222.));
    let three = h.tool.arrange_line.as_ref().unwrap().points.clone();
    assert_eq!(three.len(), 3);
    h.tool.set_line_mode(&h.world, LineMode::Straight);
    h.tool.set_line_mode(&h.world, LineMode::Complex);
    assert_eq!(h.tool.arrange_line.as_ref().unwrap().points, three);
    assert!(!h.tool.draft_publishing());
    assert_eq!(h.tool.draft_book.as_ref().unwrap().lines().count(), 0);
    click_line_guide(&mut h, &scene, &settings, (402., 247.));
    let book = h.tool.draft_book.as_ref().unwrap();
    let row = book.lines().next().unwrap();
    assert_eq!((row.anchors.len(), row.mode), (4, LineMode::Complex));
    assert_eq!(book.lines().count(), 1);
}

#[test]
fn arrange_switch_continuous_tail_preserves_completed_spans_slots_and_row_identity() {
    use crate::build::arrange_line::LineMode;
    let (mut h, scene, settings) = draft_gesture_fixture();
    h.tool.leave_arrange_select();
    h.tool.object_placer.sources.select(&h.world.inventory, h.first);
    h.tool.begin_arrange_line(&h.world);
    h.tool.set_line_mode(&h.world, LineMode::Continuous);
    h.tool.arrange_line.as_mut().unwrap().snap_lines = false;
    for cursor in [(265., 320.), (350., 320.), (350., 250.), (352., 205.)] {
        click_line_guide(&mut h, &scene, &settings, cursor);
    }
    let id = h.tool.active_line_id().unwrap();
    let original = h.tool.draft_book.as_ref().unwrap().line(id).unwrap().clone();
    let entered = h.tool.arrange_line.as_ref().unwrap().points.clone();
    h.tool.set_line_mode(&h.world, LineMode::Complex);
    assert_eq!(h.tool.arrange_line.as_ref().unwrap().points, entered);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().line(id).unwrap(), &original);
    assert!(!h.tool.draft_publishing());
    for cursor in [(408., 212.), (413., 259.)] {
        click_line_guide(&mut h, &scene, &settings, cursor);
    }
    let book = h.tool.draft_book.as_ref().unwrap();
    let row = book.line(id).unwrap();
    assert_eq!((row.mode, row.leading_spans, row.anchors.len()), (LineMode::Complex, 1, 6));
    assert!(row.anchors.starts_with(&original.anchors));
    assert!(row.members.starts_with(&original.members));
    assert_eq!(book.lines().count(), 1);
}

#[test]
fn arrange_promote_a_finished_curve_without_moving_its_hedges() {
    use crate::build::arrange_line::LineMode;
    let (mut h, scene, settings) = draft_gesture_fixture();
    h.tool.leave_arrange_select();
    h.tool.object_placer.sources.select(&h.world.inventory, h.first);
    h.tool.begin_arrange_line(&h.world);
    h.tool.set_line_mode(&h.world, LineMode::Curve);
    for cursor in [(265., 320.), (350., 320.), (350., 250.)] {
        click_line_guide(&mut h, &scene, &settings, cursor);
    }
    let id = last_saved_line(&h.tool);
    h.tool.select_saved_line(&h.world, id);
    let book = h.tool.draft_book.as_ref().unwrap();
    let original: Vec<_> = book
        .line(id)
        .unwrap()
        .members
        .iter()
        .map(|id| book.entry(*id).unwrap().clone())
        .collect();
    h.tool.set_line_mode(&h.world, LineMode::Complex);
    assert_eq!(h.tool.arrange_line.as_ref().unwrap().points.len(), 4);
    h.tool.finish_local_line_edit(&h.world, &scene);
    let book = h.tool.draft_book.as_ref().unwrap();
    let row = book.line(id).unwrap();
    assert_eq!(row.mode, LineMode::Complex);
    assert_eq!(row.members.len(), original.len());
    for (id, old) in row.members.iter().zip(original) {
        let entry = book.entry(*id).unwrap();
        assert_eq!(entry.id, old.id);
        assert!(Vec3::from_array(entry.position).abs_diff_eq(Vec3::from_array(old.position), 0.001));
    }
}

#[test]
fn arrange_line_back_click_removes_one_pin_per_click_without_touching_the_journal() {
    use crate::build::arrange_line::LineMode;
    let (mut h, scene, s) = draft_gesture_fixture();
    h.tool.leave_arrange_select();
    h.tool.object_placer.sources.select(&h.world.inventory, h.first);
    h.tool.begin_arrange_line(&h.world);
    h.tool.set_line_mode(&h.world, LineMode::Complex);
    for pt in [(265., 320.), (350., 320.), (350., 250.)] {
        click_line_guide(&mut h, &scene, &s, pt);
    }
    let pins = h.tool.arrange_line.as_ref().unwrap().points.clone();
    let back = Mods {
        ctrl: true,
        ..Mods::default()
    };
    let sky = (0., 0.);
    // A Ctrl-drag, and a camera taking ownership mid-press, never undo a point.
    h.tool.arrange_down(&h.world, &s, &scene, sky, back);
    h.tool.arrange_up(&h.world, &s, Some(&scene), (40., 0.), back);
    h.tool.arrange_down(&h.world, &s, &scene, sky, back);
    h.tool.suspend_arrange_pointer();
    h.tool.arrange_up(&h.world, &s, Some(&scene), sky, Mods::default());
    assert_eq!(h.tool.arrange_line.as_ref().unwrap().points, pins);
    // Release Ctrl before the mouse. One whole click still owns one back step.
    h.tool.arrange_down(&h.world, &s, &scene, sky, back);
    h.tool.arrange_up(&h.world, &s, Some(&scene), sky, Mods::default());
    assert_eq!(h.tool.arrange_line.as_ref().unwrap().points, pins[..2]);
    assert!(h.tool.back_out_of_line(&h.world));
    assert_eq!(h.tool.arrange_line.as_ref().unwrap().points, pins[..1]);
    assert!(h.tool.back_out_of_line(&h.world));
    assert!(!h.tool.back_out_of_line(&h.world));
    let ground = (350., 320.);
    h.tool.arrange_down(&h.world, &s, &scene, ground, back);
    h.tool.arrange_up(&h.world, &s, Some(&scene), ground, back);
    assert!(h.tool.arrange_line.as_ref().unwrap().points.is_empty());
    assert_eq!(h.tool.draft_book.as_ref().unwrap().lines().count(), 0);
    click_line_guide(&mut h, &scene, &s, (265., 320.));
    assert_eq!(h.tool.arrange_line.as_ref().unwrap().points.len(), 1);
}

#[test]
fn arrange_line_back_stops_continuous_before_and_after_the_first_saved_span() {
    use crate::build::arrange_line::LineMode;
    let (mut h, scene, s) = draft_gesture_fixture();
    h.tool.leave_arrange_select();
    h.tool.object_placer.sources.select(&h.world.inventory, h.first);
    h.tool.begin_arrange_line(&h.world);
    h.tool.set_line_mode(&h.world, LineMode::Continuous);
    let (start, bend, end) = ((265., 320.), (350., 320.), (350., 250.));
    for pt in [start, bend] {
        click_line_guide(&mut h, &scene, &s, pt);
    }
    assert!(h.tool.back_out_of_line(&h.world));
    assert!(h.tool.arrange_line.as_ref().unwrap().points.is_empty());
    assert_eq!(h.tool.draft_book.as_ref().unwrap().lines().count(), 0);
    for pt in [start, bend, end, (345., 190.)] {
        click_line_guide(&mut h, &scene, &s, pt);
    }
    let id = h.tool.active_line_id().unwrap();
    let saved = h.tool.draft_book.as_ref().unwrap().line(id).unwrap().clone();
    assert!(h.tool.back_out_of_line(&h.world));
    assert_eq!(h.tool.draft_book.as_ref().unwrap().line(id), Some(&saved));
    assert!(!h.tool.draft_publishing());
    assert!(!h.tool.back_out_of_line(&h.world));
    h.tool.select_saved_line(&h.world, id);
    assert!(!h.tool.back_out_of_line(&h.world));
}

#[test]
fn arrange_first_pin_snaps_before_selection_and_an_offset_member_still_opens_for_edit() {
    use crate::build::arrange_line::{LineMode, LineSnapKind};
    let (mut h, mut scene, settings) = draft_gesture_fixture();
    h.tool.leave_arrange_select();
    h.tool.object_placer.sources.select(&h.world.inventory, h.first);
    h.tool.begin_arrange_line(&h.world);
    // Separate the members from the guide so neither hit test can mask the other.
    h.tool.arrange_line.as_mut().unwrap().lateral = 3.;
    let (a, b, middle) = ((240., 310.), (390., 310.), (315., 310.));
    for point in [a, b] {
        click_line_guide(&mut h, &scene, &settings, point);
    }
    let first = last_saved_line(&h.tool);
    let book = h.tool.draft_book.as_ref().unwrap();
    let row = book.line(first).unwrap().clone();
    let member = row.members[1];
    let member_position =
        Vec3::from_array(book.entry(member).unwrap().position) + h.world.region_offset(h.world.main_region.unwrap()).unwrap();
    let body = h.tool.cam.project_px(member_position).unwrap();
    assert!((body.1 - middle.1).abs() > 10.);
    scene.load_test_arrange_instances(&h.world, &h.tool);
    h.tool.set_line_mode(&h.world, LineMode::Curve);
    h.tool.object_placer.sources.select(&h.world.inventory, h.second);

    // Releasing a drag or a camera-interrupted pick cannot open the row.
    h.tool.arrange_down(&h.world, &settings, &scene, middle, Mods::default());
    h.tool
        .arrange_up(&h.world, &settings, Some(&scene), (middle.0 + 30., middle.1), Mods::default());
    assert!(h.tool.active_line_id().is_none());
    h.tool.arrange_down(&h.world, &settings, &scene, middle, Mods::default());
    h.tool.suspend_arrange_pointer();
    h.tool.arrange_up(&h.world, &settings, Some(&scene), middle, Mods::default());
    assert!(h.tool.active_line_id().is_none());

    for (cursor, kind) in [((b.0 + 3., b.1 + 2.), LineSnapKind::Endpoint), (middle, LineSnapKind::Path)] {
        h.tool
            .arrange_hover(&h.world, &settings, Some(&scene), cursor, Mods::default(), false);
        let preview = h.tool.arrange_line.as_ref().unwrap();
        assert_eq!(preview.snapped, Some(kind));
        let anchor = preview.tentative.unwrap();
        click_line_guide(&mut h, &scene, &settings, cursor);
        assert_eq!(h.tool.arrange_line.as_ref().unwrap().points, vec![anchor]);
        assert!(h.tool.active_line_id().is_none());
        assert_eq!(h.tool.object_placer.sources.current_item(&h.world), Some(h.second));
        assert_eq!(h.tool.draft_book.as_ref().unwrap().line(first), Some(&row));
        assert!(h.tool.back_out_of_line(&h.world));
    }

    click_line_guide(&mut h, &scene, &settings, body);
    assert_eq!(h.tool.active_line_id(), Some(first));
    assert_eq!(h.tool.object_placer.sources.current_item(&h.world), Some(h.first));
    assert_eq!(h.tool.selected_draft_ids(), row.members);
    assert_eq!(h.tool.arrange_line.as_ref().unwrap().selected, None);
    click_line_guide(&mut h, &scene, &settings, a);
    assert_eq!(h.tool.arrange_line.as_ref().unwrap().selected, Some(0));
    click_line_guide(&mut h, &scene, &settings, middle);
    assert_eq!(h.tool.active_line_id(), Some(first));
    assert_eq!(h.tool.arrange_line.as_ref().unwrap().selected, None);

    let empty = (210., 410.);
    h.tool.arrange_down(&h.world, &settings, &scene, empty, Mods::default());
    h.tool.suspend_arrange_pointer();
    h.tool.arrange_up(&h.world, &settings, Some(&scene), empty, Mods::default());
    assert_eq!(h.tool.active_line_id(), Some(first));
    click_line_guide(&mut h, &scene, &settings, empty);
    let draft = h.tool.arrange_line.as_ref().unwrap();
    assert!(draft.drawing && draft.points.len() == 1);
    assert_eq!(draft.mode, LineMode::Curve);
    assert!(h.tool.selected_draft_ids().is_empty());
    assert!(h.tool.active_line_id().is_none());
    click_line_guide(&mut h, &scene, &settings, b);
    assert_eq!(h.tool.arrange_line.as_ref().unwrap().points[1].to_array(), row.anchors[1]);
    assert!(h.tool.active_line_id().is_none(), "an in-progress guide owns the snapped click");
    assert_eq!(h.tool.draft_book.as_ref().unwrap().line(first), Some(&row));
    assert_eq!(h.tool.draft_book.as_ref().unwrap().lines().count(), 1);
    assert!(h.tool.escape_line(&h.world));
    h.tool.focus_line_from_tool(&h.world, first, None);
    h.tool.object_placer.sources.clear_source();
    h.tool.delete_saved_line(&h.world);
    let fresh = h.tool.arrange_line.as_ref().unwrap();
    assert!(fresh.drawing && fresh.points.is_empty());
    assert_eq!(fresh.mode, LineMode::Curve);
    assert_eq!(fresh.lateral, row.lateral);
    assert!(h.tool.active_line_id().is_none() && h.tool.selected_draft_ids().is_empty());
    assert!(h.tool.out.is_empty());
}

#[test]
fn scene_builder_line_offset_freezes_the_guide_and_writes_one_undoable_edit() {
    let (mut h, scene, settings) = draft_gesture_fixture();
    h.tool.leave_arrange_select();
    h.tool.object_placer.sources.select_inline(&h.world.inventory, h.first);
    h.tool.begin_new_line(&h.world);
    for point in [(270., 300.), (410., 300.)] {
        click_line_guide(&mut h, &scene, &settings, point);
    }
    let id = last_saved_line(&h.tool);
    h.tool.select_saved_line(&h.world, id);
    let original = h.tool.draft_book.as_ref().unwrap().line(id).unwrap().clone();
    h.tool.begin_adjustment_history(&h.world);
    assert!(h.tool.begin_line_adjustment(&h.world, PlacementAdjustment::Offset));
    h.tool.line_adjust_by(0., -2.);
    assert!(!h.tool.line_adjustment_moved());
    h.tool.line_adjust_by(0., -48.);
    h.tool.line_refresh(&h.world, &scene);
    h.tool.finish_line_spacing(&h.world);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().line(id), Some(&original));
    h.tool.line_adjust_by(0., -50.);
    h.tool.finish_line_adjustment(&h.world, &scene, false);
    h.tool.finish_adjustment_history(&h.world, false);
    let adjusted = h.tool.draft_book.as_ref().unwrap().line(id).unwrap().clone();
    assert_eq!(adjusted.height, original.height + 1.);
    assert_eq!(adjusted.anchors, original.anchors);
    assert_eq!(adjusted.members, original.members);
    assert_eq!(adjusted.spacing, original.spacing);
    h.tool.scene_history_shortcut(&h.world, false);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().line(id), Some(&original));
    h.tool.scene_history_shortcut(&h.world, true);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().line(id), Some(&adjusted));
    assert!(h.tool.begin_line_adjustment(&h.world, PlacementAdjustment::Rotation));
    h.tool.line_adjust_by(90., 0.);
    h.tool.finish_line_adjustment(&h.world, &scene, true);
    assert_eq!(h.tool.arrange_line.as_ref().unwrap().yaw_deg, adjusted.yaw_deg);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().line(id), Some(&adjusted));
}

#[test]
fn scene_builder_saved_line_reopens_its_multi_selection_and_reads_older_recipes() {
    let (mut h, scene, settings) = draft_gesture_fixture();
    h.tool.leave_arrange_select();
    let rows = [h.first, h.second];
    let src = &mut h.tool.object_placer.sources;
    src.restore_inline_pool(&h.world.inventory, &rows, h.second);
    src.random = true;
    src.refresh(&mut h.world.inventory);
    src.apply_filter(rows.to_vec());
    h.tool.begin_new_line(&h.world);
    for point in [(270., 300.), (410., 300.)] {
        click_line_guide(&mut h, &scene, &settings, point);
    }
    let id = last_saved_line(&h.tool);
    let saved = h.tool.draft_book.as_ref().unwrap().line(id).unwrap();
    assert_eq!(saved.source_rows, rows);
    let mut legacy = serde_json::to_value(saved).unwrap();
    legacy.as_object_mut().unwrap().remove("source_rows");
    let previous: crate::build::local_draft::SavedLine = serde_json::from_value(legacy).unwrap();
    assert!(previous.source_rows.is_empty());
    h.tool.object_placer.sources.select_inline(&h.world.inventory, h.first);
    h.tool.select_saved_line(&h.world, id);
    assert_eq!(h.tool.object_placer.sources.inline_pool(), rows.as_slice());
    assert_eq!(h.tool.object_placer.sources.selected, Some(h.second));
    assert!(h.tool.object_placer.sources.random);
}

#[test]
fn scene_builder_straight_lines_share_a_freehand_length_and_angle_at_a_connected_endpoint() {
    use crate::build::arrange_line::{LineMode, LineSnapKind, snapping::AngleStep};
    let (mut h, scene, settings) = draft_gesture_fixture();
    h.tool.leave_arrange_select();
    h.tool.object_placer.sources.select(&h.world.inventory, h.first);
    h.tool.begin_new_line(&h.world);
    h.tool.set_line_mode(&h.world, LineMode::Straight);
    // Use the hit returned by the ordinary hover. This same camera projects
    // the intended metre offsets back to real press/release coordinates.
    h.tool
        .arrange_hover(&h.world, &settings, Some(&scene), (300., 300.), Mods::default(), false);
    let start = h.tool.arrange_line.as_ref().unwrap().tentative.unwrap();
    let cam = h.tool.cam;
    let px = |at| cam.project_px(at).unwrap();
    let join = start + 1.4 * Vec3::X;
    for point in [start, join] {
        click_line_guide(&mut h, &scene, &settings, px(point));
    }
    let first = last_saved_line(&h.tool);
    let row = h.tool.draft_book.as_ref().unwrap().line(first).unwrap();
    let anchors: Vec<_> = row.anchors.iter().copied().map(Vec3::from_array).collect();
    assert!((anchors[0].distance(anchors[1]) - 1.4).abs() < 0.005);
    click_line_guide(&mut h, &scene, &settings, px(join));
    let hover = |h: &mut Harness, delta| {
        h.tool
            .arrange_hover(&h.world, &settings, Some(&scene), px(join + delta), Mods::default(), false);
        let d = h.tool.arrange_line.as_ref().unwrap();
        (d.tentative.unwrap() - join, d.snapped)
    };
    let (p, kind) = hover(&mut h, Vec3::new(0.02, 1.44, 0.));
    assert_eq!(kind, Some(LineSnapKind::RightAngle));
    assert!(p.abs_diff_eq(Vec3::Y * 1.4, 0.005));
    let diagonal = Vec3::new(1., 1., 0.).normalize();
    let (p, kind) = hover(&mut h, diagonal * 1.45 + Vec3::X * 0.015);
    assert_eq!(kind, Some(LineSnapKind::FortyFive));
    assert!(p.abs_diff_eq(diagonal * 1.4, 0.005));
    h.tool.arrange_line.as_mut().unwrap().guides.angle = AngleStep::Right;
    let (_, kind) = hover(&mut h, diagonal * 1.45 + Vec3::X * 0.015);
    assert_eq!(kind, Some(LineSnapKind::Length));
    let (p, kind) = hover(&mut h, Vec3::new(0.03, 5.09, 0.));
    assert_eq!(kind, Some(LineSnapKind::RightAngle));
    assert!(p.abs_diff_eq(Vec3::Y * 5., 0.005));
    click_line_guide(&mut h, &scene, &settings, px(join + Vec3::new(0.03, 5.09, 0.)));
    assert_eq!(h.tool.draft_book.as_ref().unwrap().lines().count(), 2);
    let row = h.tool.draft_book.as_ref().unwrap().line(last_saved_line(&h.tool)).unwrap();
    let length = Vec3::from_array(row.anchors[0]).distance(Vec3::from_array(row.anchors[1]));
    assert!((length - 5.).abs() < 0.005);
}

#[test]
fn scene_builder_switch_cancels_unfinished_line_and_retains_its_controls() {
    use crate::build::{SceneBuilderTool, arrange_line::snapping::AngleStep};
    let (mut h, _scene, _settings) = draft_gesture_fixture();
    h.tool.enter_arrange_select(&h.world);
    assert!(h.tool.set_scene_builder_tool(&h.world, SceneBuilderTool::Line));
    let line = h.tool.arrange_line.as_mut().unwrap();
    line.spacing = 5.75;
    line.height = 0.6;
    line.lateral = 0.2;
    line.guides.step = 1.4;
    line.guides.angle = AngleStep::Right;
    line.snap_lines = false;
    line.transform.random_rotation = true;
    line.points.push(Vec3::new(4., 5., 6.));
    let before = h.tool.draft_book.as_ref().unwrap().entries().to_vec();
    assert!(h.tool.set_scene_builder_tool(&h.world, SceneBuilderTool::Brush));
    assert!(h.tool.arrange_line.is_none());
    assert_eq!(h.tool.scene_builder_tool(), SceneBuilderTool::Brush);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().entries(), before);
    assert!(h.tool.set_scene_builder_tool(&h.world, SceneBuilderTool::Line));
    let line = h.tool.arrange_line.as_ref().unwrap();
    assert!(line.points.is_empty());
    assert_eq!((line.spacing, line.height, line.lateral), (5.75, 0.6, 0.2));
    assert_eq!(line.guides.step, 1.4);
    assert_eq!(line.guides.angle, AngleStep::Right);
    assert!(!line.snap_lines);
    assert!(line.transform.random_rotation);
    assert!(
        !h.tool.set_scene_builder_tool(&h.world, SceneBuilderTool::Line),
        "the active tool is not restarted"
    );
}

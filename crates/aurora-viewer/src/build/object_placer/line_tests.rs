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
    let positions: Vec<_> = basic.members.iter().map(|id| book.entry(*id).unwrap().position).collect();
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
    for point in [start, bend, (bend.0 + 2., bend.1)] {
        click_line_guide(&mut h, &scene, &settings, point);
    }
    let book = h.tool.draft_book.as_ref().unwrap();
    let straight = book.line(last_saved_line(&h.tool)).unwrap();
    assert_eq!(straight.mode, LineMode::Straight);
    assert_eq!(straight.anchors, basic.anchors[..2]);
    // Looking at another saved recipe, switching tools and returning all
    // preserve the explicit preferred new-line mode.
    h.tool.select_saved_line(&h.world, basic.id);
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
fn arrange_continuous_forward_tangent_then_repeat_endpoint_queues_only_completed_row() {
    use crate::build::arrange_line::{LineMode, LineSnapKind};
    let (mut h, scene, settings) = draft_gesture_fixture();
    h.tool.leave_arrange_select();
    h.tool.object_placer.sources.select(&h.world.inventory, h.first);
    h.tool.begin_arrange_line(&h.world);
    h.tool.set_line_mode(&h.world, LineMode::Continuous);
    h.tool.arrange_line.as_mut().unwrap().snap_lines = false;
    h.tool.set_finalize_after_edits(true);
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
    h.tool.arrange_line.as_mut().unwrap().snap_right_angle = false;
    h.tool
        .arrange_hover(&h.world, &settings, Some(&scene), next, Mods::default(), false);
    assert_eq!(h.tool.arrange_line.as_ref().unwrap().snapped, None);
    h.tool.arrange_line.as_mut().unwrap().snap_right_angle = true;
    h.tool
        .arrange_hover(&h.world, &settings, Some(&scene), (351., 285.), Mods::default(), false);
    assert_eq!(h.tool.arrange_line.as_ref().unwrap().snapped, None, "reverse ray remains free");
    click_line_guide(&mut h, &scene, &settings, end);
    assert!(h.tool.active_line_id().is_none());
    assert_eq!(h.tool.arrange_line.as_ref().unwrap().mode, LineMode::Continuous);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().line(id).unwrap().anchors, line.anchors);
    assert!(line.members.iter().all(|id| h.tool.entry_queued_for_publish(*id)));
}

#[test]
fn arrange_escape_in_continuous_discards_only_unfinished_span_and_never_publishes() {
    use crate::build::arrange_line::LineMode;
    let (mut h, scene, settings) = draft_gesture_fixture();
    h.tool.leave_arrange_select();
    h.tool.object_placer.sources.select(&h.world.inventory, h.first);
    h.tool.begin_arrange_line(&h.world);
    h.tool.set_line_mode(&h.world, LineMode::Continuous);
    h.tool.set_finalize_after_edits(true);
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

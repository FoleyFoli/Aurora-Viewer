#[test]
fn arrange_context_menu_hits_local_preview_preserves_selection_and_rechecks_delete_scope() {
    let (mut h, mut scene, settings) = draft_gesture_fixture();
    let mods = Mods::default();
    let bench = (280., 366.);
    let hedge = (280., 300.);
    let click = |tool: &mut BuildTool, scene: &Scene, point, mods| {
        tool.arrange_down(&h.world, &settings, scene, point, mods);
        tool.arrange_up(&h.world, &settings, Some(scene), point, mods);
    };
    click(&mut h.tool, &scene, bench, mods);
    h.tool.begin_arrange_line(&h.world);
    click(&mut h.tool, &scene, hedge, mods);
    click(&mut h.tool, &scene, (410., 300.), mods);
    let row = h.tool.draft_book.as_ref().unwrap().lines().next().unwrap().clone();
    let n = h.tool.draft_book.as_ref().unwrap().entries().len();
    let off = h.world.region_offset(h.world.main_region.unwrap()).unwrap();
    let project = |id| {
        h.tool
            .cam
            .project_px(off + Vec3::from_array(h.tool.draft_book.as_ref().unwrap().entry(id).unwrap().position))
            .unwrap()
    };
    let first = project(row.members[0]);
    let second = project(row.members[1]);
    h.tool.enter_arrange_select(&h.world);
    scene.load_test_arrange_instances(&h.world, &h.tool);
    click(&mut h.tool, &scene, bench, mods);
    click(&mut h.tool, &scene, first, Mods { shift: true, ..mods });
    let ArrangeMenuPick::Selection(scope) = h.tool.arrange_menu_target(&h.world, &settings, &scene, second) else {
        panic!("expected draft menu")
    };
    assert_eq!(scope.local.len(), n);
    assert_eq!(scope.lines, vec![row.id]);
    assert!(scope.live.is_empty());
    assert!(scope.source.is_some());
    assert!(h.tool.arrange_menu_can_remove(&h.world, &scope));
    h.tool.enter_arrange_select(&h.world);
    h.tool.arrange_menu_remove(&h.world, &scope);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().entries().len(), n);
    let ArrangeMenuPick::Selection(only_row) = h.tool.arrange_menu_target(&h.world, &settings, &scene, first) else {
        panic!("expected draft menu")
    };
    h.tool.arrange_menu_remove(&h.world, &only_row);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().entries().len(), 1);
    h.tool.draft_book.as_mut().unwrap().undo().unwrap();
    assert_eq!(h.tool.draft_book.as_ref().unwrap().line(row.id), Some(&row));
    h.tool.arrange_sample_begin(&h.world);
    h.tool.arrange_hover(&h.world, &settings, Some(&scene), second, mods, false);
    h.tool.arrange_down(&h.world, &settings, &scene, second, mods);
    assert!(!h.tool.arrange_sample_busy());
    assert_eq!(h.tool.object_placer.sources.current_item(&h.world), scope.source);
    assert!(h.tool.arrange_selecting());
}

#[test]
fn arrange_empty_selection_click_arms_place_without_leaking_the_release_into_a_placement() {
    let (mut h, scene, settings) = draft_gesture_fixture();
    let at = (300., 300.);
    h.tool.enter_arrange_select(&h.world);
    for (expected, selecting) in [(0, false), (1, false)] {
        h.tool.arrange_down(&h.world, &settings, &scene, at, Mods::default());
        h.tool.arrange_up(&h.world, &settings, Some(&scene), at, Mods::default());
        assert_eq!(h.tool.draft_book.as_ref().unwrap().entries().len(), expected);
        assert_eq!(h.tool.arrange_selecting(), selecting);
    }
}

#[test]
fn arrange_make_live_checks_outstanding_submissions_before_opening_or_auto_publishing() {
    let (mut h, scene, settings) = draft_gesture_fixture();
    let ctx = egui::Context::default();
    assert!(!h.tool.can_make_live(&h.world));
    for at in [(280., 300.), (395., 300.)] {
        h.tool.arrange_down(&h.world, &settings, &scene, at, Mods::default());
        h.tool.arrange_up(&h.world, &settings, Some(&scene), at, Mods::default());
    }
    assert!(h.tool.can_make_live(&h.world));
    let book = h.tool.draft_book.as_mut().unwrap();
    let id = book.entries()[0].id;
    book.begin_publish(id).unwrap();
    assert_eq!(book.summary().local, 1);
    h.tool.set_finalize_after_edits(true);
    assert!(!h.tool.can_make_live(&h.world));
    h.tool.menu_make_live(&ctx, &h.world);
    assert!(!h.tool.draft_publishing());
    h.tool.draft_book.as_mut().unwrap().confirm_publish(id, Uuid::new_v4()).unwrap();
    assert!(h.tool.can_make_live(&h.world));
    h.tool.menu_make_live(&ctx, &h.world);
    assert!(h.tool.draft_publishing());
}

#[test]
fn arrange_right_click_blocks_pending_marker_and_protects_a_line_in_progress() {
    let (mut h, mut scene, settings) = draft_gesture_fixture();
    let mods = Mods::default();
    let at = (285., 331.);
    h.tool.arrange_down(&h.world, &settings, &scene, at, mods);
    h.tool.arrange_up(&h.world, &settings, Some(&scene), at, mods);
    let id = h.tool.draft_book.as_ref().unwrap().entries()[0].id;
    scene.load_test_arrange_instances(&h.world, &h.tool);
    h.tool.begin_new_line(&h.world);
    assert!(matches!(
        h.tool.arrange_menu_target(&h.world, &settings, &scene, at),
        ArrangeMenuPick::Selection(_)
    ));
    h.tool.leave_arrange_select();
    h.tool.begin_new_line(&h.world);
    let start = (360., 370.);
    h.tool.arrange_down(&h.world, &settings, &scene, start, mods);
    h.tool.arrange_up(&h.world, &settings, Some(&scene), start, mods);
    let pins = h.tool.arrange_line.as_ref().unwrap().points.clone();
    assert!(!pins.is_empty());
    assert!(matches!(
        h.tool.arrange_menu_target(&h.world, &settings, &scene, at),
        ArrangeMenuPick::Blocked
    ));
    assert_eq!(h.tool.arrange_line.as_ref().unwrap().points, pins);
    h.tool.enter_arrange_select(&h.world);
    h.tool.draft_book.as_mut().unwrap().begin_publish(id).unwrap();
    scene.load_test_arrange_instances(&h.world, &h.tool);
    assert!(matches!(
        h.tool.arrange_menu_target(&h.world, &settings, &scene, at),
        ArrangeMenuPick::Blocked
    ));
    assert!(h.tool.selected_draft_ids().is_empty());
}

#[test]
fn arrange_native_live_menu_deletes_exact_captured_roots_and_rejects_a_changed_member() {
    use crate::ui::context::flags::{OBJECT_MOVE, OBJECT_YOU_OWNER};
    use aurora_net::build::BuildCmd;
    let (mut world, _, a, b) = crate::scene::picking::tests::scene_with_two_objects();
    let mut tool = BuildTool::default();
    tool.open_build(super::super::Tool::ObjectPlacer);
    tool.use_memory_draft(&world);
    tool.enter_arrange_select(&world);
    let settings = BuildSettings::default();
    for idx in [a, b] {
        world.objects.get_mut(idx).unwrap().update_flags = OBJECT_YOU_OWNER | OBJECT_MOVE;
    }
    let point = world.objects.get(a).unwrap().position;
    world.agent.position = point;
    assert!(tool.placement_group.select(&world, Some(a), false));
    tool.placement_group.enabled = true;
    assert!(matches!(
        tool.arrange_world_menu_target(&world, &settings, a, point),
        ArrangeMenuPick::World
    ));
    assert!(tool.placement_group.select(&world, Some(b), true));
    let ArrangeMenuPick::WorldSelection(scope) = tool.arrange_world_menu_target(&world, &settings, a, point) else {
        panic!("use the regular world menu with the captured live group")
    };
    assert_eq!(scope.live.len(), 2);
    world.objects.get_mut(b).unwrap().update_flags = 0;
    assert!(
        matches!(tool.arrange_world_menu_target(&world,&settings,b,point), ArrangeMenuPick::WorldSelection(ref current) if current==&scope)
    );
    assert!(tool.arrange_live_delete_roots(&world, &settings, &scope).is_none());
    tool.delete_arrange_live(&mut world, &settings, &scope);
    assert!(!tool.out.iter().any(|cmd| matches!(cmd, NetCommand::Build(BuildCmd::DeRez { .. }))));
    world.objects.get_mut(b).unwrap().update_flags = OBJECT_YOU_OWNER | OBJECT_MOVE;
    let expected = std::collections::BTreeSet::from([
        world.objects.get(a).unwrap().key.local_id,
        world.objects.get(b).unwrap().key.local_id,
    ]);
    tool.delete_arrange_live(&mut world, &settings, &scope);
    let deleted = tool
        .out
        .iter()
        .filter_map(|cmd| match cmd {
            NetCommand::Build(BuildCmd::DeRez { local_ids, .. }) => Some(local_ids.iter().copied()),
            _ => None,
        })
        .flatten()
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(deleted, expected);
}

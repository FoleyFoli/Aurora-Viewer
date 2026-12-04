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
    assert_eq!(h.tool.scene_builder_tool(), crate::build::SceneBuilderTool::Place);
    h.tool.arrange_up(&h.world, &settings, Some(&scene), second, mods);
    assert_eq!(
        h.tool.draft_book.as_ref().unwrap().entries().len(),
        n,
        "the eyedropper click must not place a copy"
    );
}

#[test]
fn arrange_empty_selection_click_stays_select_without_placing_on_later_clicks() {
    let (mut h, scene, settings) = draft_gesture_fixture();
    let at = (300., 300.);
    h.tool.enter_arrange_select(&h.world);
    for _ in 0..2 {
        h.tool.arrange_down(&h.world, &settings, &scene, at, Mods::default());
        h.tool.arrange_up(&h.world, &settings, Some(&scene), at, Mods::default());
        assert!(h.tool.draft_book.as_ref().unwrap().entries().is_empty());
        assert!(h.tool.arrange_selecting());
    }
}

#[test]
fn arrange_make_live_keeps_one_unconfirmed_row_and_queues_nine_locals_after_reopen() {
    use crate::build::local_draft::{DraftBook, DraftStatus};
    let mut h = Harness::new();
    let ids = saved_entries(&mut h, 10);
    let entries = h.tool.draft_book.as_ref().unwrap().entries().to_vec();
    let active = h.world.main_region.unwrap();
    let folder = std::env::temp_dir().join(format!("aurora-make-live-test-{}", Uuid::new_v4()));
    let open = || DraftBook::open(&folder, "workshop", h.world.agent_id, active).unwrap();
    let mut book = open();
    book.add(entries).unwrap();
    let contact = book.entry(ids[0]).unwrap().position;
    book.begin_publish_at(ids[0], [contact[0], contact[1], contact[2] - 0.07], None)
        .unwrap();
    drop(book);
    h.tool.draft_book = Some(open());
    h.tool.draft_session.held = true;
    let ctx = egui::Context::default();
    assert!(!h.tool.draft_publishing(), "reopening must never resend an old request");
    assert!(h.tool.can_make_live(&h.world));
    h.tool.menu_make_live(&ctx, &h.world);
    assert!(!h.tool.draft_publishing(), "manual mode waits for the normal confirmation");
    h.tool.publish_local_entries(&h.world, &ids[1..]);
    assert!(!h.tool.can_make_live(&h.world), "the active queue owns the button");
    assert!(ids[1..].iter().all(|id| h.tool.entry_queued_for_publish(*id)));
    assert!(!h.tool.entry_queued_for_publish(ids[0]));
    let book = h.tool.draft_book.as_ref().unwrap();
    assert_eq!(book.entry(ids[0]).unwrap().status, DraftStatus::InFlight);
    assert!(h.tool.draft_session.can_review(book.entry(ids[0]).unwrap()));
    assert_eq!(h.tool.draft_session.review_count(book), 1);
    let next = book.entry(ids[1]).unwrap().item;
    assert_eq!(
        h.tool.publication_progress(&h.world).unwrap(),
        aurora_i18n::tr!(
            "arrange-live-queue-progress",
            queued = 9,
            outstanding = 0,
            confirmed = 0,
            phase = aurora_i18n::tr!("arrange-live-preflight"),
            name = super::super::object_placer_source::label(&h.world.inventory, next)
        )
    );
    assert_eq!(h.sends + h.duplicates, 0, "admission precedes parcel and receipt checks");
    drop(h.tool.draft_book.take());
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn arrange_explicit_make_live_queues_only_selected_locals_after_an_unconfirmed_submission() {
    let mut h = Harness::new();
    let ids = saved_entries(&mut h, 4);
    let book = h.tool.draft_book.as_mut().unwrap();
    book.begin_publish(ids[0]).unwrap();
    book.begin_publish(ids[1]).unwrap();
    book.confirm_publish(ids[1], Uuid::new_v4()).unwrap();
    h.tool.draft_session.held = true;
    assert!(!h.tool.draft_publishing());
    h.tool.publish_local_entries(&h.world, &[ids[0], ids[1], ids[2], ids[2]]);
    assert!(h.tool.entry_queued_for_publish(ids[2]));
    for id in [ids[0], ids[1], ids[3]] {
        assert!(!h.tool.entry_queued_for_publish(id));
    }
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

/// Dispatch through the build frame so repeat handling and egui ownership are exercised.
fn press_arrange_key(tool: &mut BuildTool, world: &mut World, settings: &mut BuildSettings, key: egui::Key, repeat: bool) -> bool {
    let ctx = egui::Context::default();
    let input = egui::RawInput {
        events: vec![egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat,
            modifiers: egui::Modifiers::NONE,
        }],
        focused: true,
        ..Default::default()
    };
    if repeat {
        // egui derives repeat from the previous frame's physical key state.
        ctx.run_ui(input.clone(), |_| {}).textures_delta.clear();
    }
    let mut consumed = false;
    let mut output = ctx.run_ui(input, |ui| {
        crate::build::ui::shortcuts(ui.ctx(), tool, world, settings);
        consumed = !ui.input(|i| i.key_pressed(key));
    });
    // This keyboard-only fixture has no painter to consume the font atlas.
    output.textures_delta.clear();
    consumed
}

#[test]
fn arrange_escape_cancels_then_yields_the_next_press_to_the_viewer_and_preserves_selection() {
    use crate::keybinds::{Action, Input, KeyBindings};
    use winit::keyboard::{Key as NativeKey, KeyCode, NamedKey};
    let (mut h, mut scene, mut settings) = draft_gesture_fixture();
    let at = (280., 330.);
    click_line_guide(&mut h, &scene, &settings, at);
    let native = NativeKey::Named(NamedKey::Escape);
    let ctx = egui::Context::default();
    assert!(crate::build::ui::native_shortcut_open(&ctx, &h.tool, &native, false));
    assert!(press_arrange_key(
        &mut h.tool,
        &mut h.world,
        &mut settings,
        egui::Key::Escape,
        false
    ));
    assert!(h.tool.arrange_selecting());
    scene.load_test_arrange_instances(&h.world, &h.tool);
    click_line_guide(&mut h, &scene, &settings, at);
    let ids = h.tool.selected_draft_ids();
    assert_eq!(ids.len(), 1);
    assert!(!crate::build::ui::native_shortcut_open(&ctx, &h.tool, &native, false));
    assert!(crate::build::ui::native_shortcut_open(&ctx, &h.tool, &native, true));
    assert_eq!(
        KeyBindings::default().triggered(&Input::key(KeyCode::Escape), Default::default()),
        Some(Action::ResetCamera)
    );
    assert!(!press_arrange_key(
        &mut h.tool,
        &mut h.world,
        &mut settings,
        egui::Key::Escape,
        false
    ));
    assert_eq!(h.tool.selected_draft_ids(), ids);
    assert!(h.tool.open);

    assert!(h.tool.arm_arrange_local_move());
    assert!(crate::build::ui::native_shortcut_open(&ctx, &h.tool, &native, false));
    assert!(press_arrange_key(
        &mut h.tool,
        &mut h.world,
        &mut settings,
        egui::Key::Escape,
        false
    ));
    assert_eq!(h.tool.selected_draft_ids(), ids);
    assert!(h.tool.arrange_escape_idle());
}

#[test]
fn arrange_delete_distinguishes_saved_line_from_protected_handle_and_undo_restores_the_row() {
    let (mut h, scene, mut s) = draft_gesture_fixture();
    h.tool.begin_new_line(&h.world);
    let start = (280., 300.);
    let end = (410., 300.);
    click_line_guide(&mut h, &scene, &s, start);
    press_arrange_key(&mut h.tool, &mut h.world, &mut s, egui::Key::Delete, false);
    assert_eq!(h.tool.arrange_line.as_ref().unwrap().points.len(), 1);
    click_line_guide(&mut h, &scene, &s, end);
    let id = last_saved_line(&h.tool);
    let original = h.tool.draft_book.as_ref().unwrap().line(id).unwrap().clone();
    h.tool.select_saved_line(&h.world, id);
    click_line_guide(&mut h, &scene, &s, start);
    assert!(h.tool.arrange_line.as_ref().unwrap().selected.is_some());
    press_arrange_key(&mut h.tool, &mut h.world, &mut s, egui::Key::Delete, false);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().line(id), Some(&original));
    h.tool.select_saved_line(&h.world, id);
    press_arrange_key(&mut h.tool, &mut h.world, &mut s, egui::Key::Delete, true);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().line(id), Some(&original));
    press_arrange_key(&mut h.tool, &mut h.world, &mut s, egui::Key::Delete, false);
    let book = h.tool.draft_book.as_mut().unwrap();
    assert!(book.line(id).is_none());
    assert!(original.members.iter().all(|id| book.entry(*id).is_none()));
    book.undo().unwrap();
    assert_eq!(book.line(id), Some(&original));
    assert!(original.members.iter().all(|id| book.entry(*id).is_some()));
    assert!(!h.tool.draft_publishing());
}

#[test]
fn arrange_delete_uses_selected_local_objects_and_ignores_the_hover_and_place_preview() {
    let (mut h, mut scene, mut s) = draft_gesture_fixture();
    let first = (280., 366.);
    let second = (380., 305.);
    for at in [first, second] {
        click_line_guide(&mut h, &scene, &s, at);
    }
    let original = h.tool.draft_book.as_ref().unwrap().entries().to_vec();
    assert_eq!(original.len(), 2);
    press_arrange_key(&mut h.tool, &mut h.world, &mut s, egui::Key::Delete, false);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().entries(), original);
    h.tool.enter_arrange_select(&h.world);
    scene.load_test_arrange_instances(&h.world, &h.tool);
    h.tool.arrange_hover(&h.world, &s, Some(&scene), first, Default::default(), false);
    press_arrange_key(&mut h.tool, &mut h.world, &mut s, egui::Key::Delete, false);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().entries(), original);
    click_line_guide(&mut h, &scene, &s, first);
    let selected = h.tool.selected_draft_ids();
    assert_eq!(selected.len(), 1);
    h.tool.arrange_hover(&h.world, &s, Some(&scene), second, Default::default(), false);
    press_arrange_key(&mut h.tool, &mut h.world, &mut s, egui::Key::Delete, false);
    let book = h.tool.draft_book.as_mut().unwrap();
    assert!(book.entry(selected[0]).is_none());
    assert_eq!(book.entries().len(), 1);
    book.undo().unwrap();
    assert!(original.iter().all(|entry| book.entry(entry.id) == Some(entry)));

    scene.load_test_arrange_instances(&h.world, &h.tool);
    click_line_guide(&mut h, &scene, &s, first);
    let extend = Mods {
        shift: true,
        ..Default::default()
    };
    h.tool.arrange_down(&h.world, &s, &scene, second, extend);
    h.tool.arrange_up(&h.world, &s, Some(&scene), second, extend);
    assert_eq!(h.tool.selected_draft_ids().len(), 2);
    press_arrange_key(&mut h.tool, &mut h.world, &mut s, egui::Key::Delete, false);
    let book = h.tool.draft_book.as_mut().unwrap();
    assert!(book.entries().is_empty());
    book.undo().unwrap();
    assert!(original.iter().all(|entry| book.entry(entry.id) == Some(entry)));
}

#[test]
fn arrange_delete_single_live_root_uses_confirmation_scope_and_rechecks_selection() {
    use crate::build::ui::Request;
    use crate::ui::context::flags::{OBJECT_MOVE, OBJECT_YOU_OWNER};
    let (mut world, _, a, b) = crate::scene::picking::tests::scene_with_two_objects();
    let mut tool = BuildTool::default();
    tool.open_build(Tool::ObjectPlacer);
    tool.use_memory_draft(&world);
    tool.enter_arrange_select(&world);
    let mut s = BuildSettings::default();
    for idx in [a, b] {
        world.objects.get_mut(idx).unwrap().update_flags = OBJECT_YOU_OWNER | OBJECT_MOVE;
    }
    world.agent.position = world.objects.get(a).unwrap().position;
    assert!(tool.placement_group.select(&world, Some(a), false));
    tool.placement_group.enabled = true;
    assert!(tool.arrange_escape_idle());
    assert!(!press_arrange_key(&mut tool, &mut world, &mut s, egui::Key::Escape, false));
    press_arrange_key(&mut tool, &mut world, &mut s, egui::Key::Delete, false);
    let Some(Request::ArrangeDelete(scope)) = tool.ui.requests.pop() else {
        panic!("expected a scoped live Delete request")
    };
    assert_eq!(tool.arrange_live_delete_roots(&world, &s, &scope), Some(vec![a]));
    assert!(tool.placement_group.select(&world, Some(b), true));
    assert!(tool.arrange_live_delete_roots(&world, &s, &scope).is_none());
}

#[test]
fn arrange_delete_removes_only_the_selected_continuous_junction_and_undo_restores_it() {
    use crate::build::arrange_line::LineMode;
    let (mut h, scene, mut s) = draft_gesture_fixture();
    h.tool.object_placer.sources.select(&h.world.inventory, h.first);
    h.tool.begin_new_line(&h.world);
    h.tool.set_line_mode(&h.world, LineMode::Continuous);
    let d = h.tool.arrange_line.as_mut().unwrap();
    d.snap_lines = false;
    d.guides.angle = crate::build::arrange_line::snapping::AngleStep::Off;
    for point in [(265., 320.), (350., 320.), (350., 250.), (349., 190.), (414., 190.)] {
        click_line_guide(&mut h, &scene, &s, point);
    }
    let id = h.tool.active_line_id().unwrap();
    let before = h.tool.draft_book.as_ref().unwrap().line(id).unwrap().clone();
    assert_eq!(before.anchors.len(), 5);
    h.tool.finish_continuous_line(&h.world);
    h.tool.select_saved_line(&h.world, id);
    let junction = h.tool.cam.project_px(h.tool.arrange_line.as_ref().unwrap().points[2]).unwrap();
    click_line_guide(&mut h, &scene, &s, junction);
    assert_eq!(h.tool.arrange_line.as_ref().unwrap().selected, Some(2));
    let prior = h.tool.capture_scene_edit(&h.world);
    h.tool.arrange_line.as_mut().unwrap().snap_lines = true;
    h.tool.finish_panel_history(&h.world, prior, false);
    press_arrange_key(&mut h.tool, &mut h.world, &mut s, egui::Key::Delete, false);
    h.tool.line_refresh(&h.world, &scene);
    let book = h.tool.draft_book.as_mut().unwrap();
    assert_eq!(
        book.line(id).unwrap().anchors,
        vec![before.anchors[0], before.anchors[3], before.anchors[4]]
    );
    h.tool.scene_history_shortcut(&h.world, false);
    h.tool.line_refresh(&h.world, &scene);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().line(id), Some(&before));
    assert_eq!(h.tool.arrange_line.as_ref().unwrap().points.len(), 5);
    h.tool.scene_history_shortcut(&h.world, false);
    assert!(!h.tool.arrange_line.as_ref().unwrap().snap_lines, "one Undo per action");
    h.tool.scene_history_shortcut(&h.world, true);
    assert!(h.tool.arrange_line.as_ref().unwrap().snap_lines);
    h.tool.scene_history_shortcut(&h.world, true);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().line(id).unwrap().anchors.len(), 3);
}

#[test]
fn arrange_delete_uses_an_explicit_shift_marquee_in_idle_place_brush_and_line() {
    for mode in ["Place", "Brush", "Line"] {
        let (mut h, mut scene, mut s) = draft_gesture_fixture();
        // The demo also has movable simulator roots under this rectangle.
        // Local drafts still participate when only locked world roots pass the selection filter.
        s.select_locked_only = true;
        let bench = (385., 365.);
        click_line_guide(&mut h, &scene, &s, bench);
        h.tool.begin_new_line(&h.world);
        for cursor in [(260., 275.), (395., 335.)] {
            click_line_guide(&mut h, &scene, &s, cursor);
        }
        let book = h.tool.draft_book.as_ref().unwrap();
        let row = book.lines().next().unwrap().clone();
        let entries = book.entries().to_vec();
        let offset = h.world.region_offset(h.world.main_region.unwrap()).unwrap();
        let first = h
            .tool
            .cam
            .project_px(offset + Vec3::from_array(book.entry(row.members[0]).unwrap().position))
            .unwrap();

        // These are the transitions used by the mode buttons. No carried or injected selection.
        h.tool.enter_arrange_select(&h.world);
        h.tool.leave_arrange_select();
        match mode {
            "Brush" => h.tool.set_brush_enabled(&h.world, true),
            "Line" => h.tool.begin_new_line(&h.world),
            _ => {}
        }
        scene.load_test_arrange_instances(&h.world, &h.tool);
        let extend = Mods {
            shift: true,
            ..Default::default()
        };
        h.tool.arrange_down(&h.world, &s, &scene, first, extend);
        let end = (440., 402.);
        h.tool.arrange_hover(&h.world, &s, Some(&scene), end, extend, false);
        press_arrange_key(&mut h.tool, &mut h.world, &mut s, egui::Key::Delete, false);
        assert_eq!(
            h.tool.draft_book.as_ref().unwrap().entries(),
            entries,
            "{mode}: marquee in progress"
        );
        h.tool.arrange_up(&h.world, &s, Some(&scene), end, extend);
        // In a placement tool a marquee selects individual objects. The default
        // enclosure rule misses the first member beneath the opening corner.
        let partial = h.tool.selected_draft_ids();
        assert!(partial.len() > 1 && partial.len() < entries.len(), "{mode}: partially enclosed row");
        press_arrange_key(&mut h.tool, &mut h.world, &mut s, egui::Key::Delete, false);
        assert_eq!(
            h.tool.draft_book.as_ref().unwrap().entries(),
            entries,
            "{mode}: protect partial row"
        );
        s.select_surrounding = false;
        h.tool.arrange_down(&h.world, &s, &scene, first, extend);
        h.tool.arrange_hover(&h.world, &s, Some(&scene), end, extend, false);
        h.tool.arrange_up(&h.world, &s, Some(&scene), end, extend);
        assert_eq!(
            h.tool.selected_draft_ids().len(),
            entries.len(),
            "{mode}: explicit intersection selection"
        );
        assert!(!h.tool.arrange_selecting());
        assert!(h.tool.placement_group.roots().is_empty(), "{mode}: expected only local drafts");
        let ids = h.tool.selected_draft_ids();
        assert!(h.tool.draft_book.as_ref().unwrap().can_remove_selection(&ids));
        assert!(press_arrange_key(&mut h.tool, &mut h.world, &mut s, egui::Key::Delete, false));
        assert_eq!(h.tool.brush_enabled(), mode == "Brush");
        assert_eq!(h.tool.arrange_line.is_some(), mode == "Line");
        assert!(!h.tool.arrange_selecting());
        let book = h.tool.draft_book.as_mut().unwrap();
        assert!(book.entries().is_empty(), "{mode}: remove complete local selection");
        book.undo().unwrap();
        assert_eq!(book.line(row.id), Some(&row));
        assert!(entries.iter().all(|entry| book.entry(entry.id) == Some(entry)));
    }
}

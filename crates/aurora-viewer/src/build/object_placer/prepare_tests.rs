// Exercise the confirmation and cleanup using native inventory and simulator
// commands, without a graphics device or any connection to a grid.
#[test]
fn arrange_prepare_requires_confirmation_and_releases_only_its_one_sample() {
    let (mut h, scene, _) = batch_fixture();
    h.world.agent.position = h.point + Vec3::Z;
    h.tool.use_memory_draft(&h.world);
    h.tool.offer_draft_previews(&h.world, &scene);
    assert_eq!(h.tool.prepare_offer_count(), Some(2));
    h.tool.advance_preparation(&h.world, &Default::default(), Some(&scene), h.now);
    h.pump(None);
    assert_eq!(h.sends, 0);
    h.tool.confirm_draft_previews(&h.world, &scene);
    assert_eq!(h.tool.prepare_progress(), Some((0, 2)));
    for _ in 0..25 {
        h.now += Duration::from_millis(300);
        h.tool.advance_preparation(&h.world, &Default::default(), Some(&scene), h.now);
        h.pump(None);
        if h.tool.prepare_sample().is_some() {
            break;
        }
    }
    let (_, root, _, _) = h.tool.prepare_sample().expect("verified UUID of first sample");
    let local = h
        .world
        .objects
        .get(h.world.objects.index_of_uuid(&root).unwrap())
        .unwrap()
        .key
        .local_id;
    assert_eq!(h.sends, 1);
    assert_eq!(h.tool.object_placer.sources.selected, Some(h.source));
    h.tool.cancel_draft_preparation(&h.world);
    h.pump(None);
    for _ in 0..10 {
        h.tick(None);
    }
    assert_eq!(h.deletes, [local]);
    assert_eq!(h.sends, 1);
    assert!(!h.tool.preparing_previews());
}

#[test]
fn arrange_prepare_drops_confirmed_offer_during_travel_without_a_rez() {
    let (mut h, scene, _) = batch_fixture();
    h.world.agent.position = h.point + Vec3::Z;
    h.tool.use_memory_draft(&h.world);
    h.tool.offer_draft_previews(&h.world, &scene);
    assert_eq!(h.tool.prepare_offer_count(), Some(2));
    h.world.teleporting = true;
    h.tool.confirm_draft_previews(&h.world, &scene);
    assert!(!h.tool.preparing_previews());
    h.pump(None);
    assert_eq!(h.sends, 0);
}

// Drive automatic preparation in the same order as a viewer tick, including the
// ordinary receipt that waits for the simulator to acknowledge sample cleanup.
fn auto_preparation_frame(h: &mut Harness, scene: &Scene) {
    h.now += Duration::from_millis(250);
    h.tool.update_placer_receipt(&h.world, h.now);
    h.tool.advance_preparation(&h.world, &BuildSettings::default(), Some(scene), h.now);
    h.pump(None);
}

fn wait_for_auto_sample(h: &mut Harness, scene: &Scene, item: Uuid) -> (Uuid, u32) {
    for _ in 0..48 {
        auto_preparation_frame(h, scene);
        if let Some((_, root, ..)) = h.tool.prepare_samples().find(|(id, ..)| *id == item) {
            let obj = h.world.objects.get(h.world.objects.index_of_uuid(&root).unwrap()).unwrap();
            return (root, obj.key.local_id);
        }
    }
    panic!("No verified automatic sample: {}", h.tool.preparation.notice);
}

#[test]
fn arrange_prepare_warms_active_then_pack_sibling_overhead_and_retires_both() {
    let (mut h, mut scene, _) = batch_fixture();
    h.world.agent.position = h.point + Vec3::Z;
    h.tool.use_memory_draft(&h.world);
    let item = h.tool.object_placer.sources.current_item(&h.world).unwrap();
    let (root, local) = wait_for_auto_sample(&mut h, &scene, item);

    // The second sample may acquire its own verified identity while the
    // first still waits for geometry. Neither may be removed before capture.
    let next = h.tool.object_placer.sources.next_asset(&h.world.inventory, true).unwrap();
    assert_ne!(next, item);
    let (second_root, second_local) = wait_for_auto_sample(&mut h, &scene, next);
    assert_eq!(h.sends, 2);
    assert!(h.deletes.is_empty());
    assert!(h.world.objects.index_of_uuid(&root).is_some());
    assert_eq!(h.tool.arrange_visual_source(&h.world, item).unwrap().0, root);
    assert_eq!(h.tool.arrange_visual_source(&h.world, next).unwrap().0, second_root);
    let overhead = h
        .world
        .objects
        .get(h.world.objects.index_of_uuid(&second_root).unwrap())
        .unwrap()
        .position;
    assert!(overhead.truncate().distance(h.world.agent.position.truncate()) < 0.1);
    assert!(overhead.z >= h.world.agent.position.z + 32.);
    scene.install_test_arrange_template(item);
    scene.install_test_arrange_template(next);
    for _ in 0..48 {
        auto_preparation_frame(&mut h, &scene);
    }
    assert_eq!(h.sends, 2, "a resident pack member was rezzed again");
    assert_eq!(h.deletes, [local, second_local]);
    assert!(h.tool.draft_book.as_ref().unwrap().entries().is_empty());
}

#[test]
fn scene_builder_cancels_all_identified_cache_roots() {
    let (mut h, scene, _) = batch_fixture();
    h.world.agent.position = h.point + Vec3::Z;
    h.tool.use_memory_draft(&h.world);
    let item = h.tool.object_placer.sources.current_item(&h.world).unwrap();
    let sibling = h.tool.object_placer.sources.next_asset(&h.world.inventory, true).unwrap();
    let (a, first) = wait_for_auto_sample(&mut h, &scene, item);
    let (b, second) = wait_for_auto_sample(&mut h, &scene, sibling);
    assert_ne!(a, b);
    assert_eq!(h.sends, 2);
    h.tool.cancel_draft_preparation(&h.world);
    for _ in 0..24 {
        auto_preparation_frame(&mut h, &scene);
    }
    h.deletes.sort_unstable();
    let mut expected = [first, second];
    expected.sort_unstable();
    assert_eq!(h.deletes, expected);
    assert!(!h.tool.placer_cleanup_pending());
    assert_eq!(h.sends, 2);
}

#[test]
fn scene_builder_distinct_cold_samples_reserve_li_while_cost_replies_are_delayed() {
    let (mut h, scene, _) = batch_fixture();
    h.world.agent.position = h.point + Vec3::Z;
    h.tool.use_memory_draft(&h.world);
    let mut delayed = Vec::new();
    for _ in 0..12 {
        h.now += Duration::from_millis(250);
        h.tool.update_placer_receipt(&h.world, h.now);
        h.tool.advance_preparation(&h.world, &Default::default(), Some(&scene), h.now);
        while let Some(i) = h
            .tool
            .out
            .iter()
            .position(|cmd| matches!(cmd, NetCommand::Build(BuildCmd::Cap { cap, .. }) if cap == "GetObjectCost"))
        {
            delayed.push(h.tool.out.remove(i));
        }
        h.pump(None);
    }
    assert!(!delayed.is_empty());
    assert_eq!(h.sends, 2, "separate cold LI reservations do not wait for the cost service");
    h.tool.out.append(&mut delayed);
    h.pump(None);
    for _ in 0..16 {
        auto_preparation_frame(&mut h, &scene);
    }
    assert_eq!(h.sends, 2);
    assert!(h.deletes.is_empty(), "both objects can stream once parcel capacity is reserved");
}

#[test]
fn arrange_prepare_auto_retries_incomplete_appearance_twice_then_stops() {
    let (mut h, scene, _) = batch_fixture();
    h.world.agent.position = h.point + Vec3::Z;
    h.tool.use_memory_draft(&h.world);
    let item = h.tool.object_placer.sources.current_item(&h.world).unwrap();
    h.tool.object_placer.sources.select(&h.world.inventory, item);
    let (_, local) = wait_for_auto_sample(&mut h, &scene, item);
    // Never produce a GPU template, as can happen with unsupported content.
    for _ in 0..900 {
        auto_preparation_frame(&mut h, &scene);
    }
    assert!(!h.tool.preparing_previews());
    let stopped = aurora_i18n::tr!(
        "arrange-cache-exhausted",
        total = 3,
        reason = aurora_i18n::tr!("arrange-cache-appearance-incomplete")
    );
    assert_eq!(h.tool.auto_preview_problem(item), Some(stopped.as_str()));
    assert_eq!(h.sends, 3);
    assert_eq!(h.deletes.len(), 3);
    assert_eq!(h.deletes[0], local);
    assert_eq!(h.deletes.iter().collect::<std::collections::HashSet<_>>().len(), 3);
}

#[test]
fn arrange_prepare_retries_pack_sibling_after_cleanup_with_unchanged_selection() {
    let (mut h, mut scene, _) = batch_fixture();
    h.world.agent.position = h.point + Vec3::Z;
    h.tool.use_memory_draft(&h.world);
    let current = h.tool.object_placer.sources.current_item(&h.world).unwrap();
    let sibling = h.tool.object_placer.sources.next_asset(&h.world.inventory, true).unwrap();
    let (_, first) = wait_for_auto_sample(&mut h, &scene, current);
    scene.install_test_arrange_template(current);
    let (_, failed) = wait_for_auto_sample(&mut h, &scene, sibling);
    for _ in 0..240 {
        auto_preparation_frame(&mut h, &scene);
        if h.deletes.contains(&failed) {
            break;
        }
    }
    assert!(h.deletes.contains(&first) && h.deletes.contains(&failed));
    assert!(h.tool.preparation.retry_pending(sibling));
    let (_, second) = wait_for_auto_sample(&mut h, &scene, sibling);
    assert_ne!(failed, second);
    scene.install_test_arrange_template(sibling);
    for _ in 0..200 {
        auto_preparation_frame(&mut h, &scene);
    }
    assert!(h.tool.auto_preview_problem(sibling).is_none());
    assert_eq!(h.tool.object_placer.sources.current_item(&h.world), Some(current));
    assert_eq!(h.sends, 3);
    assert!(h.deletes.contains(&second));
}

#[test]
fn arrange_prepare_auto_requires_a_local_open_tool_and_parcel_capacity() {
    let (mut h, scene, _) = batch_fixture();
    h.world.agent.position = h.point + Vec3::Z;
    h.tool.use_memory_draft(&h.world);
    h.tool.open = false;
    for _ in 0..24 {
        auto_preparation_frame(&mut h, &scene);
    }
    h.tool.open = true;
    h.tool.local_mode = false;
    for _ in 0..24 {
        auto_preparation_frame(&mut h, &scene);
    }
    h.tool.local_mode = true;
    h.world.teleporting = true;
    for _ in 0..24 {
        auto_preparation_frame(&mut h, &scene);
    }
    h.world.teleporting = false;
    let parcel = Arc::make_mut(h.world.parcel.as_mut().unwrap());
    parcel.sim_total_prims = parcel.sim_max_prims;
    for _ in 0..96 {
        auto_preparation_frame(&mut h, &scene);
    }
    assert_eq!(h.sends, 0);
    assert!(h.deletes.is_empty());
}

#[test]
fn arrange_prepare_auto_warms_a_visible_saved_asset_without_active_selection_in_its_region_only() {
    let (mut h, mut scene, _) = batch_fixture();
    h.world.agent.position = h.point + Vec3::Z;
    saved_entries(&mut h, 2);
    h.tool.object_placer.sources = Default::default();
    assert!(h.tool.object_placer.sources.current_item(&h.world).is_none());

    // The book has two local instances; neither has reached the current render
    // view, so merely restoring the book must not create world objects.
    for _ in 0..24 {
        auto_preparation_frame(&mut h, &scene);
    }
    assert_eq!(h.sends, 0);
    let region = h.world.main_region.unwrap();
    h.world.main_region = Some(region.wrapping_add(256));
    scene.mark_test_arrange_missing(&h.world, h.first);
    h.world.main_region = Some(region);
    for _ in 0..24 {
        auto_preparation_frame(&mut h, &scene);
    }
    assert_eq!(h.sends, 0, "a render from a previous region triggered a sample");

    scene.mark_test_arrange_missing(&h.world, h.first);
    let item = h.first;
    let (_, local) = wait_for_auto_sample(&mut h, &scene, item);
    scene.install_test_arrange_template(item);
    for _ in 0..48 {
        auto_preparation_frame(&mut h, &scene);
    }
    assert_eq!(h.sends, 1, "the second saved asset had no visible demand");
    assert_eq!(h.deletes, [local]);
    assert_eq!(h.tool.draft_book.as_ref().unwrap().summary().local, 2);
}

#[test]
fn arrange_prepare_reuses_a_published_root_without_land_or_another_rez() {
    let (mut h, mut scene, _) = batch_fixture();
    saved_entries(&mut h, 1);
    h.tool.publish_region_draft(&h.world);
    for _ in 0..150 {
        draft_frame(&mut h);
        if !h.tool.draft_publishing() {
            break;
        }
    }
    let item = h.first;
    let root = h.tool.draft_known_root(item).expect("confirmed publication");
    h.tool.object_placer.sources.select(&h.world.inventory, item);
    let births = h.sends;
    h.world.agent.position += Vec3::Z * 1500.;
    for _ in 0..8 {
        auto_preparation_frame(&mut h, &scene);
    }
    assert_eq!(h.tool.arrange_visual_source(&h.world, item).map(|s| s.0), Some(root));
    assert!(h.tool.passive_preview_item(item));
    assert!(h.tool.auto_preview_problem(item).is_none());
    assert!(!h.tool.preparing_previews());
    scene.install_test_arrange_template(item);
    for _ in 0..60 {
        auto_preparation_frame(&mut h, &scene);
    }
    assert_eq!(h.sends, births);
    assert!(h.world.objects.index_of_uuid(&root).is_some());
    assert!(h.deletes.is_empty());
}

#[test]
fn arrange_world_markers_identify_only_saved_local_entries() {
    let (mut h, _, _) = batch_fixture();
    let ids = saved_entries(&mut h, 3);
    let book = h.tool.draft_book.as_mut().unwrap();
    book.begin_publish(ids[1]).unwrap();
    book.begin_publish(ids[2]).unwrap();
    book.confirm_publish(ids[2], Uuid::new_v4()).unwrap();
    let ghost = book.entry(ids[0]).unwrap().clone();
    let local = ghost.position;
    h.tool.set_draft_aims(&h.world, vec![ghost]);
    let mut instances = Vec::new();
    h.tool.arrange_preview_instances(&h.world, &mut instances);
    // An uncertain publication can still have a visual fallback. The white
    // marker is reserved for a committed local-only placement.
    assert_eq!(instances.len(), 3);
    let marked: Vec<_> = instances.iter().filter(|p| p.saved_local).collect();
    let off = h.world.region_offset(h.world.main_region.unwrap()).unwrap();
    assert_eq!(marked.len(), 1);
    assert_eq!(marked[0].position, Vec3::from_array(local) + off);
}

// Hold only the outbound rez. Parcel admission and any earlier UUID cleanup
// continue through the normal path, like a live circuit with a delayed birth.
fn hold_cache_rez(h: &mut Harness, scene: &Scene, settings: &BuildSettings) -> NetCommand {
    for _ in 0..180 {
        h.now += Duration::from_millis(250);
        h.tool.update_placer_receipt(&h.world, h.now);
        h.tool.advance_preparation(&h.world, settings, Some(scene), h.now);
        let pending = h
            .tool
            .out
            .iter()
            .position(|c| matches!(c, NetCommand::Build(BuildCmd::RezInventory(_))));
        let rez = pending.map(|i| h.tool.out.remove(i));
        h.pump(None);
        if let Some(command) = rez {
            return command;
        }
    }
    panic!("No new temporary sample");
}

#[test]
fn arrange_cache_position_refusal_releases_queue_without_ground_rez() {
    let (mut h, mut scene, _) = batch_fixture();
    h.world.agent.position = h.point + Vec3::Z;
    h.tool.use_memory_draft(&h.world);
    let selected = h.tool.object_placer.sources.current_item(&h.world).unwrap();
    let sibling = h.tool.object_placer.sources.next_asset(&h.world.inventory, true).unwrap();
    // This fixture tests an attributable, untagged simulator refusal. Keep
    // exactly one cold birth in flight so the alert can belong to it.
    let parcel = Arc::make_mut(h.world.parcel.as_mut().unwrap());
    parcel.sim_max_prims = parcel.sim_total_prims + UNMEASURED_HEADROOM;
    let settings = BuildSettings::default();
    let alert = "Can't rez object: failed to calculate rez position.";
    h.world.apply(NetEvent::Alert { message: alert.into() });
    let NetCommand::Build(BuildCmd::RezInventory(overhead)) = hold_cache_rez(&mut h, &scene, &settings) else {
        unreachable!()
    };
    assert_eq!(overhead.item.id, selected);
    assert!(overhead.target.is_nil());
    assert_eq!(overhead.ray_start, overhead.ray_end);
    assert!(overhead.ray_end.z >= h.world.agent.position.z + 32.);
    for _ in 0..4 {
        auto_preparation_frame(&mut h, &scene);
    }
    assert!(
        h.tool.auto_preparing_item(selected),
        "a refusal from before this request was reused"
    );
    h.world.apply(NetEvent::Alert { message: alert.into() });
    let next = hold_cache_rez(&mut h, &scene, &settings);
    assert!(
        h.tool
            .auto_preview_problem(selected)
            .is_some_and(|reason| reason == aurora_i18n::tr!("scene-overhead-rez-refused"))
    );
    assert!(matches!(&next, NetCommand::Build(BuildCmd::RezInventory(rez)) if rez.item.id == sibling));
    assert!(h.deletes.is_empty(), "an unidentified object was deleted");
    h.tool.out.push(next);
    h.pump(None);
    let (_, local) = wait_for_auto_sample(&mut h, &scene, sibling);
    scene.install_test_arrange_template(sibling);
    for _ in 0..80 {
        auto_preparation_frame(&mut h, &scene);
    }
    assert_eq!(h.sends, 1, "failed asset resubmitted in the same mode");
    assert_eq!(h.deletes, [local]);
}

#[test]
fn arrange_cache_lost_reply_releases_other_items_and_late_birth_completes_the_original() {
    for late_birth in [false, true] {
        let (mut h, mut scene, _) = batch_fixture();
        h.world.agent.position = h.point + Vec3::Z;
        h.tool.use_memory_draft(&h.world);
        let selected = h.tool.object_placer.sources.current_item(&h.world).unwrap();
        let sibling = h.tool.object_placer.sources.next_asset(&h.world.inventory, true).unwrap();
        let settings = BuildSettings::default();
        let delayed = hold_cache_rez(&mut h, &scene, &settings);
        let sent = h.now;
        let next = hold_cache_rez(&mut h, &scene, &settings);
        assert!(
            h.now.duration_since(sent) < Duration::from_secs(1),
            "cold sibling waited for both timeout windows"
        );
        assert!(matches!(&next, NetCommand::Build(BuildCmd::RezInventory(rez)) if rez.item.id == sibling));
        assert!(
            h.tool.auto_preparing_item(selected),
            "a slow original can still finish in the background"
        );
        assert!(h.tool.auto_preview_problem(selected).is_none());
        // Confirm the sibling immediately while the missing original continues
        // through its normal identity window, then exercise post-timeout cleanup.
        h.tool.out.push(next);
        h.pump(None);
        let (_, sibling_local) = wait_for_auto_sample(&mut h, &scene, sibling);
        while h.now.duration_since(sent) < Duration::from_secs(18) {
            auto_preparation_frame(&mut h, &scene);
        }
        assert!(
            h.tool.auto_preview_problem(selected).is_none(),
            "a still-recoverable birth is not a failure"
        );
        assert!(h.tool.placer_cleanup_pending());
        assert!(
            h.tool
                .preparation
                .trace()
                .iter()
                .any(|(_, line)| line.contains(aurora_i18n::tr!("arrange-cache-late")))
        );
        // A late verified root supplies the missing appearance, then only its
        // own UUID is removed. A permanently absent root never gets rez'd again.
        if late_birth {
            h.tool.out.push(delayed);
            h.pump(None);
            let _ = wait_for_auto_sample(&mut h, &scene, selected);
            scene.install_test_arrange_template(selected);
        }
        for _ in 0..80 {
            auto_preparation_frame(&mut h, &scene);
        }
        assert_eq!(h.tool.auto_preview_problem(selected).is_none(), late_birth);
        assert_eq!(h.deletes.len(), usize::from(late_birth));
        assert!(!h.deletes.contains(&sibling_local));
        assert_eq!(h.sends, 1 + usize::from(late_birth));
    }
}

#[test]
fn scene_builder_slow_cache_keeps_indistinguishable_names_out_of_the_birth_window() {
    let (mut h, scene, _) = batch_fixture();
    let mut row = h.world.inventory.items[&h.second].clone();
    row.name = h.world.inventory.items[&h.first].name.clone();
    h.world.inventory.add_items(vec![row]);
    h.tool.object_placer.sources.refresh(&mut h.world.inventory);
    h.world.agent.position = h.point + Vec3::Z;
    h.tool.use_memory_draft(&h.world);
    let first = hold_cache_rez(&mut h, &scene, &Default::default());
    let sent = h.now;
    let second = hold_cache_rez(&mut h, &scene, &Default::default());
    let (NetCommand::Build(BuildCmd::RezInventory(a)), NetCommand::Build(BuildCmd::RezInventory(b))) = (first, second) else {
        unreachable!()
    };
    assert_ne!(a.item.id, b.item.id);
    assert!(h.now.duration_since(sent) >= REPLY_TIMEOUT * 2);
}

#[test]
fn arrange_cache_old_terrain_preference_does_not_repeat_an_unconfirmed_birth() {
    let (mut h, scene, _) = batch_fixture();
    h.world.agent.position = h.point + Vec3::Z;
    h.tool.use_memory_draft(&h.world);
    let selected = h.tool.object_placer.sources.current_item(&h.world).unwrap();
    h.tool.object_placer.sources.select(&h.world.inventory, selected);
    let dropped = hold_cache_rez(&mut h, &scene, &BuildSettings::default());
    assert!(matches!(dropped, NetCommand::Build(BuildCmd::RezInventory(_))));
    let terrain: BuildSettings = serde_json::from_str(r#"{"arrange_cache_on_surface":true}"#).unwrap();
    for _ in 0..220 {
        h.now += Duration::from_millis(250);
        h.tool.update_placer_receipt(&h.world, h.now);
        h.tool.advance_preparation(&h.world, &terrain, Some(&scene), h.now);
        h.pump(None);
    }
    assert_eq!(h.sends, 0, "changing sampling site duplicated a submitted rez");
    assert_eq!(
        h.tool.auto_preview_problem(selected),
        Some(aurora_i18n::tr!("arrange-cache-birth-unconfirmed"))
    );
}

#[test]
fn scene_builder_existing_copy_does_not_delay_a_cold_pack_sibling() {
    let (mut h, mut scene, _) = batch_fixture();
    h.world.agent.position = h.point + Vec3::Z;
    saved_entries(&mut h, 1);
    h.tool.publish_region_draft(&h.world);
    for _ in 0..150 {
        draft_frame(&mut h);
        if !h.tool.draft_publishing() {
            break;
        }
    }
    let published = h.tool.draft_known_root(h.first).unwrap();
    h.tool.object_placer.sources.select(&h.world.inventory, h.source);
    let initial = h.sends;
    let start = h.now;
    for _ in 0..10 {
        auto_preparation_frame(&mut h, &scene);
        if h.sends > initial {
            break;
        }
    }
    assert!(h.now - start < Duration::from_secs(3));
    assert_eq!(h.sends, initial + 1, "a loaded world copy monopolized the warm queue");
    assert!(h.tool.passive_preview_item(h.first));
    assert!(h.tool.auto_preparing_item(h.second));
    let item = h.second;
    let (_, local) = wait_for_auto_sample(&mut h, &scene, item);
    scene.install_test_arrange_template(h.first);
    scene.install_test_arrange_template(h.second);
    for _ in 0..32 {
        auto_preparation_frame(&mut h, &scene);
    }
    assert_eq!(h.deletes, [local]);
    assert!(h.world.objects.index_of_uuid(&published).is_some());
    assert!(!h.tool.passive_preview_item(h.first));
    let name = &h.world.inventory.items[&h.second].name;
    assert!(
        h.tool
            .preparation
            .trace()
            .iter()
            .any(|(_, line)| line.contains(name) && line.contains(aurora_i18n::tr!("arrange-cache-identifying")))
    );
}

#[test]
fn scene_builder_two_existing_roots_stream_together_without_new_rezzes() {
    let (mut h, mut scene, _) = batch_fixture();
    h.world.agent.position = h.point + Vec3::Z;
    saved_entries(&mut h, 2);
    h.tool.publish_region_draft(&h.world);
    for _ in 0..200 {
        draft_frame(&mut h);
        if !h.tool.draft_publishing() {
            break;
        }
    }
    let births = h.sends;
    let roots = [
        h.tool.draft_known_root(h.first).unwrap(),
        h.tool.draft_known_root(h.second).unwrap(),
    ];
    h.tool.object_placer.sources.select(&h.world.inventory, h.source);
    auto_preparation_frame(&mut h, &scene);
    assert!(h.tool.passive_preview_item(h.first) && h.tool.passive_preview_item(h.second));
    assert_eq!(h.tool.preparing_items().count(), 2);
    scene.install_test_arrange_template(h.first);
    scene.install_test_arrange_template(h.second);
    for _ in 0..40 {
        auto_preparation_frame(&mut h, &scene);
    }
    assert!(h.tool.preparing_items().next().is_none());
    assert_eq!(births, h.sends);
    assert!(roots.iter().all(|id| h.world.objects.index_of_uuid(id).is_some()));
    assert!(h.deletes.is_empty());
}

#[test]
fn scene_builder_unconfirmed_original_stays_stopped_after_browsing_and_reopening() {
    let (mut h, mut scene, _) = batch_fixture();
    h.world.agent.position = h.point + Vec3::Z;
    h.tool.use_memory_draft(&h.world);
    h.tool.object_placer.sources.select(&h.world.inventory, h.first);
    let _lost = hold_cache_rez(&mut h, &scene, &BuildSettings::default());
    for _ in 0..160 {
        auto_preparation_frame(&mut h, &scene);
    }
    assert!(!h.tool.placer_cleanup_pending());
    assert_eq!(
        h.tool.auto_preview_problem(h.first),
        Some(aurora_i18n::tr!("arrange-cache-birth-unconfirmed"))
    );

    scene.install_test_arrange_template(h.second);
    h.tool.object_placer.sources.select(&h.world.inventory, h.source);
    h.tool.object_placer.sources.refresh(&mut h.world.inventory);
    for _ in 0..8 {
        auto_preparation_frame(&mut h, &scene);
    }
    h.tool.object_placer.sources.select(&h.world.inventory, h.first);
    auto_preparation_frame(&mut h, &scene);
    h.tool.open = false;
    auto_preparation_frame(&mut h, &scene);
    h.tool.open = true;
    for _ in 0..160 {
        auto_preparation_frame(&mut h, &scene);
    }
    assert_eq!(h.sends, 0, "browsing or reopening issued a second rez after an ambiguous one");
    assert!(h.deletes.is_empty());
    assert_eq!(
        h.tool.auto_preview_problem(h.first),
        Some(aurora_i18n::tr!("arrange-cache-birth-unconfirmed"))
    );
}

#[test]
fn scene_builder_eight_delayed_cache_originals_share_parcel_capacity() {
    for free in [UNMEASURED_HEADROOM, 8 * UNMEASURED_HEADROOM + 100] {
        let (mut h, mut scene, _) = batch_fixture();
        h.world.agent.position = h.point + Vec3::Z;
        h.tool.use_memory_draft(&h.world);
        let mut items = vec![h.first, h.second];
        for slot in 2..8 {
            let mut row = h.world.inventory.items[&h.first].clone();
            row.id = Uuid::from_u128(600_000 + slot);
            row.name = format!("Mossy rock variant {slot}");
            items.push(row.id);
            let mut link = row.clone();
            link.id = Uuid::from_u128(700_000 + slot);
            link.parent = h.source;
            link.asset_type = 24;
            link.asset_id = row.id;
            h.world.inventory.add_items(vec![row, link]);
        }
        h.tool.object_placer.sources.refresh(&mut h.world.inventory);
        h.tool.object_placer.sources.apply_filter(items.clone());
        let parcel = Arc::make_mut(h.world.parcel.as_mut().unwrap());
        parcel.sim_max_prims = parcel.sim_total_prims + free;
        let started = h.now;
        let mut delayed = Vec::new();
        let mut peak = 0;
        let mut first_appearance = HashMap::new();
        for _ in 0..1200 {
            h.now += Duration::from_millis(100);
            h.tool.advance_preparation(&h.world, &BuildSettings::default(), Some(&scene), h.now);
            for command in std::mem::take(&mut h.tool.out) {
                match &command {
                    NetCommand::Build(BuildCmd::RezInventory(rez)) => {
                        let slot = items.iter().position(|id| *id == rez.item.id).unwrap();
                        delayed.push((h.now + Duration::from_secs(6 + (slot % 4) as u64), command));
                    }
                    _ => h.tool.out.push(command),
                }
            }
            peak = peak.max(delayed.len());
            for (due, command) in std::mem::take(&mut delayed) {
                if due <= h.now {
                    h.tool.out.push(command);
                } else {
                    delayed.push((due, command));
                }
            }
            h.pump(None);
            for (item, ..) in h.tool.prepare_samples() {
                let identified = *first_appearance.entry(item).or_insert(h.now);
                if h.now.duration_since(identified) >= Duration::from_millis(750) && !scene.has_arrange_template(item) {
                    scene.install_test_arrange_template(item);
                }
            }
            if h.deletes.len() == items.len() && !h.tool.preparing_previews() {
                break;
            }
        }
        let elapsed = h.now.duration_since(started).as_secs_f32();
        eprintln!(
            "cache simulator: originals={} free_li={free} peak_unidentified={peak} elapsed={elapsed:.1}s",
            items.len()
        );
        assert_eq!((h.sends, first_appearance.len(), h.deletes.len()), (8, 8, 8));
        assert!(
            items
                .iter()
                .all(|item| scene.has_arrange_template(*item) && h.tool.auto_preview_problem(*item).is_none())
        );
        if free == UNMEASURED_HEADROOM {
            assert_eq!(peak, 1);
        } else {
            assert_eq!(peak, 8);
            assert!(elapsed < 13.);
        }
    }
}

#[test]
fn scene_builder_make_live_preserves_two_delayed_warm_appearances() {
    let (mut h, mut scene, _) = batch_fixture();
    h.world.agent.position = h.point + Vec3::Z;
    let ids = saved_entries(&mut h, 1);
    let first = hold_cache_rez(&mut h, &scene, &Default::default());
    let second = hold_cache_rez(&mut h, &scene, &Default::default());
    h.tool.publish_local_entries(&h.world, &ids);
    // Clicking back into the active source while publishing changes the picker
    // revision, without changing the identity of either already-sent sample.
    h.tool.object_placer.sources.select(&h.world.inventory, h.first);
    // In the field trace the roots were positively identified just after the
    // queue changed. Both appearances must stay available until capture finishes.
    for _ in 0..72 {
        h.now += Duration::from_millis(100);
        h.tool.advance_preparation(&h.world, &Default::default(), Some(&scene), h.now);
        h.tool.advance_draft_publish(&h.world, &Default::default(), Some(&scene), h.now);
        h.pump(None);
    }
    h.tool.out.extend([second, first]);
    h.pump(None);
    let mut identified = HashMap::new();
    for _ in 0..200 {
        h.now += Duration::from_millis(100);
        h.tool.advance_preparation(&h.world, &Default::default(), Some(&scene), h.now);
        h.tool.advance_draft_publish(&h.world, &Default::default(), Some(&scene), h.now);
        h.pump(None);
        for (item, ..) in h.tool.prepare_samples() {
            let at = *identified.entry(item).or_insert(h.now);
            if h.now.duration_since(at) >= Duration::from_millis(900) && !scene.has_arrange_template(item) {
                scene.install_test_arrange_template(item);
            }
        }
        if h.deletes.len() == 2 && h.tool.draft_book.as_ref().unwrap().summary().published == 1 {
            break;
        }
    }
    assert_eq!(h.tool.draft_book.as_ref().unwrap().summary().published, 1);
    assert_eq!((identified.len(), h.deletes.len(), h.sends + h.duplicates), (2, 2, 3));
    for item in [h.first, h.second] {
        assert!(scene.has_arrange_template(item));
        assert!(h.tool.auto_preview_problem(item).is_none());
    }
}

#[test]
fn scene_builder_silent_grass_allows_independent_rock_publication_with_hidden_item_ids() {
    let (mut h, mut scene, _) = batch_fixture();
    h.world.agent.position = h.point + Vec3::Z;
    let ids = saved_entries(&mut h, 1);
    for (id, name) in [(h.first, "Mossy rock"), (h.second, "Short grass")] {
        let mut row = h.world.inventory.items[&id].clone();
        // DemoSim's inventory-rezzed copies report this creator in full properties.
        row.creator = crate::demo::DEMO_LOUP;
        row.name = name.into();
        h.world.inventory.add_items(vec![row]);
    }
    h.tool.object_placer.sources.select(&h.world.inventory, h.second);
    let grass = hold_cache_rez(&mut h, &scene, &Default::default());
    assert!(matches!(&grass, NetCommand::Build(BuildCmd::RezInventory(r)) if r.item.id == h.second));
    h.tool.publish_local_entries(&h.world, &ids);
    let started = h.now;
    for _ in 0..40 {
        h.now += Duration::from_millis(100);
        h.tool.advance_preparation(&h.world, &Default::default(), Some(&scene), h.now);
        h.tool.advance_draft_publish(&h.world, &Default::default(), Some(&scene), h.now);
        h.pump(Some(Uuid::nil()));
        if h.tool.draft_book.as_ref().unwrap().summary().published == 1 {
            break;
        }
    }
    assert_eq!(h.sends, 1, "the independent row should dispatch before the grass replies");
    assert_eq!(
        h.tool.draft_book.as_ref().unwrap().summary().published,
        1,
        "the independent root must complete through the verified hidden-ID fallback"
    );
    assert!(h.deletes.is_empty());
    assert!(h.now.duration_since(started) < REPLY_TIMEOUT);
    assert!(h.tool.prepare_waits_for_identity());
    h.tool.out.push(grass);
    h.pump(Some(Uuid::nil()));
    for _ in 0..50 {
        h.now += Duration::from_millis(100);
        h.tool.advance_preparation(&h.world, &Default::default(), Some(&scene), h.now);
        h.pump(Some(Uuid::nil()));
        if h.tool.prepare_samples().any(|(item, ..)| item == h.second) {
            scene.install_test_arrange_template(h.second);
        }
        if !h.deletes.is_empty() {
            break;
        }
    }
    assert_eq!((h.sends, h.deletes.len()), (2, 1));
    assert!(scene.has_arrange_template(h.second));
    assert!(h.tool.auto_preview_problem(h.second).is_none());
}

#[test]
fn scene_builder_new_source_during_make_live_warms_with_idle_world_selection() {
    let (mut h, mut scene, _) = batch_fixture();
    h.world.agent.position = h.point + Vec3::Z;
    let ids = saved_entries(&mut h, 1);
    h.tool.object_placer.sources.select(&h.world.inventory, h.first);
    h.tool.publish_local_entries(&h.world, &ids);
    assert!(h.tool.draft_publishing());
    h.tool.object_placer.sources.select_inline(&h.world.inventory, h.source);
    h.tool.object_placer.sources.refresh(&mut h.world.inventory);
    h.tool.object_placer.sources.apply_filter(vec![h.first, h.second]);
    h.tool.placement_group.enabled = true;
    for _ in 0..200 {
        h.now += Duration::from_millis(100);
        h.tool.advance_preparation(&h.world, &Default::default(), Some(&scene), h.now);
        h.tool.advance_draft_publish(&h.world, &Default::default(), Some(&scene), h.now);
        h.pump(None);
        if h.tool.prepare_samples().any(|(id, ..)| id == h.second) {
            scene.install_test_arrange_template(h.second);
            break;
        }
    }
    assert!(
        scene.has_arrange_template(h.second),
        "new pack must warm without clearing the selection"
    );
}

#[test]
fn scene_builder_reopened_pack_uses_disk_before_rez_and_only_samples_a_changed_original() {
    use crate::{cache::scene_preview, scene::arrange_preview::recipe};

    let grid = format!("scene-builder-restart-test-{}", Uuid::new_v4());
    let root = std::env::temp_dir().join(&grid);
    // Login normally supplies the same creation timestamps every session.
    let session = || {
        let (mut h, scene, _) = batch_fixture();
        for item in [h.first, h.second] {
            h.world.inventory.items.get_mut(&item).unwrap().created_at = 1234;
        }
        h.world.agent.position = h.point + Vec3::Z;
        h.tool.use_memory_draft(&h.world);
        (h, scene)
    };
    let (mut first, first_scene) = session();
    let originals = [first.first, first.second];
    for item in originals {
        let (root, _) = wait_for_auto_sample(&mut first, &first_scene, item);
        assert!(first.tool.arrange_persistable_sample(item, root));
    }
    first.tool.load_object_measurements(&root, first.world.agent_id, &grid);
    let keys = originals.map(|item| {
        let row = &first.world.inventory.items[&item];
        let key = scene_preview::PreviewKey::new(first.world.agent_id, &grid, row, None).unwrap();
        first.tool.arrange_store_recipe(&first.world, item, recipe::fixture());
        key
    });
    drop((first, first_scene));

    // Recreate the world, tool, and scene. The disk worker is the only route
    // by which either previously sampled original can reach this session.
    for change_second in [false, true] {
        let (mut h, mut scene) = session();
        h.tool.load_object_measurements(&root, h.world.agent_id, &grid);
        h.tool.arrange_sync_recipes(&h.world, h.now);
        if change_second {
            h.world.inventory.items.get_mut(&h.second).unwrap().asset_id = Uuid::new_v4();
        }
        for frame in 0..48 {
            auto_preparation_frame(&mut h, &scene);
            for item in originals {
                if !scene.has_arrange_template(item) && h.tool.arrange_restore_recipe(&h.world, item).is_some() {
                    assert!(!change_second || item != h.second, "old recipe applied to changed inventory item");
                    // The renderer tests exercise assembly; signal its success
                    // here so the simulator scheduler sees the resident template.
                    scene.install_test_arrange_template(item);
                    h.tool.arrange_finished_restore(item);
                }
            }
            if scene.has_arrange_template(h.first)
                && (scene.has_arrange_template(h.second) || h.tool.prepare_samples().any(|(id, ..)| id == h.second))
            {
                break;
            }
            if frame == 0 {
                // Both asynchronous reads are queued by this point. Wait for
                // the same worker to pass them before advancing the fake clock.
                assert!(
                    scene_preview::read(keys[0])
                        .unwrap()
                        .recv_timeout(Duration::from_secs(10))
                        .unwrap()
                        .is_some()
                );
            }
        }
        assert!(scene.has_arrange_template(h.first));
        assert_eq!(scene.has_arrange_template(h.second), !change_second);
        assert_eq!(
            h.sends,
            usize::from(change_second),
            "only the changed original may submit a simulator rez"
        );
        if change_second {
            assert!(h.tool.prepare_samples().any(|(id, ..)| id == h.second));
        } else {
            let item = h.first;
            assert!(h.tool.resize_check_needed(&h.world, &scene, item));
            let settings = BuildSettings::default();
            h.tool.check_draft_resize(&h.world, &settings, &scene, item, h.now);
            h.tool.check_draft_resize(&h.world, &settings, &scene, item, h.now);
            for _ in 0..80 {
                auto_preparation_frame(&mut h, &scene);
                if !h.deletes.is_empty() && !h.tool.preparing_previews() {
                    break;
                }
            }
            assert!(h.tool.object_placer.draft_scalable(&h.world, item), "{}", h.tool.preparation.notice);
            assert!(!h.tool.resize_check_needed(&h.world, &scene, item));
            assert_eq!((h.sends, h.deletes.len()), (1, 1), "one scoped measurement and cleanup");
            let engine = &mut h.tool.object_placer;
            engine.prime_panel_variation(item);
            let original = engine.draft_original_size(&h.world, item).unwrap();
            let previous = engine.panel_transform(Some(item));
            let changed = LayoutTransform {
                scale_percent: 120,
                ..previous
            };
            engine.apply_panel_transform(Some(item), previous, changed);
            engine.variation = None;
            engine.prime_panel_variation(item);
            assert!(same_dimensions(
                engine.panel_transform(Some(item)).dimensions(original),
                original * 1.2
            ));
        }
    }
    for key in keys {
        scene_preview::remove(key);
    }
}

#[test]
fn scene_builder_automatic_resize_checks_do_not_alternate_failed_assets_until_an_explicit_retry() {
    let (mut h, mut scene, _) = batch_fixture();
    h.world.agent.position = h.point + Vec3::Z;
    h.tool.use_memory_draft(&h.world);
    let settings = BuildSettings::default();
    for item in [h.first, h.second] {
        scene.install_test_arrange_template(item);
        h.tool.object_placer.samples.remove(&item);
        assert!(h.tool.resize_check_needed(&h.world, &scene, item));
    }
    // Too little visible space for the bounded overhead sample. Both selected
    // originals fail before a send; the latest error alone cannot guard both.
    scene.draw_distance = 24.;
    for item in [h.first, h.second] {
        h.tool.auto_check_draft_resize(&h.world, &settings, &scene, item, h.now);
        assert!(!h.tool.preparing_previews());
    }
    scene.draw_distance = 256.;
    for _ in 0..3 {
        for item in [h.first, h.second] {
            h.tool.auto_check_draft_resize(&h.world, &settings, &scene, item, h.now);
        }
    }
    assert!(!h.tool.preparing_previews(), "failed automatic checks wait for deliberate retry");
    assert_eq!(h.sends, 0);
    h.tool.check_draft_resize(&h.world, &settings, &scene, h.first, h.now);
    assert!(h.tool.preparing_previews(), "a deliberate scale gesture can retry the original");
}

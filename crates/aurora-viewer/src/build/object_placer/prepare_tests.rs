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
fn scene_builder_cold_cache_waits_for_confirmed_cost_before_overlapping() {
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
    assert_eq!(h.sends, 1, "unknown LI must keep the next temporary sample out of the world");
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
fn arrange_cache_position_refusal_releases_queue_and_terrain_opt_in_retries_failed_item() {
    let (mut h, mut scene, _) = batch_fixture();
    h.world.agent.position = h.point + Vec3::Z;
    h.tool.use_memory_draft(&h.world);
    let selected = h.tool.object_placer.sources.current_item(&h.world).unwrap();
    let sibling = h.tool.object_placer.sources.next_asset(&h.world.inventory, true).unwrap();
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
            .is_some_and(|reason| reason == aurora_i18n::tr!("arrange-overhead-rez-refused"))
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
    let terrain_settings = BuildSettings {
        arrange_cache_on_surface: true,
        ..settings
    };
    let NetCommand::Build(BuildCmd::RezInventory(terrain)) = hold_cache_rez(&mut h, &scene, &terrain_settings) else {
        unreachable!()
    };
    assert_eq!(terrain.item.id, selected);
    assert!(terrain.target.is_nil());
    assert!(h.tool.auto_preview_problem(selected).is_none());
    assert_eq!(terrain.ray_start, h.point + Vec3::Z);
    assert_eq!(terrain.ray_end, h.point - Vec3::Z * 0.5);
    h.tool.out.push(NetCommand::Build(BuildCmd::RezInventory(terrain)));
    h.pump(None);
    let mut terrain_root = None;
    for _ in 0..32 {
        h.now += Duration::from_millis(250);
        h.tool.update_placer_receipt(&h.world, h.now);
        h.tool.advance_preparation(&h.world, &terrain_settings, Some(&scene), h.now);
        h.pump(None);
        if let Some((item, root, ..)) = h.tool.prepare_sample() {
            assert_eq!(item, selected);
            terrain_root = Some(root);
            scene.install_test_arrange_template(item);
        }
    }
    let root = terrain_root.expect("terrain sample matched its inventory item");
    assert!(h.world.objects.index_of_uuid(&root).is_none());
    assert_eq!(h.sends, 2);
    assert_eq!(h.deletes.len(), 2);
    assert!(!h.tool.placer_cleanup_pending());
}

#[test]
fn arrange_cache_lost_reply_releases_other_items_and_late_birth_gets_verified_cleanup() {
    for late_birth in [false, true] {
        let (mut h, scene, _) = batch_fixture();
        h.world.agent.position = h.point + Vec3::Z;
        h.tool.use_memory_draft(&h.world);
        let selected = h.tool.object_placer.sources.current_item(&h.world).unwrap();
        let sibling = h.tool.object_placer.sources.next_asset(&h.world.inventory, true).unwrap();
        let settings = BuildSettings::default();
        let delayed = hold_cache_rez(&mut h, &scene, &settings);
        let sent = h.now;
        let next = hold_cache_rez(&mut h, &scene, &settings);
        assert!(
            h.now.duration_since(sent) < Duration::from_secs(8),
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
        assert_eq!(
            h.tool.auto_preview_problem(selected),
            Some(aurora_i18n::tr!("arrange-cache-birth-unconfirmed"))
        );
        assert!(h.tool.placer_cleanup_pending(), "a late birth is still possible");
        assert_ne!(h.tool.status, aurora_i18n::tr!("placer-retry-on-click"));
        let name = &h.world.inventory.items[&selected].name;
        assert!(
            h.tool
                .preparation
                .trace()
                .iter()
                .any(|(_, line)| line.contains(name) && line.contains(aurora_i18n::tr!("arrange-cache-birth-unconfirmed")))
        );
        // Deliver the new sibling first. Its birth must not be claimed or
        // deleted by the old receipt when the original update then appears.
        if late_birth {
            h.tool.out.push(delayed);
        }
        h.pump(None);
        for _ in 0..16 {
            auto_preparation_frame(&mut h, &scene);
        }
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
fn arrange_cache_changing_site_does_not_repeat_an_unconfirmed_birth() {
    let (mut h, scene, _) = batch_fixture();
    h.world.agent.position = h.point + Vec3::Z;
    h.tool.use_memory_draft(&h.world);
    let selected = h.tool.object_placer.sources.current_item(&h.world).unwrap();
    h.tool.object_placer.sources.select(&h.world.inventory, selected);
    let dropped = hold_cache_rez(&mut h, &scene, &BuildSettings::default());
    assert!(matches!(dropped, NetCommand::Build(BuildCmd::RezInventory(_))));
    let terrain = BuildSettings {
        arrange_cache_on_surface: true,
        ..Default::default()
    };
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

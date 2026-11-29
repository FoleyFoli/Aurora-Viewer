//! One-at-a-time sampling of copyable inventory objects. The offer
//! freezes item IDs; moving the pointer or browsing a different source cannot
//! redirect a live sample. The existing UUID-checked cleanup owns every rez.
use super::*;
use std::collections::VecDeque;

struct Offer {
    agent: Uuid,
    region: RegionHandle,
    selected: Option<Uuid>,
    automatic: bool,
    revision: u64,
    items: VecDeque<Uuid>,
}

struct Run {
    offer: Offer,
    stage: Box<ObjectPlacer>,
    #[cfg(test)]
    total: usize,
    done: usize,
    contact: Vec3,
    support: Option<Uuid>,
    deadline: Instant,
    removed: Option<Uuid>,
    identity_ready: Option<Instant>,
    appearance_ready: Option<Instant>,
    next: Instant,
    interrupted: bool,
}

/// Attempts are remembered within this draft session. Do not send
/// another rez on a timeout: the first copy may still arrive. Explicitly
/// selecting the asset again permits another try.
#[derive(Default)]
struct Automatic {
    scope: Option<(Option<Uuid>, u64)>,
    next_poll: Option<Instant>,
    attempted: HashMap<Uuid, (Uuid, Option<String>)>,
    blocked_floor: Option<(Vec3, Instant, String)>,
    passive: Option<(Uuid, Uuid, Instant)>,
    paused: bool,
}

#[derive(Default)]
pub(in crate::build) struct Preparation {
    offer: Option<Offer>,
    run: Option<Run>,
    cleanup: Option<Receipt>,
    automatic: Automatic,
}

impl BuildTool {
    pub(crate) fn preparing_previews(&self) -> bool {
        self.preparation.run.is_some() || self.preparation.cleanup.is_some()
    }
    #[cfg(test)]
    pub(in crate::build) fn prepare_offer_count(&self) -> Option<usize> {
        self.preparation.offer.as_ref().map(|o| o.items.len())
    }
    #[cfg(test)]
    pub(in crate::build) fn prepare_progress(&self) -> Option<(usize, usize)> {
        self.preparation.run.as_ref().map(|r| (r.done, r.total))
    }
    pub(in crate::build) fn prepare_sample(&self) -> Option<(Uuid, Uuid, Vec3, Quat)> {
        let p = &self.preparation.run.as_ref()?.stage;
        let r = p.receipt.as_ref().filter(|r| !r.cancelled && !r.disputed)?;
        let s = p.samples.get(&r.item)?;
        Some((r.item, r.root?, s.authored_size, s.authored_rotation))
    }
    pub(in crate::build) fn prepare_waits_for_identity(&self) -> bool {
        self.preparation
            .run
            .as_ref()
            .and_then(|r| r.stage.receipt.as_ref())
            .is_some_and(|r| r.root.is_none() && !r.disputed)
    }
    pub(in crate::build) fn prepare_accepts_cost(&self, id: Uuid, tag: u64) -> bool {
        self.preparation.run.as_ref().is_none_or(|r| r.stage.accepts_cost_reply(id, tag))
    }
    #[cfg(test)]
    pub(in crate::build) fn offer_draft_previews(&mut self, world: &World, scene: &Scene) {
        let sources = &self.object_placer.sources;
        let (Some(region), Some(selected)) = (world.main_region, sources.selected) else {
            return;
        };
        if !self.can_prepare(world) || sources.loading {
            return;
        }
        let pack = world.inventory.folders.contains_key(&selected);
        let single = sources.current_item(world).into_iter().collect::<Vec<_>>();
        let candidates = if pack { &sources.candidates } else { &single };
        let items = candidates
            .iter()
            .copied()
            .filter(|id| {
                !scene.has_arrange_template(*id) && crate::app::inventory_drag::placer_cargo(world, *id).is_some_and(|it| it.id == *id)
            })
            .collect();
        self.preparation.offer = Some(Offer {
            agent: world.agent_id,
            region,
            selected: Some(selected),
            automatic: false,
            revision: sources.manual_revision,
            items,
        });
    }
    pub(in crate::build) fn can_prepare(&self, world: &World) -> bool {
        self.open
            && self.tool == Tool::ObjectPlacer
            && self.draft_context_matches(world)
            && !self.unresolved_draft_submission()
            && !self.draft_publishing()
            && !self.placer_cleanup_pending()
            && self.object_placer.next_preview.is_none_or(|until| Instant::now() >= until)
            && self.pending_create.is_none()
            && !self.object_placer.history.busy()
            && !self.arrange_batch_active()
            && !world.rlva.has("showinv")
            && !world.rlva_drops_picks()
            && world.rlva_can_rez(None)
            && world.rlva.camera_texture().is_none()
    }
    fn current_offer(&self, world: &World, offer: &Offer) -> bool {
        self.draft_context_matches(world)
            && !self.unresolved_draft_submission()
            && offer.agent == world.agent_id
            && Some(offer.region) == world.main_region
            && self.open
            && self.tool == Tool::ObjectPlacer
            && self.object_placer.sources.manual_revision == offer.revision
            && self.object_placer.sources.selected == offer.selected
            && (!offer.automatic || (self.local_mode && !self.arrange_sample_busy() && !self.placement_group.enabled))
            && self.object_placer.sources.picker.is_none()
            && !world.rlva.has("showinv")
            && !world.rlva_drops_picks()
            && world.rlva_can_rez(None)
            && world.rlva.camera_texture().is_none()
    }
    #[cfg(test)]
    pub(in crate::build) fn confirm_draft_previews(&mut self, world: &World, scene: &Scene) {
        let Some(offer) = self.preparation.offer.take() else { return };
        if !self.can_prepare(world) || !self.current_offer(world, &offer) || offer.items.is_empty() {
            return;
        }
        self.start_preview_run(world, scene, offer, Instant::now());
    }

    fn start_preview_run(&mut self, world: &World, scene: &Scene, offer: Offer, now: Instant) {
        // Pick a real nearby floor, including a skybox. Never send a ground
        // rez thousands of metres below a flying or seated resident.
        let at = world.agent.position + world.agent.body_rotation() * Vec3::X * 1.5;
        let Some((contact, support)) = scene
            .creation_surface(world, (at + Vec3::Z, Vec3::NEG_Z), 6., &mut Vec::new())
            .filter(|(p, _)| Self::region_at(world, *p).is_some_and(|(r, _)| r == offer.region) && world.rlva_can_place_at(*p))
        else {
            let reason = aurora_i18n::tr!("arrange-prepare-floor").to_owned();
            if offer.automatic {
                self.preparation.automatic.blocked_floor = Some((world.agent.position, now + Duration::from_secs(8), reason.clone()));
            }
            self.draft_session.notice = reason;
            return;
        };
        let support = support.and_then(|i| world.objects.get(i).map(|o| o.full_id));
        #[cfg(test)]
        let total = offer.items.len();
        if let Some(&id) = offer.items.front()
            && let Some(row) = world.inventory.items.get(&id)
        {
            self.preparation.automatic.attempted.insert(id, (row.asset_id, None));
        }
        self.draft_session.notice.clear();
        self.preparation.run = Some(Run {
            offer,
            stage: Box::default(),
            #[cfg(test)]
            total,
            done: 0,
            contact,
            support,
            deadline: now + REPLY_TIMEOUT,
            removed: None,
            identity_ready: None,
            appearance_ready: None,
            next: now,
            interrupted: false,
        });
    }

    fn retire_prepare_sample(&mut self, run: &mut Run, world: &World, now: Instant) {
        let Some(mut receipt) = run.stage.receipt.take() else { return };
        receipt.cancelled = true;
        receipt.next_probe = now;
        run.removed = receipt.root;
        // An unrelated native operation may already own the ordinary receipt.
        // Keep both identities until its cleanup slot becomes free.
        self.preparation.cleanup = Some(receipt);
        self.resume_prepare_cleanup(world, now);
    }
    fn resume_prepare_cleanup(&mut self, world: &World, now: Instant) {
        if self.object_placer.receipt.is_none()
            && let Some(receipt) = self.preparation.cleanup.take()
        {
            self.object_placer.receipt = Some(receipt);
            self.update_placer_receipt(world, now);
        }
    }
    pub(crate) fn cancel_draft_preparation(&mut self, world: &World) {
        if self.preparation.offer.is_some() || self.preparation.run.is_some() {
            self.preparation.automatic.scope = Some((self.object_placer.sources.selected, self.object_placer.sources.manual_revision));
            self.preparation.automatic.paused = true;
        }
        self.preparation.offer = None;
        self.resume_prepare_cleanup(world, Instant::now());
        if let Some(mut run) = self.preparation.run.take() {
            self.retire_prepare_sample(&mut run, world, Instant::now());
            self.draft_session.notice = aurora_i18n::tr!("arrange-prepare-stopped").into();
        }
    }
    pub(in crate::build) fn dispute_prepare_identity(&mut self) {
        if let Some(r) = self.preparation.cleanup.as_mut().filter(|r| r.root.is_none()) {
            r.disputed = true;
        }
        if let Some(run) = self.preparation.run.as_mut() {
            run.interrupted = true;
            if let Some(r) = run.stage.receipt.as_mut().filter(|r| r.root.is_none()) {
                r.disputed = true;
            }
        }
    }

    pub(in crate::build) fn reset_auto_preparation(&mut self) {
        self.preparation.automatic = Automatic::default();
    }

    pub(in crate::build) fn auto_preview_problem(&self, item: Uuid) -> Option<&str> {
        let automatic = &self.preparation.automatic;
        if automatic.paused {
            return Some(aurora_i18n::tr!("arrange-prepare-stopped"));
        }
        automatic
            .blocked_floor
            .as_ref()
            .map(|(_, _, why)| why.as_str())
            .or_else(|| automatic.attempted.get(&item).and_then(|(_, why)| why.as_deref()))
    }

    pub(in crate::build) fn auto_preparing(&self) -> bool {
        self.preparation.run.as_ref().is_some_and(|run| run.offer.automatic)
    }

    pub(in crate::build) fn auto_preparing_item(&self, item: Uuid) -> bool {
        self.preparation
            .run
            .as_ref()
            .is_some_and(|run| run.offer.items.front() == Some(&item))
    }

    pub(in crate::build) fn passive_preview_item(&self, item: Uuid) -> bool {
        self.preparation.run.is_none()
            && self
                .preparation
                .automatic
                .passive
                .is_some_and(|(id, _, until)| id == item && Instant::now() < until)
    }

    fn start_missing_preview(&mut self, world: &World, scene: &Scene, now: Instant) {
        // Only opening Arrange in a live local-draft session may warm assets.
        // Merely entering a region, changing camera, or browsing inventory
        // cannot start a pack-wide series of simulator creations.
        if !self.local_mode || !self.open || self.tool != Tool::ObjectPlacer {
            if self.preparation.automatic.scope.is_some() {
                self.reset_auto_preparation();
            }
            return;
        }
        let sources = &self.object_placer.sources;
        let scope = (sources.selected, sources.manual_revision);
        let automatic = &mut self.preparation.automatic;
        if automatic.scope != Some(scope) {
            // A deliberate new choice can retry that item. Keep failures for
            // other visible entries, so browsing does not rez them again.
            automatic.scope = Some(scope);
            automatic.next_poll = Some(now + Duration::from_millis(160));
            automatic.paused = false;
            automatic.passive = None;
            automatic.blocked_floor = None;
            if let Some(item) = sources.current_item(world) {
                automatic.attempted.remove(&item);
            }
        }
        if automatic.paused || automatic.next_poll.is_some_and(|next| now < next) {
            return;
        }
        automatic.next_poll = Some(now + Duration::from_millis(160));
        if self.preparation.offer.is_some()
            || sources.picker.is_some()
            || sources.loading
            || self.placement_group.enabled
            || self.arrange_sample_busy()
            || !self.draft_context_matches(world)
            || world.rlva.has("showinv")
            || world.rlva_drops_picks()
            || world.rlva.camera_texture().is_some()
        {
            return;
        }
        let Some(region) = world.main_region else { return };
        // The renderer already deduplicates actual draft and gesture IDs.
        // No per-frame traversal of the saved region or the selected pack.
        let item = sources
            .current_item(world)
            .into_iter()
            .chain(scene.arrange_missing_preview_items(world))
            .find(|id| {
                scene.arrange_can_sample(*id)
                    && world.inventory.items.get(id).is_some_and(|row| {
                        self.preparation
                            .automatic
                            .attempted
                            .get(id)
                            .is_none_or(|(asset, _)| *asset != row.asset_id)
                    })
                    && crate::app::inventory_drag::placer_cargo(world, *id).is_some_and(|row| row.id == *id)
            });
        let Some(id) = item else {
            self.preparation.automatic.passive = None;
            return;
        };
        // Capture an already attributed world copy even while flying or on a
        // no-build parcel. Looking for a sampling site is only necessary for rez.
        if self
            .arrange_visual_source(world, id)
            .is_none_or(|(root, _)| world.objects.index_of_uuid(&root).is_none())
        {
            self.restore_loaded_published_reference(world, id);
        }
        if let Some((root, _)) = self.arrange_visual_source(world, id)
            && world.objects.index_of_uuid(&root).is_some()
        {
            let passive = &mut self.preparation.automatic.passive;
            if passive.is_none_or(|(old_item, old_root, _)| (old_item, old_root) != (id, root)) {
                *passive = Some((id, root, now + Duration::from_secs(8)));
            }
            if passive.is_some_and(|(_, _, until)| now < until) {
                return;
            }
        } else {
            self.preparation.automatic.passive = None;
        }
        if !self.can_prepare(world) {
            return;
        }
        let automatic = &mut self.preparation.automatic;
        if let Some((position, recheck, _)) = automatic.blocked_floor.as_ref() {
            if position.distance_squared(world.agent.position) < 1. && now < *recheck {
                return;
            }
            automatic.blocked_floor = None;
        }
        self.start_preview_run(
            world,
            scene,
            Offer {
                agent: world.agent_id,
                region,
                selected: scope.0,
                automatic: true,
                revision: scope.1,
                items: VecDeque::from([id]),
            },
            now,
        );
    }

    fn stop_preview_run(&mut self, run: &mut Run, world: &World, now: Instant, reason: String) {
        if let Some(&id) = run.offer.items.front()
            && let Some((_, problem)) = self.preparation.automatic.attempted.get_mut(&id)
        {
            *problem = Some(reason.clone());
        }
        self.retire_prepare_sample(run, world, now);
        self.draft_session.notice = reason;
    }

    pub(in crate::build) fn advance_preparation(&mut self, world: &World, s: &BuildSettings, scene: Option<&Scene>, now: Instant) {
        self.resume_prepare_cleanup(world, now);
        if self.preparation.offer.as_ref().is_some_and(|o| !self.current_offer(world, o)) {
            self.preparation.offer = None;
        }
        if self.preparation.run.is_none()
            && let Some(scene) = scene
        {
            self.start_missing_preview(world, scene, now);
        }
        let Some(mut run) = self.preparation.run.take() else { return };
        let valid = !run.interrupted
            && self.current_offer(world, &run.offer)
            && scene.is_some()
            && now < run.deadline
            // The publish scheduler waits for the current sample and cleanup.
            // A queued edit must not interrupt the sample that measures its LI.
            && world.rlva_can_place_at(run.contact)
            && s.select_limit()
                .into_iter()
                .chain(world.rlva_select_limit())
                .all(|d| run.contact.distance(world.agent.position) <= d);
        if !valid {
            let reason = if run.offer.automatic
                && !run.interrupted
                && now >= run.deadline
                && let Some(receipt) = run.stage.receipt.as_ref().filter(|r| !r.cancelled && !r.disputed)
            {
                if receipt.root.is_some() {
                    aurora_i18n::tr!("arrange-auto-capture-timeout")
                } else {
                    aurora_i18n::tr!("arrange-auto-rez-timeout")
                }
            } else {
                aurora_i18n::tr!("arrange-prepare-stopped")
            };
            self.stop_preview_run(&mut run, world, now, reason.into());
            return;
        }
        if let Some(root) = run.removed {
            // Releasing a sample is not complete until its world UUID is gone.
            if self.object_placer.receipt.is_some() || world.objects.index_of_uuid(&root).is_some() {
                self.preparation.run = Some(run);
                return;
            }
            run.removed = None;
            run.next = now;
            run.deadline = now + REPLY_TIMEOUT;
            self.object_placer.parcel.invalidate();
        }
        if now < run.next || self.pending_create.is_some() || self.object_placer.history.busy() {
            self.preparation.run = Some(run);
            return;
        }
        let scene = scene.unwrap();
        run.next = now + PROBE_INTERVAL;
        // A different legitimate placement or the eyedropper may have supplied
        // the appearance since confirmation. Skip it without a world command.
        if run.stage.receipt.is_none() {
            while run.offer.items.front().is_some_and(|id| scene.has_arrange_template(*id)) {
                if let Some(id) = run.offer.items.pop_front() {
                    self.preparation.automatic.attempted.remove(&id);
                }
                run.done += 1;
            }
        }
        let Some(id) = run.offer.items.front().copied() else {
            self.draft_session.notice = aurora_i18n::tr!("arrange-prepare-finished", count = run.done).into();
            return;
        };
        if crate::app::inventory_drag::placer_cargo(world, id).is_none() || self.object_placer.receipt.is_some() {
            self.stop_preview_run(&mut run, world, now, aurora_i18n::tr!("arrange-prepare-stopped").into());
            return;
        }
        if run.stage.sources.selected != Some(id) {
            run.stage.select_account(world.agent_id);
            run.stage.sources.select(&world.inventory, id);
            run.stage.max_li = self.object_placer.max_li;
            run.stage.allow_unmeasured = self.object_placer.allow_unmeasured;
            if let Some(s) = self.object_placer.samples.get(&id) {
                run.stage.samples.insert(id, s.clone());
            }
        }
        std::mem::swap(&mut self.object_placer.parcel, &mut run.stage.parcel);
        std::mem::swap(&mut self.object_placer, &mut run.stage);
        let started = self.object_placer.receipt.is_some();
        let mut stop = false;
        let mut reason = None;
        if started {
            self.update_placer_receipt(world, now);
            stop = self.object_placer.receipt.as_ref().is_none_or(|r| r.disputed || r.cancelled)
                || self.object_placer.retry_on_click.is_some();
            if stop
                && run.offer.automatic
                && self.object_placer.receipt.as_ref().is_some_and(|r| {
                    !r.cancelled && !r.disputed && r.root.is_none() && now.saturating_duration_since(r.started) >= REPLY_TIMEOUT
                })
            {
                reason = Some(aurora_i18n::tr!("arrange-auto-rez-timeout").into());
            }
        } else {
            if let Some(cmd) = self.object_placer.parcel.track(world, Some(run.contact), now) {
                self.send(cmd);
            }
            if self.object_placer.parcel.build_right(world, now) == crate::world::land::BuildRight::Denied {
                let message = aurora_i18n::tr!("arrange-auto-denied").to_owned();
                if run.offer.automatic {
                    self.preparation.automatic.attempted.remove(&id);
                    self.preparation.automatic.blocked_floor = Some((world.agent.position, now + Duration::from_secs(30), message.clone()));
                }
                reason = Some(message);
                stop = true;
            } else if self.object_placer.parcel.admission(now).is_some() {
                self.object_placer.parcel.leave_surface();
                let aim = Aim {
                    item: id,
                    root: run.contact,
                    contact: run.contact,
                    normal: Vec3::Z,
                    support: run.support,
                    turn: Quat::IDENTITY,
                    rotation: None,
                    size: ORIGINAL,
                    axes: Default::default(),
                };
                self.object_placer.aim = Some(aim);
                self.request_preview(world, s, aim, run.offer.region, now);
                stop = self.object_placer.receipt.is_none();
                if stop && !self.status.is_empty() {
                    reason = Some(self.status.clone());
                }
                if !stop {
                    run.deadline = now + Duration::from_secs(45);
                }
            }
        }
        std::mem::swap(&mut self.object_placer, &mut run.stage);
        std::mem::swap(&mut self.object_placer.parcel, &mut run.stage.parcel);
        if run
            .stage
            .receipt
            .as_ref()
            .is_some_and(|r| r.root.is_some() && !r.cancelled && !r.disputed)
        {
            run.identity_ready.get_or_insert(now);
        }
        if let Some(receipt) = run.stage.receipt.as_ref()
            && !receipt.cancelled
            && !receipt.disputed
            && receipt.root.is_some_and(|root| scene.arrange_sample_needs_deformation(world, root))
        {
            reason = Some(aurora_i18n::tr!("arrange-auto-rigged").into());
            stop = true;
        }
        if stop {
            let reason = reason.unwrap_or_else(|| aurora_i18n::tr!("arrange-prepare-stopped").into());
            self.stop_preview_run(&mut run, world, now, reason);
            return;
        }
        if let Some(receipt) = run.stage.receipt.as_ref()
            && receipt.root.is_some()
            && scene.has_arrange_template(id)
        {
            // Request cost normally. A slow/missing cost service must not
            // keep an automatically warmed sample on the parcel for 45 s.
            let ready = *run.appearance_ready.get_or_insert_with(|| {
                let identified = run.identity_ready.unwrap_or(now);
                log::info!(
                    "Arrange preview {}: simulator identity {} ms, appearance {} ms",
                    id,
                    identified.saturating_duration_since(receipt.started).as_millis(),
                    now.saturating_duration_since(identified).as_millis()
                );
                now
            });
            if receipt.confirmed_cost.is_none()
                && (!run.offer.automatic || now.saturating_duration_since(ready) < Duration::from_millis(250))
            {
                self.preparation.run = Some(run);
                return;
            }
            run.appearance_ready = None;
            run.identity_ready = None;
            run.stage.remember_draft_scale(world, id);
            if let Some(s) = run.stage.samples.remove(&id) {
                self.object_placer.samples.insert(id, s);
            }
            self.preparation.automatic.attempted.remove(&id);
            self.retire_prepare_sample(&mut run, world, now);
            run.offer.items.pop_front();
            run.done += 1;
            run.deadline = now + REPLY_TIMEOUT;
        }
        self.preparation.run = Some(run);
    }
}

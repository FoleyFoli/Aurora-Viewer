//! Bounded sampling of independently attributable, copyable inventory objects. The offer
//! freezes item IDs; moving the pointer or browsing a different source cannot
//! redirect a live sample. The existing UUID-checked cleanup owns every rez.
use super::*;
use std::collections::VecDeque;

// A no-target RezObject carries its supplied endpoint with BypassRaycast.
// Leave room inside the interest/reach boundary, and never fall back to feet.
// Network work and parcel occupancy stay bounded even on an empty region.
pub(crate) const MAX_CACHE_SAMPLES: usize = 8;
const MAX_CACHE_ATTEMPTS: u8 = 3;

const TARGET_HEIGHT: f32 = 100.;
const MIN_HEIGHT: f32 = 32.;
fn overhead_site(position: Vec3, draw_distance: f32, reach: Option<f32>) -> Option<Vec3> {
    let height = TARGET_HEIGHT
        .min(draw_distance - 8.)
        .min(reach.unwrap_or(f32::INFINITY) - 1.)
        .min(4095. - position.z);
    (position.is_finite() && height >= MIN_HEIGHT).then_some(position + Vec3::Z * height)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose {
    #[cfg(test)]
    Manual,
    Warm,
    PublishMeasure,
    ResizeMeasure,
}

impl Purpose {
    fn measures(self) -> bool {
        matches!(self, Self::PublishMeasure | Self::ResizeMeasure)
    }
}

struct Offer {
    agent: Uuid,
    region: RegionHandle,
    selected: Option<Uuid>,
    purpose: Purpose,
    revision: u64,
    items: VecDeque<Uuid>,
}

impl Offer {
    fn automatic(&self) -> bool {
        self.purpose == Purpose::Warm || self.purpose.measures()
    }
}

struct Run {
    offer: Offer,
    stage: Box<ObjectPlacer>,
    #[cfg(test)]
    total: usize,
    done: usize,
    contact: Vec3,
    queued: Instant,
    admitted: Instant,
    first_update: Option<Instant>,
    shared_quote: bool,
    capacity_wait: Option<Instant>,
    deadline: Instant,
    removed: Option<Uuid>,
    identity_ready: Option<Instant>,
    appearance_ready: Option<Instant>,
    next: Instant,
    interrupted: bool,
}

// Scoped to this live session. Only failures are retained. A waiting entry
// becomes eligible after its old UUID has retired and the backoff has elapsed.
struct FailedSample {
    recorded: Instant,
    asset: Uuid,
    attempts: u8,
    uncertain_origin: Option<(RegionHandle, Uuid, String)>,
    retry_at: Option<Instant>,
    message: String,
}

#[derive(Clone, Copy)]
enum SampleEnd {
    Interrupted,
    Retryable,
    Terminal,
    Unconfirmed,
}

#[derive(Default)]
struct Automatic {
    scope: Option<(Option<Uuid>, u64)>,
    next_poll: Option<Instant>,
    attempted: HashMap<Uuid, FailedSample>,
    blocked_site: Option<(Vec3, Instant, String)>,
    passive: HashMap<Uuid, Passive>,
    paused: bool,
    pack_key: Option<(Option<Uuid>, u64, u64, u64)>,
    pack_queue: VecDeque<Uuid>,
    pack_queued: Option<Instant>,
}

#[derive(Clone, Copy)]
struct Passive {
    root: Uuid,
    progress: usize,
    started: Instant,
    until: Instant,
}

struct Retiring {
    receipt: Receipt,
    reserved: i32,
}

#[derive(Default)]
pub(in crate::build) struct Preparation {
    pub(in crate::build) notice: String,
    offer: Option<Offer>,
    run: Option<Run>,
    streaming: Vec<Run>,
    retiring: Vec<Retiring>,
    cleanup: Option<Receipt>,
    // Timed-out, unconfirmed cache requests keep their own isolated receipt.
    // A distinct original may proceed on the same sufficiently roomy parcel.
    late: Vec<Box<ObjectPlacer>>,
    automatic: Automatic,
    account: Option<(Uuid, Uuid)>,
    measurement_error: Option<(Uuid, String)>,
    pub(in crate::build) resize_error: Option<(Uuid, String)>,
    // A failed active check must not alternate with another selected asset's
    // failure and start fresh sample rezzes on every UI frame.
    resize_attempted: HashMap<Uuid, (Uuid, RegionHandle)>,
    trace: VecDeque<(u64, String)>,
    trace_sequence: u64,
}

impl Preparation {
    fn record(&mut self, world: &World, item: Uuid, stage: &str, elapsed: Duration) {
        let name = world.inventory.items.get(&item).map_or("", |row| row.name.as_str());
        log::info!("Scene Builder preview {item} ({name}): {stage}, {} ms", elapsed.as_millis());
        self.push_trace(format!("{name} · {stage} ({:.1} s)", elapsed.as_secs_f32()));
    }

    pub(super) fn push_trace(&mut self, message: String) {
        self.trace_sequence += 1;
        if self.trace.len() >= 100 {
            self.trace.pop_front();
        }
        self.trace.push_back((
            self.trace_sequence,
            format!("{}  {message}", chrono::Local::now().format("%H:%M:%S")),
        ));
    }

    pub(in crate::build) fn trace(&self) -> &VecDeque<(u64, String)> {
        &self.trace
    }

    pub(in crate::build) fn item_stage(&self, item: Uuid) -> Option<(&'static str, Duration)> {
        let now = Instant::now();
        if let Some(run) = self.runs().find(|r| r.offer.items.front() == Some(&item)) {
            let (stage, since) = match &run.stage.receipt {
                None => match run.capacity_wait {
                    Some(at) => (aurora_i18n::tr!("arrange-cache-capacity"), at),
                    None => (aurora_i18n::tr!("arrange-cache-parcel"), run.admitted),
                },
                Some(r) if r.root.is_none() && r.cache_cleanup_until.is_some() => {
                    (aurora_i18n::tr!("arrange-cache-late"), r.started + REPLY_TIMEOUT)
                }
                Some(r) if r.root.is_none() && !r.queried.is_empty() => {
                    (aurora_i18n::tr!("arrange-cache-candidate"), run.first_update.unwrap_or(r.started))
                }
                Some(r) if r.root.is_none() => (aurora_i18n::tr!("arrange-cache-identifying"), r.started),
                Some(r) => (
                    if run.offer.purpose.measures() {
                        aurora_i18n::tr!("arrange-cache-measuring")
                    } else {
                        aurora_i18n::tr!("arrange-cache-appearance")
                    },
                    run.identity_ready.unwrap_or(r.started),
                ),
            };
            return Some((stage, now.saturating_duration_since(since)));
        }
        self.automatic.passive.get(&item).filter(|p| now < p.until).map(|p| {
            (
                aurora_i18n::tr!("arrange-appearance-streaming"),
                now.saturating_duration_since(p.started),
            )
        })
    }

    fn passive_active(&self, item: Uuid) -> bool {
        self.automatic.passive.get(&item).is_some_and(|p| Instant::now() < p.until)
    }

    fn runs(&self) -> impl Iterator<Item = &Run> {
        self.run.iter().chain(&self.streaming)
    }

    pub(in crate::build) fn cache_root_ids(&self) -> impl Iterator<Item = Uuid> + '_ {
        self.runs()
            .filter_map(|run| run.stage.excluded_root())
            .chain(self.retiring.iter().filter_map(|r| r.receipt.root))
            .chain(self.cleanup.iter().filter_map(|r| r.root))
            .chain(self.late.iter().filter_map(|p| p.excluded_root()))
    }

    fn cleanup_count(&self) -> usize {
        usize::from(self.cleanup.is_some()) + self.retiring.len() + self.late.len()
    }

    // Every submitted cache birth reserves its authored LI, or the normal
    // unmeasured allowance. Keep the reservation through a UUID-checked kill.
    fn sample_reservation(receipt: &Receipt, stage: &ObjectPlacer) -> i32 {
        let cost = receipt.confirmed_cost.or_else(|| {
            let sample = stage.samples.get(&receipt.item)?;
            (sample.fresh_rez && sample.asset == receipt.asset).then(|| sample.quote(sample.authored_size))?
        });
        cost.map_or(UNMEASURED_HEADROOM, |li| i32::try_from(li).unwrap_or(i32::MAX))
    }

    fn reserved_samples(&self) -> impl Iterator<Item = (&Receipt, i32)> {
        self.runs()
            .map(|r| r.stage.as_ref())
            .chain(self.late.iter().map(|s| s.as_ref()))
            .filter_map(|stage| {
                let receipt = stage.receipt.as_ref()?;
                Some((receipt, Self::sample_reservation(receipt, stage)))
            })
            .chain(self.retiring.iter().map(|r| (&r.receipt, r.reserved)))
    }

    // A verified root cannot be claimed by a later receipt. An unidentified
    // root reserves both its inventory UUID and its possible hidden-ID alias.
    // The publication caller uses inventory rez when sharing an unbound sample.
    pub(super) fn cost_for_publish(&self, world: &World, item: Uuid, pool: Option<(RegionHandle, Uuid, i32)>) -> Option<i32> {
        let row = world.inventory.items.get(&item)?;
        if self.cleanup.is_some() || self.runs().any(|run| run.stage.receipt.is_none()) {
            return None;
        }
        self.reserved_samples().try_fold(0i32, |sum, (r, reserve)| {
            let disjoint = r.root.is_some() && r.local_id.is_some()
                || r.root.is_none() && r.item != item && (r.creator != row.creator || r.name != row.name);
            (Some(r.origin_pool) == pool && !r.disputed && disjoint).then(|| sum.checked_add(reserve))?
        })
    }

    pub(in crate::build) fn mark_cache_alert_overlap(&mut self) -> bool {
        let mut overlap = false;
        for r in self
            .run
            .iter_mut()
            .chain(&mut self.streaming)
            .filter_map(|run| run.stage.receipt.as_mut())
            .chain(self.late.iter_mut().filter_map(|stage| stage.receipt.as_mut()))
            .filter(|r| r.root.is_none())
        {
            r.ambiguous_alerts = true;
            overlap = true;
        }
        overlap
    }

    fn room_for_overlap(&self, budget: &ParcelBudget, now: Instant, free: i32, wanted: i32) -> bool {
        let pool = budget.owner_pool(now);
        self.reserved_samples()
            .try_fold(free, |remaining, (r, reserve)| {
                (Some(r.origin_pool) == pool).then(|| remaining.saturating_sub(reserve))
            })
            .is_some_and(|remaining| remaining >= wanted)
    }

    pub(in crate::build) fn preparing_items(&self) -> impl Iterator<Item = Uuid> + '_ {
        self.runs().filter_map(|r| r.offer.items.front().copied()).chain(
            self.automatic
                .passive
                .iter()
                .filter(|(_, p)| Instant::now() < p.until)
                .map(|(&id, _)| id),
        )
    }

    // A late update can arrive after the cleanup window. An alias must then
    // supply the actual inventory item ID, never just the failed row's name.
    pub(super) fn alias_needs_item_id(&self, region: RegionHandle, item: Uuid, creator: Uuid, name: &str) -> bool {
        self.automatic.attempted.iter().any(|(id, failed)| {
            *id != item
                && failed
                    .uncertain_origin
                    .as_ref()
                    .is_some_and(|(h, c, n)| (*h, *c, n.as_str()) == (region, creator, name))
        })
    }

    pub(in crate::build) fn item_problem(&self, item: Uuid) -> Option<&str> {
        self.automatic
            .attempted
            .get(&item)
            .map(|failure| failure.message.as_str())
            .or_else(|| {
                if self.automatic.paused {
                    Some(aurora_i18n::tr!("arrange-prepare-stopped"))
                } else {
                    self.automatic.blocked_site.as_ref().map(|(_, _, why)| why.as_str())
                }
            })
    }

    pub(in crate::build) fn retry_elapsed(&self, item: Uuid) -> Option<Duration> {
        let failure = self.automatic.attempted.get(&item)?;
        failure.retry_at.map(|_| Instant::now().saturating_duration_since(failure.recorded))
    }

    pub(in crate::build) fn retry_pending(&self, item: Uuid) -> bool {
        self.automatic
            .attempted
            .get(&item)
            .is_some_and(|failure| failure.retry_at.is_some())
    }
}

impl BuildTool {
    pub(crate) fn preparing_previews(&self) -> bool {
        self.preparation.runs().next().is_some() || self.preparation.cleanup_count() > 0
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
        self.prepare_samples().next()
    }
    pub(in crate::build) fn prepare_samples(&self) -> impl Iterator<Item = (Uuid, Uuid, Vec3, Quat)> + '_ {
        self.preparation.runs().filter_map(|run| {
            let r = run.stage.receipt.as_ref().filter(|r| !r.cancelled && !r.disputed)?;
            let sample = run.stage.samples.get(&r.item)?;
            Some((r.item, r.root?, sample.authored_size, sample.authored_rotation))
        })
    }
    pub(crate) fn preparing_items(&self) -> impl Iterator<Item = Uuid> + '_ {
        self.preparation.preparing_items()
    }
    pub(in crate::build) fn prepare_waits_for_identity(&self) -> bool {
        self.preparation
            .runs()
            .filter_map(|run| run.stage.receipt.as_ref())
            .chain(self.preparation.late.iter().filter_map(|stage| stage.receipt.as_ref()))
            .any(|r| r.root.is_none() && !r.disputed)
    }
    pub(in crate::build) fn prepare_accepts_cost(&self, id: Uuid, tag: u64) -> bool {
        self.preparation.runs().all(|r| r.stage.accepts_cost_reply(id, tag))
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
            purpose: Purpose::Manual,
            revision: sources.manual_revision,
            items,
        });
    }
    pub(in crate::build) fn can_prepare(&self, world: &World) -> bool {
        !self.draft_publishing() && self.preview_lane_available(world)
    }

    fn preview_lane_available(&self, world: &World) -> bool {
        self.open
            && self.tool == Tool::ObjectPlacer
            && self.draft_context_matches(world)
            && self.preparation.run.is_none()
            && self.preparation.cleanup.is_none()
            && self.object_placer.receipt.is_none()
            && self.object_placer.history.replay_receipt().is_none()
            && self.preparation.streaming.len() + self.preparation.retiring.len() + self.preparation.late.len() < MAX_CACHE_SAMPLES
            && self.object_placer.next_preview.is_none_or(|until| Instant::now() >= until)
            && self.pending_create.is_none()
            && !self.object_placer.history.busy()
            && !self.arrange_batch_active()
            && !world.rlva.has("showinv")
            && !world.rlva_drops_picks()
            && world.rlva_can_rez(None)
            && world.rlva.camera_texture().is_none()
    }
    fn current_offer(&self, world: &World, offer: &Offer, submitted_warm: bool) -> bool {
        self.draft_context_matches(world)
            && offer.agent == world.agent_id
            && Some(offer.region) == world.main_region
            && self.open
            && self.tool == Tool::ObjectPlacer
            && (submitted_warm
                || (self.object_placer.sources.manual_revision == offer.revision && self.object_placer.sources.selected == offer.selected))
            && match offer.purpose {
                Purpose::Warm => {
                    self.local_mode
                        && (submitted_warm
                            || (!self.arrange_sample_busy() && !self.placement_group.active() && !self.placement_group_input.carrying()))
                }
                Purpose::PublishMeasure | Purpose::ResizeMeasure => !self.arrange_sample_busy() && !self.placement_group.active(),
                #[cfg(test)]
                Purpose::Manual => true,
            }
            && (submitted_warm || self.object_placer.sources.picker.is_none())
            && !world.rlva.has("showinv")
            && !world.rlva_drops_picks()
            && world.rlva_can_rez(None)
            && world.rlva.camera_texture().is_none()
    }
    #[cfg(test)]
    pub(in crate::build) fn confirm_draft_previews(&mut self, world: &World, scene: &Scene) {
        let Some(offer) = self.preparation.offer.take() else { return };
        if !self.can_prepare(world) || !self.current_offer(world, &offer, false) || offer.items.is_empty() {
            return;
        }
        self.start_preview_run(world, &BuildSettings::default(), scene, offer, Instant::now());
    }

    pub(super) fn request_publish_measurement(
        &mut self,
        world: &World,
        settings: &BuildSettings,
        scene: &Scene,
        item: Uuid,
        now: Instant,
    ) -> Result<(), String> {
        self.request_source_measurement(world, settings, scene, item, now, Purpose::PublishMeasure)
    }

    pub(in crate::build) fn resize_check_needed(&self, world: &World, scene: &Scene, item: Uuid) -> bool {
        self.local_mode
            && self.draft_context_matches(world)
            && scene.has_arrange_template(item)
            && self.object_placer.draft_scale_class(world, item) == PlacementScale::Waiting
            && crate::app::inventory_drag::placer_cargo(world, item).is_some_and(|row| row.id == item && row.owner == world.agent_id)
    }

    pub(in crate::build) fn auto_check_draft_resize(
        &mut self,
        world: &World,
        settings: &BuildSettings,
        scene: &Scene,
        item: Uuid,
        now: Instant,
    ) {
        let Some(region) = world.main_region else { return };
        let Some(source) = world.inventory.items.get(&item) else { return };
        if self.preparation.resize_attempted.get(&item) == Some(&(source.asset_id, region)) {
            return;
        }
        self.check_draft_resize(world, settings, scene, item, now);
    }

    /// Invoked for the active asset or selection when resize evidence is missing,
    /// and retried after a deliberate viewport scale gesture.
    pub(crate) fn check_draft_resize(&mut self, world: &World, settings: &BuildSettings, scene: &Scene, item: Uuid, now: Instant) {
        if !self.resize_check_needed(world, scene, item) || !self.can_prepare(world) || self.preparing_items().any(|active| active == item)
        {
            return;
        }
        if let Some(source) = world.inventory.items.get(&item)
            && let Some(region) = world.main_region
        {
            self.preparation.resize_attempted.insert(item, (source.asset_id, region));
        }
        self.preparation.resize_error = self
            .request_source_measurement(world, settings, scene, item, now, Purpose::ResizeMeasure)
            .err()
            .map(|error| (item, error));
    }

    fn request_source_measurement(
        &mut self,
        world: &World,
        settings: &BuildSettings,
        scene: &Scene,
        item: Uuid,
        now: Instant,
        purpose: Purpose,
    ) -> Result<(), String> {
        if purpose == Purpose::PublishMeasure && self.preparation.measurement_error.as_ref().is_some_and(|(id, _)| *id == item) {
            return Err(self.preparation.measurement_error.take().unwrap().1);
        }
        let Some(region) = world.main_region else {
            return Err(aurora_i18n::tr!("arrange-prepare-stopped").into());
        };
        if crate::app::inventory_drag::placer_cargo(world, item).is_none_or(|s| s.id != item) {
            return Err(aurora_i18n::tr!("arrange-prepare-stopped").into());
        };
        if let Some(failure) = self
            .preparation
            .automatic
            .attempted
            .get(&item)
            .filter(|f| f.uncertain_origin.is_some())
        {
            return Err(failure.message.clone());
        }
        if (purpose == Purpose::PublishMeasure && !self.queued_publish_uses_item(item))
            || !self.open
            || !self.draft_context_matches(world)
            || self.tool != Tool::ObjectPlacer
            || self.object_placer.sources.picker.is_some()
            || self.placement_group.active()
            || self.arrange_sample_busy()
            || world.rlva.has("showinv")
            || world.rlva_drops_picks()
            || !world.rlva_can_rez(None)
            || world.rlva.camera_texture().is_some()
        {
            return Err(aurora_i18n::tr!("arrange-prepare-stopped").into());
        }
        if !self.preview_lane_available(world) {
            return Ok(());
        }
        let offer = Offer {
            agent: world.agent_id,
            region,
            selected: self.object_placer.sources.selected,
            purpose,
            revision: self.object_placer.sources.manual_revision,
            items: VecDeque::from([item]),
        };
        self.start_preview_run(world, settings, scene, offer, now);
        if self.preparation.run.is_none() {
            return Err(self.preparation.notice.clone());
        }
        Ok(())
    }

    fn start_preview_run(&mut self, world: &World, settings: &BuildSettings, scene: &Scene, offer: Offer, now: Instant) {
        let reach = settings
            .select_limit()
            .into_iter()
            .chain(world.rlva_select_limit())
            .reduce(f32::min);
        let site = overhead_site(world.agent.position, scene.draw_distance, reach);
        let Some(contact) =
            site.filter(|p| Self::region_at(world, *p).is_some_and(|(region, _)| region == offer.region) && world.rlva_can_place_at(*p))
        else {
            let reason = aurora_i18n::tr!("arrange-overhead-unavailable").to_owned();
            self.preparation.automatic.blocked_site = Some((world.agent.position, now + Duration::from_secs(2), reason.clone()));
            self.preparation.notice = reason;
            return;
        };
        if offer
            .items
            .front()
            .is_some_and(|&item| self.publication_sample_conflicts(world, item, contact))
        {
            self.preparation.notice = aurora_i18n::tr!("arrange-cache-conflict").into();
            return;
        }
        #[cfg(test)]
        let total = offer.items.len();
        self.preparation.notice.clear();
        if let Some(&item) = offer.items.front() {
            self.preparation
                .record(world, item, aurora_i18n::tr!("arrange-cache-parcel"), Duration::ZERO);
        }
        self.preparation.run = Some(Run {
            queued: if offer.automatic()
                && offer
                    .items
                    .front()
                    .is_some_and(|id| self.preparation.automatic.pack_queue.front() == Some(id))
            {
                self.preparation.automatic.pack_queued.unwrap_or(now)
            } else {
                now
            },
            offer,
            admitted: now,
            first_update: None,
            shared_quote: false,
            capacity_wait: None,
            stage: Box::default(),
            #[cfg(test)]
            total,
            done: 0,
            contact,
            deadline: now + REPLY_TIMEOUT,
            removed: None,
            identity_ready: None,
            appearance_ready: None,
            next: now,
            interrupted: false,
        });
    }

    fn share_cache_profile(&mut self, item: Uuid, profile: &Sample) {
        let mut updated = profile.clone();
        if let Some(existing) = self.object_placer.samples.get(&item)
            && existing.fresh_rez
            && existing.asset == profile.asset
            && same_dimensions(existing.authored_size, profile.authored_size)
        {
            for (&size, &cost) in &existing.quotes {
                updated.quotes.entry(size).or_insert(cost);
            }
        }
        self.object_placer.samples.insert(item, updated);
    }

    fn retire_prepare_sample(&mut self, run: &mut Run, world: &World, now: Instant) {
        let Some(mut receipt) = run.stage.receipt.take() else { return };
        receipt.cancelled = true;
        receipt.next_probe = now;
        if receipt.root.is_none() {
            // Even a simulator refusal lacks an item or request ID. Give a late
            // creation a chance to identify itself before releasing the lane.
            let grace = if receipt.fresh_rez_refusal(world).is_some() {
                Duration::from_secs(2)
            } else {
                REPLY_TIMEOUT
            };
            receipt.cache_cleanup_until = Some(now + grace);
        }
        if run.offer.purpose == Purpose::Warm && receipt.root.is_none() {
            run.stage.receipt = Some(receipt);
            self.preparation.late.push(std::mem::take(&mut run.stage));
            self.object_placer.parcel.invalidate();
            return;
        }
        if run.offer.automatic() && receipt.root.is_some() {
            let reserved = Preparation::sample_reservation(&receipt, &run.stage);
            self.preparation.retiring.push(Retiring { receipt, reserved });
            return;
        }
        run.removed = receipt.root;
        // An unrelated native operation may already own the ordinary receipt.
        // Keep both identities until its cleanup slot becomes free.
        self.preparation.cleanup = Some(receipt);
        self.resume_prepare_cleanup(world, now);
    }
    // All retiring roots have a verified UUID and local ID. Use the normal
    // DeRez ownership and permission checks without lending an unrelated
    // Place gesture's receipt, pointer state, retry state or status to cleanup.
    fn keep_retiring_sample(&mut self, receipt: &mut Receipt, world: &World, now: Instant) -> bool {
        let (Some(root), Some(local)) = (receipt.root, receipt.local_id) else {
            return false;
        };
        if receipt.agent != world.agent_id {
            return false;
        }
        if !world.regions.contains_key(&receipt.handle) {
            self.props.remove(&root);
            self.object_placer.deferred.push(DeferredRemoval {
                root,
                region: receipt.handle,
                local,
                sent: None,
            });
            self.object_placer.parcel.invalidate();
            log::debug!(
                "Scene Builder cache cleanup {}: deferring {root} until its circuit returns",
                receipt.item
            );
            return false;
        }
        let Some(index) = Self::preview_index(world, receipt) else {
            if let Some(at) = receipt.removal_sent {
                self.preparation.record(
                    world,
                    receipt.item,
                    aurora_i18n::tr!("arrange-cache-removed"),
                    now.saturating_duration_since(at),
                );
            }
            self.object_placer.parcel.invalidate();
            if let Some(at) = receipt.removal_sent {
                log::info!(
                    "Scene Builder cache cleanup {}: {root} left the world {} ms after removal request",
                    receipt.item,
                    now.saturating_duration_since(at).as_millis()
                );
            }
            return false;
        };
        if now < receipt.next_probe
            || receipt
                .removal_sent
                .is_some_and(|at| now.saturating_duration_since(at) < REPLY_TIMEOUT)
        {
            return true;
        }
        receipt.next_probe = now + PROBE_INTERVAL;
        match self.remove_placer_root(world, index, root, receipt.agent) {
            Removal::Sent => receipt.removal_sent = Some(now),
            Removal::Querying | Removal::Restricted => receipt.next_probe = now + Duration::from_secs(1),
            Removal::Foreign => {
                log::debug!(
                    "Scene Builder cache cleanup {}: released {root} after its ownership changed",
                    receipt.item
                );
                return false;
            }
        }
        true
    }

    fn resume_prepare_cleanup(&mut self, world: &World, now: Instant) {
        let mut late = std::mem::take(&mut self.preparation.late);
        late.retain_mut(|stage| {
            let status = std::mem::take(&mut self.status);
            std::mem::swap(&mut self.object_placer, stage);
            self.update_placer_receipt(world, now);
            std::mem::swap(&mut self.object_placer, stage);
            self.status = status;
            self.object_placer.deferred.append(&mut stage.deferred);
            if stage.receipt.as_ref().is_some_and(|r| r.root.is_some()) {
                let r = stage.receipt.as_ref().unwrap();
                if self.preparation.automatic.attempted.get(&r.item).is_some_and(|failure| {
                    failure.asset == r.asset && failure.uncertain_origin.as_ref().is_some_and(|(h, _, _)| *h == r.handle)
                }) {
                    self.preparation.automatic.attempted.remove(&r.item);
                }
                // Full properties, unique provenance and matching contact are
                // now known. The standard UUID-checked removal owns this root.
                let reserved = Preparation::sample_reservation(r, stage);
                self.preparation.retiring.push(Retiring {
                    receipt: stage.receipt.take().unwrap(),
                    reserved,
                });
            }
            stage.receipt.is_some()
        });
        self.preparation.late = late;
        let mut retiring = std::mem::take(&mut self.preparation.retiring);
        retiring.retain_mut(|r| self.keep_retiring_sample(&mut r.receipt, world, now));
        self.preparation.retiring = retiring;
        if self.object_placer.receipt.is_none()
            && let Some(receipt) = self.preparation.cleanup.take()
        {
            self.object_placer.receipt = Some(receipt);
            self.update_placer_receipt(world, now);
        }
    }
    pub(crate) fn cancel_draft_preparation(&mut self, world: &World) {
        if self.preparation.offer.is_some()
            || !self.preparation.automatic.passive.is_empty()
            || self.preparing_previews()
            || self
                .preparation
                .automatic
                .attempted
                .values()
                .any(|failure| failure.retry_at.is_some())
        {
            self.preparation.automatic.scope = Some((self.object_placer.sources.selected, self.object_placer.sources.manual_revision));
            self.preparation.automatic.paused = true;
        }
        self.preparation.offer = None;
        self.preparation.automatic.passive.clear();
        self.resume_prepare_cleanup(world, Instant::now());
        let mut runs = std::mem::take(&mut self.preparation.streaming);
        runs.extend(self.preparation.run.take());
        for mut run in runs {
            self.stop_preview_run(
                &mut run,
                world,
                Instant::now(),
                SampleEnd::Interrupted,
                aurora_i18n::tr!("arrange-prepare-stopped").into(),
            );
        }
        self.resume_prepare_cleanup(world, Instant::now());
    }
    pub(in crate::build) fn dispute_prepare_identity(&mut self) {
        for r in self
            .preparation
            .late
            .iter_mut()
            .filter_map(|stage| stage.receipt.as_mut())
            .chain(self.preparation.streaming.iter_mut().filter_map(|run| run.stage.receipt.as_mut()))
        {
            if r.root.is_none() {
                r.disputed = true;
            }
        }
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
        // A panel, region or source switch cannot prove that a submitted rez
        // failed. Keep that original blocked until this viewer session ends.
        let mut uncertain = std::mem::take(&mut self.preparation.automatic.attempted);
        uncertain.retain(|_, failure| failure.uncertain_origin.is_some());
        self.preparation.automatic = Automatic {
            attempted: uncertain,
            ..Default::default()
        };
    }

    #[cfg(test)]
    pub(in crate::build) fn auto_preview_problem(&self, item: Uuid) -> Option<&str> {
        self.preparation.item_problem(item)
    }

    pub(in crate::build) fn auto_preparing(&self) -> bool {
        self.preparation.runs().any(|run| run.offer.automatic()) || !self.preparation.retiring.is_empty()
    }

    #[cfg(test)]
    pub(in crate::build) fn auto_preparing_item(&self, item: Uuid) -> bool {
        self.preparation.runs().any(|run| run.offer.items.front() == Some(&item))
    }

    pub(in crate::build) fn passive_preview_item(&self, item: Uuid) -> bool {
        self.preparation.passive_active(item)
    }

    fn start_missing_preview(&mut self, world: &World, settings: &BuildSettings, scene: &Scene, now: Instant) {
        // Only opening Arrange in a live local-draft session may warm assets.
        // Merely entering a region, changing camera, or browsing inventory
        // cannot start a pack-wide series of simulator creations.
        if !self.local_mode || !self.open || self.tool != Tool::ObjectPlacer {
            if self.preparation.automatic.scope.is_some() {
                self.reset_auto_preparation();
            }
            return;
        }
        self.arrange_sync_recipes(world, now);
        let sources = &self.object_placer.sources;
        let scope = (sources.selected, sources.manual_revision);
        let automatic = &mut self.preparation.automatic;
        if automatic.scope != Some(scope) {
            // A deliberate new choice can retry that item. Keep failures for
            // other visible entries, so browsing does not rez them again.
            automatic.scope = Some(scope);
            automatic.next_poll = None;
            automatic.paused = false;
            automatic.passive.clear();
            automatic.blocked_site = None;
            if let Some(item) = scope
                .0
                .and_then(|row| super::super::object_placer_source::object(&world.inventory, row))
                && !automatic
                    .attempted
                    .get(&item)
                    .is_some_and(|failure| failure.uncertain_origin.is_some())
            {
                automatic.attempted.remove(&item);
            }
        }
        // Build the selected pack queue on selection or eligibility changes only.
        // Each sibling is visited once; a pack larger than the resident budget
        // never evicts and physically re-rezzes itself in a loop.
        let pack_key = (
            sources.selected,
            sources.manual_revision,
            sources.filter_revision,
            world.inventory.items.revision(),
        );
        if automatic.pack_key != Some(pack_key) {
            automatic.pack_key = Some(pack_key);
            automatic.pack_queue.clear();
            automatic.pack_queued = Some(now);
            if !sources.inline_pool().is_empty()
                || sources.selected.is_some_and(|row| {
                    row != world.inventory.root && super::super::object_placer_source::selectable_folder(&world.inventory, row)
                })
            {
                automatic.pack_queue.extend(sources.warm_candidates());
            }
        }
        // Remember pack changes even during Make Live. Its active jobs keep
        // admission priority, then the most recently selected pool wakes.
        if self.draft_publishing() {
            return;
        }
        if self.preparation.automatic.paused || self.preparation.automatic.next_poll.is_some_and(|next| now < next) {
            return;
        }
        self.preparation.automatic.next_poll = Some(now + Duration::from_millis(160));
        if self.preparation.offer.is_some()
            || sources.picker.is_some()
            || sources.loading
            || self.placement_group.active()
            || self.placement_group_input.carrying()
            || self.arrange_sample_busy()
            || !self.draft_context_matches(world)
            || world.rlva.has("showinv")
            || world.rlva_drops_picks()
            || world.rlva.camera_texture().is_some()
        {
            return;
        }
        let Some(region) = world.main_region else { return };
        let automatic = &mut self.preparation.automatic;
        // Refresh each already-attributed world copy independently. Streaming one
        // linkset must not hold the next pack original out of the simulator.
        let mut completed = Vec::new();
        automatic.passive.retain(|item, p| {
            if scene.has_arrange_template(*item) {
                completed.push((*item, now.saturating_duration_since(p.started)));
                return false;
            }
            if !scene.arrange_can_sample(*item) || world.objects.index_of_uuid(&p.root).is_none() {
                return false;
            }
            let progress = scene.arrange_capture_progress(*item);
            if progress > p.progress {
                p.progress = progress;
                p.until = now + Duration::from_secs(3);
            }
            true
        });
        for (id, elapsed) in completed {
            self.preparation.record(world, id, aurora_i18n::tr!("arrange-cache-ready"), elapsed);
        }
        let mut skipped = Vec::new();
        // Probe only a bounded set of candidates per poll, even for large packs.
        for _ in 0..=MAX_CACHE_SAMPLES {
            let Some(id) = self.next_missing_original(world, scene, now, &skipped) else {
                break;
            };
            skipped.push(id);
            if self.wait_for_arrange_restore(world, id, now) {
                continue;
            }
            if self.offer_existing_preview(world, scene, id, now) {
                continue;
            }
            if !self.can_prepare(world) {
                continue;
            }
            let automatic = &mut self.preparation.automatic;
            if let Some((position, recheck, _)) = automatic.blocked_site.as_ref() {
                if position.distance_squared(world.agent.position) < 1. && now < *recheck {
                    continue;
                }
                automatic.blocked_site = None;
            }
            automatic.passive.remove(&id);
            self.start_preview_run(
                world,
                settings,
                scene,
                Offer {
                    agent: world.agent_id,
                    region,
                    selected: scope.0,
                    purpose: Purpose::Warm,
                    revision: scope.1,
                    items: VecDeque::from([id]),
                },
                now,
            );
            if self.preparation.run.is_some() {
                break;
            }
        }
    }

    // Match bind_preview's two provenance paths. A hidden inventory UUID is
    // attributable only by non-empty creator/name; never race two aliases.
    fn distinct_cache_source<'a>(mut receipts: impl Iterator<Item = &'a Receipt>, world: &World, id: Uuid) -> bool {
        let Some(row) = world.inventory.items.get(&id) else { return false };
        receipts.all(|r| r.item != id && (r.name != row.name || r.creator != row.creator))
    }

    fn next_missing_original(&mut self, world: &World, scene: &Scene, now: Instant, skipped: &[Uuid]) -> Option<Uuid> {
        let sources = &self.object_placer.sources;
        let late = self.preparation.late.iter().filter_map(|p| p.receipt.as_ref()).chain(
            self.preparation
                .streaming
                .iter()
                .filter_map(|run| run.stage.receipt.as_ref())
                .filter(|r| r.root.is_none()),
        );
        let automatic = &mut self.preparation.automatic;
        let attempted = &automatic.attempted;
        let active = self.preparation.run.iter().chain(&self.preparation.streaming);
        let available = |id: &Uuid| {
            !active.clone().any(|r| r.offer.items.front() == Some(id))
                && !self.preparation.retiring.iter().any(|r| r.receipt.item == *id)
                && scene.arrange_can_sample(*id)
                && crate::app::inventory_drag::placer_cargo(world, *id).is_some_and(|row| row.id == *id)
        };
        let failed = |id: &Uuid| {
            attempted.get(id).is_some_and(|failure| {
                failure.uncertain_origin.is_some() || world.inventory.items.get(id).is_some_and(|row| row.asset_id == failure.asset)
            })
        };
        let first_pass = |id: &Uuid| available(id) && !failed(id);
        let next = |id: &Uuid| {
            !skipped.contains(id)
                && automatic.passive.get(id).is_none_or(|p| now >= p.until)
                && Self::distinct_cache_source(late.clone(), world, *id)
        };
        let selected = sources.current_item(world);
        if let Some(id) = selected
            .into_iter()
            .chain(scene.arrange_missing_preview_items(world))
            .find(|id| next(id) && first_pass(id))
        {
            return Some(id);
        }
        let pack_room = || scene.arrange_pack_has_room(sources);
        if !automatic.pack_queue.is_empty() && pack_room() {
            // Keep passively streaming originals in the one-shot pack queue until
            // resident, or until their stalled capture can use a temporary sample.
            for _ in 0..automatic.pack_queue.len() {
                let id = *automatic.pack_queue.front()?;
                // In-flight samples, cleanup and resident-budget pressure can
                // clear on the same selection. Preserve their place in the pool.
                // Retryable failures have their own timed queue below.
                if scene.has_arrange_template(id) || failed(&id) || !sources.pack_contains_original(&id) {
                    automatic.pack_queue.pop_front();
                } else if next(&id) && available(&id) {
                    return Some(id);
                } else {
                    automatic.pack_queue.rotate_left(1);
                }
            }
        }
        attempted
            .iter()
            .filter_map(|(id, f)| Some((f.retry_at?, *id)))
            .filter(|(at, id)| {
                *at <= now
                    && next(id)
                    && available(id)
                    && (selected == Some(*id)
                        || scene.arrange_missing_preview_items(world).any(|missing| missing == *id)
                        || sources.pack_contains_original(id) && pack_room())
            })
            .min()
            .map(|(_, id)| id)
    }

    fn offer_existing_preview(&mut self, world: &World, scene: &Scene, item: Uuid, now: Instant) -> bool {
        if self
            .arrange_visual_source(world, item)
            .is_none_or(|(root, _)| world.objects.index_of_uuid(&root).is_none())
        {
            self.restore_loaded_published_reference(world, item);
        }
        let Some((root, _)) = self
            .arrange_visual_source(world, item)
            .filter(|(root, _)| world.objects.index_of_uuid(root).is_some())
        else {
            return false;
        };
        if let Some(reason) = scene.arrange_sample_problem(world, root) {
            self.preparation.automatic.attempted.insert(
                item,
                FailedSample {
                    recorded: now,
                    asset: world.inventory.items[&item].asset_id,
                    attempts: 1,
                    uncertain_origin: None,
                    retry_at: None,
                    message: reason.into(),
                },
            );
            self.preparation.automatic.passive.remove(&item);
            self.preparation.record(world, item, reason, Duration::ZERO);
            return true;
        }
        let passive = &mut self.preparation.automatic.passive;
        if let Some(p) = passive.get(&item).filter(|p| p.root == root) {
            return now < p.until;
        }
        if passive.len() < MAX_CACHE_SAMPLES || passive.contains_key(&item) {
            passive.insert(
                item,
                Passive {
                    root,
                    progress: scene.arrange_capture_progress(item),
                    started: now,
                    until: now + Duration::from_secs(3),
                },
            );
            self.preparation
                .record(world, item, aurora_i18n::tr!("arrange-appearance-streaming"), Duration::ZERO);
        }
        true
    }

    fn stop_preview_run(&mut self, run: &mut Run, world: &World, now: Instant, mut end: SampleEnd, mut reason: String) {
        if matches!(end, SampleEnd::Interrupted) && run.stage.receipt.as_ref().is_some_and(|receipt| receipt.root.is_none()) {
            end = SampleEnd::Unconfirmed;
            reason = aurora_i18n::tr!("arrange-cache-birth-unconfirmed").into();
        }
        if run.offer.purpose == Purpose::ResizeMeasure
            && let Some(&item) = run.offer.items.front()
        {
            self.preparation.resize_error = Some((item, reason.clone()));
        }
        if run.offer.purpose == Purpose::PublishMeasure
            && let Some(&item) = run.offer.items.front()
            && self.queued_publish_uses_item(item)
        {
            self.preparation.measurement_error = Some((item, reason.clone()));
        }
        if run.offer.automatic()
            && run.offer.agent == world.agent_id
            && (!run.offer.purpose.measures() || matches!(end, SampleEnd::Unconfirmed))
            && !matches!(end, SampleEnd::Interrupted)
            && let Some(&id) = run.offer.items.front()
            && let Some(row) = world.inventory.items.get(&id)
        {
            // The source might have been replaced while the old sample streamed.
            // A failure of that old revision cannot blacklist its replacement.
            let asset = run.stage.receipt.as_ref().map_or(row.asset_id, |receipt| receipt.asset);
            let previous = self.preparation.automatic.attempted.get(&id).filter(|old| old.asset == asset);
            let attempts = previous.map_or(1, |old| old.attempts.saturating_add(1));
            let retry_at = (matches!(end, SampleEnd::Retryable) && attempts < MAX_CACHE_ATTEMPTS)
                .then(|| now + Duration::from_secs(if attempts == 1 { 2 } else { 6 }));
            log::info!(
                "Scene Builder preview {id}: attempt {attempts}/{MAX_CACHE_ATTEMPTS}, {}, {reason}",
                if retry_at.is_some() { "queued retry" } else { "stopped" }
            );
            if matches!(end, SampleEnd::Retryable) {
                reason = if retry_at.is_some() {
                    aurora_i18n::tr!(
                        "arrange-cache-retrying",
                        next = attempts + 1,
                        total = MAX_CACHE_ATTEMPTS,
                        reason = reason.as_str()
                    )
                } else {
                    aurora_i18n::tr!("arrange-cache-exhausted", total = attempts, reason = reason.as_str())
                }
                .to_string();
            }
            self.preparation.automatic.attempted.insert(
                id,
                FailedSample {
                    recorded: now,
                    asset,
                    attempts,
                    uncertain_origin: matches!(end, SampleEnd::Unconfirmed).then(|| {
                        let (creator, name) = run
                            .stage
                            .receipt
                            .as_ref()
                            .map_or((row.creator, row.name.clone()), |r| (r.creator, r.name.clone()));
                        (run.offer.region, creator, name)
                    }),
                    retry_at,
                    message: reason.clone(),
                },
            );
        }
        if let Some(&item) = run.offer.items.front() {
            if let Some(receipt) = run.stage.receipt.as_ref().filter(|r| r.root.is_none()) {
                let full = receipt
                    .queried
                    .iter()
                    .filter(|id| self.props.get(id).is_some_and(|p| p.full))
                    .count();
                log::info!(
                    "Scene Builder preview {item}: {} unresolved candidate(s), {full} with full properties, disputed {}",
                    receipt.queried.len(),
                    receipt.disputed
                );
            }
            self.preparation
                .record(world, item, &reason, now.saturating_duration_since(run.admitted));
        }
        self.retire_prepare_sample(run, world, now);
        self.preparation.automatic.next_poll = None;
        self.preparation.notice = reason;
    }

    pub(in crate::build) fn advance_preparation(&mut self, world: &World, s: &BuildSettings, scene: Option<&Scene>, now: Instant) {
        let account = (world.agent_id, world.inventory.root);
        if !account.0.is_nil() && !account.1.is_nil() && self.preparation.account != Some(account) {
            self.preparation.account = Some(account);
            self.preparation.automatic = Automatic::default();
            self.preparation.measurement_error = None;
            self.preparation.resize_error = None;
            self.preparation.resize_attempted.clear();
            self.preparation.trace.clear();
        }
        self.resume_prepare_cleanup(world, now);
        if self
            .preparation
            .offer
            .as_ref()
            .is_some_and(|o| !self.current_offer(world, o, false))
        {
            self.preparation.offer = None;
        }
        if let Some(scene) = scene {
            self.start_missing_preview(world, s, scene, now);
        }
        // Every parked receipt is polled, including a slow original whose
        // distinct siblings can be attributed by their own provenance.
        for _ in 0..self.preparation.streaming.len() {
            let run = self.preparation.streaming.remove(0);
            if let Some(run) = self.advance_cache_run(run, world, s, scene, now) {
                self.preparation.streaming.push(run);
            }
        }
        if let Some(run) = self.preparation.run.take()
            && let Some(run) = self.advance_cache_run(run, world, s, scene, now)
        {
            if run.offer.automatic()
                && run
                    .stage
                    .receipt
                    .as_ref()
                    .is_some_and(|r| !r.cancelled && !r.disputed && (r.root.is_some() || run.offer.purpose == Purpose::Warm))
            {
                self.preparation.streaming.push(run);
                // A slow matching signature remains reserved until reconciliation.
                self.preparation.automatic.next_poll = None;
            } else {
                self.preparation.run = Some(run);
            }
        }
        if !self.preparation.retiring.is_empty() {
            self.resume_prepare_cleanup(world, now);
        }
    }

    fn advance_cache_run(&mut self, mut run: Run, world: &World, s: &BuildSettings, scene: Option<&Scene>, now: Instant) -> Option<Run> {
        if self.draft_publishing()
            && run.offer.automatic()
            && run.offer.purpose != Purpose::PublishMeasure
            && run.stage.receipt.is_none()
            && run.removed.is_none()
        {
            // An unsent warmup has no simulator work to reconcile.
            self.preparation.automatic.pack_key = None;
            return None;
        }
        let submitted_warm = run.offer.purpose == Purpose::Warm && run.stage.receipt.is_some();
        let current = self.current_offer(world, &run.offer, submitted_warm);
        let valid = !run.interrupted
            && (run.offer.purpose != Purpose::PublishMeasure || run.offer.items.front().is_some_and(|id| self.queued_publish_uses_item(*id)))
            && current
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
            let (end, reason) = if run
                .stage
                .receipt
                .as_ref()
                .is_some_and(|receipt| receipt.root.is_none() && receipt.disputed)
            {
                (SampleEnd::Unconfirmed, aurora_i18n::tr!("arrange-cache-birth-unconfirmed"))
            } else if run.offer.automatic() && !run.interrupted && now >= run.deadline && current {
                match &run.stage.receipt {
                    None => (SampleEnd::Retryable, aurora_i18n::tr!("arrange-cache-preflight-timeout")),
                    Some(r) if r.root.is_some() && !r.disputed && !r.cancelled => {
                        (SampleEnd::Retryable, aurora_i18n::tr!("arrange-cache-appearance-incomplete"))
                    }
                    _ => (SampleEnd::Unconfirmed, aurora_i18n::tr!("arrange-cache-birth-unconfirmed")),
                }
            } else {
                (SampleEnd::Interrupted, aurora_i18n::tr!("arrange-prepare-stopped"))
            };
            self.stop_preview_run(&mut run, world, now, end, reason.into());
            return None;
        }
        if let Some(root) = run.removed {
            // Releasing a sample is not complete until its world UUID is gone.
            if self.object_placer.receipt.is_some() || world.objects.index_of_uuid(&root).is_some() {
                return Some(run);
            }
            run.removed = None;
            // A manual multi-item offer serializes through the previous UUID's
            // removal. Charge that wait to the next item's time in the queue.
            run.admitted = now;
            run.first_update = None;
            run.capacity_wait = None;
            run.shared_quote = false;
            run.next = now;
            run.deadline = now + REPLY_TIMEOUT;
            self.object_placer.parcel.invalidate();
        }
        if now < run.next || self.pending_create.is_some() || self.object_placer.history.busy() {
            return Some(run);
        }
        let scene = scene.unwrap();
        run.next = now + Duration::from_millis(40);
        // A different legitimate placement or the eyedropper may have supplied
        // the appearance since confirmation. Skip it without a world command.
        if !run.offer.purpose.measures() && run.stage.receipt.is_none() {
            while run.offer.items.front().is_some_and(|id| scene.has_arrange_template(*id)) {
                if let Some(id) = run.offer.items.pop_front() {
                    self.preparation.automatic.attempted.remove(&id);
                }
                run.done += 1;
            }
        }
        let Some(id) = run.offer.items.front().copied() else {
            self.preparation.notice = aurora_i18n::tr!("arrange-prepare-finished", count = run.done);
            return None;
        };
        if run.stage.receipt.is_none() && self.publication_sample_conflicts(world, id, run.contact) {
            if run.offer.purpose == Purpose::ResizeMeasure {
                self.preparation.resize_error = Some((id, aurora_i18n::tr!("arrange-cache-conflict").into()));
            } else if run.offer.purpose == Purpose::PublishMeasure {
                self.preparation.measurement_error = Some((id, aurora_i18n::tr!("arrange-cache-conflict").into()));
            }
            return None;
        }
        if crate::app::inventory_drag::placer_cargo(world, id).is_none()
            || (run.stage.receipt.is_none() && self.object_placer.receipt.is_some())
        {
            self.stop_preview_run(
                &mut run,
                world,
                now,
                SampleEnd::Interrupted,
                aurora_i18n::tr!("arrange-prepare-stopped").into(),
            );
            return None;
        }
        if run.stage.sources.selected != Some(id) {
            run.stage.select_account(world.agent_id);
            run.stage.sources.select(&world.inventory, id);
            let policy = if run.offer.purpose == Purpose::PublishMeasure {
                self.queued_measurement_policy(id)
            } else {
                None
            };
            (run.stage.max_li, run.stage.allow_unmeasured) =
                policy.unwrap_or((self.object_placer.max_li, self.object_placer.allow_unmeasured));
            if let Some(s) = self.object_placer.samples.get(&id) {
                run.stage.samples.insert(id, s.clone());
            }
        }
        // Admission for a new sample uses the foreground's complete quote
        // table when reserving other, unreconciled publication rows.
        let orphan_reserve = if run.stage.receipt.is_none() {
            if let Some(cmd) = self.object_placer.parcel.track(world, Some(run.contact), now) {
                self.send(cmd);
            }
            self.unresolved_publication_cost(world, self.object_placer.parcel.owner_pool(now))
        } else {
            0
        };
        std::mem::swap(&mut self.object_placer.parcel, &mut run.stage.parcel);
        std::mem::swap(&mut self.object_placer, &mut run.stage);
        let started = self.object_placer.receipt.is_some();
        let foreground_status = std::mem::take(&mut self.status);
        let mut stop = false;
        let mut end = SampleEnd::Terminal;
        let mut reason = None;
        if started {
            // The first unanswered interval is still recoverable. Keep the
            // original live and eligible for appearance capture during the
            // second interval without ever submitting another rez.
            if let Some(r) = self.object_placer.receipt.as_mut().filter(|r| {
                run.offer.purpose == Purpose::Warm
                    && r.root.is_none()
                    && !r.disputed
                    && !r.cancelled
                    && r.cache_cleanup_until.is_none()
                    && now.saturating_duration_since(r.started) >= REPLY_TIMEOUT
                    && r.fresh_rez_refusal(world).is_none()
            }) {
                r.cache_cleanup_until = Some(r.started + REPLY_TIMEOUT * 2);
                self.preparation.record(
                    world,
                    id,
                    aurora_i18n::tr!("arrange-cache-late"),
                    now.saturating_duration_since(run.admitted),
                );
            }
            let waiting_late = self
                .object_placer
                .receipt
                .as_ref()
                .is_some_and(|r| r.root.is_none() && r.cache_cleanup_until.is_some());
            let previous_root = self.object_placer.receipt.as_ref().and_then(|receipt| receipt.root);
            self.update_placer_receipt(world, now);
            if run.first_update.is_none()
                && self
                    .object_placer
                    .receipt
                    .as_ref()
                    .is_some_and(|r| r.root.is_some() || !r.queried.is_empty())
            {
                run.first_update = Some(now);
                self.preparation.record(
                    world,
                    id,
                    aurora_i18n::tr!("arrange-cache-candidate"),
                    now.saturating_duration_since(run.admitted),
                );
            }
            if waiting_late && self.object_placer.receipt.is_none() {
                end = SampleEnd::Unconfirmed;
                reason = Some(aurora_i18n::tr!("arrange-cache-birth-unconfirmed").into());
            }
            stop = self.object_placer.receipt.as_ref().is_none_or(|r| r.disputed || r.cancelled)
                || self.object_placer.retry_on_click.is_some();
            if stop && self.object_placer.receipt.as_ref().is_some_and(|receipt| receipt.disputed) {
                end = SampleEnd::Unconfirmed;
                reason = Some(aurora_i18n::tr!("arrange-cache-birth-unconfirmed").into());
            }
            if stop && previous_root.is_some_and(|root| world.objects.index_of_uuid(&root).is_none()) {
                // Loss of interest in a UUID can look like deletion. No cleanup
                // was acknowledged, so do not create another copy automatically.
                end = SampleEnd::Unconfirmed;
                reason = Some(aurora_i18n::tr!("arrange-cache-sample-vanished").into());
            }
            if stop
                && let Some(receipt) = self
                    .object_placer
                    .receipt
                    .as_ref()
                    .filter(|r| !r.cancelled && !r.disputed && r.root.is_none())
            {
                if let Some(alert) = receipt.fresh_rez_refusal(world) {
                    reason = Some(if alert.to_ascii_lowercase().contains("failed to calculate rez position") {
                        aurora_i18n::tr!("scene-overhead-rez-refused").into()
                    } else {
                        alert.to_owned()
                    });
                } else if now.saturating_duration_since(receipt.started) >= REPLY_TIMEOUT {
                    end = SampleEnd::Unconfirmed;
                    reason = Some(aurora_i18n::tr!("arrange-cache-birth-unconfirmed").into());
                }
            }
        } else {
            if self.object_placer.parcel.build_right(world, now) == crate::world::land::BuildRight::Denied {
                let message = aurora_i18n::tr!("arrange-auto-denied").to_owned();
                if run.offer.automatic() {
                    end = SampleEnd::Interrupted;
                    self.preparation.automatic.blocked_site = Some((world.agent.position, now + Duration::from_secs(30), message.clone()));
                }
                reason = Some(message);
                stop = true;
            } else if let Some((used, maximum)) = self.object_placer.parcel.admission(now) {
                let current = &self.object_placer;
                let wanted = current
                    .samples
                    .get(&id)
                    .filter(|s| s.fresh_rez && s.asset == world.inventory.items[&id].asset_id)
                    .and_then(|s| s.quote(s.authored_size))
                    .map_or(UNMEASURED_HEADROOM, |cost| i32::try_from(cost).unwrap_or(i32::MAX));
                if orphan_reserve > 0 && maximum.saturating_sub(used).saturating_sub(orphan_reserve) < wanted {
                    std::mem::swap(&mut self.object_placer, &mut run.stage);
                    std::mem::swap(&mut self.object_placer.parcel, &mut run.stage.parcel);
                    self.status = foreground_status;
                    self.stop_preview_run(
                        &mut run,
                        world,
                        now,
                        SampleEnd::Retryable,
                        aurora_i18n::tr!("arrange-cache-capacity").into(),
                    );
                    return None;
                }
                if (!self.preparation.streaming.is_empty() || !self.preparation.retiring.is_empty() || !self.preparation.late.is_empty())
                    && !self.preparation.room_for_overlap(
                        &current.parcel,
                        now,
                        maximum.saturating_sub(used).saturating_sub(orphan_reserve),
                        wanted,
                    )
                {
                    std::mem::swap(&mut self.object_placer, &mut run.stage);
                    std::mem::swap(&mut self.object_placer.parcel, &mut run.stage.parcel);
                    self.status = foreground_status;
                    if run.capacity_wait.is_none() {
                        log::debug!("Scene Builder preview {id}: waiting for earlier samples to confirm LI or release parcel capacity");
                        run.capacity_wait = Some(now);
                    }
                    run.deadline = now + REPLY_TIMEOUT;
                    return Some(run);
                }
                if let Some(at) = run.capacity_wait.take() {
                    log::debug!(
                        "Scene Builder preview {id}: waited {} ms for parcel capacity",
                        now.saturating_duration_since(at).as_millis()
                    );
                }
                self.object_placer.parcel.leave_surface();
                let aim = Aim {
                    item: id,
                    root: run.contact,
                    contact: run.contact,
                    normal: Vec3::Z,
                    support: None,
                    turn: Quat::IDENTITY,
                    rotation: None,
                    size: ORIGINAL,
                    axes: Default::default(),
                };
                self.object_placer.aim = Some(aim);
                let fresh = self.object_placer.parcel.fresh_for_publication(now);
                self.send_placement_birth(world, s, aim, run.offer.region, now, PlacementBirth::AtPosition, None);
                if fresh && self.object_placer.receipt.is_some() {
                    self.object_placer.parcel.refresh_reserved_cache();
                }
                let uncertain_publication = self.unresolved_draft_submission();
                if let Some(current) = self.object_placer.receipt.as_mut() {
                    current.ambiguous_alerts |= self.preparation.mark_cache_alert_overlap() | uncertain_publication;
                }
                stop = self.object_placer.receipt.is_none();
                if stop && !self.status.is_empty() {
                    reason = Some(self.status.clone());
                }
                if !stop {
                    self.preparation.record(
                        world,
                        id,
                        aurora_i18n::tr!("arrange-cache-identifying"),
                        now.saturating_duration_since(run.admitted),
                    );
                    run.deadline = now + Duration::from_secs(45);
                }
            }
        }
        self.status = foreground_status;
        std::mem::swap(&mut self.object_placer, &mut run.stage);
        std::mem::swap(&mut self.object_placer.parcel, &mut run.stage.parcel);
        if run
            .stage
            .receipt
            .as_ref()
            .is_some_and(|r| r.root.is_some() && !r.cancelled && !r.disputed)
            && run.identity_ready.is_none()
        {
            run.identity_ready = Some(now);
            run.deadline = now + Duration::from_secs(45);
            self.preparation.record(
                world,
                id,
                if run.offer.purpose.measures() {
                    aurora_i18n::tr!("arrange-cache-measuring")
                } else {
                    aurora_i18n::tr!("arrange-cache-appearance")
                },
                now.saturating_duration_since(run.admitted),
            );
        }
        if !run.offer.purpose.measures()
            && let Some(receipt) = run.stage.receipt.as_ref()
            && !receipt.cancelled
            && !receipt.disputed
            && let Some(problem) = receipt.root.and_then(|root| scene.arrange_sample_problem(world, root))
        {
            reason = Some(problem.into());
            stop = true;
        }
        if stop {
            let reason = reason.unwrap_or_else(|| aurora_i18n::tr!("arrange-prepare-stopped").into());
            self.stop_preview_run(&mut run, world, now, end, reason);
            return None;
        }
        if run.offer.purpose == Purpose::Warm && self.draft_publishing() && !run.shared_quote {
            // A submitted warm sample keeps its appearance capture. Export its
            // measured authored quote as soon as it can help the publish queue.
            if let Some(r) = run
                .stage
                .receipt
                .as_ref()
                .filter(|r| !r.cancelled && !r.disputed && r.confirmed_cost.is_some())
                && let Some(profile) = run.stage.samples.get(&id).filter(|p| Some(p.root) == r.root)
                && run
                    .identity_ready
                    .is_some_and(|at| now.saturating_duration_since(at) >= crate::scene::arrange_preview::LINKSET_QUIET)
            {
                self.share_cache_profile(id, profile);
                run.shared_quote = true;
            }
        }
        if run.offer.purpose.measures()
            && let Some(r) = run.stage.receipt.as_ref().filter(|r| r.root.is_some())
            && run
                .identity_ready
                .is_some_and(|since| now.saturating_duration_since(since) >= crate::scene::arrange_preview::LINKSET_QUIET)
        {
            let elapsed = now.saturating_duration_since(r.started);
            if run.stage.draft_scale_class(world, id) == PlacementScale::Waiting {
                self.stop_preview_run(
                    &mut run,
                    world,
                    now,
                    SampleEnd::Terminal,
                    aurora_i18n::tr!("arrange-live-measure-unavailable").into(),
                );
                return None;
            }
            run.stage.remember_draft_scale(world, id);
            if let Some(sample) = run.stage.samples.get(&id) {
                self.share_cache_profile(id, sample);
            }
            self.preparation
                .record(world, id, aurora_i18n::tr!("arrange-cache-yielded"), elapsed);
            self.retire_prepare_sample(&mut run, world, now);
            return None;
        }
        if !run.offer.purpose.measures()
            && let Some(receipt) = run.stage.receipt.as_ref()
            && receipt.root.is_some()
            && scene.has_arrange_template(id)
        {
            // Request cost normally. A slow/missing cost service must not
            // keep an automatically warmed sample on the parcel for 45 s.
            let ready = *run.appearance_ready.get_or_insert_with(|| {
                let identified = run.identity_ready.unwrap_or(now);
                log::info!(
                    "Scene Builder preview {}: queue {} ms, parcel/preflight {} ms, rez to first candidate {:?} ms, first candidate to identity {:?} ms, identity to appearance {} ms",
                    id,
                    run.admitted.saturating_duration_since(run.queued).as_millis(),
                    receipt.started.saturating_duration_since(run.admitted).as_millis(),
                    run.first_update.map(|at| at.saturating_duration_since(receipt.started).as_millis()),
                    run.first_update.map(|at| identified.saturating_duration_since(at).as_millis()),
                    now.saturating_duration_since(identified).as_millis()
                );
                now
            });
            if receipt.confirmed_cost.is_none()
                && (!run.offer.automatic() || now.saturating_duration_since(ready) < Duration::from_millis(80))
            {
                return Some(run);
            }
            run.appearance_ready = None;
            run.identity_ready = None;
            if let Some((turn, authored, min, max, native_plant)) = scene.arrange_template_pose(world, id)
                && let Some(sample) = run.stage.samples.get(&id)
                && sample.fresh_rez
                && receipt.root == Some(sample.root)
                && sample.authored_size == authored
                && let Some(row) = world.inventory.items.get(&id)
            {
                self.object_info.bounds(row, authored, turn, min, max, native_plant);
            }
            run.stage.remember_draft_scale(world, id);
            if let Some(sample) = run.stage.samples.get(&id) {
                self.share_cache_profile(id, sample);
            }
            self.preparation.automatic.attempted.remove(&id);
            self.preparation.record(
                world,
                id,
                aurora_i18n::tr!("arrange-cache-ready"),
                now.saturating_duration_since(run.admitted),
            );
            self.retire_prepare_sample(&mut run, world, now);
            if run.offer.automatic() {
                return None;
            }
            run.offer.items.pop_front();
            run.done += 1;
            run.deadline = now + REPLY_TIMEOUT;
        }
        Some(run)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrange_overhead_site_respects_horizontal_position_reach_and_ceiling() {
        let at = Vec3::new(134., 127., 900.);
        assert_eq!(overhead_site(at, 256., Some(128.)), Some(at + Vec3::Z * 100.));
        assert_eq!(overhead_site(at, 96., Some(64.)), Some(at + Vec3::Z * 63.));
        assert_eq!(overhead_site(at, 24., None), None);
        assert_eq!(overhead_site(at, 256., Some(25.)), None);
        assert_eq!(overhead_site(Vec3::Z * 4080., 256., None), None);
    }
}

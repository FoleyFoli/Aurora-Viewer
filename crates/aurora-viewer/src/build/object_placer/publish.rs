//! The edit document contains only local entries. This queue is the single
//! bridge from a saved entry to an inventory rez. It is deliberately volatile:
//! reconnecting can reopen a plan but cannot restart a submission.
use super::*;
use crate::build::local_draft::{DraftBook, DraftEntry, DraftStatus};
use crate::build::object_placer_source;
use crate::build::placer_surface::{GroupSurfaces, SurfaceHit, SurfaceMode, merge_pool_usage, terrain};
use crate::scene::arrange_preview::PreviewInstance;
use std::collections::VecDeque;

// Eight candidates cover common rotation/scale variants without re-scanning
// the world or retaining every tree in a large draft.
const DONORS_PER_ITEM: usize = 8;
const DONOR_ITEMS: usize = 256;
// Inventory births are exclusive. Measured, donor-verified copies at disjoint
// simulator destinations can share this bounded window, including before their
// UUIDs are returned. A slow receipt can settle independently.
const MAX_SETTLING: usize = 5;
// Limit both work per decision and the number of times later arrivals can
// pass the same pending row. An existing reservation always owns its successor.
const PUBLISH_LOOKAHEAD: usize = 16;
const MAX_FRONT_BYPASSES: usize = 4;
// A slow receipt gets its own lane. Other entries can use the foreground once
// their source, birth footprint and remaining parcel capacity are independent.
const YIELD_RECEIPT_AFTER: Duration = Duration::from_secs(3);
const LATE_RECEIPT_WINDOW: Duration = Duration::from_secs(45);
const ACCOUNTING_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(in crate::build) struct DraftSession {
    account: Option<(Uuid, String)>,
    region: Option<RegionHandle>,
    identity: Option<Uuid>,
    pub(in crate::build) tried_open: bool,
    new_region: bool,
    pub(in crate::build) notice: String,
    pending: VecDeque<Uuid>,
    bypassed_front: Option<(Uuid, usize)>,
    missed_overlap: Option<(Uuid, Uuid, Instant)>,
    active: Option<Publication>,
    // Foreground reservations in submission order.
    settling: VecDeque<Publication>,
    late: VecDeque<Publication>,
    batch_ids: HashSet<Uuid>,
    measuring: Option<Uuid>,
    queue_block: Option<(&'static str, Instant)>,
    pub(in crate::build) held: bool,
    duplicate_seeds: HashMap<Uuid, VecDeque<DuplicateSeed>>,
    donor_items: VecDeque<Uuid>,
    batch_started: Option<Instant>,
    batch_finished: usize,
    batch_duplicate_sends: usize,
    batch_peak_outstanding: usize,
    batch_peak_unidentified: usize,
    known_roots: HashMap<Uuid, Uuid>,
    searched_roots: HashMap<Uuid, Instant>,
}

/// Only roots confirmed in this account and region session can supply a copy. An edit,
/// kill, replaced inventory row, or changed linkset invalidates a seed.
struct DuplicateSeed {
    root: Uuid,
    asset: Uuid,
    position: Vec3,
    rotation: Quat,
    size: Vec3,
    inventory_serial: i16,
    inventory_revision: u64,
    created_selected: Instant,
    members: Vec<DonorMember>,
}

#[derive(Clone, Copy)]
pub(super) struct CopyBirth {
    pub(super) source: Uuid,
    pub(super) local_id: u32,
    pub(super) offset: Vec3,
    pub(super) rotation: Quat,
    pub(super) size: Vec3,
    pub(super) authored_rotation: Quat,
    pub(super) authored_size: Vec3,
}

#[derive(PartialEq)]
struct DonorMember {
    id: Uuid,
    local_id: u32,
    update: u64,
    position: Vec3,
    rotation: Quat,
    scale: Vec3,
}

// Terse child edits need not advance the full-update serial. Keep child
// transforms as well, so a manually adjusted linkset cannot seed new copies.
fn member_versions(world: &World, index: usize) -> Vec<DonorMember> {
    let mut members: Vec<_> = crate::build::linking::members(world, index)
        .into_iter()
        .filter_map(|i| world.objects.get(i))
        .map(|o| DonorMember {
            id: o.full_id,
            local_id: o.key.local_id,
            update: o.full_update_serial,
            position: o.position,
            rotation: o.rotation,
            scale: o.scale,
        })
        .collect();
    members.sort_unstable_by_key(|o| o.id);
    members
}

struct Publication {
    entry: DraftEntry,
    stage: Box<ObjectPlacer>,
    deadline: Instant,
    started: Instant,
    dispatched_at: Option<Instant>,
    identity_at: Option<Instant>,
    first_update_delay: Option<Duration>,
    pose_at: Option<Instant>,
    // First simulator observation at the final dimensions; a parcel reading
    // sampled before this moment cannot prove a resize has been counted.
    size_at: Option<Instant>,
    cost_at: Option<Instant>,
    reserved_next: Option<Uuid>,
    wait: Option<(&'static str, Instant)>,
    cleared: bool,
    background: bool,
    submitted: bool,
    copy_dispatched: bool,
    refreshed_preflight: bool,
}

impl Publication {
    fn waiting(&mut self, reason: &'static str, now: Instant) -> Step {
        if self.wait.is_none_or(|(prior, _)| prior != reason) {
            self.end_wait(now);
            self.wait = Some((reason, now));
        }
        Step::Wait
    }

    fn end_wait(&mut self, now: Instant) {
        if let Some((reason, since)) = self.wait.take() {
            log::debug!(
                "Scene Builder Make Live {} waited {} ms for {reason}",
                self.entry.id,
                now.saturating_duration_since(since).as_millis()
            );
        }
    }
}

enum Step {
    Wait,
    Finished(Uuid),
    SkipResize,
    Stop,
}

impl DraftSession {
    fn submitted_rows(&self) -> impl Iterator<Item = Uuid> + '_ {
        self.active
            .iter()
            .chain(&self.settling)
            .chain(&self.late)
            .filter(|job| job.submitted)
            .map(|job| job.entry.id)
    }

    // The recovery controls own only submissions for which the viewer has
    // stopped watching replies. Any living receipt still owns its row.
    pub(in crate::build) fn can_review(&self, entry: &DraftEntry) -> bool {
        entry.status == DraftStatus::InFlight && !self.submitted_rows().any(|id| id == entry.id)
    }

    pub(in crate::build) fn review_count(&self, book: &DraftBook) -> usize {
        let submitted = book.summary().in_flight;
        if submitted == 0 {
            return 0;
        }
        let watched = self
            .submitted_rows()
            .filter(|id| book.entry(*id).is_some_and(|entry| entry.status == DraftStatus::InFlight))
            .count();
        submitted.saturating_sub(watched)
    }

    fn lookahead(&self) -> usize {
        if self
            .bypassed_front
            .is_some_and(|(id, count)| self.pending.front() == Some(&id) && count >= MAX_FRONT_BYPASSES)
        {
            1
        } else {
            PUBLISH_LOOKAHEAD
        }
    }

    fn promote_pending(&mut self, index: usize) {
        if index == 0 {
            return;
        }
        let head = self.pending[0];
        let passed = self.bypassed_front.filter(|(id, _)| *id == head).map_or(0, |(_, n)| n);
        let id = self.pending.remove(index).unwrap();
        self.pending.push_front(id);
        self.bypassed_front = Some((head, passed + 1));
    }

    fn record_dispatch(&mut self, duplicate: bool) {
        self.batch_duplicate_sends += usize::from(duplicate);
        let sent = self
            .active
            .iter()
            .chain(&self.settling)
            .chain(&self.late)
            .filter(|job| job.dispatched_at.is_some());
        self.batch_peak_outstanding = self.batch_peak_outstanding.max(sent.clone().count());
        self.batch_peak_unidentified = self
            .batch_peak_unidentified
            .max(sent.filter(|job| job.identity_at.is_none()).count());
    }

    fn remember_donor(&mut self, item: Uuid, seed: DuplicateSeed) {
        self.donor_items.retain(|id| *id != item);
        self.donor_items.push_back(item);
        if self.donor_items.len() > DONOR_ITEMS
            && let Some(retired) = self.donor_items.pop_front()
        {
            self.duplicate_seeds.remove(&retired);
        }
        let donors = self.duplicate_seeds.entry(item).or_default();
        donors.retain(|d| d.root != seed.root);
        if donors.len() == DONORS_PER_ITEM {
            donors.pop_front();
        }
        donors.push_back(seed);
    }
}

fn draft_region_identity(world: &World) -> Option<Uuid> {
    Some(world.regions.get(&world.main_region?)?.info.as_ref()?.region_id)
}

impl BuildTool {
    /// The offline workshop and its regression fixtures keep their journal in memory.
    pub(crate) fn use_memory_draft(&mut self, world: &World) {
        self.bind_draft_account(world.agent_id, "workshop".into());
        self.draft_session.region = world.main_region;
        self.draft_session.identity = draft_region_identity(world);
        self.draft_session.tried_open = true;
        self.draft_book = Some(DraftBook::memory());
    }
    pub(crate) fn bind_draft_account(&mut self, agent: Uuid, grid: String) {
        self.reset_draft_gestures();
        self.object_info = Default::default();
        self.draft_parcels.reset(None);
        self.arrange_restores = Default::default();
        self.draft_book = None;
        self.draft_session = DraftSession {
            account: Some((agent, grid)),
            ..Default::default()
        };
        self.local_mode = true;
    }

    pub(crate) fn select_draft_region(&mut self, world: &World, connected: bool) {
        let region = self
            .draft_session
            .account
            .as_ref()
            .filter(|(a, _)| connected && *a == world.agent_id)
            .and(world.main_region);
        let identity = region.and_then(|_| draft_region_identity(world));
        if self.draft_session.region != region || self.draft_session.identity != identity {
            self.cancel_draft_preparation(world);
            self.reset_draft_gestures();
            if self.open && self.tool == Tool::ObjectPlacer {
                self.start_arrange_selection();
            }
            let state = &mut self.draft_session;
            state.pending.clear();
            state.active = None;
            state.settling.clear();
            state.late.clear();
            state.batch_ids.clear();
            state.queue_block = None;
            state.measuring = None;
            state.notice.clear();
            state.held = false;
            state.tried_open = false;
            state.new_region = false;
            state.duplicate_seeds.clear();
            state.donor_items.clear();
            state.batch_started = None;
            state.known_roots.clear();
            state.searched_roots.clear();
            state.region = region;
            state.identity = identity;
            self.draft_book = None;
            self.local_mode = true;
        }
        let state = &mut self.draft_session;
        if let (Some(region), Some(identity)) = (region, identity)
            && !state.tried_open
            && (!state.new_region || (self.open && self.tool == Tool::ObjectPlacer))
        {
            state.tried_open = true;
            let (agent, grid) = state.account.as_ref().unwrap();
            let account_dir = crate::settings::account_dir(agent);
            let key = format!("{grid}\0{identity}");
            if !(self.open && self.tool == Tool::ObjectPlacer)
                && DraftBook::exists(&account_dir, &key, *agent, region).is_ok_and(|exists| !exists)
            {
                // Merely visiting a shop should not create or lock an empty
                // local project. A previous build still restores on arrival.
                state.new_region = true;
                state.tried_open = false;
                return;
            }
            match DraftBook::open(&account_dir, &key, *agent, region) {
                Ok(book) => {
                    for e in book.entries() {
                        if let DraftStatus::Published(root) = e.status
                            && e.scale == [1.; 3]
                        {
                            state.known_roots.insert(e.item, root);
                        }
                    }
                    self.draft_book = Some(book);
                }
                Err(e) => state.notice = aurora_i18n::tr!("arrange-draft-open-error", error = e.to_string()),
            }
        }
    }

    pub(crate) fn draft_context_matches(&self, world: &World) -> bool {
        !world.teleporting
            && self.draft_session.account.as_ref().is_some_and(|(id, _)| *id == world.agent_id)
            && self.draft_session.region.is_some()
            && self.draft_session.region == world.main_region
            && self.draft_session.identity == draft_region_identity(world)
            && self.draft_book.is_some()
    }

    pub(in crate::build) fn reopen_draft(&mut self) {
        self.draft_session.active = None;
        self.draft_session.settling.clear();
        self.draft_session.late.clear();
        self.draft_session.batch_ids.clear();
        self.draft_session.pending.clear();
        self.draft_session.held = true;
        self.draft_session.duplicate_seeds.clear();
        self.draft_session.donor_items.clear();
        self.draft_session.batch_started = None;
        self.draft_session.tried_open = false;
        self.draft_session.measuring = None;
        self.draft_session.known_roots.clear();
        self.draft_session.searched_roots.clear();
        self.draft_session.notice.clear();
        self.draft_book = None;
        self.local_mode = true;
        self.reset_draft_gestures();
    }

    pub(crate) fn has_arrange_preview(&self) -> bool {
        self.draft_book.as_ref().is_some_and(|b| {
            let s = b.summary();
            s.local + s.in_flight > 0 || (self.open && self.tool == Tool::ObjectPlacer)
        })
    }

    pub(crate) fn draft_sample_authored(&self, item: Uuid) -> Option<(Vec3, Quat)> {
        let p = &self.draft_session.active.as_ref()?.stage;
        let s = p.samples.get(&item)?;
        Some((s.authored_size, s.authored_rotation))
    }

    // The latest published copy may have left view even when an older one is
    // still loaded. Search only after losing that known root, at a bounded
    // interval, and only among confirmed, original-scale placements.
    pub(super) fn restore_loaded_published_reference(&mut self, world: &World, item: Uuid) {
        let Some(&last) = self.draft_session.known_roots.get(&item) else {
            return;
        };
        if world.objects.index_of_uuid(&last).is_some() {
            return;
        }
        let now = Instant::now();
        if self.draft_session.searched_roots.get(&item).is_some_and(|next| *next > now) {
            return;
        }
        self.draft_session.searched_roots.insert(item, now + Duration::from_secs(5));
        let Some(book) = self.draft_book.as_ref() else { return };
        if let Some(root) = book.entries().iter().rev().find_map(|e| match e.status {
            DraftStatus::Published(root) if e.item == item && e.scale == [1.; 3] && world.objects.index_of_uuid(&root).is_some() => {
                Some(root)
            }
            _ => None,
        }) {
            self.draft_session.known_roots.insert(item, root);
        }
    }

    pub(crate) fn draft_known_root(&self, item: Uuid) -> Option<Uuid> {
        self.draft_session.known_roots.get(&item).copied()
    }

    pub(crate) fn draft_sample_root(&self) -> Option<(Uuid, Uuid)> {
        let job = self.draft_session.active.as_ref()?;
        let r = job.stage.receipt.as_ref()?;
        (!r.disputed && !r.cancelled && job.entry.scale == [1.; 3]).then_some((r.item, r.root?))
    }

    pub(in crate::build) fn draft_receipt_roots(&self) -> impl Iterator<Item = Uuid> + '_ {
        self.draft_session
            .active
            .iter()
            .chain(self.draft_session.settling.iter())
            .chain(&self.draft_session.late)
            .filter_map(|job| job.stage.receipt.as_ref()?.root)
    }

    pub(in crate::build) fn draft_accepts_cost(&self, id: Uuid, tag: u64) -> bool {
        self.draft_session
            .active
            .iter()
            .chain(self.draft_session.settling.iter())
            .chain(&self.draft_session.late)
            .all(|job| job.stage.accepts_cost_reply(id, tag))
    }

    pub(in crate::build) fn draft_waiting_for_identity(&self) -> bool {
        self.draft_session
            .active
            .iter()
            .chain(&self.draft_session.settling)
            .chain(&self.draft_session.late)
            .filter_map(|job| job.stage.receipt.as_ref())
            .any(|r| r.root.is_none())
    }

    pub(in crate::build) fn interrupt_draft_identity(&mut self) {
        if self.draft_waiting_for_identity() {
            // Delivery of an unrelated selected creation invalidates every
            // unresolved attribution, including already dispatched duplicates.
            self.draft_session
                .settling
                .retain(|j| j.stage.receipt.as_ref().is_some_and(|r| r.root.is_some()));
            self.draft_session
                .late
                .retain(|j| j.stage.receipt.as_ref().is_some_and(|r| r.root.is_some()));
            let identified = self
                .draft_session
                .active
                .take()
                .filter(|j| j.stage.receipt.as_ref().is_some_and(|r| r.root.is_some()));
            self.pause_draft(aurora_i18n::tr!("arrange-draft-uncertain"));
            self.draft_session.active = identified;
        } else if self.draft_session.active.as_ref().is_some_and(|job| !job.submitted) {
            self.pause_draft(aurora_i18n::tr!("arrange-draft-paused"));
        }
    }

    pub(crate) fn draft_publishing(&self) -> bool {
        self.draft_session.active.is_some() || !self.draft_session.settling.is_empty() || !self.draft_session.pending.is_empty()
    }

    /// Once attribution succeeds, the actual simulator linkset takes the
    /// preview's exact saved pose while the simulator echoes its transform.
    pub(super) fn publication_render_pose(&self, world: &World) -> Option<(usize, Mat4)> {
        let job = self.draft_session.active.as_ref()?;
        let r = job.stage.receipt.as_ref().filter(|r| !r.cancelled && !r.disputed)?;
        let index = Self::preview_index(world, r)?;
        let sample = job.stage.samples.get(&job.entry.item)?;
        let pose = Mat4::from_scale_rotation_translation(
            sample.authored_size * Vec3::from_array(job.entry.scale),
            Quat::from_array(job.entry.rotation),
            world.region_offset(r.handle)? + Vec3::from_array(job.entry.position),
        );
        Some((index, pose))
    }

    pub(crate) fn arrange_preview_instances(&self, world: &World, out: &mut Vec<PreviewInstance>) {
        if !self.draft_context_matches(world) || world.rlva.has("showinv") || world.rlva_drops_picks() {
            return;
        }
        let Some(off) = world.main_region.and_then(|h| world.region_offset(h)) else {
            return;
        };
        let book = self.draft_book.as_ref().unwrap();
        let visible_world = self
            .draft_session
            .active
            .as_ref()
            .filter(|_| self.publication_render_pose(world).is_some())
            .map(|j| j.entry.id);
        let settling_world: [Option<Uuid>; MAX_SETTLING] = std::array::from_fn(|i| {
            let job = self.draft_session.settling.get(i)?;
            Self::preview_index(world, job.stage.receipt.as_ref()?).map(|_| job.entry.id)
        });
        let show_aims = self.aims_visible(world);
        for saved in book.entries() {
            let e = self.draft_gizmo.preview(saved);
            if !(show_aims && self.line_replaces_preview(e.id))
                && !matches!(e.status, DraftStatus::Published(_))
                && Some(e.id) != visible_world
                && !settling_world.contains(&Some(e.id))
            {
                out.push(PreviewInstance {
                    entry_id: Some(e.id),
                    saved_local: e.status == DraftStatus::Local,
                    review_marker: self.draft_session.can_review(e),
                    item: e.item,
                    position: Vec3::from_array(e.position) + off,
                    rotation: Quat::from_array(e.rotation),
                    scale: Vec3::from_array(e.scale),
                });
            }
        }
        if self.open && self.tool == Tool::ObjectPlacer {
            self.append_draft_aims(world, out);
        }
    }

    pub(super) fn queued_publish_uses_item(&self, item: Uuid) -> bool {
        self.draft_book.as_ref().is_some_and(|book| {
            self.draft_session
                .pending
                .iter()
                .any(|id| book.entry(*id).is_some_and(|entry| entry.item == item))
        })
    }

    pub(crate) fn entry_queued_for_publish(&self, id: Uuid) -> bool {
        self.draft_session
            .active
            .iter()
            .chain(self.draft_session.settling.iter())
            .any(|j| j.entry.id == id)
            || self.draft_session.pending.contains(&id)
    }

    pub(crate) fn submit_live_entries(&mut self, world: &World, ids: &[Uuid]) {
        if self.local_mode || self.draft_session.held || !self.can_queue_local_entries(world) {
            return;
        }
        // A sample retains its birth lane until identified; a known-cost
        // removal can finish alongside publication on a roomy parcel.
        self.enqueue_local_ids(world, ids);
    }

    fn enqueue_local_ids(&mut self, world: &World, ids: &[Uuid]) {
        self.object_placer.sync_inventory(world);
        let idle = !self.draft_publishing();
        let Some(book) = &self.draft_book else { return };
        let mut queued: HashSet<Uuid> = self.draft_session.pending.iter().copied().collect();
        if let Some(job) = &self.draft_session.active {
            queued.insert(job.entry.id);
        }
        // Entries with a missing size measurement should not hold up independent
        // ready entries from the same click. Preserve input order in each group.
        let mut cold = Vec::new();
        if idle {
            self.draft_session.batch_ids.clear();
        }
        for id in ids.iter().copied() {
            let Some(entry) = book.entry(id).filter(|e| e.status == DraftStatus::Local) else {
                continue;
            };
            if queued.insert(id) {
                self.draft_session.batch_ids.insert(id);
                if entry.scale != [1.; 3] && self.object_placer.draft_scale_class(world, entry.item) == PlacementScale::Waiting {
                    cold.push(id);
                } else {
                    self.draft_session.pending.push_back(id);
                }
            }
        }
        self.draft_session.pending.extend(cold);
        if idle && !self.draft_session.pending.is_empty() {
            self.draft_session.queue_block = None;
            self.draft_session.measuring = None;
            self.draft_session.bypassed_front = None;
            self.draft_session.batch_started = Some(Instant::now());
            self.draft_session.batch_finished = 0;
            self.draft_session.batch_duplicate_sends = 0;
            self.draft_session.batch_peak_outstanding = 0;
            self.draft_session.batch_peak_unidentified = 0;
        }
    }

    pub(super) fn queued_measurement_policy(&self, item: Uuid) -> Option<(Option<u32>, bool)> {
        let book = self.draft_book.as_ref()?;
        let id = *self.draft_session.pending.front()?;
        let entry = book.entry(id)?;
        if entry.item != item || entry.scale == [1.; 3] || entry.status != DraftStatus::Local {
            return None;
        }
        Some(
            book.line_for_member(id)
                .and_then(|l| l.source.as_ref())
                .map_or((self.object_placer.max_li, self.object_placer.allow_unmeasured), |source| {
                    (source.max_li, source.allow_unmeasured)
                }),
        )
    }

    pub(super) fn trace_publication_review(&mut self, world: &World, item: Uuid, reason: &str) {
        self.preparation.push_trace(format!(
            "{} · {} · {reason}",
            aurora_i18n::tr!("arrange-make-live"),
            object_placer_source::label(&world.inventory, item),
        ));
    }

    fn report_skipped_resize(&mut self, world: &World, item: Uuid, reason: &str) {
        self.trace_publication_review(world, item, reason);
        self.draft_session.measuring = None;
        self.draft_session.notice = aurora_i18n::tr!(
            "arrange-publish-skipped-size",
            name = object_placer_source::label(&world.inventory, item),
            reason = reason
        );
        log::info!("Scene Builder Make Live held resized source {item} in draft: {reason}");
    }

    pub(in crate::build) fn publication_progress(&self, world: &World) -> Option<String> {
        let session = &self.draft_session;
        if !self.draft_publishing() {
            let mut waiting = session.late.iter().filter(|job| !job.cleared);
            let first = waiting.next()?;
            return Some(aurora_i18n::tr!(
                "arrange-live-waiting-replies",
                count = 1 + waiting.count(),
                name = object_placer_source::label(&world.inventory, first.entry.item)
            ));
        }
        let job = session.active.as_ref().or_else(|| session.settling.front());
        let item = job
            .map(|j| j.entry.item)
            .or(session.measuring)
            .or_else(|| self.draft_book.as_ref()?.entry(*session.pending.front()?).map(|e| e.item))?;
        let phase = if let Some(job) = job {
            if job.pose_at.is_some() {
                aurora_i18n::tr!("arrange-live-accounting")
            } else if job.identity_at.is_some() {
                aurora_i18n::tr!("arrange-live-pose")
            } else if job.dispatched_at.is_some() {
                aurora_i18n::tr!("arrange-live-identity")
            } else {
                aurora_i18n::tr!("arrange-live-preflight")
            }
        } else if session.measuring.is_some() {
            aurora_i18n::tr!("arrange-live-measuring")
        } else if session
            .queue_block
            .is_some_and(|(kind, _)| matches!(kind, "preview preparation or cleanup" | "late rez guard"))
        {
            aurora_i18n::tr!("arrange-live-preview-wait")
        } else {
            aurora_i18n::tr!("arrange-live-preflight")
        };
        let active_sent = session.active.as_ref().is_some_and(|job| job.dispatched_at.is_some());
        let background = session.late.iter().filter(|job| session.batch_ids.contains(&job.entry.id)).count();
        Some(aurora_i18n::tr!(
            "arrange-live-queue-progress",
            queued = session.pending.len() + usize::from(session.active.is_some() && !active_sent),
            outstanding = session.settling.len() + background + usize::from(active_sent),
            confirmed = session.batch_finished,
            phase = phase,
            name = object_placer_source::label(&world.inventory, item)
        ))
    }

    pub(in crate::build) fn unresolved_draft_submission(&self) -> bool {
        let foreground = usize::from(self.draft_session.active.as_ref().is_some_and(|j| j.submitted)) + self.draft_session.settling.len();
        self.draft_book.as_ref().is_some_and(|book| book.summary().in_flight > foreground)
    }

    fn foreground_owns(&self, id: Uuid) -> bool {
        self.draft_session
            .active
            .iter()
            .chain(&self.draft_session.settling)
            .any(|job| job.entry.id == id)
    }

    fn receipt_for_row(&self, id: Uuid) -> Option<&Receipt> {
        self.draft_session
            .active
            .iter()
            .chain(&self.draft_session.settling)
            .chain(&self.draft_session.late)
            .find(|job| job.entry.id == id)?
            .stage
            .receipt
            .as_ref()
    }

    // Both arguments are region-local. Only a journaled mesh pick may bind
    // along its vertical column; old Submit rows retain their saved position.
    fn distance_to_birth(book: &DraftBook, entry: &DraftEntry, position: Vec3) -> f32 {
        let (contact, floor) = book.birth_contact(entry.id).unwrap_or((entry.position, None));
        let mut contact = Vec3::from_array(contact);
        if let Some(low) = floor {
            contact.z = position.z.clamp(low.min(contact.z), low.max(contact.z));
        }
        contact.distance(position)
    }

    fn source_reach(&self, world: &World, item: Uuid, now: Instant) -> f32 {
        let extent = self
            .object_placer
            .samples
            .get(&item)
            .filter(|sample| sample.fresh_rez)
            .and_then(|sample| world.objects.index_of_uuid(&sample.root))
            .and_then(|i| world.objects.get(i))
            .and_then(|o| {
                let bounds = bounds_of(world, &[o.key], false, now)?;
                Some((o.position + world.region_offset(o.key.region)? - bounds.center).length() + bounds.half.length())
            });
        // Cache cleanup removes the sample's world root, not its captured
        // linkset dimensions. A version-matching footprint is an admission
        // hint only: bind_preview recomputes the reach of the actual candidate.
        extent
            .or_else(|| {
                let (min, max) = self.object_info.get(world.inventory.items.get(&item)?)?.extent()?;
                Some(min.abs().max(max.abs()).length())
            })
            .unwrap_or(MAX_INVENTORY_CONTACT_RADIUS)
            .clamp(2., MAX_INVENTORY_CONTACT_RADIUS)
    }

    fn same_item_conflict(&self, world: &World, item: Uuid, position: Vec3, fixed: bool, include_foreground: bool, now: Instant) -> bool {
        let Some(book) = &self.draft_book else { return false };
        if book.summary().in_flight == 0 || (!include_foreground && !self.unresolved_draft_submission()) {
            return false;
        }
        let mut measured_reach = None;
        book.entries()
            .iter()
            .filter(|e| e.status == DraftStatus::InFlight && e.item == item && (include_foreground || !self.foreground_owns(e.id)))
            .any(|e| {
                // Keep even a known-root placement at the identical intended pose local.
                if Vec3::from_array(e.position).distance(position) <= 2. * COPY_CONTACT_RADIUS {
                    return true;
                }
                if book.identified_root(e.id).is_some() {
                    return false;
                }
                let reach = *measured_reach.get_or_insert_with(|| self.source_reach(world, item, now));
                let previous = if self.receipt_for_row(e.id).is_some_and(|r| r.copy_birth.is_some()) {
                    COPY_CONTACT_RADIUS
                } else {
                    reach
                };
                Self::distance_to_birth(book, e, position) <= previous + if fixed { COPY_CONTACT_RADIUS } else { reach }
            })
    }

    pub(in crate::build) fn publication_sample_conflicts(&self, world: &World, item: Uuid, contact: Vec3) -> bool {
        let Some(off) = world.main_region.and_then(|h| world.region_offset(h)) else {
            return true;
        };
        world
            .inventory
            .items
            .get(&item)
            .is_none_or(|row| self.publication_requires_item_id(world, item, row.creator, &row.name))
            || self.same_item_conflict(world, item, contact - off, false, true, Instant::now())
    }

    // Pending orphan rows have no cached landowner after a reconnect. Reserve
    // their charge conservatively even across parcels in this region. A live
    // receipt, on the other hand, names its exact owner pool.
    pub(in crate::build) fn unresolved_publication_cost(&self, world: &World, pool: Option<(RegionHandle, Uuid, i32)>) -> i32 {
        if !self.unresolved_draft_submission() {
            return 0;
        }
        let Some(book) = self.draft_book.as_ref() else { return 0 };
        book.entries()
            .iter()
            .filter(|e| e.status == DraftStatus::InFlight && !self.foreground_owns(e.id))
            .fold(0i32, |sum, e| {
                let receipt = self.receipt_for_row(e.id);
                if receipt.is_some_and(|r| pool.is_some_and(|p| p != r.origin_pool)) {
                    return sum;
                }
                let peak = Self::publication_peak_cost(world, &self.object_placer.samples, e);
                let reserved = receipt.and_then(|r| r.publication_reserve).or(peak).unwrap_or(UNMEASURED_HEADROOM);
                sum.saturating_add(reserved)
            })
    }

    /// Earlier unresolved submissions can still charge this pool even after
    /// their short-lived reservation floor expires. This is uncertainty for
    /// review, not another charge: the simulator may already have counted it.
    pub(in crate::build) fn unresolved_publications_in_pool(&self, pool: (RegionHandle, Uuid, i32)) -> usize {
        if !self.unresolved_draft_submission() {
            return 0;
        }
        self.draft_book
            .iter()
            .flat_map(|book| book.entries())
            .filter(|entry| {
                entry.status == DraftStatus::InFlight
                && !self.foreground_owns(entry.id)
                // A recovered journal has no trusted owner-pool identity.
                // Until reconciled, it makes each reviewed pool provisional.
                && self.receipt_for_row(entry.id).is_none_or(|receipt| receipt.origin_pool == pool)
            })
            .count()
    }

    /// Reconcile the review's independent parcel cache with newer publication
    /// readings before applying reservation floors. A confirmed floor may
    /// already be gone, while the review still holds the pre-publication count.
    pub(in crate::build) fn draft_pool_usage(&self, pool: (RegionHandle, Uuid, i32)) -> Option<(crate::world::land::PrimUsage, Instant)> {
        std::iter::once(&self.object_placer.parcel)
            .chain(
                self.draft_session
                    .active
                    .iter()
                    .chain(&self.draft_session.settling)
                    .chain(&self.draft_session.late)
                    .map(|job| &job.stage.parcel),
            )
            .filter_map(|budget| budget.observed_usage(pool))
            .reduce(merge_pool_usage)
    }

    pub(in crate::build) fn draft_reserved_usage(&self, pool: (RegionHandle, Uuid, i32), observed: i32, sampled: Instant) -> i32 {
        self.draft_session
            .active
            .iter()
            .chain(&self.draft_session.settling)
            .chain(&self.draft_session.late)
            .fold(self.object_placer.parcel.reserved_usage(pool, observed, sampled), |used, job| {
                job.stage.parcel.reserved_usage(pool, used, sampled)
            })
    }

    // Check both strong inventory IDs and the weaker creator/name fallback.
    // A different inventory UUID can proceed while an old alias is unconfirmed,
    // but ambiguous fallback evidence cannot assign its new object to either.
    pub(super) fn publication_requires_item_id(&self, world: &World, item: Uuid, creator: Uuid, name: &str) -> bool {
        if !self.unresolved_draft_submission() {
            return self
                .draft_session
                .active
                .iter()
                .chain(&self.draft_session.settling)
                .filter_map(|job| job.stage.receipt.as_ref())
                .any(|r| r.root.is_none() && r.item != item && r.name == name && r.creator == creator);
        }
        self.draft_book.as_ref().is_some_and(|book| {
            book.summary().in_flight > 0
                && book.entries().iter().any(|e| {
                    e.status == DraftStatus::InFlight
                        && e.item != item
                        && book.identified_root(e.id).is_none()
                        && self.receipt_for_row(e.id).map_or_else(
                            || {
                                world
                                    .inventory
                                    .items
                                    .get(&e.item)
                                    .is_none_or(|old| old.name == name && old.creator == creator)
                            },
                            |r| r.name == name && r.creator == creator,
                        )
                })
        })
    }

    pub(super) fn candidate_belongs_to_another_publication(
        &self,
        r: &Receipt,
        world: &World,
        id: Uuid,
        position: Vec3,
        reach: f32,
    ) -> bool {
        let Some(book) = &self.draft_book else { return false };
        if !r.guard_other_publications && self.draft_session.late.is_empty() {
            return false;
        }
        book.entries().iter().filter(|e| Some(e.id) != r.publication_id).any(|e| {
            if e.status == DraftStatus::Published(id) || book.identified_root(e.id) == Some(id) {
                return true;
            }
            if e.status != DraftStatus::InFlight || book.identified_root(e.id).is_some() {
                return false;
            }
            let props = &self.props[&id];
            if !props.item_id.is_nil() && props.item_id != e.item {
                return false;
            }
            if props.item_id.is_nil()
                && e.item != r.item
                && world
                    .inventory
                    .items
                    .get(&e.item)
                    .is_some_and(|row| row.name != props.name || row.creator != props.creator_id)
            {
                return false;
            }
            let radius = if self.receipt_for_row(e.id).is_some_and(|other| other.copy_birth.is_some()) {
                COPY_CONTACT_RADIUS
            } else {
                reach.clamp(2., MAX_INVENTORY_CONTACT_RADIUS)
            };
            Self::distance_to_birth(book, e, position) <= radius
        })
    }

    // An unconfirmed receipt belongs to its submitted row. The dispatcher
    // separately checks each new birth for attribution and available capacity.
    pub(in crate::build) fn can_queue_local_entries(&self, world: &World) -> bool {
        self.draft_context_matches(world)
            && !world.rlva.has("showinv")
            && !world.rlva_drops_picks()
            && world.rlva_can_rez(None)
            && self.draft_book.as_ref().is_some_and(|b| !b.write_failed() && b.summary().local > 0)
    }

    pub(crate) fn publish_local_entries(&mut self, world: &World, ids: &[Uuid]) {
        if !self.can_queue_local_entries(world) {
            return;
        }
        self.draft_session.held = false;
        self.draft_session.notice.clear();
        self.enqueue_local_ids(world, ids);
    }

    #[cfg(test)]
    pub(in crate::build) fn publish_region_draft(&mut self, world: &World) {
        let ids: Vec<_> = self
            .draft_book
            .iter()
            .flat_map(|b| b.entries())
            .filter(|e| e.status == DraftStatus::Local)
            .map(|e| e.id)
            .collect();
        self.publish_local_entries(world, &ids);
    }

    /// The reviewed Clear Draft action removes only unsent local placements.
    /// Unconfirmed submissions keep their recovery records and never become
    /// an implicit part of an Undo promise.
    pub(crate) fn clear_local_drafts_only(&mut self, world: &World) -> bool {
        if !self.draft_context_matches(world) || self.draft_publishing() {
            return false;
        }
        let book = self.draft_book.as_mut().unwrap();
        let local: HashSet<_> = book
            .entries()
            .iter()
            .filter(|entry| entry.status == DraftStatus::Local)
            .map(|entry| entry.id)
            .collect();
        match book.clear_local() {
            Ok(()) => {
                self.cancel_erased_submissions(&local);
                self.draft_session.batch_ids.retain(|id| !local.contains(id));
                self.draft_session.notice.clear();
                self.cancel_arrange_line();
                self.arrange_brush.clear();
                self.clear_draft_aims();
                true
            }
            Err(error) => {
                self.draft_session.notice = aurora_i18n::tr!("arrange-draft-input-save-error", error = error.to_string());
                false
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn clear_local_placements(&mut self, world: &World) -> bool {
        if !self.draft_context_matches(world) {
            return false;
        }
        let book = self.draft_book.as_mut().unwrap();
        let before = book.summary();
        let completing = self
            .draft_session
            .active
            .iter()
            .chain(&self.draft_session.settling)
            .chain(&self.draft_session.late)
            .filter(|job| job.submitted && book.entry(job.entry.id).is_some_and(|e| e.status == DraftStatus::InFlight))
            .map(|job| job.entry.id)
            .collect();
        match book.clear_draft(completing) {
            Ok(()) => {
                self.draft_session.notice.clear();
                self.draft_session.batch_ids.clear();
                for job in self
                    .draft_session
                    .active
                    .iter_mut()
                    .chain(&mut self.draft_session.settling)
                    .chain(&mut self.draft_session.late)
                {
                    job.cleared = true;
                }
                log::info!(
                    "Scene Builder Clear draft: {} local entries and {} submission markers cleared or retiring",
                    before.local,
                    before.in_flight
                );
                self.draft_session.measuring = None;
                self.draft_session.pending.clear();
                if self.draft_session.active.as_ref().is_some_and(|job| !job.submitted) {
                    self.draft_session.active = None;
                }
                self.cancel_arrange_line();
                self.arrange_brush.clear();
                self.clear_draft_aims();
                true
            }
            Err(e) => {
                self.draft_session.notice = aurora_i18n::tr!("arrange-draft-input-save-error", error = e.to_string());
                false
            }
        }
    }

    /// A brush stroke can cancel an unsent placement, including one waiting
    /// for parcel preflight. A durable Submit already changed its status.
    pub(in crate::build) fn cancel_erased_submissions(&mut self, erased: &HashSet<Uuid>) {
        self.draft_session.pending.retain(|id| !erased.contains(id));
        if self
            .draft_session
            .active
            .as_ref()
            .is_some_and(|job| !job.submitted && erased.contains(&job.entry.id))
        {
            self.draft_session.active = None;
        }
    }

    pub(in crate::build) fn stop_draft_queue(&mut self) {
        self.draft_session.measuring = None;
        self.draft_session.pending.clear();
        self.draft_session.held = true;
        if self.draft_session.active.as_ref().is_some_and(|j| !j.submitted) {
            self.draft_session.active = None;
        }
        self.draft_session.notice = aurora_i18n::tr!("arrange-draft-stopped").into();
    }

    // A failure in a submitted predecessor stops new sends. A different
    // successor whose command already left still owns its receipt.
    fn pause_after_publication_failure(&mut self, message: &str) {
        let sent = self.draft_session.active.take().filter(|job| job.submitted);
        self.pause_draft(message);
        self.draft_session.active = sent;
    }

    fn pause_draft(&mut self, message: &str) {
        self.draft_session.measuring = None;
        self.draft_session.pending.clear();
        self.draft_session.active = None;
        self.draft_session.held = true;
        self.draft_session.notice = message.to_owned();
    }

    pub(in crate::build) fn advance_draft_publish(&mut self, world: &World, s: &BuildSettings, scene: Option<&Scene>, now: Instant) {
        if let Some(book) = self.draft_book.as_mut().filter(|book| !book.write_failed()) {
            let session = &self.draft_session;
            let before = book.summary().in_flight;
            if let Err(error) = book.retire_cleared_receipts(|id| {
                session
                    .active
                    .iter()
                    .chain(&session.settling)
                    .chain(&session.late)
                    .any(|j| j.submitted && j.entry.id == id)
            }) {
                self.draft_session.notice = aurora_i18n::tr!("arrange-draft-input-save-error", error = error.to_string());
            } else if before > 0 && book.summary().in_flight == 0 {
                // A cleared request can expire after the click. Its timeout
                // must not invite the resident to review a nonexistent marker.
                let uncertain = aurora_i18n::tr!("arrange-draft-uncertain");
                if self.draft_session.notice == uncertain {
                    self.draft_session.notice.clear();
                }
                if self.status == uncertain {
                    self.status.clear();
                }
            }
        }
        self.advance_brush_removals(world, s, now);
        if !self.draft_publishing() && self.draft_session.late.is_empty() {
            return;
        }
        if !self.open
            || self.tool != Tool::ObjectPlacer
            || !self.draft_context_matches(world)
            || world.rlva.has("showinv")
            || !world.rlva_can_rez(None)
            || world.rlva_drops_picks()
        {
            self.draft_session.settling.clear();
            self.draft_session.late.clear();
            self.pause_draft(aurora_i18n::tr!("arrange-draft-paused"));
            return;
        }
        // Explicit reconciliation relinquishes the observer. Clear draft
        // permits its already-sent request to finish. Reopen never resumes it.
        for _ in 0..self.draft_session.late.len() {
            let mut job = self.draft_session.late.pop_front().unwrap();
            if !self
                .draft_book
                .as_ref()
                .is_some_and(|b| !b.write_failed() && b.entry(job.entry.id).is_some_and(|e| e.status == DraftStatus::InFlight))
            {
                continue;
            }
            let status = std::mem::take(&mut self.status);
            match self.advance_publication(world, s, scene, now, &mut job, true) {
                Step::Wait => self.draft_session.late.push_back(job),
                Step::Finished(root) => {
                    self.finish_publication(world, job, root, now);
                    self.report_completed_batch(now);
                }
                Step::Stop | Step::SkipResize => {
                    if !job.cleared {
                        let reason = self.status.clone();
                        self.trace_publication_review(world, job.entry.item, &reason);
                    }
                    self.report_completed_batch(now);
                }
            }
            self.status = status;
        }
        if !self.draft_publishing() {
            return;
        }
        if self.draft_book.as_ref().is_some_and(|b| b.write_failed()) {
            self.pause_after_publication_failure(aurora_i18n::tr!("arrange-draft-paused"));
            return;
        }
        // Poll every outstanding UUID or fixed-position copy. A delayed first
        // reply must not starve later properties, transforms or LI requests.
        // Ready foreground receipts preserve order until a slow one yields.
        let mut earlier_waiting = false;
        for _ in 0..self.draft_session.settling.len() {
            let mut previous = self.draft_session.settling.pop_front().unwrap();
            match self.advance_publication(world, s, scene, now, &mut previous, !earlier_waiting) {
                Step::Wait if self.can_park_receipt(&previous, now) => self.park_receipt(previous, now),
                Step::Wait => {
                    earlier_waiting = true;
                    self.draft_session.settling.push_back(previous);
                }
                Step::Finished(root) => self.finish_publication(world, previous, root, now),
                Step::SkipResize | Step::Stop => self.leave_publication_for_review(world, previous, now),
            }
        }
        if self.draft_session.active.is_none() {
            if self.draft_session.pending.is_empty() {
                self.report_completed_batch(now);
                return;
            }
            // A cache request without an identity can compete with one stock
            // row, yet other rows in this click already have separate provenance.
            if self.preparing_previews()
                && self.draft_session.settling.is_empty()
                && let Some(index) = self.cache_compatible_publication(world, now)
                && index > 0
                && let Some(id) = self.draft_session.pending.remove(index)
            {
                self.draft_session.pending.push_front(id);
            }
            let blocker = if self
                .draft_session
                .settling
                .back()
                .is_some_and(|job| self.draft_session.pending.front().copied() != job.reserved_next)
            {
                Some("earlier publication")
            } else if self.object_placer.receipt.is_some()
                || self.object_placer.history.replay_receipt().is_some()
                || (self.preparing_previews()
                    && self
                        .draft_session
                        .pending
                        .front()
                        .and_then(|id| self.draft_book.as_ref()?.entry(*id))
                        .is_some_and(|e| {
                            self.preparation
                                .cost_for_publish(world, e.item, self.object_placer.parcel.display_parcel().map(|(_, pool)| pool))
                                .is_none()
                        }))
            {
                Some("preview preparation or cleanup")
            } else if self.pending_create.is_some() || self.arrange_batch_active() || self.object_placer.history.busy() {
                Some("another world operation")
            } else if self.object_placer.next_preview.is_some_and(|t| now < t) {
                Some("late rez guard")
            } else {
                None
            };
            let previous = &mut self.draft_session.queue_block;
            if previous.map(|(reason, _)| reason) != blocker {
                if let Some((reason, since)) = previous.take() {
                    log::debug!(
                        "Scene Builder Make Live queue waited {} ms for {reason}",
                        now.saturating_duration_since(since).as_millis()
                    );
                }
                *previous = blocker.map(|reason| (reason, now));
            }
            if blocker.is_some() {
                return;
            }
            if !self.preparing_previews()
                && self.draft_session.settling.is_empty()
                && self.draft_session.measuring.is_none()
                && (self.draft_session.batch_finished > 0 || !self.draft_session.late.is_empty())
            {
                self.choose_serial_publication(world, s, scene, now);
            }
            let Some(&id) = self.draft_session.pending.front() else { return };
            self.object_placer.sync_inventory(world);
            let Some(entry) = self
                .draft_book
                .as_ref()
                .and_then(|b| b.entry(id))
                .filter(|e| e.status == DraftStatus::Local)
                .cloned()
            else {
                self.draft_session.pending.pop_front();
                return;
            };
            if entry.scale != [1.; 3] && self.object_placer.draft_scale_class(world, entry.item) == PlacementScale::Waiting {
                if !self.draft_session.settling.is_empty() || self.preparing_previews() {
                    return;
                }
                self.draft_session.measuring = Some(entry.item);
                let result = match scene {
                    Some(scene) => self.request_publish_measurement(world, s, scene, entry.item, now),
                    None => Err(aurora_i18n::tr!("arrange-live-measure-unavailable").to_owned()),
                };
                if let Err(reason) = result {
                    let policy = self.queued_measurement_policy(entry.item);
                    let book = self.draft_book.as_ref().unwrap();
                    let defaults = (self.object_placer.max_li, self.object_placer.allow_unmeasured);
                    self.draft_session.pending.retain(|id| {
                        let same_policy = book
                            .line_for_member(*id)
                            .and_then(|line| line.source.as_ref())
                            .map_or(defaults, |source| (source.max_li, source.allow_unmeasured));
                        !(policy == Some(same_policy) && book.entry(*id).is_some_and(|e| e.item == entry.item && e.scale != [1.; 3]))
                    });
                    self.report_skipped_resize(world, entry.item, &reason);
                }
                return;
            }
            self.draft_session.measuring = None;
            self.draft_session.pending.pop_front();
            let mut stage = Box::<ObjectPlacer>::default();
            stage.select_account(world.agent_id);
            stage.sources.select(&world.inventory, entry.item);
            let policy = self
                .draft_book
                .as_ref()
                .and_then(|b| b.line_for_member(id))
                .and_then(|l| l.source.as_ref());
            stage.max_li = policy.map_or(self.object_placer.max_li, |source| source.max_li);
            stage.allow_unmeasured = policy.map_or(self.object_placer.allow_unmeasured, |source| source.allow_unmeasured);
            if let Some(sample) = self.object_placer.samples.get(&entry.item) {
                stage.samples.insert(entry.item, sample.clone());
                stage.inventory_revision = self.object_placer.inventory_revision;
            }
            self.draft_session.active = Some(Publication {
                entry,
                stage,
                deadline: now + REPLY_TIMEOUT,
                started: now,
                dispatched_at: None,
                identity_at: None,
                first_update_delay: None,
                pose_at: None,
                size_at: None,
                cost_at: None,
                reserved_next: None,
                wait: None,
                cleared: false,
                background: false,
                submitted: false,
                copy_dispatched: false,
                refreshed_preflight: false,
            });
        }
        let mut job = self.draft_session.active.take().unwrap();
        match self.advance_publication(world, s, scene, now, &mut job, self.draft_session.settling.is_empty()) {
            Step::Wait if self.can_park_receipt(&job, now) => self.park_receipt(job, now),
            Step::Wait => {
                if self.reserve_publication_for_overlap(world, s, &job, now) {
                    job.reserved_next = self.draft_session.pending.front().copied();
                    self.draft_session.settling.push_back(job);
                } else {
                    self.draft_session.active = Some(job);
                }
            }
            Step::SkipResize => {
                let reason = self.status.clone();
                self.report_skipped_resize(world, job.entry.item, &reason);
            }
            Step::Stop => self.leave_publication_for_review(world, job, now),
            Step::Finished(root) => self.finish_publication(world, job, root, now),
        }
        self.report_completed_batch(now);
    }

    fn can_park_receipt(&self, job: &Publication, now: Instant) -> bool {
        job.submitted
            && !self.draft_session.pending.is_empty()
            && self.draft_session.late.len() < MAX_SETTLING
            && job.stage.receipt.as_ref().is_some_and(|r| !r.disputed && !r.cancelled)
            && job.wait.is_some_and(|(reason, since)| {
                reason != "earlier confirmation" && now.saturating_duration_since(since) >= YIELD_RECEIPT_AFTER
            })
    }

    fn park_receipt(&mut self, mut job: Publication, now: Instant) {
        job.background = true;
        if let Some(r) = job.stage.receipt.as_mut() {
            r.guard_other_publications = true;
            r.ambiguous_alerts = true;
        }
        job.deadline = now + LATE_RECEIPT_WINDOW;
        self.draft_session.late.push_back(job);
    }

    fn leave_publication_for_review(&mut self, world: &World, job: Publication, now: Instant) {
        let message = if self.status.is_empty() {
            aurora_i18n::tr!("arrange-draft-paused").to_owned()
        } else {
            self.status.clone()
        };
        self.trace_publication_review(world, job.entry.item, &message);
        self.draft_session.notice = message.clone();
        if self.draft_book.as_ref().is_some_and(|b| b.write_failed()) {
            self.pause_after_publication_failure(&message);
        } else if !job.cleared
            && now >= job.deadline
            && job.submitted
            && self.draft_session.late.len() < MAX_SETTLING
            && job
                .stage
                .receipt
                .as_ref()
                .is_some_and(|r| !r.disputed && !r.cancelled && r.fresh_rez_refusal(world).is_none())
        {
            self.park_receipt(job, now);
        }
    }

    fn advance_publication(
        &mut self,
        world: &World,
        s: &BuildSettings,
        scene: Option<&Scene>,
        now: Instant,
        job: &mut Publication,
        can_commit: bool,
    ) -> Step {
        let Some(region) = world.main_region else { return Step::Stop };
        let Some(off) = world.region_offset(region) else {
            self.status = aurora_i18n::tr!("arrange-draft-paused").into();
            return Step::Stop;
        };
        let root = Vec3::from_array(job.entry.position) + off;
        if now >= job.deadline
            || Self::region_at(world, root).map(|(h, _)| h) != Some(region)
            || !world.rlva_can_place_at(root)
            || s.select_limit()
                .into_iter()
                .chain(world.rlva_select_limit())
                .any(|r| root.distance(world.agent.position) > r)
            || crate::app::inventory_drag::placer_cargo(world, job.entry.item).is_none()
        {
            self.status = if job.submitted {
                aurora_i18n::tr!("arrange-draft-uncertain")
            } else {
                aurora_i18n::tr!("arrange-draft-ineligible")
            }
            .into();
            job.end_wait(now);
            log::info!(
                "Scene Builder Make Live {} stopped after {} ms (submitted={}, identity={})",
                job.entry.id,
                now.saturating_duration_since(job.started).as_millis(),
                job.submitted,
                job.identity_at.is_some()
            );
            return Step::Stop;
        }
        // While evaluating one immutable saved pose, isolate its inventory
        // identity from any browsing, pointing or painting in the UI. The
        // ordinary receipt and parcel gates, including reserved LI, are shared.
        std::mem::swap(&mut self.object_placer.parcel, &mut job.stage.parcel);
        std::mem::swap(&mut self.object_placer, &mut job.stage);
        let step = self.advance_saved_pose(world, s, scene, now, (region, root), job, can_commit);
        if !matches!(step, Step::Wait) {
            job.end_wait(now);
        }
        std::mem::swap(&mut self.object_placer, &mut job.stage);
        std::mem::swap(&mut self.object_placer.parcel, &mut job.stage.parcel);
        step
    }

    fn finish_publication(&mut self, world: &World, mut job: Publication, root: Uuid, now: Instant) {
        let book = self.draft_book.as_mut().unwrap();
        let journal_started = Instant::now();
        let result = if book.is_brush(job.entry.id)
            && let Some(index) = world.objects.index_of_uuid(&root)
        {
            book.confirm_brush_publish(job.entry.id, root, super::super::arrange_brush::brush_children(world, index))
        } else {
            book.confirm_publish(job.entry.id, root)
        };
        if let Err(e) = result {
            self.pause_after_publication_failure(&aurora_i18n::tr!("arrange-draft-open-error", error = e.to_string()));
            return;
        }
        log::debug!(
            "Scene Builder Make Live {} journal confirm {} us",
            job.entry.id,
            journal_started.elapsed().as_micros()
        );
        if let Some(pose) = job.stage.committed_pose.take() {
            self.object_placer.committed_pose = Some(pose);
        }
        if job.entry.scale == [1.; 3] {
            self.draft_session.known_roots.insert(job.entry.item, root);
        }
        if let Some(sample) = job.stage.samples.remove(&job.entry.item) {
            if let Some(index) = world.objects.index_of_uuid(&root)
                && let Some(o) = world.objects.get(index)
                && let Some(p) = self.props.get(&root)
                && let Some(created_selected) = o.created_selected
                && crate::build::copyable_object(world, index)
            {
                let seed = DuplicateSeed {
                    root,
                    asset: sample.asset,
                    position: o.position,
                    rotation: o.rotation,
                    size: o.scale,
                    inventory_serial: p.inventory_serial,
                    created_selected,
                    inventory_revision: world.inventory.items.revision(),
                    members: member_versions(world, index),
                };
                self.draft_session.remember_donor(job.entry.item, seed);
            }
            self.object_placer.samples.insert(job.entry.item, sample);
        }
        job.stage.history.transfer_latest_to(&mut self.object_placer.history, now);
        let sent = job.dispatched_at.unwrap_or(job.started);
        let identity = job.identity_at.unwrap_or(now);
        log::debug!(
            "Scene Builder publish {} via {}: preflight {} ms, first world update {:?} ms, identity {} ms, pose {} ms, LI {} ms (times from send)",
            job.entry.id,
            if job.copy_dispatched { "duplicate" } else { "inventory" },
            sent.saturating_duration_since(job.started).as_millis(),
            job.first_update_delay.map(|d| d.as_millis()),
            identity.saturating_duration_since(sent).as_millis(),
            job.pose_at.unwrap_or(now).saturating_duration_since(sent).as_millis(),
            job.cost_at.unwrap_or(now).saturating_duration_since(sent).as_millis()
        );
        if self.draft_session.batch_ids.contains(&job.entry.id) {
            self.draft_session.batch_finished += 1;
        }
    }

    fn report_completed_batch(&mut self, now: Instant) {
        if self.draft_publishing()
            || self
                .draft_session
                .late
                .iter()
                .any(|j| self.draft_session.batch_ids.contains(&j.entry.id))
        {
            return;
        }
        let Some(book) = self.draft_book.as_ref() else { return };
        if !self.draft_session.batch_ids.is_empty() && self.draft_session.batch_finished == self.draft_session.batch_ids.len() {
            self.draft_session.notice.clear();
        }
        if self.draft_session.batch_ids.len() > 1 {
            let mut local = 0;
            let mut unconfirmed = 0;
            for id in &self.draft_session.batch_ids {
                match book.entry(*id).map(|e| e.status) {
                    Some(DraftStatus::InFlight) => unconfirmed += 1,
                    Some(DraftStatus::Local) => local += 1,
                    _ => {}
                }
            }
            if local > 0 || unconfirmed > 0 {
                self.draft_session.notice = aurora_i18n::tr!(
                    "build-placer-batch-review",
                    confirmed = self.draft_session.batch_finished,
                    unconfirmed = unconfirmed,
                    local = local
                );
            } else if self.draft_session.batch_finished == self.draft_session.batch_ids.len() {
                self.draft_session.notice.clear();
            }
        }
        if !self.draft_publishing()
            && let Some(start) = self.draft_session.batch_started.take()
        {
            log::info!(
                "Scene Builder Make Live: {} placed in {} ms, {} duplicate sends, peak {} outstanding / {} awaiting identity",
                self.draft_session.batch_finished,
                now.saturating_duration_since(start).as_millis(),
                self.draft_session.batch_duplicate_sends,
                self.draft_session.batch_peak_outstanding,
                self.draft_session.batch_peak_unidentified
            );
        }
    }

    // Both the initial and final dimensions need an exact session quote.
    // A duplicate may be born at either size. Keep the larger cost reserved
    // until the simulator has confirmed the final pose, size and cost.
    fn publication_peak_cost(world: &World, samples: &HashMap<Uuid, Sample>, entry: &DraftEntry) -> Option<i32> {
        let sample = samples.get(&entry.item)?;
        if !sample.fresh_rez || world.inventory.items.get(&entry.item)?.asset_id != sample.asset {
            return None;
        }
        let original = sample.quote(sample.authored_size)?;
        let target = sample.quote(sample.authored_size * Vec3::from_array(entry.scale))?;
        i32::try_from(original.max(target)).ok()
    }

    fn cache_compatible_publication(&self, world: &World, now: Instant) -> Option<usize> {
        let book = self.draft_book.as_ref()?;
        let parcel = &self.object_placer.parcel;
        let pool = parcel.display_parcel().map(|(_, pool)| pool);
        let offset = world.region_offset(world.main_region?)?;
        let free = parcel.admission(now).map(|(used, limit)| {
            limit
                .saturating_sub(used)
                .saturating_sub(self.unresolved_publication_cost(world, pool))
        });
        let mut first_compatible = None;
        for (index, id) in self.draft_session.pending.iter().enumerate() {
            let Some(entry) = book.entry(*id).filter(|e| e.status == DraftStatus::Local) else {
                // Let the regular dequeue path discard stale entries.
                if index == 0 {
                    return Some(index);
                }
                continue;
            };
            let Some(cache_cost) = self.preparation.cost_for_publish(world, entry.item, pool) else {
                continue;
            };
            first_compatible.get_or_insert(index);
            if entry.scale != [1.; 3] && self.object_placer.draft_scale_class(world, entry.item) == PlacementScale::Waiting {
                continue;
            }
            // A ready cache-compatible item can still require more LI than is
            // available until the temporary root disappears. Give a smaller
            // ready placement its turn. Dispatch reads the budget again.
            let peak = Self::publication_peak_cost(world, &self.object_placer.samples, entry).unwrap_or(UNMEASURED_HEADROOM);
            if parcel.contains(world, offset + Vec3::from_array(entry.position), now) == Some(false)
                || free.is_some_and(|room| room < cache_cost.saturating_add(peak).saturating_add(UNMEASURED_HEADROOM))
            {
                continue;
            }
            return Some(index);
        }
        // Let the ordinary preflight request fresh parcel information or
        // wait for cleanup if none of the candidates can run immediately.
        first_compatible
    }

    fn choose_serial_publication(&mut self, world: &World, s: &BuildSettings, scene: Option<&Scene>, now: Instant) {
        let session = &self.draft_session;
        if session.pending.len() < 2 || session.lookahead() == 1 {
            return;
        }
        let (Some(book), Some(region)) = (self.draft_book.as_ref(), world.main_region) else {
            return;
        };
        let Some(head) = book.entry(session.pending[0]).filter(|e| e.status == DraftStatus::Local) else {
            return;
        };
        let Some(offset) = world.region_offset(region) else { return };
        if self
            .object_placer
            .parcel
            .contains(world, offset + Vec3::from_array(head.position), now)
            != Some(true)
        {
            return;
        }
        // This choice is only a scheduling hint. Avoid validating every
        // member of several linksets just to count unmet demand. The
        // reservation and dispatch paths still validate the actual donor.
        let has_donor = |item| session.duplicate_seeds.get(&item).is_some_and(|seeds| !seeds.is_empty());
        let head_has_donor = has_donor(head.item);
        let pending = || session.pending.iter().take(session.lookahead()).filter_map(|id| book.entry(*id));
        let mut demand = HashMap::<Uuid, usize>::new();
        for entry in pending().filter(|e| e.status == DraftStatus::Local) {
            *demand.entry(entry.item).or_default() += 1;
        }
        // A delayed first rez is still being observed. Prefer another item
        // while it can become a donor, retaining the ordinary recovery path
        // if no independent work can run.
        let in_progress = |item| session.late.iter().any(|job| job.entry.item == item);
        let rank = |e: &DraftEntry| {
            if in_progress(e.item) {
                0
            } else {
                demand.get(&e.item).copied().unwrap_or(0)
            }
        };
        // With no foreground reservation this is an opportunity to create
        // one missing donor. Singletons keep their place behind a ready copy.
        let mut best = (0, if head_has_donor { 1 } else { rank(head) });
        for (index, id) in session.pending.iter().take(session.lookahead()).enumerate().skip(1) {
            let Some(e) = book.entry(*id).filter(|e| e.status == DraftStatus::Local) else {
                continue;
            };
            let score = rank(e);
            if score <= best.1
                || has_donor(e.item)
                || (e.scale != [1.; 3] && self.object_placer.draft_scale_class(world, e.item) != PlacementScale::Ready)
                || self
                    .object_placer
                    .parcel
                    .contains(world, offset + Vec3::from_array(e.position), now)
                    != Some(true)
                || crate::app::inventory_drag::placer_cargo(world, e.item).is_none()
                || self
                    .publication_surface(world, s, scene, offset + Vec3::from_array(e.position))
                    .is_none()
            {
                continue;
            }
            best = (index, score);
        }
        self.draft_session.promote_pending(best.0);
    }

    fn reserve_publication_for_overlap(&mut self, world: &World, s: &BuildSettings, job: &Publication, now: Instant) -> bool {
        if self.draft_session.settling.len() >= MAX_SETTLING
            || self.draft_session.held
            || self.preparing_previews()
            || job.stage.max_li.is_some()
        {
            return false;
        }
        let Some(&head) = self.draft_session.pending.front() else {
            return false;
        };
        if self.draft_session.missed_overlap.is_some_and(|(source, first, at)| {
            source == job.entry.id && first == head && now.saturating_duration_since(at) < Duration::from_millis(100)
        }) {
            return false;
        }
        let Some(r) = job.stage.receipt.as_ref() else { return false };
        if !job.copy_dispatched && r.asset.is_nil() && r.confirmed_cost.is_none() {
            return false;
        }
        let Some(sample) = job.stage.samples.get(&r.item) else {
            return false;
        };
        let target_size = sample.authored_size * Vec3::from_array(job.entry.scale);
        let Some(cost) = Self::publication_peak_cost(world, &job.stage.samples, &job.entry) else {
            return false;
        };
        let Some(off) = world.region_offset(r.handle) else { return false };
        let budget = &self.object_placer.parcel;
        let Some((used, limit)) = budget.admission(now) else { return false };
        let minimum = used.max(r.baseline.saturating_add(cost));
        let ready = if let Some(o) = Self::preview_index(world, r).and_then(|i| world.objects.get(i)) {
            // Rotation/translation echoes at already budgeted dimensions can
            // settle alongside other births. A new stretch needs a final quote.
            let reserved_move = r.publication_reserve.is_some() && budget.contains(world, off + o.position, now) == Some(true);
            let exact_pose = job.pose_at.is_some()
                && !world.objects.awaiting_transform(o.key)
                && o.position.abs_diff_eq(Vec3::from_array(job.entry.position), 0.002)
                && o.rotation.dot(Quat::from_array(job.entry.rotation)).abs() >= 0.99999;
            r.cost_tag.is_some()
                && r.awaiting_size.is_none()
                && r.last_pose.is_some()
                && same_dimensions(o.scale, target_size)
                && (reserved_move || exact_pose)
        } else {
            // Unlike inventory RezObject, ObjectDuplicate has a fixed destination
            // and known birth dimensions. Only disjoint, verified duplicates may
            // be outstanding together. Recheck the next donor before dispatch.
            r.root.is_none() && job.copy_dispatched && r.publication_reserve.is_some() && budget.fresh_for_publication(now)
        };
        if !ready
            || r.disputed
            || r.cancelled
            || budget.parcel_id(now) != Some(r.origin_parcel)
            || budget.owner_pool(now) != Some(r.origin_pool)
        {
            return false;
        }
        let Some(book) = &self.draft_book else { return false };
        let mut inventory = None;
        let mut duplicate = None;
        for (index, id) in self.draft_session.pending.iter().take(self.draft_session.lookahead()).enumerate() {
            let Some(next) = book.entry(*id).filter(|e| e.status == DraftStatus::Local) else {
                continue;
            };
            let Some(next_cost) = Self::publication_peak_cost(world, &self.object_placer.samples, next) else {
                continue;
            };
            let target = Vec3::from_array(next.position);
            if limit.saturating_sub(minimum) < next_cost.saturating_add(UNMEASURED_HEADROOM)
                || budget.contains(world, off + target, now) != Some(true)
                || book
                    .line_for_member(*id)
                    .and_then(|l| l.source.as_ref())
                    .map_or(self.object_placer.max_li, |s| s.max_li)
                    .is_some()
            {
                continue;
            }
            let jobs = || std::iter::once(job).chain(self.draft_session.settling.iter());
            // A known UUID permits distinct placements to settle together.
            // Unidentified copies must be disjoint from *every* such birth.
            if jobs().any(|other| {
                other.stage.receipt.as_ref().is_none_or(|r| {
                    r.root.is_none()
                        && (!other.copy_dispatched
                            || Vec3::from_array(other.entry.position).distance(target) <= 2. * super::COPY_CONTACT_RADIUS)
                })
            }) {
                continue;
            }
            if self.publication_copy(world, s, &self.object_placer, next, r.handle).is_some() {
                duplicate = Some((index, next_cost));
                break;
            }
            // An independent measured inventory birth is admissible only
            // after earlier foreground roots are known. A pending donor for
            // this item should finish before another inventory rez is sent.
            if inventory.is_none()
                && jobs().all(|other| other.entry.item != next.item && other.stage.receipt.as_ref().is_some_and(|r| r.root.is_some()))
                && !self.draft_session.late.iter().any(|other| other.entry.item == next.item)
                && self
                    .object_placer
                    .samples
                    .get(&next.item)
                    .is_some_and(|sample| !sample.asset.is_nil())
            {
                inventory = Some((index, next_cost));
            }
        }
        let Some((index, next_cost)) = duplicate.or(inventory) else {
            // A busy scene can render hundreds of frames while a receipt is
            // outstanding. Avoid repeating failed donor/linkset scans each frame.
            self.draft_session.missed_overlap = Some((job.entry.id, head, now));
            return false;
        };
        self.draft_session.missed_overlap = None;
        self.draft_session.promote_pending(index);
        let budget = &mut self.object_placer.parcel;
        if !job
            .size_at
            .is_some_and(|at| budget.observed_publication(r.origin_pool, r.origin_parcel, minimum, at, now))
        {
            if r.publication_reserve.is_some() {
                budget.reserve_publication(r.origin_pool, minimum, now);
            } else {
                budget.record_pool_commit(r.origin_pool, minimum, now);
            }
        }
        log::debug!(
            "Scene Builder Make Live reserved {} LI for {}, next estimate {} LI; {} outstanding (identified={})",
            cost,
            job.entry.id,
            next_cost,
            self.draft_session.settling.len() + 1,
            r.root.is_some()
        );
        true
    }

    /// Timestamp dispatch after the durable entry is written, before handing
    /// the command to the network. Keep packet arrival and send in the same clock.
    pub(crate) fn note_draft_inventory_dispatch(&mut self, item: Uuid, handle: RegionHandle) {
        if let Some(job) = self.draft_session.active.as_mut()
            && job.entry.item == item
            && job.submitted
            && let Some(r) = job.stage.receipt.as_mut()
            && r.handle == handle
            && r.copy_birth.is_none()
            && r.root.is_none()
        {
            let sent = Instant::now();
            job.dispatched_at = Some(sent);
            r.sent_at = sent;
            self.draft_session.record_dispatch(false);
        }
    }

    /// Consume the exact queued copy command once. Only this pre-send point
    /// can prove that no birth occurred and safely reset the durable marker.
    pub(crate) fn dispatch_draft_copy(&mut self, world: &World, s: &BuildSettings, cmd: &BuildCmd, allowed: bool) -> bool {
        let BuildCmd::Duplicate {
            placement_source: Some(source),
            handle,
            local_ids,
            offset,
            ..
        } = cmd
        else {
            return allowed;
        };
        let Some(job) = self.draft_session.active.as_ref().filter(|j| j.submitted && !j.copy_dispatched) else {
            return false;
        };
        let Some(r) = job.stage.receipt.as_ref() else { return false };
        let Some(copy) = r.copy_birth else { return false };
        if r.handle != *handle || copy.source != *source || local_ids.as_slice() != [copy.local_id] || copy.offset != *offset {
            return false;
        }
        let context = self.draft_context_matches(world) && world.main_region == Some(*handle);
        let validated = || {
            let seed = self
                .draft_session
                .duplicate_seeds
                .get(&job.entry.item)?
                .iter()
                .find(|d| d.root == *source)?;
            let sample = job.stage.samples.get(&job.entry.item)?;
            self.checked_donor(world, s, sample, &job.entry, *handle, seed)
        };
        let valid = context && allowed && validated().is_some_and(|current| current.local_id == copy.local_id && current.offset == *offset);
        if valid {
            let job = self.draft_session.active.as_mut().unwrap();
            job.copy_dispatched = true;
            let sent = Instant::now();
            job.dispatched_at = Some(sent);
            let receipt = job.stage.receipt.as_mut().unwrap();
            receipt.sent_at = sent;
            for other in self
                .draft_session
                .settling
                .iter_mut()
                .filter_map(|j| j.stage.receipt.as_mut())
                .filter(|r| r.root.is_none())
            {
                other.ambiguous_alerts = true;
                receipt.ambiguous_alerts = true;
            }
            self.draft_session.record_dispatch(true);
            return true;
        }

        let id = job.entry.id;
        let item = job.entry.item;
        // A changed world seed can fall back to the unchanged inventory item.
        // A blocked command or changed inventory row leaves the edit local.
        let can_fallback = allowed
            && context
            && !self.draft_session.held
            && !world.rlva.has("showinv")
            && !world.rlva_drops_picks()
            && world.rlva_can_rez(None)
            && crate::app::inventory_drag::placer_cargo(world, item).is_some()
            && world.inventory.items.get(&item).is_some_and(|it| it.asset_id == r.asset)
            && (!r.asset.is_nil()
                || world
                    .inventory
                    .items
                    .changed_since(r.inventory_revision)
                    .is_some_and(|mut ids| !ids.any(|changed| changed == item)));
        if let Some(book) = self.draft_book.as_mut() {
            match book.reset_unsubmitted(id) {
                Ok(()) if can_fallback => {
                    self.draft_session.active = None;
                    if let Some(donors) = self.draft_session.duplicate_seeds.get_mut(&item) {
                        donors.retain(|d| d.root != *source);
                    }
                    self.draft_session.pending.push_front(id);
                }
                Ok(()) => self.pause_draft(aurora_i18n::tr!("arrange-draft-paused")),
                Err(error) => self.pause_draft(&aurora_i18n::tr!("arrange-draft-open-error", error = error.to_string())),
            }
        }
        false
    }

    fn publication_copy(
        &self,
        world: &World,
        s: &BuildSettings,
        stage: &ObjectPlacer,
        entry: &DraftEntry,
        region: u64,
    ) -> Option<CopyBirth> {
        let donors = self.draft_session.duplicate_seeds.get(&entry.item)?;
        let sample = stage.samples.get(&entry.item)?;
        let size = sample.authored_size * Vec3::from_array(entry.scale);
        let rotation = Quat::from_array(entry.rotation);
        // Newest first for equal candidates; an exact pose avoids all
        // post-birth transforms, and a size match avoids a second LI quote.
        let score =
            |seed: &DuplicateSeed| 2 * u8::from(same_dimensions(seed.size, size)) + u8::from(seed.rotation.dot(rotation).abs() >= 0.99999);
        let mut best = None;
        let mut best_score = None;
        for seed in donors.iter().rev() {
            let rank = score(seed);
            if best_score.is_some_and(|previous| previous >= rank) {
                continue;
            }
            if let Some(copy) = self.checked_donor(world, s, sample, entry, region, seed) {
                if rank == 3 {
                    return Some(copy);
                }
                best = Some(copy);
                best_score = Some(rank);
            }
        }
        best
    }

    fn checked_donor(
        &self,
        world: &World,
        s: &BuildSettings,
        sample: &Sample,
        entry: &DraftEntry,
        region: u64,
        seed: &DuplicateSeed,
    ) -> Option<CopyBirth> {
        let asset = world.inventory.items.get(&entry.item)?.asset_id;
        let index = world.objects.index_of_uuid(&seed.root)?;
        let o = world.objects.get(index)?;
        let props = self.props.get(&seed.root)?;
        let source_position = o.position + world.region_offset(region)?;
        let unchanged = !asset.is_nil()
            || world
                .inventory
                .items
                .changed_since(seed.inventory_revision)
                .is_some_and(|mut ids| !ids.any(|id| id == entry.item));
        if !unchanged
            || asset != seed.asset
            || sample.asset != asset
            || !sample.fresh_rez
            || o.key.region != region
            || o.parent_id != 0
            || o.created_selected != Some(seed.created_selected)
            || world.objects.awaiting_transform(o.key)
            || !props.full
            || props.object_id != seed.root
            || props.owner_id != world.agent_id
            || !props.from_task_id.is_nil()
            || props.inventory_serial != seed.inventory_serial
            || (!o.owner_id.is_nil() && o.owner_id != world.agent_id)
            || !crate::build::copyable_object(world, index)
            || !world.rlva_can_delete_or_return(index)
            || !world.rlva_can_place_at(source_position)
            || s.select_limit()
                .into_iter()
                .chain(world.rlva_select_limit())
                .any(|r| source_position.distance(world.agent.position) > r)
            || !same_dimensions(o.scale, seed.size)
            || !o.position.abs_diff_eq(seed.position, 0.002)
            || o.rotation.dot(seed.rotation).abs() < 0.99999
            || member_versions(world, index) != seed.members
        {
            return None;
        }
        // Duplicating a larger, previously stretched copy must not admit a
        // different-sized birth into a parcel budgeted for the authored asset.
        let target_size = sample.authored_size * Vec3::from_array(entry.scale);
        if !same_dimensions(o.scale, sample.authored_size) && !same_dimensions(o.scale, target_size) {
            return None;
        }
        Some(CopyBirth {
            source: seed.root,
            local_id: o.key.local_id,
            offset: Vec3::from_array(entry.position) - o.position,
            rotation: o.rotation,
            size: o.scale,
            authored_rotation: sample.authored_rotation,
            authored_size: sample.authored_size,
        })
    }

    /// A saved root is a final transform, often above or inside its original support.
    /// Start an inventory rez on a received surface at the same parcel XY. Only the
    /// identified simulator root may then be moved to the saved position.
    fn publication_surface(&self, world: &World, s: &BuildSettings, scene: Option<&Scene>, root: Vec3) -> Option<SurfaceHit> {
        let eligible = |hit: &SurfaceHit| {
            let distance = hit.point.distance(world.agent.position);
            world.rlva_can_place_at(hit.point)
                && s.select_limit().into_iter().chain(world.rlva_select_limit()).all(|r| distance <= r)
                && scene.is_none_or(|view| distance.min(hit.point.distance(self.cam.eye)) <= view.draw_distance)
        };
        let land = terrain(world, root).filter(&eligible);
        if land.is_some_and(|h| (h.point.z - root.z).abs() <= 1.) {
            return land;
        }
        // A sky platform can be within reach even when the terrain below is outside
        // the simulator interest area. Avoid synthetic viewer geometry as a target.
        scene
            .and_then(|view| GroupSurfaces::default().below(world, view, root, SurfaceMode::Scene, &HashSet::new()))
            .filter(eligible)
            .filter(|hit| {
                hit.target
                    .is_none_or(|i| world.objects.get(i).is_some_and(|o| !o.full_id.is_nil() && !o.is_client_preview()))
            })
            .or(land)
    }

    fn advance_saved_pose(
        &mut self,
        world: &World,
        s: &BuildSettings,
        scene: Option<&Scene>,
        now: Instant,
        (region, root): (u64, Vec3),
        job: &mut Publication,
        can_commit: bool,
    ) -> Step {
        let id = job.entry.item;
        let mut aim = Aim {
            item: id,
            root,
            contact: root,
            normal: Vec3::Z,
            support: None,
            turn: Quat::IDENTITY,
            rotation: Some(Quat::from_array(job.entry.rotation)),
            size: ORIGINAL,
            axes: AxisEdits::default(),
        };
        if !job.submitted {
            self.object_placer.sync_inventory(world);
        }
        if !job.submitted && job.entry.scale != [1.; 3] {
            let class = self.object_placer.draft_scale_class(world, id);
            if class != PlacementScale::Ready {
                self.status = match class {
                    PlacementScale::Linked => aurora_i18n::tr!("placer-scale-linked"),
                    PlacementScale::NativeGrass => aurora_i18n::tr!("placer-scale-grass"),
                    PlacementScale::Restricted => aurora_i18n::tr!("placer-scale-restricted"),
                    _ => aurora_i18n::tr!("arrange-live-measure-unavailable"),
                }
                .to_owned();
                return Step::SkipResize;
            }
            let target = self.object_placer.samples[&id].authored_size * Vec3::from_array(job.entry.scale);
            if world.prim_limits().clamp3(target) != target {
                self.status = aurora_i18n::tr!("placer-size-outside-region").into();
                return Step::SkipResize;
            }
            aim.axes = AxisEdits::exact(target);
        }
        self.object_placer.aim = Some(aim);
        if job.submitted {
            // A simulator-echoed scale can release its tagged cost request
            // immediately. Never use the optimistic local transform as an echo.
            if let Some(r) = self.object_placer.receipt.as_mut()
                && let Some(size) = r.awaiting_size
                && let Some(o) = Self::preview_index(world, r).and_then(|i| world.objects.get(i))
                && !world.objects.awaiting_transform(o.key)
                && same_dimensions(o.scale, size)
            {
                r.next_probe = now;
            }
            // Identity and size echoes invalidate the old parcel reading.
            // Process them before requesting its replacement to avoid
            // discarding a request sent earlier in this same frame.
            self.update_placer_receipt(world, now);
        }
        // An unidentified observer has no pose to apply. Tracking its parcel
        // every frame could continuously invalidate a different foreground pick.
        let needs_parcel = !job.background || self.object_placer.receipt.as_ref().is_some_and(|r| r.root.is_some());
        let other_parcel = job.background && self.draft_publishing() && self.object_placer.parcel.contains(world, root, now) != Some(true);
        if !other_parcel
            && needs_parcel
            && let Some(command) = self.object_placer.parcel.track(world, Some(root), now)
        {
            self.send(command);
        }
        if !job.submitted {
            // The normal placement tool is parked in job.stage during this
            // call. Another gesture could have taken its lane during preflight.
            if job.stage.receipt.is_some()
                || job.stage.history.busy()
                || job.stage.history.replay_receipt().is_some()
                || self.pending_create.is_some()
                || job.stage.next_preview.is_some_and(|until| now < until)
            {
                return job.waiting("another world operation", now);
            }
            let Some((used, maximum)) = self.object_placer.parcel.admission(now) else {
                return job.waiting("parcel preflight", now);
            };
            if self.draft_session.late.len() + self.draft_session.settling.len() > MAX_SETTLING {
                job.deadline = now + REPLY_TIMEOUT;
                return job.waiting("outstanding publication limit", now);
            }
            let reserve = self.unresolved_publication_cost(world, self.object_placer.parcel.owner_pool(now));
            if reserve > 0 {
                let peak = Self::publication_peak_cost(world, &self.object_placer.samples, &job.entry).unwrap_or(UNMEASURED_HEADROOM);
                if maximum.saturating_sub(used) < reserve.saturating_add(peak).saturating_add(UNMEASURED_HEADROOM) {
                    if !self.draft_session.late.is_empty() {
                        job.deadline = now + REPLY_TIMEOUT;
                        return job.waiting("outstanding parcel charge", now);
                    }
                    self.status = aurora_i18n::tr!("placer-needs-room").into();
                    return Step::Stop;
                }
            }
            if self.preparing_previews() {
                // Charge every compatible cache birth until its confirmed removal,
                // even when an earlier parcel reading already includes it.
                let pool = self.object_placer.parcel.owner_pool(now);
                let cache = self.preparation.cost_for_publish(world, id, pool);
                let peak = Self::publication_peak_cost(world, &self.object_placer.samples, &job.entry).unwrap_or(UNMEASURED_HEADROOM);
                if !cache.is_some_and(|samples| {
                    maximum.saturating_sub(used)
                        >= samples
                            .saturating_add(reserve)
                            .saturating_add(peak)
                            .saturating_add(UNMEASURED_HEADROOM)
                }) {
                    job.deadline = now + REPLY_TIMEOUT;
                    return job.waiting("verified cache cleanup or parcel headroom", now);
                }
            }
            self.object_placer.parcel.leave_surface();
            let before = self.out.len();
            let lookup = Instant::now();
            let copy = (!self.prepare_waits_for_identity())
                .then(|| self.publication_copy(world, s, &self.object_placer, &job.entry, region))
                .flatten();
            let lookup_us = lookup.elapsed().as_micros();
            if let Some(previous) = self.draft_session.settling.back() {
                // Revalidate the proposed successor against a fresh parcel
                // reading. Selection changes, donor loss, or other builders
                // consuming capacity return us to serial operation.
                let budget = &self.object_placer.parcel;
                let cost = Self::publication_peak_cost(world, &self.object_placer.samples, &job.entry);
                let space = budget.admission(now).map(|(used, max)| max.saturating_sub(used));
                let stays_in_pool = previous
                    .stage
                    .receipt
                    .as_ref()
                    .is_some_and(|r| budget.parcel_id(now) == Some(r.origin_parcel) && budget.owner_pool(now) == Some(r.origin_pool));
                // Hidden-ID inventory requires verified donor provenance;
                // an immutable asset with an exact quote may also rez directly.
                let same_asset = self.object_placer.samples.get(&id).is_some_and(|sample| {
                    sample.fresh_rez
                        && !sample.asset.is_nil()
                        && world.inventory.items.get(&id).is_some_and(|row| row.asset_id == sample.asset)
                });
                let disjoint = self.draft_session.settling.iter().all(|other| {
                    other.stage.receipt.as_ref().is_some_and(|r| {
                        r.root.is_some()
                            || (copy.is_some()
                                && other.copy_dispatched
                                && Vec3::from_array(other.entry.position).distance(Vec3::from_array(job.entry.position))
                                    > 2. * super::COPY_CONTACT_RADIUS)
                    })
                });
                if !disjoint
                    || previous.reserved_next != Some(job.entry.id)
                    || (copy.is_none() && !same_asset)
                    || !stays_in_pool
                    || self.object_placer.max_li.is_some()
                    || !cost
                        .zip(space)
                        .is_some_and(|(cost, room)| room >= cost.saturating_add(UNMEASURED_HEADROOM))
                {
                    return job.waiting("verified source or parcel headroom", now);
                }
            }
            let peak = Self::publication_peak_cost(world, &self.object_placer.samples, &job.entry)
                .filter(|_| copy.is_some() || self.object_placer.samples.get(&id).is_some_and(|sample| !sample.asset.is_nil()));
            if !job.refreshed_preflight
                && !self.draft_session.pending.is_empty()
                && self.object_placer.max_li.is_none()
                && peak.is_some_and(|cost| maximum.saturating_sub(used) >= cost.saturating_add(UNMEASURED_HEADROOM))
                && !self.object_placer.parcel.fresh_for_publication(now)
            {
                // Starting a second batch from an idle report should refresh once,
                // instead of committing its first known donor to the serial path.
                job.refreshed_preflight = true;
                self.object_placer.parcel.await_refresh();
                return job.waiting("fresh parcel reading for the batch", now);
            }
            if copy.is_none() {
                let donors = self.draft_session.duplicate_seeds.get(&id).map_or(0, |seeds| seeds.len());
                let reason = if donors == 0 { "no confirmed donor" } else { "no eligible donor" };
                log::debug!(
                    "Scene Builder Make Live {} using inventory: {reason} ({donors} candidates)",
                    job.entry.id
                );
            }
            let support = Instant::now();
            let birth = if let Some(copy) = copy {
                PlacementBirth::Duplicate(copy)
            } else {
                let Some(hit) = self.publication_surface(world, s, scene, root) else {
                    self.status = aurora_i18n::tr!("arrange-draft-birth-surface").into();
                    return Step::Stop;
                };
                aim.contact = hit.point;
                aim.normal = hit.normal;
                if let Some(index) = hit.target {
                    let Some(object) = world.objects.get(index) else {
                        return Step::Stop;
                    };
                    let Some(bounds) = bounds_of(world, &[object.key], true, now) else {
                        return Step::Stop;
                    };
                    // RayEnd is extended by the encoder through the picked target. Span
                    // this prim's rotated bounds in both directions: the physical support
                    // can be a thin plane at the base of a tall rendered mesh.
                    let half_z = (bounds.rotation.inverse() * Vec3::Z).abs().dot(bounds.half);
                    let span = (hit.point.z - bounds.center.z).abs() + half_z + 0.5;
                    aim.support = Some(object.full_id);
                    PlacementBirth::ObjectSurface {
                        ray_start: hit.point + Vec3::Z * span,
                        bounds_z: [bounds.center.z - half_z - 0.5, bounds.center.z + half_z + 0.5],
                    }
                } else {
                    PlacementBirth::Terrain
                }
            };
            let same_target = self.unresolved_draft_submission()
                && self.draft_book.as_ref().is_some_and(|b| {
                    b.entries().iter().any(|other| {
                        other.status == DraftStatus::InFlight
                            && !self.foreground_owns(other.id)
                            && other.item == id
                            && Vec3::from_array(other.position).distance(Vec3::from_array(job.entry.position)) <= 2. * COPY_CONTACT_RADIUS
                    })
                });
            if same_target
                || self.same_item_conflict(
                    world,
                    id,
                    aim.contact - world.region_offset(region).unwrap(),
                    copy.is_some(),
                    false,
                    now,
                )
            {
                self.status = aurora_i18n::tr!("arrange-draft-uncertain").into();
                return Step::Stop;
            }
            let support_us = support.elapsed().as_micros();
            let prepare = Instant::now();

            self.send_placement_birth(world, s, aim, region, now, birth, peak);
            log::debug!(
                "Scene Builder Make Live {} local preparation: donor lookup {} us, support {} us, request {} us",
                job.entry.id,
                lookup_us,
                support_us,
                prepare.elapsed().as_micros()
            );
            if self.object_placer.receipt.is_none() {
                if self.status.is_empty() {
                    self.status = aurora_i18n::tr!("arrange-draft-ineligible").into();
                }
                return Step::Stop;
            }
            // request_preview only appends to this unsent command vector.
            // No rez may escape if disk persistence fails.
            let mut local_contact = Vec3::from_array(job.entry.position) + (aim.contact - root);
            let floor = self.object_placer.receipt.as_ref().and_then(|r| r.birth_column).map(|[low, high]| {
                local_contact.z += high - aim.contact.z;
                local_contact.z - (high - low)
            });
            let journal_started = Instant::now();
            let competing = self.unresolved_draft_submission();
            if let Err(e) = self
                .draft_book
                .as_mut()
                .unwrap()
                .begin_publish_at(job.entry.id, local_contact.to_array(), floor)
            {
                self.out.truncate(before);
                self.object_placer.receipt = None;
                self.status = aurora_i18n::tr!("arrange-draft-open-error", error = e.to_string());
                return Step::Stop;
            }
            log::debug!(
                "Scene Builder Make Live {} journal pre-send {} us",
                job.entry.id,
                journal_started.elapsed().as_micros()
            );
            let receipt = self.object_placer.receipt.as_mut().unwrap();
            receipt.publication_id = Some(job.entry.id);
            receipt.guard_other_publications |= competing;
            receipt.ambiguous_alerts |= self.preparation.mark_cache_alert_overlap() || competing;
            job.submitted = true;
            job.deadline = now + REPLY_TIMEOUT;
            return job.waiting("object identity", now);
        }
        let p = &self.object_placer;
        let Some(r) = &p.receipt else {
            self.status = aurora_i18n::tr!("arrange-draft-uncertain").into();
            return Step::Stop;
        };
        if r.cancelled
            || r.disputed
            || (p.retry_on_click.is_some() && (!job.background || r.root.is_some() || r.fresh_rez_refusal(world).is_some()))
        {
            self.status = r
                .fresh_rez_refusal(world)
                .unwrap_or_else(|| aurora_i18n::tr!("arrange-draft-uncertain"))
                .to_owned();
            return Step::Stop;
        }
        let Some(root_id) = r.root else {
            return job.waiting("object identity", now);
        };
        if job.identity_at.is_none() {
            // Record the verified UUID before changing its pose. An interrupted
            // operation can be inspected after relog without another rez.
            let journal_started = Instant::now();
            if let Err(error) = self.draft_book.as_mut().unwrap().identify_publish(job.entry.id, root_id) {
                self.status = aurora_i18n::tr!("arrange-draft-open-error", error = error.to_string());
                return Step::Stop;
            }
            log::debug!(
                "Scene Builder Make Live {} identified root {root_id}; journal {} us",
                job.entry.id,
                journal_started.elapsed().as_micros()
            );
            job.deadline = now + REPLY_TIMEOUT;
            job.identity_at = Some(now);
            job.dispatched_at.get_or_insert(r.sent_at);
            job.first_update_delay = Self::preview_index(world, r)
                .and_then(|i| world.objects.get(i))
                .and_then(|o| o.created_selected)
                .map(|arrival| arrival.saturating_duration_since(r.sent_at));
        }
        if other_parcel {
            // The UUID is already journaled. Do not switch the shared parcel
            // selector away from a foreground send or apply a foreign reading.
            return job.waiting("foreground parcel", now);
        }
        if r.confirmed_cost.is_some() {
            job.cost_at.get_or_insert(now);
        }
        let Some(sample) = p.samples.get(&id) else {
            return job.waiting("authored properties", now);
        };
        let size = sample.authored_size * Vec3::from_array(job.entry.scale);
        if let Some(o) = Self::preview_index(world, r).and_then(|i| world.objects.get(i)) {
            if r.awaiting_size.is_some() || !same_dimensions(o.scale, size) {
                job.size_at = None;
            } else if !world.objects.awaiting_transform(o.key) {
                job.size_at.get_or_insert(now);
            }
        }
        aim.axes = AxisEdits::exact(size);
        self.object_placer.aim = Some(aim);
        if let Some(r) = self.object_placer.receipt.as_mut()
            && r.last_pose.is_none()
            && let Some(o) = Self::preview_index(world, r).and_then(|i| world.objects.get(i))
            && !world.objects.awaiting_transform(o.key)
            && o.position == Vec3::from_array(job.entry.position)
            && o.rotation.dot(Quat::from_array(job.entry.rotation)).abs() >= 0.9999999
            && same_dimensions(o.scale, size)
        {
            r.last_pose = Some((o.position, Quat::from_array(job.entry.rotation), size, r.sent_at));
        }
        if !self.follow_placement_pose(world, aim, now, true, true) {
            if self.object_placer.receipt.as_ref().is_none_or(|r| r.disputed || r.cancelled) {
                return Step::Stop;
            }
            return job.waiting("pose", now);
        }
        let receipt = self.object_placer.receipt.as_ref().unwrap();
        let Some(obj) = Self::preview_index(world, receipt).and_then(|i| world.objects.get(i)) else {
            return job.waiting("object update", now);
        };
        let sent_this_tick = receipt.last_pose.is_some_and(|(_, _, _, t)| t == now);
        if sent_this_tick
            || world.objects.awaiting_transform(obj.key)
            || receipt.awaiting_size.is_some()
            || !obj.position.abs_diff_eq(Vec3::from_array(job.entry.position), 0.002)
            || obj.rotation.dot(Quat::from_array(job.entry.rotation)).abs() < 0.99999
            || !same_dimensions(obj.scale, size)
        {
            return job.waiting("pose echo", now);
        }
        if job.pose_at.is_none() {
            job.pose_at = Some(now);
            // This UUID reached its saved pose. Slow cost/parcel replies get a
            // separate bounded window, granted once on the observed transition.
            job.deadline = now + ACCOUNTING_TIMEOUT;
        }
        if receipt.confirmed_cost.is_none() {
            return job.waiting("object LI", now);
        }
        if self.object_placer.parcel.admission(now).is_none() {
            return job.waiting("parcel accounting", now);
        }
        if !can_commit {
            return job.waiting("earlier confirmation", now);
        }
        self.keep_placer_copy_after_observation(world, aim, now, job.size_at);
        Step::Finished(root_id)
    }
}

#[cfg(test)]
mod scheduling_tests {
    use super::*;

    #[test]
    fn scene_builder_make_live_bounds_bypasses_of_the_same_pending_row() {
        let mut session = DraftSession::default();
        let head = Uuid::new_v4();
        session.pending.push_back(head);
        for _ in 0..MAX_FRONT_BYPASSES {
            let newcomer = Uuid::new_v4();
            session.pending.push_back(newcomer);
            assert!(session.lookahead() > 1);
            session.promote_pending(1);
            assert_eq!(session.pending.pop_front(), Some(newcomer));
        }
        assert_eq!(session.lookahead(), 1);
        assert_eq!(session.pending.pop_front(), Some(head));
        session.pending.push_back(Uuid::new_v4());
        assert_eq!(session.lookahead(), PUBLISH_LOOKAHEAD);
    }
}

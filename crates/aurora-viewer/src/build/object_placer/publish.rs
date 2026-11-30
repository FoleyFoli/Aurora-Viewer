//! The edit document contains only local entries. This queue is the single
//! bridge from a saved entry to an inventory rez. It is deliberately volatile:
//! reconnecting can reopen a plan but cannot restart a submission.
use super::*;
use crate::build::local_draft::{DraftBook, DraftEntry, DraftStatus};
use crate::scene::arrange_preview::PreviewInstance;
use std::collections::VecDeque;

#[derive(Default)]
pub(in crate::build) struct DraftSession {
    account: Option<(Uuid, String)>,
    region: Option<RegionHandle>,
    identity: Option<Uuid>,
    pub(in crate::build) tried_open: bool,
    new_region: bool,
    pub(in crate::build) notice: String,
    pub(in crate::build) finalize_after_edits: bool,
    pending: VecDeque<Uuid>,
    active: Option<Publication>,
    pub(in crate::build) held: bool,
    duplicate_seeds: HashMap<Uuid, DuplicateSeed>,
    known_roots: HashMap<Uuid, Uuid>,
    searched_roots: HashMap<Uuid, Instant>,
}

/// Only roots confirmed in this queue can supply a subsequent copy. An edit,
/// kill, replaced inventory row, or changed linkset invalidates a seed.
struct DuplicateSeed {
    root: Uuid,
    asset: Uuid,
    position: Vec3,
    rotation: Quat,
    size: Vec3,
    inventory_serial: i16,
    inventory_revision: u64,
    members: Vec<(Uuid, u64)>,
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

fn member_versions(world: &World, index: usize) -> Vec<(Uuid, u64)> {
    let mut members: Vec<_> = crate::build::linking::members(world, index)
        .into_iter()
        .filter_map(|i| world.objects.get(i).map(|o| (o.full_id, o.full_update_serial)))
        .collect();
    members.sort_unstable();
    members
}

struct Publication {
    entry: DraftEntry,
    stage: Box<ObjectPlacer>,
    deadline: Instant,
    submitted: bool,
    copy_dispatched: bool,
}

enum Step {
    Wait,
    Finished(Uuid),
    Stop,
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
            state.notice.clear();
            state.held = false;
            state.finalize_after_edits = false;
            state.tried_open = false;
            state.new_region = false;
            state.duplicate_seeds.clear();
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
        self.draft_session.pending.clear();
        self.draft_session.held = true;
        self.draft_session.finalize_after_edits = false;
        self.draft_session.duplicate_seeds.clear();
        self.draft_session.tried_open = false;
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

    pub(in crate::build) fn draft_accepts_cost(&self, id: Uuid, tag: u64) -> bool {
        self.draft_session
            .active
            .as_ref()
            .is_none_or(|job| job.stage.accepts_cost_reply(id, tag))
    }

    pub(in crate::build) fn draft_waiting_for_identity(&self) -> bool {
        self.draft_session
            .active
            .as_ref()
            .and_then(|j| j.stage.receipt.as_ref())
            .is_some_and(|r| r.root.is_none())
    }

    pub(in crate::build) fn interrupt_draft_identity(&mut self) {
        if self.draft_session.active.as_ref().is_some_and(|job| !job.submitted) {
            // A parcel reply can arrive after an unrelated selected rez. The
            // isolated stage must not admit a second, indistinguishable birth.
            self.pause_draft(aurora_i18n::tr!("arrange-draft-paused"));
        } else if self.draft_waiting_for_identity() {
            self.pause_draft(aurora_i18n::tr!("arrange-draft-uncertain"));
        }
    }

    pub(crate) fn draft_publishing(&self) -> bool {
        self.draft_session.active.is_some() || !self.draft_session.pending.is_empty()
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
        let show_aims = self.aims_visible(world);
        for saved in book.entries() {
            let e = self.draft_gizmo.preview(saved);
            if !(show_aims && self.line_replaces_preview(e.id))
                && !matches!(e.status, DraftStatus::Published(_))
                && Some(e.id) != visible_world
            {
                out.push(PreviewInstance {
                    entry_id: (e.status == DraftStatus::Local).then_some(e.id),
                    saved_local: e.status == DraftStatus::Local,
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

    pub(crate) fn set_finalize_after_edits(&mut self, on: bool) {
        self.draft_session.finalize_after_edits = on;
        if on && !self.unresolved_draft_submission() {
            self.draft_session.held = false;
        }
    }

    pub(crate) fn entry_queued_for_publish(&self, id: Uuid) -> bool {
        self.draft_session.active.as_ref().is_some_and(|job| job.entry.id == id) || self.draft_session.pending.contains(&id)
    }

    pub(crate) fn finalize_line_edit(&mut self, world: &World, members: &[Uuid]) {
        self.finalize_local_edit(world, members);
    }

    pub(crate) fn finalize_local_edit(&mut self, world: &World, members: &[Uuid]) {
        if self.local_mode && self.draft_session.finalize_after_edits {
            self.submit_live_entries(world, members);
        }
    }

    pub(crate) fn submit_live_entries(&mut self, world: &World, ids: &[Uuid]) {
        if self.local_mode && !self.draft_session.finalize_after_edits
            || !self.draft_context_matches(world)
            || self.draft_session.held
            || self.unresolved_draft_submission()
        {
            return;
        }
        // A running appearance sample is allowed to finish. The single queue
        // scheduler waits for it before sending any new create-selected request.
        self.enqueue_local_ids(ids);
    }

    fn enqueue_local_ids(&mut self, ids: &[Uuid]) {
        if !self.draft_publishing() {
            self.draft_session.duplicate_seeds.clear();
        }
        let Some(book) = &self.draft_book else { return };
        let mut queued: HashSet<Uuid> = self.draft_session.pending.iter().copied().collect();
        if let Some(job) = &self.draft_session.active {
            queued.insert(job.entry.id);
        }
        self.draft_session.pending.extend(
            ids.iter()
                .copied()
                .filter(|id| queued.insert(*id) && book.entry(*id).is_some_and(|e| e.status == DraftStatus::Local)),
        );
    }

    pub(in crate::build) fn unresolved_draft_submission(&self) -> bool {
        let active = usize::from(self.draft_session.active.as_ref().is_some_and(|j| j.submitted));
        self.draft_book.as_ref().is_some_and(|b| b.summary().in_flight > active)
    }

    pub(crate) fn publish_local_entries(&mut self, world: &World, ids: &[Uuid]) {
        if !self.draft_context_matches(world) || world.rlva.has("showinv") || !world.rlva_can_rez(None) || world.rlva_drops_picks() {
            return;
        }
        if self.unresolved_draft_submission() {
            self.draft_session.notice = aurora_i18n::tr!("arrange-draft-uncertain").into();
            return;
        }
        self.draft_session.held = false;
        self.draft_session.notice.clear();
        self.enqueue_local_ids(ids);
    }

    #[cfg(test)]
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

    pub(crate) fn clear_local_placements(&mut self, world: &World) -> bool {
        if !self.draft_context_matches(world) {
            return false;
        }
        match self.draft_book.as_mut().unwrap().clear_local() {
            Ok(()) => {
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

    pub(in crate::build) fn stop_draft_queue(&mut self) {
        self.draft_session.pending.clear();
        self.draft_session.held = true;
        if self.draft_session.active.as_ref().is_some_and(|j| !j.submitted) {
            self.draft_session.active = None;
        }
        self.draft_session.notice = aurora_i18n::tr!("arrange-draft-stopped").into();
    }

    fn pause_draft(&mut self, message: &str) {
        self.draft_session.pending.clear();
        self.draft_session.active = None;
        self.draft_session.held = true;
        self.draft_session.notice = message.to_owned();
    }

    pub(in crate::build) fn advance_draft_publish(&mut self, world: &World, s: &BuildSettings, now: Instant) {
        self.advance_brush_removals(world, s, now);
        if !self.draft_publishing() {
            return;
        }
        if !self.open
            || self.tool != Tool::ObjectPlacer
            || !self.draft_context_matches(world)
            || world.rlva.has("showinv")
            || !world.rlva_can_rez(None)
            || world.rlva_drops_picks()
        {
            self.pause_draft(aurora_i18n::tr!("arrange-draft-paused"));
            return;
        }
        if self.draft_session.active.is_none() {
            if self.unresolved_draft_submission() {
                self.pause_draft(aurora_i18n::tr!("arrange-draft-uncertain"));
                return;
            }
            if self.preparing_previews()
                || self.placer_cleanup_pending()
                || self.pending_create.is_some()
                || self.arrange_batch_active()
                || self.object_placer.history.busy()
                || self.object_placer.next_preview.is_some_and(|t| now < t)
            {
                return;
            }
            let Some(id) = self.draft_session.pending.pop_front() else { return };
            let Some(entry) = self
                .draft_book
                .as_ref()
                .and_then(|b| b.entry(id))
                .filter(|e| e.status == DraftStatus::Local)
                .cloned()
            else {
                return;
            };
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
            }
            self.draft_session.active = Some(Publication {
                entry,
                stage,
                deadline: now + REPLY_TIMEOUT,
                submitted: false,
                copy_dispatched: false,
            });
        }
        let mut job = self.draft_session.active.take().unwrap();
        let Some(region) = world.main_region else { return };
        let Some(off) = world.region_offset(region) else {
            self.pause_draft(aurora_i18n::tr!("arrange-draft-paused"));
            return;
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
            self.pause_draft(if job.submitted {
                aurora_i18n::tr!("arrange-draft-uncertain")
            } else {
                aurora_i18n::tr!("arrange-draft-ineligible")
            });
            return;
        }
        // While evaluating one immutable saved pose, isolate its inventory
        // identity from any browsing, pointing or painting in the UI. The
        // ordinary receipt and parcel gates, including reserved LI, are shared.
        std::mem::swap(&mut self.object_placer.parcel, &mut job.stage.parcel);
        std::mem::swap(&mut self.object_placer, &mut job.stage);
        let step = self.advance_saved_pose(world, s, now, region, root, &mut job);
        std::mem::swap(&mut self.object_placer, &mut job.stage);
        std::mem::swap(&mut self.object_placer.parcel, &mut job.stage.parcel);
        match step {
            Step::Wait => self.draft_session.active = Some(job),
            Step::Stop => {
                let reason = if self.status.is_empty() {
                    aurora_i18n::tr!("arrange-draft-paused").to_owned()
                } else {
                    self.status.clone()
                };
                self.pause_draft(&reason);
            }
            Step::Finished(root) => {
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
                        && crate::build::copyable_object(world, index)
                    {
                        let seed = DuplicateSeed {
                            root,
                            asset: sample.asset,
                            position: o.position,
                            rotation: o.rotation,
                            size: o.scale,
                            inventory_serial: p.inventory_serial,
                            inventory_revision: world.inventory.items.revision(),
                            members: member_versions(world, index),
                        };
                        self.draft_session.duplicate_seeds.insert(job.entry.item, seed);
                    }
                    self.object_placer.samples.insert(job.entry.item, sample);
                }
                job.stage.history.transfer_latest_to(&mut self.object_placer.history, now);
                let book = self.draft_book.as_mut().unwrap();
                let result = if book.is_brush(job.entry.id)
                    && let Some(index) = world.objects.index_of_uuid(&root)
                {
                    book.confirm_brush_publish(job.entry.id, root, super::super::arrange_brush::brush_children(world, index))
                } else {
                    book.confirm_publish(job.entry.id, root)
                };
                if let Err(e) = result {
                    self.pause_draft(&aurora_i18n::tr!("arrange-draft-open-error", error = e.to_string()));
                }
            }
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
        let valid = context
            && allowed
            && self
                .publication_copy(world, s, &job.stage, &job.entry, *handle)
                .is_some_and(|current| current.source == *source && current.local_id == copy.local_id && current.offset == *offset);
        if valid {
            self.draft_session.active.as_mut().unwrap().copy_dispatched = true;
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
                    self.draft_session.duplicate_seeds.remove(&item);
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
        let seed = self.draft_session.duplicate_seeds.get(&entry.item)?;
        let sample = stage.samples.get(&entry.item)?;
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

    fn advance_saved_pose(
        &mut self,
        world: &World,
        s: &BuildSettings,
        now: Instant,
        region: u64,
        root: Vec3,
        job: &mut Publication,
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
        if !job.submitted && job.entry.scale != [1.; 3] {
            let Some(sample) = self.object_placer.samples.get(&id) else {
                self.status = aurora_i18n::tr!("placer-scale-waiting").into();
                return Step::Stop;
            };
            let target = sample.authored_size * Vec3::from_array(job.entry.scale);
            let can_resize = world.inventory.items.get(&id).is_some_and(|item| {
                crate::world::inventory::actions::held(&world.inventory, item) & crate::world::inventory::actions::MODIFY != 0
            });
            if !can_resize || world.prim_limits().clamp3(target) != target {
                self.status = aurora_i18n::tr!("placer-scale-restricted").into();
                return Step::Stop;
            }
            if let Some(root) = world.objects.index_of_uuid(&sample.root)
                && world
                    .objects
                    .get(root)
                    .is_some_and(|o| !world.objects.children_of(&o.key).is_empty())
            {
                self.status = aurora_i18n::tr!("placer-scale-linked").into();
                return Step::Stop;
            }
            aim.axes = AxisEdits(target.to_array().map(|v| Some((v, ORIGINAL))));
        }
        self.object_placer.aim = Some(aim);
        if let Some(command) = self.object_placer.parcel.track(world, Some(root), now) {
            self.send(command);
        }
        if !job.submitted {
            if self.object_placer.parcel.admission(now).is_none() {
                return Step::Wait;
            }
            self.object_placer.parcel.leave_surface();
            let before = self.out.len();
            let copy = self.publication_copy(world, s, &self.object_placer, &job.entry, region);
            self.request_placement_birth(world, s, aim, region, now, copy);
            if self.object_placer.receipt.is_none() {
                if self.status.is_empty() {
                    self.status = aurora_i18n::tr!("arrange-draft-ineligible").into();
                }
                return Step::Stop;
            }
            // request_preview only appends to this unsent command vector.
            // No rez may escape if disk persistence fails.
            if let Err(e) = self.draft_book.as_mut().unwrap().begin_publish(job.entry.id) {
                self.out.truncate(before);
                self.object_placer.receipt = None;
                self.status = aurora_i18n::tr!("arrange-draft-open-error", error = e.to_string());
                return Step::Stop;
            }
            job.submitted = true;
            job.deadline = now + REPLY_TIMEOUT;
            return Step::Wait;
        }
        self.update_placer_receipt(world, now);
        let p = &self.object_placer;
        let Some(r) = &p.receipt else {
            self.status = aurora_i18n::tr!("arrange-draft-uncertain").into();
            return Step::Stop;
        };
        if r.cancelled || r.disputed || p.retry_on_click.is_some() {
            self.status = aurora_i18n::tr!("arrange-draft-uncertain").into();
            return Step::Stop;
        }
        let Some(root_id) = r.root else { return Step::Wait };
        let Some(sample) = p.samples.get(&id) else { return Step::Wait };
        let size = sample.authored_size * Vec3::from_array(job.entry.scale);
        aim.axes = AxisEdits(size.to_array().map(|v| Some((v, ORIGINAL))));
        self.object_placer.aim = Some(aim);
        if self.object_placer.parcel.admission(now).is_none() {
            return Step::Wait;
        }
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
        if !self.follow_preview(world, aim, now, true) {
            return Step::Wait;
        }
        let receipt = self.object_placer.receipt.as_ref().unwrap();
        let Some(obj) = Self::preview_index(world, receipt).and_then(|i| world.objects.get(i)) else {
            return Step::Wait;
        };
        let sent_this_tick = receipt.last_pose.is_some_and(|(_, _, _, t)| t == now);
        if sent_this_tick
            || world.objects.awaiting_transform(obj.key)
            || receipt.awaiting_size.is_some()
            || !obj.position.abs_diff_eq(Vec3::from_array(job.entry.position), 0.002)
            || obj.rotation.dot(Quat::from_array(job.entry.rotation)).abs() < 0.99999
            || !same_dimensions(obj.scale, size)
            || receipt.confirmed_cost.is_none()
        {
            return Step::Wait;
        }
        self.keep_placer_copy(world, aim, now);
        Step::Finished(root_id)
    }
}

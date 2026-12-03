//! Placement undo operates on whole, committed simulator objects. Native Edit
//! Undo operates on the simulator's transform history of a current selection.
use super::*;
use crate::keybinds::EditHistory;
use crate::world::objects::ObjKey;
use std::collections::VecDeque;

pub(super) const STEPS: usize = 32;

#[derive(Clone)]
pub(super) struct Snapshot {
    root: Uuid,
    agent: Uuid,
    region: RegionHandle,
    item: Uuid,
    asset: Uuid,
    inventory_revision: u64,
    // Both coordinates are region local so a region crossing cannot change the replay point.
    contact: Vec3,
    position: Vec3,
    rotation: Quat,
    dimensions: Vec3,
    support: Option<Uuid>,
    members: Vec<Member>,
    authored_size: Vec3,
    // A final position/rotation can be locally committed one network echo
    // ahead of the simulator. A rapid undo must preserve the final command.
    prior_echo: Option<(Vec3, Quat, Instant)>,
    original_cost: Option<u32>,
    cost: Option<u32>,
}

#[derive(Clone)]
struct Member {
    id: Uuid,
    // Child poses are local to the linkset. The root pose is editable and
    // stored in the snapshot itself.
    child_pose: Option<(Vec3, Quat, Vec3)>,
}

fn members(world: &World, index: usize) -> Vec<Member> {
    let mut parts: Vec<_> = super::super::linking::members(world, index)
        .into_iter()
        .filter_map(|i| {
            world.objects.get(i).map(|o| Member {
                id: o.full_id,
                child_pose: (i != index).then_some((o.position, o.rotation, o.scale)),
            })
        })
        .collect();
    parts.sort_unstable_by_key(|p| p.id);
    parts
}

fn matching_members(a: &[Member], b: &[Member]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            a.id == b.id
                && match (a.child_pose, b.child_pose) {
                    (None, None) => true,
                    (Some((ap, ar, az)), Some((bp, br, bz))) => {
                        ap.abs_diff_eq(bp, 0.001) && ar.dot(br).abs() > 0.99999 && same_dimensions(az, bz)
                    }
                    _ => false,
                }
        })
}

/// Only a confirmed history restore may transfer a world-edit record to new
/// IDs. Root identity comes from the rez receipt. Each child must have a
/// unique matching parent-local pose and size; the group history also checks
/// the restored hierarchy before changing any entry.
fn replacement_keys(world: &World, old: &Snapshot, root: Uuid, born: &[Member]) -> Option<std::collections::HashMap<Uuid, (Uuid, ObjKey)>> {
    if old.members.len() != born.len() {
        return None;
    }
    let mut out = std::collections::HashMap::new();
    let mut used = std::collections::HashSet::new();
    for m in &old.members {
        let new_id = match m.child_pose {
            None if m.id == old.root => root,
            Some((p, r, s)) => {
                let mut matches = born.iter().filter(|n| {
                    n.child_pose
                        .is_some_and(|(q, a, b)| q.abs_diff_eq(p, 0.001) && r.dot(a).abs() > 0.99999 && same_dimensions(s, b))
                });
                let next = matches.next()?.id;
                if matches.next().is_some() {
                    return None;
                }
                next
            }
            _ => return None,
        };
        let o = world.objects.get(world.objects.index_of_uuid(&new_id)?)?;
        if !used.insert(new_id) || o.key.region != old.region {
            return None;
        }
        out.insert(m.id, (new_id, o.key));
    }
    Some(out)
}

impl Snapshot {
    pub(super) fn from_commit(world: &World, p: &ObjectPlacer, r: &Receipt, aim: Aim, cost: Option<u32>) -> Option<Self> {
        let root = r.root?;
        let index = BuildTool::preview_index(world, r)?;
        let (position, rotation, dimensions, sent) = r.last_pose?;
        let o = world.objects.get(index)?;
        let sample = p.samples.get(&r.item)?;
        Some(Self {
            root,
            agent: r.agent,
            region: r.handle,
            item: r.item,
            asset: r.asset,
            inventory_revision: world.inventory.items.revision(),
            contact: aim.contact - world.region_offset(r.handle)?,
            position,
            rotation,
            dimensions,
            support: aim.support,
            members: members(world, index),
            authored_size: sample.authored_size,
            prior_echo: Some((o.position, o.rotation, sent)),
            original_cost: sample.quote(sample.authored_size),
            cost,
        })
    }

    fn source_valid(&self, world: &World) -> bool {
        let inv = &world.inventory;
        super::super::object_placer_source::object(inv, self.item) == Some(self.item)
            && inv.items.get(&self.item).is_some_and(|it| it.asset_id == self.asset)
            && (!self.asset.is_nil()
                || inv.items.revision() == self.inventory_revision
                || inv
                    .items
                    .changed_since(self.inventory_revision)
                    .is_some_and(|mut changes| !changes.any(|id| id == self.item)))
    }

    fn capture_root(&mut self, position: Vec3, rotation: Quat, size: Vec3, cost: Option<u32>, now: Instant) {
        if self.prior_echo.take().is_some_and(|(p, r, sent)| {
            now.saturating_duration_since(sent) < REPLY_TIMEOUT && p == position && r == rotation && same_dimensions(size, self.dimensions)
        }) {
            return;
        }
        let shift = position - self.position;
        if shift.length() > 0.02 {
            self.contact += shift;
            self.support = None;
        }
        self.position = position;
        self.rotation = rotation;
        if !same_dimensions(self.dimensions, size) {
            self.dimensions = size;
            self.cost = cost;
        }
    }

    fn aim(&self, off: Vec3) -> Aim {
        Aim {
            item: self.item,
            contact: self.contact + off,
            root: self.position + off,
            normal: Vec3::Z,
            rotation: Some(self.rotation),
            turn: Quat::IDENTITY,
            support: self.support,
            size: ORIGINAL,
            axes: AxisEdits::exact(self.dimensions),
        }
    }
}

#[derive(Clone)]
struct Entry {
    when: Instant,
    object: Snapshot,
    placed: bool,
}

struct Removing {
    entry: Entry,
    // None is a resident-initiated Delete going through the existing world menu.
    direction: Option<EditHistory>,
    sent: bool,
    deadline: Instant,
    next_probe: Instant,
}

struct Restoring {
    direction: EditHistory,
    object: Snapshot,
    // A short-lived replay uses the ordinary rez, identity, cost and resize
    // machinery. The resident's current preview, variation, pack and lock
    // stay in their original ObjectPlacer for the duration.
    stage: Box<ObjectPlacer>,
    started: bool,
    cancelled: bool,
    deadline: Instant,
}

#[derive(Default)]
pub(in crate::build) struct History {
    pub(super) latest_edit: Option<Instant>,
    pub(in crate::build) groups: crate::build::placement_group_history::GroupHistory,
    undo: VecDeque<Entry>,
    redo: VecDeque<Entry>,
    removing: Option<Removing>,
    brush_deletes: Vec<(Instant, Snapshot)>,
    restoring: Option<Restoring>,
    // A cancelled creation can be delivered after the first timeout.
    // Keep its attribution data until another create makes it ambiguous.
    late: Option<(Box<ObjectPlacer>, Instant)>,
}

impl ObjectPlacer {
    pub(crate) fn recorded_source(&self, world: &World, root: Uuid, region: RegionHandle) -> Option<Uuid> {
        self.history
            .undo
            .iter()
            .rev()
            .chain(self.history.redo.iter().rev())
            .map(|entry| &entry.object)
            .find(|record| record.root == root && record.region == region && record.agent == world.agent_id && record.source_valid(world))
            .map(|record| record.item)
    }
}

impl History {
    pub(super) fn transfer_latest_to(&mut self, destination: &mut History, now: Instant) {
        if let Some(entry) = self.undo.pop_back() {
            destination.placed(entry.object, now);
        }
    }
    pub(in crate::build) fn busy(&self) -> bool {
        self.removing.is_some() || self.restoring.is_some()
    }
    pub(super) fn replay_receipt(&self) -> Option<&Receipt> {
        self.restoring
            .as_ref()
            .and_then(|job| job.stage.receipt.as_ref())
            .or_else(|| self.late.as_ref()?.0.receipt.as_ref())
    }
    pub(super) fn cancel_replay(&mut self) {
        if let Some(job) = &mut self.restoring {
            job.cancelled = true;
            job.stage.exit_tool();
        }
    }
    pub(super) fn forget_unconfirmed_late_birth(&mut self) {
        if self
            .late
            .as_ref()
            .is_some_and(|(stage, _)| stage.receipt.as_ref().is_none_or(|r| r.root.is_none()))
        {
            self.late = None;
        }
    }
    pub(super) fn external_rez(&mut self) {
        self.forget_unconfirmed_late_birth();
        if let Some(job) = &mut self.restoring {
            job.cancelled = true;
            if let Some(r) = job.stage.receipt.as_mut() {
                r.cancelled = true;
                r.disputed |= r.root.is_none();
            }
        }
    }
    pub(super) fn placed(&mut self, object: Snapshot, when: Instant) {
        self.record(Entry {
            when,
            object,
            placed: true,
        });
    }
    fn record(&mut self, entry: Entry) {
        self.latest_edit = Some(entry.when);
        self.redo.clear();
        self.groups.discard_redo();
        self.undo.push_back(entry);
        if self.undo.len() + self.groups.count() > STEPS {
            self.prune_oldest_world();
        }
    }

    fn oldest_world(&self) -> Option<Instant> {
        self.undo.front().map(|e| e.when).into_iter().chain(self.groups.oldest()).min()
    }

    fn prune_oldest_world(&mut self) {
        if self.groups.oldest().is_some_and(|t| self.undo.front().is_none_or(|e| t <= e.when)) {
            self.groups.discard_oldest();
        } else {
            self.undo.pop_front();
        }
    }
    pub(super) fn newest_placement(&self, redo: bool) -> Option<Instant> {
        (if redo { &self.redo } else { &self.undo }).back().map(|e| e.when)
    }
    fn stack(&mut self, direction: EditHistory) -> &mut VecDeque<Entry> {
        match direction {
            EditHistory::Undo => &mut self.undo,
            EditHistory::Redo => &mut self.redo,
        }
    }
    fn finish(&mut self, direction: EditHistory, previous: Uuid, replacement: Option<(Uuid, Vec<Member>)>, now: Instant) {
        let source = self.stack(direction);
        if source.back().is_none_or(|entry| entry.object.root != previous) {
            return;
        }
        let mut entry = source.pop_back().unwrap();
        entry.when = now;
        match direction {
            EditHistory::Undo => self.redo.push_back(entry),
            EditHistory::Redo => self.undo.push_back(entry),
        }
        if let Some((id, children)) = replacement {
            // A recreated world copy has a fresh UUID. Every action involving
            // this same logical placement, including a prior Delete, follows it.
            for e in self.undo.iter_mut().chain(&mut self.redo).filter(|e| e.object.root == previous) {
                e.object.root = id;
                e.object.members.clone_from(&children);
            }
        }
    }
}

impl ObjectPlacer {
    pub(in crate::build) fn trim_edit_history(&mut self) {
        while self.history.undo.len() + self.history.groups.count() + self.preview_undo_count() > STEPS {
            let world = self.history.oldest_world();
            if self.oldest_preview_undo().is_some_and(|t| world.is_none_or(|w| t <= w)) {
                self.prune_oldest_preview_undo();
            } else {
                self.history.prune_oldest_world();
            }
        }
    }

    pub(crate) fn discard_placement_redo(&mut self) {
        // A new manual edit may arrive while a replay is awaiting the grid.
        // Cancel an uncommitted recreate. A Delete already on the wire becomes
        // a new, undoable delete once its original UUID disappears.
        if let Some(job) = &mut self.history.restoring
            && job.direction == EditHistory::Redo
        {
            job.cancelled = true;
        }
        if let Some(job) = &mut self.history.removing
            && job.direction == Some(EditHistory::Redo)
        {
            if job.sent {
                job.direction = None;
            } else {
                self.history.removing = None;
            }
        }
        self.history.redo.clear();
        self.history.groups.discard_redo();
    }
}

impl BuildTool {
    pub(crate) fn replaying_placer_root(&self) -> Option<Uuid> {
        self.object_placer
            .history
            .restoring
            .as_ref()
            .and_then(|job| job.stage.excluded_root())
            .or_else(|| self.object_placer.history.late.as_ref()?.0.excluded_root())
    }

    pub(crate) fn placement_history_shortcut(&mut self, world: &World, direction: EditHistory, now: Instant) {
        if self.local_mode || self.missing_draft_scope(world) {
            return;
        }
        if self.arrange_batch_active()
            || !self.open
            || self.tool != Tool::ObjectPlacer
            || self.object_placer.sources.picker.is_some()
            || self.arrange_sample_busy()
            || self.object_placer.history.busy()
            || !self.object_placer.history.brush_deletes.is_empty()
        {
            return;
        }
        if self.cancel_group_gesture() {
            return;
        }
        let p = &mut self.object_placer;
        let redo = direction == EditHistory::Redo;
        let when = p.history.stack(direction).back().map(|entry| entry.when);
        let group = p.history.groups.newest(redo);
        let latest_world = when.max(group);
        if p.preview_edit_time(redo)
            .is_some_and(|time| latest_world.is_none_or(|world| time >= world))
            && p.undo_preview_edit(redo)
        {
            return;
        }
        if group.is_some_and(|time| when.is_none_or(|placed| time >= placed)) {
            self.placement_group_undo(world, redo, now);
            return;
        }
        self.replay_world_placement(world, direction, now);
    }

    pub(super) fn replay_world_placement(&mut self, world: &World, direction: EditHistory, now: Instant) {
        if self.draft_publishing()
            || self.arrange_batch_active()
            || self.arrange_sample_busy()
            || self.object_placer.history.busy()
            || !self.object_placer.history.brush_deletes.is_empty()
        {
            return;
        }
        let p = &mut self.object_placer;
        let Some(entry) = p.history.stack(direction).back().cloned() else {
            return;
        };
        let target = &entry.object;
        if target.agent != world.agent_id || !world.regions.contains_key(&target.region) {
            self.status = aurora_i18n::tr!("placer-history-region").into();
            return;
        }
        p.release_capture();
        p.finish_adjustment(false);
        p.released = None;
        if entry.placed == (direction == EditHistory::Undo) {
            p.history.removing = Some(Removing {
                entry,
                direction: Some(direction),
                deadline: now + REPLY_TIMEOUT,
                next_probe: now,
                sent: false,
            });
        } else if target.source_valid(world) {
            let mut stage = ObjectPlacer::default();
            stage.sources.select(&world.inventory, target.item);
            let mut quotes = BTreeMap::new();
            if let Some(cost) = target.original_cost {
                quotes.insert(dimension_key(target.authored_size), cost);
            }
            if let Some(cost) = target.cost {
                quotes.insert(dimension_key(target.dimensions), cost);
            }
            stage.samples.insert(
                target.item,
                Sample {
                    asset: target.asset,
                    root: target.root,
                    authored_rotation: Quat::IDENTITY,
                    authored_size: target.authored_size,
                    fresh_rez: true,
                    prepared_scale: None,
                    quotes,
                    shown_size: target.authored_size,
                },
            );
            p.parcel.invalidate();
            p.history.restoring = Some(Restoring {
                direction,
                object: entry.object,
                stage: Box::new(stage),
                started: false,
                cancelled: false,
                deadline: now + REPLY_TIMEOUT,
            });
        } else {
            self.status = aurora_i18n::tr!("placer-history-source").into();
        }
    }

    fn deleted_placement_snapshot(&self, world: &World, index: usize, now: Instant) -> Option<Snapshot> {
        let o = world.objects.get(index)?;
        let history = &self.object_placer.history;
        let known = history
            .undo
            .iter()
            .rev()
            .chain(history.redo.iter().rev())
            .find(|e| e.object.root == o.full_id && e.object.agent == world.agent_id && e.object.region == o.key.region)?;
        if !matching_members(&known.object.members, &members(world, index)) || o.parent_id != 0 {
            return None;
        }
        let mut object = known.object.clone();
        object.capture_root(
            o.position,
            o.rotation,
            o.scale,
            self.costs.objects.get(&o.full_id).and_then(|c| measured(c.linked_set)),
            now,
        );
        Some(object)
    }

    pub(in crate::build) fn remember_brush_delete(&mut self, world: &World, index: usize, now: Instant) {
        if let Some(object) = self.deleted_placement_snapshot(world, index, now) {
            self.object_placer.history.brush_deletes.push((now + REPLY_TIMEOUT, object));
        }
    }

    pub(in crate::build) fn remember_placement_delete(&mut self, world: &World, index: usize, now: Instant) {
        if !self.open || self.tool != Tool::ObjectPlacer || self.object_placer.history.busy() {
            return;
        }
        let Some(object) = self.deleted_placement_snapshot(world, index, now) else {
            return;
        };
        self.object_placer.history.removing = Some(Removing {
            entry: Entry {
                when: now,
                object,
                placed: false,
            },
            direction: None,
            sent: true,
            deadline: now + REPLY_TIMEOUT,
            next_probe: now,
        });
    }

    pub(in crate::build) fn advance_placement_history(&mut self, world: &World, settings: &BuildSettings, now: Instant) {
        let mut pending = std::mem::take(&mut self.object_placer.history.brush_deletes);
        for (expires, object) in pending.drain(..) {
            if now >= expires
                || world.teleporting
                || !self.draft_context_matches(world)
                || world.main_region != Some(object.region)
                || world.agent_id != object.agent
            {
                continue;
            }
            if world.objects.index_of_uuid(&object.root).is_some() {
                self.object_placer.history.brush_deletes.push((expires, object));
            } else {
                self.object_placer.history.record(Entry {
                    when: now,
                    object,
                    placed: false,
                });
                self.object_placer.clear_preview_redo();
                self.object_placer.trim_edit_history();
            }
        }
        if let Some((mut stage, until)) = self.object_placer.history.late.take()
            && stage
                .receipt
                .as_ref()
                .is_some_and(|r| world.regions.contains_key(&r.handle) && r.agent == world.agent_id && !r.disputed)
        {
            let status = std::mem::take(&mut self.status);
            std::mem::swap(&mut self.object_placer, &mut stage);
            self.update_placer_receipt(world, now);
            std::mem::swap(&mut self.object_placer, &mut stage);
            self.status = status;
            if stage
                .receipt
                .as_ref()
                .is_some_and(|r| !r.disputed && (r.root.is_some() || now < until))
            {
                self.object_placer.history.late = Some((stage, until));
            }
        }
        if let Some(mut job) = self.object_placer.history.removing.take() {
            let target = &job.entry.object;
            if !world.regions.contains_key(&target.region) || target.agent != world.agent_id {
                self.status = aurora_i18n::tr!("placer-history-region").into();
                return;
            }
            if !job.sent && (!self.open || self.tool != Tool::ObjectPlacer) {
                return;
            }
            let index = world.objects.index_of_uuid(&target.root);
            if index.is_none() && job.sent {
                let history = &mut self.object_placer.history;
                if let Some(dir) = job.direction {
                    let id = target.root;
                    if let Some(entry) = history.stack(dir).back_mut().filter(|e| e.object.root == id) {
                        entry.object = job.entry.object;
                    }
                    history.finish(dir, id, None, now);
                } else {
                    history.record(job.entry);
                    self.object_placer.clear_preview_redo();
                    self.object_placer.trim_edit_history();
                }
                self.object_placer.parcel.invalidate();
                self.status.clear();
                return;
            }
            if !job.sent && index.is_none() {
                if let Some(dir) = job.direction {
                    self.object_placer.history.stack(dir).pop_back();
                }
                self.status = aurora_i18n::tr!("placer-history-unavailable").into();
                return;
            }
            if now >= job.deadline {
                self.status = aurora_i18n::tr!("placer-history-missing").into();
                return;
            }
            if !job.sent && now >= job.next_probe {
                let index = index.unwrap();
                let Some(o) = world.objects.get(index) else { return };
                if o.key.region != target.region || o.parent_id != 0 || !matching_members(&members(world, index), &target.members) {
                    self.status = aurora_i18n::tr!("placer-history-changed").into();
                    return;
                }
                // Keep subsequent root-level Edit operations when recreating
                // this instance, without silently dropping edits to linked children.
                let (root, agent) = (target.root, target.agent);
                job.entry.object.capture_root(
                    o.position,
                    o.rotation,
                    o.scale,
                    self.costs.objects.get(&root).and_then(|c| measured(c.linked_set)),
                    now,
                );
                match self.remove_placer_root(world, index, root, agent) {
                    Removal::Sent => job.sent = true,
                    Removal::Querying => job.next_probe = now + Duration::from_secs(1),
                    Removal::Restricted | Removal::Foreign => {
                        self.status = aurora_i18n::tr!("placer-history-changed").into();
                        return;
                    }
                }
            }
            self.object_placer.history.removing = Some(job);
        }
        let Some(mut job) = self.object_placer.history.restoring.take() else {
            return;
        };
        if job.object.agent != world.agent_id || !world.regions.contains_key(&job.object.region) {
            self.status = aurora_i18n::tr!("placer-history-region").into();
            return;
        }
        job.cancelled |= !self.open || self.tool != Tool::ObjectPlacer || now >= job.deadline || !job.object.source_valid(world);
        // Only one undetermined RezObject birth may be attributed at a time.
        let p = &self.object_placer;
        if !job.started
            && (p.receipt.as_ref().is_some_and(|r| r.root.is_none() || r.cancelled || r.disputed)
                || self.pending_create.is_some()
                || p.next_preview.is_some_and(|at| now < at)
                || p.history.late.is_some())
        {
            if !job.cancelled {
                self.object_placer.history.restoring = Some(job);
            } else {
                self.status = aurora_i18n::tr!("placer-history-wait").into();
            }
            return;
        }
        let Some(off) = world.region_offset(job.object.region) else {
            return;
        };
        let aim = job.object.aim(off);
        job.cancelled |= !world.rlva_can_place_at(aim.root)
            || !world.rlva_can_rez(None)
            || settings
                .select_limit()
                .is_some_and(|range| aim.root.distance(world.agent.position) > range)
            || Self::region_at(world, aim.root).map(|(handle, _)| handle) != Some(job.object.region);
        job.stage.max_li = self.object_placer.max_li;
        job.stage.allow_unmeasured = self.object_placer.allow_unmeasured;
        // Use one parcel request sequence and one set of reserved LI floors
        // for both previews. Its incoming replies go to the normal handler.
        std::mem::swap(&mut self.object_placer.parcel, &mut job.stage.parcel);
        std::mem::swap(&mut self.object_placer, &mut job.stage);
        self.object_placer.aim = Some(aim);
        if job.cancelled {
            self.object_placer.exit_tool();
        }
        self.update_placer_receipt(world, now);
        let mut finished = None;
        let mut waiting = true;
        if job.cancelled
            || self.object_placer.retry_on_click.is_some()
            || self.object_placer.receipt.as_ref().is_some_and(|r| r.cancelled || r.disputed)
        {
            job.cancelled = true;
            if let Some(r) = &mut self.object_placer.receipt {
                r.cancelled = true;
            }
            waiting = self
                .object_placer
                .receipt
                .as_ref()
                .is_some_and(|r| !r.disputed && (r.root.is_some() || now < job.deadline));
        } else {
            if !job.started {
                self.object_placer.parcel.leave_surface();
            }
            if let Some(cmd) = self.object_placer.parcel.track(world, Some(aim.root), now) {
                self.send(cmd);
            }
            if self.object_placer.parcel.admission(now).is_some() {
                if self.object_placer.receipt.is_none() && !job.started {
                    self.request_preview(world, settings, aim, job.object.region, now);
                    job.started = self.object_placer.receipt.is_some();
                    if job.started {
                        job.deadline = now + REPLY_TIMEOUT;
                    }
                    waiting = job.started;
                } else if self.object_placer.receipt.is_some() && self.follow_preview(world, aim, now, true) {
                    self.keep_placer_copy(world, aim, now);
                    finished = self
                        .object_placer
                        .history
                        .undo
                        .pop_back()
                        .map(|e| (e.object.root, e.object.members));
                    waiting = false;
                }
            }
        }
        std::mem::swap(&mut self.object_placer, &mut job.stage);
        std::mem::swap(&mut self.object_placer.parcel, &mut job.stage.parcel);
        if let Some(replacement) = finished {
            if self.draft_context_matches(world)
                && world.main_region == Some(job.object.region)
                && let Some(book) = self.draft_book.as_mut()
            {
                let children = replacement.1.iter().filter(|m| m.id != replacement.0).map(|m| m.id).collect();
                if let Err(e) = book.restore_brush_root(job.object.root, replacement.0, children) {
                    self.status = aurora_i18n::tr!("arrange-draft-input-save-error", error = e.to_string());
                }
            }
            if self.object_placer.history.groups.references(job.object.root)
                && let Some(keys) = replacement_keys(world, &job.object, replacement.0, &replacement.1)
            {
                self.object_placer.history.groups.relink_replay(world, job.object.root, &keys);
            }
            self.object_placer
                .history
                .finish(job.direction, job.object.root, Some(replacement), now);
            self.object_placer.committed_pose = job.stage.committed_pose;
            self.object_placer.parcel.invalidate();
        } else if waiting {
            self.object_placer.history.restoring = Some(job);
        } else if job.cancelled {
            self.status = aurora_i18n::tr!("placer-history-wait").into();
            if job.stage.receipt.as_ref().is_some_and(|r| r.root.is_none()) && job.started {
                // A lost create acknowledgement cannot distinguish rejection
                // from a delayed birth. Do not offer to duplicate the attempt.
                if self
                    .object_placer
                    .history
                    .stack(job.direction)
                    .back()
                    .is_some_and(|e| e.object.root == job.object.root)
                {
                    self.object_placer.history.stack(job.direction).pop_back();
                }
                self.object_placer.next_preview = Some(now + REPLY_TIMEOUT);
                if job.stage.receipt.as_ref().is_some_and(|r| !r.disputed) {
                    self.object_placer.history.late = Some((job.stage, now + REPLY_TIMEOUT));
                }
            }
        }
    }
}

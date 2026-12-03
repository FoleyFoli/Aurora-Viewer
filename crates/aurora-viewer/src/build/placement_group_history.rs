//! Undo one confirmed group operation with the exact inverse of its native
//! ObjectMultipleUpdate records. Reused local IDs, reparenting and unrelated
//! edits must never turn Undo into an edit of a different object.
use super::{
    BuildTool, Tool, family,
    placement_group::{GroupIssue, history_size_allowed, history_target_allowed},
};
use crate::{
    scene::Scene,
    world::{World, objects::ObjKey},
};
use aurora_net::{
    RegionHandle,
    build::{BuildCmd, TransformUpdate},
};
use glam::{Quat, Vec3};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    time::Instant,
};
use uuid::Uuid;

#[derive(Clone, Copy)]
struct Pose {
    pos: Vec3,
    rot: Quat,
    scale: Vec3,
}

impl Pose {
    fn matches(self, pos: Vec3, rot: Quat, scale: Vec3) -> bool {
        self.pos.abs_diff_eq(pos, 0.003) && self.rot.angle_between(rot).abs() < 0.003 && self.scale.abs_diff_eq(scale, 0.002)
    }
}

struct Member {
    key: ObjKey,
    id: Uuid,
    parent: u32,
    before: Pose,
    after: Pose,
}

struct Step {
    when: Instant,
    agent: Uuid,
    members: Vec<Member>,
    // Preserve the actual packet boundaries, linked flags and changed components.
    packets: Vec<(RegionHandle, Vec<TransformUpdate>)>,
}

impl Step {
    fn commands(&self, world: &World, redo: bool, shared: bool) -> Result<Vec<BuildCmd>, GroupIssue> {
        if world.agent_id != self.agent {
            return Err(GroupIssue::Permission);
        }
        let mut by_key = HashMap::with_capacity(self.members.len());
        let mut current = HashSet::with_capacity(self.members.len());
        for m in &self.members {
            let idx = world.objects.index_of(&m.key).ok_or(GroupIssue::Changed)?;
            let o = world.objects.get(idx).ok_or(GroupIssue::Changed)?;
            let expected = if redo { m.before } else { m.after };
            if o.full_id != m.id || o.parent_id != m.parent || !expected.matches(o.position, o.rotation, o.scale) {
                return Err(GroupIssue::Changed);
            }
            if m.parent == 0 {
                current.extend(family(world, idx));
            }
            by_key.insert(m.key, m);
        }
        // A newly linked child would also be affected by a linked root update.
        if current.len() != by_key.len()
            || current
                .iter()
                .any(|&i| world.objects.get(i).is_none_or(|o| !by_key.contains_key(&o.key)))
        {
            return Err(GroupIssue::Changed);
        }
        let mut commands = Vec::with_capacity(self.packets.len());
        for (region, records) in &self.packets {
            let mut updates = Vec::with_capacity(records.len());
            for original in records {
                let key = ObjKey {
                    region: *region,
                    local_id: original.local_id,
                };
                let m = by_key.get(&key).ok_or(GroupIssue::Changed)?;
                let idx = world.objects.index_of(&key).ok_or(GroupIssue::Changed)?;
                let target = if redo { m.after } else { m.before };
                let position = original.position.map(|_| target.pos);
                if !history_target_allowed(world, idx, position, original.scale.map(|_| target.scale), shared) {
                    return Err(GroupIssue::Permission);
                }
                if !history_size_allowed(world, idx, original.scale.map(|_| target.scale)) {
                    return Err(GroupIssue::Scale);
                }
                updates.push(TransformUpdate {
                    position,
                    rotation: original.rotation.map(|_| target.rot),
                    scale: original.scale.map(|_| target.scale),
                    ..*original
                });
            }
            commands.push(BuildCmd::Transform { handle: *region, updates });
        }
        Ok(commands)
    }
}

#[derive(Default)]
pub(super) struct GroupHistory {
    pub(in crate::build) last_edit: Option<Instant>,
    undo: VecDeque<Step>,
    redo: VecDeque<Step>,
}

impl GroupHistory {
    /// A verified replay rezzes fresh UUIDs and local IDs. Update only an
    /// entire recognised linkset, including parent links and the root packet.
    /// An ambiguous child or a changed hierarchy keeps its old identity so a
    /// later undo fails closed at the ordinary identity check.
    pub(super) fn relink_replay(&mut self, world: &World, old_root: Uuid, replacements: &HashMap<Uuid, (Uuid, ObjKey)>) {
        for step in self.undo.iter_mut().chain(&mut self.redo) {
            let Some(root) = step.members.iter().find(|m| m.id == old_root && m.parent == 0) else {
                continue;
            };
            let old_key = root.key;
            let Some(&(_, new_key)) = replacements.get(&old_root) else {
                continue;
            };
            if old_key.region != new_key.region {
                continue;
            }
            let changed: HashMap<_, _> = step
                .members
                .iter()
                .filter_map(|m| Some((m.key, replacements.get(&m.id)?.1)))
                .collect();
            if changed.len() != replacements.len() {
                continue;
            }
            let next_parent = |m: &Member| -> Option<u32> {
                if m.parent == 0 {
                    Some(0)
                } else {
                    changed
                        .get(&ObjKey {
                            region: m.key.region,
                            local_id: m.parent,
                        })
                        .map(|p| p.local_id)
                }
            };
            let valid = step.members.iter().filter(|m| changed.contains_key(&m.key)).all(|m| {
                let (id, key) = replacements[&m.id];
                world
                    .objects
                    .index_of(&key)
                    .and_then(|i| world.objects.get(i))
                    .is_some_and(|o| o.full_id == id && Some(o.parent_id) == next_parent(m))
            });
            if !valid {
                continue;
            }
            for m in &mut step.members {
                if let Some(&(new_id, key)) = replacements.get(&m.id) {
                    m.parent = next_parent(m).unwrap_or(0);
                    m.id = new_id;
                    m.key = key;
                }
            }
            for (_, records) in step.packets.iter_mut().filter(|(handle, _)| *handle == old_key.region) {
                for update in records.iter_mut().filter(|u| u.local_id == old_key.local_id) {
                    update.local_id = new_key.local_id;
                }
            }
        }
    }
    pub(super) fn references(&self, root: Uuid) -> bool {
        self.undo
            .iter()
            .chain(&self.redo)
            .any(|s| s.members.iter().any(|m| m.parent == 0 && m.id == root))
    }
    pub(super) fn count(&self) -> usize {
        self.undo.len()
    }
    pub(super) fn oldest(&self) -> Option<Instant> {
        self.undo.front().map(|s| s.when)
    }
    pub(super) fn newest(&self, redo: bool) -> Option<Instant> {
        if redo { &self.redo } else { &self.undo }.back().map(|s| s.when)
    }
    pub(super) fn discard_oldest(&mut self) {
        self.undo.pop_front();
    }
    pub(super) fn discard_redo(&mut self) {
        self.redo.clear();
    }
}

impl BuildTool {
    pub(crate) fn set_placement_group_enabled(&mut self, world: &World, enabled: bool) {
        if self.placement_group.enabled == enabled {
            return;
        }
        self.cancel_placer_for_exit(world);
        self.reset_placement_group();
        self.deselect_all(world);
        self.placement_group.enabled = enabled;
        self.status.clear();
    }

    pub(super) fn reset_placement_group(&mut self) {
        self.leave_arrange_select();
        self.cancel_arrange_brush();
        self.arrange_line = None;
        self.placement_group_input.reset_gesture();
        self.placement_group.clear();
        self.placement_group.enabled = false;
    }

    pub(crate) fn placement_group_change_scope(&mut self, world: &World, shared: bool) {
        self.cancel_group_gesture();
        self.placement_group.set_shared(world, shared);
        self.status.clear();
    }

    pub(crate) fn update_group_scene(&mut self, world: &World, scene: &mut Scene, now: Instant) {
        scene.set_group_placement_poses(
            world,
            self.placement_group.visual_revision(),
            self.placement_group.poses(),
            &self.group_committed,
            now,
        );
        self.group_committed.clear();
    }

    pub(crate) fn commit_placement_group(&mut self, world: &World) -> bool {
        self.commit_placement_group_at(world, Instant::now())
    }

    fn selecting_live_group(&self) -> bool {
        self.arrange_selecting() && self.placement_group.enabled && self.placement_group.count() > 0 && self.selected_draft_ids().is_empty()
    }

    pub(super) fn commit_placement_group_at(&mut self, world: &World, now: Instant) -> bool {
        // A body drag on selected world roots edits the same objects as their native gizmo.
        // Placing local drafts and arranging them into lines must stay in the journal.
        if (self.local_mode && !self.selecting_live_group()) || self.missing_draft_scope(world) {
            return false;
        }
        if self.object_placer.history.busy() {
            self.status = aurora_i18n::tr!("placer-history-wait").into();
            return false;
        }
        let group = &mut self.placement_group;
        let before = group.snapshot(world);
        let after: HashMap<_, _> = group
            .target_snapshot()
            .iter()
            .copied()
            .map(|(id, _, pos, rot, scale)| (id, Pose { pos, rot, scale }))
            .collect();
        let members: Option<Vec<_>> = before
            .into_iter()
            .map(|(id, key, pos, rot, scale)| {
                let o = world.objects.get(world.objects.index_of(&key)?)?;
                Some(Member {
                    id,
                    key,
                    parent: o.parent_id,
                    before: Pose { pos, rot, scale },
                    after: *after.get(&id)?,
                })
            })
            .collect();
        let Some(members) = members.filter(|m| m.len() == after.len()) else {
            self.placement_group.issue = Some(GroupIssue::Changed);
            self.status = GroupIssue::Changed.message().into();
            return false;
        };
        let poses = group.poses().to_vec();
        match group.commit_result(world) {
            Err(issue) => {
                self.status = issue.message().into();
                false
            }
            Ok(commands) => {
                if !commands.is_empty() {
                    self.group_committed.extend(poses);
                    let packets = commands
                        .iter()
                        .filter_map(|cmd| match cmd {
                            BuildCmd::Transform { handle, updates } => Some((*handle, updates.clone())),
                            _ => None,
                        })
                        .collect();
                    self.object_placer.discard_placement_redo();
                    self.object_placer.clear_preview_redo();
                    self.object_placer.history.groups.last_edit = Some(now);
                    self.object_placer.history.groups.undo.push_back(Step {
                        when: now,
                        agent: world.agent_id,
                        members,
                        packets,
                    });
                    self.object_placer.trim_edit_history();
                    for cmd in commands {
                        self.send(cmd);
                    }
                }
                self.status.clear();
                true
            }
        }
    }

    pub(in crate::build) fn selected_live_history_time(&self, redo: bool) -> Option<Instant> {
        if !self.selecting_live_group() {
            return None;
        }
        let history = &self.object_placer.history.groups;
        let step = (if redo { &history.redo } else { &history.undo }).back()?;
        let roots: HashSet<_> = step.members.iter().filter(|m| m.parent == 0).map(|m| m.id).collect();
        (roots.len() == self.placement_group.count() && self.placement_group.roots().iter().all(|id| roots.contains(id)))
            .then_some(step.when)
    }

    pub(in crate::build) fn undo_selected_live_group(&mut self, world: &World, redo: bool) -> bool {
        if !self.selecting_live_group() {
            return false;
        }
        if self.cancel_group_gesture() {
            return true;
        }
        if self.selected_live_history_time(redo).is_none() {
            return false;
        }
        self.placement_group_undo(world, redo, Instant::now());
        true
    }

    pub(super) fn placement_group_undo(&mut self, world: &World, redo: bool, now: Instant) {
        if self.tool != Tool::ObjectPlacer {
            return;
        }
        let h = &mut self.object_placer.history.groups;
        let (source, dest) = if redo {
            (&mut h.redo, &mut h.undo)
        } else {
            (&mut h.undo, &mut h.redo)
        };
        let Some(step) = source.back() else {
            return;
        };
        match step.commands(world, redo, self.placement_group.shared) {
            Ok(commands) => {
                self.placement_group.expect_echo(world, &commands, Instant::now());
                if let Some(mut done) = source.pop_back() {
                    done.when = now;
                    dest.push_back(done);
                }
                for c in commands {
                    self.send(c);
                }
                self.placement_group.issue = None;
                self.status.clear();
            }
            Err(issue) => {
                self.placement_group.issue = Some(issue);
                self.status = issue.message().into();
            }
        }
    }
}

#[cfg(test)]
#[path = "placement_group_history_tests.rs"]
mod tests;

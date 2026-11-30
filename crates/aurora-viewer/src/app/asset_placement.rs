//! Keep the circuit alive while the resident retires a staged asset. A normal
//! inventory rez has no transaction ID in the object updates, so another object
//! creation must wait until the stage can no longer be mistaken for that copy.

use super::App;
use crate::world::{World, objects::ObjKey};
use aurora_net::{NetCommand, RegionHandle, build::BuildCmd};
use std::time::{Duration, Instant};
use uuid::Uuid;

#[derive(Default)]
pub(super) struct PlacementIo {
    waiting: Vec<Held>,
    logout_requested: Option<Instant>,
}

struct Held {
    region: Option<RegionHandle>,
    cmd: NetCommand,
    actor: Uuid,
    since: Instant,
    targets: Vec<(ObjKey, Uuid)>,
}

impl Held {
    fn new(world: &World, cmd: NetCommand, actor: Uuid) -> Option<Self> {
        // Duplicate names its sources by region-local id. That number can be
        // reassigned before this command is delivered.
        let targets = match &cmd {
            NetCommand::Build(BuildCmd::Duplicate { handle, local_ids, .. }) => local_ids
                .iter()
                .map(|&local_id| {
                    let key = ObjKey { region: *handle, local_id };
                    let object = world.objects.get(world.objects.index_of(&key)?)?;
                    Some((key, object.full_id))
                })
                .collect::<Option<Vec<_>>>()?,
            _ => Vec::new(),
        };
        Some(Self {
            region: world.main_region,
            cmd,
            actor,
            since: Instant::now(),
            targets,
        })
    }

    fn current(&self, world: &World) -> bool {
        self.region == world.main_region
            && self.targets.iter().all(|(key, id)| {
                world
                    .objects
                    .index_of(key)
                    .and_then(|i| world.objects.get(i))
                    .is_some_and(|o| o.full_id == *id)
            })
    }
}

/// A create-selected birth can compete with the staged copy for attribution.
/// DuplicateOnRay sends DuplicateFlags=0. An ordinary unselected rez cannot
/// match this receipt and can proceed immediately.
fn other_selected_creation(cmd: &NetCommand) -> bool {
    match cmd {
        NetCommand::Build(BuildCmd::RezInventory(rez)) => rez.selected && !rez.placement_preview,
        NetCommand::Build(BuildCmd::Add(prim)) => prim.add_flags & crate::build::FLAGS_CREATE_SELECTED != 0,
        NetCommand::Build(BuildCmd::Duplicate {
            flags,
            placement_source: None,
            ..
        }) => flags & crate::build::FLAGS_CREATE_SELECTED != 0,
        NetCommand::RestoreInventoryObject(_) => true,
        _ => false,
    }
}

fn travel(cmd: &NetCommand) -> bool {
    matches!(
        cmd,
        NetCommand::TeleportTo { .. }
            | NetCommand::TeleportLandmark(_)
            | NetCommand::TeleportToRegion { .. }
            | NetCommand::TeleportHome
            | NetCommand::AcceptLure { .. }
    )
}

impl App {
    pub(super) fn placement_pointer_blocked(&self) -> bool {
        !self.focused || self.exit_prompt.open || self.tp_overlay.is_some() || !self.placement_pointer_inside
    }

    /// Called after RLVa checks, just before dispatch. A held command is
    /// validated again on delivery. Object identity is scoped to this session.
    pub(super) fn placement_route(&mut self, cmd: NetCommand, actor: Uuid, released: bool) -> Option<NetCommand> {
        if matches!(cmd, NetCommand::TeleportCancel) {
            self.placement_io.waiting.retain(|held| !travel(&held.cmd));
        }
        if !released && travel(&cmd) && self.build.placer_cleanup_pending() {
            self.leave_placement();
            if self.build.placer_cleanup_pending() {
                // A newer teleport replaces a destination that has not been sent.
                self.placement_io.waiting.retain(|held| !travel(&held.cmd));
                self.placement_io.waiting.extend(Held::new(&self.world, cmd, actor));
                return None;
            }
        }
        if let NetCommand::Build(
            duplicate @ BuildCmd::Duplicate {
                placement_source: Some(_), ..
            },
        ) = &cmd
            && !self.build.dispatch_draft_copy(&self.world, &self.settings.build, duplicate, true)
        {
            return None;
        }
        if let NetCommand::Build(BuildCmd::RezInventory(rez)) = &cmd
            && rez.placement_preview
        {
            self.build.note_draft_inventory_dispatch(rez.item.id, rez.handle);
        }
        if other_selected_creation(&cmd) {
            if !released && self.build.placer_waiting_for_identity() {
                self.placement_io.waiting.extend(Held::new(&self.world, cmd, actor));
                return None;
            }
            let single = match &cmd {
                NetCommand::Build(BuildCmd::Add(prim)) => Some(prim.handle),
                NetCommand::Build(BuildCmd::RezInventory(rez)) if rez.item.flags & crate::ui::inventory::OBJECT_HAS_MULTIPLE_ITEMS == 0 => {
                    Some(rez.handle)
                }
                _ => None,
            };
            self.build.external_placement_rez(single);
        }
        Some(cmd)
    }

    pub(super) fn leave_placement(&mut self) {
        if self.build.tool == crate::build::Tool::ObjectPlacer {
            self.build.set_tool(crate::build::Tool::Edit);
        }
        self.build.cancel_placer_for_exit(&self.world);
        self.flush_build();
    }

    pub(super) fn logout_after_placement(&mut self) {
        self.placement_io.waiting.clear();
        if self.build.placer_cleanup_pending() || self.build.tool == crate::build::Tool::ObjectPlacer {
            self.leave_placement();
        }
        if self.build.placer_cleanup_pending() {
            self.placement_io.logout_requested.get_or_insert_with(Instant::now);
        } else {
            self.net.send(NetCommand::Logout);
        }
    }

    /// Poll independently of visibility of Build or the world viewport.
    pub(super) fn advance_placement_io(&mut self, now: Instant) {
        if let Some(started) = self.placement_io.logout_requested {
            self.build.cancel_placer_for_exit(&self.world);
            self.flush_build();
            if self.in_world() && self.build.placer_cleanup_pending() && now.duration_since(started) < Duration::from_secs(15) {
                return;
            }
            self.placement_io.logout_requested = None;
            if self.in_world() {
                self.exit_prompt.logout_sent(now);
                self.net.send(NetCommand::Logout);
            }
            return;
        }
        for held in std::mem::take(&mut self.placement_io.waiting) {
            if !self.in_world() || !held.current(&self.world) {
                continue;
            }
            let waiting = if travel(&held.cmd) {
                self.build.placer_cleanup_pending()
            } else {
                self.build.placer_waiting_for_identity()
            };
            if waiting && now.saturating_duration_since(held.since) < Duration::from_secs(15) {
                self.placement_io.waiting.push(held);
            } else {
                self.send_placement_routed(held.cmd, held.actor, true);
            }
        }
    }

    pub(super) fn waiting_to_logout(&self) -> bool {
        self.placement_io.logout_requested.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placer_deferred_duplicate_never_targets_a_reused_local_id() {
        let mut world = World::new(std::sync::Arc::new(crate::scene::avatar::AvatarLibrary::load()));
        for event in crate::demo::events() {
            world.apply(event);
        }
        let (idx, key) = world
            .objects
            .iter()
            .find(|(_, o)| o.parent_id == 0 && !o.is_avatar())
            .map(|(i, o)| (i, o.key))
            .expect("a root object in the plaza");
        let cmd = NetCommand::Build(BuildCmd::Duplicate {
            placement_source: None,
            handle: key.region,
            local_ids: vec![key.local_id],
            offset: glam::Vec3::ZERO,
            flags: crate::build::FLAGS_CREATE_SELECTED,
            group_id: Uuid::nil(),
        });
        let held = Held::new(&world, cmd, Uuid::nil()).expect("target exists");
        assert!(held.current(&world));
        world.objects.get_mut(idx).unwrap().full_id = Uuid::new_v4();
        assert!(!held.current(&world));
    }
}

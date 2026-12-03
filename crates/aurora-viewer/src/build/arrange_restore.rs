//! Resolve an inventory original to a local preview before offering a simulator
//! sample. Disk reads and drawing share this state, including a definitive miss.
use super::BuildTool;
use crate::{
    app::inventory_drag::placer_cargo,
    cache::scene_preview::{self, PreviewKey},
    scene::arrange_preview::recipe::PreviewRecipe,
    world::{World, inventory::FetchState},
};
use crossbeam_channel::{Receiver, TryRecvError};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};
use uuid::Uuid;

const MAX_RESTORES: usize = super::object_placer::MAX_CACHE_SAMPLES;
const RESTORE_TIMEOUT: Duration = Duration::from_secs(30);

enum Stage {
    Reading(Receiver<Option<Arc<PreviewRecipe>>>),
    Preparing(Arc<PreviewRecipe>),
}

struct Pending {
    key: PreviewKey,
    stage: Stage,
    started: Instant,
}

#[derive(Default)]
pub(super) struct Restores {
    account: Uuid,
    grid: String,
    revision: Option<u64>,
    active: HashMap<Uuid, Pending>,
    misses: HashMap<Uuid, PreviewKey>,
    // A write to an original with a hidden asset UUID can carry new content
    // even if all its visible fields match. Remember the exact record to retire.
    hidden: HashMap<Uuid, PreviewKey>,
}

enum Lookup {
    Miss,
    Waiting,
    Ready(Arc<PreviewRecipe>),
}

impl Restores {
    pub(super) fn open(account: Uuid, grid: &str) -> Self {
        Self {
            account,
            grid: grid.to_owned(),
            ..Default::default()
        }
    }

    fn key(&self, world: &World, item: Uuid) -> Option<(PreviewKey, bool)> {
        if self.account.is_nil()
            || self.account != world.agent_id
            || world.rlva.has("showinv")
            || world.rlva_drops_picks()
            || world.rlva.camera_texture().is_some()
        {
            return None;
        }
        let row = placer_cargo(world, item)?;
        if row.id != item || row.owner != self.account {
            return None;
        }
        let hidden = row.asset_id.is_nil();
        let version = if hidden {
            // Inventory::apply_cache accepts cached inventory only for a folder
            // matching the login skeleton. Use that same server version here.
            let folder = world.inventory.folders.get(&row.parent)?;
            if folder.library || folder.state != FetchState::Fetched || folder.info.version < 0 || !folder.items.contains(&row.id) {
                return None;
            }
            Some(folder.info.version)
        } else {
            None
        };
        Some((PreviewKey::new(self.account, &self.grid, row, version)?, hidden))
    }

    pub(super) fn elapsed(&self, id: Uuid) -> Option<Duration> {
        Some(self.active.get(&id)?.started.elapsed())
    }

    fn forget_changed(&mut self, id: Uuid) {
        self.misses.remove(&id);
        self.active.remove(&id);
        if let Some(old) = self.hidden.remove(&id) {
            scene_preview::remove(old);
        }
    }

    fn sync(&mut self, world: &World, now: Instant) {
        if self.account.is_nil() {
            return;
        }
        let items = &world.inventory.items;
        let revision = items.revision();
        if let Some(old) = self.revision.replace(revision).filter(|old| *old != revision)
            && !(self.active.is_empty() && self.misses.is_empty() && self.hidden.is_empty())
        {
            if let Some(changed) = items.changed_since(old) {
                for id in changed {
                    self.forget_changed(id);
                }
            } else {
                self.active.clear();
                self.misses.clear();
                for (_, key) in self.hidden.drain() {
                    scene_preview::remove(key);
                }
            }
        }
        self.active.retain(|id, pending| {
            if now.saturating_duration_since(pending.started) < RESTORE_TIMEOUT {
                return true;
            }
            log::debug!("Scene Builder preview restore timed out for {id}");
            self.misses.insert(*id, pending.key);
            false
        });
    }

    fn lookup(&mut self, world: &World, id: Uuid, now: Instant) -> Lookup {
        let Some((key, hidden)) = self.key(world, id) else {
            self.active.remove(&id);
            return Lookup::Miss;
        };
        if self.misses.get(&id) == Some(&key) {
            return Lookup::Miss;
        }
        if self.active.get(&id).is_some_and(|p| p.key != key) {
            self.active.remove(&id);
        }
        if !self.active.contains_key(&id) {
            if self.active.len() >= MAX_RESTORES {
                return Lookup::Waiting;
            }
            let Some(receiver) = scene_preview::read(key) else {
                return Lookup::Miss;
            };
            if hidden {
                self.hidden.insert(id, key);
            }
            self.active.insert(
                id,
                Pending {
                    key,
                    stage: Stage::Reading(receiver),
                    started: now,
                },
            );
        }
        let pending = self.active.get_mut(&id).expect("inserted or existing restore");
        if let Stage::Reading(receiver) = &pending.stage {
            match receiver.try_recv() {
                Ok(Some(recipe)) => {
                    pending.stage = Stage::Preparing(recipe);
                }
                Err(TryRecvError::Empty) => return Lookup::Waiting,
                Ok(None) | Err(TryRecvError::Disconnected) => {
                    self.active.remove(&id);
                    self.misses.insert(id, key);
                    return Lookup::Miss;
                }
            }
        }
        match &pending.stage {
            Stage::Preparing(recipe) => Lookup::Ready(recipe.clone()),
            Stage::Reading(_) => Lookup::Waiting,
        }
    }
}

impl BuildTool {
    pub(crate) fn arrange_sync_recipes(&mut self, world: &World, now: Instant) {
        self.arrange_restores.sync(world, now);
    }

    pub(super) fn wait_for_arrange_restore(&mut self, world: &World, item: Uuid, now: Instant) -> bool {
        !matches!(self.arrange_restores.lookup(world, item, now), Lookup::Miss)
    }

    pub(crate) fn arrange_restoring_items(&self) -> impl Iterator<Item = Uuid> + '_ {
        self.arrange_restores.active.keys().copied()
    }

    pub(crate) fn arrange_retain_restores(&mut self, wanted: &HashSet<Uuid>) {
        self.arrange_restores.active.retain(|id, _| wanted.contains(id));
    }

    pub(crate) fn arrange_restore_recipe(&mut self, world: &World, item: Uuid) -> Option<Arc<PreviewRecipe>> {
        match self.arrange_restores.lookup(world, item, Instant::now()) {
            Lookup::Ready(recipe) => Some(recipe),
            _ => None,
        }
    }

    pub(crate) fn arrange_persistable_sample(&self, item: Uuid, root: Uuid) -> bool {
        self.prepare_samples().any(|(id, source, ..)| id == item && source == root)
    }

    pub(crate) fn arrange_store_recipe(&mut self, world: &World, item: Uuid, recipe: PreviewRecipe) {
        if let Some((key, hidden)) = self.arrange_restores.key(world, item) {
            if hidden {
                self.arrange_restores.hidden.insert(item, key);
            }
            self.arrange_restores.misses.remove(&item);
            self.arrange_restores.active.remove(&item);
            scene_preview::write(key, Arc::new(recipe));
        }
    }

    pub(crate) fn arrange_finished_restore(&mut self, item: Uuid) {
        if let Some(pending) = self.arrange_restores.active.remove(&item) {
            log::debug!(
                "Scene Builder restored preview {item} from disk in {} ms without a sample rez",
                pending.started.elapsed().as_millis()
            );
        }
    }

    pub(crate) fn arrange_reject_recipe(&mut self, _world: &World, item: Uuid) {
        if let Some(pending) = self.arrange_restores.active.remove(&item) {
            self.arrange_restores.misses.insert(item, pending.key);
        }
    }
}

//! Local placement offsets, one signed distance per original inventory item.
//! Each item has its own file, so independent edits in two viewer instances
//! cannot overwrite the rest of the pack. Links always supply their target ID.
use crossbeam_channel::{Receiver, TryRecvError, bounded};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use uuid::Uuid;

pub(super) const LIMIT: f32 = 128.;

enum Value {
    Loading(Receiver<f32>),
    Ready(f32),
}

#[derive(Default)]
pub(super) struct AssetOffsets {
    folder: Option<PathBuf>,
    values: HashMap<Uuid, Value>,
    dirty: HashMap<Uuid, f32>,
    pending: HashSet<Uuid>,
    revision: u64,
    last_edit: Option<Instant>,
}

impl AssetOffsets {
    pub(super) fn for_account(account_dir: PathBuf, grid: &str) -> Self {
        Self {
            folder: Some(account_dir.join("asset_placement_offsets").join(grid)),
            values: HashMap::new(),
            dirty: HashMap::new(),
            pending: Default::default(),
            revision: 0,
            last_edit: None,
        }
    }

    /// Fetch only items the resident actually browses. Returning None keeps
    /// an existing saved offset from arriving after the first visible pose.
    pub(super) fn prepare(&mut self, id: Uuid) -> Option<f32> {
        let value = self.values.entry(id).or_insert_with(|| {
            let Some(folder) = &self.folder else { return Value::Ready(0.) };
            let file = folder.join(format!("{id}.json"));
            let (tx, rx) = bounded(1);
            // In the same queue as saves so immediate relogins see the last edit.
            crate::saves::change(file.clone(), move || {
                let _ = tx.send(read(&file));
            });
            self.pending.insert(id);
            Value::Loading(rx)
        });
        match value {
            Value::Ready(offset) => Some(*offset),
            Value::Loading(rx) => {
                let offset = match rx.try_recv() {
                    Ok(offset) => offset,
                    Err(TryRecvError::Empty) => return None,
                    Err(TryRecvError::Disconnected) => 0.,
                };
                *value = Value::Ready(offset);
                self.pending.remove(&id);
                self.revision = self.revision.wrapping_add(1);
                Some(offset)
            }
        }
    }

    pub(super) fn poll_revision(&mut self) -> u64 {
        if !self.pending.is_empty() {
            for id in self.pending.iter().copied().collect::<Vec<_>>() {
                self.prepare(id);
            }
        }
        self.revision
    }

    pub(super) fn get(&self, id: Uuid) -> f32 {
        match self.values.get(&id) {
            Some(Value::Ready(value)) => *value,
            _ => 0.,
        }
    }

    pub(super) fn set(&mut self, id: Uuid, value: f32) {
        if id.is_nil() || !value.is_finite() {
            return;
        }
        let value = value.clamp(-LIMIT, LIMIT);
        if matches!(self.values.get(&id), Some(Value::Ready(previous)) if *previous == value) {
            return;
        }
        self.values.insert(id, Value::Ready(value));
        self.pending.remove(&id);
        self.revision = self.revision.wrapping_add(1);
        if self.folder.is_some() {
            self.dirty.insert(id, value);
            self.last_edit = Some(Instant::now());
        }
    }

    /// A panel rate drag can change on every frame. Publish the last value
    /// after a short pause, or immediately on closing the tool/session.
    pub(super) fn flush_if_idle(&mut self, now: Instant) {
        if self
            .last_edit
            .is_some_and(|edit| now.saturating_duration_since(edit) >= Duration::from_millis(300))
        {
            self.flush();
        }
    }

    pub(super) fn flush(&mut self) {
        self.last_edit = None;
        let Some(folder) = &self.folder else { return };
        for (id, value) in self.dirty.drain() {
            let file = folder.join(format!("{id}.json"));
            crate::saves::replace(file.clone(), move || {
                if let Err(error) = write(&file, value) {
                    log::warn!("Cannot save placement offset for {id}: {error}");
                }
            });
        }
    }
}

impl Drop for AssetOffsets {
    fn drop(&mut self) {
        self.flush();
    }
}

fn read(path: &Path) -> f32 {
    match std::fs::read_to_string(path) {
        Ok(text) => match text.trim().parse::<f32>() {
            Ok(value) if value.is_finite() => value.clamp(-LIMIT, LIMIT),
            _ => {
                log::warn!("Invalid placement offset in {}", path.display());
                0.
            }
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0.,
        Err(error) => {
            log::warn!("Cannot read placement offset {}: {error}", path.display());
            0.
        }
    }
}

fn write(path: &Path, value: f32) -> std::io::Result<()> {
    if value == 0. {
        return match std::fs::remove_file(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        };
    }
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    crate::atomic_file::write(path, value.to_string().as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loaded(store: &mut AssetOffsets, id: Uuid) -> f32 {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(value) = store.prepare(id) {
                return value;
            }
            assert!(Instant::now() < until);
            std::thread::yield_now();
        }
    }

    #[test]
    fn placement_offsets_survive_relogin_isolate_accounts_and_grids_and_clear_zero() {
        let root = std::env::temp_dir().join(format!("aurora-placement-{}", Uuid::new_v4()));
        let account = root.join("first-account");
        let tree = Uuid::new_v4();
        let bush = Uuid::new_v4();
        let for_account = |grid| AssetOffsets::for_account(account.clone(), grid);
        let mut store = for_account("agni");
        assert_eq!(loaded(&mut store, tree), 0.);
        store.set(tree, -0.05);
        store.set(tree, -0.12);
        store.set(bush, 0.03);
        drop(store);

        // A new session read may be queued before the old session has written.
        let mut reloaded = for_account("agni");
        assert_eq!(loaded(&mut reloaded, tree), -0.12);
        assert_eq!(loaded(&mut reloaded, bush), 0.03);
        assert_eq!(loaded(&mut for_account("aditi"), tree), 0.);
        assert_eq!(
            loaded(&mut AssetOffsets::for_account(root.join("second-account"), "agni"), tree),
            0.
        );

        let path = reloaded.folder.as_ref().unwrap().join(format!("{tree}.json"));
        reloaded.set(tree, 0.);
        drop(reloaded);
        let mut after_reset = for_account("agni");
        assert_eq!(loaded(&mut after_reset, tree), 0.);
        assert!(!path.exists());
        assert_eq!(loaded(&mut after_reset, bush), 0.03);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn placement_offsets_sanitize_values_and_keep_an_explicit_edit_during_load() {
        let root = std::env::temp_dir().join(format!("aurora-placement-{}", Uuid::new_v4()));
        let id = Uuid::new_v4();
        let mut store = AssetOffsets::for_account(root.clone(), "agni");
        let path = store.folder.as_ref().unwrap().join(format!("{id}.json"));
        write(&path, -1.).unwrap();
        store.prepare(id);
        store.set(id, f32::INFINITY);
        store.set(id, -200.);
        assert_eq!(loaded(&mut store, id), -LIMIT);
        store.flush_if_idle(Instant::now() + Duration::from_secs(1));
        assert!(crate::saves::wait_for(&path, crate::saves::BEFORE_READ));
        assert_eq!(read(&path), -LIMIT);
        assert!(store.dirty.is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }
}

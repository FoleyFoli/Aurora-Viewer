//! Arrange-only inventory exclusions. Row UUIDs preserve independent pack aliases.
use crate::world::inventory::{Inventory, actions};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};
use uuid::Uuid;

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct BrowserPrefs {
    hidden: HashSet<Uuid>,
    pub(crate) skip_confirmation: bool,
    #[serde(skip)]
    path: Option<PathBuf>,
}

impl BrowserPrefs {
    pub(crate) fn load(folder: &Path, grid: &str) -> Self {
        let path = folder.join("arrange-browser").join(grid).join("view.json");
        crate::saves::wait_for(&path, crate::saves::BEFORE_READ);
        let mut prefs = Self::read(&path);
        prefs.path = Some(path);
        prefs
    }

    fn read(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub(crate) fn hidden(&self, inv: &Inventory, row: Uuid) -> bool {
        if self.hidden.is_empty() {
            return false;
        }
        let packs = super::object_placer_source::pack_root(inv);
        for ancestor in actions::ancestors(inv, row) {
            if self.hidden.contains(&ancestor) {
                return true;
            }
            // Packs are a separate top-level branch in this view.
            if Some(ancestor) == packs {
                break;
            }
        }
        false
    }

    pub(crate) fn directly_hidden(&self, row: Uuid) -> bool {
        self.hidden.contains(&row)
    }

    pub(crate) fn change(&mut self, row: Option<(Uuid, bool)>, skip: Option<bool>) {
        self.apply(row, skip);
        if let Some(path) = self.path.clone() {
            crate::saves::change(path.clone(), move || {
                let mut saved = Self::read(&path);
                saved.apply(row, skip);
                if let Some(parent) = path.parent()
                    && let Err(err) =
                        std::fs::create_dir_all(parent).and_then(|()| crate::atomic_file::write(&path, &serde_json::to_vec(&saved)?))
                {
                    log::warn!("Cannot save Arrange browser preferences: {err}");
                }
            });
        }
    }

    fn apply(&mut self, row: Option<(Uuid, bool)>, skip: Option<bool>) {
        if let Some((id, hidden)) = row {
            if hidden {
                self.hidden.insert(id);
            } else {
                self.hidden.remove(&id);
            }
        }
        if let Some(skip) = skip {
            self.skip_confirmation = skip;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build::object_placer_source::tests::{id, inventory};
    #[test]
    fn arrange_browser_exclusions_and_confirmation_survive_relogin_only_for_that_account_and_grid() {
        let root = std::env::temp_dir().join(format!("aurora-arrange-browser-{}", Uuid::new_v4()));
        let account = root.join("first");
        let other = root.join("second");
        let inv = inventory();
        let mut first = BrowserPrefs::load(&account, "grid-one");
        first.change(Some((id(6), true)), Some(true));
        first.change(Some((id(2), true)), None);
        let mut loaded = BrowserPrefs::load(&account, "grid-one");
        assert!(loaded.hidden(&inv, id(10)) && loaded.skip_confirmation);
        assert!(!loaded.hidden(&inv, id(20)));
        assert!(!BrowserPrefs::load(&other, "grid-one").skip_confirmation);
        assert!(!BrowserPrefs::load(&account, "grid-two").hidden(&inv, id(10)));
        loaded.change(Some((id(6), false)), None);
        assert!(!BrowserPrefs::load(&account, "grid-one").hidden(&inv, id(10)));
        std::fs::remove_dir_all(root).unwrap();
    }
}

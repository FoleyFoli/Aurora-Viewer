//! Bootstrap a small, ordinary inventory pack the first time Asset Placement opens.
//! The grid supplies the objects. Link only owned copies received in our originals
//! folder. A journal per inventory root survives relogging or deleting the pack.

use super::object_placer_source::{EXAMPLE_PACK, destination, named_child, object, pack_root};
use crate::world::inventory::{FetchState, Inventory, actions};
use crate::world::wearable_favorites;
use aurora_net::inventory::operations::{CopyItem, Mutation, Operation};
use serde::{Deserialize, Serialize};
use std::time::Instant;
use uuid::Uuid;

const ORIGINALS: &str = "Placement Samples";
const MAX_SAMPLES: usize = 2;
const COPY_WAIT_SECS: u64 = 90;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Sample {
    name: String,
    creator: Uuid,
    asset: Uuid,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) enum Setup {
    Waiting {
        samples: Vec<Sample>,
        since: u64,
        links_sent: bool,
    },
    Finished,
}

pub(crate) struct Step {
    pub state: Setup,
    pub change: Option<Mutation>,
    pub focus: Option<Uuid>,
}

fn done(focus: Option<Uuid>) -> Step {
    Step {
        state: Setup::Finished,
        change: None,
        focus,
    }
}

fn fetched(inv: &mut Inventory, id: Uuid) -> bool {
    inv.request_shown(id, Instant::now());
    inv.folders.get(&id).is_some_and(|f| f.state == FetchState::Fetched)
}

// Library category labels are catalog data supplied by the grid. Prefer the
// Objects folder's type code on localized grids. Unknown catalogs may omit
// scenery entirely; never fall back to another category or to personal items.
fn scenery(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "landscaping" | "trees, plants and grasses" | "trees, plants, and grasses" | "trees" | "plants" | "rocks"
    )
}

fn rank(name: &str) -> Option<usize> {
    let name = name.to_ascii_lowercase();
    ["rock", "stone", "paver", "planter", "fern", "shrub", "palm", "tree", "grass"]
        .iter()
        .position(|word| {
            name.split(|c: char| !c.is_alphabetic())
                .any(|part| part == *word || part.strip_suffix('s') == Some(*word))
        })
}

/// Read only the Library root, its Objects folder and at most four direct
/// scenery collections. Never recurse into inventory or an arbitrary folder.
fn library_samples(inv: &mut Inventory) -> Option<Vec<Uuid>> {
    if inv.lib_root.is_nil() || inv.lib_owner.is_nil() {
        return Some(Vec::new());
    }
    if !fetched(inv, inv.lib_root) {
        return inv
            .folders
            .get(&inv.lib_root)
            .filter(|f| f.state == FetchState::Failed)
            .map(|_| vec![]);
    }
    let root = inv.lib_root;
    let children = &inv.folders[&root].children;
    let objects = children
        .iter()
        .filter_map(|id| inv.folders.get(id))
        .filter(|f| f.library && f.info.parent == root && (f.info.type_default == 6 || f.info.name.eq_ignore_ascii_case("Objects")))
        .min_by_key(|f| (f.info.type_default != 6, f.info.id))
        .map(|f| f.info.id);
    let mut folders: Vec<_> = children
        .iter()
        .filter_map(|id| inv.folders.get(id))
        .filter(|f| f.library && f.info.parent == root && scenery(&f.info.name))
        .map(|f| f.info.id)
        .collect();
    if let Some(objects) = objects {
        if !fetched(inv, objects) && inv.folders[&objects].state != FetchState::Failed {
            return None;
        }
        folders.extend(
            inv.folders[&objects]
                .children
                .iter()
                .filter_map(|id| inv.folders.get(id))
                .filter(|f| f.library && f.info.parent == objects && scenery(&f.info.name))
                .map(|f| f.info.id),
        );
    }
    folders.sort_unstable();
    folders.dedup();
    folders.truncate(4);
    if let Some(objects) = objects {
        folders.push(objects);
    }
    let mut found = Vec::new();
    for id in folders {
        if !fetched(inv, id) && inv.folders[&id].state != FetchState::Failed {
            return None;
        }
        for row in inv.folders[&id].items.iter().filter_map(|item| inv.items.get(item)) {
            if row.parent != id
                || row.asset_type != 6
                || row.inv_type != 6
                || row.flags & crate::ui::inventory::OBJECT_HAS_MULTIPLE_ITEMS != 0
                || row.group_owned
                || row.next_owner_mask & actions::COPY == 0
            {
                continue;
            }
            let order = rank(&row.name);
            if order.is_some() || Some(id) != objects {
                found.push((order.unwrap_or(9), row.name.to_ascii_lowercase(), row.id));
            }
        }
    }
    found.sort_unstable();
    let mut seen = std::collections::HashSet::new();
    Some(
        found
            .into_iter()
            .filter(|(_, name, _)| seen.insert(name.clone()))
            .take(MAX_SAMPLES)
            .map(|(_, _, id)| id)
            .collect(),
    )
}

fn folder(change: &mut Mutation, parent: Uuid, name: &str) -> Uuid {
    let (create, id) = wearable_favorites::create_folder(parent, name);
    change.operations.extend(create.operations);
    change.refresh.extend(create.refresh);
    id
}

/// A returned step must be journalled before its mutation is submitted.
/// The application serializes it alongside normal inventory edits and only
/// calls this while an unrestricted Asset Placement panel is actually open.
pub(crate) fn next(inv: &mut Inventory, state: Option<&Setup>, bridge_busy: bool, now: u64, library_timeout: bool) -> Option<Step> {
    if state == Some(&Setup::Finished) || inv.root.is_nil() || inv.owner.is_nil() || inv.requests_held() {
        return None;
    }
    if !fetched(inv, inv.root) {
        return None;
    }
    let brand = named_child(inv, inv.root, wearable_favorites::ROOT);
    if let Some(brand) = brand
        && !fetched(inv, brand)
    {
        return None;
    }
    let originals = brand.and_then(|id| named_child(inv, id, ORIGINALS));
    if let Some(Setup::Waiting {
        samples,
        since,
        links_sent,
    }) = state
    {
        let expired = now.saturating_sub(*since) >= COPY_WAIT_SECS;
        let Some(packs) = pack_root(inv) else {
            return expired.then(|| done(None));
        };
        if !fetched(inv, packs) {
            return None;
        }
        let Some(pack) = named_child(inv, packs, EXAMPLE_PACK) else {
            return expired.then(|| done(None));
        };
        if samples.is_empty() {
            return Some(done(Some(pack)));
        }
        let Some(originals) = originals else {
            return expired.then(|| done(Some(pack)));
        };
        if !fetched(inv, originals) || !fetched(inv, pack) {
            return None;
        }
        let copied: Vec<_> = samples
            .iter()
            .filter_map(|sample| {
                inv.folders[&originals]
                    .items
                    .iter()
                    .filter_map(|id| inv.items.get(id))
                    .find(|it| {
                        it.parent == originals
                            && object(inv, it.id) == Some(it.id)
                            && it.name == sample.name
                            && it.creator == sample.creator
                            && (it.asset_id.is_nil() || sample.asset.is_nil() || it.asset_id == sample.asset)
                    })
                    .map(|it| it.id)
            })
            .collect();
        let existing: std::collections::HashSet<_> = inv.folders[&pack]
            .items
            .iter()
            .filter_map(|id| inv.items.get(id))
            .filter(|it| it.parent == pack && it.asset_type == 24)
            .map(|it| it.asset_id)
            .collect();
        let missing: Vec<_> = copied.iter().copied().filter(|id| !existing.contains(id)).collect();
        if missing.is_empty() && (copied.len() == samples.len() || expired) {
            return Some(done(Some(pack)));
        }
        if *links_sent {
            return expired.then(|| done(Some(pack)));
        }
        if copied.len() < samples.len() && !expired || missing.is_empty() {
            return None;
        }
        let change = wearable_favorites::link(inv, &missing, pack)?;
        return Some(Step {
            state: Setup::Waiting {
                samples: samples.clone(),
                since: now,
                links_sent: true,
            },
            change: Some(change),
            focus: None,
        });
    }
    // Existing collections (including empty ones) and the retained originals
    // of a removed pack suppress first-run installation even on a new device.
    if pack_root(inv).is_some() || originals.is_some() {
        return Some(done(None));
    }
    let ids = library_samples(inv).or_else(|| library_timeout.then(Vec::new))?;
    let mut change = Mutation::default();
    let packs = destination(inv, None, bridge_busy, &mut change).ok()?;
    let brand = brand.or_else(|| {
        change.operations.iter().find_map(|op| match op {
            Operation::Folder { id, parent, name, .. } if *parent == inv.root && name == wearable_favorites::ROOT => Some(*id),
            _ => None,
        })
    })?;
    folder(&mut change, packs, EXAMPLE_PACK);
    let mut samples = Vec::new();
    if !ids.is_empty() {
        let originals = folder(&mut change, brand, ORIGINALS);
        for id in ids {
            let it = &inv.items[&id];
            samples.push(Sample {
                name: it.name.clone(),
                asset: it.asset_id,
                creator: it.creator,
            });
            change.copies.push(CopyItem {
                item: id,
                owner: inv.lib_owner,
                parent: originals,
                name: String::new(),
            });
        }
    }
    change.refresh.sort_unstable();
    change.refresh.dedup();
    Some(Step {
        state: Setup::Waiting {
            samples,
            since: now,
            links_sent: false,
        },
        change: Some(change),
        focus: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::inventory::Folder;
    use aurora_net::inventory::{InvFolder, InvItem};
    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }
    fn add_folder(inv: &mut Inventory, id: Uuid, parent: Uuid, name: &str, kind: i32, library: bool) {
        if let Some(p) = inv.folders.get_mut(&parent) {
            p.children.push(id);
        }
        inv.folders.insert(
            id,
            Folder {
                info: InvFolder {
                    id,
                    parent,
                    name: name.into(),
                    type_default: kind,
                    ..Default::default()
                },
                children: vec![],
                items: vec![],
                state: FetchState::Fetched,
                library,
            },
        );
    }
    fn add_item(inv: &mut Inventory, id: Uuid, parent: Uuid, name: &str, source: Uuid) {
        inv.folders.get_mut(&parent).unwrap().items.push(id);
        inv.items.insert(
            id,
            InvItem {
                id,
                parent,
                name: name.into(),
                creator: Uuid::from_u128(999),
                owner: if inv.folders[&parent].library { inv.lib_owner } else { inv.owner },
                asset_type: 6,
                inv_type: 6,
                owner_mask: actions::COPY,
                next_owner_mask: actions::COPY,
                asset_id: source,
                ..Default::default()
            },
        );
    }
    fn inv() -> Inventory {
        let mut inv = Inventory {
            root: id(1),
            owner: id(2),
            lib_root: id(10),
            lib_owner: id(11),
            ..Default::default()
        };
        add_folder(&mut inv, id(1), id(0), "My Inventory", 8, false);
        add_folder(&mut inv, id(3), id(1), "My trees", -1, false);
        add_item(&mut inv, id(4), id(3), "Rock", id(555));
        add_folder(&mut inv, id(10), id(0), "Library", 8, true);
        add_folder(&mut inv, id(12), id(10), "Objets", 6, true);
        add_folder(&mut inv, id(13), id(12), "Landscaping", -1, true);
        add_folder(&mut inv, id(14), id(12), "Vehicles", -1, true);
        add_item(&mut inv, id(15), id(13), "Limestone paver", id(555));
        add_item(&mut inv, id(16), id(13), "Basalt rock", id(556));
        add_item(&mut inv, id(17), id(14), "Rock vehicle", id(557));
        add_item(&mut inv, id(18), id(12), "Rocket", id(558));
        add_item(&mut inv, id(19), id(13), "Boulder", id(559));
        inv
    }

    #[test]
    fn placement_example_reads_only_library_scenery_and_previous_copy_permissions() {
        let mut inv = inv();
        assert_eq!(library_samples(&mut inv), Some(vec![id(16), id(15)]));
        inv.items.get_mut(&id(16)).unwrap().flags = crate::ui::inventory::OBJECT_HAS_MULTIPLE_ITEMS;
        inv.items.get_mut(&id(15)).unwrap().next_owner_mask = 0;
        assert_eq!(library_samples(&mut inv), Some(vec![id(19)]));
        assert!(inv.queue.is_empty());
        inv.folders.get_mut(&id(13)).unwrap().state = FetchState::Unknown;
        assert!(library_samples(&mut inv).is_none());
        assert_eq!(inv.queue, vec![(id(13), true)]);
    }

    #[test]
    fn placement_example_reconciles_mapped_folders_then_links_only_confirmed_owned_copies() {
        let mut inv = inv();
        let initial = next(&mut inv, None, false, 10, false).unwrap();
        let create = initial.change.unwrap();
        assert_eq!(create.copies.iter().map(|c| c.item).collect::<Vec<_>>(), vec![id(16), id(15)]);
        assert!(create.copies.iter().all(|c| c.owner == inv.lib_owner));
        // The simulator can remap every proposed category UUID.
        add_folder(&mut inv, id(40), id(1), wearable_favorites::ROOT, -1, false);
        add_folder(&mut inv, id(41), id(40), super::super::object_placer_source::PACKS, -1, false);
        add_folder(&mut inv, id(42), id(41), EXAMPLE_PACK, -1, false);
        add_folder(&mut inv, id(43), id(40), ORIGINALS, -1, false);
        add_item(&mut inv, id(50), id(43), "Basalt rock", id(556));
        // A same-creator object elsewhere in personal inventory is never considered.
        add_item(&mut inv, id(52), id(3), "Limestone paver", id(555));
        assert!(next(&mut inv, Some(&initial.state), false, 24, false).is_none());
        add_item(&mut inv, id(51), id(43), "Limestone paver", id(555));
        let link = next(&mut inv, Some(&initial.state), false, 25, false).unwrap();
        let change = link.change.unwrap();
        let [Operation::Links { parent, links }] = change.operations.as_slice() else {
            panic!("expected links")
        };
        assert_eq!(*parent, id(42));
        assert_eq!(links.iter().map(|l| l.target).collect::<Vec<_>>(), vec![id(50), id(51)]);
        assert!(next(&mut inv, Some(&link.state), false, 26, false).is_none());
        for (i, target) in [id(50), id(51)].into_iter().enumerate() {
            let row = id(60 + i as u128);
            add_item(&mut inv, row, id(42), "link", target);
            inv.items.get_mut(&row).unwrap().asset_type = 24;
        }
        let done = next(&mut inv, Some(&link.state), false, 27, false).unwrap();
        assert_eq!(done.focus, Some(id(42)));
        assert_eq!(done.state, Setup::Finished);
        assert!(done.change.is_none());
        assert!(next(&mut inv, Some(&done.state), false, 1000, false).is_none());
    }

    #[test]
    fn placement_example_respects_empty_collections_deleted_packs_and_unavailable_catalogs() {
        let mut inv = inv();
        inv.lib_root = id(111);
        assert!(next(&mut inv, None, false, 0, false).is_none());
        let empty = next(&mut inv, None, false, 15, true).unwrap();
        let change = empty.change.unwrap();
        assert!(change.copies.is_empty());
        assert!(
            change
                .operations
                .iter()
                .any(|op| matches!(op, Operation::Folder{name,..} if name==EXAMPLE_PACK))
        );
        assert!(
            !change
                .operations
                .iter()
                .any(|op| matches!(op, Operation::Folder{name,..} if name==ORIGINALS))
        );
        add_folder(&mut inv, id(40), id(1), wearable_favorites::ROOT, -1, false);
        add_folder(&mut inv, id(41), id(40), super::super::object_placer_source::PACKS, -1, false);
        assert!(next(&mut inv, None, false, 50, false).unwrap().change.is_none());
        // Cancelling/deleting a partly created pack cannot resurrect it.
        let lost = next(&mut inv, Some(&empty.state), false, 500, false).unwrap();
        assert_eq!(lost.state, Setup::Finished);
        assert!(lost.change.is_none());
    }
}

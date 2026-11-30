//! Clipboard copies inside the curated collection. Every copied leaf is an
//! inventory link; an ordinary inventory folder copy could duplicate originals.
use super::object_placer_source::{EditError, label, object, pack_folder, pack_root};
use crate::world::inventory::{FetchState, Inventory, actions};
use aurora_net::{
    inventory::operations::{Mutation, Operation},
    outfits::OutfitLink,
};
use std::collections::{BTreeMap, HashSet};
use uuid::Uuid;

pub(crate) fn member(inv: &Inventory, id: Uuid) -> bool {
    actions::parent(inv, id).is_some_and(|p| pack_folder(inv, p))
        && (pack_folder(inv, id)
            || inv
                .items
                .get(&id)
                .is_some_and(|i| i.asset_type == 24 && inv.items.get(&i.asset_id).map_or(i.inv_type == 6, |t| t.asset_type == 6)))
}

pub(crate) fn row_destination(inv: &Inventory, id: Uuid) -> Option<Uuid> {
    if pack_folder(inv, id) {
        Some(id)
    } else if member(inv, id) {
        actions::parent(inv, id)
    } else {
        None
    }
}

pub(crate) fn pack_link(inv: &Inventory, row: Uuid) -> bool {
    inv.items
        .get(&row)
        .is_some_and(|i| i.asset_type == 24 && pack_folder(inv, i.parent))
}

pub(crate) fn remove_link(
    inv: &Inventory,
    item: Uuid,
    parent: Uuid,
    protected: &HashSet<Uuid>,
    facts: &crate::ui::inventory::Facts,
) -> Result<(Mutation, Uuid), EditError> {
    if actions::parent(inv, item) != Some(parent) {
        return Err(EditError::Refused(aurora_i18n::tr!("placer-packs-readonly").into()));
    }
    let trash = actions::system(inv, 14).ok_or_else(|| EditError::Refused(aurora_i18n::tr!("common-trash-folder-not-found").into()))?;
    move_link(inv, item, trash, true, protected, facts)
}

pub(crate) fn move_link(
    inv: &Inventory,
    item: Uuid,
    to: Uuid,
    trash: bool,
    protected: &HashSet<Uuid>,
    facts: &crate::ui::inventory::Facts,
) -> Result<(Mutation, Uuid), EditError> {
    if !pack_link(inv, item)
        || actions::parent(inv, item) == Some(to)
        || (!trash && !pack_folder(inv, to))
        || !facts.rlva.removable(inv, item)
    {
        return Err(EditError::Refused(aurora_i18n::tr!("placer-packs-readonly").into()));
    }
    let mutation = actions::move_selection(inv, &[item], to, protected, &facts.worn)?;
    Ok((mutation, if trash { actions::parent(inv, item).unwrap_or(to) } else { item }))
}

/// Pack links may have their own display name. The ordinary inventory's F2 is
/// disabled on links; this tool explicitly patches the link UUID, not its target.
pub(crate) fn rename(inv: &Inventory, id: Uuid, draft: &str) -> Result<Option<Mutation>, String> {
    if !member(inv, id) || !actions::mutable(inv, id) {
        return Err(aurora_i18n::tr!("placer-packs-readonly").into());
    }
    let name = actions::clean_name(draft)?;
    if name == label(inv, id) {
        return Ok(None);
    }
    actions::patch(inv, id, aurora_llsd::llsd_map! { "name" => name }).map(Some)
}

/// Read from the original model and allocate only after the complete tree is
/// available. A retry reconstructs the whole plan without issuing partial writes.
pub(crate) fn duplicate_pack_rows(inv: &mut Inventory, to: Uuid, ids: &[Uuid]) -> Result<(Mutation, Uuid), EditError> {
    if !pack_folder(inv, to) || !actions::destination(inv, to) || ids.is_empty() {
        return Err(EditError::Refused(aurora_i18n::tr!("placer-packs-readonly").into()));
    }
    let mut selected = HashSet::new();
    for &id in ids {
        if pack_root(inv) == Some(id) || !member(inv, id) {
            return Err(EditError::Refused(aurora_i18n::tr!("placer-packs-readonly").into()));
        }
        if id == to || actions::under(inv, to, id) {
            return Err(EditError::Refused(
                aurora_i18n::tr!("world-inventory-actions-a-folder-cannot-be-copied-into-itself").into(),
            ));
        }
        selected.insert(id);
    }
    let roots: Vec<_> = ids
        .iter()
        .copied()
        .filter(|id| !actions::ancestors(inv, *id).skip(1).any(|parent| selected.contains(&parent)))
        .collect();
    let mut pending: Vec<_> = roots.iter().rev().map(|&id| (id, to)).collect();
    let mut change = Mutation::default();
    let mut links: BTreeMap<Uuid, Vec<OutfitLink>> = BTreeMap::new();
    let mut seen = HashSet::new();
    let mut focus = to;
    let mut names: HashSet<String> = HashSet::new();
    let now = std::time::Instant::now();
    inv.request_shown(to, now);
    if inv.folders.get(&to).is_some_and(|f| f.state == FetchState::Failed) {
        return Err(EditError::Refused(aurora_i18n::tr!("inventory-move-loading-failed").into()));
    }
    if !inv.folders.get(&to).is_some_and(|f| f.state == FetchState::Fetched) {
        return Err(EditError::Loading);
    }
    let dest = &inv.folders[&to];
    names.extend(dest.items.iter().chain(&dest.children).map(|id| label(inv, *id).to_lowercase()));
    while let Some((id, parent)) = pending.pop() {
        if !seen.insert(id) {
            continue;
        }
        let raw_name = label(inv, id);
        let name = if parent == to {
            let mut candidate = raw_name.to_owned();
            let mut n = 1;
            while !names.insert(candidate.to_lowercase()) {
                n += 1;
                let suffix = format!(" ({n})");
                let mut end = raw_name.len().min(63 - suffix.len());
                while !raw_name.is_char_boundary(end) {
                    end -= 1;
                }
                candidate = format!("{}{}", raw_name[..end].trim_end(), suffix);
            }
            candidate
        } else {
            raw_name.to_owned()
        };
        if inv.folders.contains_key(&id) {
            inv.request_shown(id, now);
            let folder = &inv.folders[&id];
            if folder.state == FetchState::Failed {
                return Err(EditError::Refused(aurora_i18n::tr!("inventory-move-loading-failed").into()));
            }
            if folder.state != FetchState::Fetched {
                return Err(EditError::Loading);
            }
            let new = Uuid::new_v4();
            change.operations.push(Operation::Folder {
                id: new,
                parent,
                name,
                type_default: -1,
            });
            change.refresh.extend([parent, new]);
            if roots.len() == 1 && id == roots[0] {
                focus = new;
            }
            pending.extend(
                folder
                    .children
                    .iter()
                    .rev()
                    .filter(|child| {
                        inv.folders
                            .get(child)
                            .is_some_and(|f| f.info.parent == id && f.info.type_default == -1 && !f.library)
                    })
                    .map(|child| (*child, new)),
            );
            pending.extend(
                folder
                    .items
                    .iter()
                    .rev()
                    .filter(|item| inv.items.get(item).is_some_and(|i| i.parent == id))
                    .map(|item| (*item, new)),
            );
        } else if let Some(row) = inv.items.get(&id) {
            let target = if row.asset_type == 24
                && !row.asset_id.is_nil()
                && (inv.items.get(&row.asset_id).map_or(row.inv_type == 6, |i| i.asset_type == 6))
            {
                Some(row.asset_id)
            } else {
                object(inv, id)
            };
            if let Some(target) = target {
                links.entry(parent).or_default().push(OutfitLink {
                    target,
                    name,
                    desc: row.desc.clone(),
                    folder: false,
                    inv_type: 6,
                });
            }
        }
    }
    for (parent, links) in links {
        change
            .operations
            .extend(crate::world::wearable_favorites::link_operations(parent, links));
        change.refresh.push(parent);
    }
    if change.operations.is_empty() {
        return Err(EditError::Refused(aurora_i18n::tr!("placer-no-new-objects").into()));
    }
    change.refresh.sort_unstable();
    change.refresh.dedup();
    Ok((change, focus))
}

#[cfg(test)]
mod tests {
    use super::super::object_placer_source::tests::{id, inventory};
    use super::*;

    #[test]
    fn arrange_browser_link_operations_never_move_originals_or_real_pack_folders() {
        let mut inv = inventory();
        let facts = crate::ui::inventory::Facts::default();
        let protected = HashSet::new();
        // Supply a normal personal Trash folder without moving any of the fixture's source rows.
        let mut trash = inv.folders[&id(6)].clone();
        trash.info.id = id(98);
        trash.info.name = "Trash".into();
        trash.info.type_default = 14;
        trash.items.clear();
        trash.children.clear();
        inv.folders.insert(id(98), trash);
        inv.folders.get_mut(&id(1)).unwrap().children.push(id(98));
        let (moved, _) = move_link(&inv, id(20), id(5), false, &protected, &facts).unwrap();
        assert!(
            matches!(moved.operations.as_slice(), [Operation::Patch {id:row,body,..}] if *row==id(20)&&body["parent_id"].as_uuid()==id(5))
        );
        let (removed, _) = remove_link(&inv, id(20), id(4), &protected, &facts).unwrap();
        assert!(
            matches!(removed.operations.as_slice(), [Operation::Patch {id:row,body,..}] if *row==id(20)&&body["parent_id"].as_uuid()==id(98))
        );
        // Reparent the real object directly inside the pack to exercise that distinct case.
        inv.items.get_mut(&id(10)).unwrap().parent = id(4);
        for real in [id(10), id(5)] {
            assert!(remove_link(&inv, real, id(4), &protected, &facts).is_err());
        }
        assert!(remove_link(&inv, id(20), id(5), &protected, &facts).is_err());
        assert!(remove_link(&inv, id(20), id(4), &HashSet::from([id(20)]), &facts).is_err());
    }

    #[test]
    fn placer_pack_rename_addresses_only_the_link_and_respects_collection_boundary() {
        let inv = inventory();
        let mutation = rename(&inv, id(20), "Tall oak").unwrap().unwrap();
        let [
            Operation::Patch {
                id: row,
                folder: false,
                body,
            },
        ] = &mutation.operations[..]
        else {
            panic!("expected link patch")
        };
        assert_eq!(*row, id(20));
        assert_eq!(body["name"].to_string_value(), "Tall oak");
        assert_eq!(mutation.refresh, [id(4)]);
        assert_eq!(label(&inv, id(10)), "Oak");
        assert!(rename(&inv, id(20), "Oak link").unwrap().is_none());
        assert!(rename(&inv, id(10), "Original").is_err());
        assert!(rename(&inv, id(3), "Collection").is_err());
        assert_eq!(row_destination(&inv, id(20)), Some(id(4)));
        assert_eq!(row_destination(&inv, id(6)), None);
    }

    #[test]
    fn placer_pack_copy_preserves_folders_aliases_and_original_item_ids() {
        let mut inv = inventory();
        let mut empty = inv.folders[&id(5)].clone();
        empty.info.id = id(7);
        empty.info.name = "Empty pack".into();
        empty.items.clear();
        inv.folders.insert(id(7), empty);
        inv.folders.get_mut(&id(4)).unwrap().children.push(id(7));
        inv.items.get_mut(&id(20)).unwrap().desc = "Summer foliage".into();

        let (m, top) = duplicate_pack_rows(&mut inv, id(3), &[id(4), id(5)]).unwrap();
        let cloned = |n: &str, at: Uuid| {
            m.operations
                .iter()
                .find_map(|op| match op {
                    Operation::Folder { id, name, parent, .. } if name == n && *parent == at => Some(*id),
                    _ => None,
                })
                .unwrap()
        };
        let trees = cloned("Juno - Trees (2)", id(3));
        let conifers = cloned("Conifers", trees);
        cloned("Empty pack", trees);
        assert_eq!(top, trees);
        assert!(m.copies.is_empty());
        let mut aliases = Vec::new();
        for op in &m.operations {
            match op {
                Operation::Folder { .. } => {}
                Operation::Links { parent, links } => {
                    aliases.extend(links.iter().map(|l| (*parent, l.target, l.name.as_str(), l.desc.as_str())));
                }
                _ => panic!("copy should only create folders and inventory links"),
            }
        }
        aliases.sort();
        let mut expected = vec![
            (trees, id(10), "Oak link", "Summer foliage"),
            (trees, id(10), "Another Oak link", ""),
            (conifers, id(11), "Pine link", ""),
        ];
        expected.sort();
        assert_eq!(aliases, expected);
    }

    #[test]
    fn placer_pack_copy_validates_scope_loaded_tree_and_individual_links() {
        let mut inv = inventory();
        assert!(matches!(duplicate_pack_rows(&mut inv, id(5), &[id(4)]), Err(EditError::Refused(_))));
        assert!(matches!(duplicate_pack_rows(&mut inv, id(4), &[id(6)]), Err(EditError::Refused(_))));
        assert!(matches!(
            duplicate_pack_rows(&mut inv, id(6), &[id(20)]),
            Err(EditError::Refused(_))
        ));
        inv.folders.get_mut(&id(5)).unwrap().state = FetchState::Unknown;
        assert!(matches!(duplicate_pack_rows(&mut inv, id(3), &[id(4)]), Err(EditError::Loading)));
        let (single, _) = duplicate_pack_rows(&mut inv, id(4), &[id(20)]).unwrap();
        let [Operation::Links { parent, links }] = &single.operations[..] else {
            panic!("expected a link")
        };
        assert_eq!(*parent, id(4));
        assert_eq!(links.len(), 1);
        assert_eq!((links[0].target, links[0].name.as_str()), (id(10), "Oak link (2)"));
        assert!(single.copies.is_empty());
    }
}

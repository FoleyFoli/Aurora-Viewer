// Original copyright notices of the code this file ports or follows, from the
// Second Life viewer and Firestorm sources (indra/):
//   newview/lltooldraganddrop.cpp
//     Copyright (C) 2010, Linden Research, Inc.
//     originally LGPL 2.1 only
// Firestorm's changes to these sources: Copyright (C) The Phoenix Firestorm
// Project, Inc. Translated to Rust and modified by the Aurora Viewer
// contributors from October 2026 on (dates in the Git history). LGPL 2.1 code
// is distributed here under GPL-3.0-or-later.
// See NOTICE.md.

//! Inventory sources for the single-object placer. A pack is an ordinary
//! inventory folder; its object links resolve to the original item UUID.
use crate::world::World;
use crate::world::inventory::{FetchState, Inventory, actions};
use crate::world::wearable_favorites;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};
use uuid::Uuid;

pub(crate) const EXAMPLE_PACK: &str = "Example pack";
pub(crate) const PACKS: &str = "Asset Packs";

pub(super) fn named_child(inv: &Inventory, parent: Uuid, name: &str) -> Option<Uuid> {
    inv.folders
        .get(&parent)?
        .children
        .iter()
        .copied()
        .filter(|id| {
            inv.folders
                .get(id)
                .is_some_and(|f| f.info.parent == parent && !f.library && f.info.name == name)
        })
        .min()
}

pub(crate) fn pack_root(inv: &Inventory) -> Option<Uuid> {
    named_child(inv, named_child(inv, inv.root, wearable_favorites::ROOT)?, PACKS)
}

fn folder_within(inv: &Inventory, mut id: Uuid, root: Uuid) -> bool {
    for _ in 0..=inv.folders.len() {
        if root == id {
            return true;
        }
        let Some(parent) = inv.folders.get(&id).and_then(|f| inv.folders.get(&f.info.parent)) else {
            return false;
        };
        // A readback may retire a child while its cached folder record still
        // points here. A cold parent has no authoritative child list yet.
        if parent.state == FetchState::Fetched && !parent.children.contains(&id) {
            return false;
        }
        id = parent.info.id;
    }
    false
}

pub(crate) fn in_packs(inv: &Inventory, id: Uuid) -> bool {
    pack_root(inv).is_some_and(|root| folder_within(inv, id, root))
}

/// Browse only the curated tree. A single inventory object can still be
/// explicitly placed from its own inventory context menu.
pub(crate) fn pack_folder(inv: &Inventory, id: Uuid) -> bool {
    selectable_folder(inv, id) && in_packs(inv, id)
}

fn pack_parent(inv: &Inventory, id: Uuid) -> Option<Uuid> {
    parent(inv, id).filter(|p| pack_folder(inv, *p))
}

fn request_pack_path(inv: &mut Inventory) {
    let now = Instant::now();
    inv.request_shown(inv.root, now);
    if let Some(brand) = named_child(inv, inv.root, wearable_favorites::ROOT) {
        inv.request_shown(brand, now);
        if let Some(packs) = named_child(inv, brand, PACKS) {
            inv.request_shown(packs, now);
        }
    }
}

/// LLToolDragAndDrop::dad3dRezObjectOnLand and dropObject (indra/newview/lltooldraganddrop.cpp)
/// use allowCopyBy to decide whether rez consumes the item. A cancellable, repeating preview
/// needs an owned, copyable single object so the first rez cannot consume someone's original.
/// The selected row is retained separately, so Up on a link stays in its pack.
pub(crate) fn object(inv: &Inventory, row: Uuid) -> Option<Uuid> {
    let source = inv.items.get(&row)?;
    if !matches!(source.asset_type, 6 | 24) || actions::library(inv, row) || inv.in_folder_type(row, 14) {
        return None;
    }
    let id = actions::original(inv, row)?;
    let it = inv.items.get(&id)?;
    (it.asset_type == 6
        && it.flags & crate::ui::inventory::OBJECT_HAS_MULTIPLE_ITEMS == 0
        && !inv.owner.is_nil()
        && it.owner == inv.owner
        && !it.group_owned
        && !actions::library(inv, id)
        && !inv.in_folder_type(id, 14)
        && actions::held(inv, it) & actions::COPY != 0)
        .then_some(id)
}

pub(crate) fn selectable_folder(inv: &Inventory, id: Uuid) -> bool {
    inv.folders.get(&id).is_some_and(|f| !f.library && !inv.in_folder_type(id, 14))
}

pub(crate) fn label(inv: &Inventory, id: Uuid) -> &str {
    inv.folders
        .get(&id)
        .map(|f| f.info.name.as_str())
        .or_else(|| inv.items.get(&id).map(|i| i.name.as_str()))
        .unwrap_or("—")
}

fn parent(inv: &Inventory, id: Uuid) -> Option<Uuid> {
    inv.folders
        .get(&id)
        .map(|f| f.info.parent)
        .or_else(|| inv.items.get(&id).map(|i| i.parent))
        .filter(|p| inv.folders.contains_key(p))
}

/// Direct children for the preview arrows and Change picker, in the same order.
pub(crate) fn entries(inv: &Inventory, id: Uuid) -> Vec<Uuid> {
    let Some(f) = inv.folders.get(&id) else { return Vec::new() };
    let mut rows: Vec<_> = f
        .children
        .iter()
        .filter(|row| parent(inv, **row) == Some(id) && selectable_folder(inv, **row))
        .copied()
        .collect();
    rows.extend(
        f.items
            .iter()
            .filter(|row| parent(inv, **row) == Some(id) && object(inv, **row).is_some())
            .copied(),
    );
    rows.sort_by_cached_key(|row| (!inv.folders.contains_key(row), label(inv, *row).to_lowercase(), *row));
    rows
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Picker {
    /// None represents the empty collection before its first inventory write.
    Packs(Option<Uuid>),
    Inventory {
        folder: Uuid,
        to: Option<Uuid>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackEdit {
    Create { folder: Option<Uuid>, name: String },
    Add { folder: Option<Uuid>, items: Vec<Uuid> },
    Duplicate { folder: Uuid, items: Vec<Uuid> },
    MoveLink { item: Uuid, folder: Uuid },
    RemoveLink { item: Uuid, parent: Uuid },
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum EditError {
    Loading,
    Refused(String),
}

impl From<String> for EditError {
    fn from(s: String) -> Self {
        Self::Refused(s)
    }
}

pub(crate) fn importable(inv: &Inventory, id: Uuid) -> bool {
    object(inv, id).is_some() || ordinary_import_folder(inv, id)
}

/// A link's original can arrive after the folder listing. Resolve it before
/// deciding whether an otherwise empty branch belongs in the user’s pack.
fn unresolved_object_link(inv: &Inventory, row: Uuid) -> Option<Uuid> {
    let mut item = inv.items.get(&row)?;
    if item.asset_type != 24 || actions::library(inv, row) || inv.in_folder_type(row, 14) {
        return None;
    }
    let mut seen = HashSet::new();
    while item.asset_type == 24 && matches!(item.inv_type, -1 | 6 | 17 | 24) && seen.insert(item.id) {
        let target = item.asset_id;
        if target.is_nil() || inv.folders.contains_key(&target) || inv.broken(&target) || inv.read_exhausted(&target) {
            break;
        }
        let Some(next) = inv.items.get(&target) else { return Some(target) };
        item = next;
    }
    None
}

fn ordinary_import_folder(inv: &Inventory, id: Uuid) -> bool {
    id != inv.root
        && selectable_folder(inv, id)
        && matches!(inv.folders[&id].info.type_default, -1 | 6)
        && !(inv.folders[&id].info.parent == inv.root && inv.folders[&id].info.name == wearable_favorites::ROOT)
}

/// Hover performs a shallow check. The drop planner verifies every selected
/// branch after its contents arrive, and discards all empty subtrees.
pub(crate) fn import_candidate(inv: &Inventory, id: Uuid) -> bool {
    if !ordinary_import_folder(inv, id) {
        return object(inv, id).is_some() || unresolved_object_link(inv, id).is_some();
    }
    let folder = &inv.folders[&id];
    folder.state != FetchState::Fetched
        || folder.children.iter().any(|child| ordinary_import_folder(inv, *child))
        || folder
            .items
            .iter()
            .any(|row| object(inv, *row).is_some() || unresolved_object_link(inv, *row).is_some())
}

#[derive(Default)]
pub(crate) struct PlacerSources {
    pub(crate) browser: super::arrange_browser::BrowserPrefs,
    pub(crate) sample: super::arrange_sampler::Sampler,
    pub(in crate::build) sample_feedback: Option<(bool, &'static str, Instant)>,
    pub(crate) manual_revision: u64,
    pub(crate) explicit_revision: u64,
    pub(super) summary_root: Option<Uuid>,
    pub(super) properties_requested: Option<(Uuid, Instant)>,
    pub(crate) selected: Option<Uuid>,
    // Additional explicit rows form one source pool. The focused row remains
    // in selected for single-row commands and existing source/navigation APIs.
    inline_rows: std::sync::Arc<[Uuid]>,
    range_anchor: Option<Uuid>,
    pub(crate) random: bool,
    pub(crate) include_subpacks: bool,
    pub(crate) picker: Option<Picker>,
    inline_import: bool,
    standalone: bool,
    pub(in crate::build) inline_source: bool,
    // Once the resident manages or chooses a source, automatic example setup
    // can finish installing inventory without changing what is being placed.
    manual_source: bool,
    pub(crate) picker_item: Option<Uuid>,
    pub(crate) creating: bool,
    pub(crate) new_name: String,
    pub(crate) next_example_check: Option<Instant>,
    pub(crate) example_library_deadline: Option<Instant>,
    // A write may move the draft selection after authoritative readback.
    // Record what was highlighted so a later user click wins over the reply.
    creation: Option<(Uuid, Instant, Option<Uuid>)>,
    write_request: Option<Uuid>,
    pending: Option<(PackEdit, Option<Instant>)>,
    pub(crate) missing_targets: Vec<Uuid>,
    pub(crate) checked: Vec<Uuid>,
    path_read: Option<(u64, Instant)>,
    pub(crate) candidates: Vec<Uuid>,
    pack_siblings: Vec<Uuid>,
    pub(crate) loading: bool,
    cache: Option<(Uuid, u64, bool)>,
    next_read: Option<Instant>,
    filter_key: Option<(Option<u32>, Option<u32>, bool)>,
    filter_time: Option<Instant>,
    pub(super) filter_revision: u64,
    offered: Option<Uuid>,
    // A deliberately chosen asset remains on offer, even when a budget
    // filter prevents its rez. Never replace it silently before a placement.
    explicit_offer: bool,
    // Original -> first visible curated row, including any recursive members.
    offered_rows: HashMap<Uuid, Uuid>,
    allowed: Vec<Uuid>,
    eligible_originals: HashSet<Uuid>,
    seen: HashSet<Uuid>,
    remembered: HashMap<Uuid, Uuid>,
    child: HashMap<Uuid, Uuid>,
    pub(crate) picker_rows: Vec<Uuid>,
    picker_cache: Option<(Uuid, u64)>,
}

/// Adjacent sorted row, wrapping once. A current row outside this level
/// (the collection root) starts at its nearest end.
fn neighbour(rows: impl Iterator<Item = Uuid>, current: Uuid, forward: bool) -> Option<Uuid> {
    let mut rows = rows.peekable();
    let first = *rows.peek()?;
    let mut previous = None;
    while let Some(id) = rows.next() {
        if id == current {
            let next = if forward {
                rows.peek().copied().unwrap_or(first)
            } else {
                previous.unwrap_or_else(|| rows.last().unwrap_or(first))
            };
            return (next != current).then_some(next);
        }
        previous = Some(id);
    }
    if forward { Some(first) } else { previous }
}

impl PlacerSources {
    pub(in crate::build) fn set_hidden(&mut self, inv: &Inventory, row: Uuid, hide: bool) {
        self.browser.change(Some((row, hide)), None);
        self.cache = None;
        self.filter_key = None;
        if self.display_row(inv).is_some_and(|r| self.browser.hidden(inv, r)) {
            self.explicit_offer = false;
            self.offered = None;
        }
    }

    pub(crate) fn clear_source(&mut self) {
        self.manual_source = true;
        self.manual_revision = self.manual_revision.wrapping_add(1);
        self.explicit_revision = self.manual_revision;
        self.selected = None;
        self.inline_rows = Default::default();
        self.range_anchor = None;
        self.offered = None;
        self.cache = None;
        self.candidates.clear();
        self.allowed.clear();
        self.eligible_originals.clear();
        self.offered_rows.clear();
        self.sample = Default::default();
    }

    /// Preserve the currently browsed pack alias if it already contains the sampled original.
    /// A local inventory source never implicitly creates or edits a pack.
    pub(crate) fn select_sample(&mut self, inv: &Inventory, item: Uuid) {
        self.random = false;
        let row = self.sample_row(inv, item);
        self.select(inv, row);
    }

    pub(crate) fn select_inline_sample(&mut self, inv: &Inventory, item: Uuid) {
        self.random = false;
        let row = self.sample_row(inv, item);
        self.select_inline(inv, row);
    }

    fn sample_row(&self, inv: &Inventory, item: Uuid) -> Uuid {
        self.display_row(inv)
            .filter(|row| object(inv, *row) == Some(item))
            .or_else(|| self.offered_rows.get(&item).copied().filter(|row| object(inv, *row) == Some(item)))
            .or_else(|| {
                inv.items
                    .values()
                    .filter(|row| (row.id == item || row.asset_type == 24 && row.asset_id == item) && in_packs(inv, row.parent))
                    .filter_map(|row| (object(inv, row.id) == Some(item)).then_some(row.id))
                    .min()
            })
            .unwrap_or(item)
    }

    /// Prefer verified appearances, then the active pool and other curated
    /// packs. Creation time is a deterministic tie-breaker, not provenance.
    pub(in crate::build) fn rank_sample_candidates(&self, inv: &Inventory, ids: &mut [Uuid], verified: &HashSet<Uuid>) {
        let wanted: HashSet<_> = ids.iter().copied().collect();
        let packed: HashSet<_> = inv
            .items
            .values()
            .filter(|row| wanted.contains(&row.id) || row.asset_type == 24 && wanted.contains(&row.asset_id))
            .filter(|row| in_packs(inv, row.parent))
            .filter_map(|row| object(inv, row.id))
            .collect();
        ids.sort_by_key(|id| {
            let scope = if self.eligible_originals.contains(id) {
                0
            } else if packed.contains(id) {
                1
            } else {
                2
            };
            let created = inv
                .items
                .get(id)
                .map_or(i64::MAX, |row| if row.created_at > 0 { row.created_at } else { i64::MAX });
            (!verified.contains(id), scope, created, *id)
        });
    }

    /// Restore the originating pack and focus the picked member within it.
    /// Missing pack links fall back to the original eligible inventory item.
    pub(super) fn restore_line_offer(&mut self, inv: &Inventory, row: Uuid, item: Uuid, inline_source: bool) {
        let random = self.random;
        let row = if selectable_folder(inv, row) || object(inv, row).is_some() {
            row
        } else {
            item
        };
        if object(inv, item).is_none() && !selectable_folder(inv, row) && object(inv, row).is_none() {
            self.clear_source();
            return;
        }
        if inline_source || (selectable_folder(inv, row) && !pack_folder(inv, row)) {
            self.select_inline(inv, row);
        } else {
            self.select(inv, row);
        }
        self.random = random;
        if object(inv, item) == Some(item) {
            self.offered = Some(item);
            self.explicit_offer = true;
        }
    }

    pub(crate) fn browse(&mut self, inv: &Inventory) {
        self.manual_source = true;
        let folder = self.pack_scope(inv).or_else(|| pack_root(inv));
        let row = self.selected.and_then(|selected| {
            if pack_folder(inv, selected) {
                Some(selected)
            } else {
                self.display_row(inv)
            }
        });
        self.close_picker();
        self.picker = Some(Picker::Packs(folder));
        self.picker_item = row.filter(|id| Self::curated_row(inv, *id)).or(folder);
    }

    pub(crate) fn browse_inventory(&mut self, inv: &Inventory, to: Option<Uuid>) {
        self.checked.clear();
        self.picker_cache = None;
        self.creating = false;
        self.picker = Some(Picker::Inventory { folder: inv.root, to });
    }

    pub(in crate::build) fn import_into_inline_tree(&mut self, inv: &Inventory, to: Option<Uuid>) {
        self.browse_inventory(inv, to);
        self.inline_import = true;
    }

    fn restore_pack_picker(&mut self, to: Option<Uuid>) {
        if self.inline_import {
            self.close_picker();
            return;
        }
        self.picker = Some(Picker::Packs(to));
        self.picker_cache = None;
        self.checked.clear();
        self.creating = false;
        self.pending = None;
    }

    pub(crate) fn return_to_packs(&mut self, inv: &Inventory) {
        if let Some(Picker::Inventory { to, .. }) = self.picker {
            self.restore_pack_picker(to.filter(|id| pack_folder(inv, *id)).or_else(|| pack_root(inv)));
        }
    }

    pub(crate) fn close_picker(&mut self) {
        self.inline_import = false;
        self.picker = None;
        self.picker_item = None;
        self.picker_cache = None;
        self.creating = false;
        self.checked.clear();
        self.pending = None;
        self.creation = None;
    }

    fn curated_row(inv: &Inventory, id: Uuid) -> bool {
        pack_folder(inv, id) || (pack_parent(inv, id).is_some_and(|p| inv.folders[&p].items.contains(&id)) && object(inv, id).is_some())
    }

    pub(crate) fn confirm_pack_row(&mut self, inv: &Inventory, id: Uuid) -> bool {
        if !matches!(self.picker, Some(Picker::Packs(_))) || self.picker_item != Some(id) || !Self::curated_row(inv, id) {
            return false;
        }
        self.select(inv, id);
        true
    }

    pub(crate) fn queue(&mut self, edit: PackEdit) {
        self.pending = Some((edit, None));
    }

    pub(crate) fn pending(&self) -> bool {
        self.pending.is_some() || self.write_request.is_some() || self.creation.is_some()
    }

    /// Folder reads are asynchronous. A single Add click waits for the
    /// source tree and destination to arrive before sending the mutation.
    pub(crate) fn next_edit(&mut self, now: Instant) -> Option<PackEdit> {
        let (edit, last) = self.pending.as_mut()?;
        if last.is_some_and(|t| now.duration_since(t) < Duration::from_millis(500)) {
            return None;
        }
        *last = Some(now);
        Some(edit.clone())
    }

    pub(crate) fn is_queued(&self, edit: &PackEdit) -> bool {
        self.pending.as_ref().is_some_and(|(queued, _)| queued == edit)
    }
    pub(crate) fn finish_edit(&mut self) {
        self.pending = None;
    }

    pub(crate) fn select_default(&mut self, inv: &Inventory, id: Uuid) {
        if !self.manual_source {
            self.set_source(inv, id, false, false);
        }
    }

    pub(crate) fn select(&mut self, inv: &Inventory, id: Uuid) {
        self.set_source(inv, id, true, false);
    }

    /// Choosing an object pins that object. Choosing a folder uses its eligible descendants
    /// according to the active nested-folder and LI rules, also for ordinary inventory folders.
    pub(crate) fn select_inline(&mut self, inv: &Inventory, id: Uuid) {
        if object(inv, id).is_some() {
            self.random = false;
        }
        if self.inline_rows.is_empty() && self.inline_source && self.selected == Some(id) && self.picker.is_none() {
            // Reselecting a failed preview retries the sample without changing a random line’s recipe.
            self.manual_revision = self.manual_revision.wrapping_add(1);
            self.sample = Default::default();
            return;
        }
        self.set_source(inv, id, true, true);
    }

    pub(in crate::build) fn inline_pool(&self) -> &[Uuid] {
        &self.inline_rows
    }

    pub(in crate::build) fn shared_pool(&self) -> std::sync::Arc<[Uuid]> {
        self.inline_rows.clone()
    }

    pub(in crate::build) fn has_pool(&self, inv: &Inventory) -> bool {
        !self.inline_rows.is_empty() || self.pack_scope(inv).is_some()
    }

    pub(in crate::build) fn row_selected(&self, row: Uuid) -> bool {
        self.selected == Some(row) || self.inline_rows.contains(&row)
    }

    pub(in crate::build) fn restore_pool_member(&mut self, inv: &Inventory, item: Uuid) {
        if !self.inline_rows.is_empty() && object(inv, item) == Some(item) {
            self.offered = Some(item);
            self.explicit_offer = true;
        }
    }

    pub(in crate::build) fn restore_inline_pool(&mut self, inv: &Inventory, rows: &[Uuid], focus: Uuid) {
        let mut unique = HashSet::new();
        let rows: Vec<_> = rows
            .iter()
            .copied()
            .filter(|row| unique.insert(*row) && (self.valid_inline_row(inv, *row) || self.missing_pool_item(inv, *row).is_some()))
            .collect();
        let focus = if rows.contains(&focus) {
            Some(focus)
        } else {
            rows.first().copied()
        };
        let Some(focus) = focus else {
            self.clear_source();
            return;
        };
        let resolved = self.valid_inline_row(inv, focus);
        if resolved {
            // Keep the pool's mode while restoring its focused member.
            let random = self.random;
            self.set_source(inv, focus, true, true);
            self.random = random;
        } else {
            // A saved line can be reopened before the inventory has fetched
            // its individual aliases. Retain exact row IDs pending readback.
            self.clear_source();
            self.selected = Some(focus);
            self.inline_source = true;
            self.range_anchor = Some(focus);
            self.close_picker();
        }
        if rows.len() > 1 || !resolved {
            self.inline_rows = rows.into();
            self.standalone = false;
            self.seen.clear();
            self.offered = object(inv, focus);
            // For a union, every member passes the same LI filter as a folder.
            self.explicit_offer = false;
            self.cache = None;
        }
    }

    fn missing_pool_item(&self, inv: &Inventory, row: Uuid) -> Option<Uuid> {
        if row.is_nil() || self.browser.hidden(inv, row) || inv.folders.contains_key(&row) {
            return None;
        }
        if !inv.items.contains_key(&row) {
            return (!inv.broken(&row) && !inv.read_exhausted(&row)).then_some(row);
        }
        unresolved_object_link(inv, row)
    }

    fn valid_inline_row(&self, inv: &Inventory, row: Uuid) -> bool {
        if self.browser.hidden(inv, row) {
            return false;
        }
        if inv.folders.contains_key(&row) {
            return selectable_folder(inv, row) && folder_within(inv, row, inv.root);
        }
        inv.items
            .get(&row)
            .and_then(|it| inv.folders.get(&it.parent))
            .is_some_and(|p| p.state != FetchState::Fetched || p.items.contains(&row))
            && object(inv, row).is_some()
    }

    /// Shift ranges follow the expanded / search-filtered rows, including
    /// offscreen rows. Ctrl+Shift adds that range to the existing selection.
    pub(in crate::build) fn select_inline_rows(&mut self, inv: &Inventory, id: Uuid, visible: &[Uuid], toggle: bool, range: bool) {
        if !self.valid_inline_row(inv, id) {
            return;
        }
        if !toggle && !range {
            self.select_inline(inv, id);
            self.range_anchor = Some(id);
            return;
        }
        let mut rows = if !toggle {
            Vec::new()
        } else if self.inline_rows.is_empty() {
            self.selected.into_iter().collect()
        } else {
            self.inline_rows.to_vec()
        };
        let anchor = self.range_anchor.or(self.selected).filter(|r| visible.contains(r)).unwrap_or(id);
        if range {
            if let (Some(a), Some(b)) = (visible.iter().position(|r| *r == anchor), visible.iter().position(|r| *r == id)) {
                rows.extend(
                    visible[a.min(b)..=a.max(b)]
                        .iter()
                        .copied()
                        .filter(|row| self.valid_inline_row(inv, *row)),
                );
            } else {
                rows.push(id);
            }
        } else if rows.contains(&id) {
            rows.retain(|r| *r != id);
        } else {
            rows.push(id);
        }
        self.restore_inline_pool(inv, &rows, id);
        self.range_anchor = if range { Some(anchor) } else { self.selected };
    }

    pub(in crate::build) fn eligible_inline_row(&self, inv: &Inventory, row: Uuid) -> bool {
        self.row_in_selected_scope(inv, row) && object(inv, row).is_some_and(|id| self.eligible_originals.contains(&id))
    }

    fn row_in_selected_scope(&self, inv: &Inventory, row: Uuid) -> bool {
        let Some(parent) = inv.items.get(&row).map(|item| item.parent) else {
            return false;
        };
        if self.browser.hidden(inv, row)
            || !inv
                .folders
                .get(&parent)
                .is_some_and(|f| f.state != FetchState::Fetched || f.items.contains(&row))
        {
            return false;
        }
        let in_scope = |scope| row == scope || parent == scope || self.random && self.include_subpacks && folder_within(inv, parent, scope);
        if self.inline_rows.is_empty() {
            self.selected.is_some_and(in_scope)
        } else {
            self.inline_rows.iter().copied().any(in_scope)
        }
    }

    fn set_source(&mut self, inv: &Inventory, id: Uuid, manual: bool, inline: bool) {
        let folder = if inline { selectable_folder(inv, id) } else { pack_folder(inv, id) };
        if !folder && object(inv, id).is_none() {
            return;
        }
        self.manual_source |= manual;
        if manual {
            self.manual_revision = self.manual_revision.wrapping_add(1);
            self.explicit_revision = self.manual_revision;
            self.sample = Default::default();
            self.sample_feedback = None;
            if !folder {
                self.random = false;
            }
        }
        self.range_anchor = Some(id);
        let was_multi = !self.inline_rows.is_empty();
        self.inline_rows = Default::default();
        if !was_multi && self.selected == Some(id) && folder && self.inline_source == inline {
            self.close_picker();
            return;
        }
        if let (Some(folder), Some(item)) = (self.selected, self.offered) {
            self.remembered.insert(folder, item);
        }
        if let Some(parent) = pack_parent(inv, id) {
            self.child.insert(parent, id);
        }
        self.selected = Some(id);
        self.inline_source = inline;
        self.standalone = !folder && (inline || pack_parent(inv, id).is_none());
        self.creation = None;
        self.cache = None;
        self.candidates.clear();
        self.allowed.clear();
        self.eligible_originals.clear();
        let initial = object(inv, id);
        self.offered = initial.or_else(|| self.remembered.get(&id).copied());
        self.explicit_offer = initial.is_some();
        self.offered_rows.clear();
        self.seen.clear();
        self.close_picker();
    }

    pub(crate) fn begin_write(&mut self, request: Uuid, focus: Uuid) {
        self.manual_source = true;
        if let Some(Picker::Inventory { to, .. }) = self.picker {
            self.restore_pack_picker(to);
        }
        self.creating = false;
        self.pending = None;
        self.write_request = Some(request);
        self.creation = Some((focus, Instant::now(), self.picker_item));
        self.new_name.clear();
    }

    /// AIS may remap a new pack's proposed UUID. Only the write that set
    /// the focus can update it or discard it on failure.
    pub(crate) fn finish_write(&mut self, request: Uuid, created: Option<&HashMap<Uuid, Uuid>>) -> bool {
        if self.write_request != Some(request) {
            return false;
        }
        self.write_request = None;
        match (created, &mut self.creation) {
            (None, _) => self.creation = None,
            (Some(ids), Some((id, _, _))) => *id = *ids.get(id).unwrap_or(id),
            _ => {}
        }
        true
    }

    pub(crate) fn refresh(&mut self, inv: &mut Inventory) {
        let now = Instant::now();
        if self
            .path_read
            .is_none_or(|(generation, then)| generation != inv.generation || now.duration_since(then) >= Duration::from_secs(1))
        {
            request_pack_path(inv);
            self.path_read = Some((inv.generation, now));
        }
        if self.write_request.is_none()
            && let Some((child, started, before)) = self.creation
        {
            if self.picker_item != before
                || matches!(self.picker, Some(Picker::Inventory { .. }))
                || started.elapsed() > Duration::from_secs(60)
            {
                self.creation = None;
            } else if Self::curated_row(inv, child) {
                self.picker_item = Some(child);
                if self.picker.is_some() {
                    self.picker = Some(Picker::Packs(if pack_folder(inv, child) {
                        Some(child)
                    } else {
                        pack_parent(inv, child)
                    }));
                }
                self.creation = None;
            }
        }
        if !self.inline_rows.is_empty()
            && self.cache.is_none_or(|(_, generation, _)| generation != inv.generation)
            && (self
                .inline_rows
                .iter()
                .any(|row| !self.valid_inline_row(inv, *row) && self.missing_pool_item(inv, *row).is_none())
                || self.inline_rows.len() == 1 && self.valid_inline_row(inv, self.inline_rows[0]))
        {
            let rows = self.inline_rows.clone();
            self.restore_inline_pool(inv, &rows, self.selected.unwrap_or(Uuid::nil()));
        }
        if self.inline_rows.is_empty()
            && !self.standalone
            && self.selected.is_some_and(|id| {
                let folder_valid = if self.inline_source {
                    selectable_folder(inv, id) && folder_within(inv, id, inv.root)
                } else {
                    pack_folder(inv, id)
                };
                !folder_valid && pack_parent(inv, id).is_none_or(|p| !inv.folders[&p].items.contains(&id))
            })
        {
            self.manual_source = true;
            self.selected = None;
            self.offered = None;
            self.cache = None;
            self.candidates.clear();
            self.pack_siblings.clear();
        }
        if !self.manual_source
            && self.selected.is_none()
            && self.picker.is_none()
            && !self.pending()
            && let Some(root) = pack_root(inv)
            && let Some(collection) = inv.folders.get(&root).filter(|f| f.state == FetchState::Fetched)
        {
            let initial = match collection.children.as_slice() {
                [only] if collection.items.is_empty() && named_child(inv, root, EXAMPLE_PACK) == Some(*only) => *only,
                _ => root,
            };
            self.select_default(inv, initial);
        }
        let Some(id) = self.selected else { return };
        let recursive = self.random && self.include_subpacks;
        let key = (id, inv.generation, recursive);
        let now = Instant::now();
        if self.cache == Some(key) && (!self.loading || self.next_read.is_some_and(|t| now < t)) {
            return;
        }
        self.cache = Some(key);
        self.filter_key = None;
        self.next_read = Some(now + Duration::from_secs(1));
        self.loading = false;
        self.candidates.clear();
        self.offered_rows.clear();
        // The outer arrows always browse the containing pack's peers. An
        // individual source outside the collection has no implicit siblings.
        self.pack_siblings.clear();
        if let Some(scope) = self.pack_scope(inv) {
            let parent = pack_parent(inv, scope).unwrap_or(scope);
            self.pack_siblings
                .extend(entries(inv, parent).into_iter().filter(|id| inv.folders.contains_key(id)));
        }
        if self.standalone {
            if !self.browser.hidden(inv, id) {
                self.candidates.extend(object(inv, id));
            }
            return;
        }
        let mut todo: Vec<_> = if self.inline_rows.is_empty() {
            self.pack_scope(inv).into_iter().collect()
        } else {
            self.inline_rows.iter().rev().copied().collect()
        };
        if todo.is_empty() {
            self.offered = None;
            return;
        }
        let mut seen_folders = HashSet::new();
        let mut seen_items = HashSet::new();
        while let Some(folder) = todo.pop() {
            if self.browser.hidden(inv, folder) {
                continue;
            }
            if let Some(target) = self.missing_pool_item(inv, folder) {
                self.missing_targets.push(target);
                self.loading = true;
                continue;
            }
            if let Some(original) = object(inv, folder) {
                if seen_items.insert(original) {
                    self.candidates.push(original);
                    self.offered_rows.insert(original, folder);
                }
                continue;
            }
            if !seen_folders.insert(folder) {
                continue;
            }
            if inv.queue.len() < 16 && !inv.requests_held() {
                inv.request_shown(folder, now);
            }
            if inv.folders.get(&folder).is_some_and(|f| f.state != FetchState::Fetched) {
                self.loading = true;
            }
            let queued = self.missing_targets.len();
            self.collect_missing(inv, folder);
            self.loading |= self.missing_targets.len() > queued;
            let children = entries(inv, folder);
            for row in &children {
                if !self.browser.directly_hidden(*row)
                    && let Some(original) = object(inv, *row)
                    && seen_items.insert(original)
                {
                    self.candidates.push(original);
                    self.offered_rows.insert(original, *row);
                }
            }
            if recursive {
                todo.extend(children.into_iter().rev().filter(|row| inv.folders.contains_key(row)));
            }
        }
        self.cache = Some((id, inv.generation, recursive));
    }

    pub(crate) fn collect_missing(&mut self, inv: &Inventory, folder: Uuid) {
        let Some(f) = inv.folders.get(&folder) else { return };
        self.missing_targets.extend(
            f.items
                .iter()
                .filter(|row| inv.items.get(row).is_some_and(|item| item.parent == folder))
                .filter_map(|row| unresolved_object_link(inv, *row)),
        );
    }

    pub(crate) fn refresh_picker(&mut self, inv: &mut Inventory) {
        let Some(picker) = self.picker else { return };
        let id = match picker {
            Picker::Packs(folder) => {
                let at = folder.filter(|id| pack_folder(inv, *id)).or_else(|| pack_root(inv));
                self.picker = Some(Picker::Packs(at));
                let Some(at) = at else {
                    self.picker_rows.clear();
                    self.picker_cache = None;
                    self.picker_item = None;
                    return;
                };
                at
            }
            Picker::Inventory { folder, .. } => folder,
        };
        inv.request_shown(id, Instant::now());
        let key = (id, inv.generation);
        if self.picker_cache != Some(key) {
            self.collect_missing(inv, id);
            self.picker_rows = entries(inv, id);
            self.picker_cache = Some(key);
        }
    }

    pub(crate) fn needs_filter(&mut self, key: (Option<u32>, Option<u32>, bool), now: Instant) -> bool {
        if self.filter_key == Some(key) && self.filter_time.is_some_and(|t| now < t) {
            return false;
        }
        self.filter_key = Some(key);
        self.filter_time = Some(now + Duration::from_secs(1));
        true
    }

    pub(crate) fn apply_filter(&mut self, allowed: Vec<Uuid>) {
        if self.allowed != allowed {
            self.filter_revision = self.filter_revision.wrapping_add(1);
        }
        self.eligible_originals.clear();
        self.eligible_originals.extend(allowed.iter().copied());
        self.allowed = allowed;
        if !self.inline_rows.is_empty() {
            if !self.offered.is_some_and(|item| self.eligible_originals.contains(&item)) {
                self.explicit_offer = false;
                self.offered = self.allowed.first().copied();
            }
        } else if !self
            .offered
            .is_some_and(|id| self.allowed.contains(&id) || (self.explicit_offer && self.candidates.contains(&id)))
        {
            self.explicit_offer = false;
            self.offered = self.allowed.first().or_else(|| self.candidates.first()).copied();
        }
    }

    /// Draw repeat variants from the same LI-filtered pack as the Direct
    /// placer. A stable key keeps an edited path from shuffling its assets.
    pub(in crate::build) fn repeat_variant(&self, key: u64, first: Uuid) -> Uuid {
        if self.random && !self.allowed.is_empty() {
            self.allowed[(key % self.allowed.len() as u64) as usize]
        } else {
            first
        }
    }

    pub(crate) fn pack_contains_original(&self, item: &Uuid) -> bool {
        self.eligible_originals.contains(item)
    }

    pub(in crate::build) fn warm_candidates(&self) -> impl Iterator<Item = Uuid> + '_ {
        self.allowed.iter().copied()
    }

    pub(crate) fn current_item(&self, world: &World) -> Option<Uuid> {
        self.offered_item(&world.inventory)
    }

    fn offered_item(&self, inv: &Inventory) -> Option<Uuid> {
        if self.picker.is_some() {
            return None;
        }
        let selected = self.selected?;
        let recursive = self.random && self.include_subpacks;
        if self.cache != Some((selected, inv.generation, recursive)) && object(inv, selected) != self.offered {
            return None;
        }
        self.offered.filter(|id| self.retains_offer(inv, *id))
    }

    /// Existing previews keep their correlated copy across unrelated reads,
    /// budget refreshes, and browsing. Removing its alias, deleting a pack,
    /// or switching the offer retires it even while the manager is open.
    pub(crate) fn retains_offer(&self, inv: &Inventory, item: Uuid) -> bool {
        if self.offered != Some(item) {
            return false;
        }
        let Some(selected) = self.selected else { return false };
        if !self.inline_rows.is_empty() {
            return self.eligible_originals.contains(&item)
                && self
                    .offered_rows
                    .get(&item)
                    .is_some_and(|row| self.row_in_selected_scope(inv, *row) && object(inv, *row) == Some(item));
        }
        let selected_item = object(inv, selected);
        if self.standalone {
            return selected_item == Some(item) && !self.browser.hidden(inv, selected);
        }
        let Some(scope) = self.pack_scope(inv) else { return false };
        if selected != scope && (selected_item.is_none() || !inv.folders[&scope].items.contains(&selected)) {
            return false;
        }
        if selected_item == Some(item) {
            return true;
        }
        let Some(&row) = self.offered_rows.get(&item) else { return false };
        let Some(parent) = inv.items.get(&row).map(|it| it.parent) else {
            return false;
        };
        (parent == scope || (self.random && self.include_subpacks && folder_within(inv, parent, scope)))
            && !self.browser.hidden(inv, row)
            && inv.folders.get(&parent).is_some_and(|f| f.items.contains(&row))
            && object(inv, row) == Some(item)
    }

    /// The alias whose caption and thumbnail identify the actual offer. A
    /// named alias selected explicitly wins over another link to the same object.
    pub(crate) fn display_row(&self, inv: &Inventory) -> Option<Uuid> {
        let selected = self.selected?;
        let Some(item) = self.offered.filter(|id| self.retains_offer(inv, *id)) else {
            return Some(selected);
        };
        if object(inv, selected) == Some(item) {
            Some(selected)
        } else {
            self.offered_rows.get(&item).copied().or(Some(item))
        }
    }

    pub(crate) fn placed_if_current(&mut self, world: &World, current: Uuid) {
        self.placed(&world.inventory, current);
    }

    fn placed(&mut self, inv: &Inventory, current: Uuid) {
        // A link repeats while random is off. Enabling random keeps the chosen
        // first item and shuffles its enclosing pack after a successful commit.
        if self.offered == Some(current)
            && self.has_pool(inv)
            && object(inv, current) == Some(current)
            && (self.random || !self.inline_rows.is_empty() || self.selected.is_some_and(|id| selectable_folder(inv, id)))
        {
            self.explicit_offer = false;
            self.advance(current);
        }
    }

    fn advance(&mut self, current: Uuid) {
        let pool = &self.allowed;
        if pool.is_empty() {
            return;
        }
        if self.random {
            self.seen.insert(current);
            let restart = pool.iter().all(|it| self.seen.contains(it));
            if restart {
                self.seen.clear();
            }
            let fresh: Vec<_> = pool
                .iter()
                .copied()
                .filter(|id| !self.seen.contains(id) && (!restart || pool.len() == 1 || *id != current))
                .collect();
            if !fresh.is_empty() {
                self.offered = Some(fresh[(Uuid::new_v4().as_u128() % fresh.len() as u128) as usize]);
            }
        } else {
            let next = pool.iter().position(|v| *v == current).map_or(0, |i| (i + 1) % pool.len());
            self.offered = Some(pool[next]);
        }
    }
    pub(crate) fn pack_scope(&self, inv: &Inventory) -> Option<Uuid> {
        let selected = self.selected?;
        if self.inline_source {
            selectable_folder(inv, selected).then_some(selected)
        } else if pack_folder(inv, selected) {
            Some(selected)
        } else {
            pack_parent(inv, selected)
        }
    }

    /// Outer arrows browse folders. At the collection root they enter its
    /// first or last pack. A standalone inventory pick has no pack siblings.
    pub(crate) fn next_pack(&self, inv: &Inventory, forward: bool) -> Option<Uuid> {
        neighbour(self.pack_siblings.iter().copied(), self.pack_scope(inv)?, forward)
    }

    /// The same resolved, deduplicated pool drives manual browsing and
    /// shuffle. A standalone object has no pack and no adjacent asset.
    pub(crate) fn next_asset(&self, inv: &Inventory, forward: bool) -> Option<Uuid> {
        if !self.has_pool(inv) {
            return None;
        }
        let pool = if self.allowed.is_empty() && !self.inline_source {
            &self.candidates
        } else {
            &self.allowed
        };
        neighbour(pool.iter().copied(), self.offered?, forward)
    }

    /// The pack and member arrows may replace an already active preview.
    /// An explicit picker selection always returns the contact cursor.
    pub(crate) fn cycle_pack(&mut self, inv: &Inventory, id: Uuid) {
        let explicit = self.explicit_revision;
        self.select(inv, id);
        self.explicit_revision = explicit;
    }

    pub(crate) fn choose_member(&mut self, inv: &Inventory, next: Uuid) {
        if self.has_pool(inv)
            && (self.inline_rows.is_empty() || self.eligible_originals.contains(&next))
            && self.offered_rows.contains_key(&next)
            && object(inv, next) == Some(next)
        {
            self.manual_revision = self.manual_revision.wrapping_add(1);
            self.sample = Default::default();
            self.offered = Some(next);
            self.explicit_offer = true;
        }
    }
    pub(crate) fn up(&mut self, inv: &Inventory) {
        if let Some(id) = self.parent(inv) {
            self.select(inv, id);
        }
    }
    pub(crate) fn open(&mut self, inv: &mut Inventory) {
        let Some(id) = self.selected.filter(|id| pack_folder(inv, *id)) else {
            return;
        };
        inv.request_shown(id, Instant::now());
        let children = entries(inv, id);
        if let Some(child) = self
            .child
            .get(&id)
            .filter(|id| children.contains(id))
            .copied()
            .or_else(|| children.first().copied())
        {
            self.select(inv, child);
        }
    }

    pub(crate) fn parent(&self, inv: &Inventory) -> Option<Uuid> {
        pack_parent(inv, self.selected?)
    }

    pub(crate) fn picker_parent(&self, inv: &Inventory) -> Option<Uuid> {
        match self.picker? {
            Picker::Packs(folder) => pack_parent(inv, folder?),
            Picker::Inventory { folder, .. } => parent(inv, folder),
        }
    }

    pub(crate) fn enter_picker_folder(&mut self, inv: &Inventory, id: Uuid) {
        self.picker = match self.picker {
            Some(Picker::Packs(_)) if pack_folder(inv, id) => Some(Picker::Packs(Some(id))),
            Some(Picker::Inventory { to, .. }) if selectable_folder(inv, id) => Some(Picker::Inventory { folder: id, to }),
            picker => picker,
        };
        if matches!(self.picker, Some(Picker::Packs(_))) {
            self.picker_item = Some(id).filter(|id| pack_folder(inv, *id));
        }
    }
}

/// Resolve the chosen collection or pack, staging missing collection folders
/// in the same AIS mutation as the user's first write.
pub(super) fn destination(
    inv: &mut Inventory,
    dest: Option<Uuid>,
    bridge_creating_root: bool,
    change: &mut aurora_net::inventory::operations::Mutation,
) -> Result<Uuid, EditError> {
    fn ready(inv: &mut Inventory, id: Uuid) -> Result<(), EditError> {
        inv.request_shown(id, Instant::now());
        if inv.too_big.contains(&id) || inv.folders.get(&id).is_some_and(|folder| folder.state == FetchState::Failed) {
            return Err(EditError::Refused(aurora_i18n::tr!("inventory-move-loading-failed").into()));
        }
        if inv.folders.get(&id).is_some_and(|f| f.state == FetchState::Fetched && !f.library) {
            Ok(())
        } else {
            Err(EditError::Loading)
        }
    }
    fn append(change: &mut aurora_net::inventory::operations::Mutation, parent: Uuid, name: &str) -> Uuid {
        let (next, id) = wearable_favorites::create_folder(parent, name);
        change.operations.extend(next.operations);
        change.refresh.extend(next.refresh);
        id
    }

    if let Some(id) = dest {
        if !pack_folder(inv, id) {
            return Err(EditError::Refused(aurora_i18n::tr!("placer-pack-required").into()));
        }
        ready(inv, id)?;
        return Ok(id);
    }
    let root = inv.root;
    ready(inv, root)?;
    let brand = if let Some(brand) = named_child(inv, root, wearable_favorites::ROOT) {
        ready(inv, brand)?;
        if let Some(packs) = named_child(inv, brand, PACKS) {
            ready(inv, packs)?;
            return Ok(packs);
        }
        brand
    } else {
        if bridge_creating_root {
            return Err(EditError::Loading);
        }
        append(change, root, wearable_favorites::ROOT)
    };
    Ok(append(change, brand, PACKS))
}

pub(crate) fn new_pack(
    inv: &mut Inventory,
    dest: Option<Uuid>,
    name: &str,
    bridge_creating_root: bool,
) -> Result<(aurora_net::inventory::operations::Mutation, Uuid), EditError> {
    let mut change = aurora_net::inventory::operations::Mutation::default();
    let parent = destination(inv, dest, bridge_creating_root, &mut change)?;
    if named_child(inv, parent, &aurora_net::inventory::operations::folder_name(name)).is_some() {
        return Err(EditError::Refused(aurora_i18n::tr!("placer-pack-exists").into()));
    }
    let last = actions::create_folder(parent, name)?;
    let Some(aurora_net::inventory::operations::Operation::Folder { id, .. }) = last.operations.first() else {
        return Err(EditError::Refused(aurora_i18n::tr!("placer-pack-required").into()));
    };
    let focus = *id;
    change.operations.extend(last.operations);
    change.refresh.extend(last.refresh);
    change.refresh.sort();
    change.refresh.dedup();
    Ok((change, focus))
}

/// Return eligible source folders in parent-before-child order. Traverse
/// once to load the selected branches, then propagate each eligible leaf up
/// to its ancestors. No destination mutation is sent during discovery.
fn populated_folders(inv: &mut Inventory, roots: &[Uuid], sources: &mut PlacerSources) -> Result<Vec<Uuid>, EditError> {
    let mut todo = roots.to_vec();
    let mut visited = HashSet::new();
    let mut order = Vec::new();
    let mut keep = HashSet::new();
    let mut waiting = false;
    while let Some(id) = todo.pop() {
        if !visited.insert(id) {
            return Err(EditError::Refused(aurora_i18n::tr!("placer-import-regular").into()));
        }
        if inv.folders[&id].state != FetchState::Fetched {
            if inv.queue.len() < 16 {
                inv.request_shown(id, Instant::now());
            }
            if inv.too_big.contains(&id) || inv.folders[&id].state == FetchState::Failed {
                return Err(EditError::Refused(aurora_i18n::tr!("inventory-move-loading-failed").into()));
            }
            waiting = true;
            continue;
        }
        let before = sources.missing_targets.len();
        sources.collect_missing(inv, id);
        waiting |= before != sources.missing_targets.len();
        let folder = &inv.folders[&id];
        if folder
            .items
            .iter()
            .any(|row| inv.items.get(row).is_some_and(|it| it.parent == id) && object(inv, *row).is_some())
        {
            keep.insert(id);
        }
        order.push(id);
        todo.extend(
            folder
                .children
                .iter()
                .copied()
                .filter(|child| inv.folders.get(child).is_some_and(|f| f.info.parent == id) && ordinary_import_folder(inv, *child)),
        );
    }
    if waiting {
        return Err(EditError::Loading);
    }
    for &id in order.iter().rev() {
        if keep.contains(&id) {
            keep.insert(inv.folders[&id].info.parent);
        }
    }
    order.retain(|id| keep.contains(id));
    Ok(order)
}

/// Merge only object-bearing paths. Both external drags and the multi-select
/// inventory picker use this planner, including mixed object/folder selections.
pub(crate) fn add_links(
    inv: &mut Inventory,
    to: Option<Uuid>,
    rows: &[Uuid],
    sources: &mut PlacerSources,
    bridge_creating_root: bool,
) -> Result<Option<(aurora_net::inventory::operations::Mutation, Uuid)>, EditError> {
    use aurora_net::inventory::operations::Mutation;
    let dirs: HashSet<_> = rows.iter().copied().filter(|id| ordinary_import_folder(inv, *id)).collect();
    let mut top: Vec<_> = dirs
        .iter()
        .copied()
        .filter(|id| !actions::ancestors(inv, *id).skip(1).any(|p| dirs.contains(&p)))
        .collect();
    top.sort_unstable();
    let mut direct = Vec::new();
    let before = sources.missing_targets.len();
    for &row in rows {
        if dirs.contains(&row) || actions::ancestors(inv, row).skip(1).any(|p| dirs.contains(&p)) {
            continue;
        }
        if let Some(target) = unresolved_object_link(inv, row) {
            sources.missing_targets.push(target);
        }
        if object(inv, row).is_some() {
            direct.push(row);
        }
    }
    let unresolved = before != sources.missing_targets.len();
    let folders = populated_folders(inv, &top, sources)?;
    if unresolved {
        return Err(EditError::Loading);
    }
    if direct.is_empty() && folders.is_empty() {
        return Ok(None);
    }
    let mut change = Mutation::default();
    let dest = destination(inv, to, bridge_creating_root, &mut change)?;
    if top.iter().any(|root| actions::under(inv, dest, *root)) {
        return Err(EditError::Refused(aurora_i18n::tr!("placer-import-regular").into()));
    }
    let prerequisites = change.operations.len();
    fn links(inv: &Inventory, to: Uuid, rows: &[Uuid], source_parent: Option<Uuid>, change: &mut Mutation) {
        let mut have: HashSet<Uuid> = inv
            .folders
            .get(&to)
            .into_iter()
            .flat_map(|f| &f.items)
            .filter_map(|id| {
                inv.items
                    .get(id)
                    .map(|item| if item.asset_type == 24 { item.asset_id } else { item.id })
            })
            .collect();
        let targets: Vec<_> = rows
            .iter()
            .filter(|row| source_parent.is_none_or(|p| inv.items.get(row).is_some_and(|it| it.parent == p)))
            .filter_map(|id| object(inv, *id))
            .filter(|id| have.insert(*id))
            .collect();
        if let Some(m) = wearable_favorites::link(inv, &targets, to) {
            change.operations.extend(m.operations);
            change.refresh.extend(m.refresh);
        }
    }
    links(inv, dest, &direct, None, &mut change);
    let one_folder = direct.is_empty() && folders.iter().filter(|id| top.contains(id)).count() == 1;
    let mut focus = dest;
    let mut mapped = HashMap::new();
    let mut names = HashSet::new();
    for src in folders {
        let f = &inv.folders[&src];
        let to = mapped.get(&f.info.parent).copied().unwrap_or(dest);
        let name = f.info.name.clone();
        let mut matching = inv
            .folders
            .get(&to)
            .into_iter()
            .flat_map(|folder| &folder.children)
            .copied()
            .filter(|id| {
                inv.folders
                    .get(id)
                    .is_some_and(|f| f.info.parent == to && !f.library && f.info.name == name)
            });
        let existing = matching.next();
        if matching.next().is_some() || !names.insert((to, name.clone())) {
            return Err(EditError::Refused(aurora_i18n::tr!("placer-pack-exists").into()));
        }
        let child = if let Some(child) = existing {
            inv.request_shown(child, Instant::now());
            if inv.too_big.contains(&child) || inv.folders[&child].state == FetchState::Failed {
                return Err(EditError::Refused(aurora_i18n::tr!("inventory-move-loading-failed").into()));
            }
            if inv.folders.get(&child).is_none_or(|f| f.state != FetchState::Fetched) {
                return Err(EditError::Loading);
            }
            child
        } else {
            let (m, child) = wearable_favorites::create_folder(to, &name);
            change.operations.extend(m.operations);
            change.refresh.extend(m.refresh);
            child
        };
        if one_folder && to == dest {
            focus = child;
        }
        mapped.insert(src, child);
        let items = &inv.folders[&src].items;
        links(inv, child, items, Some(src), &mut change);
    }
    if change.operations.len() == prerequisites {
        return Ok(None);
    }
    change.refresh.sort();
    change.refresh.dedup();
    Ok(Some((change, focus)))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::world::inventory::Folder;
    use aurora_net::inventory::operations::Operation;
    use aurora_net::inventory::{InvFolder, InvItem};

    pub(crate) fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    fn folder(inv: &mut Inventory, n: u128, parent: u128, name: &str) {
        if let Some(p) = inv.folders.get_mut(&id(parent)) {
            p.children.push(id(n));
        }
        inv.folders.insert(
            id(n),
            Folder {
                info: InvFolder {
                    id: id(n),
                    parent: id(parent),
                    type_default: -1,
                    name: name.into(),
                    ..Default::default()
                },
                items: vec![],
                children: vec![],
                library: false,
                state: FetchState::Fetched,
            },
        );
    }

    fn item(inv: &mut Inventory, n: u128, parent: u128, name: &str, target: Option<u128>) {
        inv.folders.get_mut(&id(parent)).unwrap().items.push(id(n));
        inv.items.insert(
            id(n),
            InvItem {
                id: id(n),
                parent: id(parent),
                name: name.into(),
                asset_type: if target.is_some() { 24 } else { 6 },
                asset_id: target.map(id).unwrap_or_default(),
                inv_type: 6,
                owner: inv.owner,
                owner_mask: actions::COPY,
                ..Default::default()
            },
        );
    }

    pub(crate) fn inventory() -> Inventory {
        let mut inv = Inventory {
            root: id(1),
            owner: id(100),
            ..Default::default()
        };
        folder(&mut inv, 1, 0, "Inventory");
        folder(&mut inv, 2, 1, "#Aurora");
        folder(&mut inv, 3, 2, "Asset Packs");
        folder(&mut inv, 4, 3, "Juno - Trees");
        folder(&mut inv, 5, 4, "Conifers");
        folder(&mut inv, 6, 1, "Purchased trees");
        item(&mut inv, 10, 6, "Oak", None);
        item(&mut inv, 11, 6, "Pine", None);
        item(&mut inv, 12, 6, "Elm", None);
        item(&mut inv, 20, 4, "Oak link", Some(10));
        item(&mut inv, 21, 5, "Pine link", Some(11));
        item(&mut inv, 22, 4, "Another Oak link", Some(10));
        inv
    }

    #[test]
    fn arrange_inline_inventory_folder_cycles_only_eligible_children_and_pins_a_single_object() {
        let mut inv = inventory();
        let mut s = PlacerSources::default();
        s.select_inline(&inv, id(6));
        s.refresh(&mut inv);
        s.apply_filter(vec![id(10), id(11)]);
        assert_eq!(s.pack_scope(&inv), Some(id(6)));
        assert_eq!(s.offered_item(&inv), Some(id(10)));
        assert!(s.eligible_inline_row(&inv, id(10)) && !s.eligible_inline_row(&inv, id(12)));
        let revision = s.explicit_revision;
        s.choose_member(&inv, s.next_asset(&inv, true).unwrap());
        assert_eq!((s.selected, s.offered_item(&inv)), (Some(id(6)), Some(id(11))));
        assert_eq!(s.explicit_revision, revision);
        s.placed(&inv, id(11));
        assert_eq!(s.offered_item(&inv), Some(id(10)));

        s.random = true;
        s.select_inline(&inv, id(20));
        s.refresh(&mut inv);
        s.apply_filter(s.candidates.clone());
        assert_eq!(s.candidates, [id(10)]);
        assert_eq!(s.next_asset(&inv, true), None);
        assert!(!s.random, "an explicit object replaces the random pool");
        let mut restored = PlacerSources {
            random: true,
            ..Default::default()
        };
        restored.restore_line_offer(&inv, id(20), id(10), true);
        restored.refresh(&mut inv);
        assert_eq!((restored.selected, restored.candidates), (Some(id(20)), vec![id(10)]));
        assert!(restored.random);
    }

    #[test]
    fn eyedropper_ranks_appearance_before_pack_then_earliest_inventory_time() {
        let mut inv = inventory();
        let mut source = PlacerSources::default();
        source.select_inline(&inv, id(5));
        source.refresh(&mut inv);
        source.apply_filter(source.candidates.clone());
        for (item, created) in [(10, 200), (11, 300), (12, 100)] {
            inv.items.get_mut(&id(item)).unwrap().created_at = created;
        }
        let mut candidates = [id(12), id(10), id(11)];
        source.rank_sample_candidates(&inv, &mut candidates, &HashSet::new());
        assert_eq!(
            candidates,
            [id(11), id(10), id(12)],
            "current pack, other packs, ordinary inventory"
        );
        source.rank_sample_candidates(&inv, &mut candidates, &HashSet::from([id(12)]));
        assert_eq!(candidates, [id(12), id(11), id(10)], "a verified variant beats pack preference");
        source.eligible_originals.clear();
        source.rank_sample_candidates(&inv, &mut candidates, &HashSet::new());
        assert_eq!(candidates, [id(10), id(11), id(12)], "date breaks otherwise equal pack matches");
        source.random = true;
        source.select_inline_sample(&inv, id(10));
        assert!(!source.random);
        assert_eq!(source.selected, Some(id(20)), "focus a curated alias of the chosen original");
    }

    #[test]
    fn scene_builder_inline_pool_combines_ranges_folders_and_aliases_and_returns_to_a_single_item() {
        let mut inv = inventory();
        let mut s = PlacerSources::default();
        let visible = [id(4), id(20), id(22), id(5), id(21), id(6), id(12)];
        s.select_inline(&inv, id(4));
        s.select_inline_rows(&inv, id(5), &visible, false, true);
        assert_eq!(s.inline_pool(), &visible[..4]);
        s.select_inline_rows(&inv, id(22), &visible, false, true);
        assert_eq!(
            s.inline_pool(),
            &visible[..3],
            "successive Shift clicks must preserve the first anchor"
        );
        s.select_inline_rows(&inv, id(12), &visible, true, false);
        s.select_inline_rows(&inv, id(21), &visible, true, true);
        s.refresh(&mut inv);
        assert_eq!(
            s.candidates,
            [id(10), id(12), id(11)],
            "folder and explicit aliases count an original once"
        );
        s.apply_filter(vec![id(10), id(11)]);
        assert_eq!(s.warm_candidates().collect::<Vec<_>>(), [id(10), id(11)]);
        s.choose_member(&inv, id(10));
        s.placed(&inv, id(10));
        assert_eq!(s.offered_item(&inv), Some(id(11)), "Place cycles the same pool as a folder");
        s.random = true;
        assert_eq!(s.repeat_variant(1, id(10)), id(11));
        s.apply_filter(Vec::new());
        s.choose_member(&inv, id(10));
        assert_eq!(
            s.offered_item(&inv),
            None,
            "no preview, cursor or placement for an empty eligible pool"
        );
        assert_eq!(s.next_asset(&inv, true), None);
        s.select_inline(&inv, id(21));
        s.refresh(&mut inv);
        s.apply_filter(s.candidates.clone());
        assert!(s.inline_pool().is_empty());
        assert_eq!(s.candidates, [id(11)]);
        s.select_inline_rows(&inv, id(21), &visible, true, false);
        assert!(s.selected.is_none() && s.candidates.is_empty());
    }

    #[test]
    fn source_rows_resolve_originals_and_the_preview_stays_at_the_selected_level() {
        let mut inv = inventory();
        let mut s = PlacerSources::default();
        s.select(&inv, id(4));
        s.refresh(&mut inv);
        assert_eq!(s.candidates, [id(10)]);
        s.random = true;
        s.include_subpacks = true;
        s.refresh(&mut inv);
        assert_eq!(s.candidates, [id(10), id(11)]);
        s.apply_filter(vec![id(11)]);
        assert_eq!(s.offered_item(&inv), Some(id(11)));
        s.open(&mut inv);
        assert_eq!(s.selected, Some(id(5)));
        s.open(&mut inv);
        assert_eq!(s.selected, Some(id(21)));
        assert_eq!(s.offered_item(&inv), Some(id(11)));
        s.up(&inv);
        assert_eq!(s.selected, Some(id(5)));
        s.up(&inv);
        s.open(&mut inv);
        assert_eq!(s.selected, Some(id(5)));
        s.refresh(&mut inv);
        assert_eq!(s.next_pack(&inv, true), None);
        s.select(&inv, id(22));
        s.browse(&inv);
        assert_eq!(s.offered_item(&inv), None);
        s.picker = None;
        assert_eq!(s.offered_item(&inv), Some(id(10)));
    }

    #[test]
    fn placement_pack_and_asset_arrows_keep_separate_scopes() {
        let mut inv = inventory();
        folder(&mut inv, 7, 3, "Rocks");
        item(&mut inv, 23, 4, "Elm link", Some(12));
        let mut s = PlacerSources::default();
        s.select(&inv, id(3));
        s.refresh(&mut inv);
        assert_eq!(s.next_pack(&inv, true), Some(id(4)));
        assert_eq!(s.next_pack(&inv, false), Some(id(7)));
        s.select(&inv, id(4));
        s.refresh(&mut inv);
        s.apply_filter(vec![id(10), id(12)]);
        assert_eq!(s.next_pack(&inv, true), Some(id(7)));
        let elm = s.next_asset(&inv, true).unwrap();
        s.choose_member(&inv, elm);
        assert_eq!((s.selected, s.offered_item(&inv)), (Some(id(4)), Some(id(12))));
        assert_eq!(s.next_asset(&inv, true), Some(id(10)));
        s.select(&inv, id(23)); // pinned Elm link
        s.refresh(&mut inv);
        assert_eq!(s.next_pack(&inv, false), Some(id(7)));
        let oak = s.next_asset(&inv, true).unwrap();
        s.choose_member(&inv, oak);
        assert_eq!(s.pack_scope(&inv), Some(id(4)));
        assert_eq!(s.display_row(&inv), Some(id(22))); // first sorted alias for Oak
        assert_eq!(s.offered_item(&inv), Some(id(10)));
        s.select(&inv, id(10)); // original outside curated packs
        s.refresh(&mut inv);
        assert_eq!((s.next_asset(&inv, true), s.next_pack(&inv, true)), (None, None));
    }

    #[test]
    fn shuffle_visits_each_eligible_original_once_per_cycle_and_never_immediately_repeats() {
        let mut s = PlacerSources {
            random: true,
            allowed: vec![id(10), id(11), id(12)],
            offered: Some(id(10)),
            ..Default::default()
        };
        let mut last = None;
        for _ in 0..16 {
            let mut cycle = HashSet::new();
            for _ in 0..3 {
                let current = s.offered.unwrap();
                assert_ne!(last, Some(current));
                assert!(cycle.insert(current));
                last = Some(current);
                s.advance(current);
            }
            assert_eq!(cycle.len(), 3);
        }
        s.allowed = vec![id(11)];
        s.advance(id(11));
        assert_eq!(s.offered, Some(id(11)));
    }

    #[test]
    fn empty_organizational_folders_stay_idle_and_a_late_quote_unblocks_a_pack() {
        let mut inv = inventory();
        let mut s = PlacerSources::default();
        for folder in [inv.root, id(3)] {
            s.select(&inv, folder);
            s.refresh(&mut inv);
            s.apply_filter(vec![]);
            assert!(s.offered_item(&inv).is_none());
        }
        s.select(&inv, id(4));
        s.random = true;
        s.include_subpacks = true;
        s.refresh(&mut inv);
        s.apply_filter(vec![]);
        // Keep a source for surface/parcel acquisition even while the engine
        // is gating every unmeasured candidate. Re-filter as replies arrive.
        assert_eq!(s.offered_item(&inv), Some(id(10)));
        let now = Instant::now();
        let gate = (Some(8), Some(32), false);
        assert!(s.needs_filter(gate, now));
        assert!(!s.needs_filter(gate, now));
        assert!(s.needs_filter(gate, now + Duration::from_secs(2)));
        s.apply_filter(vec![id(11)]);
        assert_eq!(s.offered_item(&inv), Some(id(11)));
        s.advance(id(11));
        assert_eq!(s.offered_item(&inv), Some(id(11)));
    }

    #[test]
    fn stale_removed_links_and_permission_changes_block_rez() {
        let mut inv = inventory();
        let mut s = PlacerSources::default();
        s.select(&inv, id(4));
        s.refresh(&mut inv);
        s.apply_filter(s.candidates.clone());
        assert_eq!(s.offered_item(&inv), Some(id(10)));
        inv.folders.get_mut(&id(4)).unwrap().items.clear();
        inv.generation += 1;
        assert_eq!(s.offered_item(&inv), None);
        s.refresh(&mut inv);
        s.apply_filter(s.candidates.clone());
        assert_eq!(s.offered_item(&inv), None);
        inv.items.get_mut(&id(10)).unwrap().owner_mask = 0;
        assert_eq!(object(&inv, id(20)), None);
        inv.items.get_mut(&id(10)).unwrap().owner_mask = actions::COPY;
        inv.items.get_mut(&id(10)).unwrap().flags = crate::ui::inventory::OBJECT_HAS_MULTIPLE_ITEMS;
        assert_eq!(object(&inv, id(20)), None);
    }

    #[test]
    fn importing_creates_folder_and_links_without_copying_originals_or_duplicating_staged_children() {
        let mut inv = inventory();
        let mut sources = PlacerSources::default();
        let (change, focus) = add_links(&mut inv, Some(id(4)), &[id(6), id(10), id(6)], &mut sources, false)
            .unwrap()
            .unwrap();
        let [
            Operation::Folder { id: new, parent, .. },
            Operation::Links {
                parent: link_parent,
                links,
            },
        ] = change.operations.as_slice()
        else {
            panic!("unexpected import operations")
        };
        assert_eq!(*parent, id(4));
        assert_eq!(new, link_parent);
        assert_eq!(*new, focus);
        assert_eq!(
            links.iter().map(|l| l.target).collect::<HashSet<_>>(),
            HashSet::from([id(10), id(11), id(12)])
        );
        assert!(
            add_links(&mut inv, Some(id(4)), &[id(10), id(20)], &mut sources, false)
                .unwrap()
                .is_none()
        );
        assert!(add_links(&mut inv, Some(id(5)), &[id(4)], &mut sources, false).is_err());
        let (mutation, _) = new_pack(&mut inv, Some(id(4)), "Lilacs", false).unwrap();
        assert!(matches!(&mutation.operations[..], [Operation::Folder {parent,name,..}] if *parent==id(4) && name=="Lilacs"));
        assert!(new_pack(&mut inv, Some(id(4)), "Conifers", false).is_err());
    }

    #[test]
    fn pack_receipts_remap_only_the_open_draft_and_a_later_click_wins() {
        let mut inv = inventory();
        let mut s = PlacerSources::default();
        s.select(&inv, id(20));
        s.browse(&inv);
        let proposed = id(123);
        let request = id(124);
        let created = HashMap::from([(proposed, id(5))]);
        s.begin_write(request, proposed);
        assert!(!s.finish_write(id(125), None));
        assert!(s.pending());
        assert!(s.finish_write(request, Some(&created)));
        s.refresh(&mut inv);
        assert_eq!((s.picker_item, s.selected), (Some(id(5)), Some(id(20))));
        assert!(!s.pending());

        s.begin_write(request, id(5));
        s.picker_item = Some(id(21));
        assert!(s.finish_write(request, Some(&HashMap::new())));
        s.refresh(&mut inv);
        assert_eq!((s.picker_item, s.selected), (Some(id(21)), Some(id(20))));

        s.begin_write(request, id(4));
        assert!(s.finish_write(request, None));
        s.refresh(&mut inv);
        assert!(!s.pending());
        assert_eq!(s.selected, Some(id(20)));

        // Dismissing the manager before a reply cannot reactivate a source
        // or overwrite a draft made by reopening it.
        s.begin_write(request, id(5));
        s.close_picker();
        s.browse(&inv);
        assert!(s.finish_write(request, Some(&HashMap::new())));
        s.refresh(&mut inv);
        assert_eq!((s.picker_item, s.selected), (Some(id(20)), Some(id(20))));
    }

    #[test]
    fn a_fresh_chooser_or_first_inventory_drop_requires_confirmation_after_installation() {
        let mut inv = inventory();
        for manager in [true, false] {
            let mut sources = PlacerSources::default();
            if manager {
                sources.browse(&inv);
            }
            sources.begin_write(id(101), id(4));
            assert!(sources.finish_write(id(101), Some(&HashMap::new())));
            sources.refresh(&mut inv);
            sources.close_picker();
            sources.refresh(&mut inv);
            sources.select_default(&inv, id(5)); // late one-time example setup
            assert!(sources.selected.is_none());
            sources.browse(&inv);
            sources.picker_item = Some(id(4));
            assert!(sources.confirm_pack_row(&inv, id(4)));
            assert_eq!(sources.selected, Some(id(4)));
        }
        let mut initial = PlacerSources::default();
        initial.select_default(&inv, id(3));
        initial.select_default(&inv, id(5));
        assert_eq!(initial.selected, Some(id(5)));
        initial.select(&inv, id(3));
        initial.select_default(&inv, id(4));
        assert_eq!(initial.selected, Some(id(3)));
    }

    #[test]
    fn placer_confirm_starts_with_highlighted_link_and_keeps_parent_scope_for_manual_and_random() {
        let mut inv = inventory();
        folder(&mut inv, 7, 3, "Other pack");
        item(&mut inv, 23, 5, "Elm alias", Some(12));
        item(&mut inv, 24, 7, "Other oak", Some(10));
        let mut s = PlacerSources::default();
        s.select(&inv, id(20));
        s.browse(&inv);
        s.picker_item = Some(id(23));
        assert!(!s.confirm_pack_row(&inv, id(20)));
        assert_eq!(s.selected, Some(id(20)));
        s.browse_inventory(&inv, Some(id(5)));
        s.enter_picker_folder(&inv, id(6));
        s.refresh_picker(&mut inv);
        s.return_to_packs(&inv);
        assert_eq!(s.picker_item, Some(id(23)));
        assert!(s.confirm_pack_row(&inv, id(23)));
        s.refresh(&mut inv);
        s.apply_filter(s.candidates.clone());
        assert_eq!(s.pack_scope(&inv), Some(id(5)));
        assert_eq!(s.display_row(&inv), Some(id(23)));
        assert_eq!(s.offered_item(&inv), Some(id(12)));
        s.placed(&inv, id(12));
        assert_eq!(s.offered_item(&inv), Some(id(12)));
        let pine = s.next_asset(&inv, true).unwrap();
        s.choose_member(&inv, pine);
        assert_eq!(s.offered_item(&inv), Some(id(11)));
        s.random = true;
        s.placed(&inv, id(11));
        assert_eq!(s.offered_item(&inv), Some(id(12)));
        for _ in 0..8 {
            let item = s.offered_item(&inv).unwrap();
            assert!(item == id(11) || item == id(12));
            s.placed(&inv, item);
        }
        s.random = false;
        s.browse(&inv);
        let shown = s.picker_item;
        s.picker_item = Some(id(7));
        s.close_picker();
        s.browse(&inv);
        assert_eq!(s.picker_item, shown);
        s.picker_item = Some(id(4));
        assert!(s.confirm_pack_row(&inv, id(4)));
        s.refresh(&mut inv);
        s.apply_filter(s.candidates.clone());
        assert_eq!(s.offered_item(&inv), Some(id(10)));
    }

    #[test]
    fn placer_link_shuffle_preserves_aliases_scope_and_the_manual_pin_when_toggled_off() {
        let mut inv = inventory();
        item(&mut inv, 23, 4, "Direct elm", Some(12));
        let mut s = PlacerSources {
            random: true,
            include_subpacks: true,
            ..Default::default()
        };
        s.browse(&inv);
        s.picker_item = Some(id(20));
        assert!(s.confirm_pack_row(&inv, id(20)));
        assert!(!s.random, "an explicit object starts pinned");
        s.random = true;
        s.refresh(&mut inv);
        s.apply_filter(s.candidates.clone());
        assert_eq!(s.display_row(&inv), Some(id(20))); // preserve chosen alias, including duplicates
        assert_eq!(s.candidates.len(), 3); // oak, elm, nested pine
        s.placed(&inv, id(10));
        let next = s.offered_item(&inv).unwrap();
        assert_ne!(next, id(10));
        assert_eq!(object(&inv, s.display_row(&inv).unwrap()), Some(next));
        assert_eq!(s.pack_scope(&inv), Some(id(4)));
        // A switched-off shuffle pins its current direct offer. When it was
        // displaying a descendant, turning off recursion returns to direct members.
        s.random = false;
        s.refresh(&mut inv);
        s.apply_filter(s.candidates.clone());
        let pin = s.offered_item(&inv).unwrap();
        assert!(pin == id(10) || pin == id(12));
        for _ in 0..3 {
            s.placed(&inv, pin);
            assert_eq!(s.offered_item(&inv), Some(pin));
        }
        // Checking another alias is a distinct confirmed source even where
        // the simulator inventory item is identical.
        s.browse(&inv);
        s.picker_item = Some(id(22));
        assert!(s.confirm_pack_row(&inv, id(22)));
        assert_eq!((s.selected, s.offered_item(&inv)), (Some(id(22)), Some(id(10))));
        s.browse(&inv);
        s.picker_item = Some(id(20));
        assert!(s.confirm_pack_row(&inv, id(20)));
        assert_eq!((s.selected, s.offered_item(&inv)), (Some(id(20)), Some(id(10))));
        s.browse(&inv);
        inv.folders.get_mut(&id(4)).unwrap().items.retain(|v| *v != id(20));
        inv.generation += 1;
        s.refresh(&mut inv);
        s.close_picker();
        s.refresh(&mut inv);
        assert!(s.selected.is_none() && s.offered_item(&inv).is_none());
    }

    #[test]
    fn placer_receipt_survives_draft_and_cold_reads_and_retires_on_missing_alias_or_pack() {
        let mut inv = inventory();
        let mut s = PlacerSources::default();
        s.select(&inv, id(5));
        s.refresh(&mut inv);
        s.apply_filter(s.candidates.clone());
        assert!(s.retains_offer(&inv, id(11)));
        s.browse(&inv);
        s.picker_item = Some(id(4));
        inv.generation += 1;
        inv.folders.get_mut(&id(4)).unwrap().state = FetchState::Fetching;
        s.apply_filter(Vec::new()); // no new parcel estimate yet
        assert!(s.offered_item(&inv).is_none()); // modal owns interaction
        assert!(s.retains_offer(&inv, id(11))); // the existing preview is safe
        s.close_picker();
        s.browse(&inv);
        assert!(s.confirm_pack_row(&inv, id(5)));
        assert!(s.retains_offer(&inv, id(11))); // re-confirming same pack needs no restage
        s.browse(&inv);
        let items = std::mem::take(&mut inv.folders.get_mut(&id(5)).unwrap().items);
        assert!(!s.retains_offer(&inv, id(11))); // cached original is still accessible
        inv.folders.get_mut(&id(5)).unwrap().items = items;
        let parent = inv.folders.get_mut(&id(4)).unwrap();
        parent.children.retain(|v| *v != id(5));
        parent.state = FetchState::Fetched;
        assert!(!s.retains_offer(&inv, id(11)));
        s.refresh(&mut inv);
        s.close_picker();
        s.refresh(&mut inv);
        assert!(s.selected.is_none());
    }

    #[test]
    fn placer_explicit_asset_is_never_silently_swapped_for_a_cheaper_sibling_and_external_sources_are_pinned() {
        let mut inv = inventory();
        item(&mut inv, 23, 4, "Elm alias", Some(12));
        let mut s = PlacerSources {
            random: true,
            ..Default::default()
        };
        s.select(&inv, id(3));
        s.browse(&inv);
        s.picker_item = Some(id(23));
        assert!(s.confirm_pack_row(&inv, id(23)));
        s.refresh(&mut inv);
        s.apply_filter(vec![id(10)]);
        assert_eq!(s.offered_item(&inv), Some(id(12)));
        let next = s.next_asset(&inv, true).unwrap();
        s.choose_member(&inv, next);
        assert_eq!(s.offered_item(&inv), Some(id(10)));
        s.browse(&inv);
        s.picker_item = Some(id(6)); // private folder outside collection
        assert!(!s.confirm_pack_row(&inv, id(6)));
        s.close_picker();
        s.select(&inv, id(11)); // explicit place-in-world shortcut
        s.refresh(&mut inv);
        s.apply_filter(s.candidates.clone());
        s.placed(&inv, id(11));
        assert_eq!(s.offered_item(&inv), Some(id(11)));
        assert_eq!(s.pack_scope(&inv), None);
        assert_eq!(s.next_asset(&inv, true), None);
    }

    #[test]
    fn change_up_arrows_and_external_shortcuts_never_list_personal_inventory() {
        let mut inv = inventory();
        let mut sources = PlacerSources::default();
        sources.refresh(&mut inv);
        assert_eq!(sources.selected, Some(id(3)));
        assert_eq!(sources.pack_siblings, [id(4)]);
        sources.browse(&inv);
        sources.refresh_picker(&mut inv);
        assert_eq!(sources.picker_rows, [id(4)]);
        assert_eq!(sources.picker_parent(&inv), None);
        sources.enter_picker_folder(&inv, id(6));
        assert_eq!(sources.picker, Some(Picker::Packs(Some(id(3)))));
        sources.select(&inv, id(6));
        assert_eq!(sources.selected, Some(id(3)));
        sources.up(&inv);
        assert_eq!(sources.selected, Some(id(3)));
        sources.select(&inv, id(10));
        sources.refresh(&mut inv);
        assert_eq!(sources.offered_item(&inv), Some(id(10)));
        assert!(sources.pack_siblings.is_empty());
        assert!(sources.parent(&inv).is_none());
        sources.browse(&inv);
        assert_eq!(sources.picker, Some(Picker::Packs(Some(id(3)))));
        sources.browse_inventory(&inv, Some(id(4)));
        sources.refresh_picker(&mut inv);
        assert!(sources.picker_rows.contains(&id(6)));
        sources.enter_picker_folder(&inv, id(6));
        sources.refresh_picker(&mut inv);
        assert!(sources.picker_rows.contains(&id(10)));
    }

    #[test]
    fn a_fresh_collection_is_empty_and_first_add_creates_storage_and_only_chosen_links() {
        let mut inv = inventory();
        inv.folders.get_mut(&inv.root).unwrap().children.retain(|i| *i != id(2));
        inv.folders.remove(&id(2));
        let mut sources = PlacerSources::default();
        sources.browse(&inv);
        sources.refresh(&mut inv);
        sources.refresh_picker(&mut inv);
        assert_eq!(sources.picker, Some(Picker::Packs(None)));
        assert!(sources.picker_rows.is_empty());
        assert!(sources.candidates.is_empty());
        let (change, focus) = add_links(&mut inv, None, &[id(10), id(10)], &mut sources, false).unwrap().unwrap();
        assert!(matches!(&change.operations[..], [
            Operation::Folder { id: brand, parent, name, .. },
            Operation::Folder { id: packs, parent: branch, name: leaf, .. },
            Operation::Links { parent: links_to, links },
        ] if *parent == id(1) && name == "#Aurora" && branch == brand && leaf == PACKS && links_to == packs && focus == *packs
           && links.len() == 1 && links[0].target == id(10)));
        assert_eq!(inv.items[&id(10)].parent, id(6));
        assert!(matches!(
            add_links(&mut inv, Some(id(6)), &[id(11)], &mut sources, false),
            Err(EditError::Refused(_))
        ));
        assert!(matches!(
            add_links(&mut inv, None, &[id(10)], &mut sources, true),
            Err(EditError::Loading)
        ));
    }

    #[test]
    fn root_can_place_direct_links_and_nested_links_request_cold_originals() {
        let mut inv = inventory();
        let mut sources = PlacerSources::default();
        item(&mut inv, 23, 3, "Elm link", Some(12));
        sources.refresh(&mut inv);
        assert_eq!(sources.candidates, [id(12)]);
        sources.apply_filter(sources.candidates.clone());
        assert_eq!(sources.offered_item(&inv), Some(id(12)));
        let cold = inv.items.remove(&id(11)).unwrap();
        sources.select(&inv, id(5));
        sources.refresh(&mut inv);
        assert!(sources.missing_targets.contains(&id(11)));
        assert!(sources.candidates.is_empty());
        inv.items.insert(cold.id, cold);
        inv.generation += 1;
        sources.refresh(&mut inv);
        sources.apply_filter(sources.candidates.clone());
        assert_eq!(sources.offered_item(&inv), Some(id(11)));
    }

    #[test]
    fn placer_import_keeps_only_objects_and_their_ancestor_folders() {
        let mut inv = inventory();
        folder(&mut inv, 50, 1, "Landscaping");
        folder(&mut inv, 51, 50, "Notes");
        folder(&mut inv, 52, 50, "Garden");
        folder(&mut inv, 53, 52, "Maples");
        folder(&mut inv, 54, 52, "Empty");
        folder(&mut inv, 55, 50, "No-copy trees");
        item(&mut inv, 60, 51, "Instructions", None);
        inv.items.get_mut(&id(60)).unwrap().asset_type = 7;
        item(&mut inv, 61, 53, "Red maple", None);
        item(&mut inv, 62, 55, "Limited tree", None);
        inv.items.get_mut(&id(62)).unwrap().owner_mask = 0;

        let mut sources = PlacerSources::default();
        assert!(!import_candidate(&inv, id(51)));
        assert!(import_candidate(&inv, id(50)));
        let (change, focus) = add_links(&mut inv, Some(id(4)), &[id(50), id(53), id(60)], &mut sources, false)
            .unwrap()
            .unwrap();
        let mut parents = HashMap::new();
        let mut links = vec![];
        for op in change.operations {
            match op {
                Operation::Folder { id, parent, name, .. } => {
                    parents.insert(name, (id, parent));
                }
                Operation::Links { parent, links: entries } => {
                    links.extend(entries.iter().map(|l| (l.target, parent)));
                }
                _ => panic!("unexpected import operation"),
            }
        }
        assert_eq!(parents.len(), 3);
        assert_eq!(parents["Landscaping"], (focus, id(4)));
        assert_eq!(parents["Garden"].1, focus);
        assert_eq!(parents["Maples"].1, parents["Garden"].0);
        assert_eq!(links, [(id(61), parents["Maples"].0)]);
        assert!(
            add_links(&mut inv, None, &[id(51), id(54), id(55), id(60)], &mut sources, false)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn placer_import_accepts_an_explicit_objects_folder_and_skips_mixed_nonobjects() {
        let mut inv = inventory();
        folder(&mut inv, 50, 1, "Objects");
        inv.folders.get_mut(&id(50)).unwrap().info.type_default = 6;
        item(&mut inv, 51, 50, "Table", None);
        item(&mut inv, 52, 1, "Photo", None);
        inv.items.get_mut(&id(52)).unwrap().asset_type = 0;
        assert!(import_candidate(&inv, id(50)));
        let (change, focus) = add_links(&mut inv, Some(id(4)), &[id(52), id(50)], &mut PlacerSources::default(), false)
            .unwrap()
            .unwrap();
        assert!(
            matches!(change.operations.as_slice(), [Operation::Folder{parent,..}, Operation::Links{parent: p, links}] if *parent == id(4) && *p == focus && links.len() == 1 && links[0].target == id(51))
        );
    }

    #[test]
    fn placer_import_waits_for_a_link_original_before_pruning_its_branch() {
        let mut inv = inventory();
        folder(&mut inv, 50, 1, "Unfetched tree links");
        item(&mut inv, 51, 50, "Cherry", Some(52));
        let mut sources = PlacerSources::default();
        assert!(import_candidate(&inv, id(51)));
        assert!(matches!(
            add_links(&mut inv, Some(id(4)), &[id(50)], &mut sources, false),
            Err(EditError::Loading)
        ));
        assert!(sources.missing_targets.contains(&id(52)));
        item(&mut inv, 52, 6, "Cherry original", None);
        let (change, focus) = add_links(&mut inv, Some(id(4)), &[id(50)], &mut sources, false).unwrap().unwrap();
        assert!(matches!(change.operations.last(), Some(Operation::Links{parent, links}) if *parent == focus && links[0].target == id(52)));
    }

    #[test]
    fn importing_the_same_named_folder_after_relogin_adds_only_missing_links() {
        let mut inv = inventory();
        folder(&mut inv, 7, 3, "Purchased trees");
        item(&mut inv, 23, 7, "Existing oak", Some(10));
        let (change, focus) = add_links(&mut inv, Some(id(3)), &[id(6)], &mut PlacerSources::default(), false)
            .unwrap()
            .unwrap();
        assert_eq!(focus, id(7));
        assert!(matches!(&change.operations[..], [Operation::Links { parent, links }]
            if *parent == id(7) && links.iter().map(|l| l.target).collect::<HashSet<_>>() == HashSet::from([id(11), id(12)])));
    }

    #[test]
    fn an_import_waits_for_folder_readbacks_and_cancel_removes_an_unsent_edit() {
        let mut inv = inventory();
        let mut sources = PlacerSources::default();
        inv.folders.get_mut(&id(6)).unwrap().state = FetchState::Unknown;
        let edit = PackEdit::Add {
            folder: Some(id(3)),
            items: vec![id(6)],
        };
        sources.queue(edit.clone());
        let now = Instant::now();
        assert_eq!(sources.next_edit(now), Some(edit.clone()));
        assert!(matches!(
            add_links(&mut inv, Some(id(3)), &[id(6)], &mut sources, false),
            Err(EditError::Loading)
        ));
        assert!(inv.queue.contains(&(id(6), false)));
        assert_eq!(sources.next_edit(now), None);
        inv.folders.get_mut(&id(6)).unwrap().state = FetchState::Fetched;
        assert_eq!(sources.next_edit(now + Duration::from_secs(1)), Some(edit.clone()));
        let (change, focus) = add_links(&mut inv, Some(id(3)), &[id(6)], &mut sources, false).unwrap().unwrap();
        assert!(
            matches!(change.operations.as_slice(), [Operation::Folder { parent, id: new, .. }, Operation::Links { links, .. }]
            if *parent == id(3) && *new == focus && links.len() == 3)
        );
        sources.close_picker();
        assert!(!sources.is_queued(&edit));
        assert!(sources.next_edit(now + Duration::from_secs(2)).is_none());
    }
}

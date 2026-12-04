// Original copyright notices of the code this file ports or follows, from the
// Second Life viewer and Firestorm sources (indra/):
//   newview/llfloaterland.cpp
//     Copyright (C) 2010, Linden Research, Inc.
//     originally LGPL 2.1 only
// Firestorm's changes to these sources: Copyright (C) The Phoenix Firestorm
// Project, Inc. Translated to Rust and modified by the Aurora Viewer
// contributors from October 2026 on (dates in the Git history). LGPL 2.1 code
// is distributed here under GPL-3.0-or-later.
// See NOTICE.md.

//! Local draft projections across parcels. The figures follow
//! LLPanelLandObjects::refresh: parcel usage and its proportional allowance
//! are separate from the region-wide pool belonging to the parcel owner.
//! These snapshots never replace the publisher's fresh per-object admission.
use super::{BuildSettings, BuildTool, Tool, local_draft::DraftStatus};
use crate::world::{World, land::BuildRight};
use aurora_i18n::tr;
use aurora_net::{ParcelInfo, RegionHandle, build::BuildCmd};
use glam::Vec3;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};
use uuid::Uuid;

// Build selection uses [1000,3000), the placer [3000,900000), and parcel
// isolation [1000000,2000000). A late reply cannot enter another consumer.
pub(in crate::build) const FIRST_SEQUENCE: i32 = 900_000;
const END_SEQUENCE: i32 = 1_000_000;
const REQUEST_INTERVAL: Duration = Duration::from_millis(250);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(6);
const REFRESH: Duration = Duration::from_secs(6);
const MAX_AGE: Duration = Duration::from_secs(30);
const UPDATE_INTERVAL: Duration = Duration::from_millis(200);
const MAX_PENDING: usize = 4;
const MAX_REPORTS: usize = 512;

pub(in crate::build) fn owns_sequence(sequence: i32) -> bool {
    (FIRST_SEQUENCE..END_SEQUENCE).contains(&sequence)
}

pub(crate) type ParcelKey = (RegionHandle, i32);
pub(crate) type PoolKey = (RegionHandle, Uuid, i32);

/// Renderers may show these independently of ordinary selection outlines.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum DraftParcelIssue {
    /// The destination or its current parcel figures are still being checked.
    Pending,
    /// Unknown LI, unresolved earlier submissions or auto-return need attention.
    Warning,
    /// A known pool overage, denied rez or unsupported region blocks Make Live.
    Error,
}

#[derive(Clone, Debug)]
pub(crate) struct DraftParcelRow {
    pub key: ParcelKey,
    pub name: String,
    pub pool: PoolKey,
    pub entries: Vec<Uuid>,
    pub current: u64,
    pub allowance: u64,
    pub addition: u64,
    pub unknown: usize,
    pub stale: bool,
    pub denied: bool,
    pub auto_return: Option<u32>,
    pub issue: Option<DraftParcelIssue>,
}

#[derive(Clone, Debug)]
pub(crate) struct DraftPoolRow {
    pub key: PoolKey,
    pub parcels: usize,
    pub current: u64,
    pub committed: u64,
    pub maximum: u64,
    pub addition: u64,
    pub unknown: usize,
    /// Earlier sends may still consume capacity; never sum them into current
    /// usage because a simulator report can already include those same sends.
    pub unresolved: usize,
    sampled: Instant,
}

impl DraftPoolRow {
    pub fn projected(&self) -> u64 {
        self.committed.saturating_add(self.addition)
    }

    pub fn over(&self) -> u64 {
        self.projected().saturating_sub(self.maximum)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct DraftParcelSummary {
    pub parcels: Vec<DraftParcelRow>,
    pub pools: Vec<DraftPoolRow>,
    pub count: usize,
    pub addition: u64,
    pub unknown: usize,
    pub unlocated: usize,
    pub outside_region: usize,
    pub changed_scope: bool,
    pub issues: HashMap<Uuid, DraftParcelIssue>,
}

impl DraftParcelSummary {
    pub fn issue(&self) -> Option<DraftParcelIssue> {
        self.issues.values().copied().max()
    }

    fn preflight(&self) -> Result<(), String> {
        if self.changed_scope || self.count == 0 {
            return Err(tr!("scene-parcels-scope-changed").into());
        }
        if self.outside_region > 0 {
            return Err(tr!("scene-parcels-outside-region").into());
        }
        if self.unlocated > 0 || self.parcels.iter().any(|row| row.stale) {
            return Err(tr!("scene-parcels-checking").into());
        }
        if let Some(row) = self.parcels.iter().find(|row| row.denied) {
            return Err(tr!("scene-parcels-denied", parcel = row.name.as_str()));
        }
        if let Some(pool) = self.pools.iter().find(|pool| pool.over() > 0) {
            return Err(tr!("scene-parcels-over", amount = pool.over()));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Cell {
    region: RegionHandle,
    x: u32,
    y: u32,
    columns: u32,
}

impl Cell {
    fn at(world: &World, position: Vec3) -> Option<Self> {
        if !position.is_finite() {
            return None;
        }
        let (region, origin) = BuildTool::region_at(world, position)?;
        let map = &world.regions.get(&region)?.heightmap;
        let local = position - origin;
        (local.x >= 0. && local.y >= 0. && local.x < map.size_x as f32 && local.y < map.size_y as f32).then_some(Self {
            region,
            x: (local.x / 4.).floor() as u32,
            y: (local.y / 4.).floor() as u32,
            columns: map.size_x.div_ceil(4),
        })
    }

    fn included(self, bitmap: &[u8]) -> bool {
        let bit = u64::from(self.y) * u64::from(self.columns) + u64::from(self.x);
        usize::try_from(bit / 8)
            .ok()
            .and_then(|byte| bitmap.get(byte))
            .is_some_and(|byte| byte & (1 << (bit % 8)) != 0)
    }
}

#[derive(Debug)]
struct Report {
    cell: Cell,
    parcel: Arc<ParcelInfo>,
    sampled: Instant,
}

impl Report {
    fn covers(&self, cell: Cell) -> bool {
        if self.cell.region != cell.region || self.cell.columns != cell.columns {
            return false;
        }
        if !self.parcel.bitmap.is_empty() {
            return cell.included(&self.parcel.bitmap);
        }
        if self.cell == cell {
            return true;
        }
        // Missing Bitmap is not proof of the bounding rectangle: an L-shaped
        // parcel may have a hole. A complete, grid-aligned area proves it.
        let lo = self.parcel.aabb_min.truncate() / 4.;
        let hi = self.parcel.aabb_max.truncate() / 4.;
        let size = hi - lo;
        if !lo.is_finite()
            || !hi.is_finite()
            || lo.floor() != lo
            || hi.floor() != hi
            || lo.min_element() < 0.
            || size.min_element() <= 0.
            || self.parcel.area <= 0
            || f64::from(self.parcel.area) != f64::from(size.x) * f64::from(size.y) * 16.
        {
            return false;
        }
        let point = glam::vec2(cell.x as f32, cell.y as f32);
        point.cmpge(lo).all() && point.cmplt(hi).all()
    }

    fn overlaps(&self, other: &Self) -> bool {
        self.cell.region == other.cell.region
            && self.cell.columns == other.cell.columns
            && (self.covers(other.cell)
                || other.covers(self.cell)
                || self.parcel.bitmap.iter().zip(&other.parcel.bitmap).any(|(a, b)| a & b != 0))
    }

    fn pool(&self) -> PoolKey {
        pool_key(self.cell.region, &self.parcel)
    }
}

fn pool_key(region: RegionHandle, parcel: &ParcelInfo) -> PoolKey {
    (region, parcel.owner_id, if parcel.owner_id.is_nil() { parcel.local_id } else { 0 })
}

fn auto_return(parcel: &ParcelInfo, agent: Uuid, rez_group: Uuid) -> Option<u32> {
    (parcel.other_clean_time > 0 && parcel.owner_id != agent && (parcel.group_id.is_nil() || parcel.group_id != rez_group))
        .then_some(parcel.other_clean_time as u32)
}

fn parcel_allowance(parcel: &ParcelInfo, region_max: u32) -> u64 {
    let bonus = if parcel.prim_bonus.is_finite() && parcel.prim_bonus > 0. {
        f64::from(parcel.prim_bonus)
    } else {
        1.
    };
    let allowance = (f64::from(parcel.max_prims.max(0)) * bonus).round() as u64;
    if region_max == 0 {
        allowance
    } else {
        allowance.min(u64::from(region_max))
    }
}

#[derive(Debug)]
struct Pending {
    cell: Cell,
    sent: Instant,
}

#[derive(Debug, Default)]
pub(crate) struct DraftParcels {
    context: Option<(Uuid, RegionHandle, Uuid)>,
    reports: BTreeMap<ParcelKey, Report>,
    pending: BTreeMap<i32, Pending>,
    sequence: i32,
    last_send: Option<Instant>,
    next_update: Option<Instant>,
    under_land_group: bool,
    priority: Option<(HashSet<Uuid>, Instant)>,
    pub summary: DraftParcelSummary,
}

impl DraftParcels {
    pub(in crate::build) fn reset(&mut self, context: Option<(Uuid, RegionHandle, Uuid)>) {
        // Preserve the sequence across teleports/logins so a delayed packet
        // cannot satisfy a new request with the same local parcel id.
        let sequence = self.sequence;
        *self = Self {
            context,
            sequence,
            ..Default::default()
        };
    }

    fn report(&self, cell: Cell) -> Option<&Report> {
        self.reports.values().filter(|r| r.covers(cell)).max_by_key(|r| r.sampled)
    }

    fn request(&mut self, cells: &BTreeSet<Cell>, now: Instant) -> Option<BuildCmd> {
        self.pending
            .retain(|_, pending| now.saturating_duration_since(pending.sent) < REQUEST_TIMEOUT);
        if self.pending.len() >= MAX_PENDING
            || self
                .last_send
                .is_some_and(|last| now.saturating_duration_since(last) < REQUEST_INTERVAL)
        {
            return None;
        }
        // Missing parcels precede refreshes; otherwise renew the oldest report.
        // A pending report covers its known parcel, not just its request cell.
        let cell = cells
            .iter()
            .copied()
            .filter(|cell| {
                let report = self.report(*cell);
                report.is_none_or(|r| now.saturating_duration_since(r.sampled) >= REFRESH)
                    && !self
                        .pending
                        .values()
                        .any(|pending| pending.cell == *cell || report.is_some_and(|r| r.covers(pending.cell)))
            })
            .min_by_key(|cell| self.report(*cell).map(|r| r.sampled))?;
        self.sequence = FIRST_SEQUENCE + (self.sequence + 1 - FIRST_SEQUENCE).rem_euclid(END_SEQUENCE - FIRST_SEQUENCE);
        let sequence = self.sequence;
        self.last_send = Some(now);
        self.pending.insert(sequence, Pending { cell, sent: now });
        let (x, y) = (cell.x as f32 * 4., cell.y as f32 * 4.);
        Some(BuildCmd::ParcelRequest {
            handle: cell.region,
            sequence,
            west: x + 1.,
            south: y + 1.,
            east: x + 3.,
            north: y + 3.,
            snap: true,
        })
    }

    pub(in crate::build) fn reply(&mut self, handle: RegionHandle, sequence: i32, parcel: Arc<ParcelInfo>, now: Instant) {
        let Some(pending) = self.pending.get(&sequence) else { return };
        if pending.cell.region != handle {
            return;
        }
        let pending = self.pending.remove(&sequence).unwrap(); // Matching request was checked above.
        if now.saturating_duration_since(pending.sent) >= REQUEST_TIMEOUT
            || parcel.request_result != aurora_net::land::PARCEL_RESULT_SUCCESS
            || parcel.local_id < 0
            || parcel.sim_max_prims <= 0
            || parcel.sim_total_prims < 0
            || parcel.total_prims < 0
            || (!parcel.bitmap.is_empty() && !pending.cell.included(&parcel.bitmap))
        {
            return;
        }
        let key = (handle, parcel.local_id);
        if self.reports.get(&key).is_some_and(|old| old.sampled > pending.sent) {
            return;
        }
        let report = Report {
            cell: pending.cell,
            parcel,
            sampled: pending.sent,
        };
        if self
            .reports
            .values()
            .any(|old| old.sampled > report.sampled && old.overlaps(&report))
        {
            return;
        }
        // A join/subdivision must invalidate the old overlapping shape rather
        // than keep attributing unseen cells to an obsolete owner or pool.
        self.reports
            .retain(|other_key, other| *other_key == key || !other.overlaps(&report));
        if self.reports.len() >= MAX_REPORTS
            && !self.reports.contains_key(&key)
            && let Some(oldest) = self.reports.iter().min_by_key(|(_, r)| r.sampled).map(|(key, _)| *key)
        {
            self.reports.remove(&oldest);
        }
        self.reports.insert(key, report);
        self.next_update = None;
    }
}

impl BuildTool {
    pub(in crate::build) fn update_draft_parcels(&mut self, world: &World, settings: &BuildSettings, now: Instant) {
        let context = world.main_region.and_then(|handle| {
            self.draft_context_matches(world).then(|| {
                (
                    world.agent_id,
                    handle,
                    world
                        .regions
                        .get(&handle)
                        .and_then(|r| r.info.as_ref())
                        .map_or(Uuid::nil(), |i| i.region_id),
                )
            })
        });
        if self.draft_parcels.context != context {
            self.draft_parcels.reset(context);
        }
        if context.is_none() {
            return;
        }
        self.draft_parcels.under_land_group = settings.rez_under_land_group;
        if self.draft_parcels.next_update.is_some_and(|at| now < at) {
            return;
        }
        self.draft_parcels.next_update = Some(now + UPDATE_INTERVAL);
        if (!self.open || self.tool != Tool::ObjectPlacer) && !self.draft_publishing() {
            self.draft_parcels.summary = Default::default();
            return;
        }
        let cells: BTreeSet<_> = self
            .draft_book
            .iter()
            .flat_map(|book| book.entries())
            .filter(|e| e.status == DraftStatus::Local)
            .filter_map(|entry| {
                let origin = world.region_offset(world.main_region?)?;
                Cell::at(world, origin + Vec3::from_array(entry.position)).filter(|cell| Some(cell.region) == world.main_region)
            })
            .collect();
        let priority: BTreeSet<_> = self
            .draft_parcels
            .priority
            .as_ref()
            .filter(|(_, until)| now < *until)
            .into_iter()
            .flat_map(|(ids, _)| {
                self.draft_book
                    .iter()
                    .flat_map(|book| book.entries())
                    .filter(|entry| entry.status == DraftStatus::Local && ids.contains(&entry.id))
            })
            .filter_map(|entry| {
                let origin = world.region_offset(world.main_region?)?;
                Cell::at(world, origin + Vec3::from_array(entry.position)).filter(|cell| Some(cell.region) == world.main_region)
            })
            .collect();
        if let Some(command) = self
            .draft_parcels
            .request(&priority, now)
            .or_else(|| self.draft_parcels.request(&cells, now))
        {
            self.send(command);
        }
        self.draft_parcels.summary = self.draft_parcel_review_at(world, None, now);
    }

    pub(crate) fn draft_parcel_issue(&self, id: Uuid) -> Option<DraftParcelIssue> {
        self.draft_parcels.summary.issues.get(&id).copied()
    }

    /// The open confirmation renews this short lease each frame. Its exact
    /// scope gets requests before an unrelated large background draft.
    pub(in crate::build) fn prioritize_draft_parcels(&mut self, ids: &[Uuid]) {
        self.draft_parcels.priority = Some((ids.iter().copied().collect(), Instant::now() + Duration::from_secs(1)));
    }

    pub(in crate::build) fn draft_parcel_review(&self, world: &World, ids: Option<&[Uuid]>) -> DraftParcelSummary {
        self.draft_parcel_review_at(world, ids, Instant::now())
    }

    fn draft_parcel_review_at(&self, world: &World, ids: Option<&[Uuid]>, now: Instant) -> DraftParcelSummary {
        let mut result = DraftParcelSummary::default();
        let Some(book) = self.draft_book.as_ref() else {
            result.changed_scope = ids.is_some_and(|ids| !ids.is_empty());
            return result;
        };
        let scope: Option<HashSet<_>> = ids.map(|ids| ids.iter().copied().collect());
        let origin = world.main_region.and_then(|handle| world.region_offset(handle));
        let mut rows: BTreeMap<ParcelKey, DraftParcelRow> = BTreeMap::new();
        let mut pools: BTreeMap<PoolKey, DraftPoolRow> = BTreeMap::new();
        // A brush can put thousands of entries on a few cells and reuse the
        // same source/scale. Do each lookup once during this projection.
        let mut reports = HashMap::new();
        let mut costs = HashMap::new();
        for entry in book
            .entries()
            .iter()
            .filter(|entry| entry.status == DraftStatus::Local && scope.as_ref().is_none_or(|ids| ids.contains(&entry.id)))
        {
            result.count += 1;
            let scale = Vec3::from_array(entry.scale);
            let cost = *costs.entry((entry.item, entry.scale.map(f32::to_bits))).or_insert_with(|| {
                world
                    .inventory
                    .items
                    .get(&entry.item)
                    .and_then(|row| self.object_info.get(row))
                    .and_then(|info| info.quote(Vec3::from_array(info.authored_size) * scale))
                    .or_else(|| self.object_placer.saved_scale_estimate(world, entry.item, scale))
            });
            result.addition = result.addition.saturating_add(u64::from(cost.unwrap_or(0)));
            result.unknown += usize::from(cost.is_none());
            let cell = origin.and_then(|origin| Cell::at(world, origin + Vec3::from_array(entry.position)));
            if cell.is_none_or(|cell| Some(cell.region) != world.main_region) {
                result.outside_region += 1;
                result.issues.insert(entry.id, DraftParcelIssue::Error);
                continue;
            }
            let Some(report) = cell.and_then(|cell| *reports.entry(cell).or_insert_with(|| self.draft_parcels.report(cell))) else {
                result.unlocated += 1;
                result.issues.insert(entry.id, DraftParcelIssue::Pending);
                continue;
            };
            let parcel = &report.parcel;
            let key = (report.cell.region, parcel.local_id);
            let region_max = world.regions.get(&key.0).map_or(0, |region| region.max_tasks);
            let row = rows.entry(key).or_insert_with(|| {
                let rez_group =
                    if self.draft_parcels.under_land_group && !parcel.group_id.is_nil() && world.groups.is_member(&parcel.group_id) {
                        parcel.group_id
                    } else {
                        world.groups.active
                    };
                DraftParcelRow {
                    key,
                    name: if world.rlva.has("showloc") || parcel.name.is_empty() {
                        tr!("scene-parcels-unnamed", number = parcel.local_id)
                    } else {
                        parcel.name.clone()
                    },
                    pool: report.pool(),
                    entries: Vec::new(),
                    current: parcel.total_prims.max(0) as u64,
                    allowance: parcel_allowance(parcel, region_max),
                    addition: 0,
                    unknown: 0,
                    stale: now.saturating_duration_since(report.sampled) >= MAX_AGE,
                    denied: BuildRight::of(
                        Some(parcel),
                        &crate::world::land::AgentRights {
                            id: world.agent_id,
                            groups: &world.groups.groups,
                            god: world.god_level > 0,
                        },
                    ) == BuildRight::Denied,
                    auto_return: auto_return(parcel, world.agent_id, rez_group),
                    issue: None,
                }
            });
            row.entries.push(entry.id);
            row.addition = row.addition.saturating_add(u64::from(cost.unwrap_or(0)));
            row.unknown += usize::from(cost.is_none());
            let current = (crate::world::land::PrimUsage::of(parcel, region_max), report.sampled);
            let (mut usage, sampled) = self
                .draft_pool_usage(row.pool)
                .map_or(current, |observation| super::placer_surface::merge_pool_usage(current, observation));
            if region_max > 0 {
                usage.max = usage.max.min(i32::try_from(region_max).unwrap_or(i32::MAX));
            }
            let committed = self.draft_reserved_usage(row.pool, usage.used, sampled).max(0) as u64;
            let pool = pools.entry(row.pool).or_insert_with(|| DraftPoolRow {
                key: row.pool,
                parcels: 0,
                current: usage.used as u64,
                committed,
                maximum: usage.max as u64,
                addition: 0,
                unknown: 0,
                unresolved: self.unresolved_publications_in_pool(row.pool),
                sampled,
            });
            match sampled.cmp(&pool.sampled) {
                std::cmp::Ordering::Greater => {
                    pool.current = usage.used as u64;
                    pool.committed = committed;
                    pool.maximum = usage.max as u64;
                    pool.sampled = sampled;
                }
                std::cmp::Ordering::Equal => {
                    pool.current = pool.current.max(usage.used as u64);
                    pool.committed = pool.committed.max(committed);
                    pool.maximum = pool.maximum.min(usage.max as u64);
                }
                std::cmp::Ordering::Less => {}
            }
            pool.addition = pool.addition.saturating_add(u64::from(cost.unwrap_or(0)));
            pool.unknown += usize::from(cost.is_none());
        }
        result.changed_scope = scope.is_some_and(|scope| scope.len() != result.count);
        for row in rows.values_mut() {
            if let Some(pool) = pools.get_mut(&row.pool) {
                pool.parcels += 1;
                row.issue = if row.stale {
                    Some(DraftParcelIssue::Pending)
                } else if row.denied || pool.over() > 0 {
                    Some(DraftParcelIssue::Error)
                } else if row.unknown > 0 || row.auto_return.is_some() || pool.unresolved > 0 {
                    Some(DraftParcelIssue::Warning)
                } else {
                    None
                };
                if let Some(issue) = row.issue {
                    result.issues.extend(row.entries.iter().map(|id| (*id, issue)));
                }
            }
        }
        result.parcels = rows.into_values().collect();
        result.pools = pools.into_values().collect();
        result
    }

    pub(in crate::build) fn draft_parcel_preflight(&self, world: &World, ids: &[Uuid]) -> Result<(), String> {
        if self.draft_publishing() || !self.can_queue_local_entries(world) {
            return Err(tr!("scene-parcels-scope-changed").into());
        }
        self.draft_parcel_review(world, Some(ids)).preflight()
    }

    /// Every user-facing Make Live confirmation submits its captured scope
    /// intact. No automatic filtering of a blocked parcel or changed row.
    pub(in crate::build) fn publish_reviewed_local_entries(&mut self, world: &World, ids: &[Uuid]) -> Result<(), String> {
        self.draft_parcel_preflight(world, ids)?;
        self.publish_local_entries(world, ids);
        Ok(())
    }
}

#[cfg(test)]
mod tests;

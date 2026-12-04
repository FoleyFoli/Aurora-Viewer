// Original copyright notices of the code this file ports or follows, from the
// Second Life viewer and Firestorm sources (indra/):
//   newview/llaccountingcostmanager.cpp, newview/llaccountingcostmanager.h,
//   newview/llfloaterobjectweights.cpp, newview/llfloaterobjectweights.h,
//   newview/llfloatertools.cpp, newview/llfloatertools.h,
//   newview/llselectmgr.cpp, newview/llselectmgr.h,
//   newview/llviewerobjectlist.cpp, newview/llviewerobjectlist.h,
//   newview/llviewerparcelmgr.cpp, newview/llviewerparcelmgr.h,
//   newview/llviewerregion.cpp, newview/llviewerregion.h
//     Copyright (C) 2010-2013, Linden Research, Inc.
//     originally LGPL 2.1 only
// Firestorm's changes to these sources: Copyright (C) The Phoenix Firestorm
// Project, Inc. Translated to Rust and modified by the Aurora Viewer
// contributors from October 2026 on (dates in the Git history). LGPL 2.1 code
// is distributed here under GPL-3.0-or-later.
// See NOTICE.md.

//! Land impact and weights of the selection, and the parcel capacity, as
//! the build floater shows them (LLFloaterTools::refresh / updateLandImpacts,
//! LLFloaterObjectWeights, LLViewerObjectList::fetchObjectCosts /
//! fetchPhysicsFlags, LLAccountingCostManager; originally LGPL 2.1).
//!
//! - GetObjectCost {object_ids} → per object {linked_set_resource_cost...}
//! - ResourceCostSelected {selected_roots} → {selected: {physics, streaming, simulation}}
//! - GetObjectPhysicsData {object_ids} → per object physics shape and material
//! - ParcelPropertiesRequest at the first object → SimWideMaxPrims / TotalPrims

use super::BuildTool;
use super::edits::CapPurpose;
use crate::world::World;
use aurora_llsd::{Llsd, llsd_map};
use aurora_net::build::{BUILD_PARCEL_SEQ, BuildCmd};
use aurora_net::{ParcelInfo, RegionHandle};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// Costs are asked for again this long after the last answer while the
/// selection stays (edits change them; LL marks objects stale on updates).
const REFRESH: Duration = Duration::from_secs(4);

#[derive(Debug, Clone, Copy, Default)]
pub struct ObjectCost {
    /// linked_set_resource_cost: the land impact of the object's linkset.
    pub linked_set: f32,
}

/// ResourceCostSelected answer.
#[derive(Debug, Clone, Copy, Default)]
pub struct Weights {
    pub download: f32,
    pub physics: f32,
    pub server: f32,
}

#[derive(Debug, Default)]
pub struct Costs {
    pub objects: HashMap<Uuid, ObjectCost>,
    /// Selection weights; `None` while unknown, Err when the request failed.
    pub weights: Option<Result<Weights, String>>,
    /// Parcel under the first selected object (None: selection on several
    /// parcels, or not known yet).
    pub parcel: Option<(RegionHandle, Arc<ParcelInfo>)>,
    /// Roots the last requests were made for, and when.
    asked: Vec<Uuid>,
    asked_at: Option<Instant>,
    arrange_roots: Vec<Uuid>,
    arrange_asked_at: Option<Instant>,
    parcel_seq: i32,
    /// Roots the hover tips asked the cost of (once each).
    hover_asked: std::collections::HashSet<Uuid>,
}

impl Costs {
    /// Total and remaining capacity (updateLandImpacts): min(parcel's
    /// sim-wide max, region capacity) and that minus the sim-wide count.
    pub fn capacity(&self, world: &World) -> Option<(i32, i32)> {
        let (handle, p) = self.parcel.as_ref()?;
        // SimStats ObjectCapacity (LLViewerRegion::getMaxTasks), 0 until known
        let max_tasks = world.regions.get(handle).map(|r| r.max_tasks).unwrap_or(0);
        Some(capacity_of(p, max_tasks))
    }
}

impl Costs {
    /// Whether an object's cost is still to be asked for: true once each.
    pub fn ask_once(&mut self, root: Uuid) -> bool {
        !self.objects.contains_key(&root) && self.hover_asked.insert(root)
    }
}

impl BuildTool {
    /// GetObjectCost for several objects of a region.
    pub fn ask_costs(&mut self, handle: RegionHandle, ids: Vec<Uuid>) -> u64 {
        let body = llsd_map! { "object_ids" => Llsd::Array(ids.iter().map(|u| Llsd::from(*u)).collect()) };
        self.cap(handle, "GetObjectCost", false, body, CapPurpose::ObjectCost(ids))
    }

    /// Land impact of the selection: the linkset cost of each distinct root
    /// (LLSelectMgr::getSelectedLinksetCost, attachments excluded), or
    /// None while one is unknown.
    pub fn land_impact(&self, world: &World) -> Option<f32> {
        let mut total = 0.0;
        for r in self.roots(world) {
            let o = world.objects.get(r)?;
            if o.parent_id != 0 {
                continue;
            }
            total += self.costs.objects.get(&o.full_id)?.linked_set;
        }
        Some(total)
    }

    /// Scene Builder holds a separate world selection. Refresh its linkset
    /// costs in batches without fetching physics, weights or parcel data.
    pub(in crate::build) fn refresh_arrange_costs(&mut self, world: &World, now: Instant) {
        let roots = self.placement_group.roots();
        if roots.is_empty() || world.rlva_drops_picks() || world.rlva.has("showinv") {
            self.costs.arrange_roots.clear();
            return;
        }
        let delay = if self.costs.arrange_roots == roots {
            REFRESH
        } else {
            Duration::from_millis(250)
        };
        if self
            .costs
            .arrange_asked_at
            .is_some_and(|t| now.saturating_duration_since(t) < delay)
        {
            return;
        }
        self.costs.arrange_roots.clear();
        self.costs.arrange_roots.extend_from_slice(roots);
        self.costs.arrange_asked_at = Some(now);
        let mut regions: HashMap<RegionHandle, Vec<Uuid>> = HashMap::new();
        for id in roots {
            if let Some(root) = world.objects.index_of_uuid(id).and_then(|idx| world.objects.get(idx))
                && root.parent_id == 0
            {
                regions.entry(root.key.region).or_default().push(*id);
            }
        }
        for (region, ids) in regions {
            for batch in ids.chunks(128) {
                self.ask_costs(region, batch.to_vec());
            }
        }
    }

    /// Distinct draft placements (including each member of a selected line)
    /// count separately even when they reference the same inventory original.
    pub(in crate::build) fn arrange_selection_li(&self, world: &World, local: &[Uuid]) -> (u64, usize) {
        let mut total = 0.0_f64;
        let mut unknown = 0;
        for id in self.placement_group.roots() {
            if let Some(cost) = self
                .costs
                .objects
                .get(id)
                .map(|c| c.linked_set)
                .filter(|c| c.is_finite() && *c > 0.)
            {
                total += f64::from(cost);
            } else {
                unknown += 1;
            }
        }
        for id in local {
            let estimate = self.draft_book.as_ref().and_then(|book| book.entry(*id)).and_then(|e| {
                let scale = glam::Vec3::from(e.scale);
                let measured = world
                    .inventory
                    .items
                    .get(&e.item)
                    .and_then(|row| self.object_info.get(row))
                    .and_then(|info| info.measured_cost(glam::Vec3::from(info.authored_size) * scale));
                measured.map(f64::from).or_else(|| {
                    self.object_placer
                        .saved_scale_estimate(world, e.item, scale)
                        .or(e.estimated_li)
                        .map(f64::from)
                })
            });
            if let Some(cost) = estimate {
                total += cost;
            } else {
                unknown += 1;
            }
        }
        (total.round() as u64, unknown)
    }

    /// Land impact of a hovered object for the hover tips' card: known, or
    /// asked once with GetObjectCost (the Legacy Viewer's hover selection
    /// fetches it the same way, LLSelectMgr::getHoverObjects).
    pub fn hover_land_impact(&mut self, handle: RegionHandle, root: Uuid) -> Option<f32> {
        if let Some(c) = self.costs.objects.get(&root) {
            return Some(c.linked_set);
        }
        if self.costs.hover_asked.insert(root) {
            let body = llsd_map! { "object_ids" => Llsd::Array(vec![Llsd::from(root)]) };
            self.cap(handle, "GetObjectCost", false, body, CapPurpose::ObjectCost(vec![root]));
        }
        None
    }

    /// Ask for the costs, weights, physics data and parcel when the
    /// selection changed or the last answers are old.
    pub fn refresh_costs(&mut self, world: &World) {
        let roots: Vec<(Uuid, RegionHandle, glam::Vec3)> = self
            .roots(world)
            .into_iter()
            .filter_map(|r| {
                let o = world.objects.get(r)?;
                let pos = crate::scene::Scene::object_transform(world, r, Instant::now(), 0)?.0;
                Some((o.full_id, o.key.region, pos))
            })
            .collect();
        let ids: Vec<Uuid> = roots.iter().map(|r| r.0).collect();
        let changed = ids != self.costs.asked;
        let old = self.costs.asked_at.is_none_or(|t| t.elapsed() > REFRESH);
        if ids.is_empty() {
            if changed {
                self.costs.asked.clear();
                self.costs.weights = None;
                self.costs.parcel = None;
            }
            return;
        }
        if !changed && !old {
            return;
        }
        if changed {
            self.costs.weights = None;
            self.costs.parcel = None;
        }
        self.costs.asked = ids.clone();
        self.costs.asked_at = Some(Instant::now());
        // GetObjectCost per region
        let mut by_region: HashMap<RegionHandle, Vec<Uuid>> = HashMap::new();
        for (id, h, _) in &roots {
            by_region.entry(*h).or_default().push(*id);
        }
        for (h, list) in &by_region {
            let body = llsd_map! { "object_ids" => Llsd::Array(list.iter().map(|u| Llsd::from(*u)).collect()) };
            self.cap(*h, "GetObjectCost", false, body, CapPurpose::ObjectCost(list.clone()));
        }
        // the weights come from the region of the first root
        let (_, first_region, first_pos) = roots[0];
        let body = llsd_map! { "selected_roots" => Llsd::Array(ids.iter().map(|u| Llsd::from(*u)).collect()) };
        self.cap(first_region, "ResourceCostSelected", false, body, CapPurpose::SelectionCost);
        // physics values of every selected prim (Features tab)
        let prims: Vec<(Uuid, RegionHandle)> = self
            .sel_prims(world)
            .into_iter()
            .filter_map(|i| world.objects.get(i).map(|o| (o.full_id, o.key.region)))
            .collect();
        let mut by_region: HashMap<RegionHandle, Vec<Uuid>> = HashMap::new();
        for (id, h) in prims {
            by_region.entry(h).or_default().push(id);
        }
        for (h, list) in by_region {
            let body = llsd_map! { "object_ids" => Llsd::Array(list.iter().map(|u| Llsd::from(*u)).collect()) };
            self.cap(h, "GetObjectPhysicsData", false, body, CapPurpose::PhysicsData(list));
        }
        // the parcel under the first object, unless the selection spans
        // several regions (LLCrossParcelFunctor, coarse version)
        if by_region_count(&roots) == 1
            && !self.attachment_selected(world)
            && let Some(off) = world.region_offset(first_region)
        {
            let l = first_pos - off;
            self.costs.parcel_seq = BUILD_PARCEL_SEQ + (self.costs.parcel_seq + 1 - BUILD_PARCEL_SEQ).rem_euclid(1000);
            // LLViewerParcelMgr::selectParcelAt: one 4 m cell, snapped to the parcel
            let (x, y) = ((l.x / 4.0).floor() * 4.0, (l.y / 4.0).floor() * 4.0);
            self.send(BuildCmd::ParcelRequest {
                handle: first_region,
                sequence: self.costs.parcel_seq,
                snap: true,
                west: x + 1.0,
                south: y + 1.0,
                east: x + 3.0,
                north: y + 3.0,
            });
        }
    }

    /// A capability answer (NetEvent::CapReply).
    pub fn on_cap_reply(&mut self, world: &mut World, tag: u64, result: Result<Llsd, String>) {
        let Some(purpose) = self.caps.remove(&tag) else { return };
        match purpose {
            CapPurpose::ObjectCost(ids) => {
                let Ok(v) = result else { return };
                for id in ids {
                    if !self.object_placer.accepts_cost_reply(id, tag)
                        || !self.draft_accepts_cost(id, tag)
                        || !self.prepare_accepts_cost(id, tag)
                    {
                        continue;
                    }
                    let c = &v[id.to_string().as_str()];
                    if c.is_undef() {
                        continue;
                    }
                    self.costs.objects.insert(
                        id,
                        ObjectCost {
                            linked_set: c["linked_set_resource_cost"].as_f32(),
                        },
                    );
                }
                if self.costs.objects.len() > 4096 {
                    self.costs.objects.clear();
                }
            }
            CapPurpose::AreaSearchCost => {}
            CapPurpose::SelectionCost => {
                self.costs.weights = Some(result.map(|v| {
                    let s = &v["selected"];
                    Weights {
                        download: s["streaming"].as_f32(),
                        physics: s["physics"].as_f32(),
                        server: s["simulation"].as_f32(),
                    }
                }));
            }
            CapPurpose::PhysicsData(ids) => {
                let Ok(v) = result else { return };
                let mut received = 0;
                for id in &ids {
                    let d = &v[id.to_string().as_str()];
                    if !d.has("PhysicsShapeType") || !(0..=2).contains(&d["PhysicsShapeType"].as_i32()) {
                        continue;
                    }
                    if let Some(o) = world.objects.index_of_uuid(id).and_then(|i| world.objects.get(i)) {
                        // LLViewerObjectList::fetchPhisicsFlagsCoro: material
                        // values are optional. A shape-only reply must retain
                        // the existing material, not turn missing fields into zero.
                        let params = self.physics.entry(o.key.local_id).or_default();
                        params.shape_type = d["PhysicsShapeType"].as_i32() as u8;
                        if d.has("Density") {
                            params.density = d["Density"].as_f32();
                            params.friction = d["Friction"].as_f32();
                            params.restitution = d["Restitution"].as_f32();
                            params.gravity_multiplier = d["GravityMultiplier"].as_f32();
                            self.physics_materials_known.insert(o.key.local_id);
                        }
                        received += 1;
                    }
                }
                if received == ids.len()
                    && let Some(job) = self.replacement.job.as_mut()
                    && job.physics_request == Some(tag)
                {
                    job.physics_request = None;
                }
            }
            CapPurpose::CreateTaskItem(object) => self.on_task_item_created(object, result),
            other => self.on_media_reply(world, other, result),
        }
    }

    /// ParcelProperties answering our request (NetEvent::SelectedParcel).
    pub fn on_selected_parcel(&mut self, handle: RegionHandle, sequence: i32, parcel: Arc<ParcelInfo>) {
        if super::draft_parcels::owns_sequence(sequence) {
            self.draft_parcels.reply(handle, sequence, parcel, Instant::now());
        } else if sequence >= super::placer_surface::PLACER_PARCEL_SEQ {
            self.object_placer.parcel.reply(handle, sequence, parcel, Instant::now());
        } else if sequence == self.costs.parcel_seq {
            self.costs.parcel = Some((handle, parcel));
        } else {
            self.land.on_selected_parcel(handle, sequence, parcel);
        }
    }

    /// Forget the costs of objects that changed (link, unlink, shape).
    pub fn costs_stale(&mut self) {
        self.costs.asked_at = None;
    }
}

/// min(sim-wide max, region capacity) and that minus the sim-wide count.
fn capacity_of(p: &ParcelInfo, max_tasks: u32) -> (i32, i32) {
    let mut total = p.sim_max_prims;
    if max_tasks > 0 {
        total = total.min(max_tasks as i32);
    }
    (total, total - p.sim_total_prims)
}

fn by_region_count(roots: &[(Uuid, RegionHandle, glam::Vec3)]) -> usize {
    let mut v: Vec<RegionHandle> = roots.iter().map(|r| r.1).collect();
    v.sort_unstable();
    v.dedup();
    v.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capacity_is_min_of_parcel_and_region() {
        let p = ParcelInfo {
            sim_max_prims: 15000,
            sim_total_prims: 49,
            ..Default::default()
        };
        assert_eq!(capacity_of(&p, 0), (15000, 14951));
        assert_eq!(capacity_of(&p, 7031), (7031, 6982));
    }
}

#[cfg(test)]
mod arrange_tests {
    use super::*;
    use crate::build::local_draft::DraftEntry;
    use crate::ui::context::flags::{OBJECT_MOVE, OBJECT_YOU_OWNER};

    #[test]
    fn scene_builder_selection_li_batches_live_roots_and_combines_world_and_draft_costs() {
        let (mut world, _, a, b) = crate::scene::picking::tests::scene_with_two_objects();
        let mut tool = BuildTool::default();
        tool.use_memory_draft(&world);
        for (idx, extend) in [(a, false), (b, true)] {
            world.objects.get_mut(idx).unwrap().update_flags = OBJECT_YOU_OWNER | OBJECT_MOVE;
            assert!(tool.placement_group.select(&world, Some(idx), extend));
        }
        let entry = DraftEntry::new(Uuid::new_v4(), [0.; 3], [0., 0., 0., 1.], [1.; 3], Some(3));
        let local = [entry.id];
        tool.draft_book.as_mut().unwrap().add(vec![entry]).unwrap();
        assert_eq!(tool.arrange_selection_li(&world, &local), (3, 2));

        let now = Instant::now();
        tool.refresh_arrange_costs(&world, now);
        tool.refresh_arrange_costs(&world, now + Duration::from_millis(30));
        let requests = tool
            .out
            .iter()
            .filter(|cmd| matches!(cmd, aurora_net::NetCommand::Build(BuildCmd::Cap { cap, .. }) if cap == "GetObjectCost"));
        assert_eq!(requests.count(), 1);
        for idx in [a, b] {
            let id = world.objects.get(idx).unwrap().full_id;
            tool.costs.objects.insert(id, ObjectCost { linked_set: 1.4 });
        }
        assert_eq!(tool.arrange_selection_li(&world, &local), (6, 0));
        assert_eq!(tool.arrange_selection_li(&world, &[]), (3, 0));
    }
}

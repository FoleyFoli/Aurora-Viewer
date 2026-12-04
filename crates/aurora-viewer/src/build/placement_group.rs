// Original copyright notices of the code this file ports or follows, from the
// Second Life viewer and Firestorm sources (indra/):
//   newview/llselectmgr.cpp
//     Copyright (C) 2010, Linden Research, Inc.
//     originally LGPL 2.1 only
// Firestorm's changes to these sources: Copyright (C) The Phoenix Firestorm
// Project, Inc. Translated to Rust and modified by the Aurora Viewer
// contributors from October 2026 on (dates in the Git history). LGPL 2.1 code
// is distributed here under GPL-3.0-or-later.
// See NOTICE.md.

//! Place existing world linksets using local drawing poses. Only Apply sends
//! MultipleObjectUpdate (LLSelectMgr::sendMultipleUpdate, indra/newview/llselectmgr.cpp).
use super::placer_surface::{GroupSurfaces, SurfaceHit, SurfaceMode};
use super::{BuildTool, EditMode, can_transform, family, root_of, selectable};
use crate::scene::Scene;
use crate::ui::context::flags::OBJECT_YOU_OWNER;
use crate::world::{World, objects::ObjKey};
use aurora_net::build::{BuildCmd, TransformUpdate};
use glam::{Mat4, Quat, Vec3};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    time::{Duration, Instant},
};
use uuid::Uuid;

#[path = "placement_group_bounds.rs"]
mod bounds;

pub(crate) type GroupSnapshot = (Uuid, ObjKey, Vec3, Quat, Vec3);
type DrawPose = (usize, Uuid, Mat4);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GroupIssue {
    Selection,
    Permission,
    Changed,
    AwaitingEcho,
    Surface,
    Parcel,
    Scale,
    Region,
}

#[derive(Clone)]
struct Piece {
    index: usize,
    id: Uuid,
    key: ObjKey,
    parent: u32,
    local: Vec3,
    local_rot: Quat,
    size: Vec3,
    // Rest transform in the frame of this root, in metres.
    rel: Vec3,
    rel_rot: Quat,
}

struct Root {
    path_target: Option<Vec3>,
    path_turn: Option<Quat>,
    pieces: Vec<Piece>,
    position: Vec3,
    rotation: Quat,
    foot: f32,
    support: Option<SurfaceHit>,
}

impl Root {
    fn capture(world: &World, idx: usize) -> Option<Self> {
        // Editing must begin at the latest simulator pose even while the
        // renderer is still interpolating the echo of a previous gesture.
        let root = world.objects.get(idx)?;
        let position = root.position + world.region_offset(root.key.region)?;
        let rotation = root.rotation.normalize();
        let mut pieces: Vec<Piece> = Vec::new();
        for i in family(world, idx) {
            let o = world.objects.get(i)?;
            if o.full_id.is_nil()
                || !o.position.is_finite()
                || !o.rotation.is_normalized()
                || !o.scale.is_finite()
                || o.scale.min_element() <= 0.
            {
                return None;
            }
            let (rel, rel_rot) = if i == idx {
                (Vec3::ZERO, Quat::IDENTITY)
            } else if o.parent_id == root.key.local_id {
                (o.position, o.rotation)
            } else {
                // family traverses parents before children.
                let parent = pieces.iter().find(|p| p.key.local_id == o.parent_id)?;
                (parent.rel + parent.rel_rot * o.position, (parent.rel_rot * o.rotation).normalize())
            };
            pieces.push(Piece {
                index: i,
                id: o.full_id,
                key: o.key,
                parent: o.parent_id,
                local: o.position,
                local_rot: o.rotation,
                size: o.scale,
                rel,
                rel_rot,
            });
        }
        let foot = lowest(&pieces, rotation, Vec3::Z);
        Some(Self {
            path_target: None,
            path_turn: None,
            pieces,
            position,
            rotation,
            foot,
            support: None,
        })
    }
}

// Signed distance from the root centre to the lowest linkset bounding corner
// in the contact plane. Child offsets and sizes are part of the same scale.
fn lowest(pieces: &[Piece], rot: Quat, normal: Vec3) -> f32 {
    pieces
        .iter()
        .map(|p| {
            let local_normal = (rot * p.rel_rot).inverse() * normal;
            normal.dot(rot * p.rel) - local_normal.abs().dot(p.size) * 0.5
        })
        .fold(f32::INFINITY, f32::min)
}

struct Drag {
    roots: Vec<Root>,
    excluded: HashSet<usize>,
    pivot: Vec3,
    // A click on the side of a tall object can project several metres away
    // on the floor. Measure pointer displacement on the floor from the start.
    first_hit: Option<Vec3>,
    resuming: bool,
    free_plane_z: f32,
    attach: bool,
    delta: Vec3,
    contact: Option<Vec3>,
    mode: Option<SurfaceMode>,
    valid: bool,
    align: bool,
    next_poses: Vec<DrawPose>,
    next_result: Vec<GroupSnapshot>,
    applied: [f32; 3],
    result: Vec<GroupSnapshot>,
    poses: Vec<DrawPose>,
}

// A second gesture must capture the acknowledged pose. A linked resize can
// arrive in several updates, with the root arriving before its children.
const ECHO_TIMEOUT: Duration = Duration::from_secs(2);
struct PendingEcho {
    until: Instant,
    pieces: Vec<(usize, Uuid, TransformUpdate)>,
}

impl PendingEcho {
    fn waiting(&self, world: &World, now: Instant) -> bool {
        now < self.until
            && self.pieces.iter().any(|(index, id, target)| {
                world.objects.get(*index).is_some_and(|o| {
                    o.full_id == *id
                        && (target.position.is_some_and(|p| !o.position.abs_diff_eq(p, 0.001))
                            || target.rotation.is_some_and(|r| o.rotation.angle_between(r).abs() > 0.001)
                            || target.scale.is_some_and(|s| !o.scale.abs_diff_eq(s, 0.001)))
                })
            })
    }
}

pub(crate) struct PlacementGroup {
    pub(crate) enabled: bool,
    pub(crate) shared: bool,
    pub(crate) offset: f32,
    pub(crate) rotation: f32,
    pub(crate) scale: f32,
    pub(crate) issue: Option<GroupIssue>,
    revision: u64,
    selected: Vec<Uuid>,
    pending: HashMap<Uuid, PendingEcho>,
    drag: Option<Drag>,
    surfaces: GroupSurfaces,
}

impl Default for PlacementGroup {
    fn default() -> Self {
        Self {
            enabled: false,
            shared: false,
            offset: 0.,
            rotation: 0.,
            scale: 1.,
            issue: None,
            revision: 0,
            selected: Vec::new(),
            pending: HashMap::new(),
            drag: None,
            surfaces: GroupSurfaces::default(),
        }
    }
}

pub(super) fn editable(world: &World, idx: usize, shared: bool, stretch: bool) -> bool {
    let Some(o) = world.objects.get(idx) else { return false };
    o.parent_id == 0
        && !o.is_avatar()
        && !o.is_client_preview()
        && !o.full_id.is_nil()
        && (shared || o.update_flags & OBJECT_YOU_OWNER != 0)
        && selectable(world, idx)
        && can_transform(world, idx, false, if stretch { EditMode::Stretch } else { EditMode::Move })
}

fn same_parcel(world: &World, key: ObjKey, from: Vec3, to: Vec3) -> bool {
    if !from.is_finite() || !to.is_finite() {
        return false;
    }
    if (from.truncate() / 4.).floor() == (to.truncate() / 4.).floor() {
        return true;
    }
    let parcel = world
        .known_parcel_at(key.region, from, None)
        .or_else(|| world.seen_parcel_at(key.region, from));
    let other = world
        .known_parcel_at(key.region, to, parcel)
        .or_else(|| world.seen_parcel_at(key.region, to));
    parcel
        .zip(other)
        .is_some_and(|(a, b)| a.local_id > 0 && a.local_id == b.local_id && a.owner_id == b.owner_id)
}

fn known_full(world: &World, key: ObjKey, position: Vec3) -> bool {
    world
        .known_parcel_at(key.region, position, None)
        .or_else(|| world.seen_parcel_at(key.region, position))
        .is_some_and(|p| p.sim_max_prims > 0 && p.sim_total_prims >= p.sim_max_prims)
}

/// Uniform group history stores the actual target root dimensions. A shrink
/// remains available on a full parcel; a known-full parcel cannot grow a root.
pub(super) fn history_size_allowed(world: &World, idx: usize, target: Option<Vec3>) -> bool {
    let Some(target) = target else { return true };
    let Some(o) = world.objects.get(idx) else { return false };
    let ratio = target / o.scale;
    let limits = world.prim_limits();
    let growing = ratio.max_element() > 1.00001;
    ratio.is_finite()
        && ratio.min_element() > 0.
        && (!growing || !known_full(world, o.key, o.position))
        && family(world, idx)
            .into_iter()
            .all(|i| world.objects.get(i).is_some_and(|child| within_limits(child.scale * ratio, limits)))
}

pub(super) fn history_target_allowed(world: &World, root: usize, destination: Option<Vec3>, size: Option<Vec3>, shared: bool) -> bool {
    if !editable(world, root, shared, size.is_some()) {
        return false;
    }
    let Some(o) = world.objects.get(root) else { return false };
    let target = destination.unwrap_or(o.position);
    if target == o.position && size.is_none() {
        return true;
    }
    let Some(origin) = world.region_offset(o.key.region) else {
        return false;
    };
    let at = target + origin;
    BuildTool::region_at(world, at).is_some_and(|(handle, _)| handle == o.key.region)
        && same_parcel(world, o.key, o.position, target)
        && at.z <= bounds::MAX_Z + 0.0001
        && at.z >= bounds::minimum_z(world, at, size.unwrap_or(o.scale)) - 0.0001
}

impl PlacementGroup {
    pub(crate) fn visual_revision(&self) -> u64 {
        self.revision
    }
    pub(crate) fn count(&self) -> usize {
        self.selected.len()
    }
    pub(crate) fn roots(&self) -> &[Uuid] {
        &self.selected
    }
    pub(crate) fn active(&self) -> bool {
        self.drag.is_some()
    }
    pub(crate) fn poses(&self) -> &[DrawPose] {
        self.drag.as_ref().map_or(&[], |d| &d.poses)
    }
    pub(crate) fn target_snapshot(&self) -> &[GroupSnapshot] {
        self.drag.as_ref().map_or(&[], |d| &d.result)
    }
    pub(crate) fn contact(&self) -> Option<Vec3> {
        self.drag.as_ref()?.contact
    }
    pub(crate) fn contains(&self, world: &World, idx: usize) -> bool {
        world
            .objects
            .get(root_of(world, idx))
            .is_some_and(|o| self.selected.contains(&o.full_id))
    }
    pub(crate) fn can_scale(&self, world: &World) -> bool {
        !self.selected.is_empty()
            && self.selected.iter().all(|id| {
                world
                    .objects
                    .index_of_uuid(id)
                    .is_some_and(|i| editable(world, i, self.shared, true))
            })
    }
    pub(crate) fn select(&mut self, world: &World, pick: Option<usize>, additive: bool) -> bool {
        self.cancel();
        let Some(i) = pick.map(|i| root_of(world, i)) else {
            if !additive {
                self.selected.clear()
            }
            return false;
        };
        if !editable(world, i, self.shared, false) {
            self.issue = Some(GroupIssue::Permission);
            return false;
        }
        let Some(o) = world.objects.get(i) else { return false };
        if additive && let Some(slot) = self.selected.iter().position(|id| *id == o.full_id) {
            self.selected.remove(slot);
            return true;
        }
        if !additive {
            self.selected.clear()
        }
        self.selected.push(o.full_id);
        true
    }
    pub(crate) fn prune(&mut self, world: &World) {
        let len = self.selected.len();
        self.selected.retain(|id| {
            world
                .objects
                .index_of_uuid(id)
                .is_some_and(|i| editable(world, i, self.shared, false))
        });
        if self.selected.len() != len {
            self.cancel();
            self.issue = Some(GroupIssue::Changed)
        }
    }
    pub(crate) fn set_shared(&mut self, world: &World, shared: bool) {
        if self.shared != shared {
            self.cancel();
            self.shared = shared;
            self.prune(world)
        }
    }
    pub(crate) fn clear(&mut self) {
        self.cancel();
        self.selected.clear()
    }
    pub(crate) fn cancel(&mut self) {
        if self.drag.as_ref().is_some_and(|d| !d.poses.is_empty()) {
            self.revision = self.revision.wrapping_add(1);
        }
        self.drag = None;
        self.offset = 0.;
        self.rotation = 0.;
        self.scale = 1.;
        self.issue = None
    }
    pub(super) fn set_staged_roots(&mut self, roots: super::placer_surface::StagedRoots) {
        self.surfaces.sample_roots = roots;
    }

    pub(crate) fn attach_to_cursor(&mut self) {
        if let Some(d) = self.drag.as_mut() {
            d.attach = true;
            d.resuming = false;
            d.first_hit = None;
            d.valid = false;
        }
    }
    pub(crate) fn align(&mut self) {
        if let Some(d) = self.drag.as_mut() {
            d.align = true;
            d.valid = false;
        }
    }
    pub(crate) fn randomize_rotation(&mut self) {
        self.rotation = (Uuid::new_v4().as_u128() % 36_000) as f32 / 100.;
    }
    pub(crate) fn randomize_scale(&mut self, min: u16, max: u16) {
        let lo = min.min(max).max(1);
        let hi = min.max(max).max(lo);
        self.scale = (u32::from(lo) + (Uuid::new_v4().as_u128() % u128::from(u32::from(hi) - u32::from(lo) + 1)) as u32) as f32 / 100.;
    }
    pub(super) fn distribute_along_line(
        &mut self,
        world: &World,
        scene: &Scene,
        contacts: &[Vec3],
        mode: Option<SurfaceMode>,
        follow: bool,
        along: bool,
    ) -> bool {
        if contacts.len() != self.selected.len() || !self.begin(world, Instant::now()) {
            return false;
        }
        let Some(d) = self.drag.as_mut() else { return false };
        d.align = true;
        d.delta = Vec3::ZERO;
        for (i, r) in d.roots.iter_mut().enumerate() {
            r.path_target = Some(contacts[i] - Vec3::Z * r.foot);
            let tangent = contacts[(i + 1).min(contacts.len() - 1)] - contacts[i.saturating_sub(1)];
            let forward = r.rotation * Vec3::X;
            r.path_turn = (along && tangent.truncate().length_squared() > 0.00001 && forward.truncate().length_squared() > 0.00001)
                .then(|| Quat::from_rotation_z(tangent.y.atan2(tangent.x) - forward.y.atan2(forward.x)));
        }
        self.update_in_place(world, scene, mode, follow, Instant::now())
    }

    pub(crate) fn snapshot(&self, world: &World) -> Vec<GroupSnapshot> {
        let mut v = Vec::new();
        for id in &self.selected {
            if let Some(i) = world.objects.index_of_uuid(id) {
                for i in family(world, i) {
                    if let Some(o) = world.objects.get(i) {
                        v.push((o.full_id, o.key, o.position, o.rotation, o.scale))
                    }
                }
            }
        }
        v
    }
    pub(crate) fn begin(&mut self, world: &World, now: Instant) -> bool {
        self.start(world, now, None)
    }
    pub(crate) fn begin_at(&mut self, world: &World, now: Instant, picked: Vec3) -> bool {
        if let Some(d) = &mut self.drag {
            // A panel preview may already carry an XY translation. Rebase
            // pointer displacement at this press, retaining the preview pose.
            d.attach = false;
            d.resuming = true;
            d.free_plane_z = picked.z;
            return true;
        }
        self.start(world, now, Some(picked))
    }
    fn start(&mut self, world: &World, now: Instant, hit: Option<Vec3>) -> bool {
        if self.drag.is_some() {
            return true;
        }
        if self.selected.is_empty() {
            self.issue = Some(GroupIssue::Selection);
            return false;
        }
        self.pending.retain(|_, e| now < e.until);
        for id in &self.selected {
            if self.pending.get(id).is_some_and(|e| e.waiting(world, now)) {
                self.issue = Some(GroupIssue::AwaitingEcho);
                return false;
            }
            self.pending.remove(id);
        }
        let mut roots = Vec::with_capacity(self.selected.len());
        let mut excluded = HashSet::new();
        let mut pivot = Vec3::ZERO;
        for id in &self.selected {
            let Some(i) = world.objects.index_of_uuid(id) else {
                self.issue = Some(GroupIssue::Changed);
                return false;
            };
            if !editable(world, i, self.shared, false) {
                self.issue = Some(GroupIssue::Permission);
                return false;
            }
            let Some(r) = Root::capture(world, i) else {
                self.issue = Some(GroupIssue::Changed);
                return false;
            };
            excluded.extend(r.pieces.iter().map(|p| p.index));
            pivot += r.position;
            roots.push(r);
        }
        pivot /= roots.len() as f32;
        self.drag = Some(Drag {
            roots,
            excluded,
            pivot,
            first_hit: None,
            resuming: false,
            free_plane_z: hit.map_or(pivot.z, |p| p.z),
            attach: false,
            delta: Vec3::ZERO,
            contact: hit,
            mode: None,
            valid: false,
            align: false,
            next_poses: Vec::new(),
            next_result: Vec::new(),
            applied: [0., 0., 1.],
            result: Vec::new(),
            poses: Vec::new(),
        });
        self.issue = None;
        true
    }

    pub(crate) fn update(
        &mut self,
        world: &World,
        scene: &Scene,
        ray: (Vec3, Vec3),
        far: f32,
        mode: impl Into<Option<SurfaceMode>>,
        follow: bool,
        now: Instant,
    ) -> bool {
        let Some(d) = &mut self.drag else { return false };
        let mode = mode.into();
        let point = if let Some(mode) = mode {
            self.surfaces
                .aim(world, scene, ray, far, mode, &d.excluded)
                .map(|hit| hit.point)
                .or_else(|| {
                    // Going past the last known region can remove the ground from
                    // the ray. Continue against the last hit plane only outside
                    // known regions, so the formation can reach the actual edge.
                    let p = bounds::at_height(ray, d.first_hit?.z, far)?;
                    BuildTool::region_at(world, p).is_none().then_some(p)
                })
        } else {
            bounds::at_height(ray, d.free_plane_z, far)
        };
        let Some(point) = point else {
            d.valid = false;
            self.issue = Some(GroupIssue::Surface);
            return false;
        };
        if std::mem::take(&mut d.resuming) {
            d.first_hit = Some(point - d.delta);
        } else if d.attach && d.first_hit.is_none() {
            let base = if let Some(mode) = mode {
                let foot = d.pivot + Vec3::Z * (d.roots.iter().map(|r| r.foot).sum::<f32>() / d.roots.len() as f32);
                self.surfaces.below(world, scene, foot, mode, &d.excluded).map_or(foot, |s| s.point)
            } else {
                d.pivot
            };
            d.first_hit = Some(base);
        }
        d.delta = point - *d.first_hit.get_or_insert(point);
        d.contact = Some(point);
        self.update_in_place(world, scene, mode, follow, now)
    }
    pub(crate) fn update_in_place(
        &mut self,
        world: &World,
        scene: &Scene,
        mode: impl Into<Option<SurfaceMode>>,
        follow: bool,
        _now: Instant,
    ) -> bool {
        let Some(d) = &mut self.drag else { return false };
        d.valid = false;
        let settings = [self.offset, self.rotation, self.scale];
        match d.solve(world, scene, &mut self.surfaces, mode.into(), follow, settings, self.shared) {
            Ok(()) => {
                self.revision = self.revision.wrapping_add(1);
                self.issue = None;
                d.valid = true;
                d.applied = settings;
                true
            }
            Err(e) => {
                self.issue = Some(e);
                false
            }
        }
    }
    /// Register only changed roots. Reading local simulator state on the next
    /// attempted edit also covers Undo/Redo without polling or network traffic.
    pub(super) fn expect_echo(&mut self, world: &World, commands: &[BuildCmd], now: Instant) {
        self.pending.retain(|_, e| now < e.until);
        for cmd in commands {
            let BuildCmd::Transform { handle, updates } = cmd else { continue };
            for t in updates {
                let key = ObjKey {
                    region: *handle,
                    local_id: t.local_id,
                };
                let Some(index) = world.objects.index_of(&key) else { continue };
                let Some(o) = world.objects.get(index) else { continue };
                let mut pieces = vec![(index, o.full_id, *t)];
                if let Some(size) = t.scale
                    && t.uniform
                    && t.linked
                {
                    let ratio = size.x / o.scale.x;
                    for child in family(world, index).into_iter().skip(1) {
                        if let Some(c) = world.objects.get(child) {
                            pieces.push((
                                child,
                                c.full_id,
                                TransformUpdate {
                                    local_id: c.key.local_id,
                                    position: Some(c.position * ratio),
                                    rotation: None,
                                    scale: Some(c.scale * ratio),
                                    linked: false,
                                    uniform: false,
                                },
                            ));
                        }
                    }
                }
                self.pending.insert(
                    o.full_id,
                    PendingEcho {
                        until: now + ECHO_TIMEOUT,
                        pieces,
                    },
                );
            }
        }
    }
    pub(crate) fn commit_result(&mut self, world: &World) -> Result<Vec<BuildCmd>, GroupIssue> {
        let result = self.drag.as_ref().ok_or(GroupIssue::Selection).and_then(|d| {
            if !d.valid || d.applied != [self.offset, self.rotation, self.scale] {
                return Err(self.issue.unwrap_or(GroupIssue::Surface));
            }
            d.commands(world, self.shared)
        });
        match result {
            Ok(commands) => {
                self.expect_echo(world, &commands, Instant::now());
                self.cancel();
                Ok(commands)
            }
            Err(e) => {
                self.issue = Some(e);
                Err(e)
            }
        }
    }
}

fn near_rotation(a: Quat, b: Quat) -> bool {
    a.dot(b).abs() > 1. - 1e-7
}
fn within_limits(size: Vec3, limits: super::PrimLimits) -> bool {
    size.is_finite() && size.min_element() >= limits.min - 1e-5 && size.max_element() <= limits.max + 1e-5
}

impl Drag {
    #[allow(clippy::too_many_arguments)]
    fn solve(
        &mut self,
        world: &World,
        scene: &Scene,
        surfaces: &mut GroupSurfaces,
        mode: Option<SurfaceMode>,
        follow: bool,
        settings: [f32; 3],
        shared: bool,
    ) -> Result<(), GroupIssue> {
        let [offset, degrees, scale] = settings;
        if !scale.is_finite() || scale <= 0. || !degrees.is_finite() || !offset.is_finite() {
            return Err(GroupIssue::Scale);
        }
        if self.mode != mode {
            for r in &mut self.roots {
                r.support = None
            }
            self.mode = mode
        }
        let yaw = Quat::from_rotation_z(degrees.to_radians());
        let limits = world.prim_limits();
        self.next_poses.clear();
        self.next_result.clear();
        let neutral = self.roots.iter().all(|r| r.path_target.is_none())
            && (!self.align || mode.is_none())
            && self.delta.length_squared() < 1e-10
            && settings == [0., 0., 1.];
        let pivot = self.pivot;
        let base = |r: &Root| {
            if let Some(point) = r.path_target {
                return point;
            }
            if degrees == 0. && scale == 1. {
                r.position
            } else {
                pivot + yaw * ((r.position - pivot) * scale)
            }
        };
        let mut horizontal = bounds::Horizontal::default();
        if !neutral {
            for r in &self.roots {
                horizontal.include(world, r.pieces[0].key.region, base(r))?;
            }
        }
        let translation = horizontal.translation(self.delta)?;
        let mut vertical = bounds::Interval::default();
        for r in &mut self.roots {
            let p = &r.pieces[0];
            if !editable(world, p.index, shared, scale != 1.) {
                return Err(if scale != 1. { GroupIssue::Scale } else { GroupIssue::Permission });
            }
            if world.objects.get(p.index).is_none_or(|o| o.full_id != p.id) {
                return Err(GroupIssue::Changed);
            }
            let centre = translation.apply(base(r));
            let yaw = r.path_turn.map_or(yaw, |turn| yaw * turn);
            let (pos, orient) = if neutral {
                (r.position, r.rotation)
            } else if let Some(mode) = mode {
                let original_foot = r.position + Vec3::Z * r.foot;
                let src = match r.support {
                    Some(s) => s,
                    None => {
                        let s = surfaces
                            .below(world, scene, original_foot, mode, &self.excluded)
                            .ok_or(GroupIssue::Surface)?;
                        r.support = Some(s);
                        s
                    }
                };
                let foot = Vec3::new(
                    centre.x,
                    centre.y,
                    r.path_target.map_or(src.point.z + self.delta.z, |point| point.z + r.foot),
                );
                let dst = if foot.abs_diff_eq(src.point, 0.0001) {
                    src
                } else {
                    surfaces
                        .below(world, scene, foot, mode, &self.excluded)
                        .ok_or(GroupIssue::Surface)?
                };
                let normal = if follow { dst.normal } else { Vec3::Z };
                let spun = (yaw * r.rotation).normalize();
                let orient = (Quat::from_rotation_arc(spun * Vec3::Z, normal) * spun).normalize();
                let height = -lowest(&r.pieces, orient, dst.normal) * scale / dst.normal.z.max(0.1);
                (Vec3::new(centre.x, centre.y, dst.point.z + height) + normal * offset, orient)
            } else {
                (centre + Vec3::Z * offset, (yaw * r.rotation).normalize())
            };
            let off = world.region_offset(p.key.region).ok_or(GroupIssue::Region)?;
            if BuildTool::region_at(world, pos).is_none_or(|(h, _)| h != p.key.region) {
                return Err(GroupIssue::Region);
            }
            if !neutral {
                vertical.include(pos.z, bounds::minimum_z(world, pos, p.size * scale), bounds::MAX_Z)?;
            }
            let root_local = pos - off;
            if scale > 1. && known_full(world, p.key, root_local) {
                return Err(GroupIssue::Parcel);
            }
            if !same_parcel(world, p.key, p.local, root_local) {
                return Err(GroupIssue::Parcel);
            }
            for (n, p) in r.pieces.iter().enumerate() {
                let size = p.size * scale;
                if scale != 1. && !within_limits(size, limits) {
                    return Err(GroupIssue::Scale);
                }
                let at = pos + orient * (p.rel * scale);
                let rot = (orient * p.rel_rot).normalize();
                if !at.is_finite() || !rot.is_finite() {
                    return Err(GroupIssue::Surface);
                }
                self.next_poses
                    .push((p.index, p.id, Mat4::from_scale_rotation_translation(size, rot, at)));
                let (local, lr) = if neutral {
                    (p.local, p.local_rot)
                } else if n == 0 {
                    (root_local, orient)
                } else {
                    (p.local * scale, p.local_rot)
                };
                self.next_result.push((p.id, p.key, local, lr, size));
            }
        }
        // Apply the one correction to all drawn members and only to root
        // positions in the outgoing region/parent-local snapshot.
        let dz = vertical.constrain(0.)?;
        if dz != 0. {
            let mut i = 0;
            for r in &self.roots {
                self.next_result[i].2.z = (f64::from(self.next_result[i].2.z) + dz) as f32;
                i += r.pieces.len();
            }
            for (_, _, model) in &mut self.next_poses {
                model.w_axis.z = (f64::from(model.w_axis.z) + dz) as f32;
            }
        }
        std::mem::swap(&mut self.poses, &mut self.next_poses);
        std::mem::swap(&mut self.result, &mut self.next_result);
        Ok(())
    }

    fn commands(&self, world: &World, shared: bool) -> Result<Vec<BuildCmd>, GroupIssue> {
        let mut regions = BTreeMap::<_, Vec<TransformUpdate>>::new();
        let scale = self.applied[2];
        let mut offset = 0;
        for r in &self.roots {
            let root = &r.pieces[0];
            // No partial group commit when a root was deleted, relinked, moved
            // remotely, replaced in the same slot, or lost effective edit rights.
            if family(world, root.index).len() != r.pieces.len() {
                return Err(GroupIssue::Changed);
            }
            for p in &r.pieces {
                if world.objects.get(p.index).is_none_or(|o| {
                    o.full_id != p.id
                        || o.key != p.key
                        || o.parent_id != p.parent
                        || !o.position.abs_diff_eq(p.local, 0.001)
                        || !near_rotation(o.rotation, p.local_rot)
                        || !o.scale.abs_diff_eq(p.size, 0.001)
                }) {
                    return Err(GroupIssue::Changed);
                }
            }
            let (_, _, pos, rot, size) = self.result[offset];
            offset += r.pieces.len();
            if scale > 1. && known_full(world, root.key, pos) {
                return Err(GroupIssue::Parcel);
            }
            if !history_target_allowed(world, root.index, Some(pos), (scale != 1.).then_some(size), shared) {
                return Err(GroupIssue::Permission);
            }
            let position = (!root.local.abs_diff_eq(pos, 0.0001)).then_some(pos);
            let rotation = (!near_rotation(root.local_rot, rot)).then_some(rot);
            let size = (scale != 1.).then_some(size);
            if position.is_some() || rotation.is_some() || size.is_some() {
                regions.entry(root.key.region).or_default().push(TransformUpdate {
                    local_id: root.key.local_id,
                    position,
                    rotation,
                    scale: size,
                    linked: true,
                    uniform: size.is_some(),
                });
            }
        }
        Ok(regions
            .into_iter()
            .flat_map(|(handle, updates)| {
                // Each full block is 42 bytes plus the agent/session and packet
                // headers. 24 full blocks fit the native 1200-byte LLUDP MTU.
                updates
                    .chunks(24)
                    .map(|batch| BuildCmd::Transform {
                        handle,
                        updates: batch.to_vec(),
                    })
                    .collect::<Vec<_>>()
            })
            .collect())
    }
}

#[cfg(test)]
#[path = "placement_group_tests.rs"]
pub(super) mod tests;

//! Place-style rigid formation edits share the native handle preview and journal transaction.
use super::*;
use crate::build::{
    Mods,
    manip::Drag,
    object_placer::PlacementAdjustment,
    placer_surface::{GroupSurfaces, SurfaceMode},
};

#[derive(Clone, Copy, PartialEq)]
pub(in crate::build) struct Formation {
    pivot: Vec3,
    delta: Vec3,
    yaw: f32,
    scale: f32,
    surface: Option<SurfaceMode>,
    height: f32,
}

impl Formation {
    fn at(pivot: Vec3) -> Self {
        Self {
            pivot,
            delta: Vec3::ZERO,
            yaw: 0.,
            scale: 1.,
            surface: None,
            height: 0.,
        }
    }
    fn point(self, p: Vec3) -> Vec3 {
        if self.yaw == 0. && self.scale == 1. {
            return p + self.delta;
        }
        self.pivot + self.delta + Quat::from_rotation_z(self.yaw.to_radians()) * ((p - self.pivot) * self.scale)
    }
}

pub(in crate::build) enum PoseChange<'a> {
    Native(&'a Drag),
    Formation(Formation),
}

impl<'a> PoseChange<'a> {
    pub(super) fn from_parts(manip: &'a Manip, carry: &CarryState) -> Option<Self> {
        if let Some(active) = &carry.active {
            return Some(Self::Formation(active.pose));
        }
        manip.drag.as_ref().map(Self::Native)
    }
    pub(in crate::build) fn point(&self, p: Vec3) -> Vec3 {
        match self {
            Self::Native(d) => d.local_point(p),
            Self::Formation(f) => f.point(p),
        }
    }
    pub(in crate::build) fn surface(&self) -> Option<SurfaceMode> {
        if let Self::Formation(f) = self { f.surface } else { None }
    }
    pub(in crate::build) fn height_delta(&self) -> f32 {
        if let Self::Formation(f) = self
            && f.surface.is_some()
        {
            f.height
        } else {
            self.translation().z
        }
    }
    pub(in crate::build) fn factor(&self) -> f32 {
        match self {
            Self::Native(d) => d.local_group_scale(),
            Self::Formation(f) => f.scale,
        }
    }
    pub(in crate::build) fn rotation(&self) -> Quat {
        match self {
            Self::Native(d) => d.rotation,
            Self::Formation(f) => Quat::from_rotation_z(f.yaw.to_radians()),
        }
    }
    pub(in crate::build) fn translation(&self) -> Vec3 {
        match self {
            Self::Native(d) => d.delta,
            Self::Formation(f) => f.delta,
        }
    }
}

#[derive(Default)]
pub(super) struct CarryState {
    // Requests from the floater use the real selection settings from the next input frame.
    pub(super) pending: Option<(Vec<Uuid>, Option<[f32; 3]>)>,
    active: Option<Carry>,
    offset_key: bool,
}

struct Carry {
    pose: Formation,
    contact: Vec3,
    height: f32,
    last_cursor: (f32, f32),
    adjustment: Option<(PlacementAdjustment, f32, f32)>,
    hands_free: bool,
    drop_pressed: bool,
    valid: bool,
    suspended: bool,
    surfaces: GroupSurfaces,
    checked: Option<(Formation, bool, std::time::Instant)>,
}

impl DraftGizmo {
    pub(super) fn pose_change(&self) -> Option<PoseChange<'_>> {
        PoseChange::from_parts(&self.manip, &self.selection_move)
    }
}

impl BuildTool {
    pub(crate) fn arm_arrange_local_move(&mut self) -> bool {
        self.request_local_formation(None)
    }

    pub(in crate::build) fn request_local_formation(&mut self, fields: Option<[f32; 3]>) -> bool {
        if !self.arrange_selecting() || self.placement_group.count() > 0 {
            return false;
        }
        let ids = self.selected_draft_ids();
        if ids.is_empty() || ids.iter().any(|id| self.entry_queued_for_publish(*id)) {
            return false;
        }
        self.cancel_draft_gizmo();
        self.draft_gizmo.selection_move.pending = Some((ids, fields));
        true
    }

    pub(crate) fn local_carry_active(&self) -> bool {
        self.draft_gizmo.selection_move.active.is_some()
    }

    pub(in crate::build) fn local_move_pending(&self) -> bool {
        self.draft_gizmo.selection_move.pending.is_some()
    }
    pub(in crate::build) fn press_local_carry(&mut self) {
        if let Some(c) = &mut self.draft_gizmo.selection_move.active {
            c.drop_pressed = true;
        }
    }
    pub(in crate::build) fn local_drop_requested(&self) -> bool {
        self.draft_gizmo
            .selection_move
            .active
            .as_ref()
            .is_some_and(|c| !c.hands_free || c.drop_pressed)
    }
    pub(crate) fn set_selection_offset_key(&mut self, held: bool) {
        self.draft_gizmo.selection_move.offset_key = held;
    }

    pub(crate) fn suspend_draft_transform(&mut self) {
        if let Some(c) = self.draft_gizmo.selection_move.active.as_mut().filter(|c| c.hands_free) {
            c.suspended = true;
            c.drop_pressed = false;
        } else {
            self.cancel_draft_gizmo();
        }
    }

    pub(in crate::build) fn show_selection_stretch(&mut self, world: &World, mods: Mods) {
        if self.draft_gizmo.manip.drag.is_some() || self.arrange_world_dragging() {
            return;
        }
        let chord = self.arrange_selecting() && !mods.alt && mods.shift && mods.ctrl;
        self.draft_gizmo.stretch_requested = chord;
        self.draft_gizmo.momentary_stretch = chord
            && if self.selected_draft_ids().is_empty() {
                self.placement_group.count() > 0 && self.group_scale_available(world, std::time::Instant::now())
            } else {
                self.local_selection_scalable(world)
            };
    }

    pub(in crate::build) fn local_selection_scalable(&self, world: &World) -> bool {
        let ids = self.selected_draft_ids();
        self.placement_group.count() == 0
            && !ids.is_empty()
            && self.draft_book.as_ref().is_some_and(|book| {
                ids.iter()
                    .all(|id| book.entry(*id).is_some_and(|e| self.object_placer.draft_scalable(world, e.item)))
            })
    }

    pub(in crate::build) fn poll_formation_request(
        &mut self,
        world: &World,
        settings: &BuildSettings,
        scene: &Scene,
        cursor: (f32, f32),
        blocked: bool,
    ) {
        let state = &mut self.draft_gizmo.selection_move;
        if state.pending.as_ref().is_some_and(|(_, fields)| fields.is_none() && blocked) {
            return;
        }
        let Some((ids, fields)) = state.pending.take() else { return };
        if ids != self.selected_draft_ids() {
            return;
        }
        if !self.begin_local_carry(world, settings, scene, cursor, true) {
            return;
        }
        if let Some([height, yaw, scale_percent]) = fields {
            let g = &mut self.draft_gizmo;
            let c = g.selection_move.active.as_mut().unwrap();
            c.pose.delta.z = height;
            c.height = height;
            c.pose.yaw = yaw;
            c.pose.scale = scale_percent * 0.01;
            self.preview_local_carry(world, settings, scene);
            self.finish_local_carry(world, settings, Some(scene), false);
        }
    }

    pub(in crate::build) fn begin_local_carry(
        &mut self,
        world: &World,
        s: &BuildSettings,
        scene: &Scene,
        cursor: (f32, f32),
        hands_free: bool,
    ) -> bool {
        let Some(frame) = self.local_frame(world, scene, s) else {
            return false;
        };
        let mut surfaces = GroupSurfaces::default();
        surfaces.sample_roots = self.staged_root_indices(world);
        let mode = self.placement_group_input.surface.unwrap_or(SurfaceMode::Scene);
        let contact = if hands_free {
            surfaces
                .below(world, scene, frame.pivot, mode, &Default::default())
                .map_or(frame.pivot, |h| h.point)
        } else {
            let Some(p) = self.selection_support(world, s, scene, cursor) else {
                return false;
            };
            p
        };
        self.capture_draft_originals(world, scene);
        self.draft_gizmo.selection_move.active = Some(Carry {
            pose: Formation::at(frame.pivot),
            height: 0.,
            contact,
            last_cursor: cursor,
            adjustment: None,
            hands_free,
            drop_pressed: false,
            valid: false,
            suspended: false,
            surfaces,
            checked: None,
        });
        true
    }

    pub(in crate::build) fn update_local_carry(
        &mut self,
        world: &World,
        s: &BuildSettings,
        scene: &Scene,
        cursor: (f32, f32),
        mods: Mods,
        blocked: bool,
    ) {
        if blocked {
            if let Some(c) = &mut self.draft_gizmo.selection_move.active {
                c.suspended = true;
            }
            return;
        }
        let adjustment = match (mods.ctrl, mods.shift || self.draft_gizmo.selection_move.offset_key) {
            (true, true) => Some(PlacementAdjustment::Scale),
            (true, false) => Some(PlacementAdjustment::Rotation),
            (false, true) => Some(PlacementAdjustment::Offset),
            (false, false) => None,
        };
        let support = if adjustment.is_none() {
            self.selection_support(world, s, scene, cursor)
        } else {
            None
        };
        let scalable = adjustment != Some(PlacementAdjustment::Scale) || self.local_selection_scalable(world);
        let g = &mut self.draft_gizmo;
        g.momentary_stretch = adjustment == Some(PlacementAdjustment::Scale) && scalable;
        let Some(c) = &mut g.selection_move.active else { return };
        if c.suspended {
            c.last_cursor = cursor;
            c.suspended = false;
            if let Some(hit) = support {
                c.contact = hit - c.pose.delta + Vec3::Z * c.height;
            }
        }
        let travel = (
            (cursor.0 - c.last_cursor.0) / self.cam.ppp,
            (c.last_cursor.1 - cursor.1) / self.cam.ppp,
        );
        c.last_cursor = cursor;
        if let Some(mode) = adjustment {
            // The two key-up events of Ctrl+Shift arrive separately. Keep its
            // final scale until both keys are released, as in Place.
            if mode != PlacementAdjustment::Scale && c.adjustment.is_some_and(|(old, _, _)| old == PlacementAdjustment::Scale) {
                return;
            }
            if c.adjustment.is_none_or(|(old, _, _)| old != mode) {
                let start = match mode {
                    PlacementAdjustment::Offset => c.height,
                    PlacementAdjustment::Rotation => c.pose.yaw,
                    PlacementAdjustment::Scale => 100. * c.pose.scale,
                };
                c.adjustment = Some((mode, start, 0.));
            } else if scalable && let Some((_, start, total)) = &mut c.adjustment {
                *total += if mode == PlacementAdjustment::Rotation {
                    travel.0
                } else {
                    travel.1
                };
                let value = mode.value_at(*start, *total);
                match mode {
                    PlacementAdjustment::Rotation => c.pose.yaw = value,
                    PlacementAdjustment::Scale => {
                        c.pose.scale = (value / 100.).clamp(g.scale_range.0, g.scale_range.1.max(g.scale_range.0))
                    }
                    PlacementAdjustment::Offset => {
                        c.pose.delta.z += value - c.height;
                        c.height = value;
                    }
                }
            }
        } else {
            if c.adjustment.take().is_some() {
                // Releasing a modifier keeps the adjusted pose under the current cursor.
                if let Some(hit) = support {
                    c.contact = hit - c.pose.delta + Vec3::Z * c.height;
                }
            }
            let Some(hit) = support else {
                c.valid = false;
                g.preview.clear();
                return;
            };
            c.pose.delta = hit - c.contact + Vec3::Z * c.height;
        }
        self.preview_local_carry(world, s, scene);
    }

    fn preview_local_carry(&mut self, world: &World, s: &BuildSettings, scene: &Scene) {
        let Some(off) = world.main_region.and_then(|region| world.region_offset(region)) else {
            self.cancel_draft_gizmo();
            return;
        };
        let reach = world.rlva_select_limit().into_iter().chain(s.select_limit()).reduce(f32::min);
        let staged = self.staged_root_indices(world);
        let g = &mut self.draft_gizmo;
        let Some(c) = &mut g.selection_move.active else { return };
        c.pose.surface = self.placement_group_input.surface;
        c.pose.height = c.height;
        let pose = c.pose;
        let follow = self.placement_group_input.follow_slope;
        let now = std::time::Instant::now();
        if c.valid
            && c.checked.is_some_and(|(previous, slope, at)| {
                previous == pose && slope == follow && now.duration_since(at) < std::time::Duration::from_millis(125)
            })
        {
            return;
        }
        c.checked = Some((pose, follow, now));
        c.surfaces.sample_roots = staged;
        let excluded = Default::default();
        c.valid = false;
        g.preview.clear();
        if !pose.yaw.is_finite()
            || !pose.delta.is_finite()
            || !pose.scale.is_finite()
            || pose.scale <= 0.
            || (pose.scale != 1. && (pose.scale < g.scale_range.0 || pose.scale > g.scale_range.1))
        {
            return;
        }
        for m in &g.originals {
            let before = &m.entry;
            let mut target = pose.point(off + Vec3::from_array(before.position));
            let original_rotation = Quat::from_array(before.rotation);
            let mut rotation = (Quat::from_rotation_z(pose.yaw.to_radians()) * original_rotation).normalize();
            if let Some(mode) = pose.surface {
                let ratio = Vec3::from_array(before.scale) * pose.scale;
                // Choose the layer nearest the predicted foot. Keep the root's
                // formation XY, including for an asymmetrically modelled linkset.
                let low = |turn: Quat, n: Vec3| {
                    if m.native_plant {
                        return 0.;
                    }
                    let axis = turn.inverse() * n;
                    let (lo, hi) = m.bounds;
                    axis.dot((lo + hi) * (0.5 * ratio)) - axis.abs().dot((hi - lo) * (0.5 * ratio))
                };
                let foot = target + Vec3::Z * (low(rotation, Vec3::Z) - c.height);
                let Some(hit) = c.surfaces.below(world, scene, foot, mode, &excluded) else {
                    g.preview.clear();
                    return;
                };
                let normal = hit.normal.normalize_or(Vec3::Z);
                let up = if follow { normal } else { Vec3::Z };
                // Some assets are authored sideways. Align the placement frame
                // while preserving their original modelling orientation.
                let source_up = rotation * (m.authored.inverse() * Vec3::Z);
                rotation = (Quat::from_rotation_arc(source_up.normalize_or(Vec3::Z), up) * rotation).normalize();
                target.z = hit.point.z - low(rotation, normal) / normal.z.max(0.1);
                target += up * c.height;
            }
            if Self::region_at(world, target).map(|r| r.0) != world.main_region
                || !world.rlva_can_place_at(target)
                || reach.is_some_and(|d| target.distance(world.agent.position) > d)
                || (pose.scale != 1. && !self.object_placer.draft_scalable(world, before.item))
            {
                g.preview.clear();
                return;
            }
            let mut e = before.clone();
            e.position = (target - off).to_array();
            if pose.surface.is_some() || pose.yaw != 0. {
                e.rotation = rotation.to_array();
            }
            if pose.scale != 1. {
                e.scale = (Vec3::from_array(e.scale) * pose.scale).to_array();
                e.estimated_li = None;
            }
            g.preview.insert(e.id, e);
        }
        c.valid = true;
    }

    pub(in crate::build) fn finish_local_carry(&mut self, world: &World, s: &BuildSettings, scene: Option<&Scene>, cancel: bool) -> bool {
        let Some(c) = &mut self.draft_gizmo.selection_move.active else {
            return false;
        };
        if !cancel
            && c.valid
            && let Some(scene) = scene
        {
            if c.pose.surface.is_some() {
                // A floor or another member's terrain patch may change while
                // the pointer stays still. Never commit a throttled hover pose.
                c.checked = None;
                self.preview_local_carry(world, s, scene);
            }
            if self.draft_gizmo.selection_move.active.as_ref().is_some_and(|c| c.valid) {
                self.commit_draft_gizmo(world, Some(scene));
            }
        }
        self.cancel_draft_gizmo();
        true
    }

    pub(crate) fn cancel_arrange_local_gesture(&mut self) -> bool {
        if !self.arrange_selecting()
            || (self.draft_gizmo.selection_move.pending.is_none()
                && !self.local_carry_active()
                && !self.local_select_pressed()
                && self.draft_gizmo.manip.drag.is_none())
        {
            return false;
        }
        self.cancel_draft_gizmo();
        self.cancel_local_select_press();
        true
    }
}

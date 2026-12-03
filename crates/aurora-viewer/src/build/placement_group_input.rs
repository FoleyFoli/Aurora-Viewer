//! Pointer ownership for moving existing linksets in Asset Placement.
use super::{BuildSettings, BuildTool, Mods, object_placer::PlacementAdjustment, placement_group::GroupIssue, placer_surface::SurfaceMode};
use crate::{scene::Scene, world::World};
use glam::Vec3;
use std::time::{Duration, Instant};

#[derive(Default, Debug, Clone, Copy, PartialEq)]
enum Gesture {
    #[default]
    Idle,
    Pressed {
        cursor: (f32, f32),
        hit: Vec3,
    },
    Dragging,
    Carry,
    AwaitingCarry,
    Confirming,
    Panel,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Aim {
    Pointer(Vec3, Vec3),
    Fixed,
}

#[derive(Debug, Clone, Copy)]
struct Adjustment {
    mode: PlacementAdjustment,
    start: f32,
    travel: f32,
}

#[derive(Debug)]
struct PermissionCheck {
    at: Instant,
    shared: bool,
    count: usize,
    can_scale: bool,
}

#[derive(Debug)]
pub(crate) struct GroupInput {
    gesture: Gesture,
    adjustment: Option<Adjustment>,
    sample: Option<(Aim, Instant, bool)>,
    permissions: Option<PermissionCheck>,
    retry_start: Option<Instant>,
    pub(crate) surface: Option<SurfaceMode>,
    pub(crate) follow_slope: bool,
    pub(crate) scale_range: [u16; 2],
}

impl Default for GroupInput {
    fn default() -> Self {
        Self {
            gesture: Gesture::Idle,
            adjustment: None,
            sample: None,
            permissions: None,
            retry_start: None,
            surface: None,
            follow_slope: false,
            scale_range: [80, 120],
        }
    }
}

impl GroupInput {
    pub(super) fn panel_editing(&self) -> bool {
        self.gesture == Gesture::Panel
    }

    pub(crate) fn carrying(&self) -> bool {
        matches!(
            self.gesture,
            Gesture::Carry | Gesture::AwaitingCarry | Gesture::Confirming | Gesture::Dragging
        )
    }

    pub(super) fn reset_gesture(&mut self) {
        self.forget_gesture();
        self.permissions = None;
    }

    pub(super) fn forget_gesture(&mut self) {
        self.gesture = Gesture::Idle;
        self.adjustment = None;
        self.sample = None;
        self.retry_start = None;
    }

    fn should_sample(&self, aim: Aim, count: usize, now: Instant, force: bool) -> bool {
        let Some((previous, last, valid)) = self.sample else { return true };
        let elapsed = now.saturating_duration_since(last);
        if force {
            return true;
        }
        if previous == aim {
            return !valid && elapsed >= Duration::from_millis(250);
        }
        let frame = if count > 16 { 33 } else { 16 };
        elapsed >= Duration::from_millis(frame)
    }
}

impl BuildTool {
    /// Poll selected handles only. The world can remove an object or change its
    /// permissions while this panel is idle. A commit validates every live member again.
    pub(crate) fn group_scale_available(&mut self, world: &World, now: Instant) -> bool {
        let group = &mut self.placement_group;
        if group.count() == 0 {
            self.placement_group_input.permissions = None;
            return false;
        }
        if let Some(check) = &self.placement_group_input.permissions
            && check.shared == group.shared
            && check.count == group.count()
            && now.saturating_duration_since(check.at) < Duration::from_millis(500)
        {
            return check.can_scale;
        }
        let before = group.count();
        group.prune(world);
        if group.count() != before {
            self.placement_group_input.forget_gesture();
        }
        let can_scale = group.can_scale(world);
        self.placement_group_input.permissions = Some(PermissionCheck {
            at: now,
            shared: group.shared,
            count: group.count(),
            can_scale,
        });
        can_scale
    }

    pub(crate) fn group_can_adjust(&self) -> bool {
        self.placement_group.enabled
            && self.placement_group.active()
            && self.placement_group_input.gesture == Gesture::Carry
            && self.placement_group.contact().is_some()
    }

    pub(crate) fn group_adjusting(&self) -> bool {
        self.placement_group_input.adjustment.is_some()
    }

    pub(crate) fn group_begin_adjustment(&mut self, world: &World, mode: PlacementAdjustment) -> bool {
        if !self.group_can_adjust() || (mode == PlacementAdjustment::Scale && !self.placement_group.can_scale(world)) {
            return false;
        }
        let group = &self.placement_group;
        let start = match mode {
            PlacementAdjustment::Rotation => group.rotation,
            PlacementAdjustment::Offset => group.offset,
            PlacementAdjustment::Scale => group.scale * 100.,
        };
        self.placement_group_input.adjustment = Some(Adjustment { mode, start, travel: 0. });
        true
    }

    pub(crate) fn group_adjust_by(&mut self, mode: PlacementAdjustment, dx: f32, dy: f32) {
        let Some(a) = &mut self.placement_group_input.adjustment else {
            return;
        };
        if mode != a.mode || !dx.is_finite() || !dy.is_finite() {
            return;
        }
        a.travel += if mode == PlacementAdjustment::Rotation { dx } else { -dy };
        let value = mode.value_at(a.start, a.travel);
        self.group_set_adjustment(mode, value);
    }

    fn group_set_adjustment(&mut self, mode: PlacementAdjustment, value: f32) {
        match mode {
            PlacementAdjustment::Rotation => self.placement_group.rotation = value,
            PlacementAdjustment::Offset => self.placement_group.offset = value,
            PlacementAdjustment::Scale => self.placement_group.scale = value / 100.,
        }
        self.placement_group_input.sample = None;
    }

    pub(crate) fn group_finish_adjustment(&mut self, cancel: bool) {
        if let Some(a) = self.placement_group_input.adjustment.take()
            && cancel
        {
            self.group_set_adjustment(a.mode, a.start);
        }
    }

    pub(crate) fn cancel_group_gesture(&mut self) -> bool {
        if !self.placement_group.enabled || (self.placement_group_input.gesture == Gesture::Idle && !self.placement_group.active()) {
            return false;
        }
        self.placement_group.cancel();
        self.placement_group_input.forget_gesture();
        true
    }

    pub(crate) fn begin_group_carry(&mut self, world: &World) {
        let now = Instant::now();
        if self.placement_group.active() || self.placement_group.begin(world, now) {
            self.placement_group.attach_to_cursor();
            self.placement_group_input.gesture = Gesture::Carry;
            self.placement_group_input.sample = None;
            self.placement_group_input.retry_start = None;
        } else if self.placement_group.issue == Some(GroupIssue::AwaitingEcho) {
            self.placement_group_input.gesture = Gesture::AwaitingCarry;
            self.placement_group_input.retry_start = Some(now + Duration::from_millis(250));
        } else {
            self.placement_group_input.forget_gesture();
        }
    }

    /// A panel edit freezes the last accepted world pivot, including a pose reached by carrying.
    pub(crate) fn begin_group_panel_edit(&mut self, world: &World) -> bool {
        if self.placement_group.active() || self.placement_group.begin(world, Instant::now()) {
            self.placement_group_input.gesture = Gesture::Panel;
            self.placement_group_input.sample = None;
            return true;
        }
        false
    }

    pub(crate) fn group_can_apply(&self) -> bool {
        self.placement_group.active()
            && (!self.placement_group_input.carrying() || self.placement_group_input.sample.is_some_and(|(_, _, valid)| valid))
    }

    pub(crate) fn apply_group_panel(&mut self, world: &World, scene: &Scene) {
        if self.group_can_apply() && self.group_sample(world, scene, Aim::Fixed, 0., true) && self.commit_placement_group(world) {
            self.placement_group_input.forget_gesture();
        }
    }

    pub(crate) fn placement_group_press(
        &mut self,
        world: &World,
        settings: &BuildSettings,
        target: Option<usize>,
        point: Option<Vec3>,
        cursor: (f32, f32),
        mods: Mods,
    ) {
        use Gesture::*;
        if mods.alt || world.rlva_drops_picks() || self.object_placer.world_menu_paused {
            return;
        }
        match self.placement_group_input.gesture {
            Carry => {
                self.placement_group_input.gesture = Confirming;
                return;
            }
            Panel if target.is_some_and(|i| self.placement_group.contains(world, i)) && !mods.shift && !mods.ctrl => {}
            Panel | Dragging | Confirming | AwaitingCarry => return,
            Idle | Pressed { .. } => {}
        }
        if let Some(idx) = target {
            let root = world.objects.linkset_root(idx);
            let limit = world
                .rlva_select_limit()
                .into_iter()
                .chain(settings.select_limit())
                .reduce(f32::min);
            if world
                .objects
                .get(root)
                .is_none_or(|o| self.staged_placer_roots().any(|id| id == o.full_id))
                || point.is_none_or(|hit| !hit.is_finite() || limit.is_some_and(|max| hit.distance(world.agent.position) > max))
            {
                return;
            }
        }
        let group = &mut self.placement_group;
        let extend = mods.shift || mods.ctrl;
        let keep = !extend && target.is_some_and(|idx| group.contains(world, idx));
        if !keep {
            group.select(world, target, extend);
            self.placement_group_input.permissions = None;
        }
        self.placement_group_input.gesture = match (target, point) {
            (Some(idx), Some(hit)) if !extend && group.contains(world, idx) => Pressed { cursor, hit },
            _ => Idle,
        };
        self.placement_group_input.sample = None;
        self.placement_group_input.retry_start = None;
    }

    pub(crate) fn placement_group_hover(
        &mut self,
        world: &World,
        settings: &BuildSettings,
        scene: Option<&Scene>,
        cursor: (f32, f32),
        blocked: bool,
    ) {
        let Some(scene) = scene else { return };
        if self.group_adjusting() || self.placement_group_input.gesture == Gesture::Panel {
            self.group_sample(world, scene, Aim::Fixed, 0., false);
        } else if !blocked {
            self.group_pointer(world, settings, scene, cursor, false);
        }
    }

    fn group_pointer(&mut self, world: &World, settings: &BuildSettings, scene: &Scene, cursor: (f32, f32), force: bool) -> bool {
        let now = Instant::now();
        if self.placement_group_input.retry_start.is_some_and(|retry| now < retry) && !force {
            return false;
        }
        if self.placement_group_input.gesture == Gesture::AwaitingCarry {
            self.begin_group_carry(world);
        }
        self.placement_group.set_staged_roots(self.staged_root_indices(world));
        let input = &mut self.placement_group_input;
        if let Gesture::Pressed { cursor: start, hit } = input.gesture {
            let slop = 4.0 * self.cam.ppp.max(0.1);
            if (cursor.0 - start.0).hypot(cursor.1 - start.1) <= slop {
                return false;
            }
            if !self.placement_group.begin_at(world, now, hit) {
                if self.placement_group.issue == Some(GroupIssue::AwaitingEcho) && !force {
                    input.retry_start = Some(now + Duration::from_millis(250));
                } else {
                    input.forget_gesture();
                }
                return false;
            }
            input.retry_start = None;
            input.gesture = Gesture::Dragging;
            input.sample = None;
            // A fast drag may have only its press and release delivered. Prime the
            // support beneath the press before sampling the destination; a side hit
            // on a tall linkset can be far from the support on that same ray.
            let start_ray = self.cam.ray(start.0, start.1);
            let far = settings
                .select_limit()
                .map_or(512., |limit| start_ray.0.distance(world.agent.position) + limit);
            self.placement_group
                .update(world, scene, start_ray, far, input.surface, input.follow_slope, Instant::now());
        }
        if !input.carrying() || input.gesture == Gesture::AwaitingCarry {
            return false;
        }
        let ray = self.placement_aim_ray(cursor);
        let far = settings
            .select_limit()
            .map_or(512., |limit| ray.0.distance(world.agent.position) + limit);
        let ok = self.group_sample(world, scene, Aim::Pointer(ray.0, ray.1), far, force);
        if ok {
            self.placement_aim.contact = self.placement_group.contact();
        }
        ok
    }

    fn group_sample(&mut self, world: &World, scene: &Scene, aim: Aim, far: f32, force: bool) -> bool {
        let now = Instant::now();
        self.placement_group.set_staged_roots(self.staged_root_indices(world));
        let input = &mut self.placement_group_input;
        if !input.should_sample(aim, self.placement_group.count(), now, force) {
            return input.sample.is_some_and(|(previous, _, valid)| aim == previous && valid);
        }
        let valid = match aim {
            Aim::Fixed => self
                .placement_group
                .update_in_place(world, scene, input.surface, input.follow_slope, now),
            Aim::Pointer(o, d) => self
                .placement_group
                .update(world, scene, (o, d), far, input.surface, input.follow_slope, now),
        };
        input.sample = Some((aim, now, valid));
        valid
    }

    /// A release over UI, a context menu, or a camera cannot send a world edit.
    pub(crate) fn placement_group_blocked_release(&mut self) {
        self.arrange_drop_press();
        let input = &mut self.placement_group_input;
        input.gesture = match input.gesture {
            Gesture::Pressed { .. } if self.placement_group.active() => Gesture::Panel,
            Gesture::Pressed { .. } => Gesture::Idle,
            Gesture::Dragging => {
                self.placement_group.cancel();
                Gesture::Idle
            }
            Gesture::Confirming => Gesture::Carry,
            other => other,
        };
    }

    pub(crate) fn placement_group_release(
        &mut self,
        world: &World,
        settings: &BuildSettings,
        scene: Option<&Scene>,
        cursor: (f32, f32),
        mods: Mods,
    ) {
        if mods.alt || self.object_placer.world_menu_paused {
            self.placement_group_blocked_release();
            return;
        }
        if !matches!(
            self.placement_group_input.gesture,
            Gesture::Pressed { .. } | Gesture::Dragging | Gesture::Confirming
        ) {
            return;
        }
        let valid = scene.is_some_and(|scene| self.group_pointer(world, settings, scene, cursor, true));
        let gesture = self.placement_group_input.gesture;
        if matches!(gesture, Gesture::Pressed { .. }) && self.placement_group.active() {
            self.placement_group_input.gesture = Gesture::Panel;
            return;
        }
        if matches!(gesture, Gesture::Dragging | Gesture::Confirming) && !(valid && self.commit_placement_group(world)) {
            if gesture == Gesture::Confirming {
                // An explicit Move selection command can be dropped again.
                self.placement_group_input.gesture = Gesture::Carry;
                return;
            }
            if let Some(issue) = self.placement_group.issue {
                self.status = issue.message().into();
            }
            self.placement_group.cancel();
        }
        self.placement_group_input.forget_gesture();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocked_group_releases_end_body_drags_and_keep_explicit_carries() {
        let mut tool = BuildTool::default();
        for (gesture, expected) in [
            (Gesture::Confirming, Gesture::Carry),
            (Gesture::Dragging, Gesture::Idle),
            (
                Gesture::Pressed {
                    cursor: (100., 50.),
                    hit: Vec3::ZERO,
                },
                Gesture::Idle,
            ),
        ] {
            tool.placement_group_input.gesture = gesture;
            tool.placement_group_blocked_release();
            assert_eq!(tool.placement_group_input.gesture, expected);
        }
    }

    #[test]
    fn cancelling_a_group_adjustment_restores_its_value_without_resetting_other_edits() {
        let mut tool = BuildTool::default();
        tool.placement_group.offset = 0.65;
        tool.placement_group.scale = 1.2;
        tool.placement_group_input.adjustment = Some(Adjustment {
            mode: PlacementAdjustment::Scale,
            start: 120.,
            travel: 0.,
        });
        tool.group_adjust_by(PlacementAdjustment::Scale, 0., -16.);
        assert!((tool.placement_group.scale - 1.28).abs() < 1e-5);
        tool.group_finish_adjustment(true);
        assert_eq!(tool.placement_group.scale, 1.2);
        assert_eq!(tool.placement_group.offset, 0.65);
        assert!(!tool.group_adjusting());
    }

    #[test]
    fn group_sampling_coalesces_motion_and_retries_only_an_unresolved_stationary_target() {
        let now = Instant::now();
        let first = Aim::Pointer(Vec3::ZERO, Vec3::X);
        let next = Aim::Pointer(Vec3::ZERO, Vec3::Y);
        let mut input = GroupInput {
            sample: Some((first, now, true)),
            ..Default::default()
        };
        assert!(!input.should_sample(first, 8, now + Duration::from_secs(3), false));
        assert!(!input.should_sample(next, 32, now + Duration::from_millis(16), false));
        assert!(input.should_sample(next, 32, now + Duration::from_millis(33), false));
        assert!(input.should_sample(first, 32, now, true));
        input.sample = Some((first, now, false));
        assert!(!input.should_sample(first, 8, now + Duration::from_millis(249), false));
        assert!(input.should_sample(first, 8, now + Duration::from_millis(250), false));
    }
}

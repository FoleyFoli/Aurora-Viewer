//! Relative pointer editing of the staged copy. The viewer keeps the actual
//! camera cursor capture and the tool keeps the frozen world-space contact.

mod alt_taps;

use self::alt_taps::AltTaps;
use super::{App, MouseMode};
use crate::build::object_placer::LockedPosition;
use crate::build::{Mods as BuildMods, Tool, object_placer::PlacementAdjustment};
use crate::keybinds::{Action, Input};
use winit::event::{ElementState, WindowEvent};
use winit::keyboard::{KeyCode, PhysicalKey};

#[derive(Default)]
pub(super) struct PlacementInput {
    alt_taps: AltTaps<LockedPosition>,
    mode: Option<PlacementAdjustment>,
    group_edit: bool,
    /// The scale chord began in the world before the simulator supplied the copy.
    scale_pending: bool,
    wait_for_neutral: bool,
    ate_escape: bool,
    /// Some systems report the old confined position just after a release.
    /// Discard that report until the warp or the first new position arrives.
    last_hidden: Option<(f32, f32)>,
    restored: Option<((f32, f32), (f32, f32))>,
}

fn chord(ctrl: bool, shift: bool) -> Option<PlacementAdjustment> {
    use PlacementAdjustment::*;
    match (ctrl, shift) {
        (true, true) => Some(Scale),
        (true, false) => Some(Rotation),
        (false, true) => Some(Offset),
        _ => None,
    }
}

fn same_pixel(a: (f32, f32), b: (f32, f32)) -> bool {
    (a.0 - b.0).abs() <= 0.5 && (a.1 - b.1).abs() <= 0.5
}

#[derive(Debug, PartialEq, Eq)]
enum ModifierChange {
    Idle,
    Start(PlacementAdjustment),
    UpgradeToScale,
    Finish { cancel: bool },
}

impl PlacementInput {
    fn modifier_change(&mut self, ctrl: bool, shift: bool, unavailable: bool) -> ModifierChange {
        let desired = chord(ctrl, shift);
        if self.scale_pending && (unavailable || desired != Some(PlacementAdjustment::Scale)) {
            // An unavailable preview still owns its two-key chord. Releasing
            // just one key cannot begin an unintended offset or rotation.
            self.scale_pending = false;
            self.wait_for_neutral = desired.is_some();
        }
        if unavailable || desired.is_none() {
            self.wait_for_neutral = unavailable && desired.is_some();
            return if self.mode.is_some() {
                ModifierChange::Finish { cancel: unavailable }
            } else {
                ModifierChange::Idle
            };
        }
        if self.wait_for_neutral {
            return ModifierChange::Idle;
        }
        match (self.mode, desired) {
            (None, Some(mode)) => ModifierChange::Start(mode),
            (Some(mode), Some(next)) if mode != next => {
                if next == PlacementAdjustment::Scale {
                    ModifierChange::UpgradeToScale
                } else {
                    self.wait_for_neutral = true;
                    ModifierChange::Finish { cancel: false }
                }
            }
            _ => ModifierChange::Idle,
        }
    }

    fn owns_pointer_buttons(&self, camera: bool) -> bool {
        self.mode.is_some() && !camera
    }

    fn ignore_position(&mut self, pos: (f32, f32)) -> bool {
        if self.mode.is_some() {
            self.last_hidden = Some(pos);
            return true;
        }
        if let Some((hidden, target)) = self.restored {
            if !same_pixel(pos, target) && same_pixel(pos, hidden) {
                return true;
            }
            self.restored = None;
        }
        false
    }
}

impl App {
    fn placement_world_active(&self) -> bool {
        self.in_world()
            && self.build.open
            && self.build.tool == Tool::ObjectPlacer
            && (!self.build.placement_group.enabled || self.build.group_can_adjust() || self.build.group_adjusting())
            && self.build.object_placer.sources.picker.is_none()
            && !self.placement_menu_open()
            && !self.placement_menu_input.primary
            && !self.world.rlva.has("showinv")
            && self.focused
            && !self.exit_prompt.open
            && self.tp_overlay.is_none()
            && !self.mouselook_capture_enabled()
            && !self.object_view
            && !self.web_has_focus()
            && self.media.focus.is_none()
            && self.options_ui.capture.is_none()
            && !self.options_ui.joystick_capturing()
            && !self.toolbar_ui.shortcut_capturing()
            && self.windows_drawn()
            && !self.egui_ctx.text_edit_focused()
            && !self
                .egui_ctx
                .memory(|m| m.focused())
                .and_then(|id| self.egui_ctx.read_response(id))
                .is_some_and(|r| r.layer_id.id != egui::Id::unique(crate::build::ui::INSPECTOR_ID))
            && !egui::Popup::is_any_open(&self.egui_ctx)
            && self.egui_ctx.memory(|m| m.top_modal_layer()).is_none()
    }

    fn placement_accepts_pointer(&self) -> bool {
        self.placement_world_active()
            && self.placement_pointer_inside
            && !self.ui_takes_pointer()
            && !self.cursor_hold.hidden()
            && !self.left_down
            && !self.right_drag
            && self.mouse_mode == MouseMode::None
            && !self.numeric_drag.active()
            && !self.clicks.waiting()
            && !self.clicks.scripted()
            && !(self.hud_drag_requested() && self.huds_shown() && self.scene.hud_move_pick(&self.world, self.cursor_pos).is_some())
    }

    fn start_placement_adjustment(&mut self, mode: PlacementAdjustment) -> bool {
        if self.build.arrange_sample_busy() || (!self.build.placement_group.enabled && !self.build.arrange_placing()) {
            return false;
        }
        self.placement_input.group_edit = self.build.placement_group.enabled;
        if self.placement_input.group_edit {
            self.build.group_begin_adjustment(&self.world, mode)
        } else {
            self.build.object_placer.begin_adjustment(&self.world, mode)
        }
    }

    fn finish_placement_adjustment(&mut self, cancel: bool) {
        if self.placement_input.group_edit {
            self.build.group_finish_adjustment(cancel);
        } else {
            self.build.object_placer.finish_adjustment(cancel);
        }
    }

    pub(super) fn end_placement_gesture(&mut self, cancel: bool, lost_focus: bool) {
        if self.placement_input.mode.take().is_none() {
            return;
        }
        let contact = if self.placement_input.group_edit {
            self.build.placement_aim.contact
        } else {
            self.build.object_placer.adjustment_contact()
        };
        let projected = contact
            .and_then(|p| self.build.cam.project_px(p))
            .filter(|&(x, y)| x >= 0.0 && y >= 0.0 && x < self.build.cam.width && y < self.build.cam.height);
        if let Some(pixel) = projected {
            self.cursor_hold.return_drag_to(pixel);
        }
        self.finish_placement_adjustment(cancel);
        self.placement_input.group_edit = false;
        self.placement_input.wait_for_neutral = self.ctrl || self.shift;
        self.placement_input.scale_pending = false;
        self.release_cursor(lost_focus);
        self.placement_input.restored = if lost_focus {
            None
        } else {
            self.placement_input
                .last_hidden
                .map(|hidden| (hidden, projected.unwrap_or(self.cursor_pos)))
        };
        self.placement_input.last_hidden = None;
        self.egui_ctx.request_repaint();
    }

    /// Releasing either part of the scale chord ends the gesture. Never
    /// reinterpret the remaining Shift as height during key-up ordering.
    pub(super) fn placement_modifiers(&mut self, outside: bool) {
        if self.build.placement_group.enabled && self.placement_input.mode.is_none() && !self.build.group_can_adjust() {
            return;
        }
        // The camera owns the complete button gesture, including a delayed
        // pick and the interval after Alt goes up but before the button does.
        let camera = self.placer_camera_owns_pointer();
        let unavailable = outside || camera || self.super_held || self.left_down || self.right_drag;
        let mode = match self.placement_input.modifier_change(self.ctrl, self.shift, unavailable) {
            ModifierChange::Finish { cancel } => {
                self.end_placement_gesture(cancel && !camera, false);
                return;
            }
            ModifierChange::UpgradeToScale => {
                self.finish_placement_adjustment(false);
                if self.start_placement_adjustment(PlacementAdjustment::Scale) {
                    self.placement_input.mode = Some(PlacementAdjustment::Scale);
                } else {
                    self.end_placement_gesture(false, false);
                    self.placement_input.wait_for_neutral = self.build.placement_group.enabled;
                    self.placement_input.scale_pending = !self.build.placement_group.enabled;
                }
                return;
            }
            ModifierChange::Start(mode) if self.placement_accepts_pointer() => mode,
            _ => return,
        };
        // The last physical cursor move may be newer than the last rendered
        // frame. Freeze the surface under the cursor at the key-down.
        let mods = BuildMods {
            ctrl: self.ctrl,
            shift: self.shift,
            alt: false,
        };
        if self.build.placement_group.enabled {
            self.build
                .placement_group_hover(&self.world, &self.settings.build, Some(&self.scene), self.cursor_pos, false);
        } else {
            self.build
                .arrange_hover(&self.world, &self.settings.build, Some(&self.scene), self.cursor_pos, mods, false);
        }
        if self.start_placement_adjustment(mode) {
            self.build.placement_aim.camera_down(self.cursor_pos);
            self.placement_input.mode = Some(mode);
            self.placement_input.restored = None;
            self.placement_input.scale_pending = false;
            self.placement_input.last_hidden = None;
            self.hold_drag_cursor(self.cursor_pos);
            self.egui_ctx.request_repaint();
        } else if mode == PlacementAdjustment::Scale && !self.build.placement_group.enabled {
            self.placement_input.scale_pending = true;
        }
    }

    pub(super) fn placer_camera_owns_pointer(&self) -> bool {
        self.alt
            || self.alt_graph
            || self.object_view
            || self.right_drag
            || self.mouse_mode != MouseMode::None
            || self.clicks.waiting_for_camera()
    }

    pub(super) fn placement_motion(&mut self, (dx, dy): (f64, f64)) -> bool {
        let Some(mode) = self.placement_input.mode else { return false };
        if dx != 0.0 || dy != 0.0 {
            let ppp = self.egui_ctx.pixels_per_point().max(0.1);
            let (dx, dy) = (dx as f32 / ppp, dy as f32 / ppp);
            if self.placement_input.group_edit {
                self.build.group_adjust_by(mode, dx, dy);
            } else {
                self.build.object_placer.adjust_by(&self.world, mode, dx, dy);
            }
            self.egui_ctx.request_repaint();
        }
        true
    }

    fn observe_placement_alt(&mut self, event: &WindowEvent, outside: bool) {
        use std::time::Instant;
        use winit::keyboard::{Key, NamedKey};

        if outside
            || self.build.placement_group.enabled
            || self.placement_pointer_blocked()
            || self.context_menu.is_some()
            || self.build.tool != Tool::ObjectPlacer
            || !self.build.open
        {
            self.placement_input.alt_taps = AltTaps::Idle;
            return;
        }
        match event {
            WindowEvent::KeyboardInput {
                event: key,
                is_synthetic: false,
                ..
            } if matches!(key.physical_key, PhysicalKey::Code(KeyCode::AltLeft | KeyCode::AltRight))
                && key.logical_key == Key::Named(NamedKey::Alt) =>
            {
                if key.repeat
                    || self.ctrl
                    || self.shift
                    || self.super_held
                    || self.alt_graph
                    || self.placement_input.mode.is_some()
                    || !self.placement_accepts_pointer()
                    || !self
                        .settings
                        .keybinds
                        .uses_input(Action::PlacementLockPosition, &Input::double_alt())
                {
                    self.placement_input.alt_taps = AltTaps::Idle;
                    return;
                }
                let right = key.physical_key == PhysicalKey::Code(KeyCode::AltRight);
                let now = Instant::now();
                let pos = self.cursor_pos;
                let taps = &mut self.placement_input.alt_taps;
                taps.moved(pos, self.egui_ctx.pixels_per_point());
                if key.state == ElementState::Pressed {
                    taps.press(right, pos, now, || self.build.object_placer.position_lock_target(&self.world));
                } else if let Some(anchor) = taps.release(right, now) {
                    self.build.object_placer.toggle_captured_position(&self.world, anchor);
                    self.egui_ctx.request_repaint();
                }
            }
            WindowEvent::CursorMoved { position, .. } if self.placement_input.alt_taps.active() => {
                self.placement_input
                    .alt_taps
                    .moved((position.x as f32, position.y as f32), self.egui_ctx.pixels_per_point());
            }
            WindowEvent::ModifiersChanged(m) if m.state().control_key() || m.state().shift_key() || m.state().super_key() => {
                self.placement_input.alt_taps = AltTaps::Idle;
            }
            WindowEvent::KeyboardInput { .. }
            | WindowEvent::MouseInput { .. }
            | WindowEvent::MouseWheel { .. }
            | WindowEvent::Touch(_)
            | WindowEvent::PinchGesture { .. }
            | WindowEvent::PanGesture { .. }
            | WindowEvent::CursorLeft { .. }
            | WindowEvent::Focused(false)
            | WindowEvent::Ime(_) => {
                self.placement_input.alt_taps = AltTaps::Idle;
            }
            _ => {}
        }
    }

    /// Runs before egui and the world shortcut table. Raw pointer motion
    /// belongs to the adjustment, and a click under the held chord never
    /// enters the delayed GPU world-pick queue.
    pub(super) fn placement_input_event(&mut self, event: &WindowEvent, outside: bool) -> bool {
        // Never consume either Alt edge: the camera and winit must see a
        // balanced modifier sequence even when the second release locks.
        if !outside && self.build.open && self.build.tool == Tool::ObjectPlacer {
            let camera = self.placer_camera_owns_pointer() || self.placement_input.mode.is_some();
            if camera {
                self.build.placement_aim.camera_down(self.cursor_pos);
            }
            if let WindowEvent::CursorMoved { position, .. } = event {
                self.build.placement_aim.pointer((position.x as f32, position.y as f32), camera);
            }
        }
        if !outside
            && self.placement_input.mode.is_some()
            && matches!(
                event,
                WindowEvent::MouseInput {
                    state: ElementState::Pressed,
                    button: winit::event::MouseButton::Right,
                    ..
                }
            )
        {
            // RMB takes over from a precision drag just as Alt camera does.
            // Deliver its press and release as one normal camera gesture.
            self.end_placement_gesture(false, false);
        }
        self.observe_placement_alt(event, outside);
        if outside || self.exit_prompt.open {
            return false;
        }
        if let WindowEvent::KeyboardInput { event: ke, .. } = event
            && ke.physical_key == PhysicalKey::Code(KeyCode::Escape)
            && self.placement_input.ate_escape
        {
            if ke.state == ElementState::Released {
                self.placement_input.ate_escape = false;
            }
            return true;
        }
        match event {
            WindowEvent::CursorMoved { position, .. } => self.placement_input.ignore_position((position.x as f32, position.y as f32)),
            WindowEvent::CursorLeft { .. } if self.placement_input.mode.is_some() => true,
            // Waiting for neutral suppresses *new edits only*. Consuming a
            // camera's left-button release leaves FocusOrbit and its native
            // cursor grab alive until the next click.
            WindowEvent::MouseWheel { .. } | WindowEvent::MouseInput { .. } => {
                self.placement_input.owns_pointer_buttons(self.placer_camera_owns_pointer())
            }
            WindowEvent::KeyboardInput { event: ke, .. } if ke.state == ElementState::Pressed => {
                let PhysicalKey::Code(code) = ke.physical_key else { return false };
                if self.placement_input.mode.is_some() {
                    if code == KeyCode::Escape {
                        self.placement_input.ate_escape = true;
                        self.end_placement_gesture(true, false);
                        self.build.arrange_ready(&self.world);
                        return true;
                    }
                    if !Input::is_modifier(code) {
                        self.end_placement_gesture(false, false);
                    }
                    return false;
                }
                let mods = self.key_mods(ke);
                if mods.ctrl
                    || mods.shift
                    || mods.alt
                    || self.super_held
                    || self.alt_graph
                    || self.build.tool != Tool::ObjectPlacer
                    || !self.build.open
                {
                    return false;
                }
                if self.build.placement_group.enabled {
                    return false;
                }
                let input = Input::key(crate::keybinds::binding_code(code, &ke.logical_key));
                let Some(action) = self.settings.keybinds.placement_action(&input, mods) else {
                    return false;
                };
                if !self.placement_accepts_pointer() {
                    return false;
                }
                if !ke.repeat {
                    self.down.remove(&input);
                    let placer = &mut self.build.object_placer;
                    match action {
                        Action::PlacementLockPosition => {
                            placer.toggle_position_lock(&self.world);
                        }
                        Action::PlacementPreviousAsset | Action::PlacementNextAsset => {
                            let inv = &self.world.inventory;
                            if let Some(next) = placer.sources.next_asset(inv, action == Action::PlacementNextAsset) {
                                placer.sources.choose_member(inv, next);
                            }
                        }
                        _ => return false,
                    }
                    self.egui_ctx.request_repaint();
                }
                true
            }
            _ => false,
        }
    }

    pub(super) fn blur_placement_input(&mut self) {
        self.end_placement_gesture(true, true);
        self.placement_input = PlacementInput::default();
        self.build.placement_aim = Default::default();
    }

    pub(super) fn camera_placement_contact(&self) -> Option<glam::Vec3> {
        if !self.build.open || self.build.tool != Tool::ObjectPlacer {
            return None;
        }
        if self.build.placement_group.enabled {
            self.build.placement_group.contact()
        } else {
            self.build.staged_placer_root().and(self.build.placement_aim.contact)
        }
    }

    pub(super) fn moving_placement_member(&self, index: usize) -> bool {
        self.build.placement_group.active() && self.build.placement_group.contains(&self.world, index)
    }

    pub(super) fn sync_placement_gesture(&mut self) {
        if !self.build.open || self.build.tool != Tool::ObjectPlacer || !self.in_world() || !self.focused || self.world.teleporting {
            self.build.placement_aim = Default::default();
        } else if self.placer_camera_owns_pointer() {
            self.build.placement_aim.camera_down(self.cursor_pos);
            self.build.placement_group_blocked_release();
        }
        if let Some(id) = self.camera.focus_object_id()
            && let Some(idx) = self.world.objects.index_of_uuid(&id)
            && (self.moving_placement_member(idx)
                || self.build.staged_placer_root().is_some_and(|root| {
                    self.world
                        .objects
                        .get(self.world.objects.linkset_root(idx))
                        .is_some_and(|obj| obj.full_id == root)
                }))
        {
            // The pick can precede the simulator's identification of a new
            // root. Keep the current pivot fixed before the next camera tick.
            self.camera.detach_focus_object();
        }
        if self.placement_input.scale_pending {
            if self.build.placement_group.enabled || !self.placement_accepts_pointer() || self.placer_camera_owns_pointer() {
                self.placement_input.scale_pending = false;
            } else if self
                .build
                .object_placer
                .staged_item()
                .is_some_and(|item| self.build.object_placer.scale_available(&self.world, item))
            {
                self.placement_modifiers(false);
            }
        }
        if self.placement_input.mode.is_some() {
            let adjusting = if self.placement_input.group_edit {
                self.build.placement_group.enabled && self.build.group_adjusting()
            } else {
                !self.build.placement_group.enabled && self.build.object_placer.adjusting()
            };
            if !self.placement_world_active() || !adjusting {
                self.end_placement_gesture(true, !self.focused);
            }
        }
    }

    pub(super) fn update_placement_shortcut_labels(&mut self) {
        if self.build.open && self.build.tool == Tool::ObjectPlacer {
            self.build.ui.placement_scale_requested =
                self.placement_input.mode == Some(PlacementAdjustment::Scale) || self.placement_input.scale_pending;
            let label = |action| {
                self.settings
                    .keybinds
                    .get(action)
                    .into_iter()
                    .flatten()
                    .map(|b| b.label())
                    .collect::<Vec<_>>()
                    .join(" / ")
            };
            self.build.ui.placement_cycle_keys = [Action::PlacementPreviousAsset, Action::PlacementNextAsset].map(label);
            self.build.ui.placement_lock_key = label(Action::PlacementLockPosition);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placer_modifiers_upgrade_once_and_finish_before_a_partial_release_can_edit() {
        use ModifierChange::{Finish, Idle, Start, UpgradeToScale};
        use PlacementAdjustment::{Offset, Rotation, Scale};
        let mut state = PlacementInput::default();
        assert_eq!(state.modifier_change(true, false, false), Start(Rotation));
        state.mode = Some(Rotation);
        assert_eq!(state.modifier_change(true, true, false), UpgradeToScale);
        state.mode = Some(Scale);
        assert_eq!(state.modifier_change(true, true, false), Idle);
        assert_eq!(state.modifier_change(false, true, false), Finish { cancel: false });
        state.mode = None;
        assert_eq!(state.modifier_change(false, true, false), Idle);
        assert_eq!(state.modifier_change(false, false, false), Idle);
        assert_eq!(state.modifier_change(false, true, false), Start(Offset));
        state.mode = Some(Offset);
        // Adding Ctrl after moving with Shift also enters Scale.
        assert_eq!(state.modifier_change(true, true, false), UpgradeToScale);
        state.mode = None;
        assert_eq!(state.modifier_change(false, false, false), Idle);
        // Alt (or a foreign native window) cancels the current operation.
        state.mode = Some(Rotation);
        assert_eq!(state.modifier_change(true, false, true), Finish { cancel: true });
        state.mode = None;
        assert_eq!(state.modifier_change(true, false, false), Idle);
    }

    #[test]
    fn placer_pending_scale_accepts_both_modifiers_until_ready_and_never_edits_on_partial_release() {
        for (ctrl, shift) in [(true, false), (false, true)] {
            let mut input = PlacementInput {
                scale_pending: true,
                ..Default::default()
            };
            assert_eq!(
                input.modifier_change(true, true, false),
                ModifierChange::Start(PlacementAdjustment::Scale)
            );
            assert_eq!(input.modifier_change(ctrl, shift, false), ModifierChange::Idle);
            assert!(!input.scale_pending);
            assert_eq!(input.modifier_change(ctrl, shift, false), ModifierChange::Idle);
            assert_eq!(input.modifier_change(false, false, false), ModifierChange::Idle);
            assert_eq!(
                input.modifier_change(true, true, false),
                ModifierChange::Start(PlacementAdjustment::Scale)
            );
        }
    }

    #[test]
    fn placer_camera_receives_button_up_in_every_modifier_release_order() {
        use ModifierChange::Idle;
        for changes in [
            vec![(true, false), (true, true), (true, false), (false, false)],
            vec![(true, true), (false, true), (true, true), (false, false)],
        ] {
            let mut input = PlacementInput::default();
            for (ctrl, shift) in changes {
                // Alt zoom/orbit/pan, including a released Alt while LMB
                // still owns FocusOrbit or its GPU pick has not returned.
                assert_eq!(input.modifier_change(ctrl, shift, true), Idle);
                assert!(!input.owns_pointer_buttons(true));
                assert!(
                    !input.owns_pointer_buttons(false),
                    "even a key-up guard must pass the button release"
                );
            }
            assert_eq!(
                input.modifier_change(true, true, false),
                ModifierChange::Start(PlacementAdjustment::Scale)
            );
            input.mode = Some(PlacementAdjustment::Scale);
            assert!(input.owns_pointer_buttons(false));
            assert!(!input.owns_pointer_buttons(true));
        }
    }

    #[test]
    fn placer_captured_pointer_ignores_drag_and_only_its_stale_return_report() {
        let mut state = PlacementInput {
            mode: Some(PlacementAdjustment::Rotation),
            ..Default::default()
        };
        assert!(state.ignore_position((400., 300.)));
        assert_eq!(state.last_hidden, Some((400., 300.)));
        state.mode = None;
        state.restored = Some(((400., 300.), (220., 185.)));
        assert!(state.ignore_position((400., 300.)));
        assert!(!state.ignore_position((220., 185.)));
        assert!(!state.ignore_position((400., 300.)), "real movement after the warp");
        state.restored = Some(((400., 300.), (220., 185.)));
        assert!(!state.ignore_position((221., 185.)), "a new physical position can arrive first");
    }
}

//! Relative pointer editing of the staged copy. The viewer keeps the actual
//! camera cursor capture and the tool keeps the frozen world-space contact.

use super::{App, MouseMode};
use crate::build::{Mods as BuildMods, Tool, object_placer::PlacementAdjustment};
use crate::keybinds::{Action, Input};
use winit::event::{ElementState, WindowEvent};
use winit::keyboard::{KeyCode, PhysicalKey};

#[derive(Default)]
pub(super) struct PlacementInput {
    mode: Option<PlacementAdjustment>,
    offset_key: Option<KeyCode>,
    brush_right_down: bool,
    group_edit: bool,
    brush_edit: bool,
    line_edit: bool,
    consumed_line_press: bool,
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
        (false, false) => None,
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
        let desired = if self.offset_key.is_some() && !ctrl && !shift {
            Some(PlacementAdjustment::Offset)
        } else {
            chord(ctrl, shift)
        };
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
    fn scene_builder_keyboard_active(&self) -> bool {
        self.in_world()
            && self.build.open
            && self.build.local_mode
            && self.build.tool == Tool::ObjectPlacer
            && self.build.object_placer.sources.picker.is_none()
            && !self.placement_menu_open()
            && !self.world.rlva.has("showinv")
            && !self.world.rlva_drops_picks()
            && self.focused
            && !self.exit_prompt.open
            && self.tp_overlay.is_none()
            && !self.mouselook_capture_enabled()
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
                .is_some_and(|response| {
                    response.layer_id.id != egui::Id::unique(crate::build::ui::INSPECTOR_ID)
                        && !crate::ui::scene_builder::owns_layer(response.layer_id.id)
                })
            && !egui::Popup::is_any_open(&self.egui_ctx)
            && self.egui_ctx.memory(|m| m.top_modal_layer()).is_none()
    }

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
            && !self.placement_object_view()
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
                .is_some_and(|r| {
                    r.layer_id.id != egui::Id::unique(crate::build::ui::INSPECTOR_ID)
                        && !(self.build.local_mode && crate::ui::scene_builder::owns_layer(r.layer_id.id))
                })
            && !egui::Popup::is_any_open(&self.egui_ctx)
            && self.egui_ctx.memory(|m| m.top_modal_layer()).is_none()
    }

    fn placement_accepts_pointer(&self) -> bool {
        self.placement_world_active()
            && self.placement_pointer_inside
            && !self.ui_takes_pointer()
            && !self.cursor_hold.hidden()
            && !self.left_down
            && !self.placement_input.brush_right_down
            && !self.right_drag
            && self.mouse_mode == MouseMode::None
            && !self.numeric_drag.active()
            && !self.clicks.waiting()
            && !self.clicks.scripted()
            && !(self.hud_drag_requested() && self.huds_shown() && self.scene.hud_move_pick(&self.world, self.cursor_pos).is_some())
    }

    fn start_placement_adjustment(&mut self, mode: PlacementAdjustment) -> bool {
        self.build.begin_adjustment_history(&self.world);
        if self.build.arrange_line.is_some() && !self.build.arrange_selecting() {
            self.placement_input.line_edit = self.build.begin_line_adjustment(&self.world, mode);
            return self.placement_input.line_edit;
        }
        if self.build.brush_enabled() && !self.build.arrange_sample_busy() {
            self.placement_input.brush_edit = self.build.begin_brush_adjustment(mode);
            return self.placement_input.brush_edit;
        }
        if self.build.arrange_selecting()
            || self.build.arrange_sample_busy()
            || (!self.build.placement_group.enabled && !(self.build.arrange_placing() || self.build.has_direct_draft()))
        {
            return false;
        }
        self.placement_input.group_edit = self.build.placement_group.enabled;
        if self.placement_input.group_edit {
            self.build.group_begin_adjustment(&self.world, mode)
        } else {
            let started = self.build.object_placer.begin_adjustment(&self.world, mode);
            if !started
                && mode == PlacementAdjustment::Scale
                && let Some(item) = self.build.object_placer.sources.current_item(&self.world)
            {
                self.build
                    .check_draft_resize(&self.world, &self.settings.build, &self.scene, item, std::time::Instant::now());
            }
            started
        }
    }

    fn finish_placement_adjustment(&mut self, cancel: bool) {
        if self.placement_input.line_edit {
            self.build.finish_line_adjustment(&self.world, &self.scene, cancel);
        } else if self.placement_input.brush_edit {
            self.build.finish_brush_adjustment(cancel);
        } else if self.placement_input.group_edit {
            self.build.group_finish_adjustment(cancel);
        } else {
            self.build.object_placer.finish_adjustment(cancel);
        }
        self.build.finish_adjustment_history(&self.world, cancel);
    }

    pub(super) fn end_placement_gesture(&mut self, cancel: bool, lost_focus: bool) {
        if self.placement_input.mode.take().is_none() {
            return;
        }
        let contact = if self.placement_input.line_edit {
            // Restore the screen position at key-down, even when inspecting a saved line from a distance.
            None
        } else if self.placement_input.brush_edit {
            self.build.brush_adjusting_at()
        } else if self.placement_input.group_edit {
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
        self.placement_input.line_edit = false;
        self.placement_input.group_edit = false;
        self.placement_input.brush_edit = false;
        self.build.set_selection_offset_key(false);
        self.placement_input.offset_key = None;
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
        // The camera owns the complete button gesture, including a delayed
        // pick and the interval after Alt goes up but before the button does.
        let camera = self.placer_camera_owns_pointer();
        let unavailable = outside || camera || self.super_held || self.left_down || self.right_drag;
        if camera && self.build.open && self.build.tool == Tool::ObjectPlacer {
            self.build.placement_aim.camera_down(self.cursor_pos);
            self.build.suspend_arrange_pointer();
        }
        if self.build.placement_group.enabled && self.placement_input.mode.is_none() && !self.build.group_can_adjust() {
            return;
        }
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
                    self.placement_input.wait_for_neutral = self.build.placement_group.enabled || self.build.arrange_line.is_some();
                    self.placement_input.scale_pending = !self.build.placement_group.enabled && self.build.arrange_line.is_none();
                }
                return;
            }
            ModifierChange::Start(mode) if self.placement_accepts_pointer() => mode,
            _ => return,
        };
        // Keep the pointer free for Shift-clicking a saved line. A Shift
        // gesture elsewhere still adjusts the active placement as before.
        if self.build.arrange_selecting()
            || (self.build.arrange_line.is_none()
                && !self.build.brush_enabled()
                && self.shift
                && self
                    .build
                    .arrange_over_line_member(&self.world, &self.settings.build, &self.scene, self.cursor_pos))
        {
            return;
        }
        // The last physical cursor move may be newer than the last rendered
        // frame. Freeze the surface under the cursor at the key-down.
        if self.build.placement_group.enabled {
            self.build
                .placement_group_hover(&self.world, &self.settings.build, Some(&self.scene), self.cursor_pos, false);
        } else {
            self.build.arrange_hover(
                &self.world,
                &self.settings.build,
                Some(&self.scene),
                self.cursor_pos,
                BuildMods::default(),
                false,
            );
        }
        if self.start_placement_adjustment(mode) {
            self.build.placement_aim.camera_down(self.cursor_pos);
            self.placement_input.mode = Some(mode);
            self.placement_input.restored = None;
            self.placement_input.scale_pending = false;
            self.placement_input.last_hidden = None;
            self.hold_drag_cursor(self.cursor_pos);
            self.egui_ctx.request_repaint();
        } else if mode == PlacementAdjustment::Scale
            && !self.build.placement_group.enabled
            && !self.build.brush_enabled()
            && self.build.arrange_line.is_none()
        {
            self.placement_input.scale_pending = true;
        }
    }

    /// The local editor owns ordinary viewport clicks in all four tools.
    /// Alt still owns a complete native camera drag.
    pub(super) fn placement_object_view(&self) -> bool {
        self.object_view
            && !(self.build.open && self.build.tool == Tool::ObjectPlacer && (self.build.arrange_selecting() || self.build.local_mode))
    }

    pub(super) fn placer_camera_owns_pointer(&self) -> bool {
        self.alt
            || self.alt_graph
            || self.placement_object_view()
            || self.right_drag
            || self.mouse_mode != MouseMode::None
            || self.clicks.waiting_for_camera()
    }

    pub(super) fn placement_motion(&mut self, (dx, dy): (f64, f64)) -> bool {
        let Some(mode) = self.placement_input.mode else { return false };
        if self.placer_camera_owns_pointer() {
            self.end_placement_gesture(false, false);
            return false;
        }
        if dx != 0.0 || dy != 0.0 {
            let ppp = self.egui_ctx.pixels_per_point().max(0.1);
            let (dx, dy) = (dx as f32 / ppp, dy as f32 / ppp);
            if self.placement_input.line_edit {
                self.build.line_adjust_by(dx, dy);
            } else if self.placement_input.brush_edit {
                self.build.brush_adjust_by(dx, dy);
            } else if self.placement_input.group_edit {
                self.build.group_adjust_by(mode, dx, dy);
            } else {
                self.build.object_placer.adjust_by(&self.world, mode, dx, dy);
            }
            self.egui_ctx.request_repaint();
        }
        true
    }

    /// Sample both ends of a plain viewport click. The native RMB recognizer
    /// still owns camera drags, and HUDs and menus retain their own clicks.
    pub(super) fn line_back_target(&self, over_ui: bool) -> bool {
        !over_ui
            && self.build.arrange_line.as_ref().is_some_and(|line| line.can_back_out())
            && !self.placement_pointer_blocked()
            && self.placement_world_active()
            && !self.placer_camera_owns_pointer()
            && !self.left_down
            && !self.ctrl
            && !self.shift
            && !self.super_held
            && !(self.huds_shown() && self.scene.hud_edit_pick(&self.world, self.cursor_pos).is_some())
    }

    /// A brush erase stroke owns its release even if the pointer crosses the panel
    /// or a modifier changes in the meantime.
    pub(super) fn brush_right_button(&mut self, pressed: bool, over_ui: bool) -> bool {
        if !pressed {
            let held = std::mem::take(&mut self.placement_input.brush_right_down);
            if held {
                if !over_ui && self.placement_world_active() && !self.placer_camera_owns_pointer() && !self.placement_pointer_blocked() {
                    self.build
                        .brush_erase_last_point(&self.world, &self.settings.build, &self.scene, self.cursor_pos);
                }
                self.build.end_brush_erase();
            }
            return held;
        }
        if self.placement_input.brush_right_down {
            return true;
        }
        if self.build.brush_enabled()
            && !over_ui
            && self.hud_drag.is_none()
            && !self.placement_pointer_blocked()
            && self.placement_world_active()
            && self.context_menu.is_none()
            && !self.placer_camera_owns_pointer()
            && !self.ctrl
            && !self.shift
            && !self.super_held
            && !(self.huds_shown() && self.scene.hud_click_pick(&self.world, self.cursor_pos).is_some())
        {
            self.placement_input.brush_right_down = true;
            if !self.left_down {
                self.build
                    .brush_erase_press(&self.world, &self.settings.build, &self.scene, self.cursor_pos);
            }
            self.egui_ctx.request_repaint();
            return true;
        }
        false
    }

    /// Runs before egui and the world shortcut table. Raw pointer motion
    /// belongs to the adjustment, and a click under the held chord never
    /// enters the delayed GPU world-pick queue.
    pub(super) fn placement_input_event(&mut self, event: &WindowEvent, outside: bool) -> bool {
        // Some platforms report the physical Alt key before ModifiersChanged.
        // Give up a precision drag on either notification, before the native
        // camera can receive its first button or motion event.
        let alt_press = matches!(event, WindowEvent::KeyboardInput { event: key, .. }
            if key.state == ElementState::Pressed && matches!(key.physical_key, PhysicalKey::Code(KeyCode::AltLeft | KeyCode::AltRight)));
        if !outside && self.placement_input.mode.is_some() && (alt_press || self.placer_camera_owns_pointer()) {
            self.end_placement_gesture(false, false);
        }
        // Freeze only the placement ray. Native camera input retains both
        // button edges, its focus target and its own cursor restitution.
        if !outside && self.build.open && self.build.tool == Tool::ObjectPlacer {
            let camera = self.placer_camera_owns_pointer() || self.placement_input.mode.is_some();
            let wheel = matches!(
                event,
                WindowEvent::MouseWheel { .. } | WindowEvent::PinchGesture { .. } | WindowEvent::PanGesture { .. }
            );
            if camera || (wheel && !self.ui_takes_pointer()) {
                self.build.placement_aim.camera_down(self.cursor_pos);
            }
            if let WindowEvent::CursorMoved { position, .. } = event {
                self.build.placement_aim.pointer((position.x as f32, position.y as f32), camera);
            }
        }
        if !outside
            && self.placement_input.mode.is_some()
            && !self.placement_input.brush_edit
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
        if let WindowEvent::MouseInput {
            state,
            button: winit::event::MouseButton::Left,
            ..
        } = event
        {
            if *state == ElementState::Released && std::mem::take(&mut self.placement_input.consumed_line_press) {
                return true;
            }
            if *state == ElementState::Pressed && self.placement_input.line_edit {
                if self.build.line_adjustment_moved()
                    || self.placement_input.mode == Some(PlacementAdjustment::Scale)
                    || self.placement_input.offset_key.is_some()
                {
                    self.placement_input.consumed_line_press = true;
                    return true;
                }
                // Give a stationary modified click back to the line picker/back-out handler.
                self.end_placement_gesture(false, false);
            }
        }
        if self.placement_input.brush_right_down
            && !self.left_down
            && matches!(
                event,
                WindowEvent::MouseInput {
                    button: winit::event::MouseButton::Left,
                    ..
                }
            )
        {
            return true;
        }
        if outside || self.exit_prompt.open {
            return false;
        }
        if let WindowEvent::KeyboardInput { event: key, .. } = event
            && key.state == ElementState::Pressed
            && !self.super_held
            && !self.alt_graph
            && self.scene_builder_keyboard_active()
            && let PhysicalKey::Code(code) = key.physical_key
        {
            let input = Input::key(crate::keybinds::binding_code(code, &key.logical_key));
            if let Some(choice) = self
                .settings
                .keybinds
                .placement_action(&input, self.key_mods(key))
                .and_then(crate::build::SceneBuilderTool::from_action)
            {
                // Reserve this press before gestures and chat auto-focus, including
                // disabled tools. Releases still reach the ordinary held-key cleanup.
                self.down.remove(&input);
                self.check_temp_run();
                if !key.repeat && self.build.scene_builder_tool_available(&self.world, choice) {
                    self.end_placement_gesture(false, false);
                    self.build.set_scene_builder_tool(&self.world, choice);
                    self.egui_ctx.request_repaint();
                }
                return true;
            }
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
        if let WindowEvent::KeyboardInput { event: key, .. } = event
            && key.state == ElementState::Released
            && let PhysicalKey::Code(code) = key.physical_key
            && self.placement_input.offset_key == Some(code)
        {
            self.placement_input.offset_key = None;
            self.build.set_selection_offset_key(false);
            self.end_placement_gesture(false, false);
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
                    if self.placement_input.offset_key == Some(code) {
                        return true;
                    }
                    if code == KeyCode::Escape {
                        self.placement_input.ate_escape = true;
                        let stay_in_tool = self.placement_input.brush_edit || self.placement_input.line_edit;
                        self.end_placement_gesture(true, false);
                        if stay_in_tool {
                            return true;
                        }
                        if self.build.local_mode {
                            self.build.enter_arrange_select(&self.world);
                        } else {
                            self.build.arrange_ready(&self.world);
                        }
                        return true;
                    }
                    if !Input::is_modifier(code) {
                        self.end_placement_gesture(false, false);
                    }
                    return false;
                }
                let mods = self.key_mods(ke);
                if Input::is_modifier(code)
                    || mods.ctrl
                    || mods.shift
                    || mods.alt
                    || self.super_held
                    || self.alt_graph
                    || self.build.tool != Tool::ObjectPlacer
                    || !self.build.open
                {
                    return false;
                }
                let input = Input::key(crate::keybinds::binding_code(code, &ke.logical_key));
                let Some(action) = self.settings.keybinds.placement_action(&input, mods) else {
                    return false;
                };
                if action == Action::PlacementOffset && self.build.local_carry_active() && !self.ui_takes_pointer() {
                    self.placement_input.offset_key = Some(code);
                    self.build.set_selection_offset_key(true);
                    return true;
                }
                if (self.build.placement_group.enabled && action != Action::PlacementOffset) || !self.placement_accepts_pointer() {
                    return false;
                }
                if action == Action::PlacementOffset {
                    if ke.repeat
                        || !(self.build.arrange_placing()
                            || self.build.has_direct_draft()
                            || self.build.arrange_line.is_some()
                            || self.build.group_can_adjust())
                    {
                        return false;
                    }
                    self.placement_input.offset_key = Some(code);
                    self.placement_modifiers(false);
                    let started = self.placement_input.mode == Some(PlacementAdjustment::Offset);
                    if !started {
                        self.placement_input.offset_key = None;
                    }
                    return started;
                }
                if !ke.repeat {
                    self.down.remove(&input);
                    let cycle = match action {
                        Action::PlacementLockPosition => None,
                        Action::PlacementPreviousAsset => Some(false),
                        Action::PlacementNextAsset => Some(true),
                        _ => return false,
                    };
                    self.build.placement_source_key(&self.world, cycle);
                    self.egui_ctx.request_repaint();
                }
                true
            }
            _ => false,
        }
    }

    pub(super) fn blur_placement_input(&mut self) {
        self.build.end_brush_erase();
        self.end_placement_gesture(true, true);
        self.placement_input = PlacementInput::default();
        self.build.placement_aim = Default::default();
    }

    pub(super) fn sync_placement_gesture(&mut self) {
        if !self.build.open || self.build.tool != Tool::ObjectPlacer || !self.in_world() || !self.focused || self.world.teleporting {
            self.build.placement_aim = Default::default();
        } else if self.placer_camera_owns_pointer() {
            self.build.placement_aim.camera_down(self.cursor_pos);
            self.build.suspend_arrange_pointer();
        }
        if self.placement_input.scale_pending {
            if self.build.placement_group.enabled || !self.placement_accepts_pointer() || self.placer_camera_owns_pointer() {
                self.placement_input.scale_pending = false;
            } else if self
                .build
                .object_placer
                .sources
                .current_item(&self.world)
                .is_some_and(|item| self.build.object_placer.scale_available(&self.world, item))
            {
                self.placement_modifiers(false);
            }
        }
        if self.placement_input.mode.is_some() {
            let adjusting = if self.placement_input.line_edit {
                self.build.line_adjusting() && !self.build.active_line_publishing()
            } else if self.placement_input.brush_edit {
                self.build.brush_enabled() && self.build.brush_adjusting_at().is_some()
            } else if self.placement_input.group_edit {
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
            let lock = label(Action::PlacementLockPosition);
            self.build.ui.placement_lock_key = if lock.is_empty() {
                aurora_i18n::tr!("placer-lock-position").into()
            } else {
                lock
            };
            let alternate = label(Action::PlacementOffset);
            let shift = Input::key(KeyCode::ShiftLeft).label();
            self.build.ui.placement_offset_key = if alternate.is_empty() {
                shift
            } else {
                format!("{shift} / {alternate}")
            };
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
        state.offset_key = Some(KeyCode::KeyV);
        assert_eq!(state.modifier_change(false, false, false), Start(Offset));
        state.mode = Some(Offset);
        state.offset_key = None;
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

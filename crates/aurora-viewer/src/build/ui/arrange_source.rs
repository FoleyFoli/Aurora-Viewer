//! Shared source controls and placement preferences.
use super::{BuildTool, Palette, World, single_line, widgets};
use aurora_i18n::tr;

/// These controls run in a right-to-left row, with the eyedropper at its right.
pub(super) fn sample_buttons(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, world: &World, highlights: &mut bool) {
    const SIDE: f32 = 24.;
    let sampling = tool.arrange_sample_busy();
    let can_pick = !world.rlva.has("showinv") && !world.rlva_drops_picks();
    if ui
        .add_enabled_ui(can_pick, |ui| {
            widgets::icon_toggle_sized(ui, p, "color-picker", tr!("arrange-pick"), sampling, SIDE)
        })
        .inner
    {
        if sampling {
            tool.arrange_sample_cancel();
        } else {
            tool.arrange_sample_begin(world);
        }
    }
    let (icon, tip) = if *highlights {
        ("eye-filled", tr!("placer-hide-highlights"))
    } else {
        ("eye-off", tr!("placer-show-highlights"))
    };
    if widgets::icon_toggle_sized(ui, p, icon, tip, *highlights, SIDE) {
        *highlights = !*highlights;
    }
}

pub(super) fn toolbar(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, world: &World, highlights: &mut bool) {
    tool.arrange_selection_summary(world);
    let editing = tool.placement_group.enabled;
    let placing = tool.arrange_placing();
    let sampling = tool.arrange_sample_busy();
    let state = if sampling {
        tr!("arrange-sampling")
    } else if tool.arrange_selecting() {
        tr!("arrange-selecting")
    } else if placing {
        if tool.object_placer.position_locked() {
            tr!("arrange-position-held")
        } else {
            tr!("arrange-following-cursor")
        }
    } else if editing {
        tr!("arrange-editing")
    } else {
        tr!("arrange-ready")
    };
    let permitted = !world.rlva.has("showinv");
    let line_number = tool
        .active_line_id()
        .filter(|_| tool.arrange_line.as_ref().is_some_and(|line| !line.drawing))
        .and_then(|id| tool.draft_book.as_ref()?.line(id))
        .map(|line| line.number);
    ui.horizontal(|ui| {
        if let Some(number) = line_number {
            ui.strong(tr!("arrange-editing-line", number = number.to_string()));
        } else {
            ui.strong(state);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            selection_options(ui, p, tool, world);
            sample_buttons(ui, p, tool, world, highlights);
        });
    });
    let source_name = if permitted {
        tool.object_placer
            .sources
            .current_item(world)
            .map(|id| super::model::label(&world.inventory, id))
    } else {
        None
    };
    if !tool.local_mode {
        single_line(ui, &tr!("arrange-source-line", name = source_name.unwrap_or("—")), false, 20.);
    }
    selection_info(ui, tool, world);
}

pub(super) fn selection_info(ui: &mut egui::Ui, tool: &mut BuildTool, world: &World) {
    tool.arrange_selection_summary(world);
    tool.refresh_arrange_costs(world, std::time::Instant::now());
    let roots = tool.placement_group.roots();
    let mut local = tool.selected_draft_ids();
    local.sort_unstable();
    local.dedup();
    let count = roots.len() + local.len();
    if count == 0 {
        return;
    }
    let caption = (count == 1)
        .then(|| roots.first().and_then(|id| tool.props.get(id)))
        .flatten()
        .map(|object| object.name.as_str())
        .filter(|name| !name.is_empty())
        .map(|name| tr!("arrange-selection-line", name = name))
        .unwrap_or_else(|| tr!("inspect-selected-count", count = count));
    let (known, unknown) = tool.arrange_selection_li(world, &local);
    let impact = if unknown == count {
        tr!("arrange-selection-li-unknown").to_owned()
    } else if unknown > 0 {
        tr!("arrange-selection-li-partial", known = known, unknown = unknown)
    } else if local.is_empty() {
        tr!("arrange-selection-li-complete", known = known)
    } else {
        tr!("arrange-selection-li-estimate", known = known)
    };
    single_line(ui, &format!("{impact}  ·  {caption}"), false, 20.);
}

pub(super) fn selection_options(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, world: &World) {
    let width = widgets::action_button_fit(ui, "adjustments-horizontal-filled", tr!("common-advanced")).min(ui.available_width());
    let button = widgets::action_button_compact(
        ui,
        p,
        "adjustments-horizontal-filled",
        tr!("common-advanced"),
        widgets::ActionKind::Flat,
        egui::vec2(width, 24.),
        true,
    )
    .on_hover_text(tr!("scene-advanced-settings"));
    egui::Popup::menu(&button).show(|ui| {
        ui.set_min_width(220.);
        ui.strong(tr!("arrange-placement"));
        stable_ground(ui, p, tool);
        ui.horizontal(|ui| {
            let label = ui.label(tr!("scene-max-slope"));
            if ui
                .add(
                    egui::DragValue::new(&mut tool.object_placer.max_slope_degrees)
                        .range(0.0..=90.)
                        .fixed_decimals(0)
                        .suffix("°"),
                )
                .labelled_by(label.id)
                .changed()
            {
                tool.line_setting_changed();
            }
        });
        widgets::divider(ui, p);
        ui.strong(tr!("scene-advanced-assets"));
        ui.add_enabled_ui(tool.object_placer.max_li.is_none(), |ui| {
            widgets::checkbox(ui, p, &mut tool.object_placer.allow_unmeasured, tr!("placer-allow-unknown"))
        })
        .inner
        .on_hover_text(tr!("placer-allow-tip"));
        widgets::divider(ui, p);
        ui.strong(tr!("scene-advanced-selection"));
        let mut shared = tool.placement_group.shared;
        if widgets::checkbox(ui, p, &mut shared, tr!("placer-group-shared"))
            .on_hover_text(tr!("placer-group-ownership"))
            .changed()
        {
            tool.placement_group_change_scope(world, shared);
        }
    });
}

fn stable_ground(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool) {
    use crate::build::placer_surface::SurfaceMode;
    let mode = if tool.arrange_selecting() {
        tool.placement_group_input.surface.unwrap_or(tool.object_placer.mode)
    } else {
        tool.arrange_line
            .as_ref()
            .and_then(|line| line.surface)
            .unwrap_or(tool.object_placer.mode)
    };
    let mut stable = if tool.brush_enabled() {
        tool.arrange_brush.stable_ground
    } else if mode == SurfaceMode::Terrain {
        tool.object_placer.stable_terrain
    } else {
        mode == SurfaceMode::Stable
    };
    if widgets::checkbox(ui, p, &mut stable, tr!("arrange-stable-ground")).changed() {
        // One placement preference, applied to each tool's existing surface model.
        let scene_mode = if stable { SurfaceMode::Stable } else { SurfaceMode::Scene };
        if tool.object_placer.mode.scene() {
            tool.object_placer.mode = scene_mode;
        }
        tool.object_placer.stable_terrain = stable;
        tool.arrange_brush.stable_ground = stable;
        if let Some(line) = tool.arrange_line.as_mut()
            && line.surface.is_some_and(SurfaceMode::scene)
        {
            line.surface = Some(scene_mode);
        }
        if tool.placement_group_input.surface.is_some_and(SurfaceMode::scene) {
            tool.placement_group_input.surface = Some(scene_mode);
        }
        tool.line_setting_changed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlight_button_is_left_of_eyedropper_and_keeps_its_own_state() {
        let ctx = egui::Context::default();
        let palette = crate::theme::Theme::default().palette();
        let world = World::new(std::sync::Arc::new(crate::scene::avatar::AvatarLibrary::load()));
        let mut tool = BuildTool::default();
        let mut highlights = true;
        let mut frame = |events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320., 120.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            sample_buttons(ui, &palette, &mut tool, &world, &mut highlights);
                        });
                    });
                },
            );
            let mut buttons = output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Rect(r) if r.rect.size() == egui::Vec2::splat(24.) => Some(r.rect),
                    _ => None,
                })
                .collect::<Vec<_>>();
            buttons.sort_by(|a, b| a.left().total_cmp(&b.left()));
            output.textures_delta.clear();
            (buttons, highlights, tool.arrange_sample_busy())
        };
        let (buttons, _, _) = frame(vec![]);
        let [eye, picker] = buttons.as_slice() else {
            panic!("expected two 24-point controls")
        };
        assert!(eye.right() <= picker.left());
        assert_eq!(eye.center().y, picker.center().y);
        for (pos, visible, armed) in [
            (eye.center(), false, false),
            (picker.center(), false, true),
            (eye.center(), true, true),
            (picker.center(), true, false),
        ] {
            frame(vec![egui::Event::PointerMoved(pos)]);
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            frame(vec![button(true)]);
            let (_, highlights, sampling) = frame(vec![button(false)]);
            assert_eq!((highlights, sampling), (visible, armed));
        }
    }
}

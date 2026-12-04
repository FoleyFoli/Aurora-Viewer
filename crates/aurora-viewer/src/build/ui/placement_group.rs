//! Place inventory assets or reposition existing world objects in the same Build panel.
use super::{Unit, number_row, precision};
use crate::{
    build::{
        BuildTool,
        object_placer::{MAX_SCALE_PERCENT, MIN_SCALE_PERCENT},
        placement_group::GroupIssue,
        placer_surface::SurfaceMode,
    },
    scene::Scene,
    theme::Palette,
    ui::widgets,
    world::World,
};
use aurora_i18n::tr;

pub(super) fn panel(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, world: &World, scene: &Scene) {
    // Let the entire selection view scroll at short heights. A selected count,
    // the two filters and every action stay in the same slot between edits.
    let width = widgets::scrolled_width(ui).max(1.);
    egui::ScrollArea::vertical()
        .id_salt("build-placement-selection")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_max_width(width);
            let can_scale = tool.group_scale_available(world, std::time::Instant::now());
            let count = tool.placement_group.count();
            if !tool.local_mode {
                ui.weak(if tool.placement_group.active() {
                    tr!("placer-group-selection-hint")
                } else {
                    tool.arrange_cursor_hint()
                });
                widgets::divider(ui, p);
            }
            if surface_options(ui, p, tool) && count > 0 && tool.begin_group_panel_edit(world) {
                tool.placement_group.align();
            }
            let selected = tool.placement_group.count() > 0;
            let can_scale = selected && can_scale;
            let g = &tool.placement_group;
            let (offset, restore_offset) = number_row(
                ui,
                tr!("placer-offset-amount"),
                f64::from(g.offset),
                Unit::Metres,
                -128.0..=128.0,
                selected,
                "",
                Some((p, tr!("scene-restore-offset"), selected && g.offset != 0.)),
            );
            let offset = if restore_offset { Some(0.) } else { offset };
            let rotation = number_row(
                ui,
                tr!("placer-rotation"),
                f64::from(g.rotation),
                Unit::Degrees,
                -360.0..=360.0,
                selected,
                "",
                None,
            )
            .0;
            let scale = number_row(
                ui,
                tr!("common-scale"),
                f64::from(g.scale) * 100.,
                Unit::Percent,
                f64::from(MIN_SCALE_PERCENT)..=f64::from(MAX_SCALE_PERCENT),
                can_scale,
                tr!("placer-group-scale-help"),
                None,
            )
            .0;
            if (offset.is_some() || rotation.is_some() || scale.is_some()) && tool.begin_group_panel_edit(world) {
                if let Some(value) = offset {
                    tool.placement_group.offset = value as f32;
                }
                if let Some(value) = rotation {
                    tool.placement_group.rotation = value as f32;
                }
                if let Some(value) = scale {
                    tool.placement_group.scale = value as f32 / 100.;
                }
            }
            if ui
                .add_enabled_ui(selected, |ui| widgets::flat_button(ui, p, tr!("placer-random-rotation")))
                .inner
                .on_hover_text(tr!("placer-group-random-once"))
                .clicked()
                && tool.begin_group_panel_edit(world)
            {
                tool.placement_group.randomize_rotation();
            }
            let range = &mut tool.placement_group_input.scale_range;
            let random_scale = random_scale_row(ui, p, range, can_scale);
            let [min, max] = *range;
            if random_scale && tool.begin_group_panel_edit(world) {
                tool.placement_group.randomize_scale(min, max);
            }
            widgets::divider(ui, p);
            let active = tool.placement_group.active();
            let carrying = tool.placement_group_input.carrying();
            ui.horizontal_wrapped(|ui| {
                if group_action(ui, p, tr!("placer-group-move"), selected && !carrying) {
                    tool.begin_group_carry(world);
                }
                if group_action(ui, p, tr!("common-apply"), tool.group_can_apply()) {
                    tool.apply_group_panel(world, scene);
                }
                if group_action(ui, p, tr!("common-cancel"), active || carrying) {
                    tool.cancel_group_gesture();
                }
            });
            if let Some(issue) = tool.placement_group.issue {
                if tool.local_mode {
                    super::status_icon(ui, p, issue.message());
                } else {
                    ui.colored_label(p.amber, issue.message());
                }
            } else if carrying && !tool.local_mode {
                ui.weak(tr!("placer-group-carry-hint"));
            } else if active && !tool.local_mode {
                ui.weak(tr!("placer-group-apply-hint"));
            }
        });
}

pub(super) fn surface_options(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool) -> bool {
    let mut surface = tool.placement_group_input.surface;
    ui.horizontal_wrapped(|ui| {
        widgets::radio_value(ui, p, &mut surface, None, tr!("placer-group-free"));
        let scene_mode = if surface == Some(SurfaceMode::Stable) || surface.is_none() && tool.object_placer.mode == SurfaceMode::Stable {
            SurfaceMode::Stable
        } else {
            SurfaceMode::Scene
        };
        widgets::radio_value(ui, p, &mut surface, Some(scene_mode), tr!("placer-scene"));
        widgets::radio_value(ui, p, &mut surface, Some(SurfaceMode::Terrain), tr!("placer-terrain"));
    });
    let mut follow = tool.placement_group_input.follow_slope;
    if super::alignment(ui, p, &mut follow) {
        surface.get_or_insert(tool.object_placer.mode);
    }
    if surface != tool.placement_group_input.surface || follow != tool.placement_group_input.follow_slope {
        tool.placement_group_input.surface = surface;
        tool.placement_group_input.follow_slope = follow;
        return true;
    }
    false
}

/// Reserve each button's full width before egui decides whether it fits this row.
fn group_action(ui: &mut egui::Ui, p: &Palette, title: &str, enabled: bool) -> bool {
    let text = ui.painter().layout_no_wrap(title.into(), widgets::control_font(ui, 12.), p.ink);
    let size = egui::vec2(text.size().x + 2. * ui.spacing().button_padding.x, ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.add_enabled_ui(enabled, |ui| widgets::flat_button_sized(ui, p, title, size))
            .inner
            .clicked()
    })
    .inner
}

fn random_scale_row(ui: &mut egui::Ui, p: &Palette, range: &mut [u16; 2], enabled: bool) -> bool {
    // Keep range editing separate from applying random values. One click draws
    // one new factor for the formation and preserves every linkset's shape.
    ui.add_enabled_ui(enabled, |ui| {
        let title = tr!("placer-random-scale");
        let button = |ui: &mut egui::Ui| {
            widgets::flat_button(ui, p, title)
                .on_hover_text(tr!("placer-group-random-once"))
                .clicked()
        };
        let label_width = ui
            .painter()
            .layout_no_wrap(title.into(), egui::TextStyle::Button.resolve(ui.style()), p.ink)
            .size()
            .x
            + 2. * ui.spacing().button_padding.x;
        let field_width = precision::width(ui);
        let mut fields = |ui: &mut egui::Ui| {
            let gap = ui.spacing().item_spacing.x;
            let separator = ui
                .painter()
                .layout_no_wrap("–".into(), egui::TextStyle::Body.resolve(ui.style()), p.muted)
                .size()
                .x;
            let width = ((ui.available_width() - 2. * gap - separator) * 0.5).clamp(1., precision::width(ui));
            let [min, max] = *range;
            let a = precision::field_sized(
                ui,
                width,
                f64::from(min),
                Unit::Percent,
                f64::from(MIN_SCALE_PERCENT)..=f64::from(MAX_SCALE_PERCENT),
                precision::Caption::Name(tr!("placer-group-min-scale")),
            );
            ui.weak("–");
            let b = precision::field_sized(
                ui,
                width,
                f64::from(max),
                Unit::Percent,
                f64::from(MIN_SCALE_PERCENT)..=f64::from(MAX_SCALE_PERCENT),
                precision::Caption::Name(tr!("placer-group-max-scale")),
            );
            if let Some(a) = a {
                range[0] = a as u16;
                range[1] = range[1].max(range[0]);
            }
            if let Some(b) = b {
                range[1] = b as u16;
                range[0] = range[0].min(range[1]);
            }
        };
        if ui.available_width() >= label_width + 2. * field_width + 5. * ui.spacing().item_spacing.x {
            ui.horizontal(|ui| {
                let clicked = button(ui);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(
                            2. * field_width + 2. * ui.spacing().item_spacing.x + ui.text_style_height(&egui::TextStyle::Body),
                            0.,
                        ),
                        egui::Layout::left_to_right(egui::Align::Center),
                        &mut fields,
                    )
                });
                clicked
            })
            .inner
        } else {
            let clicked = button(ui);
            ui.horizontal(fields);
            clicked
        }
    })
    .inner
}

impl GroupIssue {
    pub(crate) fn message(self) -> &'static str {
        match self {
            GroupIssue::Selection => tr!("placer-group-selection-issue"),
            GroupIssue::AwaitingEcho => tr!("placer-group-awaiting-echo"),
            GroupIssue::Permission => tr!("placer-group-permission-issue"),
            GroupIssue::Changed => tr!("placer-group-changed-issue"),
            GroupIssue::Surface => tr!("placer-group-surface-issue"),
            GroupIssue::Parcel => tr!("placer-group-parcel-issue"),
            GroupIssue::Scale => tr!("placer-group-scale-help"),
            GroupIssue::Region => tr!("placer-group-region-issue"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_builder_upright_enables_a_free_selection_surface_without_changing_its_orientation_preference() {
        let ctx = egui::Context::default();
        let palette = crate::theme::Theme::default().palette();
        let mut tool = BuildTool::default();
        tool.placement_group_input.surface = None;
        tool.placement_group_input.follow_slope = false;
        tool.object_placer.mode = SurfaceMode::Stable;
        let mut frame = |events| {
            let mut changed = false;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(320.);
                    changed = surface_options(ui, &palette, &mut tool);
                },
            );
            let upright = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.job.text == tr!("placer-upright") => Some(text.pos + text.galley.size() * 0.5),
                    _ => None,
                })
                .unwrap();
            output.textures_delta.clear();
            (
                changed,
                tool.placement_group_input.surface,
                tool.placement_group_input.follow_slope,
                upright,
            )
        };
        let (_, surface, follow, point) = frame(Vec::new());
        assert_eq!(surface, None);
        assert!(!follow);
        frame(vec![egui::Event::PointerMoved(point)]);
        let click = |pressed| egui::Event::PointerButton {
            pos: point,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(vec![click(true)]);
        let (changed, surface, follow, _) = frame(vec![click(false)]);
        assert!(changed);
        assert_eq!(surface, Some(SurfaceMode::Stable));
        assert!(!follow);
    }
}

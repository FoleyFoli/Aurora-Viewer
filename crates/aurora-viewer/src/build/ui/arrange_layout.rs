//! The Select, Place, Line and Brush controls occupy the same row in the Build floater.
use super::{BuildTool, Palette, Unit, World, precision, widgets};
use crate::build::{
    arrange_line::{Draft, LineMode, MAX_ROOTS},
    placer_surface::SurfaceMode,
};
use crate::scene::Scene;
use aurora_i18n::tr;

pub(super) fn layout(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, world: &World) {
    let line = tool.arrange_line.is_some();
    let brush = tool.brush_enabled();
    let inventory = tool.object_placer.sources.current_item(world).is_some();
    let saved_lines = tool.draft_book.as_ref().is_some_and(|b| b.lines().next().is_some());
    let selected = !tool.local_mode && (2..=MAX_ROOTS).contains(&tool.placement_group.count());
    let mut chosen = if tool.arrange_selecting() {
        0
    } else if line {
        2
    } else if brush {
        3
    } else {
        1
    };
    let ongoing = tool.arrange_batch_active() || tool.arrange_sample_busy() || (tool.preparing_previews() && !tool.auto_preparing());
    let can_switch = !tool.arrange_placing() || tool.draft_inventory_input();
    let options = [
        (tr!("arrange-tool-select"), true),
        (tr!("arrange-direct-layout"), !ongoing),
        (
            tr!("arrange-line-layout"),
            !ongoing && (line || inventory || selected || saved_lines) && can_switch && (!tool.placement_group.active() || line),
        ),
        (
            tr!("arrange-brush-layout"),
            !ongoing && can_switch && (inventory || tool.draft_book.as_ref().is_some_and(|b| b.brush_entries().next().is_some())),
        ),
    ];
    if widgets::segmented(ui, p, &mut chosen, &options) {
        if chosen == 0 {
            tool.enter_arrange_select(world);
            return;
        }
        let editing_line = tool.arrange_selecting() && tool.active_line_id().is_some();
        tool.leave_arrange_select();
        if tool.draft_inventory_input() && tool.arrange_placing() {
            tool.arrange_ready(world);
        }
        if chosen != 2 {
            tool.cancel_arrange_line();
        }
        if chosen != 3 {
            tool.set_brush_enabled(world, false);
        }
        match chosen {
            2 if !editing_line => tool.begin_arrange_line(world),
            3 => tool.set_brush_enabled(world, true),
            _ => {}
        }
    }
}

fn line_hint(d: &Draft) -> &'static str {
    if d.mode == LineMode::Legacy {
        return tr!("arrange-saved-line-help");
    }
    if !d.drawing {
        return tr!("arrange-line-edit-hint");
    }
    match (d.mode, d.points.len()) {
        (_, 0) => tr!("arrange-line-start-hint"),
        (LineMode::Straight, _) => tr!("arrange-line-end-hint"),
        (LineMode::Complex, 1) => tr!("arrange-line-first-handle-hint"),
        (LineMode::Complex, 2) => tr!("arrange-line-second-handle-hint"),
        (LineMode::Complex, _) => tr!("arrange-line-end-hint"),
        (LineMode::Continuous, n) if n >= 3 && n % 2 == 1 => tr!("arrange-line-next-handle-hint"),
        (_, n) if n % 2 == 1 => tr!("arrange-line-bend-hint"),
        _ => tr!("arrange-line-deadzone-hint"),
    }
}

fn mode_picker(ui: &mut egui::Ui, tool: &mut BuildTool, world: &World, inventory: bool) {
    let current = tool.arrange_line.as_ref().unwrap().mode;
    ui.add_enabled_ui(inventory, |ui| {
        ui.horizontal_wrapped(|ui| {
            for (mode, name) in [
                (LineMode::Straight, tr!("arrange-line-straight")),
                (LineMode::Curve, tr!("arrange-line-curve")),
                (LineMode::Complex, tr!("arrange-line-complex")),
                (LineMode::Continuous, tr!("arrange-line-continuous")),
            ] {
                if ui
                    .selectable_label(current == mode, name)
                    .on_hover_text(tr!("arrange-line-mode-help"))
                    .clicked()
                    && current != mode
                {
                    tool.set_line_mode(world, mode);
                }
            }
        });
    });
}

fn pose_field(ui: &mut egui::Ui, label: &str, hint: &str, value: &mut f32, unit: Unit, range: std::ops::RangeInclusive<f64>) -> bool {
    ui.horizontal(|ui| {
        let r = ui.label(label).on_hover_text(hint);
        if let Some(next) = precision::field(ui, (*value).into(), unit, range, r.id) {
            *value = next as f32;
            return true;
        }
        false
    })
    .inner
}

pub(super) fn line_panel(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, world: &World, scene: &Scene) {
    tool.line_refresh(world, scene);
    let selection = tool.arrange_selecting();
    if tool.draft_book.is_some() && tool.arrange_line.is_some() {
        let mut lines: Vec<_> = tool
            .draft_book
            .iter()
            .flat_map(|b| b.lines())
            .map(|line| (line.number, line.id))
            .collect();
        lines.sort_unstable();
        let active = tool.active_line_id();
        let current = lines.iter().find(|(_, id)| Some(*id) == active).map(|(n, _)| *n);
        ui.horizontal_wrapped(|ui| {
            if !selection && !lines.is_empty() {
                egui::ComboBox::from_id_salt("arrange-saved-lines")
                    .selected_text(current.map_or_else(
                        || tr!("arrange-saved-lines").to_string(),
                        |n| tr!("arrange-line-number", number = n.to_string()),
                    ))
                    .show_ui(ui, |ui| {
                        for (number, id) in lines {
                            if ui
                                .selectable_label(Some(id) == active, tr!("arrange-line-number", number = number.to_string()))
                                .clicked()
                            {
                                tool.select_saved_line(world, id);
                            }
                        }
                    });
            }
            if !selection
                && ui
                    .add_enabled(
                        tool.object_placer.sources.current_item(world).is_some(),
                        egui::Button::new(tr!("arrange-line-new")),
                    )
                    .clicked()
            {
                tool.begin_new_line(world);
            }
            if active.is_some()
                && ui
                    .add_enabled(
                        tool.arrange_line.as_ref().is_some_and(|d| !d.frozen) && !tool.active_line_publishing(),
                        egui::Button::new(tr!("arrange-line-delete")),
                    )
                    .clicked()
            {
                tool.delete_saved_line(world);
            }
        });
        if tool
            .arrange_line
            .as_ref()
            .is_some_and(|d| !d.existing && (d.frozen || tool.active_line_publishing()))
        {
            ui.weak(tr!("arrange-line-publishing"));
            return;
        }
    }
    let Some(line) = tool.arrange_line.as_ref() else { return };
    let mut source = usize::from(line.existing);
    let inventory = tool.object_placer.sources.current_item(world).is_some();
    let count = tool.placement_group.count();
    if !tool.local_mode
        && widgets::segmented_with_disabled(
            ui,
            p,
            &mut source,
            &[(tr!("arrange-repeat"), true), (tr!("arrange-distribute"), true)],
            &[
                (!inventory).then(|| tr!("placer-choose")),
                (!(2..=MAX_ROOTS).contains(&count)).then(|| tr!("arrange-line-group-help")),
            ],
        )
    {
        tool.set_line_source(source == 1);
    }
    let line = tool.arrange_line.as_ref().unwrap();
    let (mut smooth, existing, spacing) = (line.smooth, line.existing, line.spacing);
    let draft_input = tool.draft_inventory_input();
    if !selection && !existing && tool.local_mode {
        mode_picker(ui, tool, world, inventory);
    }
    let d = tool.arrange_line.as_mut().unwrap();
    if d.mode == LineMode::Legacy {
        if widgets::checkbox(ui, p, &mut smooth, tr!("arrange-smooth")).changed() {
            tool.change_line_curve(smooth);
        }
    } else {
        ui.horizontal_wrapped(|ui| {
            widgets::checkbox(ui, p, &mut d.snap_lines, tr!("arrange-line-snap-paths")).on_hover_text(tr!("arrange-line-snap-paths-help"));
            widgets::checkbox(ui, p, &mut d.snap_right_angle, tr!("arrange-line-snap-angle"))
                .on_hover_text(tr!("arrange-line-snap-angle-help"));
        });
    }
    if existing || draft_input {
        let d = tool.arrange_line.as_mut().unwrap();
        if widgets::checkbox(ui, p, &mut d.follow_path, tr!("arrange-follow-path")).changed() {
            tool.line_setting_changed();
        }
    }
    if !existing {
        let legacy = tool.arrange_line.as_ref().unwrap().mode == LineMode::Legacy;
        ui.horizontal_wrapped(|ui| {
            let r = if legacy {
                ui.label(tr!("arrange-spacing"))
            } else {
                ui.label(tr!("arrange-line-spacing"))
                    .on_hover_text(tr!("arrange-line-spacing-help"))
            };
            ui.spacing_mut().slider_width = (ui.available_width() - precision::width(ui) - 12.).clamp(50., 140.);
            let mut slider = spacing;
            if ui
                .add(
                    egui::Slider::new(&mut slider, 0.25..=256.)
                        .logarithmic(true)
                        .step_by(0.01)
                        .show_value(false),
                )
                .labelled_by(r.id)
                .changed()
            {
                tool.set_line_spacing(slider);
            }
            if let Some(val) = precision::field(ui, slider.into(), Unit::Metres, 0.25..=256., r.id) {
                tool.set_line_spacing(val as f32);
            }
        });
        if draft_input {
            let d = tool.arrange_line.as_mut().unwrap();
            let yaw = pose_field(
                ui,
                tr!("arrange-line-yaw"),
                tr!("arrange-line-yaw-help"),
                &mut d.yaw_deg,
                Unit::Degrees,
                -180.0..=180.0,
            );
            let lateral = pose_field(
                ui,
                tr!("arrange-line-side"),
                tr!("arrange-line-side-help"),
                &mut d.lateral,
                Unit::Metres,
                -128.0..=128.0,
            );
            let height = pose_field(
                ui,
                tr!("arrange-line-height"),
                tr!("arrange-line-height-help"),
                &mut d.height,
                Unit::Metres,
                -128.0..=128.0,
            );
            if yaw || lateral || height {
                tool.mark_line_dirty();
            }
        }
    }
    let mut mode = if existing {
        tool.placement_group_input.surface
    } else {
        tool.arrange_line.as_ref().and_then(|d| d.surface).or(Some(tool.object_placer.mode))
    };
    let prior = mode;
    ui.horizontal_wrapped(|ui| {
        if existing {
            widgets::radio_value(ui, p, &mut mode, None, tr!("placer-group-free"));
        }
        widgets::radio_value(ui, p, &mut mode, Some(SurfaceMode::Scene), tr!("placer-scene"));
        widgets::radio_value(ui, p, &mut mode, Some(SurfaceMode::Terrain), tr!("placer-terrain"));
    });
    if mode != prior {
        if existing {
            tool.placement_group_input.surface = mode;
        } else if let Some(mode) = mode {
            if tool.active_line_id().is_some() {
                tool.arrange_line.as_mut().unwrap().surface = Some(mode);
            } else {
                tool.object_placer.mode = mode;
            }
        }
        tool.line_setting_changed();
    }
    tool.line_refresh(world, scene);
    if !ui.input(|input| input.pointer.primary_down()) {
        tool.finish_line_spacing(world);
    }
    let Some(line) = tool.arrange_line.as_ref() else { return };
    let (points, objects, remove, valid, limit) = (
        line.points.len(),
        line.repeat_count,
        line.can_delete_point(),
        line.valid,
        line.limit_hit,
    );
    if line.mode == LineMode::Legacy {
        ui.label(tr!("arrange-line-summary", points = points, objects = objects));
    } else {
        ui.label(tr!(
            "arrange-line-measures",
            length = aurora_i18n::number(line.length.into(), 2),
            objects = objects
        ));
    }
    ui.weak(if selection {
        tr!("arrange-selected-line-help")
    } else if !existing && tool.draft_book.is_some() {
        line_hint(line)
    } else {
        tr!("arrange-line-help")
    });
    if !selection && !existing && line.mode != LineMode::Legacy {
        ui.weak(tr!("arrange-line-camera-hint"));
    }
    let continuous = line.mode == LineMode::Continuous && line.drawing;
    let continuous_saved = tool.active_line_id().is_some();
    let edit = tool.local_mode && continuous_saved && !line.drawing;
    let show_apply = !edit && (existing || !tool.local_mode || line.mode == LineMode::Legacy || (!line.drawing && !continuous_saved));
    let valid = valid && (line.mode == LineMode::Legacy || !line.drawing || line.can_save_geometry());
    if limit {
        ui.colored_label(
            p.amber,
            if tool.draft_inventory_input() {
                tr!("arrange-draft-line-limit")
            } else {
                tr!("arrange-line-limit")
            },
        );
    } else if existing && let Some(issue) = tool.placement_group.issue {
        ui.colored_label(p.amber, issue.message());
    }
    if !tool.status.is_empty() {
        ui.weak(&tool.status);
    }
    ui.horizontal_wrapped(|ui| {
        if remove && ui.button(tr!("arrange-remove-point")).clicked() {
            tool.delete_line_point();
        }
        let verb = if existing {
            tr!("common-apply")
        } else if tool.local_mode {
            tr!("arrange-line-save")
        } else {
            tr!("arrange-place-line")
        };
        if continuous
            && ui
                .add_enabled(continuous_saved, egui::Button::new(tr!("arrange-line-finish-chain")))
                .clicked()
        {
            tool.finish_continuous_line(world);
        }
        if edit && ui.add_enabled(valid, egui::Button::new(tr!("arrange-line-finish-edit"))).clicked() {
            tool.finish_local_line_edit(world, scene);
        }
        if show_apply && ui.add_enabled(valid && !continuous, egui::Button::new(verb)).clicked() {
            tool.apply_arrange_line(world, scene);
        }
    });
}

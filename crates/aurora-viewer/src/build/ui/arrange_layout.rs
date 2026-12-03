//! The Select, Place, Line and Brush controls occupy the same row in the Build floater.
use super::{BuildTool, Palette, Unit, World, precision, widgets};
use crate::build::{
    arrange_line::{LineMode, MAX_ROOTS},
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
    let ongoing = tool.arrange_batch_active()
        || tool.arrange_sample_busy()
        || (!tool.local_mode && tool.preparing_previews() && !tool.auto_preparing());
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
    let changed = if tool.local_mode {
        ui.horizontal(|ui| {
            let changed = widgets::segmented(ui, p, &mut chosen, &options);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::flat_button(ui, p, tr!("common-cancel")).clicked() {
                    tool.arrange_sample_cancel();
                    tool.enter_arrange_select(world);
                }
            });
            changed
        })
        .inner
    } else {
        widgets::segmented(ui, p, &mut chosen, &options)
    };
    if changed {
        if chosen == 0 {
            tool.enter_arrange_select(world);
            return;
        }
        let selected_line = tool.arrange_selecting().then(|| tool.active_line_id()).flatten();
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
            2 => match selected_line {
                Some(id) => tool.set_line_tool_selection(Some(id)),
                None => tool.begin_arrange_line(world),
            },
            3 => tool.set_brush_enabled(world, true),
            _ => {}
        }
    }
}

pub(super) fn mode_picker(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, world: &World) {
    let Some(line) = tool.arrange_line.as_ref() else { return };
    if !tool.local_mode || tool.arrange_selecting() || line.existing || line.frozen || tool.active_line_publishing() {
        return;
    }
    let current = line.mode;
    let inventory = tool.object_placer.sources.current_item(world).is_some();
    ui.horizontal_wrapped(|ui| {
        for (mode, name) in [
            (LineMode::Straight, tr!("arrange-line-straight")),
            (LineMode::Curve, tr!("arrange-line-curve")),
            (LineMode::Complex, tr!("arrange-line-complex")),
            (LineMode::Continuous, tr!("arrange-line-continuous")),
        ] {
            if ui
                .add_enabled(inventory, egui::Button::selectable(current == mode, name))
                .on_hover_ui(|ui| {
                    ui.label(tr!("arrange-line-draw-snap-help"));
                    ui.label(tr!("arrange-line-continue-shape-help"));
                    ui.label(tr!("arrange-line-back-help"));
                    ui.label(tr!("arrange-line-camera-hint"));
                })
                .clicked()
                && current != mode
            {
                tool.set_line_mode(world, mode);
            }
        }
        let idle = tool
            .arrange_line
            .as_ref()
            .is_some_and(|line| !line.drawing || line.points.is_empty());
        let saved = tool.draft_book.as_ref().is_some_and(|book| book.lines().next().is_some());
        let find = tr!("arrange-line-find");
        let button = widgets::action_icon(ui, p, "dots-filled", find, saved && idle, egui::Vec2::splat(22.));
        egui::Popup::menu(&button).show(|ui| {
            ui.label(find);
            let Some(book) = tool.draft_book.as_ref() else { return };
            let mut lines: Vec<_> = book
                .lines()
                .map(|line| {
                    (
                        line.number,
                        line.id,
                        book.line_editable(line) && !line.members.iter().any(|id| tool.entry_queued_for_publish(*id)),
                    )
                })
                .collect();
            lines.sort_unstable();
            let active = tool.active_line_id();
            egui::ScrollArea::vertical().max_height(250.).show(ui, |ui| {
                for (number, id, editable) in lines {
                    if ui
                        .add_enabled(
                            editable,
                            egui::Button::selectable(active == Some(id), tr!("arrange-line-number", number = number.to_string())),
                        )
                        .clicked()
                    {
                        tool.focus_line_from_tool(world, id, None);
                        ui.close();
                    }
                }
            });
        });
    });
}

pub(super) fn placement(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool) {
    let Some(line) = tool.arrange_line.as_ref() else { return };
    let existing = line.existing;
    let mut mode = if existing {
        tool.placement_group_input.surface
    } else {
        line.surface.or(Some(tool.object_placer.mode))
    };
    let prior = mode;
    ui.horizontal_wrapped(|ui| {
        if existing {
            widgets::radio_value(ui, p, &mut mode, None, tr!("placer-group-free"));
        }
        let scene_mode = if mode == Some(SurfaceMode::Stable) {
            SurfaceMode::Stable
        } else {
            SurfaceMode::Scene
        };
        widgets::radio_value(ui, p, &mut mode, Some(scene_mode), tr!("placer-scene"));
        widgets::radio_value(ui, p, &mut mode, Some(SurfaceMode::Terrain), tr!("placer-terrain"));
    });
    if mode.is_some_and(SurfaceMode::scene) {
        let mut stable = mode == Some(SurfaceMode::Stable);
        if widgets::checkbox(ui, p, &mut stable, tr!("arrange-stable-ground")).changed() {
            mode = Some(if stable { SurfaceMode::Stable } else { SurfaceMode::Scene });
        }
    }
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
    if existing || tool.draft_inventory_input() {
        let d = tool.arrange_line.as_mut().unwrap();
        if widgets::checkbox(ui, p, &mut d.follow_path, tr!("arrange-follow-path")).changed() {
            tool.line_setting_changed();
        }
    }
}

pub(super) fn line_panel(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, world: &World, scene: &Scene) {
    let selection = tool.arrange_selecting();
    if !tool.local_mode && tool.draft_book.is_some() && tool.arrange_line.is_some() {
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
    }
    if tool
        .arrange_line
        .as_ref()
        .is_some_and(|d| !d.existing && (d.frozen || tool.active_line_publishing()))
    {
        ui.weak(tr!("arrange-line-publishing"));
        return;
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
    let d = tool.arrange_line.as_mut().unwrap();
    if d.mode == LineMode::Legacy {
        if widgets::checkbox(ui, p, &mut smooth, tr!("arrange-smooth")).changed() {
            tool.change_line_curve(smooth);
        }
    } else {
        ui.horizontal_wrapped(|ui| {
            widgets::checkbox(ui, p, &mut d.snap_lines, tr!("arrange-line-snap-paths")).on_hover_text(tr!("arrange-line-snap-paths-help"));
            widgets::checkbox(ui, p, &mut d.snap_right_angle, tr!("arrange-line-angle-assist"))
                .on_hover_text(tr!("arrange-line-angle-assist-help"));
        });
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
    let summary = if line.mode == LineMode::Legacy {
        tr!("arrange-line-summary", points = points, objects = objects)
    } else {
        tr!(
            "arrange-line-measures",
            length = aurora_i18n::number(line.length.into(), 2),
            objects = objects
        )
    };
    let limit_help = if tool.draft_inventory_input() {
        tr!("arrange-draft-line-limit")
    } else {
        tr!("arrange-line-limit")
    };
    if tool.local_mode && limit {
        ui.add(egui::Label::new(egui::RichText::new(summary).color(p.amber)).truncate())
            .on_hover_text(limit_help);
    } else {
        ui.add(egui::Label::new(summary).truncate());
    }
    if !tool.local_mode {
        ui.weak(tr!("arrange-line-help"));
    }
    let continuous = line.mode == LineMode::Continuous && line.drawing;
    let continuous_saved = tool.active_line_id().is_some();
    let back = !selection && line.can_back_out();
    let auto_finalize = tool.draft_session.finalize_after_edits;
    let edit = tool.local_mode && continuous_saved && !line.drawing;
    let show_apply = !edit && (existing || !tool.local_mode || line.mode == LineMode::Legacy || (!line.drawing && !continuous_saved));
    let valid = valid && (line.mode == LineMode::Legacy || !line.drawing || line.can_save_geometry());
    if !tool.local_mode {
        if limit {
            ui.colored_label(p.amber, limit_help);
        } else if existing && let Some(issue) = tool.placement_group.issue {
            ui.colored_label(p.amber, issue.message());
        }
        if !tool.status.is_empty() {
            ui.weak(&tool.status);
        }
    }
    ui.horizontal_wrapped(|ui| {
        if back && !(continuous && continuous_saved && !auto_finalize) {
            let label = if continuous {
                tr!("arrange-line-stop-drawing")
            } else {
                tr!("arrange-line-undo-point")
            };
            if ui.button(label).on_hover_text(tr!("arrange-line-back-help")).clicked() {
                tool.back_out_of_line(world);
            }
        } else if !back && remove && ui.button(tr!("arrange-remove-point")).clicked() {
            tool.delete_line_point();
        }
        let verb = if existing {
            tr!("common-apply")
        } else if tool.local_mode {
            tr!("arrange-line-save")
        } else {
            tr!("arrange-place-line")
        };
        if continuous && continuous_saved && ui.button(tr!("arrange-line-finish-chain")).clicked() {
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

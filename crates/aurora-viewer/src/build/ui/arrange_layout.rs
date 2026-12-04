//! The Select, Place, Line and Brush controls occupy the same row in the Build floater.
use super::{BuildTool, Palette, Unit, World, precision, widgets};
use crate::build::{
    arrange_line::{LineMode, MAX_ROOTS},
    placer_surface::SurfaceMode,
};
use crate::scene::Scene;
use aurora_i18n::tr;

pub(super) fn layout(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, world: &World, highlights: &mut bool) {
    use crate::build::SceneBuilderTool;
    let active = tool.scene_builder_tool();
    let mut chosen = None;
    ui.horizontal(|ui| {
        let width = ((ui.available_width() - 3. * ui.spacing().item_spacing.x) / 4.).max(1.);
        let height = ui.spacing().interact_size.y.max(28.);
        for choice in SceneBuilderTool::ALL {
            let enabled = tool.scene_builder_tool_available(world, choice);
            if ui
                .add_enabled_ui(enabled, |ui| {
                    ui.add_sized(
                        [width, height],
                        egui::Button::selectable(active == choice, choice.label()).truncate(),
                    )
                })
                .inner
                .on_hover_text(choice.label())
                .clicked()
            {
                chosen = Some(choice);
            }
        }
    });
    if let Some(choice) = chosen {
        tool.set_scene_builder_tool(world, choice);
    }
    if tool.local_mode {
        ui.horizontal(|ui| {
            if let Some((warning, message)) = tool.arrange_sample_feedback() {
                let text = egui::RichText::new(message).color(if warning { p.warn } else { p.muted });
                let width = (ui.available_width() - 56.).max(1.);
                ui.add_sized([width, 24.], egui::Label::new(text).truncate()).on_hover_text(message);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                super::arrange_source::sample_buttons(ui, p, tool, world, highlights);
            });
        });
    }
}

pub(super) fn mode_picker(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, world: &World) {
    let Some(line) = tool.arrange_line.as_ref() else { return };
    if !tool.local_mode || tool.arrange_selecting() || line.existing || line.frozen || tool.active_line_publishing() {
        return;
    }
    let current = line.mode;
    let inventory = tool.object_placer.sources.current_item(world).is_some();
    ui.horizontal(|ui| {
        let width = ((ui.available_width() - 22. - 4. * ui.spacing().item_spacing.x) / 4.).max(1.);
        for (mode, name) in [
            (LineMode::Straight, tr!("arrange-line-straight")),
            (LineMode::Curve, tr!("arrange-line-curve")),
            (LineMode::Complex, tr!("scene-line-complex-short")),
            (LineMode::Continuous, tr!("arrange-line-continuous")),
        ] {
            if ui
                .add_enabled_ui(inventory, |ui| {
                    ui.add_sized([width, 24.], egui::Button::selectable(current == mode, name).truncate())
                })
                .inner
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
    let follow = if existing {
        &mut tool.placement_group_input.follow_slope
    } else {
        &mut tool.object_placer.follow_slope
    };
    if super::alignment(ui, p, follow) {
        // Upright and Follow slope are surface alignment choices. Selecting
        // either while a picked-up line is Free opts it into a surface.
        mode.get_or_insert(tool.object_placer.mode);
        tool.line_setting_changed();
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
    if tool.arrange_line.as_ref().is_some_and(|d| d.mode == LineMode::Legacy) {
        let mut smooth = tool.arrange_line.as_ref().unwrap().smooth;
        if widgets::checkbox(ui, p, &mut smooth, tr!("arrange-smooth")).changed() {
            tool.change_line_curve(smooth);
        }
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
            length = aurora_i18n::number(line.length.abs().into(), 2),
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
    } else if points > 0 || objects > 0 {
        ui.add(egui::Label::new(summary).truncate());
    }
    if !tool.local_mode {
        ui.weak(tr!("arrange-line-help"));
    }
    let existing = line.existing;
    let continuous = line.mode == LineMode::Continuous && line.drawing;
    let continuous_saved = tool.active_line_id().is_some();
    let back = !selection && line.can_back_out();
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
    } else if existing && let Some(issue) = tool.placement_group.issue {
        super::status_icon(ui, p, issue.message());
    } else {
        super::status_icon(ui, p, &tool.status);
    }
    ui.horizontal_wrapped(|ui| {
        if back && !(continuous && continuous_saved) {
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

pub(super) fn spacing(ui: &mut egui::Ui, tool: &mut BuildTool) {
    let Some(line) = tool.arrange_line.as_ref().filter(|line| !line.existing) else {
        return;
    };
    let mut value = line.spacing;
    let edited = ui
        .horizontal(|ui| {
            let field_width = precision::width(ui);
            let width = ui.available_width();
            let gap = ui.spacing().item_spacing.x;
            let caption = if line.mode == LineMode::Legacy {
                tr!("arrange-spacing")
            } else {
                tr!("arrange-line-spacing")
            };
            let label = ui
                .add_sized(
                    [
                        (width - field_width - 32. - 2. * gap)
                            .min(
                                ui.painter()
                                    .layout_no_wrap(caption.into(), egui::TextStyle::Body.resolve(ui.style()), ui.visuals().text_color())
                                    .size()
                                    .x,
                            )
                            .max(1.),
                        ui.spacing().interact_size.y,
                    ],
                    egui::Label::new(caption).truncate().halign(egui::Align::Min),
                )
                .on_hover_text(tr!("arrange-line-spacing-help"));
            let slider_width = (width - label.rect.width() - field_width - 2. * gap).clamp(1., 140.);
            ui.spacing_mut().slider_width = slider_width;
            let changed = ui
                .add(
                    egui::Slider::new(&mut value, 0.25..=256.)
                        .logarithmic(true)
                        .step_by(0.01)
                        .show_value(false),
                )
                .labelled_by(label.id)
                .changed();
            let edited = ui
                .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    precision::field_sized(
                        ui,
                        field_width,
                        value.into(),
                        Unit::Metres,
                        0.25..=256.,
                        precision::Caption::Label(label.id),
                    )
                })
                .inner;
            edited.map(|v| v as f32).or_else(|| changed.then_some(value))
        })
        .inner;
    if let Some(value) = edited {
        tool.set_line_spacing(value);
    }
}

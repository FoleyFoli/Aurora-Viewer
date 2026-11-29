//! Shared Direct toolbar and inventory-only source confirmation.
use super::{BuildTool, Palette, World, single_line, widgets};
use crate::build::arrange_sampler::{Sampler, search_inventory};
use crate::ui::inventory::inventory_path;
use aurora_i18n::tr;

pub(super) fn toolbar(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, world: &World) {
    tool.arrange_selection_summary(world);
    let editing = tool.placement_group.enabled;
    let placing = tool.arrange_placing();
    let sampling = tool.arrange_sample_busy();
    let state = if sampling {
        tr!("arrange-sampling")
    } else if placing {
        tr!("arrange-placing")
    } else if editing {
        tr!("arrange-editing")
    } else {
        tr!("arrange-ready")
    };
    let permitted = !world.rlva.has("showinv");
    let roots = tool.placement_group.roots();
    let count = roots.len();
    let single = (roots.len() == 1).then(|| roots[0]);
    ui.horizontal(|ui| {
        ui.strong(state);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let size = egui::vec2(25., 23.);
            if widgets::action_icon(
                ui,
                p,
                "arrow-back-up",
                tr!("arrange-return-ready"),
                sampling || editing || placing,
                size,
            )
            .clicked()
            {
                if !tool.arrange_sample_cancel() {
                    tool.arrange_ready(world);
                }
            }
            if widgets::action_icon(ui, p, "color-picker", tr!("arrange-pick"), permitted && !sampling, size).clicked() {
                tool.arrange_sample_begin(world);
            }
            if widgets::action_icon(
                ui,
                p,
                "x",
                tr!("arrange-clear-source"),
                permitted && !sampling && tool.object_placer.sources.selected.is_some(),
                size,
            )
            .clicked()
            {
                tool.arrange_ready(world);
                tool.object_placer.sources.clear_source();
            }
            if widgets::action_icon(ui, p, "search", tr!("arrange-search"), permitted && !sampling, size).clicked() {
                tool.arrange_inventory_search(world);
            }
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
    single_line(ui, &tr!("arrange-source-line", name = source_name.unwrap_or("—")), false, 20.);
    ui.horizontal(|ui| {
        let caption = single
            .and_then(|id| tool.props.get(&id))
            .map(|object| object.name.as_str())
            .filter(|name| !name.is_empty())
            .map(|name| tr!("arrange-selection-line", name = name))
            .unwrap_or_else(|| tr!("inspect-selected-count", count = count));
        let available = ui.available_width();
        ui.allocate_ui(egui::vec2((available - 33.).max(1.), 22.), |ui| {
            single_line(ui, &caption, false, 20.);
        });
        if widgets::action_icon(
            ui,
            p,
            "color-picker",
            tr!("arrange-use-selection"),
            permitted && !sampling && single.is_some(),
            egui::vec2(25., 22.),
        )
        .clicked()
            && let Some(id) = single
        {
            tool.arrange_sample_begin(world);
            tool.arrange_sample_click(world, world.objects.index_of_uuid(&id));
        }
    });
    let mut shared = tool.placement_group.shared;
    if ui
        .add_enabled_ui(!placing && !sampling, |ui| {
            widgets::checkbox(ui, p, &mut shared, tr!("placer-group-shared"))
        })
        .inner
        .on_hover_text(tr!("placer-group-ownership"))
        .changed()
    {
        tool.placement_group_change_scope(world, shared);
    }
}

pub(super) fn chooser(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, world: &mut World) -> bool {
    let source = &mut tool.object_placer.sources.sample;
    let mut confirm = None;
    let mut search = false;
    let mut cancel = false;
    match source {
        Sampler::Idle => return false,
        Sampler::Armed(_) => {
            ui.label(tr!("arrange-click-sample"));
        }
        Sampler::Waiting { .. } => {
            ui.label(tr!("arrange-lookup"));
        }
        Sampler::Choose {
            matches, query, revision, ..
        } => {
            if let Some(q) = query {
                ui.add(
                    egui::TextEdit::singleline(q)
                        .hint_text(tr!("arrange-search-name"))
                        .desired_width(f32::INFINITY),
                );
                let key = (q.clone(), world.inventory.generation);
                if revision.as_ref() != Some(&key) {
                    if !q.trim().is_empty() {
                        let root = world.inventory.root;
                        crate::world::inventory::actions::request_tree(&mut world.inventory, root);
                    }
                    *matches = search_inventory(world, q);
                    *revision = Some(key);
                }
            } else {
                ui.label(if matches.is_empty() {
                    tr!("arrange-no-match")
                } else {
                    tr!("arrange-pick-match")
                });
                if ui.button(tr!("arrange-search")).clicked() {
                    search = true;
                }
            }
            let height = ui.text_style_height(&egui::TextStyle::Body) + 7.;
            egui::ScrollArea::vertical()
                .id_salt("arrange-inventory-matches")
                .max_height((ui.available_height() - 37.).max(24.))
                .show_rows(ui, height, matches.len(), |ui, range| {
                    for index in range {
                        let id = matches[index];
                        if let Some(item) = world.inventory.items.get(&id) {
                            let path = inventory_path(&world.inventory, item.parent);
                            let label = format!("{}  ·  {}", item.name, path);
                            if ui
                                .add(egui::Button::new(egui::RichText::new(label.as_str())).truncate())
                                .on_hover_text(label)
                                .clicked()
                            {
                                confirm = Some(id);
                            }
                        }
                    }
                });
        }
    }
    if widgets::action_button(ui, p, "x", tr!("common-cancel"), widgets::ActionKind::Flat, egui::vec2(0., 25.)).clicked() {
        cancel = true;
    }
    if cancel {
        tool.arrange_sample_cancel();
    } else if search {
        tool.arrange_inventory_search(world);
    } else if let Some(id) = confirm {
        tool.use_sample(world, id);
    }
    true
}

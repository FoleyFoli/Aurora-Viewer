//! The preview card and its navigation have stable geometry across inventory updates.
use super::{Env, Request, compact};
use crate::build::object_placer::{LayoutTransform, MAX_SCALE_PERCENT, MIN_SCALE_PERCENT, PlacementAdjustment, PlacementScale};
use crate::build::object_placer_source::{self as model, PackEdit, Picker};
use crate::build::placement_gizmos::Guide;
use crate::build::placer_surface::SurfaceMode;
use crate::build::{BuildSettings, BuildTool};
use crate::theme::Palette;
use crate::ui::widgets;
use crate::world::World;
use crate::world::inventory::Inventory;
use crate::world::land::BuildRight;
use aurora_i18n::tr;
use std::time::Instant;
use uuid::Uuid;

#[path = "placer_precision.rs"]
pub(super) mod precision;
pub(super) use precision::Unit;

#[path = "arrange_layout.rs"]
mod arrange_layout;
#[path = "line_snap.rs"]
mod line_snap;

#[path = "draft_entries.rs"]
mod draft_entries;

#[path = "browser_diagnostics.rs"]
mod browser_diagnostics;

#[path = "make_live.rs"]
mod make_live;

#[path = "draft_parcels.rs"]
mod draft_parcels;

#[path = "arrange_source.rs"]
mod arrange_source;

#[path = "placement_group.rs"]
mod group;

pub(super) fn dropped_pack_entries(
    ui: &egui::Ui,
    p: &Palette,
    rect: egui::Rect,
    inv: &Inventory,
    dest: Option<Uuid>,
    enabled: bool,
) -> Option<PackEdit> {
    if !ui.rect_contains_pointer(rect) {
        return None;
    }
    let ids = crate::ui::inventory::drag::carried_ids(ui.ctx())?;
    let accepted = enabled && ids.iter().any(|id| model::import_candidate(inv, *id));
    crate::ui::inventory::tree::drop_outline(ui, p, rect, accepted);
    crate::ui::inventory::drag::feedback(
        ui.ctx(),
        if accepted {
            egui::CursorIcon::Copy
        } else {
            egui::CursorIcon::NotAllowed
        },
    );
    if ui.input(|i| i.pointer.button_released(egui::PointerButton::Primary)) {
        egui::DragAndDrop::clear_payload(ui.ctx());
        if accepted {
            return Some(PackEdit::Add { folder: dest, items: ids });
        }
    }
    None
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PackAction {
    AddFolder,
    Import,
    Cancel,
    Confirm,
}

const FOOTER_HEIGHT: f32 = 27.;

fn footer(ui: &mut egui::Ui, p: &Palette, picker: Picker, can_edit: bool, can_use: bool) -> Option<PackAction> {
    use crate::ui::widgets::{ActionKind, action_button_fit, action_button_if};
    let width = ui.available_width().max(1.);
    let gap = 3.;
    ui.spacing_mut().item_spacing.x = gap;
    let side = (width / 4. - gap).clamp(10., 27.);
    let icon_size = egui::vec2(side, FOOTER_HEIGHT);
    let mut choice = None;
    ui.horizontal(|ui| {
        if matches!(picker, Picker::Packs(_)) {
            let add = tr!("placer-add");
            let folder = tr!("placer-add-folder");
            let add_w = action_button_fit(ui, "package-import", add);
            let folder_w = action_button_fit(ui, "folder-plus", folder);
            let wide = width >= add_w + folder_w + 2. * side + 4. * gap;
            let r = if wide {
                action_button_if(
                    ui,
                    p,
                    "folder-plus",
                    folder,
                    ActionKind::Flat,
                    egui::vec2(folder_w, FOOTER_HEIGHT),
                    can_edit,
                )
            } else {
                widgets::action_icon(ui, p, "folder-plus", folder, can_edit, icon_size)
            };
            #[cfg(test)]
            ui.ctx()
                .data_mut(|d| d.insert_temp(egui::Id::unique("pack-tree-add-folder"), r.rect));
            if r.on_hover_text(folder).clicked() {
                choice = Some(PackAction::AddFolder);
            }
            let room = ui.available_width() - 2. * side - 3. * gap;
            let r = if room >= add_w {
                action_button_if(
                    ui,
                    p,
                    "package-import",
                    add,
                    ActionKind::Flat,
                    egui::vec2(add_w, FOOTER_HEIGHT),
                    can_edit,
                )
            } else {
                widgets::action_icon(ui, p, "package-import", add, can_edit, icon_size)
            };
            #[cfg(test)]
            ui.ctx().data_mut(|d| d.insert_temp(egui::Id::unique("pack-tree-import"), r.rect));
            if r.on_hover_text(add).clicked() {
                choice = Some(PackAction::Import);
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let tip = if matches!(picker, Picker::Packs(_)) {
                tr!("placer-confirm-selection")
            } else {
                tr!("placer-add-links")
            };
            let r = widgets::action_icon(ui, p, "check", tip, can_use, icon_size);
            #[cfg(test)]
            ui.ctx().data_mut(|d| d.insert_temp(egui::Id::unique("pack-tree-confirm"), r.rect));
            if r.clicked() {
                choice = Some(PackAction::Confirm);
            }
            if widgets::action_icon(ui, p, "x", tr!("common-cancel"), true, icon_size).clicked() {
                choice = Some(PackAction::Cancel);
            }
        });
    });
    choice
}

fn importer(ui: &mut egui::Ui, p: &Palette, inv: &mut Inventory, s: &mut model::PlacerSources, folder: Uuid) {
    s.refresh_picker(inv);
    ui.horizontal(|ui| {
        let parent = s.picker_parent(inv);
        if widgets::action_icon(ui, p, "arrow-up", tr!("placer-up"), parent.is_some(), egui::vec2(22., 24.)).clicked()
            && let Some(id) = parent
        {
            s.enter_picker_folder(inv, id);
        }
        ui.add(egui::Label::new(model::label(inv, folder)).truncate());
    });
    crate::ui::inventory::tree::frame(ui, p, |ui| {
        if s.picker_rows.is_empty() {
            ui.weak(
                if inv
                    .folders
                    .get(&folder)
                    .is_some_and(|f| f.state != crate::world::inventory::FetchState::Fetched)
                {
                    tr!("common-loading")
                } else {
                    tr!("placer-empty")
                },
            );
        }
        let row_height = 22.;
        egui::ScrollArea::vertical()
            .id_salt(("placer-import-rows", folder))
            .auto_shrink([false, false])
            .min_scrolled_height(ui.available_height().max(1.))
            .show_rows(ui, row_height, s.picker_rows.len(), |ui, range| {
                let mut enter = None;
                for &id in &s.picker_rows[range] {
                    ui.horizontal(|ui| {
                        let folder = inv.folders.contains_key(&id);
                        let mut checked = s.checked.contains(&id);
                        let label = model::label(inv, id);
                        let response = model::importable(inv, id).then(|| {
                            let response = ui
                                .add_enabled_ui(model::import_candidate(inv, id), |ui| {
                                    widgets::checkbox(ui, p, &mut checked, if folder { "" } else { label })
                                })
                                .inner;
                            if response.changed() {
                                if checked {
                                    s.checked.push(id);
                                } else {
                                    s.checked.retain(|v| *v != id);
                                }
                            }
                            response
                        });
                        if folder {
                            let (r, _) = ui.allocate_exact_size(egui::Vec2::splat(17.), egui::Sense::hover());
                            let (icon, tint) = pack_entry_icon(inv, Some(id), false, p);
                            compact::glyph(ui, r, icon, tint);
                            let open = ui.selectable_label(false, label);
                            if let Some(select) = response {
                                select.labelled_by(open.id);
                            }
                            if open.clicked() {
                                enter = Some(id);
                            }
                        }
                    });
                }
                if let Some(id) = enter {
                    s.enter_picker_folder(inv, id);
                }
            });
    });
}

fn picker(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, inv: &mut Inventory, scene: Option<&crate::scene::Scene>) {
    let cache = super::placer_tree::CacheBadges {
        scene,
        preparation: &tool.preparation,
        restores: &tool.arrange_restores,
        info: &tool.object_info,
    };
    tool.ui.placer_tree.layer = Some(ui.layer_id());
    let s = &mut tool.object_placer.sources;
    let Some(which) = s.picker else { return };
    // Separate sibling rectangles anchor the command row to the bottom. Only
    // the list scrolls (including when this is the Legacy Build window).
    let avail = ui.available_rect_before_wrap();
    let (rect, _) = ui.allocate_exact_size(avail.size().max(egui::Vec2::splat(1.)), egui::Sense::hover());
    let foot_y = (rect.bottom() - FOOTER_HEIGHT).max(rect.top());
    let edit_h = ui.spacing().interact_size.y.max(22.);
    let status_y = (foot_y - 4. - edit_h).max(rect.top());
    let list = egui::Rect::from_min_max(rect.min, egui::pos2(rect.right(), (status_y - 3.).max(rect.top())));
    let mut view = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("pack-list")
            .max_rect(list)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    view.set_clip_rect(view.clip_rect().intersect(list));
    match which {
        Picker::Packs(_) => super::placer_tree::show(&mut view, p, inv, s, &mut tool.ui.placer_tree, &mut tool.ui.requests, cache),
        Picker::Inventory { folder, .. } => importer(&mut view, p, inv, s, folder),
    }
    if s.picker != Some(which) {
        return;
    }
    let to = super::placer_tree::destination(inv, s.picker_item);
    let status = egui::Rect::from_min_max(
        egui::pos2(rect.left(), status_y),
        egui::pos2(rect.right(), (foot_y - 3.).max(status_y)),
    );
    let editing = s.creating && matches!(which, Picker::Packs(_));
    let mut line = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("pack-status")
            .max_rect(status)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    if editing {
        let width = (line.available_width() - 53.).max(10.);
        let field = line.add_sized(
            egui::vec2(width, edit_h),
            egui::TextEdit::singleline(&mut s.new_name)
                .id(ui.scope_id().with("pack-new-name"))
                .hint_text(tr!("common-name")),
        );
        let name = s.new_name.trim();
        let accept = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let can_create = !s.pending() && !name.is_empty();
        let clicked = widgets::action_icon(&mut line, p, "check", tr!("placer-create"), can_create, egui::Vec2::splat(22.)).clicked();
        if can_create && (clicked || accept) {
            s.queue(PackEdit::Create {
                folder: to,
                name: name.to_owned(),
            });
            s.creating = false;
        }
        if widgets::action_icon(&mut line, p, "x", tr!("common-cancel"), true, egui::Vec2::splat(22.)).clicked() {
            s.creating = false;
        }
    } else if !tool.status.is_empty() {
        single_line(&mut line, &tool.status, false, edit_h);
    } else if matches!(which, Picker::Inventory { .. }) && !s.checked.is_empty() {
        single_line(
            &mut line,
            &format!("{} ({})", tr!("placer-add-links"), s.checked.len()),
            false,
            edit_h,
        );
    }
    let footer_rect = egui::Rect::from_min_max(egui::pos2(rect.left(), foot_y), rect.max);
    let mut bottom = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("pack-footer")
            .max_rect(footer_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    let enabled = !s.pending() && !editing;
    let can_use = enabled
        && match which {
            Picker::Packs(_) => s
                .picker_item
                .is_some_and(|id| model::pack_folder(inv, id) || model::object(inv, id).is_some()),
            Picker::Inventory { .. } => !s.checked.is_empty(),
        };
    match footer(&mut bottom, p, which, enabled, can_use) {
        Some(PackAction::Confirm) => match which {
            Picker::Packs(_) => {
                if let Some(id) = s.picker_item {
                    s.confirm_pack_row(inv, id);
                }
            }
            Picker::Inventory { to, .. } => s.queue(PackEdit::Add {
                folder: to,
                items: s.checked.clone(),
            }),
        },
        Some(PackAction::Cancel) if editing => {
            s.creating = false;
        }
        Some(PackAction::Cancel) => match which {
            Picker::Packs(_) => s.close_picker(),
            Picker::Inventory { .. } => s.return_to_packs(inv),
        },
        Some(PackAction::Import) => s.browse_inventory(inv, to),
        Some(PackAction::AddFolder) => {
            s.new_name.clear();
            s.creating = true;
            ui.memory_mut(|m| m.request_focus(ui.scope_id().with("pack-new-name")));
        }
        None => {}
    }
}

pub(super) fn panel(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, world: &mut World, settings: &mut BuildSettings, env: &mut Env) {
    tool.ui.scene_panel_layer = Some(ui.layer_id());
    let held = ui.input(|i| i.pointer.primary_down());
    let input = ui.input(|i| {
        held || i.events.iter().any(|e| {
            matches!(
                e,
                egui::Event::PointerButton { .. } | egui::Event::MouseWheel { .. } | egui::Event::Key { .. } | egui::Event::Text(_)
            )
        })
    });
    let editing = input
        && tool.object_placer.sources.picker.is_none()
        && (ui.ui_contains_pointer() || ui.ctx().egui_is_using_pointer() || ui.memory(|m| m.focused().is_some()));
    let before = editing.then(|| tool.capture_scene_edit(world)).flatten();
    panel_contents(ui, p, tool, world, settings, env);
    tool.finish_panel_history(world, before, held);
}

fn panel_contents(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, world: &mut World, settings: &mut BuildSettings, env: &mut Env) {
    tool.poll_arrange_sample(world);
    if tool.object_placer.sources.picker.is_none() {
        if !tool.local_mode {
            make_live::controls(ui, p, tool, world);
        }
        arrange_layout::layout(ui, p, tool, world, &mut settings.placement_highlights);
        if !tool.local_mode {
            arrange_source::toolbar(ui, p, tool, world, &mut settings.placement_highlights);
        }
    }
    if !tool.local_mode && !tool.missing_draft_scope(world) && tool.placement_group.enabled && tool.arrange_line.is_none() {
        group::panel(ui, p, tool, world, env.scene);
        return;
    }
    let engine = &mut tool.object_placer;
    if world.rlva.has("showinv") {
        engine.sources.close_picker();
        engine.sources.missing_targets.clear();
        ui.weak(tr!("rlva-blocked"));
        return;
    }
    engine.sources.refresh(&mut world.inventory);
    let mut missing = std::mem::take(&mut engine.sources.missing_targets);
    if !missing.is_empty() {
        missing.sort_unstable();
        missing.dedup();
        tool.out.push(aurora_net::NetCommand::FetchItems {
            owner: world.agent_id,
            items: missing,
        });
    }
    if let Some(edit) = engine.sources.next_edit(Instant::now()) {
        tool.ui.requests.push(Request::PlacerEdit(edit));
    }
    if engine.sources.picker.is_some() {
        picker(ui, p, tool, &mut world.inventory, Some(env.scene));
        return;
    }
    filter_offers(tool);
    if tool.local_mode {
        local_contents(ui, p, tool, world, settings, env);
        return;
    }
    let scroll_height = (ui.available_height() - parcel_footer_height(ui) - ui.spacing().item_spacing.y).max(0.);
    let width = widgets::scrolled_width(ui).max(1.);
    egui::ScrollArea::vertical()
        .id_salt("build-asset-placement")
        .min_scrolled_height(0.)
        .max_height(scroll_height)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_max_width(width);
            show(ui, p, tool, world, settings, env);
        });
    let engine = &tool.object_placer;
    let reading = engine.parcel.display_reading();
    let estimate = engine.sources.current_item(world).and_then(|id| engine.estimate(id));
    let lines = if let Some(book) = &tool.draft_book {
        let total = book.summary();
        (
            tr!("arrange-draft-li", known = total.estimated_li, unknown = total.unknown_li),
            reading.map_or_else(|| "— / —".into(), |(used, cap)| format!("{used} / {cap}")),
        )
    } else if tool.arrange_placing() {
        budget_lines(reading, estimate, tool.placer_receipt_budget())
    } else {
        (
            String::new(),
            reading.map_or_else(|| "— / —".into(), |(used, cap)| format!("{used} / {cap}")),
        )
    };
    parcel_footer(ui, p, engine.parcel.build_right(world, Instant::now()), &lines);
}

/// Scroll controls in a sibling rectangle so publication actions stay on the
/// bottom edge even when the selected tool has very few options.
fn local_contents(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, world: &mut World, settings: &mut BuildSettings, env: &mut Env) {
    let available = ui.available_rect_before_wrap();
    let (rect, _) = ui.allocate_exact_size(available.size().max(egui::Vec2::splat(1.)), egui::Sense::hover());
    let gap = ui.spacing().item_spacing.y;
    let footer_height = 24. + draft_parcels::FOOTER_HEIGHT + 32. + 2. * gap;
    let footer_y = (rect.bottom() - footer_height).max(rect.top());
    let body = egui::Rect::from_min_max(rect.min, egui::pos2(rect.right(), (footer_y - gap - 4.).max(rect.top())));
    let mut view = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("scene-controls")
            .max_rect(body)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    view.set_clip_rect(view.clip_rect().intersect(body));
    inline_objects(&mut view, p, tool, &mut world.inventory, Some(env.scene));
    let control_height = view.available_height().max(0.);
    let width = widgets::scrolled_width(&view).max(1.);
    egui::ScrollArea::vertical()
        .id_salt("build-asset-placement")
        .min_scrolled_height(0.)
        .max_height(control_height)
        .auto_shrink([false, false])
        .show(&mut view, |ui| {
            ui.set_max_width(width);
            show(ui, p, tool, world, settings, env);
            make_live::feedback(ui, p, tool, world);
        });
    ui.painter().hline(rect.x_range(), footer_y - 3., widgets::divider_stroke(p));
    let foot = egui::Rect::from_min_max(egui::pos2(rect.left(), footer_y), rect.max);
    let mut bar = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("scene-footer")
            .max_rect(foot)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    bar.set_clip_rect(ui.clip_rect().intersect(foot));
    bar.horizontal(|ui| {
        let width = (ui.available_width() - 23. - ui.spacing().item_spacing.x).max(1.);
        ui.allocate_ui_with_layout(egui::vec2(width, 24.), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_max_width(width);
            if tool.selected_draft_ids().is_empty() && tool.placement_group.roots().is_empty() {
                let totals = tool.draft_book.as_ref().map(|book| book.summary()).unwrap_or_default();
                let caption = tr!("scene-draft-count", count = totals.local);
                ui.add(egui::Label::new(&caption).truncate()).on_hover_text(caption);
            } else {
                arrange_source::selection_info(ui, tool, world);
            }
        });
        browser_diagnostics::button(ui, p, tool, world);
    });
    draft_parcels::footer(&mut bar, p, tool, world);
    make_live::controls(&mut bar, p, tool, world);
}

/// The inline object tree shares the Build floater's width. Only its own rows
/// scroll, so the source controls below stay reachable in a narrow floater.
fn inline_objects(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, inv: &mut Inventory, scene: Option<&crate::scene::Scene>) {
    let cache = super::placer_tree::CacheBadges {
        scene,
        preparation: &tool.preparation,
        restores: &tool.arrange_restores,
        info: &tool.object_info,
    };
    let s = &mut tool.object_placer.sources;
    let state = &mut tool.ui.placer_tree;
    let chosen = s.selected;
    let target = super::placer_tree::destination(inv, chosen);
    let available = !s.pending();
    let name_field = ui.scope_id().with("arrange-new-folder");
    let width = ui.available_width().max(1.);
    let name = s
        .display_row(inv)
        .filter(|row| model::object(inv, *row).is_some() && !s.browser.hidden(inv, *row))
        .map(|row| model::label(inv, row).to_owned())
        .unwrap_or_else(|| "—".to_owned());
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.;
        let size = egui::vec2(24., 24.);
        let icon = if state.collapsed { "chevron-right" } else { "chevron-down" };
        let label = if state.collapsed {
            tr!("common-expand")
        } else {
            tr!("common-collapse")
        };
        let disclosure = widgets::action_icon(ui, p, icon, label, true, size);
        if disclosure.clicked() {
            state.collapsed = !state.collapsed;
        }
        if state.collapsed {
            if let Some(row) = s
                .display_row(inv)
                .filter(|row| !s.browser.hidden(inv, *row) && model::object(inv, *row).is_some())
            {
                super::placer_tree::compact_active(ui, p, inv, s, state, &mut tool.ui.requests, cache, row);
            } else {
                ui.label("—");
            }
            return;
        }
        let search_width = (ui.available_width() - 4. * (size.x + 2.)).max(10.);
        let field = ui.add_sized(
            [search_width, 24.],
            egui::TextEdit::singleline(&mut state.query)
                .hint_text(tr!("common-search"))
                .align(egui::Align2::LEFT_CENTER),
        );
        if field.changed() {
            state.invalidate();
        }
        if widgets::action_icon(
            ui,
            p,
            if state.show_hidden { "eye-off" } else { "eye-filled" },
            if state.show_hidden {
                tr!("scene-hide-hidden")
            } else {
                tr!("arrange-show-hidden")
            },
            true,
            size,
        )
        .clicked()
        {
            state.show_hidden = !state.show_hidden;
            state.invalidate();
        }
        if widgets::action_icon(ui, p, "folder-plus", tr!("common-new-folder"), available, size).clicked() {
            s.picker_item = chosen;
            s.new_name.clear();
            s.creating = true;
            ui.memory_mut(|m| m.request_focus(name_field));
        }
        let deletable = chosen.is_some_and(|id| id != inv.root && Some(id) != model::pack_root(inv) && !s.browser.hidden(inv, id));
        if widgets::action_icon(ui, p, "trash-filled", tr!("common-delete"), available && deletable, size).clicked()
            && let Some(id) = chosen
        {
            state.ask_remove(inv, s, id);
        }
        if widgets::action_icon(ui, p, "package-import", tr!("placer-add"), available, size).clicked() {
            s.import_into_inline_tree(inv, target);
        }
    });
    if s.creating {
        ui.horizontal(|ui| {
            let field = ui.add_sized(
                egui::vec2((ui.available_width() - 61.).max(15.), 23.),
                egui::TextEdit::singleline(&mut s.new_name)
                    .id(name_field)
                    .hint_text(tr!("common-name")),
            );
            let submit = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let enabled = available && !s.new_name.trim().is_empty();
            let save = widgets::action_icon(ui, p, "check", tr!("placer-create"), enabled, egui::vec2(24., 23.)).clicked();
            if enabled && (save || submit) {
                s.queue(PackEdit::Create {
                    folder: super::placer_tree::destination(inv, s.picker_item),
                    name: s.new_name.trim().to_owned(),
                });
                s.creating = false;
            } else if widgets::action_icon(ui, p, "x", tr!("common-cancel"), true, egui::vec2(24., 23.)).clicked() {
                s.creating = false;
            }
        });
    }
    if s.picker.is_some() {
        return;
    }
    if !state.collapsed {
        let key = egui::Id::unique("arrange-inline-tree-height");
        // The footer already owns its rectangle. Keep room inside this body
        // for the tree grip, pool summary, navigation and usable controls.
        let gap = ui.spacing().item_spacing.y;
        let pool_height = if s.inline_pool().is_empty() {
            0.
        } else {
            ui.text_style_height(&egui::TextStyle::Small) + gap
        };
        let remaining = 8. + 30. + pool_height + 64. + 4. * gap;
        let height = ui
            .data(|data| data.get_temp::<f32>(key))
            .unwrap_or(132.)
            .min((ui.available_height() - remaining).max(24.));
        let width = ui.available_width().max(1.);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("arrange-tree")
                .max_rect(rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        child.set_clip_rect(child.clip_rect().intersect(rect));
        state.layer = Some(ui.layer_id());
        super::placer_tree::show(&mut child, p, inv, s, state, &mut tool.ui.requests, cache);
        let (bar, grip) = ui.allocate_exact_size(egui::vec2(width, 8.), egui::Sense::drag());
        let grip = grip.on_hover_cursor(egui::CursorIcon::ResizeVertical);
        if grip.dragged() {
            let next = (height + grip.drag_delta().y).clamp(63., 560.);
            ui.data_mut(|data| data.insert_temp(key, next));
        }
        ui.painter().hline(
            bar.center().x - 15. ..=bar.center().x + 15.,
            bar.center().y,
            egui::Stroke::new(2., p.ink.gamma_multiply(0.5)),
        );
    }
    if !s.inline_pool().is_empty() {
        let (count, li, unknown) = state.pool_summary(inv, s, cache.info);
        let summary = if unknown == 0 {
            tr!("arrange-source-pool-li", count = count, li = li).to_string()
        } else {
            tr!("arrange-source-pool-li-partial", count = count, li = li, unknown = unknown).to_string()
        };
        ui.small(summary);
    }
    let mut cycle = None;
    ui.horizontal(|ui| {
        let arrow = egui::vec2(36., 30.);
        let spacing = ui.spacing().item_spacing.x;
        for forward in [false, true] {
            if forward {
                let label_width = (width - 2. * arrow.x - 2. * spacing).max(1.);
                ui.add_sized([label_width, 30.], egui::Label::new(name.as_str()).truncate())
                    .on_hover_text(name.as_str());
            }
            let next = s.next_asset(inv, forward);
            let (icon, tip) = if forward {
                ("chevron-right", tr!("placer-next-asset"))
            } else {
                ("chevron-left", tr!("placer-prev-asset"))
            };
            let button = widgets::action_icon(ui, p, icon, tip, next.is_some(), arrow);
            #[cfg(test)]
            ui.ctx()
                .data_mut(|data| data.insert_temp(egui::Id::unique(("arrange-inline-cycle", forward)), button.rect));
            if button.clicked() {
                cycle = next;
            }
        }
    });
    if let Some(row) = cycle {
        s.choose_member(inv, row);
    }
    state.confirm_removal(ui, p, s, inv);
}

fn filter_offers(tool: &mut BuildTool) {
    let engine = &mut tool.object_placer;
    let now = Instant::now();
    let room = (!tool.local_mode)
        .then(|| {
            engine
                .parcel
                .admission(now)
                .map(|(used, cap)| cap.saturating_sub(used).max(0) as u32)
        })
        .flatten();
    let gate = (engine.max_li, room, engine.allow_unmeasured);
    if engine.sources.needs_filter(gate, now) {
        let allowed = engine
            .sources
            .candidates
            .iter()
            .filter(|id| {
                Some(**id) == engine.staged_item()
                    || match engine.admission_estimate(**id) {
                        Some(li) => engine.max_li.is_none_or(|cap| li <= cap) && room.is_none_or(|free| li <= free),
                        None => {
                            engine.allow_unmeasured
                                && engine.max_li.is_none()
                                && room.is_none_or(|free| free >= crate::build::object_placer::UNMEASURED_HEADROOM as u32)
                        }
                    }
            })
            .copied()
            .collect();
        engine.sources.apply_filter(allowed);
    }
}

fn show(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, world: &mut World, settings: &mut BuildSettings, env: &mut Env) {
    let placing = tool.arrange_placing();
    let ready_hint = tool.arrange_cursor_hint();
    let engine = &mut tool.object_placer;
    let item = engine.sources.current_item(world);
    if !tool.local_mode
        && tool.draft_book.is_some()
        && let Some(id) = item
    {
        if env.scene.has_arrange_template(id) {
            ui.weak(tr!("arrange-appearance-ready"));
        } else if tool.passive_preview_item(id) {
            ui.weak(tr!("arrange-appearance-streaming"));
        }
    }
    if !tool.local_mode {
        let inv = &world.inventory;
        let s = &mut tool.object_placer.sources;
        let selected = s.selected;
        let folder = selected.is_some_and(|id| inv.folders.contains_key(&id));
        let offered = s.display_row(inv).or(item).or(selected);
        let scope = s.pack_scope(inv);
        let picture = if inv.can_preview(0) {
            let shown = |id| crate::ui::inventory::thumbnail::tile_picture(inv, id);
            offered.and_then(shown).or_else(|| item.and_then(shown))
        } else {
            None
        };
        let thumb = picture.and_then(|id| {
            tool.ui.wanted_images.insert(id);
            env.images.get(&id)
        });
        let name = offered.map_or(tr!("placer-choose"), |id| model::label(inv, id));
        let pack = if item.is_some() { scope } else { s.parent(inv) };
        let caption = if let Some(pack) = pack {
            model::label(inv, pack).to_owned()
        } else {
            item.and_then(|id| inv.items.get(&id))
                .map(|it| crate::ui::inventory::inventory_path(inv, it.parent))
                .unwrap_or_default()
        };
        let icon = pack_entry_icon(inv, offered, false, p);
        let pack_targets = [s.next_pack(inv, false), s.next_pack(inv, true)];
        let asset_targets = [s.next_asset(inv, false), s.next_asset(inv, true)];
        let can_open = folder
            && selected.is_some_and(|id| {
                let f = &inv.folders[&id];
                f.state != crate::world::inventory::FetchState::Fetched || !f.children.is_empty() || !f.items.is_empty()
            });
        let frame = ui.scope(|ui| {
            widgets::surface(ui, p, |ui| {
                preview_card(ui, p, env.icons, thumb, icon, name, &caption);
                navigation(
                    ui,
                    p,
                    pack_targets.map(|v| v.is_some()),
                    asset_targets.map(|v| v.is_some()),
                    &tool.ui.placement_cycle_keys,
                    can_open,
                    s.parent(inv).is_some(),
                )
            })
        });
        match frame.inner {
            Some(Navigation::Pack(i)) => {
                if let Some(id) = pack_targets[i] {
                    s.cycle_pack(inv, id);
                }
            }
            Some(Navigation::Asset(i)) => {
                if let Some(id) = asset_targets[i] {
                    s.choose_member(inv, id);
                }
            }
            Some(Navigation::Manage) => s.browse(inv),
            Some(Navigation::Up) => s.up(inv),
            Some(Navigation::Open) => s.open(&mut world.inventory),
            None => {}
        }
        let to = selected
            .filter(|id| model::pack_folder(&world.inventory, *id))
            .or_else(|| s.parent(&world.inventory))
            .or_else(|| model::pack_root(&world.inventory));
        if let Some(edit) = dropped_pack_entries(ui, p, frame.response.rect, &world.inventory, to, !s.pending()) {
            s.queue(edit);
        }
    }
    object_options(ui, p, tool, world);
    widgets::divider(ui, p);
    if tool.arrange_line.is_some() {
        // A journal change can freeze or retire the editor between frames.
        tool.line_refresh(world, env.scene);
    }
    if tool.arrange_selecting() {
        let placement_open = placement_header(ui, p, tool, world, settings);
        if placement_open {
            section_body(ui, |ui| {
                if !tool.selected_draft_ids().is_empty() {
                    let mut pending: Vec<_> = tool
                        .selected_draft_ids()
                        .into_iter()
                        .filter_map(|id| tool.draft_book.as_ref()?.entry(id).map(|entry| entry.item))
                        .collect();
                    pending.sort_unstable();
                    pending.dedup();
                    for item in pending {
                        resize_check(tool, world, settings, env.scene, item);
                    }
                    draft_entries::selection(ui, p, tool, world, env.scene);
                }
                if tool.placement_group.enabled && !tool.placement_group.roots().is_empty() {
                    if tool.selected_draft_ids().is_empty() {
                        tool.draft_gizmo_controls(ui, p, world, env.scene);
                    }
                    group::panel(ui, p, tool, world, env.scene);
                }
            });
        }
        if tool.arrange_line.is_none() {
            if !tool.local_mode && !tool.status.is_empty() {
                ui.weak(&tool.status);
            } else if tool.local_mode {
                status_icon(ui, p, &tool.status);
            }
            return;
        }
    }
    let line = tool.arrange_line.is_some();
    let brush = tool.brush_enabled();
    let batch = tool.arrange_batch_active();
    let line_publishing = line && tool.active_line_publishing();
    let frozen_line = tool.arrange_line.as_ref().is_some_and(|d| !d.existing && d.frozen);
    arrange_layout::mode_picker(ui, p, tool, world);
    if line && !batch && !frozen_line && !line_publishing {
        if tool.arrange_line.as_ref().is_some_and(|line| !line.existing) {
            arrange_layout::spacing(ui, tool);
        }
        line_snap::controls(ui, p, tool);
    }
    if brush && !batch {
        super::arrange_brush::settings(ui, tool);
    }
    if !batch && !frozen_line && !line_publishing && placement_header(ui, p, tool, world, settings) {
        section_body(ui, |ui| {
            if line {
                arrange_layout::placement(ui, p, tool);
            } else if brush {
                super::arrange_brush::placement(ui, p, tool);
            } else {
                place_options(ui, p, tool);
            }
        });
    }
    let allow_transforms = !batch
        && ((!brush && !line) || tool.draft_inventory_input())
        && !tool.arrange_line.as_ref().is_some_and(|d| d.existing || d.frozen)
        && !line_publishing;
    let show_transforms = allow_transforms
        && section_header(
            ui,
            p,
            "arrange-transform",
            tr!("build-compact-transform"),
            &mut settings.arrange_transform_open,
        );
    let current_item = tool.object_placer.sources.current_item(world);
    let scale = if show_transforms || (!line && !brush && tool.ui.placement_scale_requested) {
        current_item.map_or(PlacementScale::Waiting, |id| {
            if tool.local_mode || brush || line {
                tool.object_placer.draft_scale_class(world, id)
            } else {
                tool.object_placer.scale_availability(world, id)
            }
        })
    } else {
        PlacementScale::Waiting
    };
    // A folded Transform section still primes the selected original’s saved offset for the next stamp.
    let offset = if let Some(line) = &tool.arrange_line {
        Some(line.height)
    } else if brush {
        Some(tool.arrange_brush.height)
    } else {
        current_item.and_then(|id| tool.object_placer.prepare_offset(id))
    };
    if show_transforms {
        section_body(ui, |ui| {
            if allow_transforms {
                if let Some(item) = current_item {
                    resize_check(tool, world, settings, env.scene, item);
                }
                transform_controls(ui, p, tool, world, current_item, offset, scale);
            }
        });
    }
    if tool.arrange_line.is_some() {
        arrange_layout::line_panel(ui, p, tool, world, env.scene);
        return;
    }
    if tool.brush_enabled() || tool.arrange_batch_active() {
        super::arrange_brush::panel(ui, p, tool, world);
        return;
    }
    let engine = &tool.object_placer;
    // Transient replies and errors share the hint row. Ellipsis and a tooltip
    // preserve the full message without moving the capacity footer.
    let nav_status = (engine.mode == SurfaceMode::Navmesh).then(|| engine.parcel.nav_status()).flatten();
    let scaling = engine.adjustment_mode() == Some(PlacementAdjustment::Scale);
    let placement_hint = tr!(
        "arrange-gesture-hint",
        offset = tool.ui.placement_offset_key.as_str(),
        lock = tool.ui.placement_lock_key.as_str()
    );
    let status = if scaling {
        tr!("placer-scale-active")
    } else if tool.ui.placement_scale_requested && scale != PlacementScale::Ready {
        scale_help(scale)
    } else if tool.status.is_empty() {
        if placing {
            nav_status.unwrap_or(&placement_hint)
        } else {
            nav_status.unwrap_or(ready_hint)
        }
    } else {
        &tool.status
    };
    let row = ui.spacing().interact_size.y.max(ui.text_style_height(&egui::TextStyle::Body));
    if !tool.local_mode || scaling || nav_status.is_some() || tool.ui.placement_scale_requested {
        single_line(ui, status, false, row);
    } else {
        status_icon(ui, p, &tool.status);
    }
}

fn section_body(ui: &mut egui::Ui, contents: impl FnOnce(&mut egui::Ui)) {
    // The title begins 21 points inside the header. Keep the entire body,
    // including nested panels and full-width sliders, inside the right edge.
    egui::Frame::NONE
        .inner_margin(egui::Margin {
            left: 28,
            ..Default::default()
        })
        .show(ui, contents);
}

fn placement_header(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, world: &World, settings: &mut BuildSettings) -> bool {
    ui.horizontal(|ui| {
        let advanced =
            widgets::action_button_fit(ui, "adjustments-horizontal-filled", tr!("common-advanced")).min(ui.available_width() * 0.45);
        let width = (ui.available_width() - advanced - ui.spacing().item_spacing.x).max(1.);
        let open = ui
            .allocate_ui_with_layout(egui::vec2(width, 24.), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.set_max_width(width);
                section_header(
                    ui,
                    p,
                    "arrange-placement",
                    tr!("arrange-placement"),
                    &mut settings.arrange_placement_open,
                )
            })
            .inner;
        arrange_source::selection_options(ui, p, tool, world);
        open
    })
    .inner
}

fn section_header(ui: &mut egui::Ui, p: &Palette, key: &str, title: &str, open: &mut bool) -> bool {
    let size = egui::vec2(ui.available_width(), ui.spacing().interact_size.y.max(22.));
    let (_, rect) = ui.allocate_space(size);
    let response = ui.interact(rect, ui.make_persistent_id(key), egui::Sense::click());
    if response.clicked() {
        *open = !*open;
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::DisclosureTriangle, ui.is_enabled(), title));
    ui.ctx().accesskit_node_builder(response.id, |node| node.set_expanded(*open));
    if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, ui.visuals().window_corner_radius, p.raised);
    }
    widgets::paint_glyph(
        ui.painter(),
        widgets::disclosure_caret(*open),
        rect.left_center() + egui::vec2(9., 0.),
        12.,
        p.muted,
    );
    let galley = widgets::elided_galley(
        ui,
        egui::RichText::new(title).font(widgets::control_font(ui, 13.)).color(p.ink),
        (rect.width() - 25.).max(1.),
    );
    ui.painter()
        .galley(rect.left_center() + egui::vec2(21., -galley.size().y * 0.5), galley, p.ink);
    response.on_hover_text(title);
    *open
}

fn object_options(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, world: &World) {
    let engine = &mut tool.object_placer;
    let s = &mut engine.sources;
    let pool = s.has_pool(&world.inventory);
    let has_folders =
        s.pack_scope(&world.inventory).is_some() || s.inline_pool().iter().any(|row| world.inventory.folders.contains_key(row));
    ui.horizontal(|ui| {
        let gap = 10.;
        let width = (ui.available_width() - gap - ui.spacing().item_spacing.x).max(1.);
        ui.allocate_ui_with_layout(
            egui::vec2(width * 0.57, 24.),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_max_width(width * 0.57);
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                ui.add_enabled_ui(pool, |ui| widgets::checkbox(ui, p, &mut s.random, tr!("placer-random")))
                    .inner
                    .on_hover_text(tr!("placer-random"));
            },
        );
        ui.add_space(gap);
        ui.allocate_ui_with_layout(
            egui::vec2(width * 0.43, 24.),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_max_width(width * 0.43);
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                ui.add_enabled_ui(has_folders && s.random, |ui| {
                    let child = egui::RichText::new(tr!("scene-subfolders-short")).small().color(p.muted);
                    widgets::checkbox(ui, p, &mut s.include_subpacks, child)
                })
                .inner
                .on_hover_text(tr!("scene-include-subfolders"))
                .on_disabled_hover_text(tr!("scene-include-subfolders"));
            },
        );
    });
    ui.horizontal(|ui| {
        let mut capped = engine.max_li.is_some();
        let enable = number_caption(ui, |ui| widgets::checkbox(ui, p, &mut capped, tr!("placer-max-li")));
        if enable.changed() {
            engine.max_li = capped.then_some(8);
        }
        let current = f64::from(engine.max_li.unwrap_or(8));
        let edited = ui
            .add_enabled_ui(capped, |ui| precision::field(ui, current, Unit::Count, 1.0..=100_000.0, enable.id))
            .inner;
        if let Some(value) = edited {
            engine.max_li = Some(value as u32);
        }
    });
}

fn place_options(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool) {
    let engine = &mut tool.object_placer;
    ui.horizontal_wrapped(|ui| {
        let scene_mode = if engine.mode == SurfaceMode::Stable {
            SurfaceMode::Stable
        } else {
            SurfaceMode::Scene
        };
        widgets::radio_value(ui, p, &mut engine.mode, scene_mode, tr!("placer-scene"));
        widgets::radio_value(ui, p, &mut engine.mode, SurfaceMode::Terrain, tr!("placer-terrain"));
        widgets::radio_value(ui, p, &mut engine.mode, SurfaceMode::Navmesh, tr!("placer-navmesh"));
    });
    alignment(ui, p, &mut engine.follow_slope);
}

pub(super) fn alignment(ui: &mut egui::Ui, p: &Palette, follow_slope: &mut bool) -> bool {
    let before = *follow_slope;
    let clicked = ui
        .horizontal_wrapped(|ui| {
            let upright = widgets::radio_value(ui, p, follow_slope, false, tr!("placer-upright"));
            let slope = widgets::radio_value(ui, p, follow_slope, true, tr!("placer-slope"));
            upright.clicked() || slope.clicked()
        })
        .inner;
    // Choosing Upright while a formation is Free must activate its surface
    // even if the remembered orientation preference was already Upright.
    clicked || *follow_slope != before
}

fn resize_check(tool: &mut BuildTool, world: &World, settings: &BuildSettings, scene: &crate::scene::Scene, item: Uuid) {
    tool.auto_check_draft_resize(world, settings, scene, item, Instant::now());
}

fn scale_help(scale: PlacementScale) -> &'static str {
    match scale {
        PlacementScale::Ready => tr!("placer-scale-gesture"),
        PlacementScale::Waiting => tr!("placer-scale-waiting"),
        PlacementScale::Linked => tr!("placer-scale-linked"),
        PlacementScale::NativeGrass => tr!("placer-scale-grass"),
        PlacementScale::Restricted => tr!("placer-scale-restricted"),
    }
}

fn transform_controls(
    ui: &mut egui::Ui,
    p: &Palette,
    tool: &mut BuildTool,
    world: &World,
    item: Option<Uuid>,
    offset: Option<f32>,
    scale: PlacementScale,
) {
    let brush = tool.brush_enabled();
    let line = tool.arrange_line.is_some();
    let scale_hint = tool
        .preparation
        .resize_error
        .as_ref()
        .filter(|(failed, _)| Some(*failed) == item)
        .map_or_else(|| scale_help(scale), |(_, reason)| reason.as_str());
    let engine = &mut tool.object_placer;
    let before = engine.preview_edit_state();
    let mut transform = if let Some(d) = tool.arrange_line.as_ref() {
        LayoutTransform {
            rotation_deg: d.yaw_deg,
            ..d.transform
        }
    } else if brush {
        tool.arrange_brush.transform
    } else {
        engine.panel_transform(item)
    };
    let old = transform;
    let edited_offset = ui
        .push_id(("arrange-offset", item), |ui| {
            let (value, restore) = number_row(
                ui,
                tr!("placer-offset-amount"),
                f64::from(offset.unwrap_or_default()),
                Unit::Metres,
                -128.0..=128.0,
                offset.is_some(),
                if line {
                    tr!("arrange-line-height-help")
                } else {
                    tr!("placer-offset-axis")
                },
                Some((p, tr!("scene-restore-offset"), offset.is_some_and(|value| value != 0.))),
            );
            if restore { Some(0.) } else { value }
        })
        .inner;
    let edited_lateral = tool.arrange_line.as_ref().and_then(|d| {
        number_row(
            ui,
            tr!("arrange-line-side"),
            f64::from(d.lateral),
            Unit::Metres,
            -128.0..=128.0,
            true,
            tr!("arrange-line-side-help"),
            None,
        )
        .0
    });
    let rotation = transform.rotation_deg;
    let (value, reset) = variation_row(ui, p, true, &mut transform.random_rotation, tr!("placer-random-rotation"), |ui| {
        number_row(
            ui,
            tr!("placer-rotation"),
            f64::from(rotation),
            Unit::Degrees,
            -360.0..=360.0,
            true,
            if line { tr!("arrange-line-yaw-help") } else { "" },
            Some((p, tr!("placer-restore-rotation"), rotation != 0.)),
        )
    });
    if reset {
        transform.rotation_deg = 0.;
    } else if let Some(value) = value {
        transform.rotation_deg = value as f32;
    }
    let can_scale = scale == PlacementScale::Ready;
    let authored = item.and_then(|id| {
        engine.draft_original_size(world, id).or_else(|| {
            let row = world.inventory.items.get(&id)?;
            Some(glam::Vec3::from(tool.object_info.get(row)?.authored_size))
        })
    });
    let percent = transform.scale_percent;
    let can_reset = can_scale && (percent != 100 || authored.is_some_and(|size| transform.dimensions(size) != size));
    let (value, reset) = variation_row(ui, p, can_scale, &mut transform.random_scale, tr!("placer-random-scale"), |ui| {
        number_row(
            ui,
            tr!("placer-held-scale"),
            f64::from(percent),
            Unit::Percent,
            f64::from(MIN_SCALE_PERCENT)..=f64::from(MAX_SCALE_PERCENT),
            can_scale,
            scale_hint,
            Some((p, tr!("placer-restore-scale"), can_reset)),
        )
    });
    if reset {
        transform.reset_scale();
    } else if let Some(value) = value {
        transform.scale_percent = value as u16;
    }
    if transform.random_scale {
        ui.add_enabled_ui(can_scale, |ui| random_scale_row(ui, p, &mut transform));
    }
    let axis = axis_fields(ui, p, &mut transform, world.prim_limits(), authored, can_scale, scale_hint);
    if let Some(d) = tool.arrange_line.as_mut() {
        if edited_offset.is_some() || edited_lateral.is_some() || old != transform {
            if let Some(value) = edited_lateral {
                d.lateral = value as f32;
            }
            if let Some(value) = edited_offset {
                d.height = value as f32;
            }
            d.yaw_deg = transform.rotation_deg;
            transform.rotation_deg = 0.;
            d.transform = transform;
            tool.mark_line_dirty();
        }
    } else if brush {
        if let Some(value) = edited_offset {
            tool.arrange_brush.height = value as f32;
        }
        tool.arrange_brush.transform = transform;
    } else {
        if let Some((id, value)) = item.zip(edited_offset) {
            engine.set_current_offset(id, value as f32);
            engine.show_panel_guide(Guide::Offset);
        }
        if old != transform
            && let Some(item) = item
        {
            engine.prime_panel_variation(item);
        }
        engine.apply_panel_transform(item, old, transform);
        if old.rotation_deg != transform.rotation_deg || old.random_rotation != transform.random_rotation {
            engine.show_panel_guide(Guide::Rotation);
        } else if let Some(axis) = axis {
            engine.show_panel_guide(Guide::Dimension(axis));
        } else if old != transform {
            engine.show_panel_guide(Guide::UniformScale);
        }
        let press = ui.input(|i| i.pointer.press_start_time()).map(f64::to_bits);
        engine.finish_preview_edit(before, press);
    }
}

fn parcel_footer_height(ui: &egui::Ui) -> f32 {
    let warning = ui.painter().layout(
        tr!("placer-no-build-rights").to_owned(),
        egui::TextStyle::Body.resolve(ui.style()),
        ui.visuals().text_color(),
        (ui.available_width() - 4.).max(1.),
    );
    let figures = ui
        .text_style_height(&egui::TextStyle::Body)
        .max(ui.text_style_height(&egui::TextStyle::Monospace))
        * 2.
        + ui.spacing().item_spacing.y;
    (figures.max(warning.size().y) + 12.).ceil()
}

fn parcel_footer(ui: &mut egui::Ui, p: &Palette, right: BuildRight, lines: &(String, String)) {
    let size = egui::vec2(ui.available_width().max(1.), parcel_footer_height(ui));
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let light = widgets::divider_stroke(p);
    ui.painter().hline(rect.x_range(), rect.top(), light);
    let area = rect.shrink2(egui::vec2(2., 3.));
    let mut bar = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("placer-impact-footer")
            .max_rect(area)
            .layout(egui::Layout::centered_and_justified(egui::Direction::TopDown)),
    );
    bar.set_clip_rect(ui.clip_rect().intersect(area));
    if right == BuildRight::Denied {
        let message = tr!("placer-no-build-rights");
        bar.add(
            egui::Label::new(egui::RichText::new(message).strong().color(p.danger))
                .wrap()
                .halign(egui::Align::Center),
        )
        .on_hover_text(message);
        return;
    }
    // Center the title and both numbers as one group. The two totals share a centerline.
    let width = |text: &str, style: egui::TextStyle| {
        bar.painter()
            .layout_no_wrap(text.to_owned(), style.resolve(bar.style()), bar.visuals().text_color())
            .size()
            .x
            .ceil()
    };
    let title = tr!("placer-impact");
    let total_width = width(&lines.0, egui::TextStyle::Monospace).max(width(&lines.1, egui::TextStyle::Body));
    let gap = bar.spacing().item_spacing.x;
    let title_width = width(title, egui::TextStyle::Body).min((area.width() - total_width - gap).max(1.));
    let start = area.center().x - (title_width + gap + total_width) / 2.;
    let title_rect = egui::Rect::from_min_max(egui::pos2(start, area.top()), egui::pos2(start + title_width, area.bottom()));
    bar.put(title_rect, egui::Label::new(title).truncate()).on_hover_text(title);
    let column = egui::Rect::from_min_max(
        egui::pos2(title_rect.right() + gap, area.top()),
        egui::pos2(title_rect.right() + gap + total_width, area.bottom()),
    );
    let mid = column.center().y;
    bar.put(
        column.with_max_y(mid),
        egui::Label::new(egui::RichText::new(&lines.0).monospace()).truncate(),
    );
    bar.put(
        column.with_min_y(mid),
        egui::Label::new(egui::RichText::new(&lines.1).strong()).truncate(),
    );
}

/// The two right-aligned endpoints share their row with the checkbox at all window widths.
fn random_scale_row(ui: &mut egui::Ui, _p: &Palette, engine: &mut LayoutTransform) {
    ui.horizontal(|ui| {
        let width = ui.available_width();
        ui.spacing_mut().item_spacing.x = 2.;
        let sep = ui
            .painter()
            .layout_no_wrap("–".to_owned(), egui::TextStyle::Body.resolve(ui.style()), ui.visuals().text_color())
            .size()
            .x;
        let gap = 3. * ui.spacing().item_spacing.x + sep;
        let scale = super::common::font_scale(ui);
        let field_width = ((width - gap) * 0.27).clamp(64. * scale, 70. * scale);
        let label_width = (width - gap - 2. * field_width).max(1.);
        ui.allocate_ui_with_layout(
            egui::vec2(label_width, 22. * scale),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_width(label_width);
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                ui.add(egui::Label::new(tr!("scene-random-range")).truncate())
                    .on_hover_text(tr!("placer-scale-range-help"))
            },
        );
        if let Some(v) = ui
            .scope(|ui| {
                precision::field_sized(
                    ui,
                    field_width,
                    f64::from(engine.min_scale_percent),
                    Unit::Percent,
                    f64::from(MIN_SCALE_PERCENT)..=f64::from(engine.max_scale_percent),
                    precision::Caption::Name(tr!("placer-min-scale")),
                )
            })
            .inner
        {
            engine.min_scale_percent = v as u16;
        }
        ui.label("–").on_hover_text(tr!("placer-scale-range-help"));
        if let Some(v) = ui
            .scope(|ui| {
                precision::field_sized(
                    ui,
                    field_width,
                    f64::from(engine.max_scale_percent),
                    Unit::Percent,
                    f64::from(engine.min_scale_percent)..=f64::from(MAX_SCALE_PERCENT),
                    precision::Caption::Name(tr!("placer-max-scale")),
                )
            })
            .inner
        {
            engine.max_scale_percent = v as u16;
        }
    });
}

fn axis_fields(
    ui: &mut egui::Ui,
    p: &Palette,
    transform: &mut LayoutTransform,
    limits: crate::build::PrimLimits,
    authored: Option<glam::Vec3>,
    enabled: bool,
    scale_help: &str,
) -> Option<usize> {
    let scale = super::common::font_scale(ui);
    let mut changed = None;
    let width = ui.available_width();
    let mut cell = |ui: &mut egui::Ui, axis: usize, width: f32| {
        let name = ["X", "Y", "Z"][axis];
        let label = ui.label(name).on_hover_text(tr!("placer-local-size"));
        let value = authored.map(|size| transform.dimensions(size)[axis]);
        let locked = transform.locked(axis);
        let side = 18. * scale;
        let tip = if locked {
            tr!("arrange-axis-unlock", axis = name)
        } else {
            tr!("arrange-axis-lock", axis = name)
        };
        let lock = ui.add_enabled_ui(value.is_some() && enabled, |ui| {
            widgets::icon_toggle_sized(ui, p, if locked { "lock-filled" } else { "lock-open" }, &tip, locked, side)
        });
        if lock.inner
            && let Some(value) = value
        {
            transform.toggle_lock(axis, value);
            changed = Some(axis);
        }
        let field_width = (width - label.rect.width() - side - 2. * ui.spacing().item_spacing.x).max(1.);
        if let Some(value) = value {
            let field = ui.add_enabled_ui(enabled && !transform.locked(axis), |ui| {
                precision::field_sized(
                    ui,
                    field_width,
                    f64::from(value),
                    Unit::Metres,
                    f64::from(limits.min)..=f64::from(limits.max),
                    precision::Caption::Label(label.id),
                )
            });
            field.response.on_disabled_hover_text(if locked { &tip } else { scale_help });
            if let Some(n) = field.inner {
                transform.set_axis(axis, n as f32);
                changed = Some(axis);
            }
        } else {
            ui.add_sized(
                [field_width, 22. * scale],
                egui::Label::new(egui::RichText::new("—").weak()).truncate(),
            )
            .on_hover_text(scale_help);
        }
    };
    let row_height = (22. * scale).max(ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(
        egui::vec2(width, row_height),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 2.;
            let width = (width - 2. * ui.spacing().item_spacing.x) / 3.;
            for axis in 0..3 {
                ui.push_id(("placer-axis", axis), |ui| cell(ui, axis, width));
            }
        },
    );
    changed
}

fn variation_row<R>(
    ui: &mut egui::Ui,
    p: &Palette,
    enabled: bool,
    random: &mut bool,
    help: &str,
    contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    ui.horizontal(|ui| {
        let label = tr!("scene-random-short");
        let random_width = ui
            .painter()
            .layout_no_wrap(label.to_owned(), widgets::control_font(ui, 12.), p.ink)
            .size()
            .x
            + 24.;
        let width = (ui.available_width() - random_width - ui.spacing().item_spacing.x).max(1.);
        let result = ui
            .allocate_ui_with_layout(egui::vec2(width, 24.), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.set_width(width);
                contents(ui)
            })
            .inner;
        ui.add_enabled_ui(enabled, |ui| widgets::checkbox(ui, p, random, label))
            .inner
            .on_hover_text(help)
            .on_disabled_hover_text(help);
        result
    })
    .inner
}

/// Keep the number column stationary as the current asset or scale permission changes.
fn number_row(
    ui: &mut egui::Ui,
    name: &str,
    value: f64,
    unit: Unit,
    range: std::ops::RangeInclusive<f64>,
    enabled: bool,
    help: &str,
    reset: Option<(&Palette, &str, bool)>,
) -> (Option<f64>, bool) {
    let mut reset_clicked = false;
    let value = ui
        .horizontal(|ui| {
            let label = number_caption(ui, |ui| {
                let space = ui.available_width();
                let label_w = reset.map_or(space, |_| (space - 22. - ui.spacing().item_spacing.x).max(1.));
                let label = ui
                    .allocate_ui_with_layout(egui::vec2(label_w, 22.), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.set_width(label_w);
                        ui.add(egui::Label::new(name).truncate())
                    })
                    .inner;
                if let Some((palette, tip, can_reset)) = reset {
                    let button = widgets::action_icon(ui, palette, "restore", tip, can_reset, egui::vec2(22., 22.));
                    reset_clicked = button.clicked();
                    button.on_disabled_hover_text(tip);
                }
                label
            });
            let label_id = label.id;
            if !help.is_empty() {
                label.on_hover_text(help);
            }
            let field = ui.add_enabled_ui(enabled, |ui| precision::field(ui, value, unit, range, label_id));
            if !enabled && !help.is_empty() {
                field.response.on_hover_text(help);
            }
            field.inner
        })
        .inner;
    (value, reset_clicked)
}

fn number_caption(ui: &mut egui::Ui, caption: impl FnOnce(&mut egui::Ui) -> egui::Response) -> egui::Response {
    let width = (ui.available_width() - precision::width(ui) - ui.spacing().item_spacing.x).max(1.);
    ui.allocate_ui_with_layout(egui::vec2(width, 22.), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_width(width);
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
        caption(ui)
    })
    .inner
}

pub(super) fn status_icon(ui: &mut egui::Ui, p: &Palette, message: &str) {
    if !message.is_empty() {
        widgets::action_icon(ui, p, "alert-triangle-filled", message, true, egui::vec2(22., 22.)).on_hover_text(message);
    }
}

/// A caption, async status or empty slot always consumes one line. The
/// complete text remains available on hover when the panel is narrow.
fn single_line(ui: &mut egui::Ui, text: &str, strong: bool, height: f32) -> egui::Response {
    let name = text.replace(['\r', '\n'], " ");
    let label = egui::RichText::new(name);
    let label = if strong { label.strong() } else { label.weak() };
    ui.add_sized([ui.available_width().max(1.0), height], egui::Label::new(label).truncate())
}

/// Use the same skin key, link marker and tint as the corresponding inventory row.
pub(super) fn pack_entry_icon(inv: &Inventory, id: Option<Uuid>, open: bool, p: &Palette) -> (&'static str, egui::Color32) {
    if let Some(folder) = id.and_then(|id| inv.folders.get(&id)) {
        (
            crate::ui::inventory::tree::folder_icon(folder.info.type_default, open),
            p.violet_light,
        )
    } else if let Some(item) = id.and_then(|id| inv.items.get(&id)) {
        crate::ui::inventory::inventory_item_icon(inv, item, p)
    } else {
        ("Inv_Object", p.muted)
    }
}

fn preview_card(
    ui: &mut egui::Ui,
    p: &Palette,
    icons: &crate::ui::icons::Icons,
    thumb: Option<&egui::TextureHandle>,
    icon: (&str, egui::Color32),
    name: &str,
    pack: &str,
) {
    let rect = preview_area(ui, p);
    if let Some(thumb) = thumb {
        thumbnail_picture(ui, rect, thumb);
    } else {
        let side = (rect.height() * 0.38).min(rect.width());
        if let Some(texture) = icons.sized(ui.ctx(), icon.0, side) {
            let bounds = egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(side));
            let uv = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
            ui.painter().image(texture.id(), bounds, uv, icon.1);
        }
    }
    let row = ui.text_style_height(&egui::TextStyle::Body);
    single_line(ui, name, true, row);
    single_line(ui, pack, false, row);
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
enum Navigation {
    Pack(usize),
    Asset(usize),
    Manage,
    Open,
    Up,
}

fn navigation(
    ui: &mut egui::Ui,
    p: &Palette,
    packs: [bool; 2],
    assets: [bool; 2],
    asset_keys: &[String; 2],
    can_open: bool,
    can_go_up: bool,
) -> Option<Navigation> {
    use crate::ui::widgets::{ActionKind, action_button};
    ui.horizontal(|ui| {
        // Flat icon slots on a single line. The manager keeps its folder-plus
        // glyph even at the narrowest width, where its caption is omitted.
        let gap = 2.0;
        ui.spacing_mut().item_spacing.x = gap;
        let width = (ui.available_width() - 6.0 * gap).max(7.);
        let cell = (width / 7.).min(28.);
        let height = ui.spacing().interact_size.y.max(23.);
        let button = egui::vec2(cell, height);
        let manager_width = (width - 6. * cell).min(112.);
        let caption = tr!("placer-manage-short");
        let text_width = ui
            .painter()
            .layout_no_wrap(caption.to_owned(), egui::TextStyle::Button.resolve(ui.style()), p.ink)
            .size()
            .x;
        let mut choice = None;
        for (action, icon, tip, enabled) in [
            (Navigation::Pack(0), "chevrons-left", tr!("placer-prev-pack"), packs[0]),
            (Navigation::Asset(0), "chevron-left", tr!("placer-prev-asset"), assets[0]),
            (Navigation::Manage, "folder-plus", tr!("placer-manage-tip"), true),
            (Navigation::Asset(1), "chevron-right", tr!("placer-next-asset"), assets[1]),
            (Navigation::Pack(1), "chevrons-right", tr!("placer-next-pack"), packs[1]),
            (Navigation::Open, "folder-open-filled", tr!("placer-open"), can_open),
            (Navigation::Up, "arrow-up", tr!("placer-up"), can_go_up),
        ] {
            let bound_tip;
            let tip = if let Navigation::Asset(index) = action
                && !asset_keys[index].is_empty()
            {
                bound_tip = format!("{} ({})", tip, asset_keys[index]);
                bound_tip.as_str()
            } else {
                tip
            };
            let response = if action == Navigation::Manage && manager_width >= text_width + 34. {
                action_button(ui, p, icon, caption, ActionKind::Flat, egui::vec2(manager_width, height)).on_hover_text(tip)
            } else {
                widgets::action_icon(
                    ui,
                    p,
                    icon,
                    tip,
                    enabled,
                    if action == Navigation::Manage {
                        egui::vec2(manager_width, height)
                    } else {
                        button
                    },
                )
            };
            #[cfg(test)]
            ui.ctx()
                .data_mut(|d| d.insert_temp(egui::Id::unique(("placement-nav", action)), response.rect));
            if response.clicked() {
                choice = Some(action);
            }
        }
        choice
    })
    .inner
}

/// Fitting the picture inside a preallocated tile never changes its layout.
fn preview_area(ui: &mut egui::Ui, p: &Palette) -> egui::Rect {
    let width = ui.available_width().max(1.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, width.min(176.0)), egui::Sense::hover());
    ui.painter().rect_filled(rect, ui.visuals().window_corner_radius, p.field);
    rect
}

fn thumbnail_picture(ui: &egui::Ui, rect: egui::Rect, thumb: &egui::TextureHandle) {
    let image = thumb.size_vec2().max(egui::Vec2::splat(1.0));
    let fit = (rect.width() / image.x).min(rect.height() / image.y);
    let bounds = egui::Rect::from_center_size(rect.center(), image * fit);
    ui.painter().image(
        thumb.id(),
        bounds,
        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
        crate::ui::widgets::PICTURE_TINT,
    );
}

fn budget_lines(reading: Option<(i32, i32)>, estimate: Option<u32>, receipt: Option<(i32, Option<u32>)>) -> (String, String) {
    let Some((used, cap)) = reading else {
        return ("—".into(), "— / —".into());
    };
    if let Some((baseline, actual)) = receipt {
        return match actual {
            Some(li) => (
                format!("{baseline} (+{li})"),
                format!("{} / {cap}", i64::from(baseline) + i64::from(li)),
            ),
            None => (format!("{baseline} (+…)"), format!("{used} / {cap}")),
        };
    }
    match estimate {
        Some(li) => (format!("{used} (≈+{li})"), format!("≈{} / {cap}", i64::from(used) + i64::from(li))),
        None => (format!("{used} (+—)"), format!("{used} / {cap}")),
    }
}

#[cfg(test)]
mod tests {
    use super::{LayoutTransform, axis_fields, budget_lines, navigation, preview_card, single_line};

    #[test]
    fn placer_tree_and_preview_use_inventory_skin_keys() {
        use crate::build::object_placer_source::tests::{id, inventory};

        let mut inv = inventory();
        let p = crate::theme::Theme::default().palette();
        let icon = |inv: &super::Inventory, n, open| super::pack_entry_icon(inv, Some(id(n)), open, &p);
        assert_eq!(icon(&inv, 4, false), ("Inv_FolderClosed", p.violet_light));
        assert_eq!(icon(&inv, 4, true), ("Inv_FolderOpen", p.violet_light));
        assert_eq!(icon(&inv, 10, false), ("Inv_Object", p.amber));
        assert_eq!(icon(&inv, 20, false), ("Inv_Object_Link", p.amber));
        inv.items.get_mut(&id(10)).unwrap().flags |= crate::ui::inventory::OBJECT_HAS_MULTIPLE_ITEMS;
        assert_eq!(icon(&inv, 20, false), ("Inv_Object_Multi_Link", p.amber));
        inv.items.remove(&id(10));
        assert_eq!(icon(&inv, 20, false), ("Inv_LinkItem", p.muted));
    }

    #[test]
    fn placer_preview_card_paints_the_skin_texture_at_the_drawn_size() {
        let ctx = egui::Context::default();
        let icons = crate::ui::icons::Icons::load(&ctx, None);
        let p = crate::theme::Theme::default().palette();
        for density in [1.0, 2.0] {
            let mut input = egui::RawInput::default();
            input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap().native_pixels_per_point = Some(density);
            let mut output = ctx.run_ui(input, |ui| {
                ui.set_width(320.0);
                preview_card(ui, &p, &icons, None, ("Inv_Object_Link", p.amber), "Oak", "Juno - Trees");
            });
            output.textures_delta.clear();
            let points = 176.0 * 0.38;
            let sized = icons.sized(&ctx, "Inv_Object_Link", points).unwrap();
            assert_eq!(sized.id() == icons.get("Inv_Object_Link").unwrap().id(), density == 1.0);
            assert!(output.shapes.iter().any(|shape| match &shape.shape {
                egui::Shape::Mesh(mesh) if mesh.texture_id == sized.id() => (mesh.calc_bounds().width() - points).abs() < 0.01,
                _ => false,
            }));
        }
    }

    #[test]
    fn scene_builder_dimensions_fit_one_row_without_rounding_the_authored_size() {
        let ctx = egui::Context::default();
        let palette = crate::theme::Theme::default().palette();
        let authored = glam::vec3(1.234, 2.346, 3.456);
        let mut transform = LayoutTransform::default();
        for width in [250., 320., 510.] {
            let mut output = ctx.run_ui(Default::default(), |ui| {
                ui.set_width(width);
                let changed = axis_fields(ui, &palette, &mut transform, Default::default(), Some(authored), true, "");
                assert!(changed.is_none());
            });
            output.textures_delta.clear();
            let position = |label: &str| {
                output
                    .shapes
                    .iter()
                    .find_map(|s| match &s.shape {
                        egui::Shape::Text(t) if t.galley.job.text == label => Some(t.pos),
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("missing {label} at width {width}"))
            };
            let [x, y, z] = ["X", "Y", "Z"].map(position);
            assert!(x.x < y.x && y.x < z.x && z.x - x.x < width);
            assert!((x.y - y.y).abs() < 1. && (y.y - z.y).abs() < 1.);
            // egui paints the numeric value and its unit as separate atoms.
            for field in ["1.23", "2.35", "3.46"] {
                assert!(position(field).x - x.x < width);
            }
            assert_eq!(transform.dimensions(authored), authored);
        }
    }

    #[test]
    fn placement_range_stays_inline_and_parcel_feedback_uses_a_single_fixed_footer() {
        use super::{BuildRight, LayoutTransform, parcel_footer, random_scale_row};
        use egui::{Rect, Shape};

        let palette = crate::theme::Theme::default().palette();
        let ctx = egui::Context::default();
        let mut engine = LayoutTransform {
            min_scale_percent: 999,
            max_scale_percent: 1000,
            ..Default::default()
        };
        let tally = ("340 (+13)".to_owned(), "353 / 800".to_owned());
        for width in [175., 286., 410.] {
            let mut previous = None;
            for right in [BuildRight::Allowed, BuildRight::Denied, BuildRight::Unknown] {
                let mut footer = Rect::NOTHING;
                let mut out = ctx.run_ui(Default::default(), |ui| {
                    ui.set_width(width);
                    random_scale_row(ui, &palette, &mut engine);
                    let top = ui.cursor().top();
                    parcel_footer(ui, &palette, right, &tally);
                    footer = ui.min_rect().with_min_y(top);
                    assert!(footer.width() <= width + 1.);
                });
                out.textures_delta.clear();
                let text = |needle: &str| {
                    out.shapes.iter().find_map(|s| match &s.shape {
                        Shape::Text(t) if t.galley.job.text == needle => Some(t.pos),
                        _ => None,
                    })
                };
                let min = text("999").unwrap();
                let max = text("1000").unwrap();
                assert!(min.x < max.x && (min.y - max.y).abs() <= 1.);
                assert_eq!(
                    text(aurora_i18n::tr!("placer-no-build-rights")).is_some(),
                    right == BuildRight::Denied
                );
                assert_eq!(text(&tally.0).is_some(), right != BuildRight::Denied);
                assert_eq!(text(&tally.1).is_some(), right != BuildRight::Denied);
                if let Some(prior) = previous {
                    assert_eq!(prior, footer);
                }
                previous = Some(footer);
            }
        }
    }

    #[test]
    fn placer_thumbnail_frames_the_whole_picture_at_its_original_aspect() {
        let ctx = egui::Context::default();
        let tex = ctx.load_texture(
            "tree",
            egui::ColorImage::filled([64, 128], egui::Color32::WHITE),
            Default::default(),
        );
        let p = crate::theme::Theme::default().palette();
        for (width, expected) in [(300.0, egui::vec2(88.0, 176.0)), (96.0, egui::vec2(48.0, 96.0))] {
            let mut output = ctx.run_ui(Default::default(), |ui| {
                ui.set_width(width);
                preview_card(
                    ui,
                    &p,
                    &Default::default(),
                    Some(&tex),
                    ("Inv_Object", p.amber),
                    "Oak",
                    "Juno - Trees",
                );
            });
            output.textures_delta.clear();
            let painted = output
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Mesh(m) if m.texture_id == tex.id() => Some(m.calc_bounds()),
                    _ => None,
                })
                .expect("the supplied inventory picture is drawn");
            assert_eq!(painted.size(), expected);
        }
    }

    #[test]
    fn placement_card_and_navigation_keep_their_coordinates_as_sources_change() {
        use super::Navigation;
        let ctx = egui::Context::default();
        let thumb = ctx.load_texture(
            "wide image",
            egui::ColorImage::filled([128, 32], egui::Color32::WHITE),
            Default::default(),
        );
        let p = crate::theme::Theme::default().palette();
        let actions = [
            Navigation::Pack(0),
            Navigation::Asset(0),
            Navigation::Manage,
            Navigation::Asset(1),
            Navigation::Pack(1),
            Navigation::Open,
            Navigation::Up,
        ];
        for width in [175., 300., 410.] {
            let mut original = None;
            for (picture, name, pack, flag, status) in [
                (None, "Choose an object or pack", "", false, ""),
                (None, "Oak", "Juno - Trees", true, "Rezzing…"),
                (
                    Some(&thumb),
                    "Long asset name ".repeat(40).as_str(),
                    "Nested pack",
                    true,
                    "Long asynchronous reply ".repeat(20).as_str(),
                ),
                (None, "Line 1\nLine 2", "Long pack name ".repeat(35).as_str(), false, ""),
            ] {
                let mut frame = ctx.run_ui(Default::default(), |ui| {
                    ui.set_width(width);
                    preview_card(
                        ui,
                        &p,
                        &Default::default(),
                        picture,
                        (if flag { "Inv_Object" } else { "Inv_FolderClosed" }, p.muted),
                        name,
                        pack,
                    );
                    navigation(ui, &p, [flag; 2], [flag; 2], &Default::default(), flag, flag);
                    let controls_y = ui.cursor().min.y;
                    single_line(ui, status, false, 22.);
                    let rects = actions.map(|a| {
                        ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::unique(("placement-nav", a))))
                            .unwrap()
                    });
                    assert!(
                        rects
                            .windows(2)
                            .all(|a| a[0].right() <= a[1].left() && a[0].center().y == a[1].center().y)
                    );
                    assert!(rects[6].right() - rects[0].left() <= width + 0.1);
                    let layout = (rects, controls_y, ui.cursor().min.y);
                    if let Some(expected) = original {
                        assert_eq!(layout, expected);
                    } else {
                        original = Some(layout);
                    }
                });
                frame.textures_delta.clear();
            }
        }
    }

    #[test]
    fn placement_navigation_slots_dispatch_only_the_enabled_action() {
        use super::Navigation;
        let ctx = egui::Context::default();
        let p = crate::theme::Theme::default().palette();
        let frame = |events, enabled| {
            let mut click = None;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(300.);
                    click = navigation(ui, &p, [enabled; 2], [enabled; 2], &Default::default(), enabled, enabled);
                },
            );
            output.textures_delta.clear();
            click
        };
        frame(vec![], true);
        for enabled in [false, true] {
            for action in [
                Navigation::Pack(0),
                Navigation::Asset(0),
                Navigation::Manage,
                Navigation::Asset(1),
                Navigation::Pack(1),
                Navigation::Open,
                Navigation::Up,
            ] {
                let pos = ctx
                    .data(|d| d.get_temp::<egui::Rect>(egui::Id::unique(("placement-nav", action))))
                    .unwrap()
                    .center();
                frame(vec![egui::Event::PointerMoved(pos)], enabled);
                let button = |pressed| {
                    vec![egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    }]
                };
                assert_eq!(frame(button(true), enabled), None);
                assert_eq!(
                    frame(button(false), enabled),
                    (enabled || action == Navigation::Manage).then_some(action)
                );
            }
        }
    }

    #[test]
    fn parcel_refresh_includes_the_rezzed_object_exactly_once() {
        assert_eq!(
            budget_lines(Some((340, 800)), Some(13), None),
            ("340 (≈+13)".into(), "≈353 / 800".into())
        );
        assert_eq!(
            budget_lines(Some((353, 800)), Some(13), Some((340, Some(13)))),
            ("340 (+13)".into(), "353 / 800".into())
        );
        assert_eq!(
            budget_lines(Some((353, 800)), Some(13), Some((340, None))),
            ("340 (+…)".into(), "353 / 800".into())
        );
        assert_eq!(budget_lines(Some((340, 800)), None, None), ("340 (+—)".into(), "340 / 800".into()));
        assert_eq!(budget_lines(None, Some(13), Some((340, Some(13)))), ("—".into(), "— / —".into()));
    }
}

#[cfg(test)]
#[path = "placer_manager_tests.rs"]
mod manager_tests;

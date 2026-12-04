//! A fixed footer row opens the parcel figures without moving the actions.
use crate::build::BuildTool;
use crate::build::draft_parcels::{DraftParcelIssue, DraftParcelSummary};
use crate::theme::Palette;
use crate::ui::widgets;
use crate::world::World;
use aurora_i18n::tr;
use std::collections::HashSet;
use uuid::Uuid;

pub(super) const FOOTER_HEIGHT: f32 = 24.;

fn ink(p: &Palette, issue: Option<DraftParcelIssue>) -> egui::Color32 {
    match issue {
        Some(DraftParcelIssue::Error) => p.danger,
        Some(DraftParcelIssue::Warning) => p.amber,
        Some(DraftParcelIssue::Pending) => p.muted,
        None => p.success,
    }
}

fn amount(known: u64, unknown: usize) -> String {
    if unknown == 0 {
        known.to_string()
    } else if known == 0 {
        "?".to_owned()
    } else {
        format!("{known} + ?")
    }
}

pub(super) fn footer(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, world: &World) {
    let summary = &tool.draft_parcels.summary;
    let caption = tr!(
        "scene-parcels-footer",
        count = if summary.unlocated > 0 {
            "…".to_owned()
        } else {
            summary.parcels.len().to_string()
        },
        amount = amount(summary.addition, summary.unknown)
    );
    let button = ui
        .horizontal(|ui| {
            widgets::status_dot(ui, ink(p, summary.issue()));
            widgets::action_button_if(
                ui,
                p,
                "map",
                &caption,
                widgets::ActionKind::Flat,
                egui::vec2(ui.available_width(), FOOTER_HEIGHT),
                summary.count > 0,
            )
        })
        .inner;
    egui::Popup::menu(&button).show(|ui| {
        ui.set_width((ui.ctx().content_rect().width() - 24.).clamp(280., 430.));
        ui.strong(tr!("scene-parcels-title"));
        // Recalculate for the open view so current ownership, permissions,
        // scale changes and a just-arrived parcel reply are reflected.
        let summary = tool.draft_parcel_review(world, None);
        let selected = selection(tool, world);
        if let Some(ids) = details(ui, p, &summary, "footer", 290., selected.as_ref())
            && tool.select_exact_local_drafts(world, &ids)
        {
            ui.close();
        }
    });
}

/// The confirmation always describes exactly the captured publication scope.
pub(super) fn review(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, world: &World, ids: &[Uuid]) {
    tool.prioritize_draft_parcels(ids);
    let summary = tool.draft_parcel_review(world, Some(ids));
    let selected = selection(tool, world);
    if let Some(ids) = details(ui, p, &summary, "confirmation", 220., selected.as_ref()) {
        // Inspecting a parcel does not change the confirmation's captured IDs.
        tool.select_exact_local_drafts(world, &ids);
    }
}

fn selection(tool: &BuildTool, world: &World) -> Option<HashSet<Uuid>> {
    (!tool.draft_publishing() && tool.draft_context_matches(world) && !world.rlva.has("showinv") && !world.rlva_drops_picks())
        .then(|| tool.selected_draft_ids().into_iter().collect())
}

fn details(
    ui: &mut egui::Ui,
    p: &Palette,
    summary: &DraftParcelSummary,
    source: &str,
    max_height: f32,
    selected: Option<&HashSet<Uuid>>,
) -> Option<Vec<Uuid>> {
    let mut pick = None;
    if summary.unknown > 0 {
        ui.colored_label(p.amber, tr!("scene-parcels-unknown", count = summary.unknown));
    }
    if summary.unlocated > 0 || summary.parcels.iter().any(|row| row.stale) {
        ui.weak(tr!("scene-parcels-checking"));
    }
    if summary.outside_region > 0 {
        ui.colored_label(p.danger, tr!("scene-parcels-outside-region"));
    }
    egui::ScrollArea::vertical()
        .id_salt(("draft-parcels", source))
        .max_height(max_height)
        .show(ui, |ui| {
            for (index, pool) in summary.pools.iter().enumerate() {
                if index > 0 {
                    widgets::divider(ui, p);
                }
                let color = if pool.over() > 0 {
                    p.danger
                } else if pool.unresolved > 0 {
                    p.amber
                } else {
                    p.ink
                };
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(color, tr!("scene-parcels-pool", number = index + 1, count = pool.parcels));
                    ui.colored_label(
                        color,
                        tr!(
                            "scene-parcels-capacity",
                            amount = amount(pool.projected(), pool.unknown.saturating_add(pool.unresolved)),
                            maximum = pool.maximum
                        ),
                    )
                    .on_hover_text(tr!("scene-parcels-pool-help"));
                });
                ui.weak(tr!(
                    "scene-parcels-pool-current",
                    current = pool.current,
                    addition = amount(pool.addition, pool.unknown)
                ));
                if pool.over() > 0 {
                    ui.colored_label(p.danger, tr!("scene-parcels-over", amount = pool.over()));
                }
                if pool.committed > pool.current {
                    ui.weak(tr!("scene-parcels-reserved", amount = pool.committed - pool.current));
                }
                if pool.unresolved > 0 {
                    ui.colored_label(p.amber, tr!("scene-parcels-unconfirmed", count = pool.unresolved));
                }
                let name_width = (ui.available_width() - 205.).clamp(75., 190.);
                egui::Grid::new(("draft-parcel-table", source, pool.key))
                    .spacing(egui::vec2(7., 3.))
                    .show(ui, |ui| {
                        ui.weak(tr!("scene-parcels-parcel"));
                        ui.weak(tr!("scene-parcels-current"));
                        ui.weak(tr!("scene-parcels-addition"));
                        ui.weak(tr!("scene-parcels-projected"))
                            .on_hover_text(tr!("scene-parcels-share-help"));
                        ui.end_row();
                        for row in summary.parcels.iter().filter(|row| row.pool == pool.key) {
                            let backdrop = ui.painter().add(egui::Shape::Noop);
                            let text = egui::RichText::new(&row.name).color(ink(p, row.issue));
                            let mut rect = ui.add_sized(egui::vec2(name_width, 20.), egui::Label::new(text).truncate()).rect;
                            rect = rect.union(ui.label(row.current.to_string()).rect);
                            rect = rect.union(ui.label(format!("+{}", amount(row.addition, row.unknown))).rect);
                            rect = rect.union(
                                ui.label(format!(
                                    "{} / {}",
                                    amount(row.current.saturating_add(row.addition), row.unknown),
                                    row.allowance
                                ))
                                .on_hover_text(tr!("scene-parcels-share-help"))
                                .rect,
                            );
                            let sense = if selected.is_some() {
                                egui::Sense::click()
                            } else {
                                egui::Sense::hover()
                            };
                            let response = ui.interact(rect, ui.scope_id().with(("parcel-row", row.key)), sense);
                            let chosen = selected.is_some_and(|ids| row.entries.iter().all(|id| ids.contains(id)));
                            if chosen || response.hovered() {
                                ui.painter().set(
                                    backdrop,
                                    egui::Shape::rect_filled(
                                        rect,
                                        ui.visuals().window_corner_radius,
                                        p.violet.gamma_multiply(if chosen { 0.22 } else { 0.10 }),
                                    ),
                                );
                            }
                            if selected.is_some() {
                                if response
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .on_hover_text(tr!("scene-parcels-select", parcel = row.name.as_str(), count = row.entries.len()))
                                    .clicked()
                                {
                                    pick = Some(row.entries.clone());
                                }
                            } else {
                                response.on_hover_text(&row.name);
                            }
                            ui.end_row();
                        }
                    });
                for row in summary.parcels.iter().filter(|row| row.pool == pool.key) {
                    if row.denied {
                        ui.colored_label(p.danger, tr!("scene-parcels-denied", parcel = row.name.as_str()));
                    }
                    if let Some(minutes) = row.auto_return {
                        ui.colored_label(p.amber, tr!("scene-parcels-return", parcel = row.name.as_str(), minutes = minutes));
                    }
                }
            }
        });
    pick
}

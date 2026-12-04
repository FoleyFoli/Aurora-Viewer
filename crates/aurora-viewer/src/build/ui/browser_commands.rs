//! Commands specific to the inline Arrange browser. Organizing a row never selects a placement source.
use super::{State, model};
use crate::build::ui::Request;
use crate::build::{
    object_placer_source::{PackEdit, PlacerSources},
    pack_edit,
};
use crate::theme::Palette;
use crate::ui::{inventory::pack_commands::PackCommand, widgets};
use crate::world::inventory::{Inventory, actions};
use aurora_i18n::tr;
use uuid::Uuid;

#[derive(Clone, Copy)]
pub(super) struct DragRow(Uuid);

#[derive(Clone, Copy)]
pub(super) enum Removal {
    Hide(Uuid),
    Link { row: Uuid, parent: Uuid },
}

impl State {
    pub(in crate::build::ui) fn ask_remove(&mut self, inv: &Inventory, s: &mut PlacerSources, row: Uuid) {
        if Some(row) == model::pack_root(inv) || row == inv.root || s.pending() {
            return;
        }
        let action = match inv.items.get(&row).filter(|_| pack_edit::pack_link(inv, row)) {
            Some(it) => Removal::Link { row, parent: it.parent },
            None => Removal::Hide(row),
        };
        if s.browser.skip_confirmation {
            self.remove(inv, s, action);
        } else {
            self.removal = Some((action, false));
        }
    }

    fn remove(&mut self, inv: &Inventory, s: &mut PlacerSources, action: Removal) {
        match action {
            Removal::Hide(row) => {
                s.set_hidden(inv, row, true);
                self.generation = None;
            }
            Removal::Link { row, parent } => s.queue(PackEdit::RemoveLink { item: row, parent }),
        }
    }

    pub(in crate::build::ui) fn confirm_removal(&mut self, ui: &mut egui::Ui, p: &Palette, s: &mut PlacerSources, inv: &Inventory) {
        let Some((action, mut skip)) = self.removal else { return };
        let mut confirmed = false;
        let mut cancel = false;
        let modal = crate::ui::widgets::Modal::new(egui::Id::unique("arrange-browser-removal")).show(ui.ctx(), |ui| {
            let prompt = match action {
                Removal::Hide(row) => tr!("arrange-hide-prompt", name = model::label(inv, row)),
                Removal::Link { row, parent } => tr!(
                    "arrange-unlink-prompt",
                    name = model::label(inv, row),
                    folder = model::label(inv, parent)
                ),
            };
            ui.label(prompt);
            widgets::checkbox(ui, p, &mut skip, tr!("arrange-skip-browser-confirm"));
            ui.horizontal(|ui| {
                confirmed = ui
                    .button(match action {
                        Removal::Hide(_) => tr!("arrange-hide-row"),
                        Removal::Link { .. } => tr!("arrange-unlink-row"),
                    })
                    .clicked();
                cancel = ui.button(tr!("common-cancel")).clicked();
            });
        });
        if confirmed {
            if skip {
                s.browser.change(None, Some(true));
            }
            self.remove(inv, s, action);
        }
        self.removal = if confirmed || cancel || modal.should_close() {
            None
        } else {
            Some((action, skip))
        };
    }

    pub(super) fn row_commands(
        &mut self,
        response: &egui::Response,
        inv: &Inventory,
        s: &mut PlacerSources,
        row: Uuid,
        requests: &mut Vec<Request>,
    ) {
        if response.drag_started_by(egui::PointerButton::Primary) && model::object(inv, row).is_some() {
            egui::DragAndDrop::set_payload(&response.ctx, DragRow(row));
        }
        response.context_menu(|ui| {
            if ui
                .add_enabled(
                    actions::original(inv, row).is_some(),
                    egui::Button::new(tr!("ui-inventory-context-find-original")),
                )
                .on_disabled_hover_text(tr!("placer-history-source"))
                .clicked()
            {
                requests.push(Request::ArrangeFindOriginal(row));
                ui.close();
            }
            if s.browser.directly_hidden(row) {
                if ui.button(tr!("arrange-restore-row")).clicked() {
                    s.set_hidden(inv, row, false);
                    self.generation = None;
                    ui.close();
                }
            } else if !s.browser.hidden(inv, row) && row != inv.root && Some(row) != model::pack_root(inv) {
                let label = if pack_edit::pack_link(inv, row) {
                    tr!("arrange-unlink-row")
                } else {
                    tr!("arrange-hide-row")
                };
                if ui.add_enabled(!s.pending(), egui::Button::new(label)).clicked() {
                    self.ask_remove(inv, s, row);
                    ui.close();
                }
            }
            if pack_edit::row_destination(inv, row).is_some() {
                for (cmd, label) in [
                    (PackCommand::Rename, tr!("common-rename")),
                    (PackCommand::Copy, tr!("common-copy")),
                    (PackCommand::Cut, tr!("common-cut")),
                    (PackCommand::Paste, tr!("common-paste")),
                ] {
                    if ui.button(label).clicked() {
                        requests.push(Request::PlacerCommand {
                            item: row,
                            anchor: response.rect.left_bottom(),
                            command: cmd,
                        });
                        ui.close();
                    }
                }
            }
        });
    }
}

pub(super) fn drop_row(
    ui: &egui::Ui,
    p: &crate::theme::Palette,
    rect: egui::Rect,
    inv: &Inventory,
    row: Uuid,
    writable: bool,
) -> Option<PackEdit> {
    let from = egui::DragAndDrop::payload::<DragRow>(ui.ctx())?.0;
    let plan = plan_drop(inv, from, row, writable);
    let valid = plan.is_some();
    let moving = matches!(plan, Some(PackEdit::MoveLink { .. }));
    crate::ui::inventory::tree::drop_outline(ui, p, rect, valid);
    crate::ui::inventory::drag::feedback(
        ui.ctx(),
        if !valid {
            egui::CursorIcon::NotAllowed
        } else if moving {
            egui::CursorIcon::Move
        } else {
            egui::CursorIcon::Copy
        },
    );
    if ui.input(|i| i.pointer.button_released(egui::PointerButton::Primary)) {
        egui::DragAndDrop::clear_payload(ui.ctx());
        return plan;
    }
    None
}

fn plan_drop(inv: &Inventory, from: Uuid, folder: Uuid, writable: bool) -> Option<PackEdit> {
    if !writable || !model::pack_folder(inv, folder) || actions::parent(inv, from) == Some(folder) || model::object(inv, from).is_none() {
        return None;
    }
    if pack_edit::pack_link(inv, from) {
        Some(PackEdit::MoveLink { item: from, folder })
    } else {
        Some(PackEdit::Add {
            folder: Some(folder),
            items: vec![from],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build::object_placer_source::tests::{id, inventory};

    #[test]
    fn arrange_browser_drops_copy_inventory_links_move_pack_links_and_refuse_inventory_destinations() {
        let inv = inventory();
        assert_eq!(
            plan_drop(&inv, id(10), id(4), true),
            Some(PackEdit::Add {
                folder: Some(id(4)),
                items: vec![id(10)]
            })
        );
        assert_eq!(
            plan_drop(&inv, id(20), id(5), true),
            Some(PackEdit::MoveLink {
                item: id(20),
                folder: id(5)
            })
        );
        for folder in [id(4), id(6), id(1)] {
            assert!(plan_drop(&inv, id(20), folder, true).is_none());
        }
        assert!(plan_drop(&inv, id(20), id(5), false).is_none());
    }
}

//! Scoped Explorer commands for the Asset Packs window. The clipboard is the
//! viewer's normal inventory clipboard; selected rows in other windows are
//! independent of the single draft selection in the pack tree.
use super::*;
use crate::build::{object_placer_source as packs, pack_edit};
use crate::ui::menu;
use aurora_i18n::tr;

#[derive(Debug, Clone, PartialEq)]
pub enum PackCommand {
    Folder,
    Rename,
    Copy,
    Cut,
    Paste,
    PasteMarker(String),
    Delete,
}

/// The caller owns tree focus. Consume the platform clipboard event together
/// with its optional key event so the same gesture cannot run twice.
pub(crate) fn shortcut(ui: &egui::Ui) -> Option<PackCommand> {
    ui.input_mut(|i| {
        let mut command = None;
        i.events.retain(|event| {
            let cmd = match event {
                egui::Event::Copy => PackCommand::Copy,
                egui::Event::Cut => PackCommand::Cut,
                egui::Event::Paste(text) => PackCommand::PasteMarker(text.clone()),
                egui::Event::Key {
                    key,
                    pressed: true,
                    repeat: false,
                    modifiers,
                    ..
                } if !modifiers.alt && !modifiers.shift => match key {
                    egui::Key::C if modifiers.command => PackCommand::Copy,
                    egui::Key::X if modifiers.command => PackCommand::Cut,
                    egui::Key::V if modifiers.command => PackCommand::Paste,
                    egui::Key::F2 if modifiers.is_none() => PackCommand::Rename,
                    egui::Key::Delete if modifiers.is_none() => PackCommand::Delete,
                    _ => return true,
                },
                _ => return true,
            };
            if command.is_none() || matches!(cmd, PackCommand::PasteMarker(_)) {
                command = Some(cmd);
            }
            false
        });
        command
    })
}

#[derive(Clone, Copy, Eq, PartialEq, Debug)]
enum Paste {
    Duplicate,
    Import,
    Move,
}

fn paste(inv: &Inventory, to: Uuid, ids: &[Uuid], cut: bool, prefs: &InventoryPreferences, facts: &Facts) -> Option<Paste> {
    if !packs::pack_folder(inv, to) || !rules::destination(inv, to) || ids.is_empty() {
        return None;
    }
    if ids
        .iter()
        .any(|id| rules::under(inv, to, *id) || packs::pack_root(inv) == Some(*id))
    {
        return None;
    }
    if ids.iter().all(|id| pack_edit::member(inv, *id)) {
        if cut {
            return rules::paste_allowed(inv, ids, to, true, false, &prefs.protected, &facts.worn).then_some(Paste::Move);
        }
        return Some(Paste::Duplicate);
    }
    // In a pack, an external cut can only import links. Preserve the originals
    // and leave the cut clipboard untouched.
    ids.iter()
        .any(|id| {
            packs::import_candidate(inv, *id)
                && !packs::in_packs(inv, *id)
                && !rules::parent(inv, *id).is_some_and(|p| packs::in_packs(inv, p))
        })
        .then_some(Paste::Import)
}

fn enabled(command: &PackCommand, inv: &Inventory, row: Uuid, st: &InventoryUi, prefs: &InventoryPreferences, facts: &Facts) -> bool {
    let Some(to) = pack_edit::row_destination(inv, row) else {
        return false;
    };
    let mutable = pack_edit::member(inv, row) && rules::mutable(inv, row);
    match command {
        PackCommand::Copy => mutable,
        PackCommand::Cut => mutable && rules::relocatable(inv, row, &prefs.protected) && facts.rlva.removable(inv, row),
        PackCommand::Paste | PackCommand::PasteMarker(_) => {
            st.pending.is_none() && paste(inv, to, &st.clipboard, st.cut, prefs, facts).is_some()
        }
        PackCommand::Folder => st.pending.is_none() && rules::destination(inv, to),
        PackCommand::Rename => st.pending.is_none() && mutable,
        PackCommand::Delete => st.pending.is_none() && mutable && delete::allowed(inv, &[row], prefs, facts),
    }
}

#[allow(clippy::too_many_arguments)]
fn execute(
    ctx: &egui::Context,
    inv: &Inventory,
    row: Uuid,
    anchor: egui::Pos2,
    cmd: PackCommand,
    st: &mut InventoryUi,
    prefs: &InventoryPreferences,
    facts: &Facts,
    actions: &mut Vec<InvAction>,
) {
    if !enabled(&cmd, inv, row, st, prefs, facts) || st.placer_rename.is_some() {
        return;
    }
    let Some(to) = pack_edit::row_destination(inv, row) else { return };
    match cmd {
        PackCommand::Folder => actions.push(InvAction::NewPlacerFolder(to)),
        PackCommand::Rename => {
            st.placer_rename = Some((
                anchor,
                InlineRename {
                    id: row,
                    name: packs::label(inv, row).into(),
                    focus: true,
                },
            ));
        }
        PackCommand::Copy | PackCommand::Cut => clipboard::store(ctx, st, vec![row], cmd == PackCommand::Cut),
        PackCommand::Delete => {
            delete::confirm_or_run(inv, st, prefs, facts, actions, vec![row]);
            if st.has_placer_delete(row) {
                st.placer_delete = Some(row);
            }
        }
        PackCommand::Paste | PackCommand::PasteMarker(_) => {
            if let PackCommand::PasteMarker(text) = &cmd
                && !clipboard::holds_marker(st, text)
            {
                return;
            }
            match paste(inv, to, &st.clipboard, st.cut, prefs, facts) {
                Some(Paste::Duplicate) => actions.push(InvAction::CopyPlacerRows {
                    folder: to,
                    items: st.clipboard.clone(),
                }),
                Some(Paste::Import) => actions.push(InvAction::AddPlacerLinks {
                    folder: to,
                    items: st.clipboard.clone(),
                }),
                Some(Paste::Move) => clipboard::paste(inv, to, false, st, prefs, facts, actions),
                None => {}
            }
        }
    }
}

pub(super) fn show(
    ctx: &egui::Context,
    p: &Palette,
    inv: &Inventory,
    st: &mut InventoryUi,
    prefs: &InventoryPreferences,
    facts: &Facts,
    actions: &mut Vec<InvAction>,
) {
    let mut selected = st.placer_command.take();
    if let Some((row, anchor)) = st.placer_menu {
        let mut open = pack_edit::row_destination(inv, row).is_some();
        if open {
            menu::popup_at(ctx, egui::Id::unique("pack_tree_edit_menu"), anchor, &mut open, p, |ui| {
                for (cmd, icon, label) in [
                    (PackCommand::Folder, "folder-filled", tr!("common-new-folder")),
                    (PackCommand::Cut, "cut", tr!("common-cut")),
                    (PackCommand::Copy, "copy-filled", tr!("common-copy")),
                    (PackCommand::Paste, "clipboard-text-filled", tr!("common-paste")),
                    (PackCommand::Rename, "pencil-filled", tr!("common-rename")),
                    (PackCommand::Delete, "trash-filled", tr!("common-delete")),
                ] {
                    if menu::item_if(ui, p, icon, label, enabled(&cmd, inv, row, st, prefs, facts)) {
                        selected = Some((row, anchor, cmd));
                    }
                }
            });
        }
        if !open || selected.is_some() {
            st.placer_menu = None;
        }
    }
    if let Some((row, anchor, cmd)) = selected {
        execute(ctx, inv, row, anchor, cmd, st, prefs, facts, actions);
    }
    let Some((anchor, mut edit)) = st.placer_rename.take() else {
        return;
    };
    if !pack_edit::member(inv, edit.id) || !rules::mutable(inv, edit.id) {
        return;
    }
    let mut keep = true;
    let pos = egui::pos2(
        anchor.x.min(ctx.content_rect().right() - 232.).max(ctx.content_rect().left()),
        anchor.y.min(ctx.content_rect().bottom() - 36.).max(ctx.content_rect().top()),
    );
    egui::Area::new(egui::Id::unique("pack_tree_rename"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_width(212.);
                let text = widgets::restricted_text_field(ui, true, &mut edit.name, widgets::TextPolicy::PrintableNoPipe, |s, _| {
                    egui::TextEdit::singleline(s)
                        .id(egui::Id::unique(("pack_tree_name", edit.id)))
                        .char_limit(63)
                        .desired_width(f32::INFINITY)
                });
                if edit.focus {
                    text.request_focus();
                    if let Some(mut state) = egui::TextEdit::load_state(ctx, text.id) {
                        state.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                            egui::text::CCursor::new(0),
                            egui::text::CCursor::new(edit.name.chars().count()),
                        )));
                        state.store(ctx, text.id);
                    }
                    edit.focus = false;
                    return;
                }
                if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                    keep = false;
                    return;
                }
                let accepted = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
                if accepted || text.lost_focus() {
                    if st.pending.is_some() {
                        keep = false;
                        return;
                    }
                    match pack_edit::rename(inv, edit.id, &edit.name) {
                        Ok(Some(change)) => {
                            actions.push(InvAction::Edit(change));
                            keep = false;
                        }
                        Ok(None) => keep = false,
                        Err(reason) => {
                            actions.push(InvAction::Notice(reason));
                            edit.focus = true;
                        }
                    }
                }
            });
        });
    if keep {
        st.placer_rename = Some((anchor, edit));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build::object_placer_source::tests::{id, inventory};

    #[test]
    fn placer_pack_clipboard_pins_row_identity_and_checks_external_text() {
        let inv = inventory();
        let ctx = egui::Context::default();
        let mut st = InventoryUi::default();
        let prefs = InventoryPreferences::default();
        let facts = Facts::default();
        let mut actions = Vec::new();
        let at = egui::Pos2::ZERO;
        st.selection.insert(id(10));
        execute(&ctx, &inv, id(20), at, PackCommand::Copy, &mut st, &prefs, &facts, &mut actions);
        assert_eq!(st.clipboard, [id(20)]);
        assert!(st.selection.contains(&id(10)));
        execute(
            &ctx,
            &inv,
            id(5),
            at,
            PackCommand::PasteMarker("different clipboard".into()),
            &mut st,
            &prefs,
            &facts,
            &mut actions,
        );
        assert!(actions.is_empty());
        execute(
            &ctx,
            &inv,
            id(5),
            at,
            PackCommand::PasteMarker(id(20).to_string()),
            &mut st,
            &prefs,
            &facts,
            &mut actions,
        );
        assert!(matches!(actions.as_slice(), [InvAction::CopyPlacerRows { folder,items }] if *folder==id(5) && items==&[id(20)]));
        assert_eq!(paste(&inv, id(4), &[id(11)], true, &prefs, &facts), Some(Paste::Import));
        assert_eq!(paste(&inv, id(5), &[id(4)], false, &prefs, &facts), None);
        assert_eq!(paste(&inv, id(6), &[id(20)], false, &prefs, &facts), None);
        assert_eq!(paste(&inv, id(5), &[id(20)], true, &prefs, &facts), Some(Paste::Move));
    }

    #[test]
    fn placer_pack_close_cancels_only_pack_rename_and_delete_confirmation() {
        let inv = inventory();
        let ctx = egui::Context::default();
        let mut st = InventoryUi::default();
        let prefs = InventoryPreferences {
            confirm_delete: true,
            ..Default::default()
        };
        let facts = Facts::default();
        let mut actions = Vec::new();
        let at = egui::Pos2::ZERO;
        execute(&ctx, &inv, id(20), at, PackCommand::Rename, &mut st, &prefs, &facts, &mut actions);
        assert_eq!(st.placer_rename.as_ref().unwrap().1.id, id(20));
        st.close_placer_commands();
        assert!(!st.placer_commands_open());
        assert!(actions.is_empty());
        st.dialog = Some(EditDialog::Delete(vec![id(10)], false));
        st.close_placer_commands();
        assert!(st.has_placer_delete(id(10)));
        st.dialog = None;
        execute(&ctx, &inv, id(20), at, PackCommand::Delete, &mut st, &prefs, &facts, &mut actions);
        assert!(st.has_placer_delete(id(20)));
        assert!(st.placer_commands_open());
        st.close_placer_commands();
        assert!(st.dialog.is_none());
        assert!(actions.is_empty());
    }
}

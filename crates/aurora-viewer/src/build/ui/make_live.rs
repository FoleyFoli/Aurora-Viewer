//! Capture the exact scope at the moment Make Live is pressed.
use super::{BuildTool, Palette, World, draft_entries, widgets};
use crate::build::local_draft::{DraftBook, DraftStatus};
use aurora_i18n::tr;
use std::collections::HashSet;
use std::sync::Arc;
use uuid::Uuid;

#[derive(Clone)]
struct Request {
    all: Arc<[Uuid]>,
    selected: Arc<[Uuid]>,
    selected_lines: usize,
}

impl Request {
    fn snapshot(book: &DraftBook, selection: Vec<Uuid>) -> Self {
        let selection = selection.into_iter().collect::<HashSet<_>>();
        let all: Arc<[Uuid]> = book
            .entries()
            .iter()
            .filter(|e| e.status == DraftStatus::Local)
            .map(|e| e.id)
            .collect();
        let selected = all.iter().copied().filter(|id| selection.contains(id)).collect();
        let selected_lines = book
            .lines()
            .filter(|line| book.line_editable(line) && line.members.iter().all(|id| selection.contains(id)))
            .count();
        Self {
            all,
            selected,
            selected_lines,
        }
    }

    fn partial(&self) -> bool {
        !self.selected.is_empty() && self.selected.len() < self.all.len()
    }
}

impl BuildTool {
    pub(crate) fn can_make_live(&self, world: &World) -> bool {
        !self.draft_publishing() && self.can_queue_local_entries(world)
    }

    pub(crate) fn menu_make_live(&mut self, ctx: &egui::Context, world: &World) {
        if !self.can_make_live(world) {
            return;
        }
        let request = Request::snapshot(self.draft_book.as_ref().unwrap(), self.selected_draft_ids());
        ctx.data_mut(|d| d.insert_temp(request_id(world), request));
    }
}

fn request_id(world: &World) -> egui::Id {
    egui::Id::unique((
        "arrange-make-live",
        world.agent_id,
        world.main_region,
        world
            .main_region
            .and_then(|h| world.regions.get(&h))
            .and_then(|r| r.info.as_ref())
            .map(|i| i.region_id),
    ))
}

pub(super) fn controls(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, world: &World) {
    let id = request_id(world);
    let clear_id = id.with("clear");
    let can_publish = tool.can_make_live(world);
    if !can_publish {
        ui.data_mut(|data| data.remove::<Request>(id));
    }
    if world.rlva.has("showinv") || world.rlva_drops_picks() {
        ui.data_mut(|data| data.remove::<Request>(clear_id));
        return;
    }
    let valid = tool.draft_context_matches(world) && tool.draft_book.as_ref().is_some_and(|book| !book.write_failed());
    let totals = tool.draft_book.as_ref().map(|book| book.summary()).unwrap_or_default();
    let busy = tool.draft_publishing();
    ui.horizontal(|ui| {
        let size = egui::vec2(((ui.available_width() - ui.spacing().item_spacing.x) / 2.).max(1.), 32.);
        if widgets::action_button_compact(
            ui,
            p,
            "trash-filled",
            tr!("arrange-clear-draft"),
            widgets::ActionKind::SoftDanger,
            size,
            valid && !busy && totals.local > 0,
        )
        .on_hover_text(tr!("scene-clear-draft-help"))
        .clicked()
        {
            let request = Request::snapshot(tool.draft_book.as_ref().unwrap(), Vec::new());
            ui.data_mut(|data| {
                data.remove::<Request>(id);
                data.insert_temp(clear_id, request);
            });
        }
        if busy {
            if widgets::action_button_compact(
                ui,
                p,
                "player-stop-filled",
                tr!("arrange-draft-stop"),
                widgets::ActionKind::Caution,
                size,
                true,
            )
            .clicked()
            {
                tool.stop_draft_queue();
            }
        } else if widgets::action_button_compact(
            ui,
            p,
            "upload",
            tr!("arrange-make-live"),
            widgets::ActionKind::Primary,
            size,
            can_publish,
        )
        .clicked()
        {
            ui.data_mut(|data| data.remove::<Request>(clear_id));
            tool.menu_make_live(ui.ctx(), world);
            ui.data_mut(|data| data.remove::<bool>(id.with("selected")));
        }
    });
    clear_confirmation(ui, p, tool, world, clear_id, valid && !busy);
    if !tool.local_mode {
        feedback(ui, p, tool, world);
    }
    let Some(request) = ui.data(|data| data.get_temp::<Request>(id)) else {
        return;
    };
    let mut selected = request.partial() && ui.data(|data| data.get_temp::<bool>(id.with("selected"))).unwrap_or(true);
    let mut publish = false;
    let mut cancelled = false;
    let modal = widgets::Modal::new(id.with("confirm")).show(ui.ctx(), |ui| {
        ui.set_max_width(420.);
        ui.strong(tr!("arrange-make-live"));
        if request.partial() {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut selected, true, tr!("scene-live-selected", count = request.selected.len()));
                ui.selectable_value(&mut selected, false, tr!("scene-live-all", count = request.all.len()));
            });
        }
        let ids = if selected { &request.selected } else { &request.all };
        ui.label(tr!("scene-live-confirm-count", count = ids.len()));
        if selected && request.selected_lines > 0 {
            ui.label(tr!(
                "arrange-selection-line-scope",
                lines = request.selected_lines,
                objects = request.selected.len()
            ));
        }
        super::draft_parcels::review(ui, p, tool, world, ids);
        let ready = tool.draft_parcel_preflight(world, ids);
        if let Err(reason) = &ready
            && reason == tr!("scene-parcels-scope-changed")
        {
            ui.colored_label(p.warn, reason);
        }
        ui.horizontal(|ui| {
            let confirm = widgets::action_button_compact(
                ui,
                p,
                "upload",
                tr!("arrange-make-live"),
                widgets::ActionKind::Primary,
                egui::vec2(0., 28.),
                ready.is_ok(),
            );
            publish = confirm.clicked();
            if let Err(reason) = &ready {
                confirm.on_disabled_hover_text(reason);
            }
            cancelled = widgets::flat_button(ui, p, tr!("common-cancel")).clicked();
        });
    });
    ui.data_mut(|data| data.insert_temp(id.with("selected"), selected));
    if publish && tool.can_make_live(world) {
        let ids = if selected { &request.selected } else { &request.all };
        if let Err(reason) = tool.publish_reviewed_local_entries(world, ids) {
            tool.draft_session.notice = reason;
        }
    }
    if publish || cancelled || modal.should_close() || busy || totals.local == 0 {
        ui.data_mut(|data| {
            data.remove::<Request>(id);
            data.remove::<bool>(id.with("selected"));
        });
    }
}

fn clear_confirmation(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, world: &World, id: egui::Id, enabled: bool) {
    let Some(request) = ui.data(|data| data.get_temp::<Request>(id)) else {
        return;
    };
    let same_scope = enabled
        && tool.draft_book.as_ref().is_some_and(|book| {
            let current = Request::snapshot(book, Vec::new());
            current.all == request.all
        });
    if !same_scope {
        ui.data_mut(|data| data.remove::<Request>(id));
        return;
    }
    let mut clear = false;
    let mut cancelled = false;
    let modal = widgets::Modal::new(id.with("confirm")).show(ui.ctx(), |ui| {
        ui.set_max_width(360.);
        ui.strong(tr!("arrange-clear-draft"));
        ui.label(tr!("scene-clear-confirm", count = request.all.len()));
        ui.weak(tr!("scene-clear-undo"));
        ui.horizontal(|ui| {
            clear = widgets::action_button(
                ui,
                p,
                "trash-filled",
                tr!("arrange-clear-draft"),
                widgets::ActionKind::Danger,
                egui::vec2(0., 28.),
            )
            .clicked();
            cancelled = widgets::flat_button(ui, p, tr!("common-cancel")).clicked();
        });
    });
    if clear {
        tool.enter_arrange_select(world);
        tool.clear_local_drafts_only(world);
    }
    if clear || cancelled || modal.should_close() {
        ui.data_mut(|data| data.remove::<Request>(id));
    }
}

pub(super) fn feedback(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, world: &World) {
    let valid = tool.draft_context_matches(world);
    if !valid || tool.draft_book.as_ref().is_some_and(|b| b.write_failed()) {
        if !tool.draft_session.notice.is_empty() || tool.draft_book.as_ref().is_some_and(|b| b.write_failed()) {
            super::status_icon(
                ui,
                p,
                if tool.draft_session.notice.is_empty() {
                    tr!("arrange-draft-write-failed")
                } else {
                    &tool.draft_session.notice
                },
            );
            if widgets::flat_button(ui, p, tr!("arrange-draft-reopen")).clicked() {
                tool.reopen_draft();
            }
        }
        return;
    }
    if world.rlva.has("showinv") || world.rlva_drops_picks() {
        return;
    }
    let totals = tool.draft_book.as_ref().unwrap().summary();
    let busy = tool.draft_publishing();
    if let Some(progress) = tool.publication_progress(world) {
        ui.add(egui::Label::new(egui::RichText::new(progress).weak()).truncate());
    }
    if !busy {
        draft_entries::recovery(ui, p, tool, world);
    }
    let notice = &tool.draft_session.notice;
    let recovery_explains_notice = !busy && totals.in_flight > 0 && notice == tr!("arrange-draft-uncertain");
    if !notice.is_empty() && !recovery_explains_notice {
        super::status_icon(ui, p, notice);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build::local_draft::DraftEntry;

    #[test]
    fn arrange_local_make_live_confirmation_keeps_the_original_selected_and_all_candidates() {
        let item = Uuid::new_v4();
        let entries: Vec<_> = (0..5)
            .map(|i| DraftEntry::new(item, [i as f32, 0., 0.], [0., 0., 0., 1.], [1.; 3], None))
            .collect();
        let ids: Vec<_> = entries.iter().map(|e| e.id).collect();
        let mut book = DraftBook::memory();
        book.add(entries).unwrap();
        book.begin_publish(ids[0]).unwrap();
        book.confirm_publish(ids[0], Uuid::new_v4()).unwrap();
        book.begin_publish(ids[1]).unwrap();
        let request = Request::snapshot(&book, vec![ids[4], ids[1], ids[2], ids[2], Uuid::new_v4()]);
        assert!(request.partial());
        assert_eq!(&*request.selected, &[ids[2], ids[4]]);
        assert_eq!(&*request.all, &ids[2..]);
        book.remove(ids[4]).unwrap();
        assert_eq!(&*request.selected, &[ids[2], ids[4]], "the prompt owns its snapshot");
        for selection in [vec![], vec![ids[2], ids[3]]] {
            let request = Request::snapshot(&book, selection);
            assert!(!request.partial());
            assert_eq!(&*request.all, &[ids[2], ids[3]]);
        }
    }
}

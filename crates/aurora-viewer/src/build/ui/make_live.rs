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

    fn needs_confirmation(&self, automatic: bool) -> bool {
        !automatic || self.partial()
    }

    fn partial(&self) -> bool {
        !self.selected.is_empty() && self.selected.len() < self.all.len()
    }
}

impl BuildTool {
    pub(crate) fn can_make_live(&self, world: &World) -> bool {
        self.draft_context_matches(world)
            && !self.draft_publishing()
            && !world.rlva.has("showinv")
            && !world.rlva_drops_picks()
            && world.rlva_can_rez(None)
            && self.draft_book.as_ref().is_some_and(|book| {
                let totals = book.summary();
                !book.write_failed() && totals.local > 0 && totals.in_flight == 0
            })
    }

    pub(crate) fn menu_make_live(&mut self, ctx: &egui::Context, world: &World) {
        if !self.can_make_live(world) {
            return;
        }
        let request = Request::snapshot(self.draft_book.as_ref().unwrap(), self.selected_draft_ids());
        if request.needs_confirmation(self.draft_session.finalize_after_edits) {
            ctx.data_mut(|d| d.insert_temp(request_id(world), request));
        } else {
            self.publish_local_entries(world, &request.all);
        }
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

pub(super) fn controls(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, world: &World, highlights: &mut bool) {
    let id = request_id(world);
    let can_publish = tool.can_make_live(world);
    if !can_publish {
        ui.data_mut(|data| data.remove::<Request>(id));
    }
    let valid = tool.draft_context_matches(world);
    if !valid || tool.draft_book.as_ref().is_some_and(|b| b.write_failed()) {
        if !tool.draft_session.notice.is_empty() || tool.draft_book.as_ref().is_some_and(|b| b.write_failed()) {
            ui.colored_label(
                p.amber,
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
    let mut auto = tool.draft_session.finalize_after_edits;
    if widgets::checkbox(ui, p, &mut auto, tr!("arrange-finalize-edits")).changed() {
        tool.set_finalize_after_edits(auto);
    }
    let busy = tool.draft_publishing();
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled_ui(totals.local + totals.in_flight > 0, |ui| {
                widgets::flat_button(ui, p, tr!("arrange-clear-draft"))
            })
            .inner
            .on_hover_text(tr!("arrange-clear-draft-help"))
            .clicked()
        {
            tool.enter_arrange_select(world);
            tool.clear_local_placements(world);
            ui.data_mut(|d| d.remove::<Request>(id));
        }
        if busy {
            if widgets::flat_button(ui, p, tr!("arrange-draft-stop")).clicked() {
                tool.stop_draft_queue();
            }
        } else if ui
            .add_enabled_ui(can_publish, |ui| widgets::flat_button(ui, p, tr!("arrange-make-live")))
            .inner
            .clicked()
        {
            tool.menu_make_live(ui.ctx(), world);
        }
        if tool.local_mode {
            let count = (totals.local > 0).then(|| tr!("arrange-local-count", count = totals.local));
            let spacing = ui.spacing().item_spacing.x;
            let count_width = count.as_ref().map_or(0., |label| {
                ui.painter()
                    .layout_no_wrap(label.clone(), egui::TextStyle::Body.resolve(ui.style()), p.ink)
                    .size()
                    .x
                    + spacing
            });
            // Two source buttons, selection options and the debug-history button
            // are a single right-to-left group. Move them together on narrow panels.
            if ui.available_size_before_wrap().x < 32. + 32. + 25. + 23. + 3. * spacing + count_width {
                ui.end_row();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                super::arrange_source::sample_buttons(ui, p, tool, world, highlights);
                super::arrange_source::selection_options(ui, p, tool, world);
                super::browser_diagnostics::button(ui, p, tool, world);
                if let Some(count) = count {
                    ui.weak(count);
                }
            });
        } else if totals.local > 0 {
            ui.weak(tr!("arrange-local-count", count = totals.local));
        }
    });
    if let Some(progress) = tool.publication_progress(world) {
        ui.weak(progress);
    }
    if !busy {
        draft_entries::recovery(ui, p, tool, world);
    }
    let notice = &tool.draft_session.notice;
    let recovery_explains_notice = !busy && totals.in_flight > 0 && notice == tr!("arrange-draft-uncertain");
    if !notice.is_empty() && !recovery_explains_notice {
        ui.colored_label(p.amber, notice);
    }
    let Some(request) = ui.data(|d| d.get_temp::<Request>(id)) else {
        return;
    };
    let mut answer = None;
    let mut cancelled = false;
    let partial = request.partial();
    let modal = widgets::Modal::new(id.with("confirm")).show(ui.ctx(), |ui| {
        ui.set_max_width(360.);
        ui.strong(tr!("arrange-make-live"));
        if request.selected_lines > 0 {
            ui.label(tr!(
                "arrange-selection-line-scope",
                lines = request.selected_lines,
                objects = request.selected.len()
            ));
        }
        ui.label(if partial {
            tr!("arrange-publish-which", selected = request.selected.len(), all = request.all.len())
        } else {
            tr!("arrange-publish-confirm", count = request.all.len())
        });
        ui.horizontal_wrapped(|ui| {
            if partial
                && ui
                    .button(tr!("arrange-publish-selection", count = request.selected.len()))
                    .clicked()
            {
                answer = Some(true);
            }
            if ui.button(tr!("arrange-publish-all", count = request.all.len())).clicked() {
                answer = Some(false);
            }
            if ui.button(tr!("common-cancel")).clicked() {
                cancelled = true;
            }
        });
    });
    if let Some(selected) = answer
        && tool.can_make_live(world)
    {
        let ids = if selected { &request.selected } else { &request.all };
        if tool.draft_book.as_ref().is_some_and(|book| {
            ids.iter()
                .all(|id| book.entry(*id).is_some_and(|entry| entry.status == DraftStatus::Local))
        }) {
            tool.publish_local_entries(world, ids);
        }
    }
    if answer.is_some() || cancelled || modal.should_close() || busy || totals.local == 0 {
        ui.data_mut(|d| d.remove::<Request>(id));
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
        assert!(request.needs_confirmation(false) && request.needs_confirmation(true));
        assert_eq!(&*request.selected, &[ids[2], ids[4]]);
        assert_eq!(&*request.all, &ids[2..]);
        book.remove(ids[4]).unwrap();
        assert_eq!(&*request.selected, &[ids[2], ids[4]], "the prompt owns its snapshot");
        for selection in [vec![], vec![ids[2], ids[3]]] {
            let request = Request::snapshot(&book, selection);
            assert!(request.needs_confirmation(false));
            assert!(!request.needs_confirmation(true));
            assert_eq!(&*request.all, &[ids[2], ids[3]]);
        }
    }
}

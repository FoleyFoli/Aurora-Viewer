//! Arrange drafts have no simulator root for Sit, Touch, Take or Pay.
use super::*;
use aurora_i18n::tr;

impl App {
    pub(in crate::app) fn open_arrange_selection_menu(&mut self, scope: crate::build::object_placer::ArrangeMenuSelection) {
        self.context_menu = None;
        self.build.release_menu_selection(&self.world);
        let ppp = self.egui_ctx.pixels_per_point().max(0.1);
        self.placement_menu_input.arrange = Some((egui::pos2(self.cursor_pos.0 / ppp, self.cursor_pos.1 / ppp), scope));
        self.world.ui_sounds.push(UiSound::PieMenuAppear);
        self.egui_ctx.request_repaint();
    }
    pub(in crate::app) fn arrange_deletable_roots(&self, scope: &crate::build::object_placer::ArrangeMenuSelection) -> Option<Vec<usize>> {
        self.build
            .arrange_live_delete_roots(&self.world, &self.settings.build, scope)
            .filter(|roots| roots.iter().all(|idx| self.object_facts(*idx).delete))
    }

    pub(in crate::app) fn arrange_context_popup(&mut self, ctx: &egui::Context, palette: &crate::theme::Palette) {
        use crate::ui::menu;
        let Some((pos, scope)) = self.placement_menu_input.arrange.take() else {
            return;
        };
        if !self.build.arrange_menu_current(&self.world, &scope) {
            return;
        }
        let local = !scope.local.is_empty();
        let live = !scope.live.is_empty();
        let count = scope.live.len() + scope.local.len();
        let mut open = true;
        let mut handled = true;
        menu::popup_at(ctx, egui::Id::unique("arrange-viewport-menu"), pos, &mut open, palette, |ui| {
            ui.strong(tr!(
                "arrange-menu-scope",
                local = scope.local.len(),
                live = scope.live.len(),
                lines = scope.lines.len()
            ));
            menu::separator(ui, palette);
            if local && !live {
                let editable = self.build.arrange_menu_can_remove(&self.world, &scope);
                if menu::item_if(ui, palette, "arrows-move", tr!("arrange-menu-move"), editable) {
                    self.build.arm_arrange_local_move();
                    return;
                }
                if let Some(line) = self.build.single_selected_local_line()
                    && menu::item_if(ui, palette, "pencil-filled", tr!("arrange-menu-line"), editable)
                {
                    self.build.leave_arrange_select();
                    self.build.edit_selected_local_line(&self.world, line);
                    return;
                }
            }
            if local
                && menu::item_if(
                    ui,
                    palette,
                    "world-filled",
                    tr!("arrange-make-live"),
                    self.build.can_make_live(&self.world),
                )
            {
                self.build.menu_make_live(ctx, &self.world);
                return;
            }
            if let Some(item) = scope.source
                && local
                && !live
                && self.build.can_use_draft_source(&self.world, item)
                && menu::item(ui, palette, "color-picker", tr!("arrange-use-selection"))
            {
                self.build.use_sample(&self.world, item);
                return;
            }
            if let Some(item) = scope.source
                && self.world.inventory.items.contains_key(&item)
                && !self.world.rlva.has("showinv")
                && menu::item(ui, palette, "folder-open-filled", tr!("arrange-menu-original"))
            {
                ui::widgets::open_floater(ctx, "inventory", &mut self.panels.inventory);
                self.inventory_ui.show_original(&self.world.inventory, item);
                return;
            }
            let erasable = self.build.arrange_menu_can_remove(&self.world, &scope);
            if menu::item_tip(
                ui,
                palette,
                "trash-filled",
                &tr!("arrange-menu-delete", count = count),
                erasable,
                if local && live { tr!("arrange-menu-split") } else { "" },
            ) {
                self.build.arrange_menu_remove(&self.world, &scope);
                return;
            }
            if menu::item(ui, palette, "deselect", tr!("arrange-menu-deselect")) {
                self.build.enter_arrange_select(&self.world);
                return;
            }
            handled = false;
        });
        if open && !handled {
            self.placement_menu_input.arrange = Some((pos, scope));
        }
    }
}

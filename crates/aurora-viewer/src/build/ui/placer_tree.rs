//! The pack manager's draft selection and disclosure controls are independent.
//! Folder contents are read only for expanded branches of the curated collection.
use super::{Request, compact};
use crate::build::object_placer_source::{self as model, PlacerSources};
use crate::theme::Palette;
use crate::ui::inventory::tree;
use crate::world::inventory::{FetchState, Inventory};
use std::collections::HashSet;
use std::time::{Duration, Instant};
use uuid::Uuid;

#[path = "browser_commands.rs"]
mod browser_commands;

#[derive(Clone, Copy)]
struct Row {
    id: Uuid,
    depth: usize,
    folder: bool,
    children: bool,
}

#[derive(Default)]
pub(super) struct State {
    pub(super) layer: Option<egui::LayerId>,
    root: Option<Uuid>,
    expanded: HashSet<Uuid>,
    rows: Vec<Row>,
    generation: Option<u64>,
    next_read: Option<Instant>,
    pool_summary: Option<((u64, u64, u64, u64), (usize, u64, usize))>,
    draft: Option<Uuid>,
    source_row: Option<Uuid>,
    inventory_root: Option<Uuid>,
    reveal: bool,
    pub(super) query: String,
    pub(super) collapsed: bool,
    pub(super) show_hidden: bool,
    removal: Option<(browser_commands::Removal, bool)>,
}

fn unavailable_link(inv: &Inventory, row: Uuid) -> bool {
    inv.items.get(&row).is_some_and(|i| {
        i.asset_type == 24
            && matches!(i.inv_type, 6 | 17)
            && !crate::world::inventory::actions::library(inv, row)
            && !inv.in_folder_type(row, 14)
            && crate::world::inventory::actions::original(inv, row).is_none()
    })
}

fn browser_entries(inv: &Inventory, folder: Uuid, inline: bool) -> Vec<Uuid> {
    let mut rows = model::entries(inv, folder);
    if inline && let Some(f) = inv.folders.get(&folder) {
        let before = rows.len();
        rows.extend(
            f.items
                .iter()
                .copied()
                .filter(|r| crate::world::inventory::actions::parent(inv, *r) == Some(folder) && unavailable_link(inv, *r)),
        );
        if rows.len() != before {
            rows.sort_by_cached_key(|r| (!inv.folders.contains_key(r), model::label(inv, *r).to_lowercase(), *r));
        }
    }
    rows
}

impl State {
    pub(super) fn invalidate(&mut self) {
        self.generation = None;
    }

    pub(super) fn pool_summary(
        &mut self,
        inv: &Inventory,
        sources: &PlacerSources,
        info: &crate::build::object_info::ObjectInfoCache,
    ) -> (usize, u64, usize) {
        let key = (
            sources.manual_revision,
            sources.filter_revision,
            inv.items.revision(),
            info.revision,
        );
        if let Some((previous, summary)) = self.pool_summary
            && previous == key
        {
            return summary;
        }
        let mut count = 0;
        let mut unknown = 0;
        let mut li = 0.0;
        for id in sources.warm_candidates() {
            count += 1;
            let cost = inv.items.get(&id).and_then(|row| {
                let record = info.get(row)?;
                record.measured_cost(record.authored_size.into())
            });
            match cost {
                Some(cost) => li += f64::from(cost),
                None => unknown += 1,
            }
        }
        let summary = (count, li.round() as u64, unknown);
        self.pool_summary = Some((key, summary));
        summary
    }

    fn toggle(&mut self, id: Uuid) {
        if !self.expanded.remove(&id) {
            self.expanded.insert(id);
        }
        self.generation = None;
    }

    fn refresh(&mut self, inv: &mut Inventory, s: &mut PlacerSources, inline: bool) {
        let root = model::pack_root(inv);
        let inventory_root = inline.then_some(inv.root);
        if self.root != root || self.inventory_root != inventory_root {
            *self = Self {
                root,
                inventory_root,
                layer: self.layer,
                ..Default::default()
            };
            self.expanded.extend(root);
        }
        if inline && self.source_row != s.selected {
            self.source_row = s.selected;
            s.picker_item = s.selected;
        }
        let draft = s.picker_item.filter(|id| {
            if inline {
                model::selectable_folder(inv, *id) || model::object(inv, *id).is_some()
            } else {
                model::pack_folder(inv, *id) || parent_pack(inv, *id).is_some()
            }
        });
        s.picker_item = draft;
        if self.draft != draft {
            self.reveal = draft.is_some() && !inline;
            self.draft = draft;
            let mut at = draft.and_then(|id| crate::world::inventory::actions::parent(inv, id));
            let mut visited = HashSet::new();
            while let Some(id) = at.filter(|id| !inline && visited.insert(*id)) {
                if self.expanded.insert(id) {
                    self.generation = None;
                }
                if Some(id) == root || Some(id) == inventory_root {
                    break;
                }
                at = crate::world::inventory::actions::parent(inv, id);
            }
        }
        let now = Instant::now();
        if self.generation == Some(inv.generation) && self.next_read.is_none_or(|at| now < at) {
            return;
        }
        self.rows.clear();
        if inline && !self.query.trim().is_empty() {
            let root = inv.root;
            crate::world::inventory::actions::request_tree(inv, root);
            let term = self.query.trim().to_lowercase();
            self.rows.extend(
                inv.items
                    .keys()
                    .chain(inv.folders.keys())
                    .copied()
                    .filter(|row| model::label(inv, *row).to_lowercase().contains(&term))
                    .filter(|row| crate::world::inventory::actions::under(inv, *row, root))
                    .filter(|row| self.show_hidden || !s.browser.hidden(inv, *row))
                    .filter(|row| model::object(inv, *row).is_some() || model::selectable_folder(inv, *row) || unavailable_link(inv, *row))
                    .map(|id| Row {
                        id,
                        depth: 0,
                        folder: inv.folders.contains_key(&id),
                        children: false,
                    }),
            );
            self.rows
                .sort_by_cached_key(|row| (model::label(inv, row.id).to_lowercase(), row.id));
            self.generation = Some(inv.generation);
            return;
        }
        self.next_read = None;
        let mut visited = HashSet::new();
        let mut next = Vec::new();
        if let Some(id) = inventory_root.filter(|id| inv.folders.contains_key(id)) {
            next.push((id, 0));
        }
        if let Some(id) = root {
            next.push((id, 0));
        }
        while let Some((id, depth)) = next.pop() {
            if !visited.insert(id) || (inline && !self.show_hidden && s.browser.directly_hidden(id)) {
                continue;
            }
            let folder = inv.folders.contains_key(&id);
            let open = folder && self.expanded.contains(&id);
            if open {
                if inv.queue.len() < 16 && !inv.requests_held() {
                    inv.request_shown(id, now);
                }
                s.collect_missing(inv, id);
            }
            let f = inv.folders.get(&id);
            let loading = f.is_some_and(|f| f.state != FetchState::Fetched);
            let children = f.is_some_and(|f| !f.children.is_empty() || !f.items.is_empty() || loading);
            self.rows.push(Row {
                id,
                depth,
                folder,
                children,
            });
            if open {
                if loading {
                    self.next_read = Some(now + Duration::from_secs(1));
                }
                next.extend(
                    browser_entries(inv, id, inline)
                        .into_iter()
                        .rev()
                        .filter(|id| Some(*id) != root)
                        .map(|id| (id, depth + 1)),
                );
            }
        }
        self.generation = Some(inv.generation);
    }
}

pub(super) fn parent_pack(inv: &Inventory, id: Uuid) -> Option<Uuid> {
    inv.items
        .get(&id)
        .map(|i| i.parent)
        .or_else(|| inv.folders.get(&id).map(|f| f.info.parent))
        .filter(|p| model::pack_folder(inv, *p))
}

pub(super) fn destination(inv: &Inventory, draft: Option<Uuid>) -> Option<Uuid> {
    draft
        .and_then(|id| {
            if model::pack_folder(inv, id) {
                Some(id)
            } else {
                parent_pack(inv, id)
            }
        })
        .or_else(|| model::pack_root(inv))
}

const ROW_HEIGHT: f32 = 21.0;

struct RowResponse {
    body: egui::Response,
    toggle: bool,
    rect: egui::Rect,
}

#[derive(Clone, Copy)]
pub(super) struct CacheBadges<'a> {
    pub scene: Option<&'a crate::scene::Scene>,
    pub info: &'a crate::build::object_info::ObjectInfoCache,
    pub restores: &'a crate::build::arrange_restore::Restores,
    pub preparation: &'a crate::build::object_placer::prepare::Preparation,
}
type CacheBadge<'a> = (&'static str, egui::Color32, &'a str, Option<Duration>);

impl CacheBadges<'_> {
    pub(super) fn badge(&self, item: Uuid, p: &Palette) -> Option<CacheBadge<'_>> {
        let scene = self.scene?;
        Some(if scene.has_arrange_template(item) {
            (
                "circle-check-filled",
                p.success,
                if scene.arrange_static_flex(item) {
                    aurora_i18n::tr!("arrange-cache-static")
                } else {
                    aurora_i18n::tr!("arrange-cache-ready")
                },
                None,
            )
        } else if let Some(stage) = self.preparation.item_stage(item) {
            ("clock-filled", p.amber, stage.0, Some(stage.1))
        } else if let Some(elapsed) = self.restores.elapsed(item) {
            ("clock-filled", p.amber, aurora_i18n::tr!("arrange-cache-working"), Some(elapsed))
        } else if let Some(why) = self.preparation.item_problem(item) {
            let icon = if self.preparation.retry_pending(item) {
                "clock-filled"
            } else {
                "alert-triangle-filled"
            };
            (icon, p.amber, why, self.preparation.retry_elapsed(item))
        } else {
            ("circle-dashed", p.muted, aurora_i18n::tr!("arrange-cache-cold"), None)
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn tree_row(
    ui: &mut egui::Ui,
    p: &Palette,
    row: Row,
    label: &str,
    selected: bool,
    eligible: bool,
    active: bool,
    hidden: bool,
    opened: bool,
    icon: (&str, egui::Color32),
    badge: Option<CacheBadge<'_>>,
    cost: Option<crate::build::object_info::Cost>,
) -> RowResponse {
    let width = ui.available_width().max(1.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, ROW_HEIGHT), egui::Sense::hover());
    let indent = (row.depth as f32 * 14.0).min((width - 75.).max(0.));
    let caret_left = rect.left() + indent + 2.0;
    let caret_rect = egui::Rect::from_center_size(egui::pos2(caret_left + 7.0, rect.center().y), egui::vec2(14.0, ROW_HEIGHT));
    let body_rect = egui::Rect::from_min_max(
        egui::pos2(if row.children { caret_rect.right() } else { rect.left() }, rect.top()),
        rect.max,
    );
    let row_resp = ui.interact(
        body_rect,
        ui.make_persistent_id(("pack-row", row.id)),
        egui::Sense::click_and_drag(),
    );
    row_resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::TreeItem, ui.is_enabled(), selected, label));
    let bg = if selected {
        Some(p.violet.gamma_multiply(0.32))
    } else if eligible {
        Some(p.violet.gamma_multiply(0.14))
    } else if row_resp.hovered() {
        Some(p.raised)
    } else {
        None
    };
    if let Some(c) = bg {
        ui.painter().rect_filled(rect, ui.visuals().widgets.inactive.corner_radius, c);
    }
    let mut toggled = false;
    if row.children {
        let mut caret = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("pack-caret", row.id))
                .max_rect(caret_rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let toggle = tree::caret(&mut caret, p, opened);
        toggle.widget_info(|| egui::WidgetInfo::selected(egui::Role::DisclosureTriangle, ui.is_enabled(), opened, label));
        toggled = toggle.clicked();
    }
    let icon_rect = egui::Rect::from_center_size(egui::pos2(caret_rect.right() + 10., rect.center().y), egui::Vec2::splat(17.));
    compact::glyph(ui, icon_rect, icon.0, icon.1);
    let mut right = egui::Rect::from_min_max(egui::pos2(icon_rect.right() + 4., rect.top()), rect.max);
    if active {
        right.max.x = (right.max.x - 18.).max(right.min.x);
        let marker = egui::Rect::from_center_size(egui::pos2(rect.right() - 9., rect.center().y), egui::vec2(15., 15.));
        compact::glyph(ui, marker, "check", p.amber);
    }
    if let Some((icon, color, tip, elapsed)) = badge {
        let badge = egui::Rect::from_center_size(egui::pos2(right.max.x - 9., rect.center().y), egui::Vec2::splat(15.));
        right.max.x = (right.max.x - 18.).max(right.min.x);
        compact::glyph(ui, badge, icon, color);
        if ui.rect_contains_pointer(badge) {
            if let Some(elapsed) = elapsed {
                row_resp.clone().on_hover_text(format!("{tip} · {:.1} s", elapsed.as_secs_f32()));
            } else {
                row_resp.clone().on_hover_text(tip);
            }
        }
    }
    if let Some(cost) = cost {
        let label = format!("{} LI", cost.displayed_li());
        let font = egui::TextStyle::Small.resolve(ui.style());
        let galley = ui.painter().layout_no_wrap(label, font, p.muted);
        let width = galley.size().x + 8.;
        if right.width() > width + 36. {
            let at = egui::pos2(right.max.x - width + 4., right.center().y - galley.size().y * 0.5);
            let tip_rect = egui::Rect::from_min_size(at, galley.size());
            ui.painter().galley(at, galley, p.muted);
            right.max.x -= width;
            if ui.rect_contains_pointer(tip_rect) {
                let [x, y, z] = cost.size;
                row_resp.clone().on_hover_text(aurora_i18n::tr!(
                    "arrange-object-measurement",
                    li = cost.displayed_li(),
                    x = format!("{x:.3}"),
                    y = format!("{y:.3}"),
                    z = format!("{z:.3}")
                ));
            }
        }
    }
    let mut name = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(("pack-label", row.id))
            .max_rect(right)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    let text = egui::RichText::new(label.replace(['\r', '\n'], " ")).font(tree::font());
    let text = if hidden {
        text.strikethrough().color(p.muted)
    } else {
        text.color(if active { p.amber } else { p.ink })
    };
    name.add(egui::Label::new(text).truncate().sense(egui::Sense::hover()));
    let open_folder = row.folder && row.children && row_resp.double_clicked();
    #[cfg(test)]
    ui.ctx()
        .data_mut(|d| d.insert_temp(egui::Id::unique(("pack-tree-row", row.id)), rect));
    RowResponse {
        body: row_resp,
        toggle: toggled || open_folder,
        rect,
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn compact_active(
    ui: &mut egui::Ui,
    p: &Palette,
    inv: &Inventory,
    sources: &mut PlacerSources,
    state: &mut State,
    requests: &mut Vec<Request>,
    cache: CacheBadges<'_>,
    id: Uuid,
) {
    let Some(original) = model::object(inv, id) else { return };
    let row = Row {
        id,
        depth: 0,
        folder: false,
        children: false,
    };
    let icon = super::placer::pack_entry_icon(inv, Some(id), false, p);
    let response = tree_row(
        ui,
        p,
        row,
        model::label(inv, id),
        sources.selected == Some(id),
        sources.eligible_inline_row(inv, id),
        true,
        false,
        false,
        icon,
        cache.badge(original, p),
        inv.items.get(&original).and_then(|row| cache.info.get(row)?.cost),
    );
    state.row_commands(&response.body, inv, sources, id, requests);
}

/// Draw at the supplied, bounded rectangle; the footer is a sibling outside the scroll area.
pub(super) fn show(
    ui: &mut egui::Ui,
    p: &Palette,
    inv: &mut Inventory,
    s: &mut PlacerSources,
    state: &mut State,
    requests: &mut Vec<Request>,
    cache: CacheBadges<'_>,
) {
    let inline = s.picker.is_none();
    state.refresh(inv, s, inline);
    let rect = ui.available_rect_before_wrap();
    let focus = super::pack_tree_focus_id();
    let bg = ui.interact(rect, focus, egui::Sense::click());
    let mut hovered_row = false;
    let mut choice = None;
    let mut activate = None;
    let mut disclosure = None;
    let mut menu = None;
    let mut dropped = None;
    let mut selected_anchor = rect.left_top() + egui::vec2(5., 5.);
    let draft = s.picker_item;
    let writable = !s.pending();
    let source_row = s.selected;
    let active = s.display_row(inv).filter(|row| model::object(inv, *row).is_some());
    let folder_source = !s.inline_pool().is_empty() || source_row.is_some_and(|id| model::selectable_folder(inv, id));
    tree::frame(ui, p, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical()
            .id_salt(("pack-tree-scroll", inline, inline && !state.query.is_empty()))
            .auto_shrink([false, false])
            .max_height(ui.available_height().max(1.0))
            .min_scrolled_height(ui.available_height().max(1.0))
            .show_rows(ui, ROW_HEIGHT, state.rows.len(), |ui, range| {
                if state.reveal
                    && let Some(i) = state.rows.iter().position(|r| Some(r.id) == draft)
                {
                    let dy = (i as f32 - range.start as f32) * ROW_HEIGHT;
                    let y = ui.cursor().top() + dy;
                    let r = egui::Rect::from_min_size(egui::pos2(ui.cursor().left(), y), egui::vec2(1., ROW_HEIGHT));
                    ui.scroll_to_rect(r, None);
                    state.reveal = false;
                }
                for index in range {
                    let row = state.rows[index];
                    let opened = state.expanded.contains(&row.id);
                    let icon = super::placer::pack_entry_icon(inv, Some(row.id), opened, p);
                    let label = if inline && row.id == inv.root {
                        aurora_i18n::tr!("common-my-inventory")
                    } else if inline && Some(row.id) == state.root {
                        aurora_i18n::tr!("placer-packs")
                    } else {
                        model::label(inv, row.id)
                    };
                    let decorated;
                    let label = if inline && !state.query.trim().is_empty() {
                        let parent = crate::world::inventory::actions::parent(inv, row.id).unwrap_or(inv.root);
                        decorated = format!("{}  ·  {}", label, crate::ui::inventory::inventory_path(inv, parent));
                        &decorated
                    } else {
                        label
                    };
                    let selected = if inline { s.row_selected(row.id) } else { Some(row.id) == draft };
                    let eligible = inline && folder_source && s.eligible_inline_row(inv, row.id);
                    let original = model::object(inv, row.id);
                    let result = tree_row(
                        ui,
                        p,
                        row,
                        label,
                        selected,
                        eligible,
                        inline && active == Some(row.id),
                        inline && s.browser.hidden(inv, row.id),
                        opened,
                        icon,
                        original.and_then(|id| cache.badge(id, p)),
                        original.and_then(|id| cache.info.get(inv.items.get(&id)?)?.cost),
                    );
                    if inline && bg.has_focus() && Some(row.id) == draft && !selected {
                        ui.painter().rect_stroke(
                            result.rect,
                            ui.visuals().widgets.inactive.corner_radius,
                            egui::Stroke::new(1., p.violet),
                            egui::StrokeKind::Inside,
                        );
                    }
                    if inline {
                        state.row_commands(&result.body, inv, s, row.id, requests);
                    }
                    if inline && result.body.clicked() && !s.pending() && !s.browser.hidden(inv, row.id) {
                        activate = Some(row.id);
                    }
                    if Some(row.id) == draft {
                        selected_anchor = result.rect.left_top();
                    }
                    if result.body.clicked() || result.body.secondary_clicked() {
                        choice = Some(row.id);
                        bg.request_focus();
                    }
                    if result.toggle {
                        disclosure = Some(row.id);
                        bg.request_focus();
                    }
                    if result.body.secondary_clicked() && !inline {
                        menu = result.body.interact_pointer_pos().map(|anchor| (row.id, anchor));
                    }
                    if ui.rect_contains_pointer(result.rect) {
                        hovered_row = true;
                        if inline && egui::DragAndDrop::payload::<browser_commands::DragRow>(ui.ctx()).is_some() {
                            dropped = browser_commands::drop_row(ui, p, result.rect, inv, row.id, writable);
                        } else if !inline || model::pack_folder(inv, row.id) {
                            dropped =
                                super::placer::dropped_pack_entries(ui, p, result.rect, inv, destination(inv, Some(row.id)), writable);
                        }
                    }
                }
            });
    });
    if state.rows.is_empty() {
        let mut empty = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("empty-packs")
                .max_rect(rect.shrink(8.))
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        empty.add(
            egui::Label::new(egui::RichText::new(aurora_i18n::tr!("placer-collection-empty")).weak())
                .wrap()
                .sense(egui::Sense::hover()),
        );
    }
    if let Some(id) = choice {
        s.picker_item = Some(id);
    }
    if let Some(id) = activate {
        let mods = ui.input(|i| i.modifiers);
        let toggle = mods.command || mods.ctrl;
        if mods.shift || toggle {
            let visible: Vec<_> = state.rows.iter().map(|r| r.id).collect();
            s.select_inline_rows(inv, id, &visible, toggle, mods.shift);
        } else {
            s.select_inline(inv, id);
        }
        s.picker_item = s.selected;
        if !mods.shift && !toggle && inv.folders.contains_key(&id) && state.expanded.insert(id) {
            state.generation = None;
        }
    }
    if let Some(id) = disclosure {
        if state.expanded.contains(&id)
            && let Some(sel) = s.picker_item
            && sel != id
            && crate::world::inventory::actions::under(inv, sel, id)
        {
            s.picker_item = Some(id);
        }
        state.toggle(id);
    }
    if !hovered_row && ui.rect_contains_pointer(rect) {
        if bg.clicked() {
            s.picker_item = None;
            bg.request_focus();
        }
        if !inline
            && bg.secondary_clicked()
            && let (Some(root), Some(anchor)) = (state.root, bg.interact_pointer_pos())
        {
            s.picker_item = Some(root);
            menu = Some((root, anchor));
            bg.request_focus();
        }
        if dropped.is_none() && !inline {
            dropped = super::placer::dropped_pack_entries(ui, p, rect, inv, state.root, writable);
        }
    }
    if let Some((item, anchor)) = menu {
        requests.push(Request::PlacerMenu { item, anchor });
    }
    if let Some(edit) = dropped {
        s.queue(edit);
    }
    if bg.has_focus() && !s.creating && !s.pending() {
        if inline && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Delete)) {
            if let Some(row) = s.picker_item {
                state.ask_remove(inv, s, row);
            }
            return;
        }
        if let Some(item) = s.picker_item.or(state.root)
            && crate::build::pack_edit::row_destination(inv, item).is_some()
            && let Some(command) = crate::ui::inventory::pack_commands::shortcut(ui)
        {
            requests.push(Request::PlacerCommand {
                item,
                anchor: selected_anchor,
                command,
            });
        } else if let Some(index) = state.rows.iter().position(|r| Some(r.id) == s.picker_item) {
            let row = state.rows[index];
            let key = |k| ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, k));
            if key(egui::Key::ArrowDown) {
                s.picker_item = Some(state.rows[(index + 1).min(state.rows.len() - 1)].id);
            } else if key(egui::Key::ArrowUp) {
                s.picker_item = Some(state.rows[index.saturating_sub(1)].id);
            } else if key(egui::Key::ArrowRight) && row.children {
                if !state.expanded.contains(&row.id) {
                    state.toggle(row.id);
                } else if let Some(child) = state.rows.get(index + 1).filter(|c| c.depth > row.depth) {
                    s.picker_item = Some(child.id);
                }
            } else if key(egui::Key::ArrowLeft) {
                if state.expanded.contains(&row.id) {
                    state.toggle(row.id);
                } else if let Some(parent) =
                    crate::world::inventory::actions::parent(inv, row.id).filter(|id| state.rows.iter().any(|row| row.id == *id))
                {
                    s.picker_item = Some(parent);
                }
            } else if key(egui::Key::Enter) {
                if inline && !s.browser.hidden(inv, row.id) {
                    s.select_inline(inv, row.id);
                    s.picker_item = Some(row.id);
                } else if !inline {
                    s.confirm_pack_row(inv, row.id);
                }
            }
        }
    }
}

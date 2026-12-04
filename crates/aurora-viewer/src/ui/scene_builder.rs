//! Scene Builder's contextual strip above the viewer toolbar.
use super::widgets::{self, ActionKind};
use crate::{
    build::{BuildSettings, BuildTool, SceneBuilderTool, Tool},
    keybinds::KeyBindings,
    scene::{Scene, arrange_preview::thumbnail::Thumbnails},
    theme::Palette,
    world::World,
};
use aurora_i18n::tr;
use aurora_render::preview;
use egui::{Align2, Id, Rect, Vec2};
use std::time::{Duration, Instant};
use uuid::Uuid;

const SHOW_FOR: Duration = Duration::from_secs(3);
const GAP: f32 = 8.;
const HEIGHT: f32 = 38.;

pub(crate) fn owns_layer(id: Id) -> bool {
    ["scene_builder_tools", "scene_builder_assets", "scene_builder_asset_previews"]
        .into_iter()
        .any(|name| id == Id::unique(name))
}

#[derive(Default)]
pub(crate) struct State {
    thumbnails: Thumbnails,
    source: Option<(Option<Uuid>, u64, bool, bool, bool)>,
    opened: Option<Instant>,
    awaiting_preview: bool,
    pinned: bool,
    was_open: bool,
}

/// Keep the two strips clear of the measured avatar action panel. A narrow
/// viewport puts both above it, then stacks them if they still cannot fit.
fn layout(screen: Rect, bottom: f32, obstruction: Option<Rect>, left: f32, right: f32) -> [Rect; 2] {
    let available = screen.shrink(GAP);
    let left = left.min(available.width());
    let right = right.min(available.width());
    let center = screen.center().x;
    let y = bottom - GAP - HEIGHT;
    if let Some(block) = obstruction {
        let start = block.left() - GAP - left;
        let end = block.right() + GAP + right;
        if start >= available.left() && end <= available.right() {
            return [
                Rect::from_min_size(egui::pos2(start, y), Vec2::new(left, HEIGHT)),
                Rect::from_min_size(egui::pos2(block.right() + GAP, y), Vec2::new(right, HEIGHT)),
            ];
        }
    }
    let y = obstruction.map_or(y, |block| y.min(block.top() - GAP - HEIGHT));
    if left + GAP + right <= available.width() {
        let start = center - (left + GAP + right) * 0.5;
        [
            Rect::from_min_size(egui::pos2(start, y), Vec2::new(left, HEIGHT)),
            Rect::from_min_size(egui::pos2(start + left + GAP, y), Vec2::new(right, HEIGHT)),
        ]
    } else {
        [
            Rect::from_min_size(egui::pos2(center - left * 0.5, y - GAP - HEIGHT), Vec2::new(left, HEIGHT)),
            Rect::from_min_size(egui::pos2(center - right * 0.5, y), Vec2::new(right, HEIGHT)),
        ]
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn show(
    ui: &egui::Ui,
    p: &Palette,
    state: &mut State,
    tool: &mut BuildTool,
    world: &World,
    scene: &Scene,
    settings: &mut BuildSettings,
    keys: &KeyBindings,
    bottom: f32,
    visible: bool,
) {
    let ctx = ui.ctx();
    let visible = visible
        && tool.open
        && tool.local_mode
        && tool.tool == Tool::ObjectPlacer
        && !world.rlva.has("showinv")
        && !world.rlva_drops_picks()
        && world.rlva.camera_texture().is_none();
    if !visible {
        state.was_open = false;
        return;
    }
    let now = Instant::now();
    let sources = &tool.object_placer.sources;
    let key = (
        sources.selected,
        sources.manual_revision,
        sources.random,
        sources.include_subpacks,
        tool.scene_builder_tool() == SceneBuilderTool::Brush,
    );
    if !state.was_open || state.source != Some(key) {
        state.opened = Some(now);
        state.awaiting_preview = true;
        state.source = Some(key);
    }
    state.was_open = true;
    let button_width = SceneBuilderTool::ALL
        .into_iter()
        .map(|choice| widgets::action_button_keyed_content(ui, choice.icon(), choice.label(), keys.get(choice.action())[0].as_ref()) + 16.)
        .fold(0., f32::max);
    let rectangles = layout(
        ctx.content_rect(),
        bottom,
        super::stand_fly::bounds(ctx),
        button_width * 4. + 20.,
        376.,
    );
    let blocked = ctx.memory(|memory| memory.top_modal_layer().is_some()) || sources.picker.is_some();
    let tools_id = Id::unique("scene_builder_tools");
    widgets::solid_background(ctx, tools_id);
    egui::Area::new(tools_id)
        .order(egui::Order::Background)
        .fixed_pos(rectangles[0].min)
        .constrain(false)
        .show(ctx, |ui| {
            widgets::overlay(ui, p, egui::Margin::same(4), |ui| {
                ui.set_width((rectangles[0].width() - 8.).max(0.));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.;
                    let width = (ui.available_width() - 12.) / 4.;
                    for choice in SceneBuilderTool::ALL {
                        let selected = tool.scene_builder_tool() == choice;
                        let response = widgets::action_button_keyed(
                            ui,
                            p,
                            choice.icon(),
                            if width < button_width { "" } else { choice.label() },
                            if selected { ActionKind::Primary } else { ActionKind::Flat },
                            Vec2::new(width, 30.),
                            !blocked && tool.scene_builder_tool_available(world, choice),
                            keys.get(choice.action())[0].as_ref(),
                        )
                        .on_hover_text(choice.label());
                        if response.clicked() {
                            tool.set_scene_builder_tool(world, choice);
                        }
                    }
                });
            });
        });
    let asset_id = Id::unique("scene_builder_assets");
    widgets::solid_background(ctx, asset_id);
    egui::Area::new(asset_id)
        .order(egui::Order::Background)
        .fixed_pos(rectangles[1].min)
        .constrain(false)
        .show(ctx, |ui| {
            widgets::overlay(ui, p, egui::Margin::same(4), |ui| {
                ui.set_width((rectangles[1].width() - 8.).max(0.));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.;
                    let size = Vec2::splat(30.);
                    let sampling = tool.arrange_sample_busy();
                    if widgets::action_button_if(
                        ui,
                        p,
                        "color-picker",
                        "",
                        if sampling { ActionKind::Primary } else { ActionKind::Flat },
                        size,
                        !blocked,
                    )
                    .on_hover_text(tr!("arrange-pick"))
                    .clicked()
                    {
                        if sampling {
                            tool.arrange_sample_cancel();
                        } else {
                            tool.arrange_sample_begin(world);
                        }
                    }
                    let (icon, tip) = if settings.placement_highlights {
                        ("eye-filled", tr!("placer-hide-highlights"))
                    } else {
                        ("eye-off", tr!("placer-show-highlights"))
                    };
                    if widgets::action_icon(ui, p, icon, tip, !blocked, size).clicked() {
                        settings.placement_highlights = !settings.placement_highlights;
                    }
                    let before = tool.object_placer.sources.next_asset(&world.inventory, false);
                    if widgets::action_icon(ui, p, "chevron-left", tr!("placer-prev-asset"), !blocked && before.is_some(), size).clicked()
                        && let Some(item) = before
                    {
                        tool.object_placer.sources.choose_member(&world.inventory, item);
                    }
                    let current = tool.object_placer.sources.current_item(world);
                    let label = current
                        .and_then(|id| world.inventory.items.get(&id))
                        .map_or(tr!("arrange-preview-none"), |item| item.name.as_str());
                    let width = (ui.available_width() - 68.).max(24.);
                    if widgets::action_button_trailing(ui, p, "", label, ActionKind::Flat, Vec2::new(width, 30.), 1.)
                        .on_hover_text(tr!("arrange-preview-show"))
                        .clicked()
                    {
                        state.opened = Some(now);
                        state.awaiting_preview = true;
                    }
                    let after = tool.object_placer.sources.next_asset(&world.inventory, true);
                    if widgets::action_icon(ui, p, "chevron-right", tr!("placer-next-asset"), !blocked && after.is_some(), size).clicked()
                        && let Some(item) = after
                    {
                        tool.object_placer.sources.choose_member(&world.inventory, item);
                    }
                    let (icon, tip) = if state.pinned {
                        ("chevron-down", tr!("arrange-preview-unpin"))
                    } else {
                        ("chevron-up", tr!("arrange-preview-pin"))
                    };
                    if widgets::action_icon(ui, p, icon, tip, current.is_some(), size).clicked() {
                        state.pinned = !state.pinned;
                        state.awaiting_preview = state.pinned;
                        state.opened = if state.pinned { Some(now) } else { None };
                    }
                });
            });
        });
    // A cold source can become usable after the initial hint times out. Give
    // its first real image its own three seconds, once per explicit choice;
    // texture refinements and shuffled dabs do not restart that clock.
    if state.awaiting_preview {
        let items = tool.scene_builder_preview_items(world);
        let requested = &items[..items.len().min(8)];
        state.thumbnails.update(scene, world, requested, ctx, now);
        if requested.iter().any(|item| state.thumbnails.get(scene, world, *item).is_some()) {
            state.awaiting_preview = false;
            state.opened = Some(now);
        } else if requested.iter().all(|item| state.thumbnails.has_result(scene, world, *item)) {
            state.awaiting_preview = false;
        }
    }
    let shown = state.pinned || state.opened.is_some_and(|opened| now.saturating_duration_since(opened) < SHOW_FOR);
    if shown {
        thumbnails(ctx, p, state, tool, world, scene, rectangles, now);
    }
}

#[allow(clippy::too_many_arguments)]
fn thumbnails(
    ctx: &egui::Context,
    p: &Palette,
    state: &mut State,
    tool: &BuildTool,
    world: &World,
    scene: &Scene,
    strips: [Rect; 2],
    now: Instant,
) {
    let items = tool.scene_builder_preview_items(world);
    if items.is_empty() {
        return;
    }
    let multiple = items.len() > 1;
    let side = if multiple { 76.0_f32 } else { 132. }.min((ctx.content_rect().width() - 20.).max(24.));
    let columns = if multiple {
        ((ctx.content_rect().width() - 20.) / (side + 4.)).floor().clamp(1., 4.) as usize
    } else {
        1
    };
    let width = (side + 4.) * columns as f32 + 4.;
    let top = strips[0].top().min(strips[1].top()) - GAP;
    let x = strips[1]
        .center()
        .x
        .clamp(ctx.content_rect().left() + width * 0.5, ctx.content_rect().right() - width * 0.5);
    let id = Id::unique("scene_builder_asset_previews");
    widgets::solid_background(ctx, id);
    let mut visible = Vec::new();
    egui::Area::new(id)
        .order(egui::Order::Background)
        .pivot(Align2::CENTER_BOTTOM)
        .fixed_pos(egui::pos2(x, top))
        .constrain(false)
        .show(ctx, |ui| {
            widgets::overlay(ui, p, egui::Margin::same(4), |ui| {
                ui.set_width(width - 8.);
                let row_height = side + if multiple { 20. } else { 0. };
                egui::ScrollArea::vertical()
                    .id_salt("assets")
                    .max_height((row_height * 2. + 4.).min(top - ctx.content_rect().top() - GAP).max(32.))
                    .show_rows(ui, row_height, items.len().div_ceil(columns), |ui, rows| {
                        for row in rows {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.;
                                for &item in items.iter().skip(row * columns).take(columns) {
                                    visible.push(item);
                                    ui.vertical(|ui| {
                                        ui.set_width(side);
                                        let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), egui::Sense::hover());
                                        let label = world.inventory.items.get(&item).map_or("—", |item| item.name.as_str());
                                        response.on_hover_text(label);
                                        if let Some(model) = state.thumbnails.get(scene, world, item) {
                                            let elapsed = state
                                                .opened
                                                .map_or(0., |opened| now.saturating_duration_since(opened).as_secs_f32());
                                            let view = preview::View {
                                                yaw: 0.5 + if multiple { 0. } else { elapsed * 0.45 },
                                                background: egui::Rgba::from(p.navy).to_array(),
                                                studio: Some(preview::Studio { floor: None }),
                                                ..Default::default()
                                            };
                                            preview::paint_stage(ui, id.with(item), model, view, rect, None, None);
                                        } else if let Some(icon) = super::icons::global("cube") {
                                            ui.painter().image(
                                                icon.id(),
                                                Rect::from_center_size(rect.center(), Vec2::splat(28.)),
                                                Rect::from_min_max(egui::pos2(0., 0.), egui::pos2(1., 1.)),
                                                p.muted,
                                            );
                                        }
                                        if multiple {
                                            ui.add_sized([side, 16.], egui::Label::new(egui::RichText::new(label).small()).truncate());
                                        }
                                    });
                                }
                            });
                        }
                    });
            });
        });
    state.thumbnails.update(scene, world, &visible, ctx, now);
    if !multiple || !state.pinned {
        ctx.request_repaint_after(Duration::from_millis(33));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_builder_strip_avoids_stand_panel_and_narrow_viewports() {
        for width in [360., 720., 1200., 1920.] {
            let screen = Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(width, 900.));
            let stand = Rect::from_center_size(egui::pos2(width * 0.5, 830.), Vec2::new(140., 34.));
            let strips = layout(screen, 850., Some(stand), 460., 376.);
            assert!(!strips[0].intersects(strips[1]));
            for strip in strips {
                assert!(screen.contains_rect(strip));
                assert!(!strip.intersects(stand));
            }
        }
    }
}

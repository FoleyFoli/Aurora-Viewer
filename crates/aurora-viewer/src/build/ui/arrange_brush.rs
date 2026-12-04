//! Compact source controls are shared with Direct and Line.
use crate::{
    build::{BuildTool, placer_surface::SurfaceMode},
    theme::Palette,
    ui::widgets,
    world::World,
};
use aurora_i18n::tr;

pub(super) fn placement(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool) {
    ui.horizontal_wrapped(|ui| {
        let mode = &mut tool.object_placer.mode;
        let scene_mode = if tool.arrange_brush.stable_ground {
            SurfaceMode::Stable
        } else {
            SurfaceMode::Scene
        };
        widgets::radio_value(ui, p, mode, scene_mode, tr!("placer-scene"));
        widgets::radio_value(ui, p, mode, SurfaceMode::Terrain, tr!("placer-terrain"));
    });
    super::placer::alignment(ui, p, &mut tool.object_placer.follow_slope);
    widgets::checkbox(ui, p, &mut tool.arrange_brush.avoid_crowding, tr!("arrange-avoid-crowding"));
}

pub(super) fn settings(ui: &mut egui::Ui, tool: &mut BuildTool) {
    ui.columns(3, |columns| {
        for (ui, (caption, value, max)) in columns.iter_mut().zip([
            (tr!("arrange-brush-radius"), &mut tool.arrange_brush.radius, 32.),
            (tr!("arrange-brush-spacing"), &mut tool.arrange_brush.spacing, 16.),
        ]) {
            let label = ui.add(egui::Label::new(caption).truncate()).on_hover_text(caption);
            if let Some(next) = super::placer::precision::field_sized(
                ui,
                ui.available_width(),
                f64::from(*value),
                super::placer::Unit::Metres,
                0.25..=max,
                super::placer::precision::Caption::Label(label.id),
            ) {
                *value = next as f32;
            }
        }
        let ui = &mut columns[2];
        let label = ui
            .add(egui::Label::new(tr!("scene-brush-samples-short")).truncate())
            .on_hover_text(tr!("arrange-brush-density"));
        if let Some(next) = super::placer::precision::field_sized(
            ui,
            ui.available_width(),
            f64::from(tool.arrange_brush.density),
            super::placer::Unit::Count,
            1.0..=16.0,
            super::placer::precision::Caption::Label(label.id),
        ) {
            tool.arrange_brush.density = next as u32;
        }
    });
}

pub(super) fn panel(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, world: &World) {
    if let Some((done, total)) = tool.batch_progress() {
        ui.label(tr!("arrange-batch-progress", done = done, total = total));
        if widgets::flat_button(ui, p, tr!("common-cancel")).clicked() {
            tool.stop_arrange_batch(world);
        }
        return;
    }
    if tool.local_mode {
        super::placer::status_icon(ui, p, &tool.status);
        return;
    }
    ui.weak(if tool.object_placer.mode == SurfaceMode::Navmesh {
        tr!("arrange-batch-unavailable")
    } else if tool.local_mode {
        tr!("arrange-brush-buttons")
    } else if tool.draft_book.is_some() {
        tr!("arrange-brush-live-buttons")
    } else {
        tr!("arrange-brush-hint")
    });
    if tool.draft_book.is_some() || tool.local_mode {
        if !tool.status.is_empty() {
            ui.weak(&tool.status);
        }
        return;
    }
    let count = tool.arrange_brush.dots.len();
    ui.horizontal(|ui| {
        if ui
            .add_enabled_ui(count > 0, |ui| {
                widgets::flat_button(ui, p, &tr!("arrange-brush-apply", count = count))
            })
            .inner
            .clicked()
        {
            tool.start_arrange_batch(world, tool.arrange_brush.dots.clone());
        }
        if ui
            .add_enabled_ui(count > 0, |ui| widgets::flat_button(ui, p, tr!("common-clear")))
            .inner
            .clicked()
        {
            tool.arrange_brush.clear();
        }
    });
    if !tool.status.is_empty() {
        ui.weak(&tool.status);
    }
}

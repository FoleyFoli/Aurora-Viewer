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
        let mut source = if *mode == SurfaceMode::Stable { SurfaceMode::Scene } else { *mode };
        if widgets::radio_value(ui, p, &mut source, SurfaceMode::Scene, tr!("placer-scene")).clicked() {
            *mode = SurfaceMode::Scene;
        }
        widgets::radio_value(ui, p, mode, SurfaceMode::Terrain, tr!("placer-terrain"));
    });
    super::placer::alignment(ui, p, &mut tool.object_placer.follow_slope);
    widgets::checkbox(ui, p, &mut tool.arrange_brush.stable_ground, tr!("arrange-stable-ground"));
    widgets::checkbox(ui, p, &mut tool.arrange_brush.avoid_crowding, tr!("arrange-avoid-crowding"));
}

pub(super) fn settings(ui: &mut egui::Ui, tool: &mut BuildTool) {
    egui::Grid::new("scene-brush-controls").num_columns(2).show(ui, |ui| {
        for (caption, value, max) in [
            (tr!("arrange-brush-radius"), &mut tool.arrange_brush.radius, 32.),
            (tr!("arrange-brush-spacing"), &mut tool.arrange_brush.spacing, 16.),
        ] {
            let label = ui.label(caption);
            ui.add(
                egui::DragValue::new(value)
                    .range(0.25..=max)
                    .fixed_decimals(2)
                    .speed(0.05)
                    .suffix(" m"),
            )
            .labelled_by(label.id);
            ui.end_row();
        }
        let label = ui.label(tr!("arrange-brush-density"));
        ui.add(egui::DragValue::new(&mut tool.arrange_brush.density).range(1..=16))
            .labelled_by(label.id);
        ui.end_row();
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

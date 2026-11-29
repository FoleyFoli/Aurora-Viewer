//! Compact source controls are shared with Direct and Line.
use crate::{
    build::{BuildTool, placer_surface::SurfaceMode},
    theme::Palette,
    ui::widgets,
    world::World,
};
use aurora_i18n::tr;

pub(super) fn panel(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, world: &World) {
    if let Some((done, total)) = tool.batch_progress() {
        ui.label(tr!("arrange-batch-progress", done = done, total = total));
        if widgets::flat_button(ui, p, tr!("common-cancel")).clicked() {
            tool.stop_arrange_batch(world);
        }
        return;
    }
    let erasing = tool.arrange_brush.erasing;
    if tool.draft_book.is_some() {
        let mut action = usize::from(erasing);
        if widgets::segmented(
            ui,
            p,
            &mut action,
            &[(tr!("arrange-brush-paint"), true), (tr!("arrange-brush-erase"), true)],
        ) {
            tool.toggle_brush_eraser();
        }
    }
    let erasing = tool.arrange_brush.erasing;
    ui.horizontal_wrapped(|ui| {
        let mode = &mut tool.object_placer.mode;
        widgets::radio_value(ui, p, mode, SurfaceMode::Scene, tr!("placer-scene"));
        widgets::radio_value(ui, p, mode, SurfaceMode::Terrain, tr!("placer-terrain"));
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(tr!("arrange-brush-radius"));
        ui.add(
            egui::DragValue::new(&mut tool.arrange_brush.radius)
                .range(0.25..=32.)
                .speed(0.05)
                .suffix(" m"),
        );
        if erasing {
            return;
        }
        ui.label(tr!("arrange-brush-spacing"));
        ui.add(
            egui::DragValue::new(&mut tool.arrange_brush.spacing)
                .range(0.25..=16.)
                .speed(0.05)
                .suffix(" m"),
        );
    });
    if erasing {
        if tool.local_mode {
            ui.weak(tr!("arrange-brush-erase-local"));
        } else {
            ui.colored_label(p.amber, tr!("arrange-brush-erase-live"));
        }
        if !tool.status.is_empty() {
            ui.weak(&tool.status);
        }
        return;
    }
    ui.horizontal(|ui| {
        ui.label(tr!("arrange-brush-density"));
        ui.add(egui::DragValue::new(&mut tool.arrange_brush.density).range(1..=16));
    });
    ui.weak(if tool.object_placer.mode == SurfaceMode::Navmesh {
        tr!("arrange-batch-unavailable")
    } else if tool.draft_book.is_some() || tool.local_mode {
        tr!("arrange-draft-brush-hint")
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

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
    let item = (!world.rlva.has("showinv"))
        .then(|| tool.object_placer.sources.current_item(world))
        .flatten();
    let name = item
        .map(|id| crate::build::object_placer_source::label(&world.inventory, id))
        .unwrap_or("—");
    ui.add_sized(
        [ui.available_width(), 20.],
        egui::Label::new(tr!("arrange-source-line", name = name)).truncate(),
    );
    let source = &mut tool.object_placer.sources;
    let pack = source.pack_scope(&world.inventory).is_some();
    ui.add_enabled_ui(pack, |ui| widgets::checkbox(ui, p, &mut source.random, tr!("placer-random")));
    ui.add_enabled_ui(pack && source.random, |ui| {
        widgets::checkbox(ui, p, &mut source.include_subpacks, tr!("placer-assets-from-subfolders"))
    });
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
        ui.label(tr!("arrange-brush-spacing"));
        ui.add(
            egui::DragValue::new(&mut tool.arrange_brush.spacing)
                .range(0.25..=16.)
                .speed(0.05)
                .suffix(" m"),
        );
    });
    ui.horizontal(|ui| {
        ui.label(tr!("arrange-brush-density"));
        ui.add(egui::DragValue::new(&mut tool.arrange_brush.density).range(1..=16));
    });
    ui.weak(if tool.object_placer.mode == SurfaceMode::Navmesh {
        tr!("arrange-batch-unavailable")
    } else {
        tr!("arrange-brush-hint")
    });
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

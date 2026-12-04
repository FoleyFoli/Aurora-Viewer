//! Local path construction guides affect the next gesture, never saved objects.
use super::{BuildTool, Palette, Unit, precision, widgets};
use crate::build::arrange_line::{LineMode, snapping::AngleStep};
use aurora_i18n::tr;

pub(super) fn controls(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool) {
    if !tool.local_mode || tool.arrange_selecting() || tool.active_line_publishing() {
        return;
    }
    let Some(line) = tool
        .arrange_line
        .as_mut()
        .filter(|line| line.mode != LineMode::Legacy && !line.frozen)
    else {
        return;
    };
    ui.horizontal(|ui| {
        let width = ((ui.available_width() - 3. * ui.spacing().item_spacing.x) / 4.).max(1.);
        let size = [width, ui.spacing().interact_size.y.max(24.)];
        if ui
            .add_sized(size, egui::Button::selectable(line.snap_lines, tr!("scene-snap-paths")).truncate())
            .on_hover_text(tr!("arrange-line-snap-paths-help"))
            .clicked()
        {
            line.snap_lines = !line.snap_lines;
        }
        let angle = ui
            .add_sized(
                size,
                egui::Button::selectable(line.guides.angle != AngleStep::Off, tr!("scene-snap-angle")).truncate(),
            )
            .on_hover_text(tr!("arrange-line-snap-increments-help"));
        egui::Popup::menu(&angle).show(|ui| {
            ui.strong(tr!("scene-snap-angle"));
            for (step, label) in [
                (AngleStep::Off, tr!("build-snap-off")),
                (AngleStep::Right, tr!("arrange-line-hit-right")),
                (AngleStep::Diagonal, tr!("arrange-line-angle-45")),
            ] {
                if widgets::radio_value(ui, p, &mut line.guides.angle, step, label).clicked() {
                    ui.close();
                }
            }
        });
        let length = ui
            .add_sized(
                size,
                egui::Button::selectable(line.guides.length, tr!("scene-snap-length")).truncate(),
            )
            .on_hover_text(tr!(
                "scene-snap-length-value",
                step = aurora_i18n::number(line.guides.step.into(), 2)
            ));
        egui::Popup::menu(&length).show(|ui| {
            let enabled = widgets::checkbox(ui, p, &mut line.guides.length, tr!("scene-snap-length"));
            ui.add_enabled_ui(line.guides.length, |ui| {
                if let Some(step) = precision::field(ui, line.guides.step.into(), Unit::Metres, 0.01..=256., enabled.id) {
                    line.guides.step = step as f32;
                }
            });
        });
        if ui
            .add_sized(
                size,
                egui::Button::selectable(line.guides.previous, tr!("scene-snap-previous")).truncate(),
            )
            .on_hover_text(tr!("arrange-line-match-previous-help"))
            .clicked()
        {
            line.guides.previous = !line.guides.previous;
        }
    });
}

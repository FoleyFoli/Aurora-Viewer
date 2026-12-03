//! Local path construction guides. These affect the next gesture without
//! rewriting a saved path or changing the spacing of its objects.
use super::{BuildTool, Palette, Unit, precision, widgets};
use crate::build::arrange_line::{LineMode, snapping::AngleStep};
use aurora_i18n::tr;

pub(super) fn controls(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool) {
    if !tool.local_mode || tool.arrange_selecting() || tool.active_line_publishing() {
        return;
    }
    let Some(line) = tool.arrange_line.as_mut().filter(|d| d.mode != LineMode::Legacy && !d.frozen) else {
        return;
    };
    ui.horizontal_wrapped(|ui| {
        widgets::checkbox(ui, p, &mut line.snap_lines, tr!("arrange-line-snap-paths")).on_hover_text(tr!("arrange-line-snap-paths-help"));
        ui.label(tr!("arrange-line-angle-assist"));
        for (step, label) in [
            (AngleStep::Off, tr!("build-snap-off")),
            (AngleStep::Right, tr!("arrange-line-hit-right")),
            (AngleStep::Diagonal, tr!("arrange-line-angle-45")),
        ] {
            ui.selectable_value(&mut line.guides.angle, step, label)
                .on_hover_text(tr!("arrange-line-snap-increments-help"));
        }
    });
    ui.horizontal_wrapped(|ui| {
        let r = widgets::checkbox(ui, p, &mut line.guides.length, tr!("arrange-line-length-guides"));
        ui.add_enabled_ui(line.guides.length, |ui| {
            if let Some(step) = precision::field(ui, line.guides.step.into(), Unit::Metres, 0.01..=256., r.id) {
                line.guides.step = step as f32;
            }
        });
        widgets::checkbox(ui, p, &mut line.guides.previous, tr!("arrange-line-match-previous"))
            .on_hover_text(tr!("arrange-line-match-previous-help"));
    });
}

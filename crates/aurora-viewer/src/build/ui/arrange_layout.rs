//! The Direct, Line and Brush controls occupy the same row in the Build floater.
use super::{BuildTool, Palette, Unit, World, precision, widgets};
use crate::build::{arrange_line::MAX_ROOTS, placer_surface::SurfaceMode};
use crate::scene::Scene;
use aurora_i18n::tr;

pub(super) fn layout(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, world: &World) {
    let line = tool.arrange_line.is_some();
    let brush = tool.brush_enabled();
    let inventory = tool.object_placer.sources.current_item(world).is_some();
    let selected = (2..=MAX_ROOTS).contains(&tool.placement_group.count());
    let mut chosen = if line {
        1
    } else if brush {
        2
    } else {
        0
    };
    let ongoing = tool.arrange_batch_active() || tool.arrange_sample_busy();
    let options = [
        (tr!("arrange-direct-layout"), !ongoing),
        (
            tr!("arrange-line-layout"),
            !ongoing && (line || inventory || selected) && !tool.arrange_placing() && (!tool.placement_group.active() || line),
        ),
        (tr!("arrange-brush-layout"), !ongoing && inventory && !tool.arrange_placing()),
    ];
    if widgets::segmented(ui, p, &mut chosen, &options) {
        if chosen != 1 {
            tool.cancel_arrange_line();
        }
        if chosen != 2 {
            tool.set_brush_enabled(world, false);
        }
        match chosen {
            1 => tool.begin_arrange_line(world),
            2 => tool.set_brush_enabled(world, true),
            _ => {}
        }
    }
}

pub(super) fn line_panel(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, world: &World, scene: &Scene) {
    tool.line_refresh(world, scene);
    let Some(line) = tool.arrange_line.as_ref() else { return };
    let mut source = usize::from(line.existing);
    let inventory = tool.object_placer.sources.current_item(world).is_some();
    let count = tool.placement_group.count();
    if widgets::segmented(
        ui,
        p,
        &mut source,
        &[
            (tr!("arrange-repeat"), inventory),
            (tr!("arrange-distribute"), (2..=MAX_ROOTS).contains(&count)),
        ],
    ) {
        tool.set_line_source(source == 1);
    }
    let line = tool.arrange_line.as_ref().unwrap();
    let (mut smooth, existing, spacing) = (line.smooth, line.existing, line.spacing);
    if widgets::checkbox(ui, p, &mut smooth, tr!("arrange-smooth")).changed() {
        tool.change_line_curve(smooth);
    }
    if existing {
        let d = tool.arrange_line.as_mut().unwrap();
        if widgets::checkbox(ui, p, &mut d.follow_path, tr!("arrange-follow-path")).changed() {
            tool.mark_line_dirty();
        }
    }
    if !existing {
        ui.horizontal(|ui| {
            let r = ui.label(tr!("arrange-spacing"));
            if let Some(val) = precision::field(ui, spacing.into(), Unit::Metres, 0.25..=256., r.id) {
                tool.set_line_spacing(val as f32);
            }
        });
    }
    let mut mode = if existing {
        tool.placement_group_input.surface
    } else {
        Some(tool.object_placer.mode)
    };
    let prior = mode;
    ui.horizontal_wrapped(|ui| {
        if existing {
            widgets::radio_value(ui, p, &mut mode, None, tr!("placer-group-free"));
        }
        widgets::radio_value(ui, p, &mut mode, Some(SurfaceMode::Scene), tr!("placer-scene"));
        widgets::radio_value(ui, p, &mut mode, Some(SurfaceMode::Terrain), tr!("placer-terrain"));
    });
    if mode != prior {
        if existing {
            tool.placement_group_input.surface = mode;
        } else if let Some(mode) = mode {
            tool.object_placer.mode = mode;
        }
        tool.mark_line_dirty();
    }
    tool.line_refresh(world, scene);
    let Some(line) = tool.arrange_line.as_ref() else { return };
    let (points, objects, remove, valid, limit) = (
        line.points.len(),
        line.repeat_count,
        line.selected.is_some(),
        line.valid,
        line.limit_hit,
    );
    ui.label(tr!("arrange-line-summary", points = points, objects = objects));
    ui.weak(tr!("arrange-line-help"));
    if limit {
        ui.colored_label(p.amber, tr!("arrange-line-limit"));
    } else if existing && let Some(issue) = tool.placement_group.issue {
        ui.colored_label(p.amber, issue.message());
    }
    if !tool.status.is_empty() {
        ui.weak(&tool.status);
    }
    ui.horizontal_wrapped(|ui| {
        if ui.add_enabled(remove, egui::Button::new(tr!("arrange-remove-point"))).clicked() {
            tool.delete_line_point();
        }
        let verb = if existing { tr!("common-apply") } else { tr!("arrange-place-line") };
        if ui.add_enabled(valid, egui::Button::new(verb)).clicked() {
            tool.apply_arrange_line(world, scene);
        }
        if ui.button(tr!("common-cancel")).clicked() {
            tool.cancel_arrange_line();
        }
    });
}

//! A bounded, opt-in development readout; messages never get inserted above controls.
use super::{BuildTool, Palette, World, widgets};
use aurora_i18n::tr;
use std::collections::VecDeque;

#[derive(Clone, Default)]
struct History {
    last: [String; 4],
    events: VecDeque<String>,
    open: bool,
}

pub(super) fn button(ui: &mut egui::Ui, p: &Palette, tool: &BuildTool, world: &World) {
    if env!("AURORA_BUILD_PROFILE") == "release" {
        return;
    }
    let id = egui::Id::unique(("arrange-browser-diagnostics", world.agent_id, world.inventory.root));
    let item = tool.object_placer.sources.current_item(world);
    let appearance = item
        .and_then(|id| {
            tool.auto_preview_problem(id).map(str::to_owned).or_else(|| {
                tool.auto_preparing_item(id)
                    .then(|| tr!("arrange-appearance-streaming").to_string())
            })
        })
        .unwrap_or_default();
    let mut opened = widgets::action_icon(ui, p, "bug-filled", tr!("arrange-debug-history"), true, egui::vec2(23., 22.)).clicked();
    ui.data_mut(|data| {
        let h = data.get_temp_mut_or_default::<History>(id);
        for (i, msg) in [
            tool.draft_session.notice.as_str(),
            tool.preparation.notice.as_str(),
            tool.status.as_str(),
            appearance.as_str(),
        ]
        .into_iter()
        .enumerate()
        {
            if h.last[i] == msg {
                continue;
            }
            h.last[i] = msg.to_owned();
            if !msg.is_empty() {
                if h.events.len() == 100 {
                    h.events.pop_front();
                }
                h.events.push_back(format!("{}  {}", chrono::Local::now().format("%H:%M:%S"), msg));
            }
        }
        h.open |= opened;
        opened = h.open;
    });
    if opened {
        let events = ui.data(|d| d.get_temp::<History>(id).unwrap_or_default().events);
        egui::Window::new(tr!("arrange-debug-history"))
            .id(id.with("window"))
            .open(&mut opened)
            .show(ui.ctx(), |ui| {
                egui::ScrollArea::vertical().stick_to_bottom(true).show(ui, |ui| {
                    for line in events {
                        ui.label(line);
                    }
                });
            });
        ui.data_mut(|data| data.get_temp_mut_or_default::<History>(id).open = opened);
    }
}

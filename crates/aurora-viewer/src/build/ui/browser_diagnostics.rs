//! A bounded, opt-in development readout; messages never get inserted above controls.
use super::{BuildTool, Palette, World, widgets};
use aurora_i18n::tr;
use std::collections::VecDeque;

#[derive(Clone, Default)]
struct History {
    last: [String; 2],
    cache_sequence: u64,
    events: VecDeque<String>,
    open: bool,
}

pub(super) fn button(ui: &mut egui::Ui, p: &Palette, tool: &BuildTool, world: &World) {
    let id = egui::Id::unique(("arrange-browser-diagnostics", world.agent_id, world.inventory.root));
    let mut opened = widgets::action_icon(ui, p, "bug-filled", tr!("arrange-debug-history"), true, egui::vec2(23., 22.)).clicked();
    ui.data_mut(|data| {
        let h = data.get_temp_mut_or_default::<History>(id);
        let trace = tool.preparation.trace();
        if let Some((last, _)) = trace.back()
            && h.cache_sequence != *last
        {
            if h.cache_sequence > *last {
                h.cache_sequence = 0;
            }
            h.events.extend(
                trace
                    .iter()
                    .filter(|(serial, _)| *serial > h.cache_sequence)
                    .map(|(_, line)| line.clone()),
            );
            h.cache_sequence = *last;
        }
        for (i, msg) in [tool.draft_session.notice.as_str(), tool.status.as_str()].into_iter().enumerate() {
            if h.last[i] == msg {
                continue;
            }
            h.last[i] = msg.to_owned();
            if !msg.is_empty() {
                h.events.push_back(format!("{}  {}", chrono::Local::now().format("%H:%M:%S"), msg));
            }
        }
        h.events.drain(..h.events.len().saturating_sub(100));
        h.open |= opened;
        opened = h.open;
    });
    if opened {
        let events = ui.data(|d| d.get_temp::<History>(id).unwrap_or_default().events);
        let window = format!("arrange-browser-diagnostics-{}-{}", world.agent_id, world.inventory.root);
        let size = egui::vec2(480., 320.);
        let position = ui.ctx().content_rect().center() - size * 0.5;
        widgets::Floater::new(&window, tr!("arrange-debug-history"), position, size).show(ui.ctx(), p, &mut opened, |ui| {
            egui::ScrollArea::vertical().stick_to_bottom(true).show(ui, |ui| {
                for line in events {
                    ui.label(line);
                }
            });
        });
        ui.data_mut(|data| data.get_temp_mut_or_default::<History>(id).open = opened);
    }
}

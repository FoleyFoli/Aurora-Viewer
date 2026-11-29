//! Local authoring and preview of an ordinary EEP sky track.
use super::{DayAction, DayEditorUi, Palette, TRACK_WATER, key_actions, timeline, widgets};
use crate::world::env_day_edit::orbit_planner::{FitError, MINUTES, MoonOrbit, OrbitFit, Timing};
use aurora_i18n::tr;

#[derive(Default)]
pub(super) struct Planner {
    pub(super) open: bool,
    pub(super) proposed: bool,
    timing: Timing,
    cached: Option<(usize, Timing, bool)>,
    fit: Option<Result<OrbitFit, FitError>>,
}
impl Planner {
    pub(super) fn invalidate(&mut self) {
        self.cached = None;
        self.fit = None;
    }
}

fn event_label(index: usize) -> &'static str {
    match index {
        0 => tr!("ui-orbit-dawn-start"),
        1 => tr!("ui-orbit-sunrise"),
        2 => tr!("ui-orbit-sunset"),
        _ => tr!("ui-orbit-dusk-end"),
    }
}
fn clock_field(ui: &mut egui::Ui, minute: &mut i32) -> bool {
    ui.add(
        egui::DragValue::new(minute)
            .range(0..=1439)
            .custom_formatter(|value, _| {
                let minute = value.round() as i32;
                format!("{:02}:{:02}", minute / 60, minute % 60)
            })
            .custom_parser(|text| key_actions::minutes(text).map(|m| f64::from(m % 1440))),
    )
    .changed()
}

impl DayEditorUi {
    pub(super) fn ensure_orbit(&mut self) {
        if !self.planner.open || self.track == TRACK_WATER {
            return;
        }
        self.rendered();
        let key = (self.track, self.planner.timing, self.rights.copy);
        if self.planner.cached == Some(key) {
            return;
        }
        self.planner.fit = self.doc.as_ref().map(|doc| doc.plan_orbit(key.0, key.1, key.2));
        self.planner.cached = Some(key);
        self.curve_cache = None;
    }
    pub(super) fn orbit_plot(&self) -> Option<&OrbitFit> {
        if !(self.planner.open && self.planner.proposed && self.planner.cached.is_some_and(|k| k.0 == self.track)) {
            return None;
        }
        self.planner.fit.as_ref()?.as_ref().ok()
    }
    pub(super) fn orbit_handles(&self) -> Option<[f32; 4]> {
        (self.planner.open
            && self.planner.proposed
            && self.rights.modify
            && self.track != TRACK_WATER
            && self.doc.as_ref().is_some_and(|d| !d.tracks[self.track].is_empty()))
        .then(|| self.planner.timing.events())
    }
    pub(super) fn move_orbit_handle(&mut self, index: usize, pos: f32) {
        if self.orbit_handles().is_none() || !pos.is_finite() {
            return;
        }
        let before = self.planner.timing;
        self.planner.timing.drag_handle(index, (pos * MINUTES as f32).round() as i32);
        if before != self.planner.timing {
            self.planner.invalidate();
            self.ensure_orbit();
        }
    }
    fn stage_change(&mut self, out: &mut Vec<DayAction>) {
        self.curve_cache = None;
        self.frame_key = None;
        self.drag = None;
        if !out.contains(&DayAction::Changed) {
            out.push(DayAction::Changed)
        }
    }
    pub(super) fn orbit_mode_bar(&mut self, ui: &mut egui::Ui, p: &Palette, out: &mut Vec<DayAction>) {
        ui.horizontal_wrapped(|ui| {
            let old = (self.planner.open, self.planner.proposed);
            ui.selectable_value(&mut self.planner.open, false, tr!("ui-orbit-sky-settings"));
            ui.selectable_value(&mut self.planner.open, true, tr!("ui-orbit-planner"));
            let editable = self.rights.modify && self.doc.as_ref().is_some_and(|d| !d.tracks[self.track].is_empty());
            if self.planner.open {
                if !old.0 {
                    self.planner.proposed = editable
                }
                ui.separator();
                ui.selectable_value(&mut self.planner.proposed, false, tr!("ui-orbit-current"));
                ui.add_enabled_ui(editable, |ui| {
                    ui.selectable_value(&mut self.planner.proposed, true, tr!("ui-orbit-proposed"))
                });
                let (icon, label) = if self.playing.is_some() {
                    ("player-pause-filled", tr!("ui-day-editor-pause"))
                } else {
                    ("player-play-filled", tr!("ui-day-editor-play"))
                };
                if widgets::icon_button(ui, p, icon, label, true) {
                    if self.playing.is_some() {
                        self.playing = None;
                    } else {
                        self.start_play()
                    }
                }
            } else {
                self.planner.proposed = false
            }
            if old != (self.planner.open, self.planner.proposed) {
                self.stage_change(out)
            }
        });
    }
    pub(super) fn planner_controls(&mut self, ui: &mut egui::Ui, p: &Palette, out: &mut Vec<DayAction>) {
        let edit = self.rights.modify && self.saving.is_none() && self.doc.as_ref().is_some_and(|d| !d.tracks[self.track].is_empty());
        let mut timing = self.planner.timing;
        ui.add_enabled_ui(edit, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(tr!("ui-orbit-schedule"));
                for (percent, label) in [(50, tr!("ui-orbit-50")), (75, tr!("ui-orbit-75")), (80, tr!("ui-orbit-80"))] {
                    let preset = Timing::preset(percent, timing.moon);
                    if ui.selectable_label(timing == preset, label).clicked() {
                        timing = preset;
                    }
                }
            });
            egui::Grid::new("day-orbit-times").num_columns(2).spacing([12., 4.]).show(ui, |ui| {
                ui.label(tr!("ui-orbit-daylight"));
                let mut percent = timing.daylight as f32 / 14.4;
                if ui
                    .add(
                        egui::Slider::new(&mut percent, (1. / 14.4)..=timing.daylight_limit() as f32 / 14.4)
                            .suffix(" %")
                            .fixed_decimals(1),
                    )
                    .changed()
                {
                    timing.daylight = (percent * 14.4).round() as i32;
                }
                ui.end_row();
                for (index, minute) in [(1, timing.sunrise), (2, (timing.sunrise + timing.daylight) % MINUTES)] {
                    ui.label(event_label(index));
                    let mut edited = minute;
                    if clock_field(ui, &mut edited) {
                        timing.set_handle(index, edited);
                    }
                    ui.end_row();
                }
                for (dawn, label) in [(true, tr!("ui-orbit-dawn-length")), (false, tr!("ui-orbit-dusk-length"))] {
                    ui.label(label).on_hover_text(tr!("ui-orbit-civil-help"));
                    let limit = MINUTES - timing.daylight - if dawn { timing.dusk } else { timing.dawn } - 1;
                    let duration = if dawn { &mut timing.dawn } else { &mut timing.dusk };
                    ui.add(egui::DragValue::new(duration).range(1..=limit).suffix(" min"));
                    ui.end_row();
                }
                ui.label(tr!("ui-orbit-moon"));
                let orbits = [
                    (MoonOrbit::Opposite, tr!("ui-orbit-moon-opposite")),
                    (MoonOrbit::Evening, tr!("ui-orbit-moon-evening")),
                    (MoonOrbit::Keep, tr!("ui-orbit-moon-keep")),
                ];
                egui::ComboBox::from_id_salt("day-orbit-moon")
                    .selected_text(orbits.iter().find(|m| m.0 == timing.moon).unwrap().1)
                    .show_ui(ui, |ui| {
                        for (moon, label) in orbits {
                            ui.selectable_value(&mut timing.moon, moon, label);
                        }
                    });
                ui.end_row();
            });
        });
        if timing != self.planner.timing {
            self.planner.timing = timing;
            self.planner.proposed = true;
            self.ensure_orbit();
            self.stage_change(out);
        }
        let selected = self.doc.as_ref().map_or(0, |d| d.tracks[self.track].len());
        let mut can_apply = false;
        match self.planner.fit.as_ref() {
            Some(Ok(fit)) => {
                can_apply =
                    edit && self.planner.proposed && fit.valid && self.doc.as_ref().is_some_and(|d| d.tracks[self.track] != fit.keys);
                ui.label(tr!(
                    "ui-orbit-count",
                    original = selected.to_string(),
                    added = fit.added.len().to_string(),
                    total = fit.keys.len().to_string()
                ));
                if !fit.valid {
                    ui.colored_label(p.danger, tr!("ui-orbit-fit-poor"));
                }
                ui.collapsing(tr!("ui-orbit-crossings"), |ui| {
                    egui::Grid::new("day-orbit-fit-crossings").show(ui, |ui| {
                        ui.label("");
                        ui.strong(tr!("ui-orbit-requested"));
                        ui.strong(tr!("ui-orbit-measured"));
                        ui.end_row();
                        for (i, t) in timing.events().into_iter().enumerate() {
                            ui.label(event_label(i));
                            ui.monospace(timeline::clock(t));
                            ui.monospace(fit.measured[i].map(timeline::clock).unwrap_or_else(|| "—".to_string()));
                            ui.end_row();
                        }
                    });
                });
            }
            Some(Err(e)) => {
                let message = match e {
                    FitError::Empty => tr!("ui-orbit-empty"),
                    FitError::KeyLimit => tr!("ui-orbit-limit"),
                    FitError::Midnight => tr!("ui-orbit-midnight"),
                    FitError::Restricted => tr!("ui-orbit-restricted"),
                    FitError::Crowded => tr!("ui-orbit-crowded"),
                    FitError::Timing => tr!("ui-orbit-fit-poor"),
                };
                ui.colored_label(p.danger, message);
            }
            None => {}
        }
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(can_apply, egui::Button::new(tr!("ui-orbit-apply"))).clicked()
                && let Some(Ok(fit)) = self.planner.fit.take()
            {
                self.remember_track();
                self.doc.as_mut().expect("the fitted day is open").tracks[self.track] = fit.keys;
                self.planner.proposed = false;
                self.planner.invalidate();
                self.frame_key = None;
                self.set_pos(self.pos);
                self.changed(out);
            }
            if ui
                .add_enabled(edit && !self.undo.is_empty(), egui::Button::new(tr!("ui-eep-day-undo")))
                .clicked()
            {
                self.planner.proposed = false;
                self.undo_track(out);
            }
        });
        self.horizon_study(ui, p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::env_day_editor::{EditorAccess, Inventory};
    use crate::ui::texture_picker::tests::PickerUi;
    use crate::world::{env_day_edit::DayDoc, env_edit::Rights};
    use std::collections::HashMap;

    #[test]
    fn orbit_preview_is_local_until_applying_then_undo_restores_the_day() {
        let mut editor = DayEditorUi::default();
        editor.start(DayDoc::temperate_equinox(), None, Rights::FREE);
        editor.set_pos(0.18);
        let source = editor.doc.as_ref().unwrap().to_asset();
        let original_sun = editor.shown().unwrap().0.sun_direction();
        let mut ui = PickerUi::new();
        let inv = Inventory::default();
        let images = HashMap::new();
        let mut click = |label: &str, editor: &mut DayEditorUi| {
            let mut draw = |ctx: &egui::Context, p: &Palette| {
                editor.show(ctx, p, &inv, &images, EditorAccess::default(), true);
            };
            ui.settle(&mut draw);
            ui.click(label, &mut draw);
        };
        click(tr!("ui-orbit-planner"), &mut editor);
        click(tr!("ui-orbit-80"), &mut editor);
        assert!(editor.planner.proposed);
        let predicted = editor.shown().unwrap().0.sun_direction();
        assert!(predicted.distance(original_sun) > 0.1);
        assert_eq!(editor.doc.as_ref().unwrap().to_asset(), source);
        assert!(editor.undo.is_empty() && !editor.dirty);
        click(tr!("ui-orbit-current"), &mut editor);
        assert_eq!(editor.shown().unwrap().0.sun_direction(), original_sun);
        click(tr!("ui-orbit-proposed"), &mut editor);
        assert_eq!(editor.shown().unwrap().0.sun_direction(), predicted);
        click(tr!("ui-orbit-apply"), &mut editor);
        assert!(!editor.planner.proposed && editor.dirty);
        assert!(editor.shown().unwrap().0.sun_direction().distance(predicted) < 1e-5);
        assert_ne!(editor.doc.as_ref().unwrap().to_asset(), source);
        click(tr!("ui-eep-day-undo"), &mut editor);
        assert_eq!(editor.doc.as_ref().unwrap().to_asset(), source);
        assert_eq!(editor.shown().unwrap().0.sun_direction(), original_sun);
    }
}

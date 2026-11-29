//! Local authoring and preview of an ordinary EEP sky track.
use super::{DayAction, DayEditorUi, Palette, TRACK_WATER, key_actions, timeline, widgets};
use crate::world::env_day_edit::orbit_planner::{FitError, LightingChannels, MINUTES, MoonOrbit, OrbitFit, Timing};
use aurora_i18n::tr;

#[derive(Clone, Copy, PartialEq, Eq)]
struct PlanRequest {
    track: usize,
    timing: Timing,
    can_copy: bool,
    channels: LightingChannels,
    original_times: Option<[i32; 4]>,
}

#[derive(Default)]
pub(super) struct Planner {
    pub(super) open: bool,
    pub(super) proposed: bool,
    timing: Timing,
    channels: LightingChannels,
    original_times: Option<[i32; 4]>,
    measured_original: Option<Option<[i32; 4]>>,
    cached: Option<PlanRequest>,
    fit: Option<Result<OrbitFit, FitError>>,
}
impl Planner {
    pub(super) fn invalidate(&mut self) {
        self.cached = None;
        self.fit = None;
        self.measured_original = None;
    }

    pub(super) fn reset_alignment(&mut self) {
        self.channels = LightingChannels::default();
        self.original_times = None;
        self.invalidate();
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
        let request = PlanRequest {
            track: self.track,
            timing: self.planner.timing,
            can_copy: self.rights.copy,
            channels: self.planner.channels,
            original_times: self.planner.original_times,
        };
        if self.planner.cached == Some(request) {
            return;
        }
        self.planner.fit = self.doc.as_ref().map(|doc| {
            if request.channels.lighting || request.channels.stars {
                doc.plan_aligned_orbit(
                    request.track,
                    request.timing,
                    request.can_copy,
                    request.channels,
                    request.original_times,
                )
            } else {
                doc.plan_orbit(request.track, request.timing, request.can_copy)
            }
        });
        self.planner.cached = Some(request);
        self.curve_cache = None;
    }
    pub(super) fn orbit_plot(&self) -> Option<&OrbitFit> {
        if !(self.planner.open && self.planner.proposed && self.planner.cached.is_some_and(|r| r.track == self.track)) {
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
    fn appearance_controls(&mut self, ui: &mut egui::Ui, channels: &mut LightingChannels, original_times: &mut Option<[i32; 4]>) {
        ui.horizontal_wrapped(|ui| {
            ui.label(tr!("ui-orbit-align"));
            ui.checkbox(&mut channels.lighting, tr!("ui-orbit-align-light"))
                .on_hover_text(tr!("ui-orbit-align-light-help"));
            ui.checkbox(&mut channels.stars, tr!("ui-environment-star-brightness"))
                .on_hover_text(tr!("ui-orbit-align-stars-help"));
        });
        if channels.lighting || channels.stars {
            ui.horizontal_wrapped(|ui| {
                ui.label(tr!("ui-orbit-align-events"));
                let mut scope = (channels.dawn, channels.dusk);
                for (events, label) in [
                    ((true, true), tr!("ui-orbit-align-both")),
                    ((true, false), tr!("ui-orbit-align-dawn")),
                    ((false, true), tr!("ui-orbit-align-dusk")),
                ] {
                    ui.selectable_value(&mut scope, events, label);
                }
                (channels.dawn, channels.dusk) = scope;
            });
            ui.collapsing(tr!("ui-orbit-align-original"), |ui| {
                let measured = *self.planner.measured_original.get_or_insert_with(|| {
                    self.doc
                        .as_ref()?
                        .lighting_events(self.track)
                        .map(|events| events.map(|time| (time * MINUTES as f32).round() as i32 % MINUTES))
                });
                let mut manual = original_times.is_some();
                if ui.checkbox(&mut manual, tr!("ui-orbit-align-manual")).changed() {
                    *original_times = manual.then(|| measured.unwrap_or([300, 360, 1080, 1140]));
                }
                let times = original_times.or(measured);
                if let Some(mut times) = times {
                    egui::Grid::new("day-orbit-original-times")
                        .num_columns(2)
                        .spacing([12., 3.])
                        .show(ui, |ui| {
                            for (i, minute) in times.iter_mut().enumerate() {
                                ui.label(event_label(i));
                                if manual {
                                    clock_field(ui, minute);
                                } else {
                                    ui.monospace(timeline::clock(*minute as f32 / MINUTES as f32));
                                }
                                ui.end_row();
                            }
                        });
                    if manual {
                        *original_times = Some(times);
                    }
                }
            });
        }
    }

    pub(super) fn planner_controls(&mut self, ui: &mut egui::Ui, p: &Palette, out: &mut Vec<DayAction>) {
        let edit = self.rights.modify && self.saving.is_none() && self.doc.as_ref().is_some_and(|d| !d.tracks[self.track].is_empty());
        let mut timing = self.planner.timing;
        let mut channels = self.planner.channels;
        let mut original_times = self.planner.original_times;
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
            self.appearance_controls(ui, &mut channels, &mut original_times);
        });
        if timing != self.planner.timing || channels != self.planner.channels || original_times != self.planner.original_times {
            self.planner.timing = timing;
            self.planner.channels = channels;
            self.planner.original_times = original_times;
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
                if let Some(error) = fit.lighting_error {
                    let text = tr!("ui-orbit-align-error", percent = format!("{:.1}", error * 100.));
                    ui.colored_label(if error > 0.10 { p.amber } else { p.muted }, text)
                        .on_hover_text(tr!("ui-orbit-align-error-help"));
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
                    FitError::Restricted if channels.lighting || channels.stars => tr!("ui-orbit-align-restricted"),
                    FitError::Restricted => tr!("ui-orbit-restricted"),
                    FitError::AmbiguousLighting => tr!("ui-orbit-align-ambiguous"),
                    FitError::LightingOverlap => tr!("ui-orbit-align-overlap"),
                    FitError::Crowded => tr!("ui-orbit-crowded"),
                    FitError::Timing => tr!("ui-orbit-fit-poor"),
                };
                ui.colored_label(p.danger, message);
            }
            None => {}
        }
        ui.horizontal_wrapped(|ui| {
            let apply = if channels.lighting || channels.stars {
                tr!("ui-orbit-apply-aligned")
            } else {
                tr!("ui-orbit-apply")
            };
            if ui.add_enabled(can_apply, egui::Button::new(apply)).clicked()
                && let Some(Ok(fit)) = self.planner.fit.take()
            {
                self.remember_track();
                self.doc.as_mut().expect("the fitted day is open").tracks[self.track] = fit.keys;
                self.planner.proposed = false;
                self.planner.reset_alignment();
                self.frame_key = None;
                self.set_pos(self.pos);
                self.changed(out);
            }
            if ui
                .add_enabled(edit && !self.undo.is_empty(), egui::Button::new(tr!("ui-eep-day-undo")))
                .clicked()
            {
                self.planner.proposed = false;
                self.planner.reset_alignment();
                self.undo_track(out);
            }
        });
        if !self.planner.proposed || self.orbit_plot().is_some() {
            ui.collapsing(tr!("ui-orbit-inspect"), |ui| self.transition(ui, p, out));
        }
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

    fn click(ui: &mut PickerUi, editor: &mut DayEditorUi, label: &str) {
        let inv = Inventory::default();
        let images = HashMap::new();
        let mut draw = |ctx: &egui::Context, p: &Palette| {
            editor.show(ctx, p, &inv, &images, EditorAccess::default(), true);
        };
        ui.settle(&mut draw);
        ui.click(label, &mut draw);
    }

    #[test]
    fn orbit_preview_is_local_until_applying_then_undo_restores_the_day() {
        let mut editor = DayEditorUi::default();
        editor.start(DayDoc::temperate_equinox(), None, Rights::FREE);
        editor.set_pos(0.18);
        let source = editor.doc.as_ref().unwrap().to_asset();
        let original_sun = editor.shown().unwrap().0.sun_direction();
        let mut ui = PickerUi::new();
        click(&mut ui, &mut editor, tr!("ui-orbit-planner"));
        click(&mut ui, &mut editor, tr!("ui-orbit-80"));
        assert!(editor.planner.proposed);
        let predicted = editor.shown().unwrap().0.sun_direction();
        assert!(predicted.distance(original_sun) > 0.1);
        assert_eq!(editor.doc.as_ref().unwrap().to_asset(), source);
        assert!(editor.undo.is_empty() && !editor.dirty);
        click(&mut ui, &mut editor, tr!("ui-orbit-current"));
        assert_eq!(editor.shown().unwrap().0.sun_direction(), original_sun);
        click(&mut ui, &mut editor, tr!("ui-orbit-proposed"));
        assert_eq!(editor.shown().unwrap().0.sun_direction(), predicted);
        click(&mut ui, &mut editor, tr!("ui-orbit-apply"));
        assert!(!editor.planner.proposed && editor.dirty);
        assert!(editor.shown().unwrap().0.sun_direction().distance(predicted) < 1e-5);
        assert_ne!(editor.doc.as_ref().unwrap().to_asset(), source);
        click(&mut ui, &mut editor, tr!("ui-eep-day-undo"));
        assert_eq!(editor.doc.as_ref().unwrap().to_asset(), source);
        assert_eq!(editor.shown().unwrap().0.sun_direction(), original_sun);
    }

    #[test]
    fn aligned_lighting_can_be_previewed_then_saved_or_undone() {
        let mut editor = DayEditorUi::default();
        editor.start(DayDoc::temperate_equinox(), None, Rights::FREE);
        // Proposed sunset for a day with 80% daylight, after the reference sunset.
        editor.set_pos(0.9);
        let before = editor.doc.as_ref().unwrap().to_asset();
        let original = editor.shown().unwrap().0;
        let mut ui = PickerUi::new();
        click(&mut ui, &mut editor, tr!("ui-orbit-planner"));
        click(&mut ui, &mut editor, tr!("ui-orbit-80"));
        assert!(editor.shown().unwrap().0.sunlight.abs_diff_eq(original.sunlight, 1e-5));
        click(&mut ui, &mut editor, tr!("ui-orbit-align-light"));
        click(&mut ui, &mut editor, tr!("ui-orbit-align-dusk"));
        assert!(editor.planner.channels.lighting && !editor.planner.channels.stars);
        assert!(!editor.planner.channels.dawn && editor.planner.channels.dusk);
        let light = editor.shown().unwrap().0;
        assert!(light.sunlight.distance(original.sunlight) > 0.01);
        assert!((light.star_brightness - original.star_brightness).abs() < 1e-4);
        click(&mut ui, &mut editor, tr!("ui-environment-star-brightness"));
        let preview = editor.shown().unwrap().0;
        assert!((preview.star_brightness - original.star_brightness).abs() > 1.);
        assert!(editor.undo.is_empty() && !editor.dirty);
        assert_eq!(editor.doc.as_ref().unwrap().to_asset(), before);
        click(&mut ui, &mut editor, tr!("ui-orbit-current"));
        assert_eq!(editor.shown().unwrap().0, original);
        click(&mut ui, &mut editor, tr!("ui-orbit-proposed"));
        assert_eq!(editor.shown().unwrap().0, preview);
        click(&mut ui, &mut editor, tr!("ui-orbit-apply-aligned"));
        assert_eq!(editor.undo.len(), 1);
        let saved = aurora_llsd::to_xml(&editor.doc.as_ref().unwrap().to_llsd());
        let reopened = DayDoc::from_asset(&saved).unwrap().day().sky_at(0.9, 0);
        assert!(reopened.sunlight.abs_diff_eq(preview.sunlight, 1e-5));
        assert!(reopened.sun_direction().abs_diff_eq(preview.sun_direction(), 1e-5));
        assert!((reopened.star_brightness - preview.star_brightness).abs() < 1e-4);
        click(&mut ui, &mut editor, tr!("ui-eep-day-undo"));
        assert_eq!(editor.doc.as_ref().unwrap().to_asset(), before);
    }

    #[test]
    fn fixed_original_sun_can_use_explicit_appearance_anchors() {
        let mut doc = DayDoc::temperate_equinox();
        let rotation = doc.tracks[1][0].1["sun_rotation"].clone();
        for (_, key) in &mut doc.tracks[1] {
            if let aurora_llsd::Llsd::Map(m) = key {
                m.insert("sun_rotation".into(), rotation.clone());
            }
        }
        let mut editor = DayEditorUi::default();
        editor.start(doc, None, Rights::FREE);
        let source = editor.doc.as_ref().unwrap().to_asset();
        let mut ui = PickerUi::new();
        click(&mut ui, &mut editor, tr!("ui-orbit-planner"));
        click(&mut ui, &mut editor, tr!("ui-orbit-align-light"));
        assert!(matches!(editor.planner.fit, Some(Err(FitError::AmbiguousLighting))));
        click(&mut ui, &mut editor, tr!("ui-orbit-align-original"));
        click(&mut ui, &mut editor, tr!("ui-orbit-align-manual"));
        assert_eq!(editor.planner.original_times, Some([300, 360, 1080, 1140]));
        assert!(editor.orbit_plot().is_some_and(|fit| fit.valid));
        assert_eq!(editor.doc.as_ref().unwrap().to_asset(), source);
    }
}

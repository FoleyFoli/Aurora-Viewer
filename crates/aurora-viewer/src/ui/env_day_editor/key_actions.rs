//! Name and clock entry for operations on an explicitly selected sky key.
use super::*;
use aurora_i18n::tr;

pub(super) struct Prompt {
    track: usize,
    index: usize,
    phase: f32,
    dialog: Dialog,
}

enum Dialog {
    Name(String),
    Time { duplicate: bool, text: String },
}

pub(super) fn minutes(input: &str) -> Option<u16> {
    let (hour, minute) = input.trim().split_once(':')?;
    if !(1..=2).contains(&hour.len()) || minute.len() != 2 || !hour.bytes().chain(minute.bytes()).all(|c| c.is_ascii_digit()) {
        return None;
    }
    let hour = hour.parse::<u16>().ok()?;
    let minute = minute.parse::<u16>().ok()?;
    (minute < 60 && (hour < 24 || hour == 24 && minute == 0)).then_some(hour * 60 + minute)
}

impl DayEditorUi {
    fn selected_sky_flags(&self) -> Option<u32> {
        if self.track == TRACK_WATER || self.playing.is_some() || self.loading.is_some() {
            return None;
        }
        let day = self.doc.as_ref()?;
        let (time, frame) = day.tracks.get(self.track)?.get(self.selected?)?;
        if *time != self.pos {
            return None;
        }
        Some(day.flags() | frame["flags"].as_u32() | self.rights.source_flags(0).unwrap_or(env_edit::FLAG_NOSAVE))
    }

    /// Uploading an embedded sky as a new asset requires permission to save, copy and modify.
    /// The caller also checks current inventory permissions and its next-owner mask.
    pub fn extractable_key(&self) -> Option<SettingsDoc> {
        let flags = self.selected_sky_flags()?;
        let rights = Rights::from_flags(flags);
        if !(rights.save && rights.copy && rights.modify) {
            return None;
        }
        let mut frame = self.doc.as_ref()?.frame_doc(self.track, self.selected?)?;
        frame.set_flags(frame.flags() | (flags & env_edit::FLAG_NOTRANS));
        Some(frame)
    }

    fn open_key_dialog(&mut self, dialog: Dialog) {
        if let Some(index) = self.selected {
            self.key_prompt = Some(Prompt {
                track: self.track,
                index,
                phase: self.pos,
                dialog,
            });
        }
    }

    pub(super) fn ask_key_name(&mut self) {
        let name = format!("{} {}", self.name, timeline::clock(self.pos));
        self.open_key_dialog(Dialog::Name(crate::text_validation::generated_name(&name, 63)));
    }

    pub(super) fn can_retime(&self, duplicate: bool) -> bool {
        let Some(flags) = self.selected_sky_flags() else { return false };
        self.rights.modify
            && (!duplicate
                || (Rights::from_flags(flags).copy && self.doc.as_ref().is_some_and(|d| d.tracks[self.track].len() < day::MAX_FRAMES)))
    }

    pub(super) fn ask_key_time(&mut self, duplicate: bool) {
        if !self.can_retime(duplicate) {
            return;
        }
        let d = self.doc.as_ref().unwrap();
        let dest = if duplicate {
            (1..=200)
                .map(|step| day::snap((self.pos + step as f32 * day::INCREMENT).rem_euclid(1.)))
                .find(|&time| d.free_for(self.track, None, time))
                .unwrap_or(self.pos)
        } else {
            self.pos
        };
        self.open_key_dialog(Dialog::Time {
            duplicate,
            text: timeline::clock(dest),
        });
    }

    fn destination(&self, text: &str, duplicate: bool) -> Option<f32> {
        if !self.can_retime(duplicate) || (!duplicate && text.trim() == timeline::clock(self.pos)) {
            return None;
        }
        let phase = day::snap(f32::from(minutes(text)? % 1440) / 1440.);
        let original = if duplicate { None } else { self.selected };
        (phase != self.pos && self.doc.as_ref()?.free_for(self.track, original, phase)).then_some(phase)
    }

    fn retime(&mut self, destination: f32, duplicate: bool, out: &mut Vec<DayAction>) {
        if !self.can_retime(duplicate) {
            return;
        }
        let undo = self.snapshot_track().unwrap();
        let doc = self.doc.as_mut().unwrap();
        let index = self.selected.unwrap();
        let result = if duplicate {
            doc.copy_frame(self.track, index, destination)
        } else {
            doc.move_frame(self.track, index, destination)
        };
        if let Some(index) = result {
            self.pos = doc.tracks[self.track][index].0;
            self.selected = Some(index);
            self.frame_key = None;
            self.push_undo(undo);
            self.changed(out);
        }
    }

    pub(super) fn key_dialog(&mut self, ctx: &egui::Context, p: &Palette, out: &mut Vec<DayAction>) {
        let Some(mut prompt) = self.key_prompt.take() else { return };
        if self.track != prompt.track || Some(prompt.index) != self.selected || self.pos != prompt.phase {
            return;
        }
        let mut close = false;
        let modal = widgets::Modal::new(egui::Id::unique("day_selected_sky_key")).show(ctx, |ui| {
            ui.set_width(330.);
            let size = egui::vec2(0., 26.);
            match &mut prompt.dialog {
                Dialog::Name(name) => {
                    ui.heading(tr!("ui-eep-key-save-as"));
                    ui.label(tr!("ui-env-editor-save-as-prompt"));
                    widgets::restricted_text_field(ui, true, name, widgets::TextPolicy::Ascii, |b, _| {
                        egui::TextEdit::singleline(b).desired_width(f32::INFINITY).char_limit(63)
                    });
                    let valid = !name.trim().is_empty() && self.extractable_key().is_some();
                    ui.horizontal(|ui| {
                        if widgets::action_button_if(ui, p, "check", tr!("common-save"), ActionKind::Primary, size, valid).clicked()
                            || valid && widgets::enter_pressed(ui)
                        {
                            out.push(DayAction::SaveKeyAs(env_edit::correct_item_name(name)));
                            close = true;
                        }
                        close |= widgets::action_button(ui, p, "x", tr!("common-cancel"), ActionKind::Flat, size).clicked();
                    });
                }
                Dialog::Time { duplicate, text } => {
                    let label = if *duplicate {
                        tr!("ui-eep-key-duplicate")
                    } else {
                        tr!("ui-eep-key-move")
                    };
                    ui.heading(label);
                    ui.label(tr!("ui-eep-key-destination"));
                    ui.add(egui::TextEdit::singleline(text).desired_width(90.).char_limit(5));
                    let to = self.destination(text, *duplicate);
                    match to {
                        Some(time) => ui.colored_label(p.muted, tr!("ui-eep-key-snaps", time = timeline::clock(time))),
                        None => ui.colored_label(p.muted, tr!("ui-eep-key-free-time")),
                    };
                    ui.horizontal(|ui| {
                        let apply = widgets::action_button_if(ui, p, "check", tr!("common-apply"), ActionKind::Primary, size, to.is_some());
                        if let Some(time) = to
                            && (apply.clicked() || widgets::enter_pressed(ui))
                        {
                            self.retime(time, *duplicate, out);
                            close = true;
                        }
                        close |= widgets::action_button(ui, p, "x", tr!("common-cancel"), ActionKind::Flat, size).clicked();
                    });
                }
            }
        });
        if !close && !modal.should_close() {
            self.key_prompt = Some(prompt);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor() -> DayEditorUi {
        let mut d = DayDoc::temperate_equinox();
        d.tracks[1].truncate(1);
        d.tracks[1][0].0 = 0.150123;
        let mut e = DayEditorUi::default();
        e.start(d, None, Rights::FREE);
        e.set_pos(0.150123);
        e
    }

    #[test]
    fn explicit_times_copy_move_and_undo_keep_the_raw_keys() {
        let mut e = editor();
        let original = e.doc.clone();
        assert_eq!(e.destination(&timeline::clock(e.pos), false), None);
        assert_eq!(e.destination("03:36", true), None);
        for text in ["24:01", "-1:00", "5:3", "1:60"] {
            assert!(minutes(text).is_none());
        }
        let target = e.destination("8:11", true).unwrap();
        assert!((target - 0.34).abs() < 1e-5);
        let mut actions = Vec::new();
        e.retime(target, true, &mut actions);
        assert_eq!(e.selected, Some(1));
        let after_copy = e.doc.clone();
        let frames = &after_copy.as_ref().unwrap().tracks[1];
        assert_eq!(frames[0].1, frames[1].1);
        assert_eq!(frames[0].0, 0.150123);
        e.retime(e.destination("18:00", false).unwrap(), false, &mut actions);
        assert_eq!(e.pos, 0.75);
        e.undo_track(&mut actions);
        assert_eq!(e.doc, after_copy);
        assert_eq!(e.pos, target);
        e.undo_track(&mut actions);
        assert_eq!(e.doc, original);
        assert_eq!(e.pos, 0.150123);
    }

    #[test]
    fn extraction_checks_exact_selection_and_source_and_frame_permissions() {
        let mut e = editor();
        let frame = &mut e.doc.as_mut().unwrap().tracks[1][0].1;
        frame.insert("arbitrary_future_field", 42);
        frame.insert("flags", env_edit::FLAG_NOTRANS as i32);
        let original = e.doc.clone();
        let sky = e.extractable_key().unwrap();
        assert_eq!(sky.flags() & env_edit::FLAG_NOTRANS, env_edit::FLAG_NOTRANS);
        assert_eq!(sky.llsd_ref()["arbitrary_future_field"].as_i32(), 42);
        assert_eq!(e.doc, original);
        assert!(!e.dirty);
        for flag in [env_edit::FLAG_NOCOPY, env_edit::FLAG_NOMOD, env_edit::FLAG_NOSAVE] {
            e.doc.as_mut().unwrap().tracks[1][0].1.insert("flags", flag as i32);
            assert!(e.extractable_key().is_none());
            e.doc.as_mut().unwrap().tracks[1][0].1.insert("flags", 0);
            e.doc.as_mut().unwrap().set_flags(flag);
            assert!(e.extractable_key().is_none());
            e.doc.as_mut().unwrap().set_flags(0);
        }
        e.rights.copy = false;
        assert!(e.extractable_key().is_none());
        e.rights = Rights::FREE;
        e.set_pos(0.16);
        assert!(e.extractable_key().is_none());
        e.select_track(TRACK_WATER);
        assert!(e.extractable_key().is_none());
    }
}

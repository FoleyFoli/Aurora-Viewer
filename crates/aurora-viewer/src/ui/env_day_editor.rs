//! Native EEP tracks and their interpolated sky, with inventory and land editing contexts.
mod key_actions;
mod planner;
mod timeline;
use crate::world::env_day_edit::sky_tools::SkyTool;

use super::env_editor::{EditorAccess, EnvEditorUi};
use super::widgets::{self, ActionKind, Floater};
use crate::theme::Palette;
use crate::world::World;
use crate::world::eep::{DayCycle, SkyFrame, WaterFrame};
use crate::world::env_day_edit::{self as day, DayDoc, TRACK_GROUND, TRACK_WATER, TRACKS, TrackError};
use crate::world::env_edit::{self, Rights, SettingsDoc};
use crate::world::env_select::{SettingsCatalog, SettingsKind};
use crate::world::inventory::Inventory;
use egui::{RichText, Sense, Vec2};
use std::collections::{HashMap, HashSet};
use std::time::Instant;
use uuid::Uuid;

pub const WINDOW: &str = "env_day_editor";

#[derive(Debug, Clone, PartialEq)]
pub enum DayAction {
    /// The day or the time cursor changed: show the day there.
    Changed,
    PreviewLighting(bool),
    /// "Load [frame]": a sky or water item for the time cursor.
    LoadFrame(Uuid),
    /// "Load Track From": a day cycle item whose track is copied.
    LoadTrack(Uuid),
    /// Import a native EEP day or a legacy WindLight day file.
    Import,
    ExportDay,
    ImportKeySky,
    ExportKeySky,
    Save,
    /// "Save As" chosen: the name is asked once the day is checked.
    SaveAsAsk,
    SaveAs(String),
    SaveKeyAs(String),
    ApplyLocal,
    /// "Apply To Parcel" / "Apply To Region" (inventory context).
    ApplyParcel,
    ApplyRegion,
    /// The parcel and region contexts' "Apply To …" (doApplyCommit).
    Commit,
    Closed,
}

/// LLFloaterEditExtDayCycle's edit context.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DayContext {
    /// A day cycle item, or a new day.
    #[default]
    Inventory,
    /// About Land's "Custom": the parcel's day, by its local id.
    Parcel(i32),
    /// The region's day.
    Region,
}

/// Settings loaded into the day that cannot be transferred or copied,
/// waiting for SettingsMakeNoTrans (onAssetLoadedForInsertion).
#[derive(Debug, Clone)]
pub enum NoTransLoad {
    /// A sky or water for the frame at the time cursor.
    Frame(SettingsDoc),
    /// A day whose track is to be chosen ("Load Track From").
    Track(DayDoc),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Confirm {
    Close,
    Import,
    Clear,
}

/// A key frame dragged on the timeline: (index, copy with Shift, position).
#[derive(Debug, Clone, Copy)]
struct Drag {
    index: usize,
    copy: bool,
    pos: f32,
}

struct TrackUndo {
    track: usize,
    frames: Vec<(f32, aurora_llsd::Llsd)>,
    pos: f32,
}

#[derive(Default)]
pub struct DayEditorUi {
    pub open: bool,
    pub doc: Option<DayDoc>,
    pub item: Option<Uuid>,
    pub rights: Rights,
    pub dirty: bool,
    pending_tool: Option<SkyTool>,
    planner: planner::Planner,
    undo: Vec<TrackUndo>,
    compare: usize,
    curve_cache: Option<(usize, Vec<timeline::Sample>)>,
    frame_drag_edit: bool,
    pub loading: Option<Uuid>,
    pub saving: Option<Uuid>,
    pub key_saving: Option<Uuid>,
    key_prompt: Option<key_actions::Prompt>,
    opening: Option<DayCycle>,
    pub message: Option<(String, bool)>,
    /// LLSettingsDay::TRACK_*: 0 water, 1 ground, 2..=4 skies.
    pub track: usize,
    /// The time cursor (0..1).
    pub pos: f32,
    /// The last sky track chosen (the water keeps the sky shown).
    sky_track: usize,
    /// The selected key frame of the track (selectFrame).
    pub selected: Option<usize>,
    playing: Option<(Instant, f32)>,
    drag: Option<Drag>,
    /// The panels editing the selected frame, and which frame they hold.
    frame: EnvEditorUi,
    frame_key: Option<(usize, usize)>,
    /// The day as rendered, rebuilt when the document changes.
    rendered: Option<DayCycle>,
    /// A day loaded by "Load Track From", waiting for its track to be chosen.
    pub track_source: Option<DayDoc>,
    /// Day length (s) for the time labels (parcel and region contexts).
    pub day_length: Option<f64>,
    /// Where the day comes from and goes back to.
    pub context: DayContext,
    /// The day as opened in a parcel or region context: committed only when
    /// changed (onEditCommitted compares the hashes).
    pub committed: Option<aurora_llsd::Llsd>,
    /// The parcel's or region's day length and offset (s, -1 unknown).
    pub timing: (i32, i32),
    /// The parcel's day as About Land last showed it (None: it had none),
    /// to follow its changes (updateEditFloater).
    pub followed: Option<std::sync::Arc<aurora_llsd::Llsd>>,
    /// The parcel can no longer take the edited day: the commit is off
    /// (mCommitSignal disconnected), the changes kept.
    pub commit_lost: bool,
    /// Loaded settings waiting for "make the day no-transfer?".
    pub no_trans_ask: Option<NoTransLoad>,
    /// Its "Do not show again" box, and the request to stop asking (the
    /// app clears the setting).
    no_trans_dont_ask: bool,
    pub stop_asking_no_trans: bool,
    /// The sun and moon beacons (kept by the app).
    pub beacons: [bool; 2],
    /// The region's sky altitudes for the track names (parcel and region
    /// contexts with the extended environment).
    pub altitudes: Option<[f32; 4]>,
    /// The region has the extended environment: skies 2 to 4 can be edited.
    pub extended: bool,
    /// Waiting for Firestorm's default day (setEditDefaultDayCycle).
    pub wait_default: bool,
    confirm: Option<Confirm>,
    save_as: Option<String>,
    name: String,
    pub wanted_images: HashSet<Uuid>,
    /// Demo: an item to open once its folder has loaded.
    pub wait_item: Option<Uuid>,
}

/// An altitude as onOpen writes it into "Sky [ALT]" (a float streamed
/// with "m").
fn altitude_text(alt: f32) -> String {
    if alt.fract() == 0.0 {
        format!("{alt:.0}m")
    } else {
        format!("{alt}m")
    }
}

/// The track buttons' labels: skies 2 to 4 by their altitude when known.
pub fn track_label(t: usize, altitudes: Option<&[f32; 4]>) -> String {
    match (t, altitudes) {
        (TRACK_WATER, _) => aurora_i18n::tr!("common-water").to_owned(),
        (TRACK_GROUND, _) => aurora_i18n::tr!("ui-day-editor-ground").to_owned(),
        (n, Some(a)) => aurora_i18n::tr!("ui-day-editor-sky-n", n = altitude_text(a[n - 1])),
        (n, None) => aurora_i18n::tr!("ui-day-editor-sky-n", n = format!("{n}")),
    }
}

impl DayEditorUi {
    pub fn start(&mut self, mut doc: DayDoc, item: Option<Uuid>, rights: Rights) {
        doc.ensure_defaults();
        self.open = true;
        self.name = doc.name().to_owned();
        self.opening = Some(doc.day());
        self.key_prompt = None;
        self.key_saving = None;
        self.planner = planner::Planner::default();
        self.curve_cache = None;
        self.doc = Some(doc);
        self.item = item;
        self.rights = rights;
        self.dirty = false;
        self.pending_tool = None;
        self.undo.clear();
        self.loading = None;
        self.track = TRACK_GROUND;
        self.sky_track = TRACK_GROUND;
        self.pos = 0.0;
        self.playing = None;
        self.drag = None;
        self.frame_key = None;
        self.rendered = self.opening.clone();
        self.track_source = None;
        self.confirm = None;
        self.save_as = None;
        self.wait_default = false;
        self.select_at_cursor();
    }

    pub fn waiting_for_default(&self) -> bool {
        self.wait_default
    }

    pub fn start_loading(&mut self, item: Uuid) {
        self.key_prompt = None;
        self.key_saving = None;
        self.planner = planner::Planner::default();
        self.pending_tool = None;
        self.undo.clear();
        self.open = true;
        self.loading = Some(item);
        self.message = None;
    }

    /// Open on a day that is not an item (a parcel's or region's day, the
    /// default day), in `context`; `timing` is the environment's day length
    /// and offset (s, -1 when unknown) the commit sends back, the length
    /// also naming the times of the timeline (KEY_DAY_LENGTH, four hours
    /// when unknown).
    pub fn start_in(&mut self, doc: DayDoc, context: DayContext, timing: (i32, i32)) {
        let rights = Rights::from_flags(doc.flags());
        self.start(doc, None, rights);
        self.context = context;
        self.timing = timing;
        let (day_length, committed) = match context {
            DayContext::Inventory => (None, None),
            _ => (
                Some(if timing.0 > 0 { timing.0 as f64 } else { 4.0 * 3600.0 }),
                self.doc.as_ref().map(DayDoc::to_llsd),
            ),
        };
        self.day_length = day_length;
        self.committed = committed;
    }

    /// "Save As" confirmed by the app: the name prompt.
    pub fn ask_save_as(&mut self) {
        self.save_as = Some(crate::text_validation::generated_name(&self.name, 63));
    }

    /// Import over the current day (loadSettingFromFile: no item, the
    /// ground track selected, unsaved).
    pub fn imported(&mut self, doc: DayDoc) {
        // the context, day length and committed day stay
        let rights = Rights::of_source(Some(doc.source_flags()));
        self.start(doc, None, rights);
        self.dirty = true;
    }

    /// The label of the commit action in a parcel or region context.
    fn commit_label(&self) -> Option<&'static str> {
        match self.context {
            DayContext::Inventory => None,
            DayContext::Parcel(_) => Some(aurora_i18n::tr!("ui-env-editor-apply-parcel")),
            DayContext::Region => Some(aurora_i18n::tr!("ui-env-editor-apply-region")),
        }
    }

    pub fn close(&mut self) {
        *self = DayEditorUi::default();
    }

    /// The day as rendered (cached).
    pub fn rendered(&mut self) -> Option<&DayCycle> {
        if self.rendered.is_none() {
            self.planner.invalidate();
            self.curve_cache = None;
            self.rendered = self.doc.as_ref().map(DayDoc::day);
        }
        self.rendered.as_ref()
    }

    /// What the world shows: the day at the time cursor.
    pub fn shown(&mut self) -> Option<(SkyFrame, WaterFrame)> {
        let (pos, sky_track) = (self.pos, self.sky_track);
        self.rendered()?;
        self.ensure_orbit();
        let (doc, day) = (self.doc.as_ref()?, self.rendered.as_ref()?);
        let (mut sky, water) = doc.frames_at(day, pos, sky_track);
        if self.frame_key == self.selected.map(|index| (self.track, index))
            && self.selected.is_some()
            && self.playing.is_none()
            && self.frame.choosing_sky_image()
            && let Some(frame) = &self.frame.doc
        {
            sky = frame.sky();
        }
        if let Some(fit) = self.orbit_plot() {
            let [sun, moon] = fit.rotations(pos);
            sky.sun_rotation = sun;
            sky.moon_rotation = moon;
        }
        Some((sky, water))
    }

    /// The editor follows a save (onInventoryCreated / Updated).
    pub fn saved(&mut self, item: Uuid, name: &str, rights: Rights) {
        if let Some(doc) = &mut self.doc {
            doc.set_name(name);
        }
        self.name = name.to_owned();
        self.item = Some(item);
        self.rights = rights;
        self.dirty = false;
        self.message = Some((aurora_i18n::tr!("ui-env-editor-saved").into(), false));
    }

    fn changed(&mut self, out: &mut Vec<DayAction>) {
        self.dirty = true;
        self.rendered = None;
        self.message = None;
        if !out.contains(&DayAction::Changed) {
            out.push(DayAction::Changed);
        }
    }

    /// selectFrame(pos, DEFAULT_FRAME_SLOP_FACTOR): the frame at the cursor.
    fn select_at_cursor(&mut self) {
        self.selected = self.doc.as_ref().and_then(|d| d.near(self.track, self.pos, day::FRAME_SLOP));
        if let (Some(i), Some(d)) = (self.selected, &self.doc) {
            self.pos = d.tracks[self.track][i].0;
        }
    }

    pub fn select_track(&mut self, t: usize) {
        if self.track != t.min(TRACKS - 1) {
            self.planner.invalidate();
            self.planner.proposed = false;
            self.curve_cache = None;
            if t == TRACK_WATER {
                self.planner.open = false;
            }
        }
        self.track = t.min(TRACKS - 1);
        if self.track != TRACK_WATER {
            self.sky_track = self.track;
        }
        self.select_at_cursor();
    }

    pub fn set_pos(&mut self, pos: f32) {
        self.pos = pos.clamp(0.0, 1.0);
        self.selected = self
            .doc
            .as_ref()
            .and_then(|d| d.tracks[self.track].iter().position(|(t, _)| (*t - self.pos).abs() < 1e-6));
    }

    fn snapshot_track(&self) -> Option<TrackUndo> {
        Some(TrackUndo {
            track: self.track,
            pos: self.pos,
            frames: self.doc.as_ref()?.tracks[self.track].clone(),
        })
    }

    fn push_undo(&mut self, entry: TrackUndo) {
        if self.undo.len() >= 24 {
            self.undo.remove(0);
        }
        self.undo.push(entry);
    }

    fn remember_track(&mut self) {
        if let Some(entry) = self.snapshot_track() {
            self.push_undo(entry);
        }
    }

    fn undo_track(&mut self, out: &mut Vec<DayAction>) {
        if !self.rights.modify {
            return;
        }
        let (Some(entry), Some(doc)) = (self.undo.pop(), &mut self.doc) else {
            return;
        };
        doc.tracks[entry.track] = entry.frames;
        self.track = entry.track;
        if self.track != TRACK_WATER {
            self.sky_track = self.track;
        }
        self.playing = None;
        self.frame_key = None;
        self.set_pos(entry.pos);
        self.changed(out);
    }

    pub fn replace_selected_sky(&mut self, frame: &SettingsDoc) -> bool {
        let Some(i) = self.selected else { return false };
        if !self.rights.modify
            || self.playing.is_some()
            || self.track == TRACK_WATER
            || frame.kind() != SettingsKind::Sky
            || !self.doc.as_ref().is_some_and(|d| i < d.tracks[self.track].len())
        {
            return false;
        }
        self.remember_track();
        self.doc.as_mut().unwrap().set_frame(self.track, i, frame);
        self.frame_key = None;
        self.rendered = None;
        self.dirty = true;
        true
    }

    /// A sky or water loaded for "Load [frame]".
    pub fn put_loaded_frame(&mut self, frame: &SettingsDoc, out: &mut Vec<DayAction>) {
        let (track, pos) = (self.track, self.pos);
        let undo = self.snapshot_track();
        let Some(doc) = &mut self.doc else { return };
        if doc.put_frame(track, pos, frame).is_none() {
            self.message = Some((aurora_i18n::tr!("ui-day-editor-frame-full").into(), true));
            return;
        }
        if let Some(undo) = undo {
            self.push_undo(undo);
        }
        self.frame_key = None;
        self.select_at_cursor();
        self.changed(out);
    }

    /// Demo and tests: the cursor on a frame, edited by `edit`.
    pub fn edit_selected_sky(&mut self, edit: impl FnOnce(&mut SkyFrame)) -> bool {
        let (Some(i), Some(doc)) = (self.selected, self.doc.as_mut()) else {
            return false;
        };
        let Some(mut f) = doc.frame_doc(self.track, i) else { return false };
        let before = f.sky();
        let mut after = before;
        edit(&mut after);
        if !f.edit_sky(&before, &after) {
            return false;
        }
        doc.set_frame(self.track, i, &f);
        self.frame_key = None;
        self.dirty = true;
        self.rendered = None;
        true
    }

    pub fn add_frame_at_cursor(&mut self) -> bool {
        let (track, pos, sky) = (self.track, self.pos, self.sky_track);
        let undo = self.snapshot_track();
        let Some(doc) = &mut self.doc else { return false };
        let added = doc.add_frame(track, pos, sky).is_some();
        if added {
            if let Some(undo) = undo {
                self.push_undo(undo);
            }
            self.dirty = true;
            self.rendered = None;
            self.select_at_cursor();
        }
        added
    }

    /// SettingsMakeNoTrans answered "Yes" (or not asked): the day becomes
    /// no-transfer and takes the loaded settings.
    pub fn accept_no_trans(&mut self, load: NoTransLoad, out: &mut Vec<DayAction>) {
        self.rights.transfer = false;
        if let Some(doc) = &mut self.doc {
            doc.set_flags(doc.flags() | env_edit::FLAG_NOTRANS);
        }
        self.dirty = true;
        match load {
            NoTransLoad::Frame(frame) => self.put_loaded_frame(&frame, out),
            NoTransLoad::Track(day) => self.track_source = Some(day),
        }
    }

    /// "Clone Track From": track `from` of this day into `to`.
    pub fn copy_track(&mut self, from: usize, to: usize) -> bool {
        let Some(doc) = &mut self.doc else { return false };
        let undo = TrackUndo {
            track: to,
            pos: self.pos,
            frames: doc.tracks[to].clone(),
        };
        let src = doc.clone();
        if doc.clone_track(&src, from, to).is_err() {
            return false;
        }
        self.push_undo(undo);
        self.frame_key = None;
        self.dirty = true;
        self.rendered = None;
        self.select_at_cursor();
        true
    }

    pub fn start_play(&mut self) {
        self.playing = Some((Instant::now(), self.pos));
        self.drag = None;
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        p: &Palette,
        inv: &Inventory,
        images: &HashMap<Uuid, egui::TextureHandle>,
        access: EditorAccess,
        enhanced_lighting: bool,
    ) -> Vec<DayAction> {
        let mut out = Vec::new();
        if !self.open {
            return out;
        }
        self.frame.set_preview_lighting(enhanced_lighting);
        // Play: a whole day in DAY_CYCLE_PLAY_TIME_SECONDS (onIdlePlay)
        if let Some((start, from)) = self.playing {
            self.pos = (from + start.elapsed().as_secs_f32() / day::PLAY_SECONDS).fract();
            self.selected = None;
            if !out.contains(&DayAction::Changed) {
                out.push(DayAction::Changed);
            }
            ctx.request_repaint();
        }
        let screen = ctx.content_rect();
        let size = Vec2::new(820.0, 780.0);
        let mut open = true;
        let mut floater = Floater::new(WINDOW, aurora_i18n::tr!("ui-day-editor-title"), screen.center() - size * 0.5, size);
        floater.min_size = Vec2::new(600.0, 600.0);
        floater.help(aurora_i18n::tr!("ui-day-editor-help")).show(ctx, p, &mut open, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(6.0, 5.0);
            if self.doc.is_none() || self.loading.is_some() {
                ui.add_space(30.0);
                ui.vertical_centered(|ui| self.reference_button(ui, p, &mut out));
                ui.vertical_centered(|ui| match &self.message {
                    Some((text, true)) => ui.label(RichText::new(text).color(p.danger)),
                    _ => ui.label(RichText::new(aurora_i18n::tr!("ui-env-editor-loading")).color(p.muted)),
                });
                return;
            }
            self.name_row(ui, p, &mut out);
            ui.horizontal_wrapped(|ui| {
                if let Some(enhanced) = super::env_editor::lighting_switch(ui, p, enhanced_lighting) {
                    out.push(DayAction::PreviewLighting(enhanced));
                }
                self.reference_button(ui, p, &mut out);
            });
            ui.add_space(4.0);
            let (mut body, foot) = widgets::above_footer(ui);
            let rest = body.available_rect_before_wrap();
            let rail_width = (rest.width() * 0.18).clamp(103., 146.);
            let rail_rect = egui::Rect::from_min_max(rest.min, egui::pos2(rest.left() + rail_width, rest.bottom()));
            let mut rail = body.new_child(egui::UiBuilder::new().id_salt("day_track_rail").max_rect(rail_rect));
            rail.set_clip_rect(rail_rect.intersect(body.clip_rect()));
            self.tracks_row(&mut rail, p, &mut out);
            let content = egui::Rect::from_min_max(egui::pos2(rail_rect.right() + 10., rest.top()), rest.max);
            body.painter()
                .line_segment([rail_rect.right_top(), rail_rect.right_bottom()], (1., p.raised));
            let mut panels = body.new_child(egui::UiBuilder::new().id_salt("day_inspector").max_rect(content));
            panels.set_clip_rect(content.intersect(body.clip_rect()));
            if self.track != TRACK_WATER {
                self.orbit_mode_bar(&mut panels, p, &mut out);
            }
            self.ensure_orbit();
            self.timeline(&mut panels, p, &mut out);
            if self.planner.open && self.track != TRACK_WATER {
                egui::ScrollArea::vertical()
                    .id_salt("day-orbit-panel")
                    .auto_shrink([false, false])
                    .show(&mut panels, |ui| {
                        self.planner_controls(ui, p, &mut out);
                    });
            } else {
                self.track_row(&mut panels, p, inv, &mut out);
                self.frame_row(&mut panels, p, inv, &mut out);
                self.transition(&mut panels, p, &mut out);
                widgets::divider(&mut panels, p);
                let height = panels.available_height().max(42.);
                self.frame_panels(&mut panels, p, images, height, &mut out);
            }
            foot.show(ui, |ui| {
                widgets::divider(ui, p);
                self.footer(ui, p, access, &mut out);
            });
        });
        if !open {
            if self.dirty {
                self.confirm = Some(Confirm::Close);
            } else {
                self.close();
                out.push(DayAction::Closed);
            }
        }
        self.tool_dialog(ctx, p, &mut out);
        self.key_dialog(ctx, p, &mut out);
        self.dialogs(ctx, p, &mut out);
        out
    }

    fn reference_button(&mut self, ui: &mut egui::Ui, p: &Palette, out: &mut Vec<DayAction>) {
        // A new inventory day only, including while the stock default asset is
        // loading. This sample never replaces an item, a land edit or unsaved work.
        if self.context != DayContext::Inventory || self.item.is_some() || self.loading.is_some() || self.saving.is_some() || self.dirty {
            return;
        }
        if widgets::action_button(
            ui,
            p,
            "sunset-2-filled",
            aurora_i18n::tr!("ui-day-editor-start-equinox"),
            ActionKind::Flat,
            Vec2::new(0.0, 24.0),
        )
        .clicked()
        {
            self.imported(DayDoc::temperate_equinox());
            self.message = None;
            self.set_pos(0.75);
            out.push(DayAction::Changed);
        }
    }

    fn name_row(&mut self, ui: &mut egui::Ui, p: &Palette, out: &mut Vec<DayAction>) {
        ui.horizontal(|ui| {
            ui.label(RichText::new(aurora_i18n::tr!("ui-day-editor-name")).size(12.0).color(p.ink));
            // refresh: renaming needs modify rights and an item
            let enabled = self.rights.modify && self.rights.save && self.item.is_some();
            let r =
                crate::ui::widgets::restricted_text_field(ui, enabled, &mut self.name, crate::ui::widgets::TextPolicy::Ascii, |b, _| {
                    egui::TextEdit::singleline(b).desired_width(320.0).char_limit(63)
                });
            if r.changed()
                && let Some(doc) = &mut self.doc
            {
                // onNameKeystroke
                doc.set_name(&self.name);
                self.dirty = true;
            }
            // btn_import (mImportButton->setEnabled(mCanMod))
            if widgets::action_button_if(
                ui,
                p,
                "folder-open-filled",
                aurora_i18n::tr!("ui-env-editor-import"),
                ActionKind::Flat,
                Vec2::new(0.0, 24.0),
                self.rights.modify,
            )
            .on_hover_text(aurora_i18n::tr!("ui-eep-import-day"))
            .clicked()
            {
                if self.dirty {
                    self.confirm = Some(Confirm::Import);
                } else {
                    out.push(DayAction::Import);
                }
            }
        });
    }

    fn tracks_row(&mut self, ui: &mut egui::Ui, p: &Palette, out: &mut Vec<DayAction>) {
        ui.strong(aurora_i18n::tr!("ui-eep-day-layers"));
        let can_upper = self.extended || self.context == DayContext::Inventory;
        if !can_upper && self.track > TRACK_GROUND {
            self.select_track(TRACK_GROUND);
            out.push(DayAction::Changed);
        }
        for t in (0..TRACKS).rev() {
            let n = self.doc.as_ref().map_or(0, |d| d.tracks[t].len());
            let label = track_label(t, self.altitudes.as_ref());
            let (icon, tint) = match t {
                0 => ("droplet-filled", p.teal),
                1 => ("sunset-2-filled", p.amber),
                _ => ("cloud-filled", p.indigo_light),
            };
            if ui
                .add_enabled_ui(self.playing.is_none() && (t <= TRACK_GROUND || can_upper), |ui| {
                    widgets::rail_row(ui, p, icon, tint, &label, Some(n), t == self.track, 0)
                })
                .inner
                .on_hover_text(if t > 1 && n == 0 {
                    aurora_i18n::tr!("ui-eep-day-inherits").to_string()
                } else {
                    label
                })
                .clicked()
            {
                self.select_track(t);
                out.push(DayAction::Changed);
            }
        }
    }

    fn track_row(&mut self, ui: &mut egui::Ui, p: &Palette, inv: &Inventory, out: &mut Vec<DayAction>) {
        let size = Vec2::new(0.0, 24.0);
        let can = self.rights.modify && self.playing.is_none();
        let (can_clone, can_clear) = self
            .doc
            .as_ref()
            .map_or((false, false), |d| (d.can_clone(self.track), d.can_clear(self.track)));
        ui.horizontal_wrapped(|ui| {
            let tools = widgets::action_button_if(
                ui,
                p,
                "adjustments-filled",
                aurora_i18n::tr!("ui-eep-day-tools"),
                ActionKind::Flat,
                size,
                can,
            );
            super::menu::dropdown(&tools, p, egui::PopupCloseBehavior::CloseOnClickOutside, |ui| {
                let sky = self.track != TRACK_WATER;
                let count = self.doc.as_ref().map_or(0, |d| d.tracks[self.track].len());
                if sky {
                    for duplicate in [false, true] {
                        let label = if duplicate {
                            aurora_i18n::tr!("ui-eep-key-duplicate")
                        } else {
                            aurora_i18n::tr!("ui-eep-key-move")
                        };
                        if super::menu::item_if(
                            ui,
                            p,
                            if duplicate { "copy-filled" } else { "clock" },
                            label,
                            self.can_retime(duplicate),
                        ) {
                            self.ask_key_time(duplicate);
                            ui.close();
                        }
                    }
                    widgets::divider(ui, p);
                }
                for tool in [SkyTool::Equinox, SkyTool::Stars, SkyTool::Fill] {
                    if sky
                        && super::menu::item_if(
                            ui,
                            p,
                            "sun-filled",
                            timeline::tool_label(tool),
                            count > 0 && (tool != SkyTool::Fill || count < day::MAX_FRAMES),
                        )
                    {
                        self.pending_tool = Some(tool);
                        ui.close();
                    }
                }
                if sky {
                    widgets::divider(ui, p);
                }
                if can_clone {
                    ui.label(aurora_i18n::tr!("ui-day-editor-clone-track"));
                    for t in TRACK_GROUND..TRACKS {
                        let filled = self.doc.as_ref().is_some_and(|d| !d.tracks[t].is_empty());
                        if t != self.track
                            && filled
                            && super::menu::item(ui, p, "copy-filled", &track_label(t, self.altitudes.as_ref()))
                            && self.copy_track(t, self.track)
                        {
                            self.changed(out);
                            ui.close();
                        }
                    }
                }
                if super::menu::item_if(ui, p, "trash-filled", aurora_i18n::tr!("ui-day-editor-clear-track"), can_clear) {
                    self.confirm = Some(Confirm::Clear);
                    ui.close();
                }
            });
            let load = widgets::action_button_if(
                ui,
                p,
                "briefcase-filled",
                aurora_i18n::tr!("ui-day-editor-load-track"),
                ActionKind::Flat,
                size,
                can,
            );
            super::menu::dropdown(&load, p, egui::PopupCloseBehavior::CloseOnClickOutside, |ui| {
                // the switch stays open in the menu; a name closes it
                super::environment::order_menu_row(ui, p);
                let ranks = super::environment::list_ranks(ui.ctx(), inv);
                let items = SettingsCatalog::items_of(inv, SettingsKind::Day, |id| ranks.rank(id));
                if items.is_empty() {
                    ui.label(RichText::new(aurora_i18n::tr!("ui-day-editor-no-days")).size(12.0).color(p.muted));
                }
                egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    for (id, name) in items {
                        if super::menu::item(ui, p, "sunset-2-filled", &name) {
                            out.push(DayAction::LoadTrack(id));
                        }
                    }
                });
            });
            if widgets::icon_button(
                ui,
                p,
                "arrow-back-up",
                aurora_i18n::tr!("ui-eep-day-undo"),
                can && !self.undo.is_empty(),
            ) {
                self.undo_track(out);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // skip forward, play / pause, skip back (track_progress_lp)
                let step = |s: &mut Self, forward: bool, out: &mut Vec<DayAction>| {
                    s.playing = None;
                    if let Some(to) = s.doc.as_ref().and_then(|d| d.step(s.track, s.pos, forward)) {
                        s.pos = to;
                        s.select_at_cursor();
                        out.push(DayAction::Changed);
                    }
                };
                if widgets::icon_button(ui, p, "caret-right-filled", aurora_i18n::tr!("ui-day-editor-forward"), true) {
                    step(self, true, out);
                }
                if self.playing.is_some() {
                    if widgets::icon_button(ui, p, "player-pause-filled", aurora_i18n::tr!("ui-day-editor-pause"), true) {
                        self.playing = None;
                        self.select_at_cursor();
                    }
                } else if widgets::icon_button(ui, p, "player-play-filled", aurora_i18n::tr!("ui-day-editor-play"), true) {
                    self.start_play();
                }
                if widgets::icon_button(ui, p, "caret-left-filled", aurora_i18n::tr!("ui-day-editor-back"), true) {
                    step(self, false, out);
                }
            });
        });
    }

    fn frame_row(&mut self, ui: &mut egui::Ui, p: &Palette, inv: &Inventory, out: &mut Vec<DayAction>) {
        let size = Vec2::new(0.0, 24.0);
        let can = self.rights.modify && self.playing.is_none();
        let water = self.track == TRACK_WATER;
        let (add, load, delete) = if water {
            (
                aurora_i18n::tr!("ui-day-editor-add-water"),
                aurora_i18n::tr!("ui-day-editor-load-water"),
                aurora_i18n::tr!("ui-day-editor-delete-water"),
            )
        } else {
            (
                aurora_i18n::tr!("ui-day-editor-add-sky"),
                aurora_i18n::tr!("ui-day-editor-load-sky"),
                aurora_i18n::tr!("ui-day-editor-delete-sky"),
            )
        };
        let can_add = self.selected.is_none() && self.doc.as_ref().is_some_and(|d| d.can_add(self.track, self.pos));
        let can_remove = self.selected.is_some() && self.doc.as_ref().is_some_and(|d| d.can_remove(self.track));
        ui.horizontal(|ui| {
            if widgets::action_button_if(ui, p, "circle-plus-filled", add, ActionKind::Flat, size, can && can_add).clicked()
                && self.add_frame_at_cursor()
            {
                self.frame_key = None;
                self.changed(out);
            }
            let l = widgets::action_button_if(ui, p, "briefcase-filled", load, ActionKind::Flat, size, can);
            super::menu::dropdown(&l, p, egui::PopupCloseBehavior::CloseOnClickOutside, |ui| {
                let kind = if water { SettingsKind::Water } else { SettingsKind::Sky };
                // the switch stays open in the menu; a name closes it
                super::environment::order_menu_row(ui, p);
                let ranks = super::environment::list_ranks(ui.ctx(), inv);
                let items = SettingsCatalog::items_of(inv, kind, |id| ranks.rank(id));
                if items.is_empty() {
                    ui.label(RichText::new(aurora_i18n::tr!("ui-env-editor-no-items")).size(12.0).color(p.muted));
                }
                egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    for (id, name) in items {
                        let icon = if water { "droplet-filled" } else { "sun-filled" };
                        if super::menu::item(ui, p, icon, &name) {
                            out.push(DayAction::LoadFrame(id));
                        }
                    }
                });
            });
            if widgets::action_button_if(ui, p, "circle-x-filled", delete, ActionKind::Flat, size, can && can_remove).clicked()
                && let Some(i) = self.selected
            {
                self.remember_track();
                self.doc.as_mut().unwrap().remove_frame(self.track, i);
                self.frame_key = None;
                self.select_at_cursor();
                self.changed(out);
            }
        });
    }

    /// frame_edit_controls: the selected frame in the sky tabs or the water
    /// panel, else "Select a key frame…" (icn_lock_edit).
    fn frame_panels(
        &mut self,
        ui: &mut egui::Ui,
        p: &Palette,
        images: &HashMap<Uuid, egui::TextureHandle>,
        height: f32,
        out: &mut Vec<DayAction>,
    ) {
        let key = self.selected.filter(|_| self.playing.is_none()).map(|i| (self.track, i));
        let Some((track, index)) = key else {
            self.frame_key = None;
            if self.track != TRACK_WATER
                && let Some((sky, _)) = self.shown()
            {
                self.frame.sampled_sky_panels(ui, p, images, height, &sky);
                self.wanted_images.extend(self.frame.wanted_images.drain());
            } else {
                ui.label(RichText::new(aurora_i18n::tr!("ui-day-editor-select-frame")).color(p.muted));
            }
            return;
        };
        if self.frame_key != Some((track, index)) {
            let Some(doc) = self.doc.as_ref().and_then(|d| d.frame_doc(track, index)) else {
                return;
            };
            let tab = self.frame.tab_index();
            self.frame.start(doc, None, self.rights);
            if track != TRACK_WATER
                && let Some(opening) = self.opening.as_ref()
            {
                let layer = (0..track).rev().find(|&t| !opening.sky_tracks[t].is_empty()).unwrap_or(0);
                let baseline = opening.sky_tracks[layer]
                    .iter()
                    .find(|(time, _)| *time == self.pos)
                    .map_or_else(|| opening.sky_at(self.pos, layer), |(_, frame)| *frame);
                self.frame.set_reset_reference(baseline);
            }
            self.frame.set_tab(tab);
            self.frame_key = Some((track, index));
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            self.frame_drag_edit = false;
        }
        self.frame.beacons = self.beacons;
        let changed = self.frame.panels(ui, p, images, height);
        self.beacons = self.frame.beacons;
        if changed {
            // A drag across a slider is one undo step, even over many GUI frames.
            if !ui.input(|i| i.pointer.primary_down()) || !self.frame_drag_edit {
                self.remember_track();
            }
            self.frame_drag_edit = ui.input(|i| i.pointer.primary_down());
            if let (Some(f), Some(doc)) = (self.frame.key_without_image_preview(), self.doc.as_mut()) {
                doc.set_frame(track, index, &f);
            }
            self.changed(out);
        }
        self.wanted_images.extend(self.frame.wanted_images.drain());
    }

    /// The texture picker of the frame panels.
    pub fn show_picker(
        &mut self,
        ctx: &egui::Context,
        p: &Palette,
        world: &mut World,
        images: &HashMap<Uuid, egui::TextureHandle>,
    ) -> bool {
        let Some((track, index)) = self.frame_key else {
            return false;
        };
        let was_previewing = self.frame.choosing_sky_image();
        let changed = self.frame.show_picker(ctx, p, world, images);
        if self.frame.choosing_sky_image() {
            // The viewport follows successive previews; the authored day owns
            // its original texture until the picker closes with a selection.
            return changed;
        }
        if !changed && !was_previewing {
            return false;
        }
        if was_previewing && self.doc.as_ref().and_then(|d| d.frame_doc(track, index)).as_ref() == self.frame.doc.as_ref() {
            // Cancel or reselecting the original only restores the viewport.
            return true;
        }
        self.remember_track();
        if let (Some(f), Some(doc)) = (self.frame.doc.as_ref(), self.doc.as_mut()) {
            doc.set_frame(track, index, f);
        }
        self.dirty = true;
        self.rendered = None;
        true
    }

    fn footer(&mut self, ui: &mut egui::Ui, p: &Palette, access: EditorAccess, out: &mut Vec<DayAction>) {
        let can_inventory = access.inventory;
        let commit = self.commit_label();
        ui.horizontal(|ui| {
            if let Some((text, error)) = &self.message {
                ui.label(RichText::new(text).size(11.5).color(if *error { p.danger } else { p.muted }));
            } else if self.saving.is_some() || self.key_saving.is_some() {
                ui.label(RichText::new(aurora_i18n::tr!("ui-env-editor-saving")).size(11.5).color(p.muted));
            } else if !can_inventory {
                ui.label(
                    RichText::new(aurora_i18n::tr!("ui-env-editor-no-inventory"))
                        .size(11.5)
                        .color(p.muted),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let size = Vec2::new(0.0, 26.0);
                if widgets::action_button(ui, p, "x", aurora_i18n::tr!("common-cancel"), ActionKind::Flat, size).clicked() {
                    if self.dirty {
                        self.confirm = Some(Confirm::Close);
                    } else {
                        self.close();
                        out.push(DayAction::Closed);
                        return;
                    }
                }
                if self.planner.open && self.planner.proposed {
                    ui.weak(aurora_i18n::tr!("ui-orbit-apply-first"));
                    return;
                }
                let idle = self.saving.is_none();
                let save = idle && can_inventory && self.rights.modify && self.rights.save && self.item.is_some();
                let save_as = idle && can_inventory && self.rights.copy && self.rights.save;
                let more = widgets::action_button(ui, p, "caret-down-filled", "", ActionKind::Flat, Vec2::new(26.0, 26.0))
                    .on_hover_text(aurora_i18n::tr!("ui-env-editor-more"));
                // refresh: the commit entry in the parcel and region contexts,
                // Apply To Parcel / Region in the inventory one; Save and
                // Save As only where the region keeps settings
                let can_commit = !self.commit_lost;
                let commit_icon = if self.context == DayContext::Region {
                    "world-filled"
                } else {
                    "map-pin-filled"
                };
                super::menu::dropdown(&more, p, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                    if let Some(label) = commit
                        && super::menu::item_if(ui, p, commit_icon, label, can_commit)
                    {
                        out.push(DayAction::Commit);
                    }
                    if can_inventory {
                        if super::menu::item_if(ui, p, "device-floppy-filled", aurora_i18n::tr!("common-save"), save) {
                            out.push(DayAction::Save);
                        }
                        if super::menu::item_if(
                            ui,
                            p,
                            "sun-filled",
                            aurora_i18n::tr!("ui-eep-key-save-as"),
                            idle && self.key_saving.is_none() && self.extractable_key().is_some(),
                        ) {
                            self.ask_key_name();
                        }
                        if super::menu::item_if(ui, p, "copy-filled", aurora_i18n::tr!("common-save-as"), save_as) {
                            out.push(DayAction::SaveAsAsk);
                        }
                    }
                    let sky_key = self.track != TRACK_WATER && self.selected.is_some() && self.playing.is_none();
                    if super::menu::item_if(
                        ui,
                        p,
                        "file-export",
                        aurora_i18n::tr!("ui-eep-export-day"),
                        idle && self.rights == Rights::FREE,
                    ) {
                        out.push(DayAction::ExportDay);
                    }
                    if super::menu::item_if(
                        ui,
                        p,
                        "file-export",
                        aurora_i18n::tr!("ui-eep-export-key"),
                        idle && sky_key && self.rights == Rights::FREE,
                    ) {
                        out.push(DayAction::ExportKeySky);
                    }
                    if super::menu::item_if(
                        ui,
                        p,
                        "file-import",
                        aurora_i18n::tr!("ui-eep-import-key"),
                        idle && sky_key && self.rights.modify,
                    ) {
                        out.push(DayAction::ImportKeySky);
                    }
                    super::menu::separator(ui, p);
                    if super::menu::item(ui, p, "user-filled", aurora_i18n::tr!("common-apply-to-myself-only")) {
                        out.push(DayAction::ApplyLocal);
                    }
                    if commit.is_none() {
                        if super::menu::item_if(
                            ui,
                            p,
                            "map-pin-filled",
                            aurora_i18n::tr!("ui-env-editor-apply-parcel"),
                            access.parcel,
                        ) {
                            out.push(DayAction::ApplyParcel);
                        }
                        if super::menu::item_if(ui, p, "world-filled", aurora_i18n::tr!("ui-env-editor-apply-region"), access.region) {
                            out.push(DayAction::ApplyRegion);
                        }
                    }
                });
                // the flyout's selected item: Save, or the commit
                let (icon, label, enabled, action) = match commit {
                    Some(label) => (commit_icon, label, idle && can_commit, DayAction::Commit),
                    None => ("device-floppy-filled", aurora_i18n::tr!("common-save"), save, DayAction::Save),
                };
                if widgets::action_button_if(ui, p, icon, label, ActionKind::Primary, size, enabled).clicked() {
                    out.push(action);
                }
            });
        });
    }

    fn dialogs(&mut self, ctx: &egui::Context, p: &Palette, out: &mut Vec<DayAction>) {
        if self.confirm.is_some() {
            let name = self.name.clone();
            let mut answer = None;
            let modal = widgets::Modal::new(egui::Id::unique("env_day_editor_confirm")).show(ctx, |ui| {
                ui.set_width(380.0);
                ui.label(
                    RichText::new(if self.confirm == Some(Confirm::Clear) {
                        aurora_i18n::tr!("ui-eep-day-clear-confirm", name = track_label(self.track, self.altitudes.as_ref()))
                    } else {
                        aurora_i18n::tr!("ui-env-editor-confirm-loss", name = name)
                    })
                    .size(13.0)
                    .color(p.ink),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let size = Vec2::new(0.0, 26.0);
                    if widgets::action_button(ui, p, "check", aurora_i18n::tr!("common-yes"), ActionKind::Danger, size).clicked() {
                        answer = Some(true);
                    }
                    if widgets::action_button(ui, p, "x", aurora_i18n::tr!("common-no"), ActionKind::Flat, size).clicked() {
                        answer = Some(false);
                    }
                });
            });
            if modal.should_close() && answer.is_none() {
                answer = Some(false);
            }
            match (answer, self.confirm) {
                (Some(true), Some(Confirm::Clear)) => {
                    self.confirm = None;
                    if self.rights.modify && self.doc.as_ref().is_some_and(|d| d.can_clear(self.track)) {
                        self.remember_track();
                        self.doc.as_mut().unwrap().clear_track(self.track);
                        self.frame_key = None;
                        self.select_at_cursor();
                        self.changed(out);
                    }
                }
                (Some(true), Some(Confirm::Import)) => {
                    self.confirm = None;
                    out.push(DayAction::Import);
                }
                (Some(true), _) => {
                    self.close();
                    out.push(DayAction::Closed);
                }
                (Some(false), _) => self.confirm = None,
                (None, _) => {}
            }
        }
        if let Some(mut name) = self.save_as.clone() {
            let mut close = false;
            let modal = widgets::Modal::new(egui::Id::unique("env_day_editor_save_as")).show(ctx, |ui| {
                ui.set_width(380.0);
                ui.label(RichText::new(aurora_i18n::tr!("common-save-as")).size(17.0).strong().color(p.ink));
                ui.add_space(6.0);
                ui.label(aurora_i18n::tr!("ui-env-editor-save-as-prompt"));
                ui.add_space(8.0);
                crate::ui::widgets::restricted_text_field(ui, true, &mut name, crate::ui::widgets::TextPolicy::Ascii, |b, _| {
                    egui::TextEdit::singleline(b).desired_width(f32::INFINITY).char_limit(63)
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let size = Vec2::new(0.0, 26.0);
                    let enter = widgets::enter_pressed(ui);
                    if widgets::action_button(ui, p, "check", aurora_i18n::tr!("common-ok"), ActionKind::Primary, size).clicked() || enter {
                        out.push(DayAction::SaveAs(env_edit::correct_item_name(&name)));
                        close = true;
                    }
                    if widgets::action_button(ui, p, "x", aurora_i18n::tr!("common-cancel"), ActionKind::Flat, size).clicked() {
                        close = true;
                    }
                });
            });
            self.save_as = if close || modal.should_close() { None } else { Some(name) };
        }
        // SettingsMakeNoTrans: the loaded settings make the day no-transfer
        if self.no_trans_ask.is_some() {
            let mut answer = None;
            let modal = widgets::Modal::new(egui::Id::unique("env_day_editor_no_trans")).show(ctx, |ui| {
                ui.set_width(400.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(aurora_i18n::tr!("ui-day-editor-make-no-trans"))
                            .size(13.0)
                            .color(p.ink),
                    )
                    .wrap(),
                );
                ui.add_space(8.0);
                // okcancelignore: the box saved once "Yes" is chosen
                widgets::checkbox(ui, p, &mut self.no_trans_dont_ask, aurora_i18n::tr!("ui-context-do-not-show-again"));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let size = Vec2::new(0.0, 26.0);
                    if widgets::action_button(ui, p, "check", aurora_i18n::tr!("common-yes"), ActionKind::Primary, size).clicked() {
                        answer = Some(true);
                    }
                    if widgets::action_button(ui, p, "x", aurora_i18n::tr!("common-no"), ActionKind::Flat, size).clicked() {
                        answer = Some(false);
                    }
                });
            });
            if modal.should_close() && answer.is_none() {
                answer = Some(false);
            }
            if let Some(yes) = answer
                && let Some(load) = self.no_trans_ask.take()
            {
                let dont_ask = std::mem::take(&mut self.no_trans_dont_ask);
                if yes {
                    self.stop_asking_no_trans |= dont_ask;
                    self.accept_no_trans(load, out);
                }
            }
        }
        // LLFloaterTrackPicker after "Load Track From": which track to copy
        if let Some(src) = self.track_source.clone() {
            let mut done = false;
            let modal = widgets::Modal::new(egui::Id::unique("env_day_editor_track_source")).show(ctx, |ui| {
                ui.set_width(340.0);
                ui.label(
                    RichText::new(aurora_i18n::tr!("ui-day-editor-choose-track"))
                        .size(15.0)
                        .strong()
                        .color(p.ink),
                );
                ui.add_space(8.0);
                for t in 0..TRACKS {
                    // the water track loads into the water only
                    let fits = (t == TRACK_WATER) == (self.track == TRACK_WATER);
                    let enabled = fits && !src.tracks[t].is_empty();
                    if widgets::action_button_if(
                        ui,
                        p,
                        "sun-filled",
                        &track_label(t, self.altitudes.as_ref()),
                        ActionKind::Flat,
                        Vec2::new(0.0, 24.0),
                        enabled,
                    )
                    .clicked()
                    {
                        let to = self.track;
                        let undo = self.snapshot_track();
                        if let Some(doc) = &mut self.doc {
                            match doc.clone_track(&src, t, to) {
                                Ok(()) => {
                                    if let Some(undo) = undo {
                                        self.push_undo(undo);
                                    }
                                    self.frame_key = None;
                                    self.select_at_cursor();
                                    self.changed(out);
                                }
                                Err(TrackError::Mismatch) => {
                                    self.message = Some((aurora_i18n::tr!("ui-day-editor-track-mismatch").into(), true));
                                }
                                Err(TrackError::Empty) => {
                                    self.message = Some((aurora_i18n::tr!("ui-day-editor-track-empty").into(), true));
                                }
                            }
                        }
                        done = true;
                    }
                }
                ui.add_space(6.0);
                if widgets::action_button(
                    ui,
                    p,
                    "x",
                    aurora_i18n::tr!("common-cancel"),
                    ActionKind::Flat,
                    Vec2::new(0.0, 26.0),
                )
                .clicked()
                {
                    done = true;
                }
            });
            if done || modal.should_close() {
                self.track_source = None;
            }
        }
    }
}

#[cfg(test)]
mod window_tests {
    use super::*;

    #[test]
    fn cancelling_a_live_sky_key_image_leaves_the_authored_track_unchanged() {
        let mut ui = crate::ui::texture_picker::tests::PickerUi::new();
        let mut world = World::new(std::sync::Arc::new(crate::scene::avatar::AvatarLibrary::load()));
        let mut day = DayDoc::temperate_equinox();
        let frame = SettingsDoc::from_llsd(aurora_llsd::llsd_map! {"type" => "sky"}).unwrap();
        day.set_frame(TRACK_GROUND, 0, &frame);
        let time = day.tracks[TRACK_GROUND][0].0;
        let original = day.to_asset();
        let mut editor = DayEditorUi::default();
        editor.start(day, None, Rights::FREE);
        editor.set_pos(time);
        editor.frame.start(frame, None, Rights::FREE);
        editor.frame_key = Some((TRACK_GROUND, 0));
        editor.frame.demo_cloud_picker();
        ui.settle(|ctx, p| {
            editor.show_picker(ctx, p, &mut world, &HashMap::new());
        });
        ui.click(aurora_i18n::tr!("common-transparent"), |ctx, p| {
            editor.show_picker(ctx, p, &mut world, &HashMap::new());
        });
        assert_eq!(editor.shown().unwrap().0.cloud_id, aurora_prim::te::TRANSPARENT_TEXTURE);
        assert_eq!(editor.doc.as_ref().unwrap().to_asset(), original);
        ui.click(aurora_i18n::tr!("common-cancel"), |ctx, p| {
            editor.show_picker(ctx, p, &mut world, &HashMap::new());
        });
        assert_eq!(editor.shown().unwrap().0.cloud_id, crate::world::eep::DEFAULT_CLOUD_ID);
        assert_eq!(editor.doc.as_ref().unwrap().to_asset(), original);
        assert!(editor.undo.is_empty());
        assert!(!editor.dirty);
    }

    /// The window switch is a renderer action even with an unsaved edit
    /// and a paused cursor between keys.
    #[test]
    fn lighting_preview_click_keeps_the_unsaved_day_and_playhead() {
        use crate::ui::widgets::elide_tests::{Frames, painted};

        let mut editor = DayEditorUi::default();
        editor.imported(DayDoc::temperate_equinox());
        editor.set_pos(0.79);
        let pos = editor.pos;
        let selected = editor.selected;
        let original = editor.doc.as_ref().unwrap().to_asset();
        let mut frames = Frames::new();
        let theme = crate::theme::Theme::default();
        theme.apply(&frames.ctx, 1.0);
        let p = theme.palette();
        let inv = Inventory::default();
        let images = HashMap::new();
        let mut actions = Vec::new();
        let mut frame = |events| {
            frames.run(events, |ui| {
                actions.extend(editor.show(ui.ctx(), &p, &inv, &images, EditorAccess::default(), false));
            })
        };
        let mut texts = Vec::new();
        for _ in 0..4 {
            texts = frame(Vec::new());
        }
        let at = painted(&texts, aurora_i18n::tr!("ui-eep-lighting-enhanced")).rect.center();
        frame(vec![egui::Event::PointerMoved(at)]);
        for pressed in [true, false] {
            frame(vec![egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            }]);
        }
        assert_eq!(actions, vec![DayAction::PreviewLighting(true)]);
        assert_eq!(editor.doc.as_ref().unwrap().to_asset(), original);
        assert!(editor.dirty);
        assert_eq!(editor.pos, pos);
        assert_eq!(editor.selected, selected);
        assert!(editor.playing.is_none());
    }

    #[test]
    fn temperate_equinox_button_starts_an_unsaved_day_at_sunset() {
        let mut ui = crate::ui::texture_picker::tests::PickerUi::new();
        let mut editor = DayEditorUi {
            open: true,
            wait_default: true,
            ..Default::default()
        };
        let inv = Inventory::default();
        let images = HashMap::new();
        let mut actions = Vec::new();
        let mut draw = |ctx: &egui::Context, p: &Palette| {
            actions.extend(editor.show(ctx, p, &inv, &images, EditorAccess::default(), false));
        };
        ui.settle(&mut draw);
        ui.click(aurora_i18n::tr!("ui-day-editor-start-equinox"), &mut draw);
        assert_eq!(actions, vec![DayAction::Changed]);
        assert_eq!(editor.doc.as_ref().unwrap().name(), "Temperate Equinox");
        assert_eq!(editor.pos, 0.75);
        assert!(editor.dirty);
        assert!(editor.item.is_none());
        assert!(!editor.wait_default);
    }

    #[test]
    fn track_tool_and_undo_keep_other_assets_and_cursor() {
        let mut editor = DayEditorUi::default();
        editor.start(DayDoc::temperate_equinox(), None, Rights::default());
        editor.set_pos(0.397);
        let before = editor.doc.clone().unwrap();
        let mut actions = Vec::new();
        editor.apply_tool(SkyTool::Fill, &mut actions);
        assert_ne!(editor.doc.as_ref(), Some(&before));
        assert_eq!(editor.pos, 0.397);
        editor.undo_track(&mut actions);
        assert_eq!(editor.doc.as_ref(), Some(&before));
        assert_eq!(editor.selected, None);
        assert_eq!(actions, vec![DayAction::Changed]);
    }

    /// The day editor keeps its size.
    #[test]
    fn the_window_keeps_its_size() {
        let inv = Inventory::default();
        crate::ui::widgets::steady_tests::assert_window_steady(
            WINDOW,
            &[Vec2::new(640.0, 760.0), Vec2::new(600.0, 600.0)],
            aurora_i18n::tr!("common-cancel"),
            || {
                let mut ui = DayEditorUi::default();
                let doc = DayDoc::from_llsd(aurora_llsd::llsd_map! {"type" => "daycycle"}).expect("day");
                ui.start(doc, None, Rights::default());
                ui
            },
            |ui, ctx, p| {
                ui.show(ctx, p, &inv, &HashMap::new(), EditorAccess::default(), false);
            },
        );
    }
}

//! Timeline samples the same per-track EEP interpolation as the world.
mod horizon;
mod sky_ribbon;
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Sample {
    time: f32,
    elevation: [f32; 2],
}

/// Distinct rising and setting crossings of the native solar path. An imported
/// track can legitimately cross either threshold several times in one day.
fn crossings(points: &[Sample]) -> Vec<(usize, f32)> {
    let mut events = Vec::new();
    for pair in points.windows(2) {
        let [a, b] = [pair[0], pair[1]];
        for (threshold, rising, setting) in [(-6., 0, 3), (0., 1, 2)] {
            let za = a.elevation[0];
            let zb = b.elevation[0];
            if (za < threshold) != (zb < threshold) {
                let fraction = (threshold - za) / (zb - za);
                events.push((if za < zb { rising } else { setting }, a.time + fraction * (b.time - a.time)));
            }
        }
    }
    events
}

use crate::world::env_day_edit::sky_tools::interval;
use aurora_i18n::tr;

pub(super) fn tool_label(tool: SkyTool) -> &'static str {
    match tool {
        SkyTool::Equinox => tr!("ui-eep-day-equinox"),
        SkyTool::Stars => tr!("ui-eep-day-stars"),
        SkyTool::Fill => tr!("ui-eep-day-fill"),
    }
}

pub(super) fn clock(pos: f32) -> String {
    let minutes = (pos.clamp(0., 1.) * 1440.).round() as u32;
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

fn altitude(s: &SkyFrame, moon: bool) -> f32 {
    (if moon { s.moon_direction() } else { s.sun_direction() })
        .z
        .clamp(-1., 1.)
        .asin()
        .to_degrees()
}

impl DayEditorUi {
    pub(super) fn tool_dialog(&mut self, ctx: &egui::Context, p: &Palette, out: &mut Vec<DayAction>) {
        let Some(tool) = self.pending_tool else { return };
        let mut accept = false;
        let mut cancel = false;
        let modal = widgets::Modal::new(egui::Id::unique("day_track_native_tool")).show(ctx, |ui| {
            ui.set_width(350.);
            ui.heading(tool_label(tool));
            let track = track_label(self.track, self.altitudes.as_ref());
            let count = self.doc.as_ref().map_or(0, |d| d.tracks[self.track].len());
            ui.label(match tool {
                SkyTool::Equinox => tr!("ui-eep-day-equinox-detail", track = track, count = count),
                SkyTool::Stars => tr!("ui-eep-day-stars-detail", track = track, count = count),
                SkyTool::Fill => tr!("ui-eep-day-fill-detail", track = track),
            });
            ui.horizontal(|ui| {
                let size = Vec2::new(0., 25.);
                accept = widgets::action_button(ui, p, "check", tr!("common-apply"), ActionKind::Primary, size).clicked();
                cancel = widgets::action_button(ui, p, "x", tr!("common-cancel"), ActionKind::Flat, size).clicked();
            });
        });
        if accept {
            self.apply_tool(tool, out);
        }
        if accept || cancel || modal.should_close() {
            self.pending_tool = None;
        }
    }

    pub(super) fn apply_tool(&mut self, tool: SkyTool, out: &mut Vec<DayAction>) {
        if !self.rights.modify || self.playing.is_some() {
            return;
        }
        let undo = self.snapshot_track();
        if self.doc.as_mut().is_some_and(|d| d.apply_sky_tool(self.track, tool)) {
            if let Some(undo) = undo {
                self.push_undo(undo);
            }
            self.frame_key = None;
            self.set_pos(self.pos);
            self.changed(out);
        }
    }

    pub(super) fn timeline(&mut self, ui: &mut egui::Ui, p: &Palette, out: &mut Vec<DayAction>) {
        let sky_track = self.doc.as_ref().map_or(TRACK_GROUND, |d| d.effective_sky(self.sky_track));
        let pos = self.pos;
        if self.rendered().is_none() {
            return;
        }
        let cache_track = sky_track + if self.orbit_plot().is_some() { TRACKS } else { 0 };
        if self.curve_cache.as_ref().is_none_or(|(tag, _)| *tag != cache_track) {
            let actual = &self.rendered.as_ref().unwrap().sky_tracks[sky_track - 1];
            let mut times: Vec<_> = (0..=240).map(|i| i as f32 / 240.).collect();
            if let Some(fit) = self.orbit_plot() {
                times.extend(fit.keys.iter().map(|k| k.0));
            } else {
                times.extend(actual.iter().map(|k| k.0));
            }
            times.sort_by(f32::total_cmp);
            times.dedup_by(|a, b| *a == *b);
            self.curve_cache = Some((
                cache_track,
                times
                    .into_iter()
                    .map(|time| Sample {
                        time,
                        elevation: self.plot_elevations(time, sky_track),
                    })
                    .collect(),
            ));
        }
        let now = self.plot_elevations(pos, sky_track);
        ui.horizontal_wrapped(|ui| {
            ui.strong(tr!("ui-eep-day-timeline"));
            ui.colored_label(p.amber, format!("{} {:+.1}°", tr!("ui-environment-sun"), now[0]));
            ui.colored_label(p.indigo_light, format!("{} {:+.1}°", tr!("ui-environment-moon"), now[1]));
            let mut minute = (pos * 1440.0).round();
            let response = ui.add(
                egui::DragValue::new(&mut minute)
                    .range(0.0..=1440.0)
                    .speed(1.0)
                    .custom_formatter(|v, _| clock(v as f32 / 1440.0))
                    .custom_parser(|s| key_actions::minutes(s).map(f64::from)),
            );
            if response.changed() {
                self.playing = None;
                self.set_pos(minute / 1440.);
                out.push(DayAction::Changed);
            }
            if self.day_length.is_some() {
                response.on_hover_text(day::time_label(pos, self.day_length));
            }
        });
        let width = ui.available_width();
        if width < 64. {
            return;
        }
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 174.), Sense::click_and_drag());
        let resp = resp.on_hover_text(tr!("ui-day-editor-timeline-tip"));
        let g = egui::Rect::from_min_max(rect.left_top() + egui::vec2(36., 46.), rect.right_bottom() - egui::vec2(10., 33.));
        let ribbon = egui::Rect::from_min_max(egui::pos2(g.left(), rect.top() + 2.), egui::pos2(g.right(), g.top() - 7.));
        let lane = egui::Rect::from_min_max(egui::pos2(g.left(), g.bottom() + 18.), egui::pos2(g.right(), rect.bottom() - 2.));
        let x = |t: f32| g.left() + t * g.width();
        let y = |v: f32| g.center().y - v / 90. * g.height() * 0.5;
        let t_at = |px: f32| ((px - g.left()) / g.width().max(1.)).clamp(0., 1.);
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 3., p.field);
        let font = egui::FontId::proportional(11.);
        let points = &self.curve_cache.as_ref().unwrap().1;
        sky_ribbon::ribbon(&painter, ribbon, points);
        painter.text(
            egui::pos2(g.left() - 5., ribbon.center().y),
            egui::Align2::RIGHT_CENTER,
            tr!("ui-environment-sky"),
            font.clone(),
            p.muted,
        );
        for deg in [-90, 0, 90] {
            painter.line_segment(
                [egui::pos2(g.left(), y(deg as f32)), egui::pos2(g.right(), y(deg as f32))],
                (1., if deg == 0 { p.muted } else { p.raised }),
            );
            painter.text(
                egui::pos2(g.left() - 4., y(deg as f32)),
                egui::Align2::RIGHT_CENTER,
                format!("{deg}°"),
                font.clone(),
                p.muted,
            );
        }
        for i in 0..=4 {
            let t = i as f32 / 4.;
            painter.line_segment([egui::pos2(x(t), g.top()), egui::pos2(x(t), g.bottom())], (1., p.raised));
            let align = if i == 0 {
                egui::Align2::LEFT_TOP
            } else if i == 4 {
                egui::Align2::RIGHT_TOP
            } else {
                egui::Align2::CENTER_TOP
            };
            painter.text(egui::pos2(x(t), g.bottom() + 1.), align, clock(t), font.clone(), p.muted);
        }
        for (body, color) in [(0, p.amber), (1, p.indigo_light)] {
            let line: Vec<_> = points.iter().map(|s| egui::pos2(x(s.time), y(s.elevation[body]))).collect();
            if body == 0 {
                painter.add(egui::Shape::line(line, egui::Stroke::new(1.8, color)));
            } else {
                painter.extend(egui::Shape::dashed_line(&line, egui::Stroke::new(1.8, color), 6., 3.));
            }
        }
        painter.rect_filled(lane, 2., p.raised);
        let handles = self.orbit_handles();
        let proposed = self.orbit_plot().is_some() || handles.is_some();
        let crossings = if handles.is_none() { crossings(points) } else { Vec::new() };
        let frames: Vec<_> = self.doc.as_ref().unwrap().tracks[self.track].iter().map(|k| k.0).collect();
        let added = self.orbit_plot().map(|f| f.added.clone()).unwrap_or_default();
        let can = self.rights.modify && !proposed;
        if resp.drag_started() || resp.clicked() {
            self.playing = None;
            resp.request_focus();
            let press = if resp.drag_started() {
                ui.input(|i| i.pointer.press_origin())
            } else {
                resp.interact_pointer_pos()
            };
            if let Some(pt) = press {
                let hit = frames
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| (x(**t) - pt.x).abs() <= 7.)
                    .min_by(|(_, a), (_, b)| (x(**a) - pt.x).abs().total_cmp(&(x(**b) - pt.x).abs()));
                if let Some((i, &t)) = hit.filter(|_| pt.y >= lane.top() - 2.) {
                    self.pos = t;
                    self.selected = Some(i);
                    if resp.drag_started()
                        && can
                        && (self.track == TRACK_WATER || !ui.input(|i| i.modifiers.shift) || self.can_retime(true))
                    {
                        self.drag = Some(Drag {
                            index: i,
                            copy: ui.input(|i| i.modifiers.shift),
                            pos: t,
                        });
                    }
                } else {
                    self.set_pos(t_at(pt.x));
                }
                out.push(DayAction::Changed);
            }
        }
        if resp.dragged()
            && let Some(pt) = resp.interact_pointer_pos()
        {
            if let Some(d) = &mut self.drag {
                d.pos = day::snap(t_at(pt.x));
            } else {
                self.set_pos(t_at(pt.x));
                out.push(DayAction::Changed);
            }
        }
        if resp.drag_stopped()
            && let Some(d) = self.drag.take()
        {
            let undo = self.snapshot_track();
            let doc = self.doc.as_mut().unwrap();
            let index = if d.copy {
                doc.copy_frame(self.track, d.index, d.pos)
            } else {
                doc.move_frame(self.track, d.index, d.pos)
            };
            if let Some(i) = index {
                self.pos = doc.tracks[self.track][i].0;
                self.selected = Some(i);
                self.frame_key = None;
                if let Some(u) = undo {
                    self.push_undo(u);
                }
                self.changed(out);
            }
        }
        if resp.double_clicked() && can && self.add_frame_at_cursor() {
            self.frame_key = None;
            self.changed(out);
        }
        if resp.has_focus() {
            let n = ui.input(|i| i.key_pressed(egui::Key::ArrowRight) as i32 - i.key_pressed(egui::Key::ArrowLeft) as i32);
            if n != 0 {
                self.playing = None;
                self.set_pos((self.pos + n as f32 / 1440.).rem_euclid(1.));
                out.push(DayAction::Changed);
            }
        }
        for (i, t) in frames.iter().enumerate() {
            let val = self.drag.filter(|d| d.index == i && !d.copy).map_or(*t, |d| d.pos);
            diamond(
                &painter,
                egui::pos2(x(val), lane.center().y),
                if self.selected == Some(i) { p.violet_light } else { p.muted },
            );
        }
        if let Some(d) = self.drag.filter(|d| d.copy) {
            diamond(&painter, egui::pos2(x(d.pos), lane.center().y), p.violet_light);
        }
        for time in added {
            let c = egui::pos2(x(time), lane.center().y);
            let corners = [egui::vec2(0., -3.6), egui::vec2(3.6, 0.), egui::vec2(0., 3.6), egui::vec2(-3.6, 0.)];
            painter.add(egui::Shape::closed_line(corners.map(|v| c + v).to_vec(), (1.2, p.violet_light)));
        }
        let px = x(self.pos);
        painter.line_segment([egui::pos2(px, ribbon.top()), egui::pos2(px, lane.bottom())], (1., p.violet_light));
        let now = self.plot_elevations(self.pos, sky_track);
        let spread = if (y(now[0]) - y(now[1])).abs() < 17. && g.width() >= 34. {
            8.5
        } else {
            0.
        };
        // Keep the pair inside the graph at both midnight endpoints. Clamping
        // each body separately would cover one glyph with the other there.
        let pair_x = px.clamp(g.left() + 8.5 + spread, g.right() - 8.5 - spread);
        for (i, color) in [(1, p.indigo_light), (0, p.amber)] {
            let center = egui::pos2(pair_x + if i == 0 { spread } else { -spread }, y(now[i]));
            painter.line_segment([egui::pos2(px, y(now[i])), center], (1., color));
            sky_ribbon::body_mark(&painter, center, i == 1, color, p.field);
        }
        if self.track != TRACK_WATER {
            let (rows, _) = ui.allocate_exact_size(egui::vec2(width, 37.), Sense::hover());
            self.timing_lanes(ui, p, rows, g, handles, &crossings, out);
        }
    }

    fn plot_elevations(&self, t: f32, track: usize) -> [f32; 2] {
        if let Some(fit) = self.orbit_plot() {
            return fit.directions(t).map(|v| v.z.clamp(-1., 1.).asin().to_degrees());
        }
        let sky = self.rendered.as_ref().unwrap().sky_at(t, track - 1);
        [altitude(&sky, false), altitude(&sky, true)]
    }

    fn timing_lanes(
        &mut self,
        ui: &mut egui::Ui,
        p: &Palette,
        rows: egui::Rect,
        graph: egui::Rect,
        handles: Option<[f32; 4]>,
        crossings: &[(usize, f32)],
        out: &mut Vec<DayAction>,
    ) {
        let events = handles.map(|hs| hs.into_iter().enumerate().collect::<Vec<_>>());
        let events = events.as_deref().unwrap_or(crossings);
        let painter = ui.painter_at(rows);
        let x = |t: f32| graph.left() + t * graph.width();
        let row = |i: usize| if matches!(i, 1 | 2) { 0 } else { 1 };
        let mut points = events.to_vec();
        points.sort_by(|a, b| a.1.total_cmp(&b.1));
        let mut last_right = [rows.left(); 2];
        for (j, (i, time)) in points.iter().copied().enumerate() {
            let lane = row(i);
            let xx = x(time);
            let yy = rows.top() + 9. + 18. * lane as f32;
            let center = egui::pos2(xx, yy);
            let color = if lane == 0 { p.amber } else { p.violet_light };
            if lane == 0 {
                painter.circle_filled(center, 3.8, color);
            } else {
                painter.circle_stroke(center, 3.8, (1.6, color));
            }
            let name = match i {
                0 => tr!("ui-eep-ribbon-dawn"),
                1 => tr!("ui-environment-sunrise"),
                2 => tr!("ui-bars-sunset"),
                _ => tr!("ui-eep-ribbon-dusk"),
            };
            let title = format!("{name} {}", clock(time));
            let font = egui::FontId::proportional(11.);
            let galley = painter.layout_no_wrap(title.clone(), font, color);
            let next = points[j + 1..]
                .iter()
                .find(|e| row(e.0) == lane)
                .map_or(graph.right() + 6., |e| x(e.1) - 6.);
            let w = galley.size().x;
            let start = if xx + 7. + w <= next {
                Some(xx + 7.)
            } else if xx - 7. - w >= last_right[lane] {
                Some(xx - 7. - w)
            } else {
                None
            };
            if let Some(start) = start.filter(|s| *s >= last_right[lane] && *s >= rows.left() && *s + w <= rows.right()) {
                painter.galley(egui::pos2(start, yy - galley.size().y * 0.5), galley, color);
                last_right[lane] = start + w + 4.;
            }
            last_right[lane] = last_right[lane].max(xx + 6.);
            let area = egui::Rect::from_center_size(center, egui::vec2(18., 17.));
            let sense = if handles.is_some() {
                Sense::click_and_drag()
            } else {
                Sense::hover()
            };
            // Proposed handles keep the same identity when dragged across midnight.
            // Imported curves may cross each threshold more than once.
            let occurrence = if handles.is_some() { 0 } else { j };
            let response = ui
                .interact(area, ui.scope_id().with(("orbit_time_handle", self.track, i, occurrence)), sense)
                .on_hover_text(title);
            if handles.is_some() {
                let response = response.on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
                let mut new_time = None;
                if response.dragged()
                    && let Some(pt) = response.interact_pointer_pos()
                {
                    new_time = Some(((pt.x - graph.left()) / graph.width()).clamp(0., 1.));
                }
                if response.has_focus() {
                    let n = ui.input(|k| {
                        (k.key_pressed(egui::Key::ArrowRight) as i32 - k.key_pressed(egui::Key::ArrowLeft) as i32)
                            * if k.modifiers.shift { 10 } else { 1 }
                    });
                    if n != 0 {
                        new_time = Some((time + n as f32 / 1440.).rem_euclid(1.));
                    }
                }
                if let Some(t) = new_time {
                    self.playing = None;
                    self.move_orbit_handle(i, t);
                    out.push(DayAction::Changed);
                    ui.ctx().request_repaint();
                }
            }
        }
    }

    pub(super) fn transition(&mut self, ui: &mut egui::Ui, p: &Palette, out: &mut Vec<DayAction>) {
        if self.track == TRACK_WATER {
            return;
        }
        let pos = self.pos;
        let layer = self.doc.as_ref().unwrap().effective_sky(self.track);
        self.rendered();
        let Some(day) = self.rendered.as_ref() else { return };
        let fit = self.orbit_plot();
        let keys = fit.map_or(day.sky_tracks[layer - 1].as_slice(), |f| f.sky_keys());
        let Some((a, b, t)) = interval(keys, pos) else { return };
        let (from, to) = (keys[a], keys[b]);
        let mid = if a == b {
            pos
        } else {
            (from.0 + if to.0 > from.0 { to.0 - from.0 } else { 1. - from.0 + to.0 } * 0.5).rem_euclid(1.)
        };
        let now = fit.map_or_else(|| day.sky_at(pos, layer - 1), |f| f.sky_at(pos));
        if !self.planner.open && self.selected.is_some() && self.playing.is_none() {
            ui.horizontal(|ui| {
                ui.weak(tr!("ui-eep-day-editing", time = clock(pos)));
                if a != b && ui.small_button(tr!("ui-eep-day-midpoint")).clicked() {
                    self.set_pos(mid);
                    out.push(DayAction::Changed);
                }
            });
            return;
        }
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("day_interpolation_value")
                .selected_text(compare_name(self.compare))
                .show_ui(ui, |ui| {
                    for i in 0..COMPARE_COUNT {
                        ui.selectable_value(&mut self.compare, i, compare_name(i));
                    }
                });
            ui.weak(if a == b {
                tr!("ui-eep-day-constant").to_owned()
            } else {
                format!("{:.0}%", 100. * t)
            });
        });
        ui.columns(3, |cols| {
            for (i, (title, time, frame)) in [
                (tr!("ui-eep-day-from"), from.0, from.1),
                (tr!("ui-eep-day-now"), pos, now),
                (tr!("ui-eep-day-to"), to.0, to.1),
            ]
            .into_iter()
            .enumerate()
            {
                let ui = &mut cols[i];
                let suffix = if i == 2 && to.0 < from.0 { " (+1)" } else { "" };
                let text = format!("{title} {}{suffix}", clock(time));
                if i != 1 {
                    if ui.small_button(text).clicked() {
                        self.playing = None;
                        self.select_track(layer);
                        self.set_pos(time);
                        out.push(DayAction::Changed);
                    }
                } else {
                    ui.strong(text);
                }
                ui.label(RichText::new(compare_value(self.compare, &frame)).color(p.ink).size(11.5));
            }
        });
    }
}

fn diamond(p: &egui::Painter, c: egui::Pos2, fill: egui::Color32) {
    p.add(egui::Shape::convex_polygon(
        vec![
            c + egui::vec2(0., -5.),
            c + egui::vec2(5., 0.),
            c + egui::vec2(0., 5.),
            c + egui::vec2(-5., 0.),
        ],
        fill,
        egui::Stroke::NONE,
    ));
}

const COMPARE_COUNT: usize = 32;
fn compare_name(i: usize) -> String {
    match i {
        0 => tr!("ui-environment-blue-horizon").into(),
        1 => tr!("ui-environment-blue-density").into(),
        2 => tr!("common-ambient").into(),
        3 => tr!("ui-env-editor-sun-color").into(),
        4 => tr!("ui-environment-haze-density").into(),
        5 => tr!("ui-environment-haze-horizon").into(),
        6 => tr!("ui-env-editor-density-multiplier").into(),
        7 => tr!("ui-env-editor-distance-multiplier").into(),
        8 => tr!("ui-env-editor-max-altitude").into(),
        9 => tr!("ui-environment-probe-ambiance").into(),
        10 => tr!("ui-environment-hdr-scale").into(),
        11 => tr!("ui-env-editor-moisture").into(),
        12 => tr!("ui-env-editor-droplet-radius").into(),
        13 => tr!("ui-env-editor-ice-level").into(),
        14 => format!("{} · {}", tr!("ui-environment-sun"), tr!("ui-environment-elevation")),
        15 => format!("{} · {}", tr!("ui-environment-sun"), tr!("ui-environment-azimuth")),
        16 => format!("{} · {}", tr!("ui-environment-sun"), tr!("common-scale")),
        17 => tr!("ui-environment-glow-size").into(),
        18 => tr!("ui-environment-glare-sharpness").into(),
        19 => format!("{} · {}", tr!("ui-environment-moon"), tr!("ui-environment-elevation")),
        20 => format!("{} · {}", tr!("ui-environment-moon"), tr!("ui-environment-azimuth")),
        21 => format!("{} · {}", tr!("ui-environment-moon"), tr!("common-scale")),
        22 => tr!("ui-env-editor-moon-brightness").into(),
        23 => tr!("ui-environment-star-brightness").into(),
        24 => tr!("ui-env-editor-cloud-color").into(),
        25 => tr!("ui-environment-cloud-coverage").into(),
        26 => tr!("ui-environment-cloud-size").into(),
        27 => tr!("ui-env-editor-cloud-variance").into(),
        28 => format!("{} · {}", tr!("ui-env-editor-cloud-scroll"), tr!("ui-env-editor-axis-x")),
        29 => format!("{} · {}", tr!("ui-env-editor-cloud-scroll"), tr!("ui-env-editor-axis-y")),
        30 => tr!("ui-env-editor-cloud-density").into(),
        31 => tr!("ui-env-editor-cloud-detail").into(),
        _ => String::new(),
    }
}
fn compare_value(i: usize, s: &SkyFrame) -> String {
    let scalar = |n: f32| format!("{n:.3}").trim_end_matches('0').trim_end_matches('.').to_owned();
    let vector = |v: glam::Vec3| format!("{}/{}/{}", scalar(v.x), scalar(v.y), scalar(v.z));
    match i {
        0 => vector(s.blue_horizon),
        1 => vector(s.blue_density),
        2 => vector(s.ambient),
        3 => vector(s.sunlight),
        4 => scalar(s.haze_density),
        5 => scalar(s.haze_horizon),
        6 => scalar(s.density_multiplier * 1000.),
        7 => scalar(s.distance_multiplier),
        8 => scalar(s.max_y),
        9 => scalar(s.probe_ambiance),
        10 => scalar(s.gamma),
        11 => scalar(s.moisture_level),
        12 => scalar(s.droplet_radius),
        13 => scalar(s.ice_level),
        14 => scalar(altitude(s, false)),
        15 => scalar(super::super::environment::azimuth_elevation(s.sun_rotation).0),
        16 => scalar(s.sun_scale),
        17 => scalar(2. - s.glow.x / 20.),
        18 => scalar(s.glow.z / -5.),
        19 => scalar(altitude(s, true)),
        20 => scalar(super::super::environment::azimuth_elevation(s.moon_rotation).0),
        21 => scalar(s.moon_scale),
        22 => scalar(s.moon_brightness),
        23 => scalar(s.star_brightness),
        24 => vector(s.cloud_color),
        25 => scalar(s.cloud_shadow),
        26 => scalar(s.cloud_scale),
        27 => scalar(s.cloud_variance),
        28 => scalar(s.cloud_scroll_rate.x),
        29 => scalar(s.cloud_scroll_rate.y),
        30 => vector(s.cloud_pos_density1),
        31 => vector(s.cloud_pos_density2),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests;

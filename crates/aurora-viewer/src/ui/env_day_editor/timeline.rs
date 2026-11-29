//! Timeline samples the same per-track EEP interpolation as the world.
use super::*;
use crate::world::env_day_edit::sky_tools::interval;
use aurora_i18n::tr;

pub(super) fn tool_label(tool: SkyTool) -> &'static str {
    match tool {
        SkyTool::Equinox => tr!("ui-eep-day-equinox"),
        SkyTool::Stars => tr!("ui-eep-day-stars"),
        SkyTool::Fill => tr!("ui-eep-day-fill"),
    }
}

fn clock(pos: f32) -> String {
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
        let Some(day) = self.rendered() else { return };
        let now = day.sky_at(pos, sky_track - 1);
        if self.curve_cache.as_ref().is_none_or(|(t, _)| *t != sky_track) {
            let day = self.rendered.as_ref().unwrap();
            let samples = (0..=128)
                .map(|i| {
                    let s = day.sky_at(i as f32 / 128., sky_track - 1);
                    [altitude(&s, false), altitude(&s, true)]
                })
                .collect();
            self.curve_cache = Some((sky_track, samples));
        }

        ui.horizontal_wrapped(|ui| {
            ui.strong(tr!("ui-eep-day-timeline"));
            ui.colored_label(p.amber, format!("{} {:+.1}°", tr!("ui-environment-sun"), altitude(&now, false)));
            ui.colored_label(
                p.indigo_light,
                format!("{} {:+.1}°", tr!("ui-environment-moon"), altitude(&now, true)),
            );
            let mut minute = (pos * 1440.0).round();
            let response = ui.add(
                egui::DragValue::new(&mut minute)
                    .range(0.0..=1440.0)
                    .speed(1.0)
                    .custom_formatter(|v, _| clock(v as f32 / 1440.0))
                    .custom_parser(|s| {
                        let (h, m) = s.trim().split_once(':')?;
                        let h = h.parse::<u16>().ok()?;
                        let m = m.parse::<u16>().ok()?;
                        (m < 60 && (h < 24 || h == 24 && m == 0)).then_some(f64::from(60 * h + m))
                    }),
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
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 140.), Sense::click_and_drag());
        let resp = resp.on_hover_text(tr!("ui-day-editor-timeline-tip"));
        let g = egui::Rect::from_min_max(rect.left_top() + egui::vec2(29., 6.), rect.right_bottom() - egui::vec2(6., 34.));
        let lane = egui::Rect::from_min_max(egui::pos2(g.left(), g.bottom() + 16.), egui::pos2(g.right(), rect.bottom() - 1.));
        let x = |t: f32| g.left() + t * g.width();
        let y = |v: f32| g.center().y - v / 90. * g.height() * 0.5;
        let t_at = |px: f32| ((px - g.left()) / g.width().max(1.)).clamp(0., 1.);
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 3., p.field);
        let font = egui::FontId::proportional(10.);
        for deg in [-90, 0, 90] {
            let gy = y(deg as f32);
            painter.line_segment(
                [egui::pos2(g.left(), gy), egui::pos2(g.right(), gy)],
                (1., if deg == 0 { p.muted } else { p.raised }),
            );
            painter.text(
                egui::pos2(g.left() - 3., gy.clamp(rect.top() + 6., rect.bottom() - 6.)),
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
        if let Some((_, points)) = &self.curve_cache {
            for (body, color) in [(0, p.amber), (1, p.indigo_light)] {
                let line: Vec<_> = points
                    .iter()
                    .enumerate()
                    .map(|(i, v)| egui::pos2(x(i as f32 / (points.len() - 1) as f32), y(v[body])))
                    .collect();
                if body == 0 {
                    painter.add(egui::Shape::line(line, egui::Stroke::new(1.7, color)));
                } else {
                    for pair in line.chunks(4) {
                        if pair.len() > 1 {
                            painter.add(egui::Shape::line(pair.to_vec(), egui::Stroke::new(1.8, color)));
                        }
                    }
                }
            }
        }
        painter.rect_filled(lane, 2., p.raised);
        let frames: Vec<_> = self.doc.as_ref().unwrap().tracks[self.track].iter().map(|k| k.0).collect();
        let can = self.rights.modify;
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
                    if resp.drag_started() && can {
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
        let px = x(self.pos);
        painter.line_segment([egui::pos2(px, g.top()), egui::pos2(px, lane.bottom())], (1., p.violet_light));
        painter.circle_filled(egui::pos2(px, y(altitude(&now, false))), 3.5, p.amber);
        painter.circle_stroke(egui::pos2(px, y(altitude(&now, true))), 4.5, (1.8, p.indigo_light));
    }

    pub(super) fn transition(&mut self, ui: &mut egui::Ui, p: &Palette, out: &mut Vec<DayAction>) {
        if self.track == TRACK_WATER {
            return;
        }
        let pos = self.pos;
        let layer = self.doc.as_ref().unwrap().effective_sky(self.track);
        let Some(day) = self.rendered() else { return };
        let keys = &day.sky_tracks[layer - 1];
        let Some((a, b, t)) = interval(keys, pos) else { return };
        let (from, to) = (keys[a], keys[b]);
        let mid = if a == b {
            pos
        } else {
            (from.0 + if to.0 > from.0 { to.0 - from.0 } else { 1. - from.0 + to.0 } * 0.5).rem_euclid(1.)
        };
        let now = day.sky_at(pos, layer - 1);
        if self.selected.is_some() && self.playing.is_none() {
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

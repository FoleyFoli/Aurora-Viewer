//! Optional flat-receiver illustration, entirely local to the editor. Real EEP
//! disk scale, atmosphere, material response and shadow quality belong to the viewport.
use super::super::{DayEditorUi, Palette, widgets};
use aurora_i18n::tr;
use egui::{Align2, Color32, FontId, Rect, Sense, pos2, vec2};

const POST: f32 = 2.0;
const HEIGHTS: [f32; 6] = [-1.0, -0.1, 0.0, 2.0, 5.0, 12.0];

fn disk_above(center: f32, radius: f32, line: f32) -> f32 {
    let u = ((center - line) / radius).clamp(-1., 1.);
    ((-u).acos() + u * (1. - u * u).max(0.).sqrt()) / std::f32::consts::PI
}

fn occlusion(center: f32, radius: f32, distance: f32) -> f32 {
    let visible = disk_above(center, radius, 0.);
    if visible <= f32::EPSILON {
        return 0.;
    }
    let blocker_angle = POST.atan2(distance).to_degrees();
    (1. - disk_above(center, radius, blocker_angle) / visible).clamp(0., 1.)
}

impl DayEditorUi {
    pub(in crate::ui::env_day_editor) fn horizon_study(&mut self, ui: &mut egui::Ui, p: &Palette) {
        widgets::collapsing(ui, p, "day_editor_horizon_study", tr!("ui-eep-horizon-study"), false, |ui| {
            let id = ui.scope_id().with("horizon_reference");
            let (mut moon, mut choice) = ui.ctx().data(|m| m.get_temp::<(bool, usize)>(id)).unwrap_or((false, 3));
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut moon, false, tr!("ui-environment-sun"));
                ui.selectable_value(&mut moon, true, tr!("ui-environment-moon"));
                ui.separator();
                for (i, h) in HEIGHTS.iter().enumerate() {
                    ui.selectable_value(&mut choice, i, format!("{h:+}°"));
                }
            });
            ui.ctx().data_mut(|m| m.insert_temp(id, (moon, choice)));
            let angle = HEIGHTS[choice];
            let radius = if moon { 0.272 } else { 0.267 };
            let color = if moon { p.indigo_light } else { p.amber };
            let visible = disk_above(angle, radius, 0.);
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 88.), Sense::hover());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 3., p.field);
            let left = rect.left() + 9.;
            let horizon = rect.top() + 46.;
            let split = rect.left() + (rect.width() * 0.24).min(115.);
            let rad = 9.;
            let displacement = if angle.abs() <= radius {
                rad * angle / radius
            } else {
                angle.signum() * (rad + 4.0 * (angle.abs() / radius).ln())
            };
            let center = pos2((left + split) * 0.5, horizon - displacement);
            painter
                .with_clip_rect(Rect::from_min_max(rect.min, pos2(split, horizon)))
                .circle_filled(center, rad, color);
            painter.line_segment([pos2(left, horizon), pos2(split - 5., horizon)], (1.3, p.muted));
            painter.text(
                pos2((left + split) * 0.5, horizon + 5.),
                Align2::CENTER_TOP,
                format!("{:.0}%", 100. * visible),
                FontId::proportional(11.),
                p.muted,
            );

            let post_x = split + 18.;
            let end = rect.right() - 8.;
            let ground = rect.bottom() - 19.;
            let x = |m: f32| post_x + (end - post_x) * (m / 80.);
            let face = egui::Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), (180. * visible) as u8);
            painter.rect_filled(
                Rect::from_min_max(pos2(post_x - 7., ground - 30.), pos2(post_x, ground)),
                0.,
                p.raised,
            );
            painter.rect_filled(
                Rect::from_min_max(pos2(post_x - 7., ground - 30.), pos2(post_x - 3., ground)),
                0.,
                face,
            );
            let ground_rect = Rect::from_min_max(pos2(split + 3., ground), pos2(end, ground + 4.));
            painter.rect_filled(ground_rect, 0., p.raised);
            // Angular diameter leaves a soft edge. The far-field reference
            // scale is horizontal; the post height is enlarged for legibility.
            for i in 0..120 {
                let (a, b) = (80. * i as f32 / 120., 80. * (i + 1) as f32 / 120.);
                let lit = visible * (1. - occlusion(angle, radius, (a + b) * 0.5));
                let shade = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), (175. * lit) as u8);
                painter.rect_filled(Rect::from_min_max(pos2(x(a), ground), pos2(x(b), ground + 4.)), 0., shade);
            }
            for (m, align) in [(0., Align2::LEFT_TOP), (40., Align2::CENTER_TOP), (80., Align2::RIGHT_TOP)] {
                painter.text(
                    pos2(x(m), ground + 5.),
                    align,
                    format!("{m} m"),
                    FontId::proportional(10.5),
                    p.muted,
                );
            }
            let caption = if angle > 0. {
                tr!(
                    "ui-eep-horizon-length",
                    distance = format!("{:.1}", POST / angle.to_radians().tan())
                )
            } else if visible > 0. {
                tr!("ui-eep-horizon-grazing").to_owned()
            } else {
                tr!("ui-eep-horizon-set").to_owned()
            };
            ui.label(caption).on_hover_text(tr!("ui-eep-horizon-illustration"));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn an_exposed_solar_limb_casts_a_long_shadow_from_a_two_metre_post() {
        assert_eq!(disk_above(-1., 0.267, 0.), 0.);
        assert!((disk_above(0., 0.267, 0.) - 0.5).abs() < 1e-5);
        assert!((0.25..0.29).contains(&disk_above(-0.1, 0.267, 0.)));
        assert!(occlusion(-0.1, 0.267, 80.) > 0.99);
        assert!(occlusion(2., 0.267, 30.) > 0.99);
        assert!(occlusion(2., 0.267, 80.) < 0.01);
        assert!((0.49..0.51).contains(&occlusion(2., 0.267, POST / 2.0_f32.to_radians().tan())));
        assert_eq!(occlusion(-1., 0.267, 3.), 0.);
    }
}

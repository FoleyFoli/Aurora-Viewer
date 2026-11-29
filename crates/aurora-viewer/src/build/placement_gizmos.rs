//! Read-only world-space feedback for Asset Placement. These use the Edit
//! manipulators' projection, colors, ring, and stretch handles without entering
//! Edit, changing the selection, or registering a pointer hit target.
use super::Bounds;
use super::draw::{Painter3d, axis_color, fade};
use super::manip::{self, Part};
use egui::{FontId, Stroke};
use glam::{Quat, Vec3};
use std::time::{Duration, Instant};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Guide {
    Rotation,
    UniformScale,
    Dimension(usize),
    Offset,
}

/// A typed value, step, or scrub identifies its own preview. A newly rezzed
/// instance, even from the same inventory item, cannot inherit the indication.
#[derive(Clone, Copy)]
pub(super) struct PanelGuide {
    pub(super) root: Uuid,
    pub(super) guide: Guide,
    pub(super) at: Instant,
}

impl PanelGuide {
    pub(super) fn for_preview(self, root: Uuid, now: Instant) -> Option<Guide> {
        (self.root == root && now.saturating_duration_since(self.at) < Duration::from_millis(1100)).then_some(self.guide)
    }
}

pub(super) struct TransformGuide {
    pub(super) bounds: Bounds,
    pub(super) turn: Quat,
    pub(super) contact: Vec3,
    pub(super) heading: f32,
    pub(super) offset: f32,
    pub(super) percent: u16,
}

impl TransformGuide {
    pub(super) fn draw(&self, p: &mut Painter3d, guide: Guide, size: f32) {
        let b = &self.bounds;
        if p.cam.depth(b.center) <= 0.05 {
            return;
        }
        let number = |v: f32, decimals| aurora_i18n::number(f64::from(v), decimals);
        let axis = self.turn * Vec3::Z;
        let (label_point, caption) = match guide {
            Guide::Rotation => {
                let r = manip::rotation_radius(p.cam, size, b.center);
                let stroke = Stroke::new(4. * size, p.pal.violet_light);
                for casing in [true, false] {
                    manip::rotation_ring(p, b.center, axis, r, stroke, 0.3, casing);
                }
                // Follow the visible prim's local X heading. An asset authored
                // upright on its X face needs Y as the in-plane reference.
                let x = b.rotation * Vec3::X;
                let projected = x - axis * x.dot(axis);
                let direction = if projected.length_squared() > 1e-4 {
                    projected.normalize()
                } else {
                    let y = b.rotation * Vec3::Y;
                    (y - axis * y.dot(axis)).normalize_or(self.turn * Vec3::X)
                };
                // Show both the fixed zero and the moving heading on the actual
                // placement plane, including when aligned to the surface normal.
                let zero = Quat::from_axis_angle(axis, -self.heading.to_radians()) * direction;
                p.guide_line(b.center, b.center + zero * r, p.pal.ink, 0.52);
                for k in 0..24 {
                    let radial = Quat::from_axis_angle(axis, k as f32 * std::f32::consts::TAU / 24.) * zero;
                    let length = if k % 6 == 0 { 0.12 } else { 0.05 };
                    p.guide_line(b.center + radial * r, b.center + radial * (1. + length) * r, p.pal.ink, 0.67);
                }
                let tip = b.center + direction * r;
                p.line_cased(b.center, tip, p.pal.violet_light, 2.5 * size);
                p.square(tip, 7. * size, p.pal.ink, Stroke::new(1., p.pal.navy));
                (tip, format!("{}°", number(self.heading, 1)))
            }
            Guide::UniformScale | Guide::Dimension(_) => {
                manip::stretch_box(p, b);
                let dims = b.half * 2.;
                if let Guide::Dimension(axis) = guide {
                    if axis >= 3 {
                        return;
                    }
                    let extent = b.rotation * (Vec3::AXES[axis] * b.half[axis]);
                    let color = axis_color(&p.pal, axis);
                    p.line_cased(b.center - extent, b.center + extent, color, 2.5 * size);
                    manip::stretch_handles(p, b, true, size, |part| matches!(part, Part::Face(i, _) if i == axis), |_| false);
                    (
                        b.center + extent,
                        format!("{}   {} m", ["X", "Y", "Z"][axis], number(dims[axis], 3)),
                    )
                } else {
                    manip::stretch_handles(p, b, false, size, |_| true, |_| false);
                    let top = b.center + p.cam.up * b.half.dot((b.rotation.inverse() * p.cam.up).abs());
                    (
                        top,
                        format!(
                            "{}%    {} × {} × {} m",
                            self.percent,
                            number(dims.x, 3),
                            number(dims.y, 3),
                            number(dims.z, 3)
                        ),
                    )
                }
            }
            Guide::Offset => {
                let tip = self.contact + axis * self.offset;
                let color = axis_color(&p.pal, 2);
                let margin = p.cam.meters_for_points(tip, 17. * size);
                // The shaft measures the signed distance from the original
                // contact. A short extension stays legible at zero offset.
                let direction = if self.offset < 0. { -axis } else { axis };
                p.line_cased(self.contact, tip + direction * margin, color, 2.5 * size);
                p.cone(tip + direction * (margin * 0.55), direction, margin * 0.22, margin * 0.45, color);
                p.flush();
                p.square(self.contact, 5. * size, p.pal.ink, Stroke::new(1., p.pal.navy));
                p.square(tip, 6. * size, color, Stroke::new(1., p.pal.navy));
                (
                    tip + direction * margin,
                    format!("{}   {} m", aurora_i18n::tr!("placer-offset-amount"), number(self.offset, 2)),
                )
            }
        };
        readout(p, label_point, &caption);
    }
}

/// Draw on the existing background overlay. An egui Area here would take
/// pointer input from the placer and competing windows.
fn readout(p: &Painter3d, point: Vec3, caption: &str) {
    if let Some(at) = p.cam.project(point) {
        screen_readout(p, at, caption);
    }
}

pub(super) fn screen_readout(p: &Painter3d, at: egui::Pos2, caption: &str) {
    let clip = p.painter.clip_rect();
    if !clip.contains(at) {
        return;
    }
    let galley = p.painter.layout_no_wrap(caption.to_owned(), FontId::proportional(13.), p.pal.ink);
    let size = galley.size() + egui::vec2(12., 6.);
    let wanted = at - egui::vec2(size.x / 2., 14. + size.y);
    let rect = egui::Rect::from_min_size(wanted.max(clip.min).min((clip.max - size).max(clip.min)), size);
    p.painter.rect(
        rect,
        p.mark_radius(),
        p.pal.bar,
        Stroke::new(1., fade(p.pal.ink, 0.35)),
        egui::StrokeKind::Inside,
    );
    p.painter.galley(rect.center() - galley.size() / 2., galley, p.pal.ink);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build::geom::Cam;

    #[test]
    fn placement_panel_guide_ends_on_timeout_or_a_new_world_copy() {
        let root = Uuid::new_v4();
        let at = Instant::now();
        let g = PanelGuide {
            root,
            at,
            guide: Guide::Dimension(1),
        };
        assert_eq!(g.for_preview(root, at + Duration::from_millis(600)), Some(Guide::Dimension(1)));
        assert_eq!(g.for_preview(Uuid::new_v4(), at), None);
        assert_eq!(g.for_preview(root, at + Duration::from_millis(1100)), None);
    }

    fn painted(guide: Guide, heading: f32) -> Vec<egui::epaint::ClippedShape> {
        let ctx = egui::Context::default();
        let eye = Vec3::new(4., -6., 4.);
        let center = Vec3::Z * 0.4;
        let fov = 50.0f32.to_radians();
        let matrix = glam::camera::rh::proj::directx::perspective_infinite_reverse(fov, 4. / 3., 0.05)
            * glam::camera::rh::view::look_at_mat4(eye, center, Vec3::Z);
        let cam = Cam::new(eye, center, matrix, fov, 640., 480., 1.);
        let tilt = Quat::from_rotation_x(0.35);
        let turn = tilt * Quat::from_rotation_z(heading.to_radians());
        let pose = TransformGuide {
            bounds: Bounds {
                center,
                rotation: turn,
                half: Vec3::new(1., 0.25, 0.375),
            },
            contact: Vec3::ZERO,
            turn,
            heading,
            offset: -0.08,
            percent: 125,
        };
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640., 480.))),
                ..Default::default()
            },
            |ui| {
                let mut p = Painter3d::new(
                    ui.ctx().layer_painter(egui::LayerId::background()),
                    &cam,
                    crate::theme::Theme::default().palette(),
                );
                pose.draw(&mut p, guide, 1.);
            },
        );
        out.textures_delta.clear();
        out.shapes
    }
    fn labels(shapes: &[egui::epaint::ClippedShape]) -> Vec<&str> {
        shapes
            .iter()
            .filter_map(|s| {
                if let egui::Shape::Text(t) = &s.shape {
                    Some(t.galley.job.text.as_str())
                } else {
                    None
                }
            })
            .collect()
    }
    fn handle_centers(shapes: &[egui::epaint::ClippedShape]) -> Vec<egui::Pos2> {
        shapes
            .iter()
            .filter_map(|s| {
                if let egui::Shape::Rect(r) = &s.shape
                    && r.rect.width() == r.rect.height()
                {
                    Some(r.rect.center())
                } else {
                    None
                }
            })
            .collect()
    }

    #[test]
    fn placement_rotation_marker_moves_with_the_live_heading_on_a_slope() {
        let first = painted(Guide::Rotation, 0.);
        let second = painted(Guide::Rotation, 75.);
        assert_eq!(labels(&second), vec![format!("{}°", aurora_i18n::number(75., 1))]);
        let a = handle_centers(&first);
        let b = handle_centers(&second);
        assert_eq!((a.len(), b.len()), (1, 1));
        assert!(a[0].distance(b[0]) > 20.);
    }

    #[test]
    fn placement_scale_selects_eight_corners_or_two_matching_axis_faces_and_reports_displayed_dimensions() {
        let uniform = painted(Guide::UniformScale, 15.);
        assert!(labels(&uniform)[0].contains("125%"));
        assert_eq!(handle_centers(&uniform).len(), 8);
        for (axis, (name, value)) in [("X", 2.), ("Y", 0.5), ("Z", 0.75)].into_iter().enumerate() {
            let dim = painted(Guide::Dimension(axis), 15.);
            assert_eq!(handle_centers(&dim).len(), 2);
            assert_eq!(labels(&dim), vec![format!("{name}   {} m", aurora_i18n::number(value, 3))]);
        }
        let offset = painted(Guide::Offset, 15.);
        assert!(labels(&offset)[0].contains(&format!("{} m", aurora_i18n::number(-0.08, 2))));
    }
}

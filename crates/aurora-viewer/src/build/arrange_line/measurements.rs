//! Construction distances belong to the consecutive control-point chords.
//! The curve's sampled arc length remains solely the placement/spacing input.
use crate::build::draw::Painter3d;
use glam::Vec3;

fn segments(points: &[Vec3], tentative: Option<Vec3>) -> impl Iterator<Item = (usize, Vec3, Vec3, f32)> + '_ {
    let points = points.iter().copied().chain(tentative);
    points.clone().zip(points.skip(1)).enumerate().filter_map(|(index, (a, b))| {
        let distance = a.distance(b);
        (a.is_finite() && b.is_finite() && distance.is_finite() && distance >= 0.005).then_some((index, a, b, distance))
    })
}

pub(super) fn draw(p: &Painter3d, points: &[Vec3], tentative: Option<Vec3>, size: f32) {
    let font = egui::FontId::proportional(12. * size.clamp(0.85, 1.4));
    let mut occupied: Vec<egui::Rect> = Vec::new();
    for (index, a, b, distance) in segments(points, tentative) {
        let (Some(start), Some(end)) = (p.cam.project(a), p.cam.project(b)) else {
            continue;
        };
        let delta = end - start;
        if delta.length() < 16. {
            continue;
        }
        let Some(center) = p.cam.project((a + b) * 0.5) else { continue };
        let offset = egui::vec2(-delta.y, delta.x).normalized();
        let label = aurora_i18n::tr!(
            "arrange-line-control-distance",
            from = (index + 1).to_string(),
            to = (index + 2).to_string(),
            length = aurora_i18n::number(f64::from(distance), 2)
        );
        let galley = p.painter.layout_no_wrap(label, font.clone(), p.pal.ink);
        let position = [12., -12., 28., -28.].into_iter().find_map(|spacing| {
            let rect = egui::Rect::from_center_size(center + offset * spacing, galley.size());
            (p.painter.clip_rect().contains_rect(rect) && occupied.iter().all(|used| !used.intersects(rect.expand(3.)))).then_some(rect)
        });
        if let Some(rect) = position {
            let shadow = p.painter.layout_no_wrap(galley.text().to_owned(), font.clone(), p.pal.navy);
            p.painter.galley(rect.min + egui::vec2(1., 1.), shadow, p.pal.navy);
            p.painter.galley(rect.min, galley, p.pal.ink);
            occupied.push(rect);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_builder_line_measurements_use_each_control_chord_including_height() {
        let points = [Vec3::ZERO, Vec3::new(3., 4., 0.), Vec3::new(3., 4., 12.)];
        let lengths: Vec<_> = segments(&points, Some(Vec3::new(6., 8., 12.)))
            .map(|(i, _, _, length)| (i, length))
            .collect();
        assert_eq!(lengths, vec![(0, 5.), (1, 12.), (2, 5.)]);
        assert_eq!(segments(&[Vec3::ZERO, Vec3::ZERO, Vec3::NAN], None).count(), 0);
    }
}

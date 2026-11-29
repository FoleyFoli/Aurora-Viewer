//! A chronological sky-color strip and drawn Sun/Moon markers. The colors follow
//! the native Sun elevation samples for the displayed track, including imported
//! and inherited tracks. They are a time-of-day legend, not an EEP sky render.
use super::Sample;
use egui::{Align2, Color32, FontId, Mesh, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};

const SKY: [(f32, [u8; 3], [u8; 3]); 7] = [
    (-20., [17, 22, 49], [42, 46, 76]),
    (-9., [32, 37, 75], [75, 63, 96]),
    (-6., [67, 58, 97], [148, 95, 121]),
    (-1., [107, 92, 129], [245, 163, 115]),
    (5., [113, 151, 184], [248, 196, 142]),
    (20., [87, 145, 193], [185, 216, 227]),
    (52., [71, 128, 184], [159, 206, 231]),
];

fn colors(elevation: f32) -> [Color32; 2] {
    let upper = SKY.partition_point(|s| s.0 < elevation).clamp(1, SKY.len() - 1);
    let (lo, a, b) = SKY[upper - 1];
    let (hi, c, d) = SKY[upper];
    let w = ((elevation - lo) / (hi - lo)).clamp(0., 1.);
    let blend = |a: [u8; 3], b: [u8; 3]| {
        let channel = |i: usize| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * w).round() as u8;
        Color32::from_rgb(channel(0), channel(1), channel(2))
    };
    [blend(a, c), blend(b, d)]
}

fn phase(z: f32) -> u8 {
    if z >= 0. {
        2
    } else if z >= -6. {
        1
    } else {
        0
    }
}

pub(super) fn ribbon(painter: &Painter, rect: Rect, samples: &[Sample]) {
    if samples.len() < 2 {
        return;
    }
    let painter = painter.with_clip_rect(rect);
    let end = samples.len() - 1;
    let x = |i: usize| rect.left() + rect.width() * samples[i].time;
    let mut mesh = Mesh::default();
    for (i, pair) in samples.iter().enumerate() {
        let [top, bottom] = colors(pair.elevation[0]);
        mesh.colored_vertex(pos2(x(i), rect.top()), top);
        mesh.colored_vertex(pos2(x(i), rect.bottom()), bottom);
        if i > 0 {
            let n = 2 * i as u32;
            mesh.add_triangle(n - 2, n - 1, n);
            mesh.add_triangle(n, n - 1, n + 1);
        }
    }
    painter.add(Shape::mesh(mesh));
    // Fixed positions prevent stars from flickering across frames. Twilight
    // fades them from the sampled Sun on the same time axis as the graph.
    for i in 0..140 {
        let u = ((i * 571 + 139) % 1440) as f32 / 1440.;
        let right = samples.partition_point(|s| s.time < u).clamp(1, end);
        let (a, b) = (samples[right - 1], samples[right]);
        let w = (u - a.time) / (b.time - a.time);
        let sun = a.elevation[0] + w * (b.elevation[0] - a.elevation[0]);
        let a = ((-3. - sun) / 13.).clamp(0., 1.);
        if a > 0.02 {
            let y = rect.top() + 2. + ((i * 37 + 5) % 81) as f32 / 100. * rect.height();
            let alpha = (a * (95 + (i % 6) * 19) as f32) as u8;
            painter.circle_filled(
                pos2(rect.left() + u * rect.width(), y),
                0.5 + 0.13 * (i % 3) as f32,
                Color32::from_rgba_unmultiplied(244, 243, 251, alpha),
            );
        }
    }
    let mut hills = Mesh::default();
    let hill = Color32::from_rgba_unmultiplied(34, 44, 62, 140);
    for i in 0..=72 {
        let t = i as f32 / 72.;
        let h = 0.81 + 0.06 * (17. * t + 1.7).sin() + 0.035 * (43. * t + 0.2).sin() + 0.015 * (84. * t).sin();
        let xx = rect.left() + rect.width() * t;
        hills.colored_vertex(pos2(xx, rect.top() + rect.height() * h), hill);
        hills.colored_vertex(pos2(xx, rect.bottom()), hill);
        if i > 0 {
            let n = i * 2;
            hills.add_triangle(n - 2, n - 1, n);
            hills.add_triangle(n, n - 1, n + 1);
        }
    }
    painter.add(Shape::mesh(hills));
    // A phase name must fit its visible stretch, including near the clock seam.
    let mut start = 0;
    let mut current = phase(samples[0].elevation[0]);
    for i in 1..=end {
        let next = phase(samples[i].elevation[0]);
        if next != current || i == end {
            let (name, ink) = match current {
                2 => (aurora_i18n::tr!("ui-eep-ribbon-daylight"), Color32::from_rgb(21, 37, 52)),
                1 => (aurora_i18n::tr!("ui-eep-ribbon-twilight"), Color32::WHITE),
                _ => (aurora_i18n::tr!("ui-eep-ribbon-night"), Color32::WHITE),
            };
            let galley = painter.layout_no_wrap(name.to_owned(), FontId::proportional(11.), ink);
            if x(i) - x(start) >= galley.size().x + 12. {
                let center = pos2((x(i) + x(start)) * 0.5, rect.center().y);
                painter.galley(Align2::CENTER_CENTER.anchor_size(center, galley.size()).min, galley, ink);
            }
            start = i;
            current = next;
        }
    }
}

pub(super) fn body_mark(painter: &Painter, center: Pos2, moon: bool, color: Color32, background: Color32) {
    painter.circle_filled(center, 8.5, background);
    if moon {
        // Triangulate the crescent instead of covering a disk with a second opaque
        // disk. Its cut-out remains transparent over the backing and plot.
        let mut m = Mesh::default();
        for i in 0..=20 {
            let y = -1. + 2. * i as f32 / 20.;
            let half = (1. - y * y).max(0.).sqrt();
            let right = half.min(0.55 - half);
            for x in [-half, right] {
                let tilted = vec2(0.94 * x - 0.34 * y, 0.34 * x + 0.94 * y);
                m.colored_vertex(center + 6.6 * tilted, color);
            }
            if i > 0 {
                let n = 2 * i;
                m.add_triangle(n - 2, n - 1, n);
                m.add_triangle(n, n - 1, n + 1);
            }
        }
        painter.add(Shape::mesh(m));
    } else {
        painter.circle_filled(center, 3.6, color);
        for i in 0..8 {
            let a = i as f32 * std::f32::consts::FRAC_PI_4;
            let v = vec2(a.cos(), a.sin());
            painter.line_segment([center + v * 5.4, center + v * 7.4], Stroke::new(1.4, color));
        }
    }
}

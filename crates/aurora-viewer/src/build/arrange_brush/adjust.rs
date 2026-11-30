//! Brush shares the relative mouse capture used by Place, with its own scale
//! in metres and a frozen surface contact while the modifier is held.
use super::*;
use crate::build::object_placer::PlacementAdjustment;

#[derive(Clone, Copy)]
pub(super) struct Adjustment {
    mode: PlacementAdjustment,
    anchor: SurfaceHit,
    start: f32,
}
impl BuildTool {
    pub(crate) fn begin_brush_adjustment(&mut self, mode: PlacementAdjustment) -> bool {
        let b = &mut self.arrange_brush;
        if !b.enabled || b.drawing || b.erasing {
            return false;
        }
        let Some(anchor) = b.cursor else { return false };
        b.adjustment = Some(Adjustment {
            mode,
            anchor,
            start: b.value(mode),
        });
        true
    }
    pub(crate) fn brush_adjusting_at(&self) -> Option<Vec3> {
        self.arrange_brush.adjustment.map(|a| a.anchor.point)
    }
    pub(crate) fn brush_adjust_by(&mut self, dx: f32, dy: f32) {
        let b = &mut self.arrange_brush;
        let Some(a) = b.adjustment else { return };
        let delta = if a.mode == PlacementAdjustment::Rotation { dx } else { -dy };
        b.set_value(a.mode, b.value(a.mode) + delta * 0.025);
    }
    pub(crate) fn finish_brush_adjustment(&mut self, cancel: bool) {
        let b = &mut self.arrange_brush;
        if let Some(a) = b.adjustment.take()
            && cancel
        {
            b.set_value(a.mode, a.start);
        }
    }
}
impl Brush {
    fn value(&self, mode: PlacementAdjustment) -> f32 {
        match mode {
            PlacementAdjustment::Offset => self.height,
            PlacementAdjustment::Rotation => self.spacing,
            PlacementAdjustment::Scale => self.radius,
        }
    }
    fn set_value(&mut self, mode: PlacementAdjustment, value: f32) {
        match mode {
            PlacementAdjustment::Offset => self.height = value.clamp(-128., 128.),
            PlacementAdjustment::Rotation => self.spacing = value.clamp(0.25, 16.),
            PlacementAdjustment::Scale => self.radius = value.clamp(0.25, 32.),
        }
        self.hover = None;
    }
    pub(super) fn anchor(&self) -> Option<SurfaceHit> {
        self.adjustment.map(|a| a.anchor)
    }
    pub(super) fn draw_adjustment(&self, p: &Painter3d, follows_slope: bool) {
        let Some(adj) = self.adjustment else { return };
        let normal = adj.anchor.normal.normalize_or(Vec3::Z);
        let at = adj.anchor.point + normal * 0.035;
        let right = -p.cam.left;
        let horizontal = (right - normal * normal.dot(right)).normalize_or(normal.any_orthonormal_vector());
        let (start, end, color, name) = match adj.mode {
            PlacementAdjustment::Offset => {
                let axis = if follows_slope { normal } else { Vec3::Z };
                (
                    at,
                    at + axis * self.height,
                    super::super::draw::axis_color(&p.pal, 2),
                    aurora_i18n::tr!("placer-offset-amount"),
                )
            }
            PlacementAdjustment::Rotation => {
                let half = horizontal * self.spacing * 0.5;
                (at - half, at + half, p.pal.success, aurora_i18n::tr!("arrange-brush-spacing"))
            }
            PlacementAdjustment::Scale => (
                at,
                at + horizontal * self.radius,
                p.pal.violet_light,
                aurora_i18n::tr!("arrange-brush-radius"),
            ),
        };
        if adj.mode == PlacementAdjustment::Offset {
            let axis = if follows_slope { normal } else { Vec3::Z };
            let margin = p.cam.meters_for_points(end, 18.);
            p.line_cased(end, end + axis * margin * if self.height < 0. { -1. } else { 1. }, color, 1.);
        }
        p.line_cased(start, end, color, 2.);
        p.square(start, 5., color, egui::Stroke::new(1., p.pal.navy));
        p.square(end, 7., color, egui::Stroke::new(1., p.pal.navy));
        if let Some(pos) = p.cam.project(end) {
            let value = self.value(adj.mode);
            let sign = if adj.mode == PlacementAdjustment::Offset && value > 0. {
                "+"
            } else {
                ""
            };
            super::super::placement_gizmos::screen_readout(
                p,
                pos,
                &format!("{}   {}{} m", name, sign, aurora_i18n::number(f64::from(value), 2)),
            );
        }
    }
}

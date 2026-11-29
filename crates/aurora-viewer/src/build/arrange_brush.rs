//! A stroke stays local until the resident accepts its visible target centres.
use super::{
    BuildSettings, BuildTool,
    draw::Painter3d,
    placer_surface::{GroupSurfaces, SurfaceHit, SurfaceMode},
};
use crate::{scene::Scene, world::World};
use glam::Vec3;
use std::collections::HashSet;
use uuid::Uuid;

pub(super) const LIMIT: usize = 32;

pub(super) struct Brush {
    pub(super) enabled: bool,
    pub(super) radius: f32,
    pub(super) spacing: f32,
    pub(super) density: u32,
    pub(super) dots: Vec<Vec3>,
    cursor: Option<SurfaceHit>,
    last: Option<Vec3>,
    drawing: bool,
    seed: u64,
    surfaces: GroupSurfaces,
    excluded: HashSet<usize>,
    region: Option<u64>,
    mode: Option<SurfaceMode>,
}

impl Default for Brush {
    fn default() -> Self {
        Self {
            enabled: false,
            radius: 3.,
            spacing: 1.5,
            density: 4,
            dots: Vec::new(),
            cursor: None,
            last: None,
            drawing: false,
            seed: 1,
            surfaces: Default::default(),
            excluded: Default::default(),
            region: None,
            mode: None,
        }
    }
}

fn unit(seed: &mut u64) -> f32 {
    *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    (*seed >> 40) as f32 / 16777216.
}

impl Brush {
    pub(super) fn clear(&mut self) {
        self.dots.clear();
        self.last = None;
        self.drawing = false;
        self.region = None;
        self.mode = None;
    }
    fn stamp(&mut self, world: &World, scene: &Scene, hit: SurfaceHit, mode: SurfaceMode) {
        let Some((region, _)) = BuildTool::region_at(world, hit.point) else {
            return;
        };
        if self.region.is_some_and(|r| r != region) || self.dots.len() >= LIMIT {
            return;
        }
        self.region = Some(region);
        self.mode = Some(mode);
        for _ in 0..self.density {
            let angle = unit(&mut self.seed) * std::f32::consts::TAU;
            let radius = self.radius * unit(&mut self.seed).sqrt();
            let hint = hit.point + radius * Vec3::new(angle.cos(), angle.sin(), 0.);
            let Some(s) = self.surfaces.below(world, scene, hint, mode, &self.excluded) else {
                continue;
            };
            if BuildTool::region_at(world, s.point).is_some_and(|(r, _)| r == region)
                && self
                    .dots
                    .iter()
                    .all(|old| old.truncate().distance_squared(s.point.truncate()) >= self.spacing * self.spacing)
                && world.rlva_can_place_at(s.point)
            {
                self.dots.push(s.point);
                if self.dots.len() == LIMIT {
                    break;
                }
            }
        }
    }
}

impl BuildTool {
    pub(crate) fn brush_enabled(&self) -> bool {
        self.arrange_brush.enabled
    }

    pub(crate) fn set_brush_enabled(&mut self, world: &World, on: bool) {
        if self.brush_enabled() == on {
            return;
        }
        self.arrange_ready(world);
        self.arrange_brush.enabled = on;
    }

    pub(super) fn cancel_arrange_brush(&mut self) {
        self.arrange_brush.clear();
        self.arrange_brush.cursor = None;
        self.arrange_brush.enabled = false;
        self.arrange_batch = None;
    }

    pub(super) fn brush_blocked(&mut self) {
        self.arrange_brush.cursor = None;
        self.arrange_brush.drawing = false;
        self.arrange_brush.last = None;
    }

    pub(super) fn brush_point(&mut self, world: &World, s: &BuildSettings, scene: &Scene, cursor: (f32, f32), down: bool) {
        let ray = self.placement_aim_ray(cursor);
        let far = s.select_limit().map_or(512., |limit| ray.0.distance(world.agent.position) + limit);
        let mode = self.object_placer.mode;
        let brush = &mut self.arrange_brush;
        if brush.mode.is_some_and(|m| m != mode) {
            brush.clear();
        }
        if mode == SurfaceMode::Navmesh || world.rlva_drops_picks() || self.object_placer.sources.current_item(world).is_none() {
            self.brush_blocked();
            return;
        }
        brush.cursor = brush
            .surfaces
            .aim(world, scene, ray, far, mode, &brush.excluded)
            .filter(|h| world.rlva_can_place_at(h.point) && s.select_limit().is_none_or(|d| h.point.distance(world.agent.position) <= d));
        let Some(hit) = brush.cursor else {
            brush.last = None;
            return;
        };
        if down {
            brush.drawing = true;
            brush.last = None;
            brush.seed = Uuid::new_v4().as_u128() as u64;
        }
        if !brush.drawing {
            return;
        }
        let step = (brush.radius * 0.5).max(brush.spacing).max(0.15);
        let previous = brush.last.unwrap_or(hit.point);
        let delta = hit.point - previous;
        if brush.last.is_none() {
            brush.stamp(world, scene, hit, mode);
            brush.last = Some(hit.point);
        } else if delta.length() >= step {
            let count = (delta.length() / step).floor().min(LIMIT as f32) as usize;
            let dir = delta.normalize_or_zero();
            for n in 1..=count {
                if brush.dots.len() == LIMIT {
                    break;
                }
                let point = previous + dir * (n as f32 * step);
                brush.stamp(world, scene, SurfaceHit { point, ..hit }, mode);
                brush.last = Some(point);
            }
        }
    }

    pub(super) fn brush_draw(&self, p: &Painter3d) {
        let b = &self.arrange_brush;
        if let Some(hit) = b.cursor {
            let at = hit.point + Vec3::Z * 0.035;
            let u = hit.normal.any_orthonormal_vector() * b.radius;
            let v = hit.normal.cross(u);
            let mut last = at + u;
            for i in 1..=32 {
                let (sn, cs) = (i as f32 * std::f32::consts::TAU / 32.).sin_cos();
                let next = at + u * cs + v * sn;
                p.line_cased(last, next, p.pal.ink, 1.);
                last = next;
            }
        }
        for point in &b.dots {
            p.square(*point + Vec3::Z * 0.04, 5., p.pal.success, egui::Stroke::NONE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arrange_brush_maintains_spacing_and_caps_a_draft_on_the_picked_terrain() {
        let (world, scene, _, _) = crate::build::placement_group::tests::fixture(1);
        let mut brush = Brush {
            radius: 4.,
            spacing: 1.2,
            density: 16,
            ..Default::default()
        };
        for n in 0..24 {
            let hit = SurfaceHit {
                point: Vec3::new(122. + n as f32 * 1.5, 70., 0.),
                normal: Vec3::Z,
                target: None,
            };
            brush.stamp(&world, &scene, hit, SurfaceMode::Terrain);
        }
        assert_eq!(brush.dots.len(), LIMIT);
        for (i, p) in brush.dots.iter().enumerate() {
            assert!((p.z - (p.x - 96.) * 0.25).abs() < 0.002);
            assert!(brush.dots[..i].iter().all(|old| old.truncate().distance(p.truncate()) >= 1.1999));
        }
        brush.clear();
        assert!(brush.dots.is_empty());
    }
}

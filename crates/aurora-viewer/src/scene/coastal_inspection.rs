//! Sample the rendered shelf beside the region the user is standing in.
use super::*;
use glam::Vec2;

#[derive(Clone, Copy)]
pub(crate) enum EdgeGround {
    Reserved,
    Missing,
    Height(f32),
}

fn offshore_sample(size: Vec2, focus: Vec2) -> (usize, Vec2) {
    // Stay just inside a corner along the seam. A sample on the exact corner
    // can belong to two sides of a region or to a diagonal neighbor.
    let along = focus.clamp(Vec2::splat(0.25), size - Vec2::splat(0.25));
    let edges = [
        (Vec2::new(0., along.y), Vec2::NEG_X),
        (Vec2::new(size.x, along.y), Vec2::X),
        (Vec2::new(along.x, 0.), Vec2::NEG_Y),
        (Vec2::new(along.x, size.y), Vec2::Y),
    ];
    let mut side = 0;
    for index in 1..edges.len() {
        if focus.distance_squared(edges[index].0) < focus.distance_squared(edges[side].0) {
            side = index;
        }
    }
    let (point, normal) = edges[side];
    (side, point + normal * 16.0)
}

impl Scene {
    pub(crate) fn coastal_edge_ground(&self, world: &World, focus: Vec2) -> Option<(usize, EdgeGround)> {
        let (x, y) = world.main_origin()?;
        let region = world.regions.get(&world.main_region?)?;
        let size = Vec2::new(region.heightmap.size_x as f32, region.heightmap.size_y as f32);
        if !self.extend_ocean_terrain
            || self.coast.anchor != Some([i64::from(x), i64::from(y)])
            || !focus.is_finite()
            || size.min_element() < 1.0
        {
            return None;
        }
        let (side, sample) = offshore_sample(size, focus);
        let global = sample.as_dvec2() + DVec2::new(f64::from(x), f64::from(y));
        let ground = if self.coast.occupied.iter().any(|r| r.contains(global)) {
            EdgeGround::Reserved
        } else if let Some(bed) = self.rendered_coastal_bed(world, sample.extend(0.0)) {
            // Exterior water is drawn at the main region's water level, even
            // beside a neighbor that supplied geometry at a different height.
            EdgeGround::Height(bed.height - world.main_water_height())
        } else {
            EdgeGround::Missing
        };
        Some((side, ground))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn coastal_readout_follows_the_focus_on_rectangular_regions() {
        let size = Vec2::new(512., 256.);
        for (p, side, sample) in [
            (Vec2::new(-120., 81.), 0, Vec2::new(-16., 81.)),
            (Vec2::new(505., 76.), 1, Vec2::new(528., 76.)),
            (Vec2::new(300., 3.), 2, Vec2::new(300., -16.)),
            (Vec2::new(175., 455.), 3, Vec2::new(175., 272.)),
        ] {
            assert_eq!(offshore_sample(size, p), (side, sample));
        }
    }
}

//! Group counterpart of the bounds in LLManipTranslate::handleHover:
//! intersect the legal displacements of every root before updating any pose.
//! Parcel checks and simulator-owned IDs are still validated by the caller.
use super::GroupIssue;
use crate::world::World;
use aurora_net::RegionHandle;
use glam::Vec3;

pub(super) const MAX_Z: f32 = 4096.;

pub(super) fn minimum_z(world: &World, at: Vec3, size: Vec3) -> f32 {
    world.ground_height(at).map_or(f32::NEG_INFINITY, |z| z - 0.5 * size.length())
}

pub(super) fn at_height((origin, dir): (Vec3, Vec3), height: f32, far: f32) -> Option<Vec3> {
    let dir = dir.try_normalize()?;
    let t = (height - origin.z) / dir.z;
    (origin.is_finite() && t.is_finite() && t >= 0. && t <= far).then(|| origin + dir * t)
}

pub(super) struct Interval {
    lo: f64,
    hi: f64,
}

impl Default for Interval {
    fn default() -> Self {
        Self {
            lo: f64::NEG_INFINITY,
            hi: f64::INFINITY,
        }
    }
}

impl Interval {
    pub(super) fn include(&mut self, from: f32, lo: f32, hi: f32) -> Result<(), GroupIssue> {
        if !from.is_finite() || lo.is_nan() || hi.is_nan() {
            return Err(GroupIssue::Region);
        }
        self.lo = self.lo.max(f64::from(lo) - f64::from(from));
        self.hi = self.hi.min(f64::from(hi) - f64::from(from));
        (self.lo <= self.hi).then_some(()).ok_or(GroupIssue::Region)
    }

    pub(super) fn constrain(&self, delta: f32) -> Result<f64, GroupIssue> {
        delta
            .is_finite()
            .then(|| f64::from(delta).clamp(self.lo, self.hi))
            .ok_or(GroupIssue::Region)
    }
}

#[derive(Default)]
pub(super) struct Horizontal {
    x: Interval,
    y: Interval,
}

impl Horizontal {
    pub(super) fn include(&mut self, world: &World, handle: RegionHandle, at: Vec3) -> Result<(), GroupIssue> {
        let origin = world.region_offset(handle).ok_or(GroupIssue::Region)?;
        let region = world.regions.get(&handle).ok_or(GroupIssue::Region)?;
        // A root has a region-scoped local ID. Keep it in its starting
        // region even if the viewer also renders a neighbour. Region widths
        // can differ on OpenSim, and their east/north edges are exclusive.
        let east = (origin.x + region.heightmap.size_x as f32).next_down();
        let north = (origin.y + region.heightmap.size_y as f32).next_down();
        self.x.include(at.x, origin.x, east)?;
        self.y.include(at.y, origin.y, north)
    }

    pub(super) fn translation(&self, delta: Vec3) -> Result<Translation, GroupIssue> {
        Ok(Translation {
            x: self.x.constrain(delta.x)?,
            y: self.y.constrain(delta.y)?,
            z: delta.z,
        })
    }
}

pub(super) struct Translation {
    x: f64,
    y: f64,
    z: f32,
}

impl Translation {
    pub(super) fn apply(&self, at: Vec3) -> Vec3 {
        // Adding in f32 can round a constrained position onto the adjoining
        // region just beyond the exclusive endpoint.
        Vec3::new((f64::from(at.x) + self.x) as f32, (f64::from(at.y) + self.y) as f32, at.z + self.z)
    }
}

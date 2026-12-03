//! Preserve a group's exact member poses and inventory choices when its guide moves.
//! On a later reshape the stored offsets are interpreted in the new surface frames.
use super::*;
use crate::build::draft_gizmo::PoseChange;
use std::collections::HashMap;

impl SavedLine {
    pub(in crate::build) fn transformed_anchors(
        &self,
        world: &World,
        scene: &Scene,
        change: &PoseChange<'_>,
        off: Vec3,
        surfaces: &mut GroupSurfaces,
    ) -> Option<Vec<Vec3>> {
        let excluded = HashSet::new();
        self.anchors
            .iter()
            .map(|point| {
                let at = change.point(off + Vec3::from_array(*point));
                match change.surface() {
                    Some(mode) => surfaces
                        .below(world, scene, at - Vec3::Z * change.height_delta(), mode, &excluded)
                        .map(|h| h.point),
                    None => Some(at),
                }
            })
            .collect()
    }

    pub(in crate::build) fn transformed(
        &self,
        world: &World,
        scene: &Scene,
        change: &PoseChange<'_>,
        off: Vec3,
        poses: &HashMap<Uuid, DraftEntry>,
        surfaces: &mut GroupSurfaces,
    ) -> Option<SavedLine> {
        let mut row = self.clone();
        let anchors = self.transformed_anchors(world, scene, change, off, surfaces)?;
        let excluded = HashSet::new();
        if let Some(mode) = change.surface() {
            row.terrain = mode == SurfaceMode::Terrain;
            row.stable_ground = mode == SurfaceMode::Stable;
        }
        if anchors
            .iter()
            .any(|p| !p.is_finite() || !world.rlva_can_place_at(*p) || BuildTool::region_at(world, *p).map(|r| r.0) != world.main_region)
        {
            return None;
        }
        row.anchors = anchors.iter().map(|p| (*p - off).to_array()).collect();
        let factor = change.factor();
        if factor != 1. {
            row.transform = row.transform.map(|recipe| recipe.rescaled_for_group(factor));
        }
        row.spacing *= factor;
        row.lateral *= factor;
        if !row.follow_path {
            // Preserve the formation's world-facing heading even if the resident
            // later replaces its objects and the old per-slot rotations disappear.
            let yaw = row.yaw_deg.to_radians();
            let heading = change.rotation() * Vec3::new(yaw.cos(), yaw.sin(), 0.);
            if heading.truncate().length_squared() > 1e-8 {
                row.yaw_deg = heading.y.atan2(heading.x).to_degrees();
            }
        }
        row.height = row.height * factor + change.height_delta();
        let path = Path::with_prefix(row.mode, &anchors, row.smooth, row.leading_spans);
        let (stops, tangents) = repeat_stops(&path, row.members.len(), row.spacing, row.mode);
        if stops.len() != row.members.len() {
            return None;
        }
        let mode = row.surface_mode();
        row.slots.clear();
        for ((id, at), tangent) in row.members.iter().zip(stops).zip(tangents) {
            let entry = poses.get(id)?;
            let foot = lateral_position(at, tangent, row.lateral);
            let hit = surfaces.below(world, scene, foot, mode, &excluded)?;
            if !world.rlva_can_place_at(hit.point) {
                return None;
            }
            let frame = slot_frame(hit.normal, slot_heading(tangent, row.follow_path, row.yaw_deg), row.follow_slope);
            let root = off + Vec3::from_array(entry.position);
            row.slots.push(LineSlot {
                item: entry.item,
                rotation: (frame.inverse() * Quat::from_array(entry.rotation)).normalize().to_array(),
                offset: (frame.inverse() * (root - (hit.point + Vec3::Z * row.height))).to_array(),
                scale: entry.scale,
                estimated_li: entry.estimated_li,
            });
        }
        Some(row)
    }
}

//! Reproject completed authored rays onto the current local water lattice.
//! Simulator terrain and water planes always come from the current baseline.
use super::{WaterGround, water_bed};
use glam::{IVec2, Vec2};
use std::sync::Arc;

const SIDE: i32 = 64;

pub(super) struct Grid {
    pub snapshot: Arc<water_bed::Snapshot>,
    pub region: u64,
    pub origin: [f32; 2],
    pub extent: f32,
    pub hits: Vec<Option<(u8, f32)>>,
    pub water: Arc<[[f32; 2]]>,
    pub valid: u64,
}

impl Grid {
    fn offset(&self, base: &WaterGround) -> Option<IVec2> {
        if self.region != base.region || self.extent != base.extent || self.extent <= 0.0 {
            return None;
        }
        let cells = (Vec2::from_array(base.origin) - Vec2::from_array(self.origin)) * (SIDE as f32 / self.extent);
        let snapped = cells.round();
        if !cells.is_finite() || snapped.abs().max_element() >= SIDE as f32 || (cells - snapped).abs().max_element() > 0.001 {
            return None;
        }
        Some(snapped.as_ivec2())
    }

    pub fn overlaps(&self, base: &WaterGround) -> bool {
        self.offset(base).is_some()
    }

    pub fn retain_valid(&mut self, next: u64) -> bool {
        // A removed or moved contributor cannot come back under an old hit.
        let prior = self.valid;
        self.valid &= next;
        self.valid != prior
    }
}

// A fully covering, newer window supersedes all older rays. Avoid checking
// transforms from the backup window unless it can contribute to this frame.
pub(super) fn window_count(base: &WaterGround, grids: &[Option<Grid>; 2]) -> usize {
    if grids[0].as_ref().is_some_and(|g| g.offset(base) == Some(IVec2::ZERO)) {
        1
    } else {
        2
    }
}

pub(super) fn compose(base: &WaterGround, terrain: &[Option<f32>], grids: &[Option<Grid>; 2]) -> WaterGround {
    let mut result = base.clone();
    let mut merged: Option<Vec<[f32; 2]>> = None;
    // Newer coverage supersedes earlier misses, moved objects and changed
    // water levels. An older window can still supply its non-overlapping side.
    for grid in grids[..window_count(base, grids)].iter().rev().flatten() {
        let Some(delta) = grid.offset(base) else { continue };
        if grid.valid == 0 && merged.is_none() {
            continue;
        }
        for (i, &[fallback, water]) in base.heights.iter().enumerate() {
            let cell = IVec2::new(i as i32 % SIDE, i as i32 / SIDE) + delta;
            if cell.min_element() < 0 || cell.max_element() >= SIDE {
                continue;
            }
            let j = (cell.x + cell.y * SIDE) as usize;
            let authored = grid.hits[j]
                .filter(|(owner, _)| (grid.valid & (1 << owner)) != 0 && grid.water[j][1] == water)
                .map(|(_, h)| h);
            let z = water_bed::combine(terrain[i], authored, fallback);
            if let Some(heights) = &mut merged {
                heights[i][0] = z;
            } else if z != fallback {
                merged.get_or_insert_with(|| base.heights.to_vec())[i][0] = z;
            }
        }
    }
    if let Some(heights) = merged {
        result.heights = heights.into();
    }
    result
}

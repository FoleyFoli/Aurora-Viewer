//! Keep known regions out of the render-only coast, even with a large world-map cache.
use super::{DOMAIN_HALF, Rect};
use glam::DVec2;

pub(crate) const MAX_FOOTPRINTS: usize = 512;

pub(crate) fn sort_footprints(rects: &mut Vec<Rect>) {
    rects.sort_unstable_by(|a, b| {
        a.min
            .x
            .total_cmp(&b.min.x)
            .then(a.min.y.total_cmp(&b.min.y))
            .then(a.max.x.total_cmp(&b.max.x))
            .then(a.max.y.total_cmp(&b.max.y))
    });
    rects.dedup();
}

// A merge is exact only when both rectangles have the same perpendicular span.
fn merge_runs(rects: &mut Vec<Rect>, axis: usize) {
    let other = 1 - axis;
    rects.sort_unstable_by(|a, b| {
        a.min[other]
            .total_cmp(&b.min[other])
            .then(a.max[other].total_cmp(&b.max[other]))
            .then(a.min[axis].total_cmp(&b.min[axis]))
    });
    let mut count = 0;
    for read in 0..rects.len() {
        let rect = rects[read];
        if count > 0 {
            let last: &mut Rect = &mut rects[count - 1];
            if last.min[other] == rect.min[other] && last.max[other] == rect.max[other] && rect.min[axis] <= last.max[axis] {
                last.max[axis] = last.max[axis].max(rect.max[axis]);
                continue;
            }
        }
        rects[count] = rect;
        count += 1;
    }
    rects.truncate(count);
}

pub(crate) fn compact_footprints(rects: &mut Vec<Rect>, origin: DVec2) {
    sort_footprints(rects);
    // Small ordinary neighborhoods already make a cheap coverage query.
    if rects.len() <= 32 {
        return;
    }
    merge_runs(rects, 0);
    merge_runs(rects, 1);
    if rects.len() > MAX_FOOTPRINTS {
        // A fragmented map can defeat exact run merging. Keep all occupancy
        // inside a smaller square exactly, and reserve all four outer strips.
        // This limits deep seafloor coverage before sacrificing any real sim.
        // The square follows the main region. Camera movement has no effect.
        let domain_min = origin - DVec2::splat(DOMAIN_HALF as f64);
        let domain_max = origin + DVec2::splat(DOMAIN_HALF as f64);
        let mut half = DOMAIN_HALF;
        while rects.len() + 4 > MAX_FOOTPRINTS {
            half /= 2;
            let min = origin - DVec2::splat(half as f64);
            let max = origin + DVec2::splat(half as f64);
            rects.retain_mut(|r| {
                r.min = r.min.max(min);
                r.max = r.max.min(max);
                r.min.cmplt(r.max).all()
            });
            merge_runs(rects, 0);
            merge_runs(rects, 1);
        }
        let min = origin - DVec2::splat(half as f64);
        let max = origin + DVec2::splat(half as f64);
        for (lo, hi) in [
            (domain_min, DVec2::new(min.x, domain_max.y)),
            (DVec2::new(max.x, domain_min.y), domain_max),
            (DVec2::new(min.x, domain_min.y), DVec2::new(max.x, min.y)),
            (DVec2::new(min.x, max.y), DVec2::new(max.x, domain_max.y)),
        ] {
            if lo.cmplt(hi).all() {
                rects.push(Rect { min: lo, max: hi });
            }
        }
    }
    sort_footprints(rects);
}

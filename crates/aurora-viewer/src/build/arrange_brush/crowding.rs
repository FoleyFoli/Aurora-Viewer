//! Brush spacing across saved strokes. Each candidate inspects nearby cells
//! only. A successful dab extends the index without walking the draft again.
use super::*;
use crate::build::local_draft::{DraftBook, DraftEntry};

#[derive(Default)]
pub(super) struct Crowding {
    revision: Option<u64>,
    cells: HashMap<(i32, i32), Vec<Vec3>>,
    live: HashMap<Uuid, (Uuid, Option<Vec3>)>,
    cell_size: f32,
    templates: u64,
}
impl Crowding {
    fn cell(&self, p: Vec3) -> (i32, i32) {
        ((p.x / self.cell_size).floor() as i32, (p.y / self.cell_size).floor() as i32)
    }
    fn insert(&mut self, p: Vec3) {
        let key = self.cell(p);
        self.cells.entry(key).or_default().push(p);
    }
    fn point(world: &World, scene: &Scene, entry: &DraftEntry) -> Option<Vec3> {
        let (at, rotation, size) = if let DraftStatus::Published(root) = entry.status {
            let o = world.objects.get(world.objects.index_of_uuid(&root)?)?;
            if Some(o.key.region) != world.main_region {
                return None;
            }
            (o.position, o.rotation, Some(o.scale))
        } else {
            (Vec3::from_array(entry.position), Quat::from_array(entry.rotation), None)
        };
        if let Some((_, authored, lo, hi, false)) = scene.arrange_template_pose(world, entry.item) {
            let scale = size.map_or(Vec3::from_array(entry.scale), |s| s / authored.max(Vec3::splat(0.001)));
            let center = rotation * ((lo + hi) * scale * 0.5);
            let half_height = (rotation.inverse() * Vec3::Z).abs().dot((hi - lo) * scale * 0.5);
            return Some(at + center - Vec3::Z * half_height);
        }
        Some(at)
    }
    pub(super) fn sync(&mut self, world: &World, scene: &Scene, book: &DraftBook, spacing: f32, press: bool) -> bool {
        let templates = scene.arrange_template_revision();
        if self.revision == Some(book.revision()) && self.cell_size == spacing && self.templates == templates {
            if self.live.is_empty() {
                return false;
            }
            // A grid transform changes the visible location without editing its journal row.
            // Check touched residents during hover; the button edge also reconciles kills.
            let dirty: Vec<_> = if press {
                self.live.keys().copied().collect()
            } else {
                world
                    .objects
                    .touched()
                    .iter()
                    .filter_map(|&i| world.objects.get(i))
                    .map(|o| o.full_id)
                    .filter(|id| self.live.contains_key(id))
                    .collect()
            };
            let mut changed = false;
            for root in dirty {
                let (id, old) = self.live[&root];
                let new = book.entry(id).and_then(|e| Self::point(world, scene, e));
                if old == new {
                    continue;
                }
                if let Some(p) = old {
                    let key = self.cell(p);
                    if let Some(bucket) = self.cells.get_mut(&key)
                        && let Some(index) = bucket.iter().position(|q| *q == p)
                    {
                        bucket.swap_remove(index);
                        if bucket.is_empty() {
                            self.cells.remove(&key);
                        }
                    }
                }
                if let Some(p) = new {
                    self.insert(p);
                }
                self.live.insert(root, (id, new));
                changed = true;
            }
            return changed;
        }
        self.cells.clear();
        self.live.clear();
        self.cell_size = spacing;
        self.templates = templates;
        for entry in book.brush_entries() {
            let pos = Self::point(world, scene, entry);
            if let DraftStatus::Published(root) = entry.status {
                self.live.insert(root, (entry.id, pos));
            }
            if let Some(p) = pos {
                self.insert(p);
            }
        }
        self.revision = Some(book.revision());
        true
    }
    pub(super) fn accepts(&self, p: Vec3) -> bool {
        let (x, y) = self.cell(p);
        (-1..=1).all(|dx| {
            (-1..=1).all(|dy| {
                self.cells.get(&(x + dx, y + dy)).is_none_or(|points| {
                    points.iter().all(|q| {
                        let d = *q - p;
                        let h = d.truncate().length_squared();
                        h >= self.cell_size.powi(2) || d.z.abs() > 1.0 + h.sqrt() * 0.75
                    })
                })
            })
        })
    }
    pub(super) fn extend(&mut self, book: &DraftBook, positions: &[Vec3]) {
        for &p in positions {
            self.insert(p);
        }
        self.revision = Some(book.revision());
    }
    pub(super) fn positions(world: &World, scene: &Scene, entries: &[DraftEntry]) -> Vec<Vec3> {
        entries.iter().filter_map(|e| Self::point(world, scene, e)).collect()
    }
    pub(super) fn permit(&self, world: &World, scene: &Scene, entry: &DraftEntry) -> bool {
        Self::point(world, scene, entry).is_some_and(|p| self.accepts(p))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arrange_crowding_checks_across_cells_but_keeps_upper_layers_available() {
        let mut c = Crowding {
            cell_size: 2.,
            ..Default::default()
        };
        c.insert(Vec3::new(1.99, 1.99, 0.));
        assert!(!c.accepts(Vec3::new(2.01, 2.01, 0.)));
        assert!(c.accepts(Vec3::new(2.01, 2.01, 3.)));
        assert!(c.accepts(Vec3::new(4.01, 2., 0.)));
    }
}

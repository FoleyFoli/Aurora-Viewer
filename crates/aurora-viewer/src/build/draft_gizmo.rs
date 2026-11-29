//! Native Build handles over local Arrange objects. The geometry and drag
//! solver are shared with Edit. The only write is one journal edit on release.
use super::{
    Bounds, BuildSettings, BuildTool, EditMode,
    draw::Painter3d,
    grid_of,
    local_draft::{DraftEntry, DraftStatus},
    manip::{Frame, Manip},
};
use crate::{scene::Scene, theme::Palette, ui::widgets, world::World};
use aurora_i18n::tr;
use glam::{Mat3, Quat, Vec3};
use std::collections::HashMap;
use uuid::Uuid;

struct Member {
    entry: DraftEntry,
    original_size: Vec3,
}

pub(super) struct DraftGizmo {
    mode: EditMode,
    manip: Manip,
    originals: Vec<Member>,
    scale_range: (f32, f32),
    preview: HashMap<Uuid, DraftEntry>,
}
impl Default for DraftGizmo {
    fn default() -> Self {
        Self {
            mode: EditMode::Move,
            manip: Manip::default(),
            originals: Vec::new(),
            scale_range: (1., 1.),
            preview: HashMap::new(),
        }
    }
}
impl DraftGizmo {
    pub(super) fn preview<'a>(&'a self, saved: &'a DraftEntry) -> &'a DraftEntry {
        if saved.status == DraftStatus::Local {
            self.preview.get(&saved.id).unwrap_or(saved)
        } else {
            saved
        }
    }
}

impl BuildTool {
    pub(crate) fn cancel_draft_gizmo(&mut self) {
        self.draft_gizmo.manip.cancel();
        self.draft_gizmo.originals.clear();
        self.draft_gizmo.preview.clear();
    }

    fn local_frame(&self, world: &World, scene: &Scene, s: &BuildSettings) -> Option<Frame> {
        if !self.arrange_selecting()
            || self.placement_group.count() != 0
            || !self.draft_context_matches(world)
            || world.rlva.has("showinv")
            || world.rlva_drops_picks()
            || self.cam.hud.is_some()
        {
            return None;
        }
        let off = world.region_offset(world.main_region?)?;
        let book = self.draft_book.as_ref()?;
        let ids = self.selected_draft_ids();
        let count = ids.len();
        let first = *ids.first()?;
        let primary = self.draft_gizmo.preview(book.entry(first)?);
        let root = Vec3::from_array(primary.position) + off;
        let axes = Quat::from_array(primary.rotation);
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = Vec3::splat(f32::NEG_INFINITY);
        for id in ids {
            if book.line_for_member(id).is_some() || self.entry_queued_for_publish(id) {
                return None;
            }
            let e = self.draft_gizmo.preview(book.entry(id)?);
            let pos = Vec3::from_array(e.position) + off;
            if !world.rlva_can_place_at(pos) || s.select_limit().is_some_and(|d| pos.distance(world.agent.position) > d) {
                return None;
            }
            if self.draft_gizmo.mode == EditMode::Stretch && !self.object_placer.draft_scalable(world, e.item) {
                return None;
            }
            let (min, max) = scene
                .arrange_template_pose(world, e.item)
                .map(|(_, _, a, b, _)| (a, b))
                .unwrap_or_else(|| {
                    let half = self.object_placer.draft_original_size(world, e.item).unwrap_or(Vec3::ONE) * 0.5;
                    (-half, half)
                });
            let scale = Vec3::from_array(e.scale);
            let relative = axes.inverse() * Quat::from_array(e.rotation);
            let center = axes.inverse() * (pos - root) + relative * ((min + max) * 0.5 * scale);
            let m = Mat3::from_quat(relative);
            let half = (max - min) * 0.5 * scale;
            let extent = m.x_axis.abs() * half.x + m.y_axis.abs() * half.y + m.z_axis.abs() * half.z;
            lo = lo.min(center - extent);
            hi = hi.max(center + extent);
        }
        let bounds = Bounds {
            center: root + axes * ((lo + hi) * 0.5),
            half: ((hi - lo) * 0.5).max(Vec3::splat(0.001)),
            rotation: axes,
        };
        Some(Frame {
            bounds,
            pivot: if count == 1 || s.actual_root { root } else { bounds.center },
            grid: grid_of(s, Some(&bounds), self.manip.grid_ref.as_ref()),
            prims: count,
            size: s.gizmo_scale(),
        })
    }

    pub(crate) fn draft_gizmo_mode(&self) -> EditMode {
        self.draft_gizmo.mode
    }

    pub(crate) fn draft_gizmo_controls(&mut self, ui: &mut egui::Ui, p: &Palette, world: &World, _scene: &Scene) {
        let ids = self.selected_draft_ids();
        let scalable = if ids.is_empty() {
            self.group_scale_available(world, std::time::Instant::now())
        } else {
            self.draft_book.as_ref().is_some_and(|book| {
                ids.iter()
                    .all(|id| book.entry(*id).is_some_and(|e| self.object_placer.draft_scalable(world, e.item)))
            })
        };
        if !scalable && self.draft_gizmo.mode == EditMode::Stretch {
            self.cancel_draft_gizmo();
            self.draft_gizmo.mode = EditMode::Move;
        }
        let modes = [EditMode::Move, EditMode::Rotate, EditMode::Stretch];
        let mut index = modes.iter().position(|m| *m == self.draft_gizmo.mode).unwrap_or(0);
        if widgets::segmented(
            ui,
            p,
            &mut index,
            &[
                (tr!("build-compact-mode-move"), true),
                (tr!("build-compact-mode-rotate"), true),
                (tr!("build-compact-mode-stretch"), scalable),
            ],
        ) {
            self.cancel_draft_gizmo();
            self.draft_gizmo.mode = modes[index];
        }
    }

    pub(crate) fn draft_gizmo_down(&mut self, world: &World, s: &BuildSettings, scene: &Scene, cursor: (f32, f32)) -> bool {
        let Some(f) = self.local_frame(world, scene, s) else { return false };
        let g = &self.draft_gizmo;
        let Some(part) = g.manip.pick(&self.cam, &f, g.mode, cursor) else {
            return false;
        };
        let off = world.region_offset(world.main_region.unwrap()).unwrap();
        let book = self.draft_book.as_ref().unwrap();
        let members: Vec<_> = self
            .selected_draft_ids()
            .into_iter()
            .filter_map(|id| {
                let e = book.entry(id)?;
                Some(Member {
                    entry: e.clone(),
                    original_size: self.object_placer.draft_original_size(world, e.item).unwrap_or(Vec3::ONE),
                })
            })
            .collect();
        let Some(first) = members.first() else { return false };
        let first_pos = Vec3::from_array(first.entry.position) + off;
        let first_rotation = Quat::from_array(first.entry.rotation);
        let g = &mut self.draft_gizmo;
        if !g.manip.grab_local(
            s,
            &self.cam,
            f,
            part,
            g.mode,
            cursor,
            first_pos,
            first_rotation,
            world.prim_limits(),
        ) {
            return false;
        }
        let limits = world.prim_limits();
        g.scale_range = members.iter().fold((0.0_f32, f32::MAX), |(lo, hi), m| {
            let ratio = Vec3::from_array(m.entry.scale);
            let size = ratio * m.original_size;
            (
                lo.max(0.01 / ratio.min_element()).max(limits.min / size.min_element()),
                hi.min(10. / ratio.max_element()).min(limits.max / size.max_element()),
            )
        });
        g.originals = members;
        true
    }

    pub(crate) fn draft_gizmo_hover(
        &mut self,
        world: &World,
        s: &BuildSettings,
        scene: Option<&Scene>,
        cursor: (f32, f32),
        blocked: bool,
    ) -> bool {
        if blocked
            || !self.arrange_selecting()
            || !self.draft_context_matches(world)
            || world.rlva.has("showinv")
            || world.rlva_drops_picks()
        {
            self.cancel_draft_gizmo();
            return false;
        }
        if self.draft_gizmo.manip.drag.is_none() {
            let part = scene
                .and_then(|sc| self.local_frame(world, sc, s))
                .and_then(|f| self.draft_gizmo.manip.pick(&self.cam, &f, self.draft_gizmo.mode, cursor));
            self.draft_gizmo.manip.hover = part;
            self.draft_gizmo.manip.animate(part);
            return part.is_some();
        }
        let Some(off) = world.main_region.and_then(|h| world.region_offset(h)) else {
            self.cancel_draft_gizmo();
            return false;
        };
        let g = &mut self.draft_gizmo;
        let drag = g.manip.drag.as_mut().unwrap();
        if !drag.solve_local(world, scene, s, &self.cam, cursor) {
            return true;
        }
        drag.limit_local_stretch(g.scale_range);
        let mut next = HashMap::with_capacity(g.originals.len());
        for member in &g.originals {
            let entry = &member.entry;
            let pos = Vec3::from_array(entry.position) + off;
            let rot = Quat::from_array(entry.rotation);
            let size = member.original_size * Vec3::from_array(entry.scale);
            let (target, turn, new_size) = drag.local_pose(pos, rot, size);
            if !target.is_finite()
                || !turn.is_finite()
                || Self::region_at(world, target).map(|v| v.0) != world.main_region
                || !world.rlva_can_place_at(target)
                || s.select_limit().is_some_and(|d| target.distance(world.agent.position) > d)
            {
                return true;
            }
            let mut edited = entry.clone();
            if target != pos {
                edited.position = (target - off).to_array();
            }
            if turn != rot {
                edited.rotation = turn.to_array();
            }
            if new_size != size {
                if !self.object_placer.draft_scalable(world, entry.item) {
                    return true;
                }
                let scale = new_size / member.original_size;
                if !scale.is_finite() || scale.min_element() < 0.01 || scale.max_element() > 10. {
                    return true;
                }
                edited.scale = scale.to_array();
                edited.estimated_li = None;
            }
            next.insert(edited.id, edited);
        }
        g.preview = next;
        true
    }

    pub(crate) fn draft_gizmo_up(&mut self, world: &World, _cursor: (f32, f32), cancel: bool) -> bool {
        if self.draft_gizmo.manip.drag.is_none() {
            return false;
        }
        let before = std::mem::take(&mut self.draft_gizmo.originals);
        let mut poses = std::mem::take(&mut self.draft_gizmo.preview);
        self.cancel_draft_gizmo();
        if cancel || !self.draft_context_matches(world) || world.rlva.has("showinv") || world.rlva_drops_picks() {
            return true;
        }
        let Some(off) = world.main_region.and_then(|h| world.region_offset(h)) else {
            return true;
        };
        let book = self.draft_book.as_ref().unwrap();
        if before.iter().any(|m| {
            book.entry(m.entry.id) != Some(&m.entry)
                || self.entry_queued_for_publish(m.entry.id)
                || poses
                    .get(&m.entry.id)
                    .is_some_and(|e| e.scale != m.entry.scale && !self.object_placer.draft_scalable(world, e.item))
        }) {
            return true;
        }
        let edited: Vec<_> = before
            .iter()
            .filter_map(|m| poses.remove(&m.entry.id).filter(|e| *e != m.entry))
            .collect();
        if edited.is_empty() || edited.iter().any(|e| !world.rlva_can_place_at(Vec3::from_array(e.position) + off)) {
            return true;
        }
        let ids: Vec<_> = edited.iter().map(|e| e.id).collect();
        match self.draft_book.as_mut().unwrap().update_many(edited) {
            Ok(()) => self.finalize_local_edit(world, &ids),
            Err(error) => self.status = tr!("arrange-draft-edit-error", error = error.to_string()),
        }
        true
    }

    pub(super) fn draw_draft_gizmo(&self, p: &mut Painter3d, world: &World, scene: &Scene, s: &BuildSettings) {
        if let Some(frame) = self.local_frame(world, scene, s) {
            self.draft_gizmo.manip.draw_handles(p, s, &frame, self.draft_gizmo.mode);
        }
    }
}

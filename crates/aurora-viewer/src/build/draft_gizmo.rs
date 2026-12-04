//! Native Build handles over local Arrange objects. The geometry and drag
//! solver are shared with Edit. The only write is one journal edit on release.
use super::{
    Bounds, BuildSettings, BuildTool, EditMode,
    draw::Painter3d,
    grid_of,
    local_draft::{DraftEntry, DraftStatus, SavedLine},
    manip::{Frame, Manip},
};
use crate::{scene::Scene, theme::Palette, ui::widgets, world::World};
use aurora_i18n::tr;
use glam::{Mat3, Quat, Vec3};
use std::collections::HashMap;
use uuid::Uuid;

mod carry;
pub(super) use carry::PoseChange;

struct Member {
    entry: DraftEntry,
    original_size: Vec3,
    bounds: (Vec3, Vec3),
    authored: Quat,
    native_plant: bool,
}

pub(super) struct DraftGizmo {
    mode: EditMode,
    momentary_stretch: bool,
    stretch_requested: bool,
    selection_move: carry::CarryState,
    manip: Manip,
    originals: Vec<Member>,
    original_lines: Vec<SavedLine>,
    scale_range: (f32, f32),
    preview: HashMap<Uuid, DraftEntry>,
    guide_revision: Option<(u64, u64)>,
    guide_region: Option<(u64, u64)>,
    guides: HashMap<Uuid, super::arrange_line_guide::SavedGuide>,
    carried_guides: HashMap<Uuid, (carry::Formation, super::arrange_line_guide::GuidePath)>,
}
impl Default for DraftGizmo {
    fn default() -> Self {
        Self {
            mode: EditMode::Move,
            momentary_stretch: false,
            stretch_requested: false,
            selection_move: Default::default(),
            manip: Manip::default(),
            originals: Vec::new(),
            original_lines: Vec::new(),
            scale_range: (1., 1.),
            preview: HashMap::new(),
            guide_revision: None,
            guide_region: None,
            guides: HashMap::new(),
            carried_guides: HashMap::new(),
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
        self.draft_gizmo.selection_move = Default::default();
        self.draft_gizmo.momentary_stretch = false;
        self.draft_gizmo.stretch_requested = false;
        self.draft_gizmo.manip.cancel();
        self.draft_gizmo.originals.clear();
        self.draft_gizmo.original_lines.clear();
        self.draft_gizmo.carried_guides.clear();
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
        let lines: std::collections::HashSet<_> = self.selected_local_lines().collect();
        if lines.iter().any(|id| book.line(*id).is_none_or(|row| !book.line_editable(row))) {
            return None;
        }
        for id in ids {
            if self.entry_queued_for_publish(id) || book.line_for_member(id).is_some_and(|row| !lines.contains(&row.id)) {
                return None;
            }
            let e = self.draft_gizmo.preview(book.entry(id)?);
            let pos = Vec3::from_array(e.position) + off;
            if !world.rlva_can_place_at(pos) || s.select_limit().is_some_and(|d| pos.distance(world.agent.position) > d) {
                return None;
            }
            if self.draft_gizmo_mode() == EditMode::Stretch && !self.object_placer.draft_scalable(world, e.item) {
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
            prims: if lines.is_empty() { count } else { count.max(2) },
            size: s.gizmo_scale(),
        })
    }

    pub(in crate::build) fn local_handle_dragging(&self) -> bool {
        self.draft_gizmo.manip.drag.is_some()
    }

    pub(crate) fn draft_gizmo_mode(&self) -> EditMode {
        if self.draft_gizmo.momentary_stretch {
            EditMode::Stretch
        } else {
            self.draft_gizmo.mode
        }
    }

    pub(in crate::build) fn set_draft_gizmo_mode(&mut self, mode: EditMode) {
        self.cancel_draft_gizmo();
        self.draft_gizmo.mode = mode;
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
            self.set_draft_gizmo_mode(EditMode::Move);
        }
        let modes = [EditMode::Move, EditMode::Rotate, EditMode::Stretch];
        let mut index = modes.iter().position(|m| *m == self.draft_gizmo_mode()).unwrap_or(0);
        let group = ui.scope(|ui| {
            widgets::segmented_with_disabled(
                ui,
                p,
                &mut index,
                &[
                    (tr!("build-compact-mode-move"), true),
                    (tr!("build-compact-mode-rotate"), true),
                    (tr!("build-compact-mode-stretch"), true),
                ],
                &[None, None, (!scalable).then_some(tr!("placer-group-scale-help"))],
            )
        });
        if scalable {
            group.response.on_hover_text(tr!("arrange-stretch-shortcut"));
        }
        if group.inner {
            self.set_draft_gizmo_mode(modes[index]);
        }
    }

    pub(crate) fn draft_gizmo_down(&mut self, world: &World, s: &BuildSettings, scene: &Scene, cursor: (f32, f32)) -> bool {
        let Some(f) = self.local_frame(world, scene, s) else { return false };
        let g = &self.draft_gizmo;
        let Some(part) = g.manip.pick(&self.cam, &f, self.draft_gizmo_mode(), cursor) else {
            return false;
        };
        self.capture_draft_originals(world, scene);
        let Some(first) = self.draft_gizmo.originals.first() else {
            return false;
        };
        let off = world.region_offset(world.main_region.unwrap()).unwrap();
        let pos = Vec3::from_array(first.entry.position) + off;
        let rotation = Quat::from_array(first.entry.rotation);
        let mode = self.draft_gizmo_mode();
        if self
            .draft_gizmo
            .manip
            .grab_local(s, &self.cam, f, part, mode, cursor, pos, rotation, world.prim_limits())
        {
            return true;
        }
        self.cancel_draft_gizmo();
        false
    }

    fn capture_draft_originals(&mut self, world: &World, scene: &Scene) {
        let book = self.draft_book.as_ref().unwrap();
        let members: Vec<_> = self
            .selected_draft_ids()
            .into_iter()
            .filter_map(|id| {
                let e = book.entry(id)?;
                let pose = scene
                    .arrange_template_pose(world, e.item)
                    .or_else(|| self.object_info.get(world.inventory.items.get(&e.item)?)?.pose());
                let original_size = pose
                    .map(|(_, size, ..)| size)
                    .or_else(|| self.object_placer.draft_original_size(world, e.item))
                    .unwrap_or(Vec3::ONE);
                let half = original_size * 0.5;
                Some(Member {
                    entry: e.clone(),
                    original_size,
                    bounds: pose.map(|(_, _, lo, hi, _)| (lo, hi)).unwrap_or((-half, half)),
                    authored: pose.map_or(Quat::IDENTITY, |(rot, ..)| rot),
                    native_plant: pose.is_some_and(|(_, _, _, _, plant)| plant),
                })
            })
            .collect();
        let original_lines = self
            .selected_local_lines()
            .filter_map(|id| book.line(id).cloned())
            .collect::<Vec<_>>();
        let g = &mut self.draft_gizmo;
        let limits = world.prim_limits();
        g.scale_range = members.iter().fold((0.0_f32, f32::MAX), |(lo, hi), m| {
            let ratio = Vec3::from_array(m.entry.scale);
            let size = ratio * m.original_size;
            (
                lo.max(0.01 / ratio.min_element()).max(limits.min / size.min_element()),
                hi.min(10. / ratio.max_element()).min(limits.max / size.max_element()),
            )
        });
        for line in &original_lines {
            g.scale_range.0 = g.scale_range.0.max(0.25 / line.spacing);
            g.scale_range.1 = g.scale_range.1.min(256. / line.spacing);
        }
        g.originals = members;
        g.original_lines = original_lines;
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
                .and_then(|f| self.draft_gizmo.manip.pick(&self.cam, &f, self.draft_gizmo_mode(), cursor));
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
        g.preview.clear();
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

    pub(crate) fn draft_gizmo_up(&mut self, world: &World, scene: Option<&Scene>, cancel: bool) -> bool {
        if self.draft_gizmo.manip.drag.is_none() {
            return false;
        }
        if !cancel {
            self.commit_draft_gizmo(world, scene);
        }
        self.cancel_draft_gizmo();
        true
    }

    fn commit_draft_gizmo(&mut self, world: &World, scene: Option<&Scene>) {
        if !self.draft_context_matches(world) || world.rlva.has("showinv") || world.rlva_drops_picks() {
            return;
        }
        let Some(off) = world.main_region.and_then(|h| world.region_offset(h)) else {
            return;
        };
        let book = self.draft_book.as_ref().unwrap();
        let g = &self.draft_gizmo;
        if g.originals.iter().any(|m| {
            let Some(e) = g.preview.get(&m.entry.id) else { return true };
            book.entry(m.entry.id) != Some(&m.entry)
                || self.entry_queued_for_publish(m.entry.id)
                || !world.rlva_can_place_at(Vec3::from_array(e.position) + off)
                || (e.scale != m.entry.scale && !self.object_placer.draft_scalable(world, e.item))
        }) || !g.originals.iter().any(|m| g.preview.get(&m.entry.id) != Some(&m.entry))
            || g.original_lines.iter().any(|row| book.line(row.id) != Some(row))
        {
            return;
        }
        let mut rows = Vec::with_capacity(g.original_lines.len());
        let mut surfaces = super::placer_surface::GroupSurfaces::default();
        surfaces.sample_roots = self.staged_root_indices(world);
        for row in &g.original_lines {
            let Some(scene) = scene else { return };
            let Some(change) = g.pose_change() else { return };
            let Some(new) = row.transformed(world, scene, &change, off, &g.preview, &mut surfaces) else {
                self.status = tr!("arrange-group-surface-unavailable").to_owned();
                return;
            };
            rows.push(new);
        }
        let entries = g
            .originals
            .iter()
            .filter_map(|m| {
                g.preview
                    .get(&m.entry.id)
                    .filter(|updated| **updated != m.entry || book.line_for_member(m.entry.id).is_some())
                    .cloned()
            })
            .collect::<Vec<_>>();
        let single_resize = match (g.originals.as_slice(), entries.as_slice()) {
            ([old], [new]) if old.entry.scale != new.scale => Some((old.entry.clone(), new.clone())),
            _ => None,
        };
        match self.draft_book.as_mut().unwrap().transform_selection(rows, entries) {
            Ok(()) => {
                if let Some((old, new)) = single_resize {
                    self.remember_selected_size(world, &old, &new);
                }
            }
            Err(error) => self.status = tr!("arrange-draft-edit-error", error = error.to_string()),
        }
    }

    fn draw_selected_guides(&mut self, p: &Painter3d, world: &World, scene: &Scene, size: f32) {
        if !self.arrange_selecting()
            || !self.draft_context_matches(world)
            || world.rlva_drops_picks()
            || world.rlva.has("showinv")
            || self.cam.hud.is_some()
        {
            return;
        }
        let Some(book) = &self.draft_book else { return };
        let Some(off) = world.main_region.and_then(|h| world.region_offset(h)) else {
            return;
        };
        let hovered = self.hovered_local_line();
        let mut lines: Vec<_> = self.selected_local_lines().map(|id| (id, p.pal.violet_light)).collect();
        for id in self.preview_box_lines() {
            if !lines.iter().any(|(selected, _)| *selected == id) {
                lines.push((id, p.pal.violet_light));
            }
        }
        if let Some(id) = hovered
            && !lines.iter().any(|(selected, _)| *selected == id)
        {
            lines.push((id, p.pal.ink));
        }
        let mut surfaces = super::placer_surface::GroupSurfaces::default();
        surfaces.sample_roots = self.staged_root_indices(world);
        let g = &mut self.draft_gizmo;
        let revision = (
            book.revision(),
            world
                .main_region
                .and_then(|h| world.regions.get(&h))
                .map_or(0, |r| r.terrain_revision),
        );
        let region = world.main_region.map(|handle| (handle, revision.1));
        if g.guide_region != region {
            g.guides.clear();
            g.carried_guides.clear();
            g.guide_region = region;
        } else if g.guide_revision != Some(revision) {
            g.guides.retain(|id, guide| book.line(*id).is_some_and(|row| guide.matches(row)));
        }
        g.guide_revision = Some(revision);
        let change = PoseChange::from_parts(&g.manip, &g.selection_move);
        for (id, color) in lines {
            let Some(row) = book.line(id).filter(|row| book.line_editable(row)) else {
                continue;
            };
            let change = change
                .as_ref()
                .filter(|_| !g.preview.is_empty() && g.original_lines.iter().any(|line| line.id == id));
            if let Some(change @ PoseChange::Formation(formation)) = change
                && let Some(mode) = change.surface()
            {
                let cached = g.carried_guides.entry(id).or_insert_with(|| (*formation, Default::default()));
                if cached.0 != *formation || cached.1.is_empty() {
                    let Some(anchors) = row.transformed_anchors(world, scene, change, off, &mut surfaces) else {
                        continue;
                    };
                    let path = super::arrange_line_geometry::Path::with_prefix(row.mode, &anchors, row.smooth, row.leading_spans);
                    *cached = (
                        *formation,
                        super::arrange_line_guide::GuidePath::new(world, &path.points, &anchors, Some(mode)),
                    );
                }
                for segment in cached.1.windows(2) {
                    p.line_cased(segment[0], segment[1], color, 2.75 * size);
                }
            } else {
                let curve = g
                    .guides
                    .entry(id)
                    .or_insert_with(|| super::arrange_line_guide::SavedGuide::new(world, off, row));
                let point = |p| change.map_or(p, |change| change.point(p));
                for segment in curve.path.windows(2) {
                    p.line_cased(point(segment[0]), point(segment[1]), color, 2.75 * size);
                }
            }
        }
    }

    /// The lock belongs to the attempted operation. A no-modify original can
    /// still be moved or rotated, and unknown resize evidence is not a denial.
    pub(in crate::build) fn draft_scale_locks(&self, world: &World) -> Vec<(Uuid, super::object_placer::PlacementScale)> {
        use super::object_placer::PlacementScale;
        self.selected_draft_ids()
            .into_iter()
            .filter_map(|id| {
                let entry = self.draft_book.as_ref()?.entry(id)?;
                let class = self.object_placer.draft_scale_class(world, entry.item);
                (class != PlacementScale::Ready).then_some((id, class))
            })
            .collect()
    }

    fn draw_operation_locks(&self, p: &Painter3d, world: &World, scene: &Scene) {
        if !self.arrange_selecting()
            || !self.draft_context_matches(world)
            || world.rlva.has("showinv")
            || world.rlva_drops_picks()
            || self.cam.hud.is_some()
        {
            return;
        }
        let mode = if self.draft_gizmo.stretch_requested {
            EditMode::Stretch
        } else {
            self.draft_gizmo_mode()
        };
        let paint = |at: Vec3, waiting: bool| {
            let Some(pos) = p.cam.project(at) else { return };
            if !p.painter.clip_rect().contains(pos) {
                return;
            }
            let pos = pos - egui::vec2(0., 13.);
            let radius = p.painter.ctx().global_style().visuals.widgets.inactive.corner_radius;
            p.painter
                .rect_filled(egui::Rect::from_center_size(pos, egui::vec2(22., 22.)), radius, p.pal.panel);
            widgets::paint_glyph(
                &p.painter,
                if waiting { "clock-filled" } else { "lock-filled" },
                pos,
                16.,
                if waiting { p.pal.muted } else { p.pal.warn },
            );
        };
        if mode == EditMode::Stretch
            && let Some(off) = world.main_region.and_then(|region| world.region_offset(region))
        {
            for (id, class) in self.draft_scale_locks(world) {
                let Some(entry) = self.draft_book.as_ref().and_then(|book| book.entry(id)) else {
                    continue;
                };
                let (lo, hi) = scene
                    .arrange_template_pose(world, entry.item)
                    .map(|(_, _, lo, hi, _)| (lo, hi))
                    .unwrap_or((-Vec3::splat(0.5), Vec3::splat(0.5)));
                let top = Vec3::new((lo.x + hi.x) * 0.5, (lo.y + hi.y) * 0.5, hi.z);
                let at = off + Vec3::from_array(entry.position) + Quat::from_array(entry.rotation) * (top * Vec3::from_array(entry.scale));
                paint(at, class == super::object_placer::PlacementScale::Waiting);
            }
        }
        for id in self.placement_group.roots() {
            let Some(index) = world.objects.index_of_uuid(id) else { continue };
            if super::can_transform(world, index, false, mode) {
                continue;
            }
            let Some(object) = world.objects.get(index) else { continue };
            let Some(off) = world.region_offset(object.key.region) else {
                continue;
            };
            paint(off + object.position + Vec3::Z * object.scale.z * 0.5, false);
        }
    }

    pub(super) fn draw_draft_gizmo(&mut self, p: &mut Painter3d, world: &World, scene: &Scene, s: &BuildSettings) {
        self.draw_selected_guides(p, world, scene, s.gizmo_scale());
        self.draw_selection_box_feedback(p, world);
        self.draw_operation_locks(p, world, scene);
        if let Some(frame) = self.local_frame(world, scene, s) {
            self.draft_gizmo.manip.draw_handles(p, s, &frame, self.draft_gizmo_mode());
        }
    }
}

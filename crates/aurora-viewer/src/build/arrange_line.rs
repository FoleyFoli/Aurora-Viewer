//! Local paths are saved with their member placements after each pinned edit.
//! Live placement and existing world selections keep their explicit Apply gesture.
pub(crate) use super::arrange_line_geometry::LineMode;
use super::arrange_line_geometry::{
    LEGACY_SUBDIVISIONS as SUBDIVISIONS, MAX_CONTROLS as MAX_POINTS, Path, legacy_polyline as polyline, path_hit,
};
use super::{
    BuildSettings, BuildTool,
    draw::Painter3d,
    family,
    local_draft::{DraftEntry, DraftStatus, LineSlot, LineSource, SavedLine},
    object_placer::LayoutTransform,
    object_placer_source,
    placer_surface::{GroupSurfaces, SurfaceHit, SurfaceMode},
};
use crate::{scene::Scene, world::World};
use glam::{Quat, Vec3};
use std::collections::HashSet;
use uuid::Uuid;

mod adjust;
mod history;
mod interaction;
mod measurements;
pub(in crate::build) mod snapping;
pub(in crate::build) use history::LineEdit;
use snapping::{Guides, LengthMark};
mod transformed;
pub(crate) use interaction::LineSnapKind;

use super::arrange_line_guide::{GuidePath, SavedGuide};

type Pixel = (f32, f32);
pub(crate) const MAX_ROOTS: usize = 128;

/// Tool switches discard unfinished geometry, while retaining the user's controls.
#[derive(Clone, Copy)]
pub(super) struct LineSettings {
    spacing: f32,
    follow_path: bool,
    yaw_deg: f32,
    lateral: f32,
    height: f32,
    snap_lines: bool,
    guides: Guides,
    transform: LayoutTransform,
    surface: Option<SurfaceMode>,
}

impl From<&Draft> for LineSettings {
    fn from(line: &Draft) -> Self {
        Self {
            spacing: line.spacing,
            follow_path: line.follow_path,
            yaw_deg: line.yaw_deg,
            lateral: line.lateral,
            height: line.height,
            snap_lines: line.snap_lines,
            guides: line.guides,
            transform: line.transform,
            surface: line.surface,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct SourceControls {
    row: Option<Uuid>,
    source_revision: u64,
    random: bool,
    nested: bool,
    max_li: Option<u32>,
    allow_unmeasured: bool,
}

impl SourceControls {
    fn read(p: &super::object_placer::ObjectPlacer) -> Self {
        Self {
            row: p.sources.selected,
            // Cycling the focused member of a random folder is only browsing.
            source_revision: if p.sources.random {
                p.sources.explicit_revision
            } else {
                p.sources.manual_revision
            },
            random: p.sources.random,
            nested: p.sources.include_subpacks,
            max_li: p.max_li,
            allow_unmeasured: p.allow_unmeasured,
        }
    }
}

#[derive(Clone, Copy)]
enum LinePress {
    Point(Pixel, Option<usize>, Option<Vec3>),
    Back(Pixel),
    Open(Pixel, Uuid, Option<Uuid>),
    Start(Pixel, Vec3),
}

pub(crate) struct Draft {
    pub(crate) mode: LineMode,
    leading_spans: u8,
    prior_shape: Option<interaction::ShapeChoice>,
    pub(crate) yaw_deg: f32,
    pub(crate) transform: LayoutTransform,
    pub(crate) lateral: f32,
    pub(crate) height: f32,
    tangents: Vec<Vec3>,
    pub(crate) smooth: bool,
    pub(crate) follow_path: bool,
    pub(crate) existing: bool,
    pub(crate) spacing: f32,
    pub(crate) limit_hit: bool,
    pub(crate) repeat_count: usize,
    saved: Option<SavedLine>,
    // The opening recipe distinguishes a real edit from simply inspecting a row.
    opened_line: Option<SavedLine>,
    cached_paths: std::collections::BTreeMap<Uuid, SavedGuide>,
    paths_revision: Option<u64>,
    last_snap: Option<(interaction::SnapQuery, Option<(Vec3, LineSnapKind)>)>,
    restore_drag: bool,
    pub(crate) frozen: bool,
    pub(crate) surface: Option<SurfaceMode>,
    revision: u64,
    source_controls: SourceControls,
    replace_slots: bool,
    finish_after_save: bool,
    save_on_refresh: bool,
    preview_members: HashSet<Uuid>,
    hits: Vec<SurfaceHit>,
    insertion: Option<usize>,
    pub(crate) tentative: Option<Vec3>,
    pub(crate) drawing: bool,
    pub(crate) snap_lines: bool,
    pub(crate) guides: Guides,
    snapped_length: Option<LengthMark>,
    pub(crate) snapped: Option<LineSnapKind>,
    seed: u64,
    pub(crate) points: Vec<Vec3>,
    pub(crate) selected: Option<usize>,
    pub(crate) valid: bool,
    pub(crate) length: f32,
    poly: GuidePath,
    guide_terrain_revision: Option<u64>,
    stops: Vec<Vec3>,
    dirty: bool,
    inputs: Option<super::object_placer::LayoutInputs>,
    pressed: Option<LinePress>,
    adjustment: Option<adjust::LineAdjustment>,
    surfaces: GroupSurfaces,
    excluded: HashSet<usize>,
    region: Option<u64>,
}

fn distribute(poly: &[Vec3], count: usize) -> (f32, Vec<Vec3>) {
    if poly.len() < 2 || count < 2 {
        return (0., Vec::new());
    }
    let mut arc = vec![0.];
    for pair in poly.windows(2) {
        arc.push(arc.last().copied().unwrap_or_default() + pair[0].distance(pair[1]));
    }
    let length = *arc.last().unwrap();
    if !length.is_finite() || length < 0.02 {
        return (0., Vec::new());
    }
    let stops = (0..count)
        .map(|n| {
            if n == 0 {
                return poly[0];
            }
            if n + 1 == count {
                return poly[poly.len() - 1];
            }
            let distance = length * (n as f32 / (count - 1) as f32);
            let next = arc.partition_point(|d| *d <= distance).min(arc.len() - 1);
            let t = (distance - arc[next - 1]) / (arc[next] - arc[next - 1]).max(f32::EPSILON);
            poly[next - 1].lerp(poly[next], t.clamp(0., 1.))
        })
        .collect();
    (length, stops)
}

fn spaced_object_count(length: f32, spacing: f32) -> usize {
    if !length.is_finite() || length < 0.02 {
        return 0;
    }
    // An exact endpoint can round a few ulps below the final interval after
    // region-space transforms. Keep a partial interval empty at editing precision.
    let rounding = (4. * f32::EPSILON * length).max(0.00005);
    (((length + rounding) / spacing).floor() as usize).saturating_add(1)
}

fn repeat_stops(path: &Path, count: usize, spacing: f32, mode: LineMode) -> (Vec<Vec3>, Vec<Vec3>) {
    if mode != LineMode::Legacy {
        return path.stops(count, spacing);
    }
    // Reopening a Build 19 path must preserve its fitted endpoints and headings.
    let stops = if count == 1 {
        path.points.first().copied().into_iter().collect()
    } else {
        distribute(&path.points, count).1
    };
    let tangents = (0..stops.len())
        .map(|i| (stops[(i + 1).min(stops.len() - 1)] - stops[i.saturating_sub(1)]).normalize_or(Vec3::X))
        .collect();
    (stops, tangents)
}

fn lateral_position(at: Vec3, tangent: Vec3, lateral: f32) -> Vec3 {
    let dir = tangent.truncate().normalize_or(glam::Vec2::X);
    at + Vec3::new(-dir.y, dir.x, 0.) * lateral
}

fn slot_heading(tangent: Vec3, along: bool, yaw_deg: f32) -> f32 {
    yaw_deg.to_radians() + if along { tangent.y.atan2(tangent.x) } else { 0. }
}

fn slot_frame(normal: Vec3, heading: f32, slope: bool) -> Quat {
    let tilt = if slope {
        Quat::from_rotation_arc(Vec3::Z, normal.normalize_or(Vec3::Z))
    } else {
        Quat::IDENTITY
    };
    tilt * Quat::from_rotation_z(heading)
}

/// Re-evaluate only the change to a saved transform. A saved slot may carry
/// an authored tilt, an asymmetric origin or an earlier group gizmo edit.
fn revised_slot_pose(
    slot: &LineSlot,
    frame: Quat,
    hit: SurfaceHit,
    previous: LayoutTransform,
    next: LayoutTransform,
    seed: u64,
    indices: (usize, usize),
    authored: Vec3,
    bounds: (Vec3, Vec3),
    native_plant: bool,
    scalable: bool,
) -> (Vec3, Quat, Vec3) {
    let original_rotation = (frame * Quat::from_array(slot.rotation)).normalize();
    let original_scale = Vec3::from_array(slot.scale);
    let original_root = hit.point + frame * Vec3::from_array(slot.offset);
    let (old_yaw, old_size) = previous.slot_pose(seed, indices.0, authored);
    let (new_yaw, new_size) = next.slot_pose(seed, indices.1, authored);
    let rotation = (frame * Quat::from_rotation_z(new_yaw - old_yaw) * Quat::from_array(slot.rotation)).normalize();
    if native_plant {
        return (original_root, rotation, original_scale);
    }
    let mut scale = original_scale;
    if scalable && (old_size != new_size || previous.axes != next.axes) {
        scale *= new_size / old_size;
        for axis in 0..3 {
            if next.axis_explicit(axis) {
                scale[axis] = new_size[axis] / authored[axis];
            }
        }
    }
    // Compensate exactly the change in footprint so that the same contact
    // stays on the same plane, including roots away from their bounds centre.
    let support_offset = |rotation: Quat, scale: Vec3| {
        let (lo, hi) = bounds;
        let bounds = super::Bounds {
            center: rotation * ((lo + hi) * 0.5 * scale),
            rotation,
            half: (hi - lo) * 0.5 * scale,
        };
        super::place::landing(&bounds, Vec3::ZERO, hit.normal, Quat::IDENTITY, 0.).apply(Vec3::ZERO)
    };
    let root = original_root + (support_offset(rotation, scale) - support_offset(original_rotation, original_scale));
    (root, rotation, scale)
}

fn rebuild_slots(
    world: &World,
    scene: &Scene,
    placer: &mut super::object_placer::ObjectPlacer,
    hits: &[SurfaceHit],
    headings: &[f32],
    line: &SavedLine,
    transform: LayoutTransform,
    seed: u64,
    stable_height: Option<f32>,
) -> Vec<DraftEntry> {
    if world.teleporting || world.rlva.has("showinv") || !world.rlva_can_rez(None) || world.rlva_drops_picks() {
        return vec![];
    }
    let Some(handle) = world.main_region else { return vec![] };
    let Some(off) = world.region_offset(handle) else { return vec![] };
    hits.iter()
        .enumerate()
        .filter_map(|(i, hit)| {
            let original_index = i % line.slots.len();
            let slot = &line.slots[original_index];
            let frame = slot_frame(hit.normal, headings[i], placer.follow_slope);
            let previous = line.transform.unwrap_or_default();
            // A repeated non-random source keeps the archived asset and origin.
            // Only the per-slot rotation/scale draw changes on a new interval.
            let new_draw = i != original_index && (transform.random_rotation || transform.random_scale);
            let (root, rotation, scale) = if previous == transform && !new_draw {
                (
                    hit.point + frame * Vec3::from_array(slot.offset),
                    (frame * Quat::from_array(slot.rotation)).normalize(),
                    Vec3::from_array(slot.scale),
                )
            } else {
                let (authored, lo, hi, plant) = scene
                    .arrange_template_pose(world, slot.item)
                    .map(|(_, size, lo, hi, plant)| (size, lo, hi, plant))
                    .unwrap_or_else(|| {
                        let size = placer.draft_original_size(world, slot.item).unwrap_or(Vec3::ONE);
                        (size, -size * 0.5, size * 0.5, false)
                    });
                revised_slot_pose(
                    slot,
                    frame,
                    *hit,
                    previous,
                    transform,
                    seed,
                    (original_index, i),
                    authored,
                    (lo, hi),
                    plant,
                    placer.draft_scalable(world, slot.item),
                )
            };
            if object_placer_source::object(&world.inventory, slot.item) != Some(slot.item)
                || [hit.point, root]
                    .iter()
                    .any(|p| !world.rlva_can_place_at(*p) || BuildTool::region_at(world, *p).is_none_or(|(r, _)| r != handle))
            {
                return None;
            }
            if let Some(height) = stable_height {
                let (authored, size) = scene
                    .arrange_template_pose(world, slot.item)
                    .map(|(r, s, ..)| (r, s))
                    .unwrap_or_else(|| (Quat::IDENTITY, placer.draft_original_size(world, slot.item).unwrap_or(Vec3::ONE)));
                let raw = SurfaceHit {
                    point: hit.point - Vec3::Z * height,
                    ..*hit
                };
                let shape = super::placer_surface::SupportAsset {
                    root_on_surface: root - Vec3::Z * height,
                    item: slot.item,
                    rotation,
                    scale,
                    authored,
                    size: size * scale,
                };
                if !placer
                    .base_surfaces
                    .supports_asset(world, scene, raw, shape, placer.max_slope_degrees)
                {
                    return None;
                }
            }
            let estimate = if scale.to_array() == slot.scale {
                slot.estimated_li
            } else {
                let quote = placer.saved_scale_estimate(world, slot.item, scale);
                if line.source.is_some_and(|s| match quote {
                    Some(li) => s.max_li.is_some_and(|cap| li > cap),
                    None => s.max_li.is_some() || !s.allow_unmeasured,
                }) {
                    return None;
                }
                quote
            };
            Some(DraftEntry {
                id: Uuid::nil(),
                item: slot.item,
                position: (root - off).to_array(),
                rotation: rotation.to_array(),
                scale: scale.to_array(),
                estimated_li: estimate,
                status: DraftStatus::Local,
            })
        })
        .collect()
}

impl BuildTool {
    pub(crate) fn begin_arrange_line(&mut self, world: &World) {
        self.begin_line(world, true);
    }

    pub(crate) fn begin_new_line(&mut self, world: &World) {
        self.begin_line(world, false);
        if self.local_mode && !self.arrange_selecting() && self.active_line_id().is_none() {
            self.set_line_tool_selection(None);
        }
    }

    fn begin_line(&mut self, world: &World, resume: bool) {
        let roots = self.placement_group.roots();
        let existing = resume && !self.local_mode && (2..=MAX_ROOTS).contains(&roots.len());
        let inventory = self.object_placer.sources.current_item(world).is_some();
        let saved = (!existing && resume && !self.local_mode)
            .then(|| self.draft_book.as_ref()?.lines().min_by_key(|line| line.number).map(|line| line.id))
            .flatten();
        // Opening Line with only saved rows must still require a deliberate pick.
        let can_pick = self.local_mode
            && ((!resume && self.arrange_line.is_some()) || self.draft_book.as_ref().is_some_and(|book| book.lines().next().is_some()));
        if (!existing && saved.is_none() && !inventory && !can_pick)
            || self.arrange_sample_busy()
            || self.placement_group.active()
            || self.arrange_placing()
        {
            return;
        }
        let excluded = roots
            .iter()
            .filter_map(|id| world.objects.index_of_uuid(id))
            .flat_map(|i| family(world, i))
            .collect();
        let prior = self
            .arrange_line
            .as_ref()
            .map(LineSettings::from)
            .or_else(|| self.local_mode.then_some(self.preferred_line_settings).flatten());
        let mode = if self.local_mode {
            match self.preferred_line_shape {
                LineMode::Legacy => LineMode::Straight,
                shape => shape,
            }
        } else {
            LineMode::Legacy
        };
        let (spacing, follow_path, yaw_deg, lateral, height, snap_lines, guides) =
            prior.map_or((2., self.local_mode, 0., 0., 0., true, Guides::default()), |line| {
                (
                    line.spacing,
                    line.follow_path,
                    line.yaw_deg,
                    line.lateral,
                    line.height,
                    line.snap_lines,
                    line.guides,
                )
            });
        let transform = prior.map(|d| d.transform).unwrap_or_default();
        let surface = prior.and_then(|d| d.surface);
        self.clear_draft_aims();
        self.arrange_line = Some(Draft {
            mode,
            leading_spans: 0,
            prior_shape: None,
            transform,
            yaw_deg,
            lateral,
            height,
            tangents: vec![],
            drawing: true,
            snap_lines,
            guides,
            snapped_length: None,
            snapped: None,
            region: world.main_region,
            saved: None,
            opened_line: None,
            cached_paths: Default::default(),
            paths_revision: None,
            last_snap: None,
            restore_drag: false,
            frozen: false,
            surface,
            revision: 0,
            source_controls: SourceControls::read(&self.object_placer),
            replace_slots: false,
            finish_after_save: false,
            save_on_refresh: false,
            preview_members: HashSet::new(),
            hits: vec![],
            existing,
            spacing,
            limit_hit: false,
            repeat_count: 0,
            insertion: None,
            tentative: None,
            seed: uuid::Uuid::new_v4().as_u128() as u64,
            excluded,
            surfaces: GroupSurfaces::default(),
            smooth: false,
            follow_path,
            selected: None,
            valid: false,
            length: 0.,
            dirty: true,
            inputs: None,
            points: Vec::new(),
            poly: GuidePath::default(),
            guide_terrain_revision: None,
            stops: Vec::new(),
            pressed: None,
            adjustment: None,
        });
        self.status.clear();
        if let Some(id) = saved {
            self.select_saved_line(world, id);
        }
    }

    pub(in crate::build) fn line_pointer_active(&self) -> bool {
        self.arrange_line.as_ref().is_some_and(|line| line.pressed.is_some())
    }

    pub(crate) fn active_line_id(&self) -> Option<Uuid> {
        Some(self.arrange_line.as_ref()?.saved.as_ref()?.id)
    }

    pub(crate) fn edit_arrange_line_member(&mut self, world: &World, member: Uuid) -> bool {
        let Some(book) = &self.draft_book else { return false };
        let Some(line) = book.line_for_member(member) else { return false };
        self.open_editable_line(world, line.id, book.entry(member).map(|entry| entry.item))
    }

    pub(in crate::build) fn focus_line_from_tool(&mut self, world: &World, id: Uuid, item: Option<Uuid>) {
        if self.open_editable_line(world, id, item) {
            self.set_line_tool_selection(Some(id));
        }
    }

    /// A sole selected line is an edit target without changing the viewport's Select tool.
    pub(crate) fn edit_selected_local_line(&mut self, world: &World, id: Uuid) -> bool {
        self.open_editable_line(world, id, None)
    }

    fn open_editable_line(&mut self, world: &World, id: Uuid, picked: Option<Uuid>) -> bool {
        if !self.local_mode || !self.draft_context_matches(world) || world.rlva.has("showinv") || world.rlva_drops_picks() {
            return false;
        }
        let Some(book) = &self.draft_book else { return false };
        let Some(line) = book.line(id) else { return false };
        if !book.line_editable(line) || line.members.iter().any(|id| self.entry_queued_for_publish(*id)) {
            return false;
        }
        if self.arrange_line.is_none() {
            self.arrange_ready(world);
            self.begin_arrange_line(world);
        }
        self.load_saved_line(world, id, picked);
        self.active_line_id() == Some(id)
    }

    pub(crate) fn select_saved_line(&mut self, world: &World, id: Uuid) {
        self.load_saved_line(world, id, None);
    }

    fn load_saved_line(&mut self, world: &World, id: Uuid, picked: Option<Uuid>) {
        let Some(book) = &self.draft_book else { return };
        let Some(line) = book.line(id) else { return };
        let Some(off) = world.main_region.and_then(|r| world.region_offset(r)) else {
            return;
        };
        let queued = self.draft_publishing() && line.members.iter().any(|id| self.entry_queued_for_publish(*id));
        let Some(d) = &mut self.arrange_line else { return };
        if self.local_mode {
            let p = &mut self.object_placer;
            // Build 19 and 20 saved their realized members, not the original
            // pack/rule choices. Keep the slots and use the clicked item for
            // the editor until the resident explicitly changes a rule.
            let source = line.source;
            // A gizmo or Undo can reload just the geometry. A random folder's
            // browsed member is independent of the recipe's original offer.
            let keep_offer = picked.is_none()
                && !d.replace_slots
                && d.source_controls == SourceControls::read(p)
                && d.saved
                    .as_ref()
                    .is_some_and(|prior| prior.id == id && prior.source == source && prior.source_rows == line.source_rows);
            if !keep_offer {
                let item = picked.or_else(|| source.map(|s| s.item)).unwrap_or(line.slots[0].item);
                p.sources.random = source.is_some_and(|s| s.random);
                p.sources.include_subpacks = source.is_some_and(|s| s.include_subpacks);
                p.max_li = source.and_then(|s| s.max_li);
                p.allow_unmeasured = source.is_none_or(|s| s.allow_unmeasured);
                p.sources.restore_scene_offer(
                    &world.inventory,
                    source.map_or(item, |s| s.row),
                    item,
                    source.is_some_and(|s| s.inline_source),
                    &line.source_rows,
                );
            }
            p.follow_slope = line.follow_slope;
            if line.terrain {
                p.stable_terrain = line.stable_ground;
            }
            d.seed = source.map_or(line.id.as_u128() as u64, |s| s.seed);
        }
        d.source_controls = SourceControls::read(&self.object_placer);
        d.replace_slots = false;
        d.finish_after_save = false;
        d.inputs = None;
        self.placement_group.cancel();
        d.drawing = false;
        d.snapped = None;
        d.insertion = None;
        d.points = line.anchors.iter().map(|v| off + Vec3::from_array(*v)).collect();
        d.mode = line.mode;
        d.leading_spans = line.leading_spans;
        d.prior_shape = None;
        d.yaw_deg = line.yaw_deg;
        d.transform = line.transform.unwrap_or_default();
        d.lateral = line.lateral;
        d.height = line.height;
        d.smooth = line.smooth;
        d.spacing = line.spacing;
        d.follow_path = line.follow_path;
        d.surface = Some(line.surface_mode());
        let path = Path::with_prefix(d.mode, &d.points, d.smooth, d.leading_spans);
        d.length = path.length();
        d.repeat_count = line.members.len();
        (d.stops, d.tangents) = repeat_stops(&path, d.repeat_count, d.spacing, d.mode);
        d.poly = GuidePath::new(world, &path.points, &d.points, d.surface);
        // Recover each saved contact from its recorded pose without raycasting
        // the scene again just to display or select an existing line.
        d.hits = line
            .members
            .iter()
            .enumerate()
            .filter_map(|(i, id)| {
                let e = book.entry(*id)?;
                let slot = &line.slots[i % line.slots.len()];
                let frame = Quat::from_array(e.rotation) * Quat::from_array(slot.rotation).inverse();
                Some(SurfaceHit {
                    point: off + Vec3::from_array(e.position) - frame * Vec3::from_array(slot.offset),
                    normal: frame * Vec3::Z,
                    target: None,
                })
            })
            .collect();
        d.existing = false;
        d.frozen = queued || !book.line_editable(line);
        d.valid = !d.frozen;
        d.revision = book.revision();
        if d.opened_line.as_ref().is_none_or(|previous| previous.id != id) {
            d.opened_line = Some(line.clone());
        }
        d.saved = Some(line.clone());
        d.adjustment = None;
        d.dirty = false;
        d.limit_hit = false;
        d.save_on_refresh = false;
        d.restore_drag = false;
        d.selected = None;
        d.pressed = None;
        d.tentative = None;
        d.preview_members.clear();
        self.clear_draft_aims();
    }

    pub(in crate::build) fn line_replaces_preview(&self, id: Uuid) -> bool {
        self.arrange_line.as_ref().is_some_and(|d| d.preview_members.contains(&id))
    }

    pub(crate) fn delete_saved_line(&mut self, world: &World) {
        let Some(id) = self.active_line_id() else { return };
        if let Some(book) = &mut self.draft_book {
            match book.delete_line(id) {
                Ok(()) => {
                    if self.arrange_selecting() {
                        self.enter_arrange_select(world);
                    } else {
                        self.begin_new_line(world);
                    }
                }
                Err(error) => self.status = aurora_i18n::tr!("arrange-draft-input-save-error", error = error.to_string()),
            }
        }
    }

    /// Save completed panel edits and keyboard point deletion on the next
    /// rebuild. Dragging an anchor writes once, on pointer release.
    pub(crate) fn line_setting_changed(&mut self) {
        self.mark_line_dirty();
        if let Some(d) = self.arrange_line.as_mut() {
            d.save_on_refresh = d.saved.is_some() && !d.frozen;
        }
    }

    pub(crate) fn cancel_arrange_line(&mut self) -> bool {
        let Some(line) = self.arrange_line.take() else {
            return false;
        };
        if self.local_mode && !line.existing {
            self.preferred_line_settings = Some(LineSettings::from(&line));
        }
        self.clear_draft_aims();
        self.cancel_group_gesture();
        true
    }

    pub(crate) fn set_line_source(&mut self, existing: bool) {
        self.placement_group.cancel();
        self.clear_draft_aims();
        if let Some(d) = self.arrange_line.as_mut() {
            d.existing = existing && !self.local_mode;
            if d.existing && d.mode != LineMode::Legacy {
                // A group is distributed through interpolation anchors; the
                // construction handles of a saved Bezier have another meaning.
                d.mode = LineMode::Legacy;
                d.leading_spans = 0;
                d.prior_shape = None;
                d.smooth = false;
                d.drawing = true;
                d.points.clear();
                d.pressed = None;
                d.selected = None;
                d.insertion = None;
                d.snapped = None;
            }
            d.saved = None;
            d.opened_line = None;
            d.preview_members.clear();
            d.surface = None;
            d.save_on_refresh = false;
            d.frozen = false;
            d.tentative = None;
        }
        self.mark_line_dirty();
    }

    pub(crate) fn set_line_spacing(&mut self, spacing: f32) {
        if let Some(d) = self.arrange_line.as_mut() {
            d.spacing = spacing.clamp(0.25, 256.);
        }
        self.mark_line_dirty();
    }

    pub(crate) fn finish_line_spacing(&mut self, world: &World) {
        if self.arrange_line.as_ref().is_some_and(|d| {
            d.adjustment.is_none()
                && d.saved.as_ref().is_some_and(|line| {
                    line.transform.unwrap_or_default() != d.transform
                        || line.spacing != d.spacing
                        || line.yaw_deg != d.yaw_deg
                        || line.lateral != d.lateral
                        || line.height != d.height
                })
        }) {
            self.save_current_line(world);
        }
    }

    pub(crate) fn active_line_publishing(&self) -> bool {
        self.draft_publishing()
            && (!self.local_mode
                || self
                    .arrange_line
                    .as_ref()
                    .and_then(|d| d.saved.as_ref())
                    .is_some_and(|line| line.members.iter().any(|id| self.entry_queued_for_publish(*id))))
    }

    pub(crate) fn mark_line_dirty(&mut self) {
        if let Some(d) = self.arrange_line.as_mut() {
            d.dirty = true;
            d.valid = false;
        }
    }

    pub(crate) fn change_line_curve(&mut self, smooth: bool) {
        if let Some(d) = self.arrange_line.as_mut() {
            d.smooth = smooth;
        }
        self.line_setting_changed();
    }

    pub(crate) fn delete_line_point(&mut self) {
        let Some(d) = self.arrange_line.as_mut() else { return };
        if !d.can_delete_point() {
            return;
        }
        if let Some(i) = d.selected.take().filter(|i| *i < d.points.len()) {
            d.prior_shape = None;
            if d.mode == LineMode::Continuous && !d.drawing {
                // An interior junction owns the complete segment arriving at it.
                d.points.drain(i - 1..=i);
            } else {
                d.points.remove(i);
            }
            d.tentative = None;
            d.snapped = None;
            d.pressed = None;
            self.line_setting_changed();
        }
    }

    fn line_hit(&mut self, world: &World, s: &BuildSettings, scene: &Scene, cursor: Pixel) -> Option<Vec3> {
        if world.rlva_drops_picks() {
            return None;
        }
        let ray = self.placement_aim_ray(cursor);
        let sample_root = self.staged_root_indices(world);
        let d = self.arrange_line.as_mut()?;
        d.surfaces.sample_roots = sample_root;
        let far = s.select_limit().map_or(512., |dist| dist + ray.0.distance(world.agent.position));
        let mode = if d.existing {
            self.placement_group_input.surface.unwrap_or(SurfaceMode::Scene)
        } else {
            d.surface.unwrap_or(self.object_placer.mode)
        };
        let hit = d
            .surfaces
            .aim(world, scene, ray, far, if d.existing { mode } else { mode.exact() }, &d.excluded)?;
        let reach = world.rlva_select_limit().into_iter().chain(s.select_limit()).reduce(f32::min);
        reach
            .is_none_or(|limit| hit.point.distance(world.agent.position) <= limit)
            .then_some(hit.point)
    }

    fn legacy_line_down(&mut self, world: &World, s: &BuildSettings, scene: &Scene, cursor: Pixel) {
        self.line_refresh(world, scene);
        if let Some(d) = &self.arrange_line
            && let Some(active) = &d.saved
            && path_hit(&self.cam, &d.poly, cursor, 10. * self.cam.ppp).is_none()
            && let Some((id, _)) = d
                .cached_paths
                .iter()
                .filter(|(id, _)| **id != active.id)
                .filter_map(|(id, guide)| Some((*id, path_hit(&self.cam, &guide.path, cursor, 5. * self.cam.ppp)?.1)))
                .min_by(|a, b| a.1.total_cmp(&b.1))
        {
            self.select_saved_line(world, id);
            return;
        }
        if self.active_line_publishing() {
            return;
        }
        if self.arrange_line.as_ref().is_some_and(|d| d.frozen) {
            return;
        }
        if let Some(d) = &mut self.arrange_line
            && d.tentative.take().is_some()
        {
            d.dirty = true;
            self.line_refresh(world, scene);
        }
        let hit = self.line_hit(world, s, scene, cursor);
        let Some(d) = self.arrange_line.as_mut() else { return };
        let radius = (10. * s.gizmo_scale().max(1.) * self.cam.ppp).max(8.);
        let nearby = d
            .points
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                let (x, y) = self.cam.project_px(*p)?;
                let dist = (x - cursor.0).hypot(y - cursor.1);
                (dist <= radius).then_some((i, dist))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i);
        // Clicking the drawn stroke inserts an anchor in that span. Use the
        // actual displayed spline samples, so a curved segment is hit where it is drawn.
        d.insertion = None;
        if nearby.is_none() {
            let nearest = path_hit(&self.cam, &d.poly, cursor, 5. * self.cam.ppp);
            d.insertion = nearest.map(|(edge, _)| {
                let i = d.poly.edges[edge];
                if d.smooth && d.points.len() >= 3 {
                    i / SUBDIVISIONS + 1
                } else {
                    i + 1
                }
            });
        }
        d.selected = nearby;
        d.pressed = Some(LinePress::Point(cursor, nearby, hit));
    }

    pub(super) fn line_suspend_camera(&mut self) {
        if let Some(d) = self.arrange_line.as_mut()
            && let Some(LinePress::Point(_, Some(i), original)) = d.pressed.take()
        {
            if d.saved.is_some() {
                d.restore_drag = true;
            } else if d.mode != LineMode::Legacy
                && let Some(point) = original
                && let Some(anchor) = d.points.get_mut(i)
            {
                *anchor = point;
                d.dirty = true;
            }
        }
    }

    pub(super) fn line_blocked(&mut self) {
        self.line_suspend_camera();
        if let Some(d) = self.arrange_line.as_mut() {
            d.snapped = None;
            if d.tentative.take().is_some() {
                d.dirty = true;
            }
        }
    }

    fn legacy_line_hover(&mut self, world: &World, s: &BuildSettings, scene: &Scene, cursor: Pixel) {
        if self.arrange_line.as_ref().is_some_and(|d| d.region != world.main_region) {
            self.cancel_arrange_line();
            return;
        }
        if let Some(LinePress::Point(start, Some(i), _)) = self.arrange_line.as_ref().and_then(|d| d.pressed)
            && super::rect_dragged(start, cursor, self.cam.ppp)
            && let Some(at) = self.line_hit(world, s, scene, cursor)
            && let Some(d) = self.arrange_line.as_mut()
            && !d.points[i].abs_diff_eq(at, 0.005)
        {
            d.points[i] = at;
            d.dirty = true;
            d.valid = false;
        }
        if self.draft_inventory_input()
            && self
                .arrange_line
                .as_ref()
                .is_some_and(|d| !d.existing && d.saved.is_none() && !d.points.is_empty() && d.pressed.is_none())
        {
            let hover = self.line_hit(world, s, scene, cursor);
            let d = self.arrange_line.as_mut().unwrap();
            // A hover over an existing segment or anchor is an edit gesture,
            // not a new section. Hit-test only the fixed path.
            let hover = hover
                .filter(|_| {
                    let pixel = glam::Vec2::new(cursor.0, cursor.1);
                    !polyline(&d.points, d.smooth).windows(2).any(|seg| {
                        let Some((ax, ay)) = self.cam.project_px(seg[0]) else {
                            return false;
                        };
                        let Some((bx, by)) = self.cam.project_px(seg[1]) else {
                            return false;
                        };
                        let a = glam::Vec2::new(ax, ay);
                        let dir = glam::Vec2::new(bx, by) - a;
                        (a + dir * ((pixel - a).dot(dir) / dir.length_squared().max(0.001)).clamp(0., 1.)).distance(pixel)
                            <= 6. * self.cam.ppp
                    })
                })
                .filter(|h| d.points.last().is_some_and(|last| last.distance_squared(*h) > 0.0004));
            if d.tentative.zip(hover).is_none_or(|(a, b)| !a.abs_diff_eq(b, 0.005)) && (d.tentative.is_some() || hover.is_some()) {
                d.tentative = hover;
                d.dirty = true;
            }
        }
        self.line_refresh(world, scene);
    }

    fn legacy_line_up(&mut self, world: &World, s: &BuildSettings, scene: &Scene, cursor: Pixel) {
        self.legacy_line_hover(world, s, scene, cursor);
        let Some(d) = self.arrange_line.as_mut() else { return };
        let Some(LinePress::Point(start, selected, Some(at))) = d.pressed.take() else {
            return;
        };
        if selected.is_none()
            && !super::rect_dragged(start, cursor, self.cam.ppp)
            && d.points.len() < MAX_POINTS
            && d.points.last().is_none_or(|last| last.distance_squared(at) > 0.0004)
        {
            let index = d.insertion.unwrap_or(d.points.len()).min(d.points.len());
            d.points.insert(index, at);
            d.selected = Some(index);
            d.dirty = true;
        }
        self.line_refresh(world, scene);
        self.save_current_line(world);
    }

    pub(crate) fn line_refresh(&mut self, world: &World, scene: &Scene) {
        if self.arrange_line.as_ref().is_some_and(|d| d.region != world.main_region) {
            self.cancel_arrange_line();
            return;
        }
        let terrain_revision = world.main_region.and_then(|h| world.regions.get(&h)).map(|r| r.terrain_revision);
        if let Some(d) = &mut self.arrange_line
            && d.guide_terrain_revision != terrain_revision
        {
            d.guide_terrain_revision = terrain_revision;
            d.cached_paths.clear();
            d.paths_revision = None;
            d.last_snap = None;
            // Only the display/hit geometry of a saved row needs refreshing.
            // A streamed terrain patch must never rewrite its journal entries.
            let controls = d.preview_points();
            let path = Path::with_prefix(d.mode, &controls, d.smooth, d.leading_spans);
            let mode = if d.existing {
                self.placement_group_input.surface
            } else {
                Some(d.surface.unwrap_or(self.object_placer.mode))
            };
            d.poly = GuidePath::new(world, &path.points, &controls, mode);
        }
        if !self.arrange_selecting()
            && let Some(d) = &mut self.arrange_line
            && !d.existing
            && let Some(book) = &self.draft_book
            && d.paths_revision != Some(book.revision())
            && let Some(off) = world.main_region.and_then(|r| world.region_offset(r))
        {
            d.cached_paths.retain(|id, _| book.line(*id).is_some());
            for line in book.lines() {
                if d.cached_paths.get(&line.id).is_none_or(|guide| !guide.matches(line)) {
                    d.cached_paths.insert(line.id, SavedGuide::new(world, off, line));
                }
            }
            d.paths_revision = Some(book.revision());
        }
        if let Some(d) = &self.arrange_line
            && d.restore_drag
            && let Some(saved) = &d.saved
        {
            self.select_saved_line(world, saved.id);
        }
        if let Some(d) = &self.arrange_line
            && let Some(saved) = &d.saved
            && let Some(book) = &self.draft_book
            && (d.revision != book.revision() || d.frozen != (!book.line_editable(saved) || self.active_line_publishing()))
        {
            let Some(latest) = book.line(saved.id) else {
                // Undo of creation or completed publication retires this editor.
                self.cancel_arrange_line();
                return;
            };
            let frozen = !book.line_editable(latest) || self.active_line_publishing();
            if latest != saved || d.frozen != frozen {
                self.select_saved_line(world, latest.id);
            } else if let Some(d) = &mut self.arrange_line {
                d.revision = book.revision();
            }
        }
        let drafts = self.draft_inventory_input();
        let sample_root = self.staged_root_indices(world);
        let Some(d) = self.arrange_line.as_mut() else { return };
        d.surfaces.sample_roots = sample_root;
        if d.frozen {
            return;
        }
        if self.local_mode && !d.existing && d.saved.is_some() && self.object_placer.sources.picker.is_none() {
            let controls = SourceControls::read(&self.object_placer);
            if controls != d.source_controls {
                d.source_controls = controls;
                d.replace_slots = true;
                d.dirty = true;
            }
        }
        let growing_random_pack = d
            .saved
            .as_ref()
            .is_some_and(|s| s.source.is_some_and(|r| r.random) && d.repeat_count > s.slots.len());
        if drafts && !d.existing && (d.saved.is_none() || d.replace_slots || growing_random_pack) {
            let inputs = self
                .object_placer
                .layout_inputs(world, scene, d.transform, self.object_info.revision);
            if d.inputs != Some(inputs) {
                d.inputs = Some(inputs);
                d.dirty = true;
            }
        }
        if !d.dirty {
            return;
        }
        d.dirty = false;
        let controls = d.preview_points();
        let path = Path::with_prefix(d.mode, &controls, d.smooth, d.leading_spans);
        let mode = if d.existing {
            self.placement_group_input.surface
        } else {
            Some(d.surface.unwrap_or(self.object_placer.mode))
        };
        d.poly = GuidePath::new(world, &path.points, &controls, mode);
        if d.existing {
            (d.length, d.stops) = distribute(&path.points, self.placement_group.count());
        } else {
            let length = path.length();
            d.length = length;
            // Group transforms preserve membership even when flattening a scaled
            // curve changes its measured arc length slightly. A source, facing
            // or offset edit keeps that count. A real guide or pitch edit resamples.
            let unchanged_guide = d.saved.as_ref().filter(|saved| {
                !d.drawing
                    && d.tentative.is_none()
                    && d.spacing == saved.spacing
                    && d.mode == saved.mode
                    && d.leading_spans == saved.leading_spans
                    && d.smooth == saved.smooth
                    && d.points.len() == saved.anchors.len()
                    && world.main_region.and_then(|region| world.region_offset(region)).is_some_and(|off| {
                        d.points
                            .iter()
                            .zip(&saved.anchors)
                            .all(|(point, local)| *point == off + Vec3::from_array(*local))
                    })
            });
            let count = unchanged_guide.map_or_else(|| spaced_object_count(length, d.spacing), |line| line.members.len());
            d.limit_hit = count > if drafts { MAX_ROOTS } else { super::arrange_brush::LIMIT };
            d.repeat_count = count;
            d.valid = count > 0
                && !d.limit_hit
                && (d.saved.is_some() || self.object_placer.sources.current_item(world).is_some())
                && d.surface.unwrap_or(self.object_placer.mode) != SurfaceMode::Navmesh;
            (d.stops, d.tangents) = if d.valid {
                repeat_stops(&path, count, d.spacing, d.mode)
            } else {
                (Vec::new(), Vec::new())
            };
            if drafts {
                let seed = d.seed;
                let along = d.follow_path;
                let mode = d.surface.unwrap_or(self.object_placer.mode);
                let mut hits = Vec::with_capacity(d.stops.len());
                for (&at, &tangent) in d.stops.iter().zip(&d.tangents) {
                    // Sample the floor under the offset row so a hedge on a bank
                    // follows the ground on its own side of the guide.
                    let foot = lateral_position(at, tangent, d.lateral);
                    let Some(mut hit) = d.surfaces.below(world, scene, foot, mode.exact(), &d.excluded) else {
                        break;
                    };
                    if mode == SurfaceMode::Stable
                        && (hit.point.z - foot.z).abs() > 0.8
                        && hits.last().is_some_and(|old: &SurfaceHit| old.target != hit.target)
                    {
                        // Crossing a deck edge cannot move the row to a different floor.
                        break;
                    }
                    if !world.rlva_can_place_at(hit.point) {
                        break;
                    }
                    hit.point.z += d.height;
                    hits.push(hit);
                }
                let headings: Vec<_> = d.tangents.iter().map(|&t| slot_heading(t, along, d.yaw_deg)).collect();
                let entries = if hits.len() != d.repeat_count {
                    Vec::new()
                } else if let Some(line) = d.saved.as_ref().filter(|_| !d.replace_slots) {
                    // A new span in a random pack draws only its new slots.
                    // Existing variants and authored offsets keep their saved poses.
                    let kept = if line.source.is_some_and(|s| s.random) {
                        line.slots.len().min(hits.len())
                    } else {
                        hits.len()
                    };
                    let stable_height = (mode == SurfaceMode::Stable || mode == SurfaceMode::Terrain && self.object_placer.stable_terrain)
                        .then_some(d.height);
                    self.object_placer.base_surfaces.sample_roots = sample_root;
                    let mut entries = rebuild_slots(
                        world,
                        scene,
                        &mut self.object_placer,
                        &hits[..kept],
                        &headings[..kept],
                        line,
                        d.transform,
                        seed,
                        stable_height,
                    );
                    if kept < hits.len() {
                        entries.extend(self.draft_at_hits(world, scene, &hits[kept..], seed, kept, Some(&headings[kept..]), false, None));
                    }
                    entries
                } else {
                    self.draft_at_hits(world, scene, &hits, seed, 0, Some(&headings), false, None)
                };
                let d = self.arrange_line.as_mut().unwrap();
                d.hits = hits;
                d.valid = d.valid && entries.len() == d.repeat_count;
                d.preview_members.clear();
                if d.valid
                    && let Some(line) = &d.saved
                {
                    d.preview_members.extend(line.members.iter().copied());
                }
                let save = (std::mem::take(&mut d.save_on_refresh) || d.replace_slots) && d.valid && d.can_save_geometry();
                if !d.valid
                    && !d.limit_hit
                    && (d.replace_slots
                        || d.repeat_count > 0 && (self.object_placer.max_li.is_some() || !self.object_placer.allow_unmeasured))
                {
                    self.status = aurora_i18n::tr!("arrange-line-no-eligible").to_owned();
                } else if self.status == aurora_i18n::tr!("arrange-line-no-eligible") {
                    self.status.clear();
                }
                let valid = d.valid;
                self.set_draft_aims(world, if valid { entries } else { vec![] });
                if save {
                    self.save_current_line(world);
                }
            }
            return;
        }
        d.repeat_count = d.stops.len();
        if d.stops.is_empty() {
            d.valid = false;
            self.placement_group.cancel();
            return;
        }
        d.valid = self.placement_group.distribute_along_line(
            world,
            scene,
            &d.stops,
            self.placement_group_input.surface,
            self.placement_group_input.follow_slope,
            d.follow_path,
        );
        if !d.valid {
            let issue = self.placement_group.issue;
            self.placement_group.cancel();
            self.placement_group.issue = issue;
        }
    }

    fn save_current_line(&mut self, world: &World) -> bool {
        if world.teleporting
            || !self.draft_context_matches(world)
            || world.rlva.has("showinv")
            || world.rlva_drops_picks()
            || !world.rlva_can_rez(None)
            || self.active_line_publishing()
        {
            return false;
        }
        let Some(d) = self.arrange_line.as_ref() else { return false };
        if !d.valid || d.frozen || d.existing || !d.can_save_geometry() {
            return false;
        }
        let Some(off) = world.main_region.and_then(|r| world.region_offset(r)) else {
            return false;
        };
        let mut entries = self.line_aim_entries().to_vec();
        if entries.len() != d.repeat_count || entries.len() != d.hits.len() || entries.is_empty() {
            return false;
        }
        let book = self.draft_book.as_mut().unwrap();
        let old = d.saved.as_ref();
        let follow_slope = self.object_placer.follow_slope;
        let recipe = if old.is_none() || d.replace_slots {
            let p = &self.object_placer;
            p.sources.selected.zip(p.sources.current_item(world)).map(|(row, item)| LineSource {
                inline_source: p.sources.inline_source,
                row,
                item,
                seed: d.seed,
                random: p.sources.random,
                include_subpacks: p.sources.include_subpacks,
                max_li: p.max_li,
                allow_unmeasured: p.allow_unmeasured,
            })
        } else {
            old.and_then(|line| line.source)
        };
        let mut slots = old
            .filter(|line| !d.replace_slots && line.transform.unwrap_or_default() == d.transform)
            .map(|line| line.slots.clone())
            .unwrap_or_default();
        // Legacy paths may have intentionally repeated a shorter saved pattern.
        // Preserve it exactly. Current random packs can acquire new distinct slots.
        if slots.is_empty() || recipe.is_some_and(|s| s.random) || old.is_some_and(|s| s.transform.is_some()) {
            for (i, e) in entries.iter().enumerate().skip(slots.len()) {
                let heading = slot_heading(d.tangents[i], d.follow_path, d.yaw_deg);
                let frame = slot_frame(d.hits[i].normal, heading, follow_slope).inverse();
                slots.push(LineSlot {
                    item: e.item,
                    offset: (frame * (Vec3::from_array(e.position) - (d.hits[i].point - off))).to_array(),
                    rotation: (frame * Quat::from_array(e.rotation)).normalize().to_array(),
                    scale: e.scale,
                    estimated_li: e.estimated_li,
                });
            }
        }
        for (i, entry) in entries.iter_mut().enumerate() {
            entry.id = old.and_then(|line| line.members.get(i)).copied().unwrap_or_else(Uuid::new_v4);
        }
        let line = SavedLine {
            id: old.map_or_else(Uuid::new_v4, |line| line.id),
            number: old.map_or_else(|| book.next_line_number(), |line| line.number),
            source: recipe,
            source_rows: if let Some(saved) = old.filter(|_| !d.replace_slots) {
                saved.source_rows.clone()
            } else {
                self.object_placer.sources.inline_pool().to_vec()
            },
            transform: (old.is_none() || old.is_some_and(|s| s.transform.is_some()) || d.transform != LayoutTransform::default())
                .then_some(d.transform),
            anchors: d.points.iter().map(|p| (*p - off).to_array()).collect(),
            mode: d.mode,
            leading_spans: d.leading_spans,
            yaw_deg: d.yaw_deg,
            lateral: d.lateral,
            height: d.height,
            smooth: d.smooth,
            spacing: d.spacing,
            follow_path: d.follow_path,
            follow_slope,
            terrain: d.surface.unwrap_or(self.object_placer.mode) == SurfaceMode::Terrain,
            stable_ground: match d.surface.unwrap_or(self.object_placer.mode) {
                SurfaceMode::Stable => true,
                SurfaceMode::Terrain => self.object_placer.stable_terrain,
                _ => false,
            },
            slots,
            members: entries.iter().map(|e| e.id).collect(),
        };
        let finish = d.finish_after_save && self.local_mode;
        let revision = book.revision();
        let id = line.id;
        match book.save_line(line.clone(), entries) {
            Ok(()) => {
                let d = self.arrange_line.as_mut().unwrap();
                d.saved = Some(line);
                d.replace_slots = false;
                d.finish_after_save = false;
                d.revision = book.revision();
                d.surface = Some(d.surface.unwrap_or(self.object_placer.mode));
                d.preview_members.clear();
                if book.revision() != revision {
                    self.attach_deferred_line_edit(id, revision);
                }
                self.clear_draft_aims();
                self.status.clear();
                if finish {
                    self.finish_new_line(world);
                }
                true
            }
            Err(error) => {
                self.status = aurora_i18n::tr!("arrange-draft-input-save-error", error = error.to_string());
                false
            }
        }
    }

    fn finish_new_line(&mut self, world: &World) {
        self.begin_new_line(world);
    }

    /// Keep the edited row in the local journal until Make Live.
    pub(crate) fn finish_local_line_edit(&mut self, world: &World, scene: &Scene) {
        self.line_refresh(world, scene);
        let Some(d) = &self.arrange_line else { return };
        if !self.local_mode
            || d.opened_line.is_none()
            || d.drawing
            || d.frozen
            || !d.valid
            || d.replace_slots
            || !self.draft_context_matches(world)
            || self.active_line_publishing()
            || world.teleporting
            || world.rlva.has("showinv")
            || world.rlva_drops_picks()
            || !world.rlva_can_rez(None)
        {
            return;
        }
        if !d.preview_members.is_empty() && !self.save_current_line(world) {
            return;
        }
        if self.arrange_selecting() {
            self.enter_arrange_select(world);
        } else {
            self.begin_new_line(world);
        }
    }

    pub(crate) fn apply_arrange_line(&mut self, world: &World, scene: &Scene) {
        if self
            .arrange_line
            .as_ref()
            .is_some_and(|d| d.mode != LineMode::Legacy && !d.can_save_geometry())
        {
            return;
        }
        // Pinning anchors journals local poses even in Live mode. Only this
        // explicit action can enqueue the saved member UUIDs for world rez.
        if let Some(d) = &mut self.arrange_line
            && d.tentative.take().is_some()
        {
            d.dirty = true;
        }
        self.line_refresh(world, scene);
        let Some(d) = self.arrange_line.as_ref().filter(|d| d.valid) else {
            return;
        };
        if self.draft_inventory_input() && !d.existing {
            if self.active_line_publishing() || d.frozen || world.teleporting || !self.draft_context_matches(world) {
                return;
            }
            let needs_save = d.saved.is_none() || !d.preview_members.is_empty();
            if needs_save && !self.save_current_line(world) {
                return;
            }
            if !self.local_mode
                && let Some(line) = self.arrange_line.as_ref().and_then(|d| d.saved.as_ref())
            {
                let members = line.members.clone();
                self.draft_session.held = false;
                self.submit_live_entries(world, &members);
            }
        } else if !d.existing {
            let contacts = d.stops.clone();
            if self.start_arrange_batch(world, contacts) {
                self.arrange_line = None;
            }
        } else if !self.local_mode && self.commit_placement_group(world) {
            self.arrange_line = None;
        }
    }

    pub(super) fn line_draw(&self, p: &Painter3d, size: f32) {
        if self.arrange_selecting() {
            return; // The Select overlay draws selected and hovered guides with the native gizmo.
        }
        let Some(d) = self.arrange_line.as_ref() else { return };
        // These are screen overlays. Project the same world coordinates used for picking.
        for (_, guide) in d
            .cached_paths
            .iter()
            .filter(|(id, _)| d.saved.as_ref().is_none_or(|line| line.id != **id))
        {
            for seg in guide.path.windows(2) {
                p.line_cased(seg[0], seg[1], p.pal.ink.gamma_multiply(0.72), 1.7 * size);
            }
        }
        // The control polygon explains where to drag without making the bend
        // handles look like places where an asset will be stamped.
        if d.leading_spans > 0 || matches!(d.mode, LineMode::Curve | LineMode::Complex | LineMode::Continuous) {
            let controls = d.points.iter().chain(d.tentative.iter());
            for (a, b) in controls.clone().zip(controls.skip(1)) {
                p.line(*a, *b, p.pal.violet_light.gamma_multiply(0.65), 1.25 * size);
            }
        }
        for seg in d.poly.windows(2) {
            p.line_cased(seg[0], seg[1], p.pal.ink, 2.75 * size);
        }
        measurements::draw(p, &d.points, d.tentative, size);
        if d.valid {
            if !d.existing && self.draft_inventory_input() {
                for hit in &d.hits {
                    p.square(hit.point, 5.5 * size, p.pal.success, egui::Stroke::new(1., p.pal.navy));
                }
            } else {
                for point in &d.stops {
                    p.square(*point, 5.5 * size, p.pal.success, egui::Stroke::new(1., p.pal.navy));
                }
            }
        }
        for (i, at) in d.points.iter().enumerate() {
            let prefix_end = usize::from(d.leading_spans) * 2;
            let handle = match d.mode {
                _ if i < prefix_end => i % 2 == 1,
                LineMode::Curve | LineMode::Continuous => i % 2 == 1,
                LineMode::Complex => i == prefix_end + 1 || i == prefix_end + 2,
                _ => false,
            };
            let size = size * if d.selected == Some(i) { 15. } else { 11.5 };
            if handle {
                p.square(*at, size, p.pal.navy, egui::Stroke::new(1.5, p.pal.violet_light));
            } else if let Some(pos) = p.cam.project(*at) {
                p.painter
                    .circle(pos, size * 0.55, p.pal.violet_light, egui::Stroke::new(1., p.pal.ink));
            }
        }
        if d.mode != LineMode::Legacy {
            let moving = d.tentative.or_else(|| {
                let LinePress::Point(_, Some(i), _) = d.pressed? else { return None };
                d.points.get(i).copied()
            });
            if let Some(at) = moving
                && let Some(pos) = p.cam.project(at)
            {
                let color = if d.snapped.is_some() { p.pal.success } else { p.pal.ink };
                p.painter.circle_stroke(pos, 9. * size, egui::Stroke::new(4., p.pal.navy));
                p.painter.circle_stroke(pos, 9. * size, egui::Stroke::new(2.25, color));
                if let Some(kind) = d.snapped {
                    let label = match kind {
                        LineSnapKind::Straight => aurora_i18n::tr!("arrange-line-finish-straight"),
                        LineSnapKind::BasicCurve => aurora_i18n::tr!("arrange-line-finish-curve"),
                        LineSnapKind::FinishChain => aurora_i18n::tr!("arrange-line-finish-chain"),
                        LineSnapKind::Tangent => aurora_i18n::tr!("arrange-line-hit-tangent"),
                        LineSnapKind::Endpoint => aurora_i18n::tr!("arrange-line-hit-end"),
                        LineSnapKind::Node => aurora_i18n::tr!("arrange-line-snap-node"),
                        LineSnapKind::Path => aurora_i18n::tr!("arrange-line-hit-path"),
                        LineSnapKind::RightAngle => aurora_i18n::tr!("arrange-line-hit-right"),
                        LineSnapKind::FortyFive => aurora_i18n::tr!("arrange-line-angle-45"),
                        LineSnapKind::OneThirtyFive => aurora_i18n::tr!("arrange-line-angle-135"),
                        LineSnapKind::Length => "",
                    };
                    let details = d.snapped_length.map(|mark| {
                        let metres = aurora_i18n::number(f64::from(mark.metres), 2);
                        if mark.previous {
                            aurora_i18n::tr!("arrange-line-length-match", length = metres)
                        } else {
                            aurora_i18n::tr!("arrange-line-length-step-hit", length = metres)
                        }
                    });
                    let label = match details {
                        Some(details) if label.is_empty() => details,
                        Some(details) => aurora_i18n::tr!("arrange-line-combined-guides", angle = label, length = details),
                        None => label.to_owned(),
                    };
                    if kind == LineSnapKind::Tangent
                        && let Some(pivot) = d.points.last()
                    {
                        p.line_cased(*pivot, at, color, 1.5);
                    }
                    if kind == LineSnapKind::RightAngle {
                        let index = match d.pressed {
                            Some(LinePress::Point(_, Some(i), _)) => i,
                            _ => d.points.len(),
                        };
                        if let Some((before, pivot, _)) = d.construction_axes(index) {
                            let incoming = (before - pivot).truncate();
                            let outgoing = (at - pivot).truncate();
                            let arm = p
                                .cam
                                .meters_for_points(pivot, 12.)
                                .min(incoming.length() * 0.45)
                                .min(outgoing.length() * 0.45);
                            let incoming = incoming.normalize_or_zero().extend(0.);
                            let outgoing = outgoing.normalize_or_zero().extend(0.);
                            let corner = pivot + (incoming + outgoing) * arm;
                            p.line_cased(pivot + incoming * arm, corner, color, 1.5);
                            p.line_cased(corner, pivot + outgoing * arm, color, 1.5);
                        }
                    }
                    let origin = pos + egui::vec2(11., -10.);
                    let font = egui::FontId::proportional(12.);
                    p.painter.text(
                        origin + egui::vec2(1., 1.),
                        egui::Align2::LEFT_BOTTOM,
                        &label,
                        font.clone(),
                        p.pal.navy,
                    );
                    p.painter.text(origin, egui::Align2::LEFT_BOTTOM, label, font, color);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrange_saved_slot_scale_pins_locked_height_and_keeps_the_support_point() {
        let item = Uuid::new_v4();
        let slot = LineSlot {
            item,
            offset: [0., 0., 1.5],
            rotation: Quat::IDENTITY.to_array(),
            scale: [1.; 3],
            estimated_li: Some(1),
        };
        let authored = Vec3::new(1., 2., 3.);
        let bounds = (-authored * 0.5, authored * 0.5);
        let hit = SurfaceHit {
            point: Vec3::new(4., 9., 36.),
            normal: Vec3::Z,
            target: None,
        };
        let previous = LayoutTransform::default();
        let mut next = previous;
        next.toggle_lock(2, 3.);
        next.scale_percent = 200;
        let (root, rotation, scale) = revised_slot_pose(
            &slot,
            Quat::IDENTITY,
            hit,
            previous,
            next,
            430,
            (0, 0),
            authored,
            bounds,
            false,
            true,
        );
        assert_eq!(scale, Vec3::new(2., 2., 1.));
        assert_eq!(rotation, Quat::IDENTITY);
        assert_eq!(root, hit.point + Vec3::Z * 1.5);
        next.toggle_lock(2, 3.);
        next.scale_percent = 300;
        let (root, _, _) = revised_slot_pose(
            &slot,
            Quat::IDENTITY,
            hit,
            previous,
            next,
            430,
            (0, 0),
            authored,
            bounds,
            false,
            true,
        );
        assert_eq!(root, hit.point + Vec3::Z * 2.25);
        let (root, _, scale) = revised_slot_pose(
            &slot,
            Quat::IDENTITY,
            hit,
            previous,
            next,
            430,
            (0, 0),
            authored,
            bounds,
            false,
            false,
        );
        assert_eq!(root, hit.point + Vec3::Z * 1.5);
        assert_eq!(scale, Vec3::ONE);
    }

    #[test]
    fn arrange_line_exact_end_interval_survives_float_rounding_without_fitting_a_short_row() {
        assert_eq!(spaced_object_count(9.99999, 2.), 6);
        assert_eq!(spaced_object_count(9.99, 2.), 5);
        assert_eq!(spaced_object_count(12., 2.), 7);
    }

    #[test]
    fn arrange_line_group_preview_keeps_world_intact_and_apply_sets_root_centres_once() {
        use aurora_net::build::BuildCmd;
        let (world, scene, mut group, indices) = super::super::placement_group::tests::fixture(3);
        let before = group.snapshot(&world);
        let at = [Vec3::new(70., 70., 0.), Vec3::new(70., 75., 0.), Vec3::new(70., 80., 0.)];
        assert!(group.distribute_along_line(&world, &scene, &at, None, false, true));
        assert_eq!(before, group.snapshot(&world));
        let expected = group.target_snapshot();
        for (&idx, target) in indices.iter().take(3).zip(at) {
            let root = world.objects.get(idx).unwrap();
            let (_, _, position, rotation, _) = expected.iter().find(|(id, ..)| *id == root.full_id).unwrap();
            assert!(position.truncate().abs_diff_eq(target.truncate(), 0.0001));
            assert!((*rotation * Vec3::X).abs_diff_eq(Vec3::Y, 0.0001));
        }
        let commands = group.commit_result(&world).unwrap();
        assert!(matches!(&commands[..],[BuildCmd::Transform{updates,..}] if updates.len()==3 && updates.iter().all(|v|v.linked)));
    }

    #[test]
    fn arrange_line_slot_frame_preserves_authored_rotation_and_tracks_the_new_tangent() {
        let hit = |point, normal| SurfaceHit {
            point,
            normal,
            target: None,
        };
        let flat = [hit(Vec3::ZERO, Vec3::Z), hit(Vec3::X, Vec3::Z)];
        let slope = (Vec3::Y + Vec3::Z).normalize();
        let turned = [hit(Vec3::ZERO, slope), hit(Vec3::Y, slope)];
        let authored = Quat::from_rotation_x(0.53);
        let old = slot_frame(flat[0].normal, slot_heading(Vec3::X, true, 0.), true);
        let relative = old.inverse() * authored;
        let new = slot_frame(turned[0].normal, slot_heading(Vec3::Y, true, 0.), true);
        assert!((new * relative * Vec3::X).abs_diff_eq((Vec3::Y - Vec3::Z).normalize(), 0.0001));
        assert!((new * Vec3::Z).abs_diff_eq(slope, 0.0001));
        assert!(slot_frame(turned[0].normal, slot_heading(Vec3::Y, false, 0.), false).abs_diff_eq(Quat::IDENTITY, 0.0001));
    }

    #[test]
    fn arrange_line_offsets_follow_travel_and_yaw_is_relative_to_selected_facing() {
        let at = Vec3::new(20., 11., 5.);
        assert_eq!(lateral_position(at, Vec3::X, 1.5), at + 1.5 * Vec3::Y);
        assert_eq!(lateral_position(at, Vec3::Y, -1.5), at + 1.5 * Vec3::X);
        let turned = slot_frame(Vec3::Z, slot_heading(Vec3::Y, true, 90.), false);
        assert!((turned * Vec3::X).abs_diff_eq(Vec3::NEG_X, 0.0001));
        let fixed = slot_frame(Vec3::Z, slot_heading(Vec3::Y, false, 90.), false);
        assert!((fixed * Vec3::X).abs_diff_eq(Vec3::Y, 0.0001));
    }

    #[test]
    fn arrange_line_distributes_by_distance_through_short_and_long_segments() {
        let (_, stops) = distribute(&[Vec3::ZERO, Vec3::X, Vec3::X * 9.], 4);
        assert_eq!(stops, vec![Vec3::ZERO, Vec3::X * 3., Vec3::X * 6., Vec3::X * 9.]);
        assert!(distribute(&[Vec3::X, Vec3::X], 3).1.is_empty());
    }
    #[test]
    fn arrange_line_curves_interpolate_anchors_and_retain_both_endpoints() {
        let p = [Vec3::ZERO, Vec3::new(1., 3., 1.), Vec3::new(5., 3., 0.), Vec3::X * 8.];
        let curve = polyline(&p, true);
        for (i, pt) in p.iter().enumerate() {
            assert!(curve[i * SUBDIVISIONS].abs_diff_eq(*pt, 0.0001));
        }
        let (length, stops) = distribute(&curve, 10);
        assert!(length > p[0].distance(p[3]));
        assert_eq!(stops.first(), Some(&p[0]));
        assert_eq!(stops.last(), Some(&p[3]));
    }
}

//! Draw-only instances of eligible inventory objects. Verified originals can retain
//! appearance recipes in the viewer cache. GPU resources are always session-local.
//! A pending appearance has a small placement ring.
mod matching;
pub(crate) mod recipe;
pub(crate) mod thumbnail;
use super::{CullView, FaceDraw, GeomKey, Pass, Scene, blend_order, texture_importance, textures::TexSource};
use crate::{
    app::inventory_drag::placer_cargo,
    build::{BuildTool, Tool},
    ui::context::flags as permissions,
    world::World,
};
use aurora_render::{DrawCmd, DrawLists, DrawRecord, MeshAlloc, Renderer, ShadowCaster, Vertex, flags};
use glam::{Mat4, Quat, Vec3};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};
use uuid::Uuid;

const MAX_SAMPLES: usize = 256;
const MAX_TEMPLATE_FACES: usize = 2048;
const MAX_VISIBLE_FACES: usize = 32_768;
const SAMPLE_INTERVAL: Duration = Duration::from_millis(125);
pub(crate) const LINKSET_QUIET: Duration = Duration::from_millis(750);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PreviewInstance {
    pub entry_id: Option<Uuid>,
    pub item: Uuid,
    pub saved_local: bool,
    /// A previous submission needs review. Show its location without rendering another asset.
    pub review_marker: bool,
    pub position: Vec3,
    pub rotation: Quat,
    /// Multipliers on the original root axes, not dimensions in metres.
    pub scale: Vec3,
}

struct Face {
    geometry: GeomKey,
    draw: FaceDraw,
    material: DrawRecord,
    local: Mat4,
    maps: [Uuid; 4],
    bounds: blend_order::FaceBounds,
}

#[derive(Default)]
struct Template {
    faces: Vec<Face>,
    geometry: HashSet<GeomKey>,
    textures: HashSet<Uuid>,
    radius: f32,
    last_use: u32,
    texture_generation: u64,
    min: Vec3,
    max: Vec3,
    authored: Option<(Vec3, Quat)>,
    native_plant: bool,
    base: std::sync::OnceLock<Option<(Vec3, Vec3)>>,
    appearance_signature: std::sync::OnceLock<Option<[u8; 32]>>,
    static_flex: bool,
    persistable: bool,
    // Immutable shape inputs allow a distant instance to stream its own LOD
    // even after the source object was removed. Cache one face map per level.
    shapes: HashMap<GeomKey, aurora_prim::params::VolumeParams>,
    lower: [Option<Vec<Option<DrawCmd>>>; 3],
    checked_lod: [Option<u32>; 3],
}

#[derive(Default)]
pub(super) struct Preview {
    templates: HashMap<Uuid, Template>,
    restores: HashMap<Uuid, recipe::Restore>,
    template_revision: u64,
    scratch: Vec<PreviewInstance>,
    wanted: HashSet<Uuid>,
    visible_missing: HashSet<Uuid>,
    cold_bounds: HashMap<Uuid, Option<(Vec3, Vec3)>>,
    demand_region: Option<(aurora_net::RegionHandle, Option<Uuid>)>,
    cache_full_in_view: bool,
    active: Option<Uuid>,
    retry: HashMap<Uuid, Instant>,
    progress: HashMap<Uuid, usize>,
    capture_traces: HashMap<Uuid, CaptureTrace>,
    // A freshly streamed root can precede its children. Require the same
    // membership for a quiet period before freezing an appearance.
    membership: HashMap<Uuid, (Uuid, Vec<Uuid>, Instant)>,
    slots: Vec<u32>,
    marker: Option<MeshAlloc>,
    context: Option<(Uuid, Uuid)>,
    revision: Option<u64>,
    blend: Vec<(f32, DrawCmd, bool, bool)>,
}

// Keep wall-clock waits distinct from CPU time spent testing or assembling a
// template. Only active temporary samples receive traces, and only at debug level.
struct CaptureTrace {
    started: Instant,
    stage: &'static str,
    stage_since: Instant,
    attempts: u32,
    cpu: Duration,
}

impl CaptureTrace {
    fn observe(&mut self, item: Uuid, now: Instant, stage: &'static str, cpu: Duration) {
        self.attempts += 1;
        self.cpu += cpu;
        if self.stage != stage {
            log::debug!(
                "Scene Builder cache capture {item}: {} ms with {} as first outstanding requirement; now {stage}",
                now.saturating_duration_since(self.stage_since).as_millis(),
                self.stage
            );
            self.stage = stage;
            self.stage_since = now;
        }
        if stage == "ready" {
            log::debug!(
                "Scene Builder cache capture {item}: ready in {} ms, {} attempts, {} us local capture work",
                now.saturating_duration_since(self.started).as_millis(),
                self.attempts,
                self.cpu.as_micros()
            );
        }
    }
}

fn with_alloc(draw: DrawCmd, mesh: &MeshAlloc) -> DrawCmd {
    DrawCmd {
        first_index: mesh.index_offset,
        index_count: mesh.index_count,
        base_vertex: mesh.vertex_offset as i32,
        ..draw
    }
}

fn with_lod(key: GeomKey, lod: u8) -> GeomKey {
    match key {
        GeomKey::Prim { hash, .. } => GeomKey::Prim { hash, lod },
        GeomKey::Mesh { id, .. } => GeomKey::Mesh { id, lod },
        GeomKey::Sculpt { hash, .. } => GeomKey::Sculpt { hash, lod },
        GeomKey::Flexible { id, hash, .. } => GeomKey::Flexible { id, hash, lod },
        _ => key,
    }
}

fn immutable_key(source: GeomKey) -> Option<GeomKey> {
    match source {
        GeomKey::Flexible { hash, lod, .. } => Some(GeomKey::Flexible {
            id: Uuid::nil(),
            hash,
            lod,
        }),
        GeomKey::SculptPlaceholder { .. } => None,
        key => Some(key),
    }
}

impl Template {
    #[allow(clippy::too_many_arguments)]
    fn push_face(
        &mut self,
        f: &FaceDraw,
        source_key: GeomKey,
        key: GeomKey,
        geom: &super::GpuGeom,
        material: DrawRecord,
        local: Mat4,
        maps: [Uuid; 4],
    ) -> Option<()> {
        if !local.is_finite() {
            return None;
        }
        let centre = local.transform_point3((geom.max + geom.min) * 0.5);
        let half = (geom.max - geom.min) * 0.5;
        let extent =
            local.x_axis.truncate().abs() * half.x + local.y_axis.truncate().abs() * half.y + local.z_axis.truncate().abs() * half.z;
        self.min = self.min.min(centre - extent);
        self.max = self.max.max(centre + extent);
        self.radius = self.radius.max(centre.length() + extent.length());
        // Never retain transient palette references, selection, loading
        // effects or object-picking identity from the real source.
        let material = preview_material(material);
        self.textures.extend(maps.into_iter().filter(|id| !id.is_nil()));
        let cmd = if key == source_key {
            f.cmd
        } else {
            let alloc = geom.faces.get(usize::from(f.te_index))?.as_ref()?;
            with_alloc(f.cmd, alloc)
        };
        self.faces.push(Face {
            geometry: key,
            draw: FaceDraw {
                cmd,
                glow: f.glow && !f.rez_glow,
                ..*f
            },
            material,
            local,
            maps,
            bounds: geom.pick_faces.get(f.te_index as usize).and_then(Option::as_ref).map_or(
                blend_order::FaceBounds {
                    center: (geom.min + geom.max) * 0.5,
                    half: (geom.max - geom.min) * 0.5,
                },
                |p| p.bounds,
            ),
        });
        Some(())
    }

    fn load_draw_lod(&mut self, scene: &mut Scene, lod: u8) {
        let level = usize::from(lod);
        if level >= self.lower.len()
            || self.lower[level].is_some()
            || self.shapes.is_empty()
            || self.checked_lod[level].is_some_and(|frame| scene.frame.wrapping_sub(frame) < 20)
        {
            return;
        }
        self.checked_lod[level] = Some(scene.frame);
        let mut ready = true;
        for (high, params) in &self.shapes {
            let key = with_lod(*high, lod);
            let arrived = scene.request_volume_geom(key, *params, super::MeshNeed { px: 64., own: false });
            if scene.geoms.contains_key(&key) && self.geometry.insert(key) {
                scene.geom_ref(key);
            }
            ready &= arrived || scene.geom_failed(&key);
        }
        if ready {
            self.lower[level] = Some(
                self.faces
                    .iter()
                    .map(|face| {
                        let key = with_lod(face.geometry, lod);
                        if key == face.geometry || scene.geom_failed(&key) {
                            return Some(face.draw.cmd);
                        }
                        let mesh = scene.geom_ready(&key)?;
                        let alloc = mesh.faces.get(usize::from(face.draw.te_index))?.as_ref()?;
                        Some(with_alloc(face.draw.cmd, alloc))
                    })
                    .collect(),
            );
        }
    }
}

impl Preview {
    fn eviction_candidate(&self, item: Uuid, in_pack: impl Fn(&Uuid) -> bool) -> Option<Uuid> {
        self.templates
            .iter()
            .filter(|(resident, _)| !self.wanted.contains(resident) || self.active == Some(item))
            .min_by_key(|(resident, t)| (self.wanted.contains(resident), in_pack(resident), t.last_use))
            .map(|(resident, _)| *resident)
    }
}

// A fixed-size ground ring marks the intended root without covering the asset footprint.
fn marker_mesh() -> (Vec<Vertex>, Vec<u16>) {
    const SEGMENTS: u16 = 24;
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for segment in 0..SEGMENTS {
        let (y, x) = (f32::from(segment) * std::f32::consts::TAU / f32::from(SEGMENTS)).sin_cos();
        for radius in [0.105, 0.135] {
            vertices.push(Vertex::new([x * radius, y * radius, 0.025], [0., 0., 1.], [0.; 2]));
        }
        let from = 2 * segment;
        let next = 2 * ((segment + 1) % SEGMENTS);
        indices.extend([from, from + 1, next + 1, from, next + 1, next]);
    }
    (vertices, indices)
}

// A returned source shows only its measured footprint while the real
// appearance streams. The fallback remains the small root marker.
fn marker_pose(entry: &PreviewInstance, bounds: Option<(Vec3, Vec3)>) -> Mat4 {
    let Some((min, max)) = bounds.filter(|_| !entry.review_marker) else {
        return Mat4::from_translation(entry.position);
    };
    let half = (max - min) * 0.5;
    let center = Vec3::new(min.x + half.x, min.y + half.y, min.z);
    Mat4::from_scale_rotation_translation(entry.scale, entry.rotation, entry.position)
        * Mat4::from_translation(center)
        * Mat4::from_scale(Vec3::new(half.x.max(0.01) / 0.135, half.y.max(0.01) / 0.135, 1.))
}

fn marker_radius(bounds: Option<(Vec3, Vec3)>) -> f32 {
    bounds.map_or(0.91, |(min, max)| min.abs().max(max.abs()).length() + 0.05)
}

// Appearance references are verified before capture. Cosmetic pixels stream
// independently, including the diffuse alpha that later refines foliage.
fn request_preview_maps(streamer: &mut super::textures::TextureStreamer, maps: &[Uuid; 4], repeats: f32) {
    let pixels = texture_importance::per_repeats(256., repeats);
    let base_ready = streamer.arrange_base_ready(&maps[0]);
    for (channel, id) in maps.iter().enumerate().filter(|(_, id)| !id.is_nil()) {
        if (channel == 0 && !base_ready) || !streamer.is_settled(id) {
            if channel == 0 {
                streamer.note_usage_boosted(id, pixels);
            } else {
                streamer.note_usage(id, pixels);
            }
        }
    }
}

fn put_record(renderer: &mut Renderer, slots: &mut Vec<u32>, used: &mut usize, record: DrawRecord) -> u32 {
    let slot = if let Some(&slot) = slots.get(*used) {
        renderer.records.set_if_changed(slot, record);
        slot
    } else {
        let slot = renderer.records.alloc(record);
        slots.push(slot);
        slot
    };
    *used += 1;
    slot
}

fn demand_region(world: &World) -> Option<(aurora_net::RegionHandle, Option<Uuid>)> {
    let handle = world.main_region?;
    let identity = world.regions.get(&handle)?.info.as_ref().map(|i| i.region_id);
    Some((handle, identity))
}

fn preview_material(mut source: DrawRecord) -> DrawRecord {
    source.set_anchor(None);
    source.flags[0] &= !(flags::HIGHLIGHT | flags::PORTAL_CLIP);
    source.flags[3] &= !flags::OBJECT_MASK_PICK;
    source.set_ignore_object_pick(true);
    source.set_world_blend_pick(false);
    source.rez = [0; 4];
    source
}

fn parcel_issue_tint(issue: crate::build::draft_parcels::DraftParcelIssue) -> ([f32; 3], f32) {
    use crate::build::draft_parcels::DraftParcelIssue;
    // Scene content colours, matching the amber pending and red review markers.
    match issue {
        DraftParcelIssue::Pending => ([0.88, 0.67, 0.27], 0.18),
        DraftParcelIssue::Warning => ([0.88, 0.67, 0.27], 0.38),
        DraftParcelIssue::Error => ([1., 0.24, 0.06], 0.58),
    }
}

fn release_template(scene: &mut Scene, template: Template) {
    for key in template.geometry {
        scene.geom_unref(key);
    }
    for id in template.textures {
        scene.textures.release(&id);
    }
}

impl Scene {
    pub(super) fn clear_arrange_preview(&mut self, renderer: &mut Renderer) {
        let p = std::mem::take(&mut self.arrange_preview);
        self.arrange_preview.template_revision = p.template_revision.wrapping_add(1);
        for (_, restore) in p.restores {
            restore.release(self);
        }
        for (_, sample) in p.templates {
            release_template(self, sample);
        }
        for slot in p.slots {
            renderer.records.free(slot);
        }
        if let Some(mesh) = p.marker {
            renderer.free_mesh(mesh);
        }
    }

    pub(crate) fn arrange_template_revision(&self) -> u64 {
        self.arrange_preview.template_revision
    }

    pub(crate) fn has_arrange_template(&self, item: Uuid) -> bool {
        self.arrange_preview.templates.contains_key(&item)
    }

    pub(crate) fn arrange_missing_preview_items(&self, world: &World) -> impl Iterator<Item = Uuid> + '_ {
        let p = &self.arrange_preview;
        let current = p.context == Some((world.agent_id, world.inventory.root)) && p.demand_region == demand_region(world);
        p.visible_missing.iter().copied().filter(move |_| current)
    }

    #[cfg(test)]
    pub(crate) fn load_test_arrange_instances(&mut self, world: &World, tool: &BuildTool) {
        let p = &mut self.arrange_preview;
        p.context = Some((world.agent_id, world.inventory.root));
        p.demand_region = demand_region(world);
        p.scratch.clear();
        tool.arrange_preview_instances(world, &mut p.scratch);
    }

    #[cfg(test)]
    pub(crate) fn mark_test_arrange_missing(&mut self, world: &World, item: Uuid) {
        self.arrange_preview.context = Some((world.agent_id, world.inventory.root));
        self.arrange_preview.demand_region = demand_region(world);
        self.arrange_preview.visible_missing.insert(item);
    }

    fn arrange_instances(&self, world: &World, include_pending: bool) -> impl Iterator<Item = &PreviewInstance> + '_ {
        let p = &self.arrange_preview;
        let valid = p.context == Some((world.agent_id, world.inventory.root))
            && p.demand_region == demand_region(world)
            && !world.rlva.has("showinv")
            && !world.rlva_drops_picks()
            && world.rlva.camera_texture().is_none();
        p.scratch
            .iter()
            .filter(move |e| valid && (e.saved_local || include_pending && e.entry_id.is_some()))
    }

    pub(crate) fn arrange_local_positions(&self, world: &World) -> impl Iterator<Item = Vec3> + '_ {
        self.arrange_instances(world, false).map(|e| e.position)
    }

    pub(crate) fn pick_arrange_local(&self, world: &World, ray: (Vec3, Vec3), far: f32) -> Option<(Uuid, f32)> {
        self.pick_arrange_entry(world, ray, far, false)
    }

    /// Pending local markers still obscure the world for context menus and sampling.
    pub(crate) fn pick_arrange_entry(&self, world: &World, ray: (Vec3, Vec3), far: f32, include_pending: bool) -> Option<(Uuid, f32)> {
        use super::picking::{planar_st, ray_box};
        use crate::media::pick::{FaceTris, ray_faces_filtered, te_transform};
        let mut best = None;
        let mut distance = far;
        for e in self.arrange_instances(world, include_pending) {
            let Some(id) = e.entry_id else { continue };
            let t = self
                .arrange_preview
                .templates
                .get(&e.item)
                .filter(|_| !e.review_marker && self.arrange_preview.wanted.contains(&e.item));
            let Some(template) = t else {
                // Use the same footprint as the drawn ring, including the root
                // offset of an asymmetric linkset. Its center remains selectable.
                let bounds = self.arrange_preview.cold_bounds.get(&e.item).copied().flatten();
                let inv = marker_pose(e, bounds).inverse();
                let (origin, direction) = (inv.transform_point3(ray.0), inv.transform_vector3(ray.1));
                if direction.z.abs() > 1e-6 {
                    let t = (0.025 - origin.z) / direction.z;
                    if t > 0.0 && t < distance && (origin + direction * t).truncate().length_squared() <= 0.135f32.powi(2) {
                        distance = t;
                        best = Some((id, t));
                    }
                }
                continue;
            };
            let pose = Mat4::from_scale_rotation_translation(e.scale, e.rotation, e.position);
            let inv = pose.inverse();
            if !ray_box(
                inv.transform_point3(ray.0),
                inv.transform_vector3(ray.1),
                template.min,
                template.max,
            )
            .is_some_and(|t| t <= distance)
            {
                continue;
            }
            for f in &template.faces {
                if f.draw.pass == Pass::Hidden {
                    continue;
                }
                let Some(geom) = self.geom_ready(&f.geometry) else { continue };
                let Some(face) = geom.pick_faces.get(usize::from(f.draw.te_index)).and_then(Option::as_ref) else {
                    continue;
                };
                let model = pose * f.local;
                let inv = model.inverse();
                let center = face.bounds.center;
                let half = face.bounds.half;
                if !ray_box(
                    inv.transform_point3(ray.0),
                    inv.transform_vector3(ray.1),
                    center - half,
                    center + half,
                )
                .is_some_and(|t| t <= distance)
                {
                    continue;
                }
                let triangles = FaceTris {
                    face: 0,
                    positions: &face.positions,
                    uvs: &face.uvs,
                    indices: &face.indices,
                };
                let hit = ray_faces_filtered(
                    std::iter::once(triangles),
                    model,
                    ray.0,
                    ray.1,
                    |_| f.draw.two_sided,
                    |hit| {
                        if hit.t >= distance {
                            return false;
                        }
                        if !matches!(f.draw.pass, Pass::Mask | Pass::MaskTwoSided | Pass::Blend) {
                            return true;
                        }
                        let Some(mask) = self.textures.pick_masks.get(&f.draw.tex_id) else {
                            return true;
                        };
                        let record = &f.material;
                        let [sx, sy, ox, oy] = record.uv_st;
                        let r = record.params[0];
                        let st = if record.flags[0] & flags::PLANAR != 0 {
                            let scale = Vec3::new(
                                model.x_axis.truncate().length(),
                                model.y_axis.truncate().length(),
                                model.z_axis.truncate().length(),
                            );
                            let pos = inv.transform_point3(ray.0 + ray.1 * hit.t) * scale;
                            planar_st(pos, model.transpose().transform_vector3(hit.normal).normalize_or_zero())
                        } else {
                            hit.uv
                        };
                        let uv = if record.flags[0] & flags::PBR != 0 {
                            let (s, c) = r.sin_cos();
                            let x = st.x * sx;
                            let y = (1.0 - st.y) * sy;
                            glam::Vec2::new(c * x + s * y + ox, 1.0 - (-s * x + c * y + oy))
                        } else {
                            te_transform(st, [sx, sy], [ox, oy], r)
                        };
                        mask.hits_exact(uv)
                    },
                );
                if let Some(hit) = hit {
                    distance = hit.t;
                    best = Some((id, distance));
                }
            }
        }
        best
    }

    pub(crate) fn box_arrange_local(
        &self,
        world: &World,
        cam: &crate::build::geom::Cam,
        rect: egui::Rect,
        surrounding: bool,
        reach: Option<f32>,
    ) -> Vec<Uuid> {
        use crate::build::geom::{RectCover, verts_in_rect};
        self.arrange_instances(world, false)
            .filter_map(|e| {
                let id = e.entry_id?;
                if reach.is_some_and(|max| e.position.distance(world.agent.position) > max) {
                    return None;
                }
                let template = self
                    .arrange_preview
                    .templates
                    .get(&e.item)
                    .filter(|_| !e.review_marker && self.arrange_preview.wanted.contains(&e.item));
                let Some(t) = template else {
                    let center = e.position + Vec3::Z * 0.025;
                    return verts_in_rect(
                        (0..24).map(|i| {
                            let (y, x) = (i as f32 * std::f32::consts::TAU / 24.).sin_cos();
                            cam.in_rect(center + Vec3::new(x, y, 0.) * 0.135, rect)
                        }),
                        surrounding,
                    )
                    .then_some(id);
                };
                let pose = Mat4::from_scale_rotation_translation(e.scale, e.rotation, e.position);
                let hit = match cam.box_in_rect(pose, t.min, t.max, rect) {
                    RectCover::Inside => true,
                    RectCover::Outside => false,
                    RectCover::Across => {
                        let mut faces = t
                            .faces
                            .iter()
                            .filter(|f| f.draw.pass != Pass::Hidden)
                            .filter_map(|f| {
                                let geom = self.geom_ready(&f.geometry)?;
                                let face = geom.pick_faces.get(usize::from(f.draw.te_index))?.as_ref()?;
                                if face.positions.is_empty() {
                                    return None;
                                }
                                let model = pose * f.local;
                                Some(verts_in_rect(
                                    face.positions
                                        .iter()
                                        .map(|v| cam.in_rect(model.transform_point3(Vec3::from(*v)), rect)),
                                    surrounding,
                                ))
                            })
                            .peekable();
                        faces.peek().is_some() && verts_in_rect(faces, surrounding)
                    }
                };
                hit.then_some(id)
            })
            .collect()
    }

    pub(crate) fn arrange_capture_progress(&self, item: Uuid) -> usize {
        self.arrange_preview.progress.get(&item).copied().unwrap_or_default()
    }

    pub(crate) fn arrange_static_flex(&self, item: Uuid) -> bool {
        self.arrange_preview.templates.get(&item).is_some_and(|t| t.static_flex)
    }

    pub(crate) fn arrange_pack_has_room(&self, sources: &crate::build::object_placer_source::PlacerSources) -> bool {
        let preview = &self.arrange_preview;
        preview.templates.len() < MAX_SAMPLES
            || preview
                .templates
                .keys()
                .any(|id| !preview.wanted.contains(id) && !sources.pack_contains_original(id))
    }

    pub(crate) fn arrange_can_sample(&self, item: Uuid) -> bool {
        let p = &self.arrange_preview;
        !p.templates.contains_key(&item) && (!p.cache_full_in_view || p.active == Some(item))
    }

    // A request keyed as LOD 3 can legitimately return a lower authored block
    // for ordinary world display. Cache readiness additionally checks the header.
    fn arrange_high_mesh_lod(&self, id: &Uuid) -> Option<bool> {
        self.meshes.meta(id).map(|meta| meta.lod_bytes[3] > 0)
    }

    pub(crate) fn arrange_sample_problem(&self, world: &World, root: Uuid) -> Option<&'static str> {
        let index = world.objects.index_of_uuid(&root)?;
        for member in crate::build::family(world, index) {
            if self.gpu.get(member).is_some_and(|g| g.rigged) {
                return Some(aurora_i18n::tr!("arrange-cache-rigged"));
            }
            if let Some(sculpt) = world.objects.get(member)?.visual_volume().sculpt.filter(|s| s.is_mesh())
                && self.arrange_high_mesh_lod(&sculpt.texture) == Some(false)
            {
                return Some(aurora_i18n::tr!("arrange-cache-missing-high"));
            }
        }
        None
    }

    #[cfg(test)]
    pub(crate) fn install_test_arrange_template(&mut self, item: Uuid) {
        self.arrange_preview.templates.insert(item, Template::default());
        self.arrange_preview.template_revision = self.arrange_preview.template_revision.wrapping_add(1);
    }

    /// Original shape bounds used to land a warmed linkset even when the
    /// original is no longer in the scene. Positions in this box are metres
    /// relative to the root, before applying the preview's scale and turn.
    pub(crate) fn arrange_template_pose(&self, world: &World, item: Uuid) -> Option<(Quat, Vec3, Vec3, Vec3, bool)> {
        let p = &self.arrange_preview;
        if p.context != Some((world.agent_id, world.inventory.root))
            || p.revision != Some(world.inventory.items.revision())
            || world.rlva.has("showinv")
            || placer_cargo(world, item)?.id != item
        {
            return None;
        }
        let t = p.templates.get(&item)?;
        let (size, turn) = t.authored?;
        Some((turn, size, t.min, t.max, t.native_plant))
    }

    /// The lower band of the rendered mesh approximates the part touching the
    /// ground. Inspect it once per template; canopy and eaves do not widen it.
    /// Measuring in the authored world orientation also handles sideways roots.
    pub(crate) fn arrange_base_bounds(&self, world: &World, item: Uuid) -> Option<(Vec3, Vec3)> {
        let (authored, ..) = self.arrange_template_pose(world, item)?;
        let t = self.arrange_preview.templates.get(&item)?;
        *t.base.get_or_init(|| {
            let vertices = || {
                t.faces
                    .iter()
                    .filter_map(|face| {
                        let super::GeomState::Ready(geometry) = &self.geoms.get(&face.geometry)?.state else {
                            return None;
                        };
                        let pick = geometry.pick_faces.get(usize::from(face.draw.te_index))?.as_ref()?;
                        let pose = Mat4::from_quat(authored) * face.local;
                        Some(pick.positions.iter().map(move |p| pose.transform_point3(Vec3::from(*p))))
                    })
                    .flatten()
            };
            let (mut low, mut high) = (f32::INFINITY, f32::NEG_INFINITY);
            for p in vertices() {
                low = low.min(p.z);
                high = high.max(p.z);
            }
            let band = ((high - low) * 0.06).clamp(0.015, 0.20);
            let mut min = Vec3::splat(f32::INFINITY);
            let mut max = Vec3::splat(f32::NEG_INFINITY);
            for p in vertices().filter(|p| p.z <= low + band) {
                min = min.min(p);
                max = max.max(p);
            }
            (min.is_finite() && max.is_finite()).then_some((min, max))
        })
    }

    fn arrange_material_pending(&self, object: &crate::world::objects::Object, gpu: &super::ObjGpu) -> Option<&'static str> {
        // An absent TextureEntry uses a default face when drawing a partially
        // received prim. An intentionally blank face has an actual TextureEntry.
        // Built-in plants take their appearance directly from their species.
        if object.pcode == aurora_prim::params::LL_PCODE_VOLUME && object.te.as_ref().is_none_or(|te| te.faces.is_empty()) {
            return Some("simulator texture entry");
        }
        if self
            .mat_changes
            .stale(&gpu.material_ids, gpu.mat_generation, self.materials.generation)
        {
            return Some("rebuilt material faces");
        }
        if gpu
            .material_ids
            .iter()
            .any(|id| !id.is_nil() && !self.materials.is_loaded(id) && self.legacy_mats.peek(id).is_none())
        {
            return Some("material assets");
        }
        None
    }

    fn capture_arrange_template(
        &mut self,
        renderer: &mut Renderer,
        world: &World,
        tool: &BuildTool,
        item: Uuid,
        membership: &mut HashMap<Uuid, (Uuid, Vec<Uuid>, Instant)>,
        progress: &mut HashMap<Uuid, usize>,
        stage: &mut &'static str,
    ) -> Option<Template> {
        *stage = "source identity or object properties";
        // LLViewerInventoryItem::getPermissionMask and the ordinary inventory
        // drag path. A visual sample additionally requires a positively owned,
        // copyable world linkset. No name, relative position or local-ID match.
        let (source, authored) = tool.arrange_visual_source(world, item)?;
        let index = world.objects.index_of_uuid(&source)?;
        let root = world.objects.get(index)?;
        let props = tool.props.get(&source).filter(|p| p.full);
        if root.parent_id != 0
            || root.is_avatar()
            || (!root.owner_id.is_nil() && root.owner_id != world.agent_id)
            || props.is_some_and(|p| p.owner_id != world.agent_id || (!p.item_id.is_nil() && p.item_id != item))
            || !(root.owner_id == world.agent_id || props.is_some_and(|p| p.owner_id == world.agent_id))
        {
            return None;
        }
        *stage = "linkset metadata";
        let family = crate::build::family(world, index);
        let mut members: Vec<_> = family.iter().filter_map(|i| world.objects.get(*i).map(|o| o.full_id)).collect();
        members.sort_unstable();
        if members.len() != family.len() || members.first().is_none_or(Uuid::is_nil) {
            return None;
        }
        let now = Instant::now();
        if !membership
            .get(&item)
            .is_some_and(|(root, previous, _)| *root == source && previous == &members)
        {
            membership.insert(item, (source, members, now));
        }
        let membership_ready = now.duration_since(membership[&item].2) >= LINKSET_QUIET;
        // The elevated sampling site can be off camera. Promote
        // each already-requested mesh in the ordinary scene download queue;
        // waiting for an earlier link's geometry must not starve later links.
        let mut ready_parts = family.len();
        let mut material_pending = None;
        for idx in &family {
            let object = world.objects.get(*idx)?;
            let Some(gpu) = self.gpu.get(*idx) else { continue };
            if object.update_flags & permissions::OBJECT_COPY == 0
                || gpu.rigged
                || gpu.is_avatar
                || gpu.hud
                || gpu.parcel_hidden
                || gpu.rlva_hidden
                || gpu.rlva_silhouette
                || gpu.hidden
                || gpu.unseen
            {
                return None;
            }
            let high = Self::object_geom_key(object, 3);
            let high_built = gpu.geometry_built() && gpu.geom == high;
            ready_parts += usize::from(high_built);
            // A slow mesh on an earlier link must not postpone the texture
            // requests of a later link whose faces already exist.
            if let Some(reason) = self.arrange_material_pending(object, gpu) {
                material_pending.get_or_insert(reason);
            } else {
                for face in gpu
                    .faces
                    .iter()
                    .filter(|face| face.pass != Pass::Hidden && !face.fully_transparent() && !face.water_exclusion())
                {
                    let maps = [face.tex_id, face.aux_tex[0], face.aux_tex[1], face.aux_tex[2]];
                    request_preview_maps(&mut self.textures, &maps, face.repeats);
                    ready_parts += 1;
                }
            }
            // Queue the real high-detail shape for every eligible link during
            // the first pass. An offscreen sample can still be drawn at a low
            // LOD while the normal scene sync catches up with arrange_detail.
            if object.pcode == aurora_prim::params::LL_PCODE_VOLUME
                && let Some(key) = high
            {
                if !high_built {
                    self.request_geom(key, object, super::MeshNeed { px: 512., own: false });
                }
                if let Some(rest) = immutable_key(key).filter(|rest| *rest != key) {
                    self.request_geom(rest, object, super::MeshNeed { px: 512., own: false });
                }
            }
        }
        progress.insert(item, ready_parts);
        if let Some(reason) = material_pending {
            *stage = reason;
            return None;
        }
        if !membership_ready {
            *stage = "linkset stability";
            return None;
        }
        let (pos, rot, false) = self.xf_cache.get(index).or_else(|| Self::object_transform(world, index, now, 0))? else {
            return None;
        };
        let root_scale = self
            .placement
            .scale(index, root.full_id)
            .unwrap_or_else(|| root.visual_scale_at(now));
        let ratio = authored.map_or(root_scale, |(size, _)| size) / root_scale;
        if !ratio.is_finite() || ratio.min_element() <= 0.0 {
            return None;
        }
        let to_local = Mat4::from_scale(ratio) * Mat4::from_rotation_translation(rot, pos).inverse();
        let mut sample = Template {
            faces: Vec::new(),
            geometry: HashSet::new(),
            textures: HashSet::new(),
            radius: 0.,
            last_use: self.frame,
            texture_generation: self.textures.generation,
            min: Vec3::splat(f32::INFINITY),
            max: Vec3::splat(f32::NEG_INFINITY),
            authored,
            static_flex: false,
            persistable: tool.arrange_persistable_sample(item, source),
            base: Default::default(),
            appearance_signature: Default::default(),
            shapes: Default::default(),
            lower: Default::default(),
            checked_lod: Default::default(),
            native_plant: matches!(
                root.pcode,
                aurora_prim::params::LL_PCODE_LEGACY_TREE | aurora_prim::params::LL_PCODE_LEGACY_GRASS
            ),
        };
        for idx in family {
            let object = world.objects.get(idx)?;
            let gpu = self.gpu.get(idx)?;
            sample.persistable &= object.render.local_volume.is_none()
                && object.render.local_scale.is_none()
                && object.render.local_fit.is_none()
                && object.render.local_appearance.is_empty()
                && object.render.blinn_phong_faces == 0
                && object.media_url.is_empty();
            *stage = "high LOD mesh or geometry";
            let source_key = gpu.geom?;
            if let GeomKey::Mesh { id, .. } = source_key
                && self.arrange_high_mesh_lod(&id) != Some(true)
            {
                return None;
            }
            if object.pcode == aurora_prim::params::LL_PCODE_VOLUME && Self::object_geom_key(object, 3)? != source_key {
                return None;
            }
            // A moving flexi overwrites its live vertex allocation every frame.
            // The same flexible mesher with an unbound (nil) owner key creates
            // immutable rest-pose geometry; no live simulation writes to it.
            let key = immutable_key(source_key)?;
            sample.static_flex |= key != source_key;
            if key != source_key && !self.request_geom(key, object, super::MeshNeed { px: 512., own: false }) {
                return None;
            }
            let gpu = self.gpu.get(idx)?;
            let geom = self.geom_ready(&key)?;
            // A newly streamed mesh can temporarily be drawn using stale geometry
            // from the previous shape/LOD while the wanted one is being fetched.
            if !gpu.geometry_built() || gpu.built_faces == 0 || object.shape_dirty || object.render.needs_records || object.material_dirty {
                return None;
            }
            if object.pcode == aurora_prim::params::LL_PCODE_VOLUME {
                sample.shapes.insert(key, object.volume);
            }
            sample.geometry.insert(key);
            for f in &gpu.faces {
                if f.pass == Pass::Hidden || f.fully_transparent() || f.water_exclusion() {
                    continue;
                }
                // Media surfaces belong to the current scene and have no ordinary disk asset.
                if sample.persistable {
                    let te = object.visual_texture_face(usize::from(f.te_index));
                    sample.persistable = !te.has_media() && world.media.face_texture(&object.full_id, f.te_index, &te.texture).is_none();
                }
                let maps = [f.tex_id, f.aux_tex[0], f.aux_tex[1], f.aux_tex[2]];
                if sample.faces.len() == MAX_TEMPLATE_FACES {
                    return None;
                }
                *stage = "draw records and face assembly";
                let mut material = *renderer.records.get(f.record)?;
                for (channel, id) in maps.iter().enumerate().filter(|(_, id)| !id.is_nil()) {
                    material.tex[channel] = self.textures.arrange_map_slot(id, channel);
                }
                let mut model = Mat4::from_cols_array_2d(&material.model);
                if let Some(anchor) = material.anchor() {
                    model = Mat4::from_cols_array_2d(self.palettes.get(anchor as usize)?) * model;
                }
                sample.push_face(f, source_key, key, &geom, material, to_local * model, maps)?;
            }
        }
        if sample.faces.is_empty() {
            *stage = "renderable faces";
            return None;
        }
        // These are ordinary scene-cache references; no private asset files.
        // Pin only after validating every member, so a partial load holds nothing.
        for key in &sample.geometry {
            self.geom_ref(*key);
        }
        for id in &sample.textures {
            self.textures.acquire(renderer, *id, TexSource::Asset);
        }
        Some(sample)
    }

    pub(crate) fn draw_arrange_preview(
        &mut self,
        renderer: &mut Renderer,
        world: &mut World,
        tool: &mut BuildTool,
        view: &CullView,
        visible: bool,
        highlights: bool,
    ) {
        let context = (world.agent_id, world.inventory.root);
        if self.arrange_preview.context.is_some_and(|k| k != context) {
            self.clear_arrange_preview(renderer);
        }
        self.arrange_preview.context = Some(context);
        self.resolve_arrange_sample(renderer, world, tool);
        if !tool.has_arrange_preview()
            && self.arrange_detail.is_empty()
            && self.arrange_preview.restores.is_empty()
            && tool.arrange_restoring_items().next().is_none()
            && self.arrange_preview.slots.is_empty()
            && self.arrange_preview.wanted.is_empty()
            && (self.arrange_preview.templates.is_empty() || self.arrange_preview.revision == Some(world.inventory.items.revision()))
        {
            return;
        }
        let mut p = std::mem::take(&mut self.arrange_preview);
        p.scratch.clear();
        p.cold_bounds.clear();
        p.wanted.clear();
        p.visible_missing.clear();
        p.demand_region = demand_region(world);
        p.active = None;
        let allowed = !world.rlva.has("showinv") && !world.rlva_drops_picks() && world.rlva.camera_texture().is_none();
        if visible && allowed {
            tool.arrange_preview_instances(world, &mut p.scratch);
            // Offscreen and over-budget saved drafts remain in the journal.
            // They must not fill the hot cache or request real samples.
            let mut planned_faces = 0;
            p.scratch.retain(|entry| {
                if !entry.position.is_finite()
                    || !entry.rotation.is_normalized()
                    || !entry.scale.is_finite()
                    || entry.scale.min_element() <= 0.
                    || !world.rlva_can_place_at(entry.position)
                {
                    return false;
                }
                let t = p.templates.get(&entry.item).filter(|_| !entry.review_marker);
                let radius = t.map_or_else(
                    || {
                        marker_radius(
                            *p.cold_bounds
                                .entry(entry.item)
                                .or_insert_with(|| tool.historical_arrange_bounds(world, entry.item)),
                        )
                    },
                    |s| s.radius,
                ) * entry.scale.max_element();
                let count = t.map_or(1, |s| s.faces.len());
                if view.eye.distance_squared(entry.position) > (self.draw_distance + radius).powi(2)
                    || !view.sphere_visible(entry.position, radius)
                    || planned_faces + count > MAX_VISIBLE_FACES
                {
                    return false;
                }
                planned_faces += count;
                if !entry.review_marker {
                    p.wanted.insert(entry.item);
                }
                true
            });
            p.wanted.extend(tool.arrange_visual_seed());
            p.wanted.extend(tool.preparing_items());
            if tool.open && tool.tool == Tool::ObjectPlacer && tool.local_mode {
                let sources = &tool.object_placer.sources;
                p.active = sources.current_item(world);
                p.wanted.extend(p.active);
                p.wanted
                    .extend(tool.arrange_restoring_items().filter(|id| sources.pack_contains_original(id)));
            }
        }
        let items = &world.inventory.items;
        let revision = items.revision();
        if let Some(old) = p
            .revision
            .replace(revision)
            .filter(|old| *old != revision && !p.templates.is_empty())
        {
            // An object item can hide its asset UUID. Forget an appearance on
            // any write to its row; an unjournalled bulk update invalidates all.
            if let Some(changed) = items.changed_since(old) {
                for item in changed {
                    if let Some(t) = p.templates.remove(&item) {
                        p.template_revision = p.template_revision.wrapping_add(1);
                        release_template(self, t);
                    }
                }
            } else {
                p.template_revision = p.template_revision.wrapping_add(1);
                for (_, t) in p.templates.drain() {
                    release_template(self, t);
                }
            }
        }
        p.wanted.retain(|id| placer_cargo(world, *id).is_some_and(|row| row.id == *id));
        tool.arrange_retain_restores(&p.wanted);
        for (_, restore) in p.restores.extract_if(|id, _| !p.wanted.contains(id)) {
            restore.release(self);
        }
        p.retry.retain(|id, _| p.wanted.contains(id));
        p.membership.retain(|id, _| p.wanted.contains(id));
        p.progress.retain(|id, _| p.wanted.contains(id));
        let now = Instant::now();
        p.capture_traces.retain(|id, trace| {
            let active = tool.preparing_items().any(|item| item == *id);
            if !active {
                log::debug!("Scene Builder cache capture {id}: ended before ready after {} ms; last requirement {} for {} ms, {} attempts, {} us local work",
                    now.saturating_duration_since(trace.started).as_millis(), trace.stage,
                    now.saturating_duration_since(trace.stage_since).as_millis(), trace.attempts, trace.cpu.as_micros());
            }
            active
        });
        let mut attempted = 0;
        // Service the confirmed live sample before a large restored draft's
        // cold entries so they cannot starve its paced capture attempts.
        // Passive world references stream alongside the temporary roots. Keep room
        // for both sets, the publication seed and the pointer.
        let mut priority = [None; 2 * crate::build::object_placer::MAX_CACHE_SAMPLES + 2];
        for id in tool
            .preparing_items()
            .chain(tool.arrange_visual_seed())
            .chain(p.active)
            .chain(tool.arrange_restoring_items())
        {
            if p.wanted.contains(&id)
                && !priority.contains(&Some(id))
                && let Some(slot) = priority.iter_mut().find(|slot| slot.is_none())
            {
                *slot = Some(id);
            }
        }
        for id in priority
            .iter()
            .flatten()
            .chain(p.wanted.iter().filter(|id| !priority.contains(&Some(**id))))
        {
            if let Some(sample) = p.templates.get_mut(id) {
                sample.last_use = self.frame;
                // The streamer may reassign a texture slot, particularly for
                // local media. Resolve each used template once per frame.
                for face in &mut sample.faces {
                    for (index, map) in face.maps.iter().enumerate().filter(|(_, id)| !id.is_nil()) {
                        face.material.tex[index] = self.textures.arrange_map_slot(map, index);
                    }
                    let old_slot = face.draw.base_slot;
                    face.draw.base_slot = face.material.tex[0];
                    // A finer mip or a reassigned slot can change a legacy
                    // leaf's cutout/blend classification after the sample is gone.
                    if sample.texture_generation == self.textures.generation && old_slot == face.draw.base_slot {
                        continue;
                    }
                    let (pass, _) = super::face_mode(&face.draw, &self.textures.alpha_by_slot, &self.textures.alpha_channel_by_slot, true);
                    if face.draw.pass != pass {
                        face.draw.pass = pass;
                        face.material.flags[0] = (face.material.flags[0] & !(flags::ALPHA_BLEND | flags::ALPHA_MASK)) | pass.record_flags();
                        if let Some(rank) = super::face_layer_rank(&face.draw, true) {
                            face.material.set_layer_rank(rank);
                        }
                    }
                }
                sample.texture_generation = self.textures.generation;
                continue;
            }
            if attempted >= 4 || p.retry.get(id).is_some_and(|next| *next > now) {
                continue;
            }
            p.retry.insert(*id, now + SAMPLE_INTERVAL);
            attempted += 1;
            let victim = if p.templates.len() >= MAX_SAMPLES {
                let Some(resident) = p.eviction_candidate(*id, |resident| tool.object_placer.sources.pack_contains_original(resident))
                else {
                    continue;
                };
                Some(resident)
            } else {
                None
            };
            let trace = (log::log_enabled!(log::Level::Debug) && tool.preparing_items().any(|item| item == *id)).then(Instant::now);
            let mut stage = "capture";
            let recipe = tool.arrange_restore_recipe(world, *id);
            if let Some(previous) = p.restores.get(id)
                && !recipe.as_ref().is_some_and(|current| previous.matches(current))
                && let Some(stale) = p.restores.remove(id)
            {
                stale.release(self);
            }
            let template = if let Some(recipe) = recipe {
                let restore = p.restores.entry(*id).or_insert_with(|| recipe::Restore::new(recipe));
                match restore.advance(self, renderer, *id) {
                    recipe::Status::Pending => continue,
                    recipe::Status::Failed => {
                        if let Some(failed) = p.restores.remove(id) {
                            failed.release(self);
                        }
                        tool.arrange_reject_recipe(world, *id);
                        continue;
                    }
                    recipe::Status::Ready(template) => {
                        // Successful reconstruction transferred all pins to the template.
                        p.restores.remove(id);
                        tool.arrange_finished_restore(*id);
                        Some(*template)
                    }
                }
            } else if tool.arrange_restoring_items().any(|restoring| restoring == *id) {
                continue;
            } else {
                let sample = self.capture_arrange_template(renderer, world, tool, *id, &mut p.membership, &mut p.progress, &mut stage);
                if let Some(recipe) = sample.as_ref().and_then(|t| recipe::PreviewRecipe::capture(t, self)) {
                    tool.arrange_store_recipe(world, *id, recipe);
                }
                sample
            };
            if let Some(at) = trace {
                p.capture_traces
                    .entry(*id)
                    .or_insert(CaptureTrace {
                        started: at,
                        stage,
                        stage_since: at,
                        attempts: 0,
                        cpu: Duration::ZERO,
                    })
                    .observe(*id, at, if template.is_some() { "ready" } else { stage }, at.elapsed());
            }
            if let Some(t) = template {
                p.capture_traces.remove(id);
                // An unavailable cold asset must never evict a working sample.
                if let Some(old) = victim.and_then(|key| p.templates.remove(&key)) {
                    release_template(self, old);
                }
                p.membership.remove(id);
                p.progress.remove(id);
                p.templates.insert(*id, t);
                p.template_revision = p.template_revision.wrapping_add(1);
            }
        }
        // Track full UUIDs, never recycled local IDs. Promote all members
        // together and restore ordinary scene LOD immediately after capture.
        if attempted > 0 || !self.arrange_detail.is_empty() && p.membership.is_empty() || !visible || !allowed {
            let detail: HashSet<_> = p.membership.values().flat_map(|(_, ids, _)| ids.iter().copied()).collect();
            for id in self.arrange_detail.symmetric_difference(&detail) {
                if let Some(i) = world.objects.index_of_uuid(id)
                    && let Some(o) = world.objects.get_mut_untracked(i)
                {
                    o.render.needs_records = true;
                    self.sets.dirty.insert(i);
                }
            }
            self.arrange_detail = detail;
        }
        let mut used = 0;
        let forward = view
            .forward
            .try_normalize()
            .unwrap_or_else(|| view.planes[4].truncate().normalize_or_zero());
        // Match the world's paced screen-space texture sizing. The original
        // object no longer keeps its atlas sharp once it has been taken away.
        let usage_phase = self.frame as usize % 30;
        for (index, entry) in p.scratch.iter().enumerate() {
            // The journal can be restored before the inventory arrives. Its
            // neutral marker contains no visual information about the asset.
            let template = (!entry.review_marker && p.wanted.contains(&entry.item))
                .then(|| p.templates.get_mut(&entry.item))
                .flatten();
            let bounds = p.cold_bounds.get(&entry.item).copied().flatten();
            let radius = template.as_ref().map_or_else(|| marker_radius(bounds), |s| s.radius) * entry.scale.max_element();
            if used + template.as_ref().map_or(1, |s| s.faces.len()) > MAX_VISIBLE_FACES {
                continue;
            }
            let outline = highlights && entry.entry_id.is_some_and(|id| tool.arrange_local_highlighted(id));
            let issue = entry.entry_id.and_then(|id| tool.draft_parcel_issue(id)).map(parcel_issue_tint);
            let pose = Mat4::from_scale_rotation_translation(entry.scale, entry.rotation, entry.position);
            if let Some(t) = template {
                let lod = super::lod_for(radius, entry.position.distance(view.eye), self.lod_factor, self.fov_y);
                t.load_draw_lod(self, lod);
                let lower = t.lower.get(usize::from(lod)).and_then(Option::as_ref);
                let size = (index % 30 == usage_phase).then(|| texture_importance::texture_pixels(view, entry.position, radius, true));
                for (face_index, face) in t.faces.iter().enumerate() {
                    let Some(geometry) = lower.map_or(Some(face.draw.cmd), |draws| draws[face_index]) else {
                        continue;
                    };
                    if let Some(px) = size {
                        let px = texture_importance::per_repeats(px, face.draw.repeats);
                        for map in face.maps.iter().filter(|id| !id.is_nil()) {
                            self.textures.note_usage(map, px);
                        }
                    }
                    let mut record = DrawRecord {
                        model: (pose * face.local).to_cols_array_2d(),
                        ..face.material
                    };
                    if let Some((color, strength)) = issue {
                        for (channel, tint) in color.into_iter().enumerate() {
                            record.base_color[channel] = record.base_color[channel] * (1. - strength) + tint * strength;
                            record.emissive[channel] += tint * strength * 0.15;
                        }
                    }
                    let slot = put_record(renderer, &mut p.slots, &mut used, record);
                    let cmd = DrawCmd { record: slot, ..geometry }.with_bounds(entry.position, radius);
                    match face.draw.pass {
                        Pass::Opaque => self.lists.opaque.push(cmd),
                        Pass::OpaqueTwoSided => self.lists.opaque_two_sided.push(cmd),
                        Pass::Mask => self.lists.mask.push(cmd),
                        Pass::MaskTwoSided => self.lists.mask_two_sided.push(cmd),
                        Pass::Blend => {
                            let distance = if blend_order::face_sort_enabled() {
                                blend_order::FaceDepth::new(pose * face.local, view.eye, forward).of(face.bounds)
                            } else {
                                view.eye.distance(entry.position)
                            };
                            p.blend.push((distance, cmd, face.draw.two_sided, face.draw.glow));
                        }
                        Pass::Hidden => continue,
                    }
                    if outline {
                        self.lists.select_faces.push(cmd);
                    }
                    if face.draw.glow && face.draw.pass != Pass::Blend {
                        self.lists.glow.push(cmd);
                    }
                    self.lists.shadow_casters.push(ShadowCaster {
                        cmd,
                        center: entry.position,
                        radius,
                        alpha: !matches!(face.draw.pass, Pass::Opaque | Pass::OpaqueTwoSided),
                    });
                }
            } else {
                if !entry.review_marker && p.wanted.contains(&entry.item) {
                    p.visible_missing.insert(entry.item);
                }
                if p.marker.is_none() {
                    let (vertices, indices) = marker_mesh();
                    p.marker = renderer.upload_mesh(&vertices, &indices);
                }
                if let Some(mesh) = p.marker {
                    let mut material = DrawRecord {
                        model: marker_pose(entry, bounds).to_cols_array_2d(),
                        base_color: if entry.review_marker {
                            [1., 0.24, 0.06, 1.]
                        } else if let Some((color, _)) = issue {
                            [color[0], color[1], color[2], 1.]
                        } else {
                            [0.88, 0.67, 0.27, 1.]
                        },
                        ..Default::default()
                    };
                    material.set_ignore_object_pick(true);
                    let record = put_record(renderer, &mut p.slots, &mut used, material);
                    let cmd = DrawCmd {
                        index_count: mesh.index_count,
                        first_index: mesh.index_offset,
                        base_vertex: mesh.vertex_offset as i32,
                        record,
                        bounds: entry.position.extend(radius).to_array(),
                    };
                    self.lists.creation_preview.push(cmd);
                    if outline {
                        self.lists.select_faces.push(cmd);
                    }
                }
            }
        }
        if !p.blend.is_empty() {
            append_blended(&mut self.lists, &self.blend_tmp, &mut p.blend);
        }
        for slot in p.slots.drain(used..) {
            renderer.records.free(slot);
        }
        p.cache_full_in_view = p.templates.len() >= MAX_SAMPLES && p.templates.keys().all(|id| p.wanted.contains(id));
        self.arrange_preview = p;
    }
}

/// Keep the world's rigged prefix and its per-run metadata untouched. Merge
/// the local faces with the already sorted world faces using the same depth.
/// A fern behind a glass wall consequently draws before the glass in Layers.
fn append_blended(lists: &mut DrawLists, world: &[blend_order::BlendEntry], local: &mut Vec<(f32, DrawCmd, bool, bool)>) {
    let nearest = lists.blend_depth_mode == aurora_render::RiggedBlendDepth::Exact;
    local.sort_by(|a, b| if nearest { a.0.total_cmp(&b.0) } else { b.0.total_cmp(&a.0) });
    let prefix = lists.blend_depth.min(world.len());
    lists.blend.truncate(prefix);
    lists.blend_double_sided.truncate(prefix);
    lists.blend_glow.truncate(prefix);
    let mut extra = local.drain(..).peekable();
    for w in &world[prefix..] {
        while extra
            .peek()
            .is_some_and(|(z, ..)| if nearest { *z < w.distance } else { *z > w.distance })
        {
            let (_, cmd, sided, glow) = extra.next().unwrap();
            lists.blend.push(cmd);
            lists.blend_double_sided.push(sided);
            lists.blend_glow.push(glow);
        }
        lists.blend.push(w.cmd);
        lists.blend_double_sided.push(w.double_sided);
        lists.blend_glow.push(w.glow);
    }
    for (_, cmd, sided, glow) in extra {
        lists.blend.push(cmd);
        lists.blend_double_sided.push(sided);
        lists.blend_glow.push(glow);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arrange_selection_picks_rendered_faces_and_rejects_gaps_between_linked_parts() {
        let (world, mut scene, object, _) = crate::scene::picking::tests::scene_with_two_objects();
        let gpu = scene.gpu.get(object).unwrap();
        let geometry = gpu.geom.unwrap();
        let draw = gpu.faces[0];
        let item = Uuid::new_v4();
        let id = Uuid::new_v4();
        let mut template = Template {
            min: Vec3::new(-0.5, -2.5, -0.5),
            max: Vec3::new(0.5, 2.5, 0.5),
            ..Default::default()
        };
        let ready = scene.geom_ready(&geometry).unwrap();
        for y in [-2.0, 2.0] {
            template.faces.push(Face {
                geometry,
                draw,
                material: DrawRecord::default(),
                local: Mat4::from_translation(Vec3::Y * y),
                maps: [Uuid::nil(); 4],
                bounds: ready.pick_faces[0].as_ref().unwrap().bounds,
            });
        }
        let p = &mut scene.arrange_preview;
        p.context = Some((world.agent_id, world.inventory.root));
        p.demand_region = demand_region(&world);
        p.templates.insert(item, template);
        p.wanted.insert(item);
        let position = Vec3::new(4., 5., 50.);
        p.scratch.push(PreviewInstance {
            entry_id: Some(id),
            saved_local: true,
            review_marker: false,
            item,
            position,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        });
        let origin = position - Vec3::X * 5.;
        let pick = |y, far| scene.pick_arrange_local(&world, (origin + Vec3::Y * y, Vec3::X), far).map(|v| v.0);
        assert_eq!(pick(0., 10.), None, "cursor in empty linkset interior");
        assert_eq!(pick(2., 10.), Some(id));
        assert_eq!(pick(-2., 10.), Some(id));
        assert_eq!(pick(2., 4.), None, "nearer world surface occludes this draft");
    }

    #[test]
    fn arrange_mixed_mesh_prim_and_flexi_capture_keep_offsets_and_immutable_draw_ranges() {
        let (_, scene, member, _) = crate::scene::picking::tests::scene_with_two_objects();
        let gpu = &scene.gpu[member];
        let geom = scene.geom_ready(&gpu.geom.unwrap()).unwrap();
        let mesh = GeomKey::Mesh {
            id: Uuid::from_u128(10),
            lod: 3,
        };
        let prim = GeomKey::Prim { hash: 11, lod: 3 };
        let flex = GeomKey::Flexible {
            id: Uuid::from_u128(12),
            hash: 12,
            lod: 3,
        };
        let root = Mat4::from_rotation_translation(Quat::from_rotation_z(0.7), Vec3::new(70., 14., 800.));
        for pair in [[mesh, prim], [prim, mesh]] {
            let mut template = Template {
                min: Vec3::splat(f32::INFINITY),
                max: Vec3::splat(f32::NEG_INFINITY),
                ..Default::default()
            };
            for (i, key) in [pair[0], pair[1], flex].into_iter().enumerate() {
                let local = Mat4::from_rotation_translation(Quat::from_rotation_x(0.3 * i as f32), Vec3::X * (i as f32 * 4.));
                let world = root * local;
                let mut draw = gpu.faces[0];
                draw.cmd.first_index = 91 + i as u32; // the live animated range must not escape into a snapshot
                let maps = [Uuid::from_u128(31 + i as u128), Uuid::nil(), Uuid::nil(), Uuid::nil()];
                let captured = immutable_key(key).unwrap();
                template
                    .push_face(&draw, key, captured, &geom, Default::default(), root.inverse() * world, maps)
                    .unwrap();
                let saved = &template.faces[i];
                assert!(saved.local.abs_diff_eq(local, 1e-4));
                assert!(template.textures.contains(&maps[0]));
                if i < 2 {
                    assert_eq!((saved.geometry, saved.draw.cmd.first_index), (key, draw.cmd.first_index));
                } else {
                    assert_ne!(saved.geometry, key);
                    assert_eq!(
                        saved.geometry,
                        GeomKey::Flexible {
                            id: Uuid::nil(),
                            hash: 12,
                            lod: 3
                        }
                    );
                    assert_eq!(saved.draw.cmd.first_index, geom.faces[0].unwrap().index_offset);
                }
            }
            assert_eq!(template.faces.len(), 3);
            assert!(template.max.x - template.min.x > 8.0);
        }
        assert!(immutable_key(GeomKey::SculptPlaceholder { hash: 9, lod: 3 }).is_none());
    }

    #[test]
    fn arrange_high_mesh_requires_an_authored_high_block_even_if_the_renderer_can_fall_back() {
        let (_, mut scene, _, _) = crate::scene::picking::tests::scene_with_two_objects();
        let id = Uuid::new_v4();
        assert_eq!(scene.arrange_high_mesh_lod(&id), None);
        let mut header = aurora_assets::mesh::MeshHeader {
            header_size: 0,
            lods: [None, None, Some((0, 12)), None],
            skin: None,
            physics_convex: None,
            physics_mesh: None,
            version: 1,
            creator: Uuid::nil(),
        };
        assert_eq!(header.actual_lod(3), Some(2));
        scene.meshes.insert_local(id, Default::default(), header.clone(), None);
        assert_eq!(scene.arrange_high_mesh_lod(&id), Some(false));
        header.lods[3] = Some((12, 34));
        scene.meshes.insert_local(id, Default::default(), header, None);
        assert_eq!(scene.arrange_high_mesh_lod(&id), Some(true));
    }

    #[test]
    fn arrange_lower_lod_keeps_the_high_source_and_material_for_a_distant_copy() {
        let (world, mut scene, member, _) = crate::scene::picking::tests::scene_with_two_objects();
        let low = scene.gpu[member].geom.unwrap();
        let high = with_lod(low, 3);
        let mut draw = scene.gpu[member].faces[0];
        draw.cmd.index_count = 120; // sufficient to distinguish the high draw from the resident low face
        let mut template = Template::default();
        template.shapes.insert(high, world.objects.get(member).unwrap().volume);
        template.faces.push(Face {
            geometry: high,
            draw,
            material: Default::default(),
            local: Mat4::IDENTITY,
            maps: [Uuid::nil(); 4],
            bounds: scene.geom_ready(&low).unwrap().pick_faces[0].as_ref().unwrap().bounds,
        });
        template.load_draw_lod(&mut scene, 0);
        let coarse = template.lower[0].as_ref().unwrap()[0].unwrap();
        assert_eq!(coarse.index_count, 6);
        assert_eq!(coarse.record, draw.cmd.record);
        assert_eq!(template.faces[0].draw.cmd.index_count, 120);
        assert_eq!(template.faces[0].geometry, high);
        assert!(template.geometry.contains(&low));
        let refs = scene.geoms[&low].refs;
        template.load_draw_lod(&mut scene, 0);
        assert_eq!(scene.geoms[&low].refs, refs, "a second instance shares the same low LOD");
    }

    #[test]
    fn cold_volume_waits_for_received_faces_and_for_current_material_draws() {
        let (mut world, mut scene, member, _) = crate::scene::picking::tests::scene_with_two_objects();
        let object = world.objects.get_mut(member).unwrap();
        object.pcode = aurora_prim::params::LL_PCODE_VOLUME;
        object.te = None;
        assert_eq!(
            scene.arrange_material_pending(object, &scene.gpu[member]),
            Some("simulator texture entry")
        );

        // A simulator-authored blank face is ready without any texture donor.
        let mut te = aurora_prim::te::TextureEntry::default();
        te.faces[0].texture = aurora_prim::te::BLANK_TEXTURE;
        object.te = Some(std::sync::Arc::new(te));
        assert_eq!(scene.arrange_material_pending(object, &scene.gpu[member]), None);

        let id = crate::scene::meshes::BLANK_MATERIAL;
        scene.gpu[member].material_ids = vec![id];
        assert_eq!(scene.arrange_material_pending(object, &scene.gpu[member]), Some("material assets"));
        scene.materials.resolve(&id);
        scene.materials.generation = 1;
        scene.mat_changes.note(id, 1);
        assert_eq!(
            scene.arrange_material_pending(object, &scene.gpu[member]),
            Some("rebuilt material faces")
        );
        scene.gpu[member].mat_generation = 1;
        assert_eq!(scene.arrange_material_pending(object, &scene.gpu[member]), None);
    }

    #[test]
    fn sampling_frees_offscreen_templates_and_gives_the_selected_item_priority() {
        let [visible, hidden, active, other] = [1, 2, 3, 4].map(Uuid::from_u128);
        let mut p = Preview {
            active: Some(active),
            ..Default::default()
        };
        p.templates.insert(
            visible,
            Template {
                last_use: 1,
                ..Default::default()
            },
        );
        p.templates.insert(
            hidden,
            Template {
                last_use: 99,
                ..Default::default()
            },
        );
        p.wanted.extend([visible, active, other]);
        assert_eq!(p.eviction_candidate(other, |_| false), Some(hidden));
        assert_eq!(p.eviction_candidate(active, |_| false), Some(hidden));
        p.wanted.insert(hidden);
        assert_eq!(p.eviction_candidate(other, |_| false), None);
        assert_eq!(p.eviction_candidate(active, |_| false), Some(visible));
    }

    #[test]
    fn captured_foliage_keeps_flipbook_clock_cutout_and_material_maps() {
        use aurora_render::tex_anim::{TexAnimParams, TexXform, mode, record_anim};
        let animated = record_anim(
            &TexAnimParams {
                mode: mode::ON | mode::SMOOTH | mode::LOOP,
                size_x: 4,
                size_y: 8,
                start: 2.,
                length: 24.,
                rate: 12.,
            },
            12345,
            0.5,
            &TexXform::default(),
        )
        .unwrap();
        for kind in [flags::PBR, flags::LEGACY_MAT] {
            let mut source = DrawRecord {
                tex: [47, 61, 42, 51],
                flags: [
                    kind | flags::ALPHA_MASK | flags::TEX_ANIM | flags::HIGHLIGHT,
                    0,
                    0,
                    animated.packed | flags::OBJECT_MASK_PICK,
                ],
                anim: animated.anim,
                anim_xf: animated.constants,
                params: [0., 0., 0., 0.42],
                rez: [1; 4],
                ..Default::default()
            };
            source.set_anchor(Some(13));
            source.set_world_blend_pick(true);
            let material = preview_material(source);
            assert_eq!(material.flags[0], kind | flags::ALPHA_MASK | flags::TEX_ANIM);
            assert_eq!(material.flags[3], animated.packed | flags::IGNORE_OBJECT_PICK);
            assert_eq!(material.anim, animated.anim);
            assert_eq!(material.anim_xf, animated.constants);
            assert_eq!(material.params, source.params);
            assert_eq!(material.tex, source.tex);
            assert_eq!(material.rez, [0; 4]);
            assert_eq!(material.anchor(), None);
        }
    }

    #[test]
    fn arrange_cold_footprint_follows_measured_linkset_offset_and_draft_scale() {
        let entry = PreviewInstance {
            entry_id: None,
            item: Uuid::new_v4(),
            saved_local: true,
            review_marker: false,
            position: Vec3::new(40., 50., 10.),
            rotation: Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
            scale: Vec3::new(2., 3., 1.),
        };
        let pose = marker_pose(&entry, Some((Vec3::new(-2., 1., -1.), Vec3::new(6., 3., 4.))));
        let rim = Vec3::new(0.135, 0., 0.025);
        let far_x = pose.transform_point3(rim);
        assert!(far_x.abs_diff_eq(Vec3::new(34., 62., 9.025), 0.0001));
        assert!(
            marker_pose(&entry, None)
                .transform_point3(rim)
                .abs_diff_eq(entry.position + rim, 0.0001)
        );
    }

    #[test]
    fn cold_marker_is_a_small_flat_ring_with_valid_winding() {
        let (vertices, indices) = marker_mesh();
        assert_eq!(indices.len(), 24 * 6);
        for face in indices.chunks_exact(3) {
            let v = [face[0], face[1], face[2]].map(|i| vertices[i as usize]);
            let [a, b, c] = v.map(|v| Vec3::from_array(v.pos));
            let n = Vec3::new(v[0].normal[0] as f32, v[0].normal[1] as f32, v[0].normal[2] as f32);
            assert!((b - a).cross(c - a).dot(n) > 0.);
            assert!((0.10..0.14).contains(&a.truncate().length()));
            assert_eq!(a.z, 0.025);
        }
    }
}

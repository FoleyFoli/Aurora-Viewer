//! Draw-only instances of eligible inventory objects. All geometry and material
//! references are session-local. Nothing is inserted into the object store,
//! exported, or sent to the simulator. A pending appearance has a small placement ring.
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
const LINKSET_QUIET: Duration = Duration::from_millis(750);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PreviewInstance {
    pub entry_id: Option<Uuid>,
    pub item: Uuid,
    pub saved_local: bool,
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
}

#[derive(Default)]
pub(super) struct Preview {
    templates: HashMap<Uuid, Template>,
    template_revision: u64,
    scratch: Vec<PreviewInstance>,
    wanted: HashSet<Uuid>,
    visible_missing: HashSet<Uuid>,
    demand_region: Option<(aurora_net::RegionHandle, Option<Uuid>)>,
    cache_full_in_view: bool,
    active: Option<Uuid>,
    retry: HashMap<Uuid, Instant>,
    // A freshly streamed root can precede its children. Require the same
    // membership for a quiet period before freezing an appearance.
    membership: HashMap<Uuid, (Uuid, Vec<Uuid>, Instant)>,
    slots: Vec<u32>,
    marker: Option<MeshAlloc>,
    context: Option<(Uuid, Uuid)>,
    revision: Option<u64>,
    blend: Vec<(f32, DrawCmd, bool, bool)>,
}

impl Preview {
    fn eviction_candidate(&self, item: Uuid) -> Option<Uuid> {
        self.templates
            .iter()
            .filter(|(resident, _)| !self.wanted.contains(resident) || self.active == Some(item))
            .min_by_key(|(resident, t)| (self.wanted.contains(resident), t.last_use))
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

// Diffuse alpha can define the entire silhouette of foliage. Auxiliary maps
// can finish streaming through the ordinary pinned texture references.
fn request_preview_maps(streamer: &mut super::textures::TextureStreamer, maps: &[Uuid; 4], repeats: f32) -> bool {
    let pixels = texture_importance::per_repeats(256., repeats);
    for (channel, id) in maps.iter().enumerate().filter(|(_, id)| !id.is_nil()) {
        if !streamer.is_settled(id) {
            if channel == 0 {
                streamer.note_usage_boosted(id, pixels);
            } else {
                streamer.note_usage(id, pixels);
            }
        }
    }
    streamer.is_settled(&maps[0]) && !streamer.is_unavailable(&maps[0])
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
                .filter(|_| self.arrange_preview.wanted.contains(&e.item));
            let Some(template) = t else {
                // The small circular marker is the only visible target while a
                // template loads. Accept its center as well as its thin rim.
                if ray.1.z.abs() > 1e-6 {
                    let t = (e.position.z + 0.025 - ray.0.z) / ray.1.z;
                    if t > 0.0 && t < distance && (ray.0 + ray.1 * t - e.position).truncate().length_squared() <= 0.135f32.powi(2) {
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
                    .filter(|_| self.arrange_preview.wanted.contains(&e.item));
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

    pub(crate) fn arrange_can_sample(&self, item: Uuid) -> bool {
        let p = &self.arrange_preview;
        !p.templates.contains_key(&item) && (!p.cache_full_in_view || p.active == Some(item))
    }

    pub(crate) fn arrange_sample_needs_deformation(&self, world: &World, root: Uuid) -> bool {
        world.objects.index_of_uuid(&root).is_some_and(|idx| {
            crate::build::family(world, idx).into_iter().any(|member| {
                self.gpu
                    .get(member)
                    .is_some_and(|g| g.rigged || matches!(g.geom, Some(GeomKey::Flexible { .. })))
            })
        })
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

    fn capture_arrange_template(
        &mut self,
        renderer: &mut Renderer,
        world: &World,
        tool: &BuildTool,
        item: Uuid,
        membership: &mut HashMap<Uuid, (Uuid, Vec<Uuid>, Instant)>,
    ) -> Option<Template> {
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
        // Sampling happens near the avatar, often behind the camera. Promote
        // each already-requested mesh in the ordinary scene download queue;
        // waiting for an earlier link's geometry must not starve later links.
        for idx in &family {
            let object = world.objects.get(*idx)?;
            let gpu = self.gpu.get(*idx)?;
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
            if let Some(sculpt) = object.visual_volume().sculpt.filter(|s| s.is_mesh()) {
                self.meshes.need(sculpt.texture, 512., false);
            }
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
            native_plant: matches!(
                root.pcode,
                aurora_prim::params::LL_PCODE_LEGACY_TREE | aurora_prim::params::LL_PCODE_LEGACY_GRASS
            ),
        };
        let mut base_pending = false;
        for idx in family {
            let object = world.objects.get(idx)?;
            let gpu = self.gpu.get(idx)?;
            let key = gpu.geom?;
            // Flexible geometry may be overwritten while a flexible object is
            // animated. A sculpt placeholder is not the source object.
            if matches!(key, GeomKey::Flexible { .. } | GeomKey::SculptPlaceholder { .. }) {
                return None;
            }
            let geom = self.geom_ready(&key)?;
            // A newly streamed mesh can temporarily be drawn using stale geometry
            // from the previous shape/LOD while the wanted one is being fetched.
            if !gpu.geometry_built() || gpu.built_faces == 0 || object.shape_dirty || object.render.needs_records || object.material_dirty {
                return None;
            }
            if gpu
                .material_ids
                .iter()
                .any(|id| !id.is_nil() && !self.materials.is_loaded(id) && self.legacy_mats.peek(id).is_none())
            {
                return None;
            }
            sample.geometry.insert(key);
            for f in &gpu.faces {
                if f.pass == Pass::Hidden || f.fully_transparent() || f.water_exclusion() {
                    continue;
                }
                // The sampling site can be at the avatar's feet, off camera.
                // Demand every needed base/aux map together, even on PBR and
                // legacy cutouts that declare their alpha mode before the atlas arrives.
                let maps = [f.tex_id, f.aux_tex[0], f.aux_tex[1], f.aux_tex[2]];
                base_pending |= !request_preview_maps(&mut self.textures, &maps, f.repeats);
                // Stream maps during the linkset quiet period. Material records and
                // bounds only need assembling once membership and base pixels settle.
                if !membership_ready || base_pending {
                    continue;
                }
                if sample.faces.len() == MAX_TEMPLATE_FACES {
                    return None;
                }
                let mut material = *renderer.records.get(f.record)?;
                let mut model = Mat4::from_cols_array_2d(&material.model);
                if let Some(anchor) = material.anchor() {
                    model = Mat4::from_cols_array_2d(self.palettes.get(anchor as usize)?) * model;
                }
                let local = to_local * model;
                if !local.is_finite() {
                    return None;
                }
                let centre = local.transform_point3((geom.max + geom.min) * 0.5);
                let half = (geom.max - geom.min) * 0.5;
                let extent = local.x_axis.truncate().abs() * half.x
                    + local.y_axis.truncate().abs() * half.y
                    + local.z_axis.truncate().abs() * half.z;
                sample.min = sample.min.min(centre - extent);
                sample.max = sample.max.max(centre + extent);
                sample.radius = sample.radius.max(centre.length() + extent.length());
                // Never retain transient palette references, selection, loading
                // effects or object-picking identity from the real source.
                material = preview_material(material);
                sample.textures.extend(maps.into_iter().filter(|id| !id.is_nil()));
                sample.faces.push(Face {
                    geometry: key,
                    draw: FaceDraw {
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
            }
        }
        if sample.faces.is_empty() || !membership_ready || base_pending {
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
        world: &World,
        tool: &BuildTool,
        view: &CullView,
        visible: bool,
        highlights: bool,
    ) {
        let context = (world.agent_id, world.inventory.root);
        if self.arrange_preview.context.is_some_and(|k| k != context) {
            self.clear_arrange_preview(renderer);
        }
        self.arrange_preview.context = Some(context);
        if !tool.has_arrange_preview()
            && self.arrange_preview.slots.is_empty()
            && self.arrange_preview.wanted.is_empty()
            && (self.arrange_preview.templates.is_empty() || self.arrange_preview.revision == Some(world.inventory.items.revision()))
        {
            return;
        }
        let mut p = std::mem::take(&mut self.arrange_preview);
        p.scratch.clear();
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
                let t = p.templates.get(&entry.item);
                let radius = t.map_or(0.91, |s| s.radius) * entry.scale.max_element();
                let count = t.map_or(1, |s| s.faces.len());
                if view.eye.distance_squared(entry.position) > (self.draw_distance + radius).powi(2)
                    || !view.sphere_visible(entry.position, radius)
                    || planned_faces + count > MAX_VISIBLE_FACES
                {
                    return false;
                }
                planned_faces += count;
                p.wanted.insert(entry.item);
                true
            });
            p.wanted.extend(tool.arrange_visual_seed());
            if tool.open && tool.tool == Tool::ObjectPlacer && tool.local_mode {
                p.active = tool.object_placer.sources.current_item(world);
                p.wanted.extend(p.active);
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
        p.retry.retain(|id, _| p.wanted.contains(id));
        p.membership.retain(|id, _| p.wanted.contains(id));
        let now = Instant::now();
        let mut attempted = 0;
        // Service the confirmed live sample before a large restored draft's
        // cold entries so they cannot starve its paced capture attempts.
        let seed = tool.arrange_visual_seed().filter(|id| p.wanted.contains(id));
        let active = p.active.filter(|id| Some(*id) != seed && p.wanted.contains(id));
        for id in seed
            .iter()
            .chain(active.iter())
            .chain(p.wanted.iter().filter(|&id| Some(*id) != seed && Some(*id) != active))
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
                let Some(resident) = p.eviction_candidate(*id) else { continue };
                Some(resident)
            } else {
                None
            };
            if let Some(t) = self.capture_arrange_template(renderer, world, tool, *id, &mut p.membership) {
                // An unavailable cold asset must never evict a working sample.
                if let Some(old) = victim.and_then(|key| p.templates.remove(&key)) {
                    release_template(self, old);
                }
                p.membership.remove(id);
                p.templates.insert(*id, t);
                p.template_revision = p.template_revision.wrapping_add(1);
            }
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
            let template = p.wanted.contains(&entry.item).then(|| p.templates.get(&entry.item)).flatten();
            let radius = template.map_or(0.91, |s| s.radius) * entry.scale.max_element();
            if used + template.map_or(1, |s| s.faces.len()) > MAX_VISIBLE_FACES {
                continue;
            }
            let outline = highlights && entry.entry_id.is_some_and(|id| tool.arrange_local_highlighted(id));
            let pose = Mat4::from_scale_rotation_translation(entry.scale, entry.rotation, entry.position);
            if let Some(t) = template {
                let size = (index % 30 == usage_phase).then(|| texture_importance::texture_pixels(view, entry.position, radius, true));
                for face in &t.faces {
                    if let Some(px) = size {
                        let px = texture_importance::per_repeats(px, face.draw.repeats);
                        for map in face.maps.iter().filter(|id| !id.is_nil()) {
                            self.textures.note_usage(map, px);
                        }
                    }
                    let record = DrawRecord {
                        model: (pose * face.local).to_cols_array_2d(),
                        ..face.material
                    };
                    let slot = put_record(renderer, &mut p.slots, &mut used, record);
                    let cmd = DrawCmd {
                        record: slot,
                        ..face.draw.cmd
                    }
                    .with_bounds(entry.position, radius);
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
                if p.wanted.contains(&entry.item) {
                    p.visible_missing.insert(entry.item);
                }
                if p.marker.is_none() {
                    let (vertices, indices) = marker_mesh();
                    p.marker = renderer.upload_mesh(&vertices, &indices);
                }
                if let Some(mesh) = p.marker {
                    let mut material = DrawRecord {
                        model: Mat4::from_translation(entry.position).to_cols_array_2d(),
                        base_color: [0.88, 0.67, 0.27, 1.],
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
    fn first_preview_requires_the_base_atlas_while_auxiliary_maps_can_stream() {
        let (_, mut scene, _, _) = crate::scene::picking::tests::indexed_scene_with_two_objects();
        let unknown = Uuid::new_v4();
        let blank = aurora_prim::te::BLANK_TEXTURE;
        assert!(!request_preview_maps(&mut scene.textures, &[unknown, blank, blank, blank], 1.));
        assert!(request_preview_maps(&mut scene.textures, &[blank, unknown, unknown, unknown], 1.));
        assert!(request_preview_maps(&mut scene.textures, &[Uuid::nil(); 4], 1.));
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
        assert_eq!(p.eviction_candidate(other), Some(hidden));
        assert_eq!(p.eviction_candidate(active), Some(hidden));
        p.wanted.insert(hidden);
        assert_eq!(p.eviction_candidate(other), None);
        assert_eq!(p.eviction_candidate(active), Some(visible));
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

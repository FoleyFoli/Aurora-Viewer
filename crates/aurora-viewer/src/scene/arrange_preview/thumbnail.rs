//! Small GPU stages made only from existing verified placement templates.
//! Geometry remains shared with the scene until a worker finishes. No sample,
//! network request, disk access or pixel decode is started on the frame thread.
use super::{Scene, Template, flags};
use crate::{
    scene::{GeomKey, GeomState, GpuGeom, textures::PreviewSource},
    world::World,
};
use aurora_render::{DrawRecord, preview};
use glam::{Mat4, Vec3};
use std::{
    collections::{HashMap, HashSet, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use uuid::Uuid;

const MAX_TRIANGLES: usize = 40_000;
const MAX_VERTICES: usize = MAX_TRIANGLES * 3;
const MAX_IMAGES: usize = 64;
const MAX_MODELS: usize = 16;
const IMAGE_SIDE: u32 = 128;
const REFRESH: Duration = Duration::from_millis(350);
const MAX_JOBS: usize = 2;

struct InputFace {
    geometry: Arc<GpuGeom>,
    face: usize,
    local: Mat4,
    material: DrawRecord,
    maps: [Uuid; 4],
}

struct Input {
    faces: Vec<InputFace>,
    images: HashMap<Uuid, PreviewSource>,
    min: Vec3,
    max: Vec3,
}

struct Ready {
    item: Uuid,
    request: u64,
    epoch: u64,
    token: Token,
    revision: u64,
    model: Option<Arc<preview::Model>>,
}

/// Global revisions are cheap to check before painting. A changed revision
/// requires a fresh content comparison, but does not rebuild unchanged models.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Token {
    context: (Uuid, Uuid),
    inventory: u64,
    templates: u64,
}

impl Token {
    fn current(scene: &Scene, world: &World, item: Uuid) -> Option<Self> {
        let context = context(world)?;
        // Validates current ownership/copy rights, the actual inventory original,
        // and that template retirement has caught up with inventory writes.
        scene.arrange_template_pose(world, item)?;
        Some(Self {
            context,
            inventory: world.inventory.items.revision(),
            templates: scene.arrange_template_revision(),
        })
    }
}

fn context(world: &World) -> Option<(Uuid, Uuid)> {
    (!world.rlva.has("showinv") && !world.rlva_drops_picks() && world.rlva.camera_texture().is_none())
        .then_some((world.agent_id, world.inventory.root))
}

struct Cached {
    token: Token,
    revision: u64,
    used: Instant,
    model: Option<Arc<preview::Model>>,
}

struct Capture {
    token: Token,
    revision: u64,
    /// An oversized asset uses the caller's ordinary icon, never a mesh with
    /// arbitrary triangles or linked parts removed to meet the preview budget.
    input: Option<Input>,
}

pub(crate) struct Thumbnails {
    models: HashMap<Uuid, Cached>,
    pending: HashMap<Uuid, u64>,
    tx: mpsc::Sender<Ready>,
    rx: mpsc::Receiver<Ready>,
    next_check: Option<Instant>,
    context: Option<(Uuid, Uuid)>,
    epoch: u64,
    request: u64,
}

impl Default for Thumbnails {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            models: HashMap::new(),
            pending: HashMap::new(),
            tx,
            rx,
            next_check: None,
            context: None,
            epoch: 0,
            request: 0,
        }
    }
}

impl Thumbnails {
    /// Only visible cells are requested. Completed stages for the current pool
    /// stay reusable as its virtual rows scroll, with a bounded cache.
    pub(crate) fn update(&mut self, scene: &Scene, world: &World, visible: &[Uuid], ctx: &egui::Context, now: Instant) {
        let current = context(world);
        if current != self.context {
            self.context = current;
            self.epoch = self.epoch.wrapping_add(1);
            self.models.clear();
            self.next_check = None;
            // Running workers remain counted against MAX_JOBS until they finish.
            // Their epoch prevents a late result from crossing account/context.
        }
        while let Ok(ready) = self.rx.try_recv() {
            if self.pending.get(&ready.item) != Some(&ready.request) {
                continue;
            }
            self.pending.remove(&ready.item);
            if ready.epoch != self.epoch {
                continue;
            }
            let Some(token) = Token::current(scene, world, ready.item) else {
                continue;
            };
            if token == ready.token || Input::capture(scene, world, ready.item).is_some_and(|capture| capture.revision == ready.revision) {
                self.insert(
                    ready.item,
                    Cached {
                        token,
                        revision: ready.revision,
                        used: now,
                        model: ready.model,
                    },
                    visible,
                );
            }
        }
        if current.is_none() {
            return;
        }
        if self.next_check.is_some_and(|next| now < next) {
            return;
        }
        self.next_check = Some(now + REFRESH);
        for &item in visible.iter().take(MAX_MODELS) {
            if self.pending.contains_key(&item) {
                continue;
            }
            let Some(Capture { token, revision, input }) = Input::capture(scene, world, item) else {
                self.models.remove(&item);
                continue;
            };
            if let Some(held) = self.models.get_mut(&item)
                && held.revision == revision
            {
                held.token = token;
                held.used = now;
                continue;
            }
            let Some(input) = input else {
                self.insert(
                    item,
                    Cached {
                        token,
                        revision,
                        used: now,
                        model: None,
                    },
                    visible,
                );
                continue;
            };
            if self.pending.len() >= MAX_JOBS {
                continue;
            }
            self.request = self.request.wrapping_add(1);
            let request = self.request;
            let epoch = self.epoch;
            self.pending.insert(item, request);
            let tx = self.tx.clone();
            let ctx = ctx.clone();
            scene.jobs.execute(move || {
                let model = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| input.build()))
                    .ok()
                    .flatten();
                let _ = tx.send(Ready {
                    item,
                    request,
                    epoch,
                    token,
                    revision,
                    model,
                });
                ctx.request_repaint();
            });
        }
        if !visible.is_empty() {
            ctx.request_repaint_after(REFRESH);
        }
    }

    pub(crate) fn get(&self, scene: &Scene, world: &World, item: Uuid) -> Option<Arc<preview::Model>> {
        let token = Token::current(scene, world, item)?;
        let held = self.models.get(&item)?;
        (held.token == token).then(|| held.model.clone()).flatten()
    }

    /// A current model or a completed icon fallback. Missing geometry remains
    /// pending; a new resident LOD can also make a previous fallback retryable.
    pub(crate) fn has_result(&self, scene: &Scene, world: &World, item: Uuid) -> bool {
        let Some(token) = Token::current(scene, world, item) else {
            return false;
        };
        let Some(held) = self.models.get(&item).filter(|held| held.token == token) else {
            return false;
        };
        !self.pending.contains_key(&item)
            && (held.model.is_some() || Input::capture(scene, world, item).is_some_and(|capture| capture.revision == held.revision))
    }

    fn insert(&mut self, item: Uuid, model: Cached, visible: &[Uuid]) {
        self.models.insert(item, model);
        if self.models.len() > MAX_MODELS
            && let Some(remove) = self
                .models
                .iter()
                .min_by_key(|(id, cached)| (visible.contains(id), cached.used, **id))
                .map(|(id, _)| *id)
        {
            self.models.remove(&remove);
        }
    }
}

impl Input {
    fn capture(scene: &Scene, world: &World, item: Uuid) -> Option<Capture> {
        let token = Token::current(scene, world, item)?;
        let template = scene.arrange_preview.templates.get(&item)?;
        let authored = Mat4::from_quat(template.authored?.1);
        let (min, max) = oriented_bounds(template.min, template.max, authored)?;
        let geometry = held_geometry(scene, template)?;
        let mut hash = DefaultHasher::new();
        let mut faces = Vec::with_capacity(template.faces.len());
        let mut image_ids = HashSet::new();
        let mut triangles = 0;
        let mut vertices = 0;
        for face in &template.faces {
            let geometry = geometry.get(&face.geometry)?;
            let local = authored * face.local;
            (Arc::as_ptr(geometry) as usize).hash(&mut hash);
            face.draw.te_index.hash(&mut hash);
            // Pack thumbnails can use a prepared template which is not in the
            // current world's draw list. Its pixels still stream, but its cached
            // draw pass is only refreshed when an actual placement uses it.
            let mut draw = face.draw;
            draw.base_slot = scene.textures.arrange_map_slot(&face.maps[0], 0);
            let (pass, _) = super::super::face_mode(&draw, &scene.textures.alpha_by_slot, &scene.textures.alpha_channel_by_slot, true);
            if pass == super::super::Pass::Hidden {
                continue;
            }
            let mut material = face.material;
            material.flags[0] = (material.flags[0] & !(flags::ALPHA_BLEND | flags::ALPHA_MASK)) | pass.record_flags();
            material.flags[0].hash(&mut hash);
            for value in [
                material.base_color,
                material.emissive,
                material.uv_st,
                material.params,
                material.mat_uv,
                material.spec_uv,
                material.legacy,
                material.spec_color,
            ]
            .into_iter()
            .flatten()
            {
                value.to_bits().hash(&mut hash);
            }
            for value in local.to_cols_array() {
                value.to_bits().hash(&mut hash);
            }
            face.maps.hash(&mut hash);
            let Some(shape) = geometry.pick_faces.get(usize::from(face.draw.te_index)).and_then(Option::as_ref) else {
                // An authored lower LOD can deliberately omit a material face.
                continue;
            };
            triangles += shape.indices.len() / 3;
            vertices += shape.positions.len();
            image_ids.extend(face.maps.into_iter().filter(|id| !id.is_nil()));
            faces.push(InputFace {
                geometry: geometry.clone(),
                face: usize::from(face.draw.te_index),
                local,
                material,
                maps: face.maps,
            });
        }
        for value in min.to_array().into_iter().chain(max.to_array()) {
            value.to_bits().hash(&mut hash);
        }
        if triangles == 0 || triangles > MAX_TRIANGLES || vertices > MAX_VERTICES || image_ids.len() > MAX_IMAGES {
            return Some(Capture {
                token,
                revision: hash.finish(),
                input: None,
            });
        }
        let images: HashMap<_, _> = image_ids.into_iter().map(|id| (id, scene.textures.preview_source(&id))).collect();
        let mut revisions: Vec<_> = images.iter().map(|(id, source)| (*id, source.image_revision())).collect();
        revisions.sort_unstable_by_key(|(id, _)| *id);
        revisions.hash(&mut hash);
        Some(Capture {
            token,
            revision: hash.finish(),
            input: Some(Self { faces, images, min, max }),
        })
    }

    fn build(self) -> Option<Arc<preview::Model>> {
        let images: HashMap<_, _> = self
            .images
            .into_iter()
            .filter_map(|(id, source)| Some((id, image(source, id)?)))
            .collect();
        let mut parts = Vec::new();
        for face in self.faces {
            let Some(Some(shape)) = face.geometry.pick_faces.get(face.face) else {
                return None;
            };
            if !shape.indices.len().is_multiple_of(3) {
                return None;
            }
            let mut normals = vec![Vec3::ZERO; shape.positions.len()];
            for triangle in shape.indices.as_chunks::<3>().0 {
                let [a, b, c]: [u16; 3] = triangle.try_into().ok()?;
                let [a, b, c] = [a, b, c].map(usize::from);
                let p = |i| shape.positions.get(i).copied().map(Vec3::from_array);
                let n = (p(b)? - p(a)?).cross(p(c)? - p(a)?);
                for i in [a, b, c] {
                    normals[i] += n;
                }
            }
            let normal_matrix = face.local.inverse().transpose();
            if !normal_matrix.is_finite() {
                return None;
            }
            let mut vertices = Vec::new();
            let mut remap = HashMap::new();
            let indices: Arc<[_]> = shape
                .indices
                .iter()
                .map(|index| {
                    *remap.entry(*index).or_insert_with(|| {
                        let i = usize::from(*index);
                        let next = vertices.len() as u32;
                        vertices.push(preview::Vertex::new(
                            face.local.transform_point3(Vec3::from_array(shape.positions[i])).to_array(),
                            normal_matrix.transform_vector3(normals[i]).normalize_or_zero().to_array(),
                            shape.uvs.get(i).copied().unwrap_or_default(),
                        ));
                        next
                    })
                })
                .collect();
            if !vertices.iter().all(|vertex| Vec3::from_array(vertex.position).is_finite()) {
                return None;
            }
            let mut textures = face.maps.map(|id| images.get(&id).cloned());
            let pbr = face.material.flags[0] & flags::PBR != 0;
            // A legacy specular image is not a glTF metallic/roughness map.
            if !pbr {
                textures[2] = None;
            }
            let fullbright = !pbr && face.material.flags[0] & flags::FULLBRIGHT != 0;
            if fullbright {
                textures[3] = textures[0].clone();
            }
            parts.push(preview::Part {
                diagnostic: false,
                vertices: vertices.into(),
                indices,
                textures,
                material: material(&face.material),
                skin: None,
            });
        }
        (!parts.is_empty()).then(|| {
            Arc::new(preview::Model {
                parts,
                center: (self.min + self.max) * 0.5,
                radius: ((self.max - self.min).length() * 0.5).max(0.01),
            })
        })
    }
}

fn oriented_bounds(min: Vec3, max: Vec3, authored: Mat4) -> Option<(Vec3, Vec3)> {
    if !min.is_finite() || !max.is_finite() || !min.cmple(max).all() || !authored.is_finite() {
        return None;
    }
    let center = authored.transform_point3((min + max) * 0.5);
    let half = (max - min) * 0.5;
    let extent =
        authored.x_axis.truncate().abs() * half.x + authored.y_axis.truncate().abs() * half.y + authored.z_axis.truncate().abs() * half.z;
    Some((center - extent, center + extent))
}

/// Only already resident geometry is considered. An authored lower LOD is a
/// complete replacement for its prim/mesh, shared by every one of its faces.
fn held_geometry(scene: &Scene, template: &Template) -> Option<HashMap<GeomKey, Arc<GpuGeom>>> {
    let mut selected = HashMap::new();
    for face in &template.faces {
        if selected.contains_key(&face.geometry) {
            continue;
        }
        let GeomState::Ready(geometry) = &scene.geoms.get(&face.geometry)?.state else {
            return None;
        };
        selected.insert(face.geometry, geometry.clone());
    }
    let cost = |geometry: &GpuGeom| {
        geometry.pick_faces.iter().flatten().fold((0, 0), |(triangles, vertices), face| {
            (triangles + face.indices.len() / 3, vertices + face.positions.len())
        })
    };
    for lod in (0..3).rev() {
        let (triangles, vertices) = template.faces.iter().fold((0, 0), |(triangles, vertices), face| {
            selected
                .get(&face.geometry)
                .and_then(|geometry| geometry.pick_faces.get(usize::from(face.draw.te_index)))
                .and_then(Option::as_ref)
                .map_or((triangles, vertices), |shape| {
                    (triangles + shape.indices.len() / 3, vertices + shape.positions.len())
                })
        });
        if triangles <= MAX_TRIANGLES && vertices <= MAX_VERTICES {
            break;
        }
        for (high, held) in &mut selected {
            let low = match *high {
                GeomKey::Tree { species, .. } => GeomKey::Tree { species, lod },
                high => super::with_lod(high, lod),
            };
            if let Some(super::super::GeomEntry {
                state: GeomState::Ready(candidate),
                ..
            }) = scene.geoms.get(&low)
                && cost(candidate) < cost(held)
            {
                *held = candidate.clone();
            }
        }
    }
    Some(selected)
}

fn image(source: PreviewSource, id: Uuid) -> Option<Arc<preview::Image>> {
    let original = source.image_at_size(id, IMAGE_SIDE)?;
    let [width, height] = original.size;
    if width.max(height) <= IMAGE_SIDE {
        return Some(original);
    }
    let pixels = image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(width, height, original.rgba.as_ref())?;
    let ratio = IMAGE_SIDE as f32 / width.max(height) as f32;
    let width = ((width as f32 * ratio).round() as u32).max(1);
    let height = ((height as f32 * ratio).round() as u32).max(1);
    let reduced = image::imageops::resize(&pixels, width, height, image::imageops::FilterType::Triangle);
    Some(Arc::new(preview::Image {
        size: [width, height],
        rgba: reduced.into_raw().into(),
    }))
}

fn material(record: &DrawRecord) -> preview::Material {
    use crate::shape_editor::material::uv;
    let pbr = record.flags[0] & flags::PBR != 0;
    let fullbright = !pbr && record.flags[0] & flags::FULLBRIGHT != 0;
    let color = if pbr {
        record.base_color
    } else {
        let [r, g, b, a] = record.base_color;
        [r.max(0.).powf(2.2), g.max(0.).powf(2.2), b.max(0.).powf(2.2), a]
    };
    let mut transforms = [uv(record.uv_st, record.params[0], pbr); 4];
    if pbr || record.flags[0] & flags::LEGACY_MAT != 0 {
        transforms[1] = uv(record.mat_uv, record.legacy[0], pbr);
        transforms[2] = uv(record.spec_uv, record.legacy[1], pbr);
    }
    if pbr {
        transforms[3] = uv(record.spec_color, record.legacy[2], true);
    }
    preview::Material {
        color,
        emissive: if fullbright {
            [color[0] * 0.6, color[1] * 0.6, color[2] * 0.6]
        } else {
            [record.emissive[0], record.emissive[1], record.emissive[2]]
        },
        metallic: if pbr { record.params[1] } else { 0. },
        roughness: if pbr { record.params[2] } else { 0.6 },
        alpha_cutoff: record.params[3],
        alpha_mode: if record.flags[0] & flags::ALPHA_BLEND != 0 {
            1
        } else if record.flags[0] & flags::ALPHA_MASK != 0 {
            2
        } else {
            0
        },
        double_sided: record.flags[0] & flags::DOUBLE_SIDED != 0,
        uv: transforms,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{GeomEntry, picking::PickFace};
    use glam::Quat;

    fn fixture() -> (World, Scene, Uuid, GeomKey) {
        let (mut world, mut scene, member, _) = crate::scene::picking::tests::scene_with_two_objects();
        crate::world::inventory::demo::seed(&mut world.inventory, world.agent_id);
        let item = Uuid::from_u128(8100);
        let old = scene.gpu[member].geom.unwrap();
        let key = super::super::with_lod(old, 3);
        let entry = scene.geoms.remove(&old).unwrap();
        scene.geoms.insert(key, entry);
        let geometry = scene.geom_ready(&key).unwrap();
        let mut template = Template {
            authored: Some((Vec3::ONE, Quat::from_rotation_y(std::f32::consts::FRAC_PI_2))),
            min: Vec3::splat(f32::INFINITY),
            max: Vec3::splat(f32::NEG_INFINITY),
            ..Default::default()
        };
        template
            .push_face(
                &scene.gpu[member].faces[0],
                key,
                key,
                &geometry,
                DrawRecord::default(),
                Mat4::from_scale_rotation_translation(Vec3::new(1., 2., 6.), Quat::IDENTITY, Vec3::new(1., 2., 3.)),
                [Uuid::nil(); 4],
            )
            .unwrap();
        scene.arrange_preview.templates.insert(item, template);
        scene.arrange_preview.context = Some((world.agent_id, world.inventory.root));
        scene.arrange_preview.revision = Some(world.inventory.items.revision());
        (world, scene, item, key)
    }

    fn put_cached(thumbnails: &mut Thumbnails, scene: &Scene, world: &World, item: Uuid) {
        let capture = Input::capture(scene, world, item).unwrap();
        let model = capture.input.unwrap().build();
        assert!(model.is_some());
        thumbnails.models.insert(
            item,
            Cached {
                token: capture.token,
                revision: capture.revision,
                used: Instant::now(),
                model,
            },
        );
    }

    #[test]
    fn thumbnail_keeps_authored_orientation_bounds_and_every_triangle() {
        let (world, scene, item, key) = fixture();
        let template = &scene.arrange_preview.templates[&item];
        let authored = Mat4::from_quat(template.authored.unwrap().1);
        let model = Input::capture(&scene, &world, item).unwrap().input.unwrap().build().unwrap();
        let geometry = scene.geom_ready(&key).unwrap();
        let source = geometry.pick_faces[0].as_ref().unwrap();
        assert_eq!(model.parts[0].indices.len(), source.indices.len());
        let expected = authored * template.faces[0].local;
        for position in &source.positions {
            let expected = expected.transform_point3(Vec3::from_array(*position));
            assert!(
                model.parts[0]
                    .vertices
                    .iter()
                    .any(|v| Vec3::from_array(v.position).abs_diff_eq(expected, 1e-5))
            );
        }
        assert!(
            model
                .center
                .abs_diff_eq(authored.transform_point3((template.min + template.max) * 0.5), 1e-5)
        );
        for vertex in model.parts[0].vertices.iter() {
            assert!(Vec3::from_array(vertex.position).distance(model.center) <= model.radius + 1e-5);
        }
        let (min, max) = oriented_bounds(template.min, template.max, authored).unwrap();
        assert!((max - min).abs_diff_eq(Vec3::new(6., 2., 1.), 1e-5));
    }

    #[test]
    fn thumbnail_uses_a_whole_resident_lower_lod_or_falls_back() {
        let (world, mut scene, item, key) = fixture();
        let GeomState::Ready(original) = &scene.geoms[&key].state else {
            panic!("ready fixture")
        };
        let original = original.clone();
        let shape = original.pick_faces[0].as_ref().unwrap();
        let too_large = Arc::new(GpuGeom {
            faces: original.faces.clone(),
            min: original.min,
            max: original.max,
            joint_bounds: Vec::new(),
            pick_faces: vec![Some(PickFace::new(
                shape.positions.clone(),
                shape.uvs.clone(),
                [0, 2, 1].repeat(MAX_TRIANGLES + 1),
            ))],
        });
        scene.geoms.get_mut(&key).unwrap().state = GeomState::Ready(too_large);
        let count = scene.geoms.len();
        assert!(Input::capture(&scene, &world, item).unwrap().input.is_none());
        assert_eq!(scene.geoms.len(), count, "thumbnail capture never requests another geometry");
        let mut thumbnails = Thumbnails::default();
        assert!(!thumbnails.has_result(&scene, &world, item));
        thumbnails.update(&scene, &world, &[item], &egui::Context::default(), Instant::now());
        assert!(
            thumbnails.has_result(&scene, &world, item),
            "a current oversized-asset fallback ends the UI wait"
        );
        assert!(thumbnails.get(&scene, &world, item).is_none());
        scene.geoms.insert(
            super::super::with_lod(key, 2),
            GeomEntry {
                state: GeomState::Ready(original.clone()),
                refs: 0,
                zero_since: 0,
            },
        );
        assert!(
            !thumbnails.has_result(&scene, &world, item),
            "a newly resident usable LOD invalidates the negative result"
        );
        let input = Input::capture(&scene, &world, item).unwrap().input.unwrap();
        assert!(Arc::ptr_eq(&input.faces[0].geometry, &original));
        let model = input.build().unwrap();
        assert_eq!(model.parts[0].indices.len(), original.pick_faces[0].as_ref().unwrap().indices.len());
    }

    #[test]
    fn thumbnail_refreshes_streamed_foliage_alpha_without_an_active_placement() {
        let (world, mut scene, item, _) = fixture();
        let image = Uuid::from_u128(999_402);
        scene.arrange_preview.templates.get_mut(&item).unwrap().faces[0].maps[0] = image;
        let initial = Input::capture(&scene, &world, item).unwrap();
        assert_eq!(
            initial.input.unwrap().faces[0].material.flags[0] & (flags::ALPHA_MASK | flags::ALPHA_BLEND),
            0
        );
        scene
            .textures
            .register_local_image(image, 10, crate::scene::jobs::AlphaKind::Mask, true);
        let masked = Input::capture(&scene, &world, item).unwrap();
        assert_ne!(masked.revision, initial.revision);
        assert_ne!(masked.input.unwrap().faces[0].material.flags[0] & flags::ALPHA_MASK, 0);
        assert_eq!(
            scene.arrange_preview.templates[&item].faces[0].material.flags[0] & flags::ALPHA_MASK,
            0
        );
        scene
            .textures
            .register_local_image(image, 10, crate::scene::jobs::AlphaKind::Blend, true);
        let blended = Input::capture(&scene, &world, item).unwrap();
        assert_ne!(blended.input.unwrap().faces[0].material.flags[0] & flags::ALPHA_BLEND, 0);
    }

    #[test]
    fn thumbnail_get_rechecks_inventory_rights_and_template_before_paint() {
        let (mut world, mut scene, item, _) = fixture();
        let mut thumbnails = Thumbnails::default();
        put_cached(&mut thumbnails, &scene, &world, item);
        assert!(thumbnails.get(&scene, &world, item).is_some());
        scene.arrange_preview.template_revision += 1;
        assert!(
            thumbnails.get(&scene, &world, item).is_none(),
            "replaced templates require content revalidation"
        );
        put_cached(&mut thumbnails, &scene, &world, item);
        let original = world.inventory.items.remove(&item).unwrap();
        assert!(
            thumbnails.get(&scene, &world, item).is_none(),
            "no stale paint before the retirement/update pass"
        );
        world.inventory.items.insert(item, original.clone());
        scene.arrange_preview.revision = Some(world.inventory.items.revision());
        assert!(
            thumbnails.get(&scene, &world, item).is_none(),
            "an inventory write invalidates the old token"
        );
        put_cached(&mut thumbnails, &scene, &world, item);
        let mut locked = original;
        locked.owner_mask &= !crate::world::inventory::actions::COPY;
        world.inventory.items.insert(item, locked);
        scene.arrange_preview.revision = Some(world.inventory.items.revision());
        assert!(Input::capture(&scene, &world, item).is_none());
        assert!(thumbnails.get(&scene, &world, item).is_none());
    }

    #[test]
    fn thumbnail_late_workers_cannot_restore_a_previous_account_model() {
        let (mut world, scene, item, _) = fixture();
        let mut thumbnails = Thumbnails::default();
        let ctx = egui::Context::default();
        let now = Instant::now();
        thumbnails.update(&scene, &world, &[], &ctx, now);
        let capture = Input::capture(&scene, &world, item).unwrap();
        thumbnails.pending.insert(item, 7);
        thumbnails
            .tx
            .send(Ready {
                item,
                request: 7,
                epoch: thumbnails.epoch,
                token: capture.token,
                revision: capture.revision,
                model: capture.input.unwrap().build(),
            })
            .unwrap();
        world.agent_id = Uuid::from_u128(999_401);
        thumbnails.update(&scene, &world, &[], &ctx, now + REFRESH);
        assert!(thumbnails.models.is_empty());
        assert!(thumbnails.pending.is_empty());
        assert!(thumbnails.get(&scene, &world, item).is_none());
    }
}

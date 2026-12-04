//! Stable inputs for rebuilding a verified Scene Builder preview. All draw ranges,
//! texture slots, bounds and GPU references are resolved in the current renderer.
use super::*;
use aurora_prim::{RawShape, SculptParams, VolumeParams};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct PreviewRecipe {
    // Older records cannot distinguish authored fallback-looking faces from
    // captures made before the server texture entry or material was applied.
    #[serde(default)]
    verified_appearance: bool,
    shapes: Vec<Shape>,
    faces: Vec<RecipeFace>,
    size: [f32; 3],
    rotation: [f32; 4],
    native_plant: bool,
}

#[derive(Clone, Serialize, Deserialize)]
enum Shape {
    Mesh(Uuid),
    Volume {
        #[serde(with = "WireShape")]
        raw: RawShape,
        sculpt: Option<(Uuid, u8)>,
        flexible: bool,
    },
    Tree {
        species: u8,
        lod: u8,
    },
}

// Use the same quantized fields as ObjectUpdate and the normal volume decoder.
#[derive(Serialize, Deserialize)]
#[serde(remote = "RawShape")]
struct WireShape {
    path_curve: u8,
    profile_curve: u8,
    path_begin: u16,
    path_end: u16,
    path_scale_x: u8,
    path_scale_y: u8,
    path_shear_x: u8,
    path_shear_y: u8,
    path_twist: i8,
    path_twist_begin: i8,
    path_radius_offset: i8,
    path_taper_x: i8,
    path_taper_y: i8,
    path_revolutions: u8,
    path_skew: i8,
    profile_begin: u16,
    profile_end: u16,
    profile_hollow: u16,
}

impl Shape {
    fn capture(key: GeomKey, template: &Template) -> Option<Self> {
        let shape = match key {
            GeomKey::Mesh { id, .. } => Self::Mesh(id),
            GeomKey::Tree { species, lod } => Self::Tree { species, lod },
            GeomKey::Prim { .. } | GeomKey::Flexible { .. } | GeomKey::Sculpt { .. } => {
                let params = template.shapes.get(&key)?;
                Self::Volume {
                    raw: params.to_raw(),
                    sculpt: params.sculpt.map(|s| (s.texture, s.sculpt_type)),
                    flexible: matches!(key, GeomKey::Flexible { .. }),
                }
            }
            _ => return None,
        };
        // A local, non-wire-representable shape retains the ordinary session preview.
        (shape.geometry()?.0 == key).then_some(shape)
    }

    fn geometry(&self) -> Option<(GeomKey, VolumeParams)> {
        Some(match self {
            Self::Mesh(id) if !id.is_nil() => (
                GeomKey::Mesh { id: *id, lod: 3 },
                VolumeParams {
                    sculpt: Some(SculptParams {
                        texture: *id,
                        sculpt_type: aurora_prim::params::LL_SCULPT_TYPE_MESH,
                    }),
                    ..Default::default()
                },
            ),
            Self::Tree { species, lod } if usize::from(*species) < aurora_prim::tree::TREE_SPECIES.len() && *lod < 4 => (
                GeomKey::Tree {
                    species: *species,
                    lod: *lod,
                },
                VolumeParams::default(),
            ),
            Self::Volume { raw, sculpt, flexible } => {
                let mut params = raw.to_params();
                if let Some((texture, sculpt_type)) = sculpt {
                    if texture.is_nil() || *flexible || sculpt_type & aurora_prim::params::LL_SCULPT_TYPE_MASK > 4 {
                        return None;
                    }
                    params.sculpt = Some(SculptParams {
                        texture: *texture,
                        sculpt_type: *sculpt_type,
                    });
                }
                let hash = params.cache_key();
                let key = if *flexible {
                    GeomKey::Flexible {
                        id: Uuid::nil(),
                        hash,
                        lod: 3,
                    }
                } else if params.is_sculpt() {
                    GeomKey::Sculpt { hash, lod: 3 }
                } else {
                    GeomKey::Prim { hash, lod: 3 }
                };
                (key, params)
            }
            _ => return None,
        })
    }
}

const APPEARANCE_FLAGS: u32 =
    flags::FULLBRIGHT | flags::PBR | flags::PLANAR | flags::LEGACY_MAT | flags::EMISSIVE_MASK | flags::TEX_ANIM | flags::DOUBLE_SIDED;
const ANIMATION_BITS: u32 = 0x00ff_ffff;
// Same finite extent envelope as Scene Builder's saved measurements.
const LIMIT: f32 = 65_536.;

#[derive(Clone, Serialize, Deserialize)]
struct RecipeFace {
    shape: u16,
    index: u8,
    local: [[f32; 4]; 4],
    maps: [Uuid; 4],
    base_color: [f32; 4],
    emissive: [f32; 4],
    uv_st: [f32; 4],
    params: [f32; 4],
    mat_uv: [f32; 4],
    spec_uv: [f32; 4],
    legacy: [f32; 4],
    spec_color: [f32; 4],
    flags: u32,
    anim_mode: u32,
    anim: [u32; 4],
    anim_xf: [f32; 4],
    te_alpha: f32,
    repeats: f32,
    pbr_alpha: Option<u8>,
    legacy_alpha: Option<u8>,
    legacy_glare: bool,
    two_sided: bool,
    glow: bool,
}

impl RecipeFace {
    fn capture(f: &Face, shape: u16) -> Option<Self> {
        let m = &f.material;
        // Generated bump normals and renderer-only faces have no persistent asset identity.
        if !f.draw.bump_height_source.is_nil()
            || f.draw.layer.is_some()
            || f.draw.system.is_some()
            || m.flags[0] & !(APPEARANCE_FLAGS | flags::ALPHA_MASK | flags::ALPHA_BLEND) != 0
        {
            return None;
        }
        let mut anim = m.anim;
        if f32::from_bits(anim[3]) != 0. {
            // A running flipbook gets a fresh epoch. Rate-zero animations store their frozen position.
            anim[0] = 0;
        }
        Some(Self {
            shape,
            index: f.draw.te_index,
            local: f.local.to_cols_array_2d(),
            maps: f.maps,
            base_color: m.base_color,
            emissive: m.emissive,
            uv_st: m.uv_st,
            params: m.params,
            mat_uv: m.mat_uv,
            spec_uv: m.spec_uv,
            legacy: m.legacy,
            spec_color: m.spec_color,
            flags: m.flags[0] & APPEARANCE_FLAGS,
            anim_mode: m.flags[3] & ANIMATION_BITS,
            anim,
            anim_xf: m.anim_xf,
            te_alpha: f.draw.te_alpha,
            repeats: f.draw.repeats,
            pbr_alpha: f.draw.pbr_alpha,
            legacy_alpha: f.draw.legacy_alpha,
            legacy_glare: f.draw.legacy_glare,
            two_sided: f.draw.two_sided,
            glow: f.draw.glow,
        })
    }

    fn resembles_unresolved_material(&self) -> bool {
        if self.base_color != [1.; 4] || self.maps[1..].iter().any(|id| !id.is_nil()) {
            return false;
        }
        if self.pbr_alpha.is_some() {
            // The standard pending glTF material is opaque white, fully metallic,
            // fully rough, and has neither a base texture nor an emissive factor.
            self.maps[0].is_nil()
                && self.pbr_alpha == Some(0)
                && !self.two_sided
                && self.params[1..] == [1., 1., 0.5]
                && self.emissive[..3] == [0.; 3]
        } else {
            self.maps[0] == aurora_prim::te::DEFAULT_TEXTURE
                && self.legacy_alpha.is_none()
                && self.flags & (flags::FULLBRIGHT | flags::PLANAR | flags::LEGACY_MAT) == 0
                && self.uv_st == [1., 1., 0., 0.]
                && self.emissive == [0.; 4]
        }
    }

    fn valid(&self, shapes: usize) -> bool {
        usize::from(self.shape) < shapes
            && self.flags & !APPEARANCE_FLAGS == 0
            && self.anim_mode & !ANIMATION_BITS == 0
            && self.pbr_alpha.is_none_or(|v| v <= 2)
            && self.legacy_alpha.is_none_or(|v| v <= 3)
            && (0.0..=LIMIT).contains(&self.repeats)
            && (0.0..=1.).contains(&self.te_alpha)
            && self.local.iter().all(|axis| axis.iter().all(|v| v.abs() <= LIMIT))
            && self.local[..3].iter().all(|axis| axis[3].abs() < 1e-5)
            && (self.local[3][3] - 1.).abs() < 1e-5
            && [
                self.base_color,
                self.emissive,
                self.uv_st,
                self.params,
                self.mat_uv,
                self.spec_uv,
                self.legacy,
                self.spec_color,
                self.anim_xf,
            ]
            .iter()
            .flatten()
            .all(|v| v.abs() <= LIMIT)
            && self.anim.iter().all(|v| f32::from_bits(*v).abs() <= LIMIT)
    }

    fn draw_record(&self, clock: u32, slots: [u32; 4], tie: u32) -> DrawRecord {
        let mut anim = self.anim;
        if f32::from_bits(anim[3]) != 0. {
            anim[0] = clock;
        }
        preview_material(DrawRecord {
            base_color: self.base_color,
            emissive: self.emissive,
            uv_st: self.uv_st,
            params: self.params,
            mat_uv: self.mat_uv,
            spec_uv: self.spec_uv,
            legacy: self.legacy,
            spec_color: self.spec_color,
            flags: [self.flags, 0, 0, self.anim_mode],
            anim,
            anim_xf: self.anim_xf,
            tex: slots,
            identity: [tie, 0, 0, 0],
            ..Default::default()
        })
    }
}

impl PreviewRecipe {
    pub(crate) fn can_restore(&self) -> bool {
        self.valid() && (self.verified_appearance || !self.faces.iter().any(RecipeFace::resembles_unresolved_material))
    }

    pub(crate) fn valid(&self) -> bool {
        !self.shapes.is_empty()
            && self.shapes.len() <= self.faces.len()
            && self.faces.len() <= MAX_TEMPLATE_FACES
            && self.shapes.iter().all(|s| s.geometry().is_some())
            && self.faces.iter().all(|f| f.valid(self.shapes.len()))
            && self.size.iter().all(|v| *v > 0. && *v <= LIMIT)
            && Quat::from_array(self.rotation).is_normalized()
    }

    pub(super) fn capture(t: &Template, scene: &Scene) -> Option<Self> {
        if !t.persistable {
            return None;
        }
        let (size, rotation) = t.authored?;
        let mut recipe = Self {
            verified_appearance: true,
            shapes: Vec::new(),
            faces: Vec::with_capacity(t.faces.len()),
            size: size.to_array(),
            rotation: rotation.to_array(),
            native_plant: t.native_plant,
        };
        let mut indices = HashMap::new();
        for face in &t.faces {
            if face.maps.iter().any(|id| scene.textures.is_local(id)) {
                return None;
            }
            let shape = match indices.get(&face.geometry) {
                Some(idx) => *idx,
                None => {
                    let shape = Shape::capture(face.geometry, t)?;
                    let idx = u16::try_from(recipe.shapes.len()).ok()?;
                    recipe.shapes.push(shape);
                    indices.insert(face.geometry, idx);
                    idx
                }
            };
            recipe.faces.push(RecipeFace::capture(face, shape)?);
        }
        recipe.valid().then_some(recipe)
    }
}

// Own precisely one reference per geometry/texture while it streams. A partial
// restore can be cancelled before all inputs arrive (pack switch, logout, failure).
pub(super) struct Restore {
    recipe: Arc<PreviewRecipe>,
    geometry: HashSet<GeomKey>,
    textures: HashSet<Uuid>,
    started: Instant,
}

pub(super) enum Status {
    Pending,
    Failed,
    Ready(Box<Template>),
}

impl Restore {
    pub(super) fn new(recipe: Arc<PreviewRecipe>) -> Self {
        Self {
            recipe,
            geometry: HashSet::new(),
            textures: HashSet::new(),
            started: Instant::now(),
        }
    }

    pub(super) fn matches(&self, recipe: &Arc<PreviewRecipe>) -> bool {
        Arc::ptr_eq(&self.recipe, recipe)
    }

    pub(super) fn release(self, scene: &mut Scene) {
        for key in self.geometry {
            scene.geom_unref(key);
        }
        for id in self.textures {
            scene.textures.release(&id);
        }
    }

    fn want_texture(&mut self, scene: &mut Scene, renderer: &mut Renderer, id: Uuid) {
        if !id.is_nil() && self.textures.insert(id) {
            scene.textures.acquire(renderer, id, TexSource::Asset);
        }
    }

    pub(super) fn advance(&mut self, scene: &mut Scene, renderer: &mut Renderer, item: Uuid) -> Status {
        if self.started.elapsed() > Duration::from_secs(20) {
            return Status::Failed;
        }
        let recipe = self.recipe.clone();
        let mut ready = true;
        for shape in &recipe.shapes {
            let Some((key, params)) = shape.geometry() else {
                return Status::Failed;
            };
            if let GeomKey::Sculpt { .. } = key
                && let Some(s) = params.sculpt
            {
                self.want_texture(scene, renderer, s.texture);
                scene.textures.want_sculpt(&s.texture);
                if scene.textures.is_unavailable(&s.texture) {
                    return Status::Failed;
                }
            }
            let arrived = scene.request_volume_geom(key, params, super::super::MeshNeed { px: 512., own: false });
            if scene.geoms.contains_key(&key) && self.geometry.insert(key) {
                scene.geom_ref(key);
            }
            if scene.geom_failed(&key) {
                return Status::Failed;
            }
            if let GeomKey::Mesh { id, .. } = key
                && arrived
                && scene.arrange_high_mesh_lod(&id) != Some(true)
            {
                return Status::Failed;
            }
            ready &= arrived;
        }
        for face in &recipe.faces {
            for id in face.maps {
                self.want_texture(scene, renderer, id);
            }
            // Texture downloads, including retrying base maps, never invalidate
            // a verified recipe or cause another simulator sample to be rezzed.
            request_preview_maps(&mut scene.textures, &face.maps, face.repeats);
        }
        if !ready {
            return Status::Pending;
        }
        let Some(mut template) = recipe.assemble(scene, item, renderer.anim_clock().ms(Instant::now())) else {
            return Status::Failed;
        };
        // Transfer the pending pins, including a sculpt's height map, to the finished template.
        template.geometry = std::mem::take(&mut self.geometry);
        template.textures = std::mem::take(&mut self.textures);
        Status::Ready(Box::new(template))
    }
}

impl PreviewRecipe {
    pub(super) fn assemble(&self, scene: &Scene, item: Uuid, clock: u32) -> Option<Template> {
        let mut template = Template {
            last_use: scene.frame,
            texture_generation: scene.textures.generation,
            min: Vec3::splat(f32::INFINITY),
            max: Vec3::splat(f32::NEG_INFINITY),
            authored: Some((Vec3::from(self.size), Quat::from_array(self.rotation))),
            native_plant: self.native_plant,
            ..Default::default()
        };
        // Compute each shape key once; a linked mesh may contribute many faces.
        let shapes: Vec<_> = self.shapes.iter().map(Shape::geometry).collect::<Option<_>>()?;
        for (i, f) in self.faces.iter().enumerate() {
            let &(key, params) = shapes.get(usize::from(f.shape))?;
            let geom = scene.geom_ready(&key)?;
            let alloc = geom.faces.get(usize::from(f.index)).and_then(Option::as_ref)?;
            let mut slots = DrawRecord::default().tex;
            for (ch, id) in f.maps.iter().enumerate().filter(|(_, id)| !id.is_nil()) {
                slots[ch] = scene.textures.arrange_map_slot(id, ch);
            }
            let tie = aurora_render::oit_tie(*item.as_bytes(), i as u32);
            let mut record = f.draw_record(clock, slots, tie);
            let mut draw = FaceDraw {
                te_index: f.index,
                record: 0,
                cmd: DrawCmd {
                    record: 0,
                    first_index: alloc.index_offset,
                    index_count: alloc.index_count,
                    base_vertex: alloc.vertex_offset as i32,
                    bounds: [0.; 4],
                },
                base_slot: slots[0],
                tex_id: f.maps[0],
                aux_tex: [f.maps[1], f.maps[2], f.maps[3]],
                bump_height_source: Uuid::nil(),
                te_alpha: f.te_alpha,
                alpha_cutoff: record.params[3],
                pbr_alpha: f.pbr_alpha,
                legacy_alpha: f.legacy_alpha,
                legacy_glare: f.legacy_glare,
                two_sided: f.two_sided,
                repeats: f.repeats,
                glow: f.glow,
                pass: Pass::Hidden,
                glow_pool: false,
                rez_glow: false,
                system: None,
                layer: None,
                first_person_hidden: false,
            };
            (draw.pass, draw.glow_pool) =
                super::super::face_mode(&draw, &scene.textures.alpha_by_slot, &scene.textures.alpha_channel_by_slot, true);
            record.flags[0] |= draw.pass.record_flags();
            if let Some(rank) = super::super::face_layer_rank(&draw, true) {
                record.set_layer_rank(rank);
            }
            if !matches!(key, GeomKey::Tree { .. }) {
                template.shapes.insert(key, params);
            }
            template.static_flex |= matches!(key, GeomKey::Flexible { .. });
            template.push_face(&draw, key, key, &geom, record, Mat4::from_cols_array_2d(&f.local), f.maps)?;
        }
        Some(template)
    }
}

#[cfg(test)]
pub(crate) fn fixture() -> PreviewRecipe {
    let f = RecipeFace {
        shape: 0,
        index: 0,
        local: Mat4::IDENTITY.to_cols_array_2d(),
        maps: [Uuid::nil(); 4],
        base_color: [1.; 4],
        emissive: [0.; 4],
        uv_st: [1., 1., 0., 0.],
        params: [0., 0., 0.8, 0.5],
        mat_uv: [1., 1., 0., 0.],
        spec_uv: [1., 1., 0., 0.],
        legacy: [0.; 4],
        spec_color: [1., 1., 1., 0.],
        flags: 0,
        anim_mode: 0,
        anim: [0; 4],
        anim_xf: [0.; 4],
        te_alpha: 1.,
        repeats: 1.,
        pbr_alpha: None,
        legacy_alpha: None,
        legacy_glare: false,
        two_sided: false,
        glow: false,
    };
    PreviewRecipe {
        verified_appearance: true,
        shapes: vec![Shape::Volume {
            raw: VolumeParams::default().to_raw(),
            sculpt: None,
            flexible: false,
        }],
        faces: vec![f],
        size: [1.; 3],
        rotation: Quat::IDENTITY.to_array(),
        native_plant: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verified_recipe_uses_streaming_placeholders_without_cosmetic_pixels() {
        let (_, mut scene, member, _) = crate::scene::picking::tests::scene_with_two_objects();
        let mut saved = fixture();
        let maps = [81, 82, 83, 84].map(Uuid::from_u128);
        saved.faces[0].maps = maps;
        let key = scene.gpu[member].geom.unwrap();
        let geometry = scene.geoms.remove(&key).unwrap();
        scene.geoms.insert(saved.shapes[0].geometry().unwrap().0, geometry);
        assert!(saved.can_restore());
        assert!(!scene.textures.arrange_base_ready(&maps[0]));
        request_preview_maps(&mut scene.textures, &maps, 1.);
        let template = saved
            .assemble(&scene, Uuid::from_u128(80), 0)
            .expect("geometry and assignments are sufficient");
        assert_eq!(template.faces[0].maps, maps, "retain every real UUID for subsequent streaming");
        assert_eq!(template.faces[0].material.tex[0], aurora_render::textures::PLACEHOLDER);
        assert_eq!(template.faces[0].material.tex[1], aurora_render::textures::FLAT_NORMAL);
        assert_eq!(template.textures, HashSet::from(maps));
        scene.textures.test_missing(maps[0]);
        assert!(
            saved.assemble(&scene, Uuid::from_u128(80), 0).is_some(),
            "a failed image does not invalidate the recipe"
        );
    }

    #[test]
    fn older_recipes_with_indeterminate_draws_are_verified_again() {
        let mut old_json = serde_json::to_value(fixture()).unwrap();
        old_json.as_object_mut().unwrap().remove("verified_appearance");
        let mut saved: PreviewRecipe = serde_json::from_value(old_json).unwrap();
        saved.faces[0].maps[0] = aurora_prim::te::BLANK_TEXTURE;
        assert!(saved.can_restore(), "the simulator-authored blank texture is distinct");
        saved.faces[0].maps[0] = Uuid::new_v4();
        assert!(saved.can_restore(), "old textured caches remain usable");

        let mut fallback = saved.faces[0].clone();
        fallback.maps[0] = aurora_prim::te::DEFAULT_TEXTURE;
        saved.faces.push(fallback);
        assert!(!saved.can_restore(), "one unresolved face can spoil a linked object");
        let face = &mut saved.faces[1];
        face.maps[0] = Uuid::nil();
        face.flags = flags::PBR;
        face.params = [0., 1., 1., 0.5];
        face.pbr_alpha = Some(0);
        assert!(!saved.can_restore(), "an unresolved default glTF draw also needs recapture");
        saved.faces[1].base_color[0] = 0.4;
        assert!(saved.can_restore(), "a distinctive color-only material is valid");
        saved.faces[1].base_color[0] = 1.;
        saved.verified_appearance = true;
        let new: PreviewRecipe = serde_json::from_value(serde_json::to_value(saved).unwrap()).unwrap();
        assert!(new.can_restore(), "verified intentional defaults survive the next session");
    }

    #[test]
    fn arrange_recipe_restores_cpu_appearance_and_uses_current_draw_ranges() {
        let (_, mut scene, member, _) = crate::scene::picking::tests::scene_with_two_objects();
        let mut saved = fixture();
        let face = &mut saved.faces[0];
        face.maps[0] = aurora_prim::te::BLANK_TEXTURE;
        face.local = Mat4::from_translation(Vec3::Y * 4.).to_cols_array_2d();
        face.flags = flags::PBR | flags::TEX_ANIM;
        face.pbr_alpha = Some(2);
        face.params[3] = 0.42;
        face.anim = [0, 0, 8.0f32.to_bits(), 4.0f32.to_bits()];
        face.anim_mode = 0x040801;
        let mut child = face.clone();
        child.local = Mat4::from_translation(Vec3::new(-2., 3., 1.)).to_cols_array_2d();
        child.base_color = [0.25, 0.5, 0.75, 1.];
        child.maps[0] = Uuid::from_u128(888);
        saved.faces.push(child);
        let item = Uuid::from_u128(101);
        let original_key = scene.gpu[member].geom.unwrap();
        let (wire_key, _) = saved.shapes[0].geometry().unwrap();
        // No world donor or original GPU allocation is available in this scene.
        let mut resident = scene.geoms.remove(&original_key).unwrap();
        if let super::super::super::GeomState::Ready(geom) = &mut resident.state {
            let alloc = Arc::get_mut(geom).unwrap().faces[0].as_mut().unwrap();
            alloc.index_offset = 677;
            alloc.vertex_offset = 259;
        }
        scene.geoms.insert(wire_key, resident);
        let roundtrip: PreviewRecipe = serde_json::from_slice(&serde_json::to_vec(&saved).unwrap()).unwrap();
        assert!(roundtrip.valid());
        let mut restored = roundtrip.assemble(&scene, item, 19).unwrap();
        let face = &restored.faces[0];
        assert_eq!(face.draw.cmd.first_index, 677);
        assert_eq!(face.draw.cmd.base_vertex, 259);
        assert_eq!(face.material.params[3], 0.42);
        assert_eq!(face.material.tex[1], aurora_render::textures::FLAT_NORMAL);
        assert_ne!(face.material.flags[0] & flags::ALPHA_MASK, 0);
        assert_eq!(face.material.anim[0], 19);
        assert_eq!(face.material.anchor(), None);
        assert_eq!(face.local.w_axis.y, 4.);
        let child = &restored.faces[1];
        assert_eq!(child.geometry, face.geometry);
        assert_eq!(child.local.w_axis.truncate(), Vec3::new(-2., 3., 1.));
        assert_eq!(child.material.base_color, [0.25, 0.5, 0.75, 1.]);
        assert_eq!(child.maps[0], Uuid::from_u128(888));
        assert!(
            PreviewRecipe::capture(&restored, &scene).is_none(),
            "a passive donor is session-only"
        );
        restored.persistable = true;
        let recaptured = PreviewRecipe::capture(&restored, &scene).expect("verified sample");
        assert_eq!(recaptured.faces[0].anim[0], 0, "forget the previous renderer's clock");
        restored.faces[0].draw.bump_height_source = item;
        assert!(
            PreviewRecipe::capture(&restored, &scene).is_none(),
            "a generated map cannot request an asset by its synthetic id"
        );
        // An invalid face number on a new mesh cannot produce a partial template.
        let mut missing_face = saved.faces[0].clone();
        missing_face.index = 99;
        saved.faces.push(missing_face);
        assert!(saved.assemble(&scene, item, 22).is_none());
    }

    #[test]
    fn arrange_recipe_rejects_unrepresentable_shapes_materials_and_invalid_links() {
        let mut recipe = fixture();
        recipe.faces[0].local[3][0] = f32::MAX;
        assert!(!recipe.valid());
        recipe.faces[0].local = Mat4::IDENTITY.to_cols_array_2d();
        recipe.faces[0].local[1][3] = 5.;
        assert!(!recipe.valid());
        recipe.faces[0].local = Mat4::IDENTITY.to_cols_array_2d();
        recipe.faces[0].shape = 1;
        assert!(!recipe.valid());
        recipe.faces[0].shape = 0;
        recipe.faces[0].flags = flags::SKINNED;
        assert!(!recipe.valid());
        recipe.faces[0].flags = 0;
        recipe.shapes[0] = Shape::Mesh(Uuid::nil());
        assert!(!recipe.valid());
        assert!(
            Shape::capture(
                GeomKey::Grass {
                    id: Uuid::from_u128(88),
                    hash: 12
                },
                &Template::default()
            )
            .is_none()
        );
    }
}

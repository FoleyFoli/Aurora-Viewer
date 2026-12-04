//! Compare already received appearances without downloading pixels or rezzing
//! candidates. A match selects the resident's eligible inventory original only.
use super::*;
use sha2::{Digest, Sha256};

type Signature = [u8; 32];

const MATERIAL_FLAGS: u32 =
    flags::FULLBRIGHT | flags::PBR | flags::PLANAR | flags::LEGACY_MAT | flags::EMISSIVE_MASK | flags::TEX_ANIM | flags::DOUBLE_SIDED;

struct AppearanceFace<'a> {
    geometry: GeomKey,
    draw: &'a FaceDraw,
    material: &'a DrawRecord,
    local: Mat4,
    maps: [Uuid; 4],
}

fn numbers(hash: &mut Sha256, values: impl IntoIterator<Item = f32>) -> Option<()> {
    for value in values {
        if !value.is_finite() || value.abs() > 65_536. {
            return None;
        }
        // Network transform quantisation must not turn a moved or uniformly
        // resized instance into a different asset. Image bytes never enter this.
        hash.update(((f64::from(value) * 10_000.).round() as i64).to_le_bytes());
    }
    Some(())
}

fn face_signature(face: AppearanceFace<'_>, normalize: Mat4) -> Option<Signature> {
    let mut hash = Sha256::new();
    match face.geometry {
        GeomKey::Prim { hash: shape, .. } => {
            hash.update([0]);
            hash.update(shape.to_le_bytes());
        }
        GeomKey::Flexible { hash: shape, .. } => {
            hash.update([1]);
            hash.update(shape.to_le_bytes());
        }
        GeomKey::Sculpt { hash: shape, .. } => {
            hash.update([2]);
            hash.update(shape.to_le_bytes());
        }
        GeomKey::Mesh { id, .. } => {
            hash.update([3]);
            hash.update(id.as_bytes());
        }
        GeomKey::Tree { species, .. } => hash.update([4, species]),
        _ => return None,
    }
    hash.update([face.draw.te_index]);
    for map in face.maps {
        hash.update(map.as_bytes());
    }
    numbers(&mut hash, (normalize * face.local).to_cols_array())?;
    let m = face.material;
    numbers(
        &mut hash,
        [
            m.base_color,
            m.emissive,
            m.uv_st,
            m.params,
            m.mat_uv,
            m.spec_uv,
            m.legacy,
            m.spec_color,
            m.anim_xf,
        ]
        .into_iter()
        .flatten(),
    )?;
    let mut animation = m.anim.map(f32::from_bits);
    if animation[3] != 0. {
        animation[0] = 0.;
    }
    numbers(&mut hash, animation)?;
    numbers(&mut hash, [face.draw.te_alpha, face.draw.repeats])?;
    hash.update((m.flags[0] & MATERIAL_FLAGS).to_le_bytes());
    hash.update((m.flags[3] & 0x00ff_ffff).to_le_bytes());
    hash.update([
        face.draw.pbr_alpha.unwrap_or(u8::MAX),
        face.draw.legacy_alpha.unwrap_or(u8::MAX),
        u8::from(face.draw.two_sided),
        u8::from(face.draw.glow && !face.draw.rez_glow),
        u8::from(face.draw.legacy_glare),
    ]);
    Some(hash.finalize().into())
}

fn finish(mut faces: Vec<Signature>) -> Option<Signature> {
    if faces.is_empty() || faces.len() > MAX_TEMPLATE_FACES {
        return None;
    }
    // Link UUIDs and packet arrival order change on every rez. Preserve face
    // assignments and relative transforms, but not that incidental ordering.
    faces.sort_unstable();
    let mut hash = Sha256::new();
    hash.update((faces.len() as u32).to_le_bytes());
    for face in faces {
        hash.update(face);
    }
    Some(hash.finalize().into())
}

fn template_signature(template: &Template) -> Option<Signature> {
    let size = template.authored?.0.max_element();
    if !size.is_finite() || size <= 0. {
        return None;
    }
    let normalize = Mat4::from_scale(Vec3::splat(size.recip()));
    finish(
        template
            .faces
            .iter()
            .map(|face| {
                face_signature(
                    AppearanceFace {
                        geometry: face.geometry,
                        draw: &face.draw,
                        material: &face.material,
                        local: face.local,
                        maps: face.maps,
                    },
                    normalize,
                )
            })
            .collect::<Option<_>>()?,
    )
}

impl Scene {
    fn sampled_appearance_signature(&self, renderer: &Renderer, world: &World, root: Uuid) -> Option<Signature> {
        let index = world.objects.index_of_uuid(&root)?;
        let object = world.objects.get(index)?;
        if object.parent_id != 0 || object.is_avatar() {
            return None;
        }
        let now = Instant::now();
        let (position, rotation, false) = self.xf_cache.get(index).or_else(|| Self::object_transform(world, index, now, 0))? else {
            return None;
        };
        let size = self
            .placement
            .scale(index, root)
            .unwrap_or_else(|| object.visual_scale_at(now))
            .max_element();
        if !size.is_finite() || size <= 0. {
            return None;
        }
        let to_local = Mat4::from_scale(Vec3::splat(size.recip())) * Mat4::from_rotation_translation(rotation, position).inverse();
        let mut faces = Vec::new();
        for index in crate::build::family(world, index) {
            let object = world.objects.get(index)?;
            let gpu = self.gpu.get(index)?;
            // Reading a visible appearance for comparison grants neither a
            // cache donor nor permission to copy that object's asset or content.
            if gpu.rigged
                || gpu.hidden
                || gpu.unseen
                || gpu.parcel_hidden
                || gpu.rlva_hidden
                || gpu.rlva_silhouette
                || object.shape_dirty
                || object.material_dirty
                || object.render.needs_records
                || !gpu.geometry_built()
                || self.arrange_material_pending(object, gpu).is_some()
            {
                return None;
            }
            let geometry = gpu.geom?;
            for face in &gpu.faces {
                if face.pass == Pass::Hidden || face.fully_transparent() || face.water_exclusion() {
                    continue;
                }
                if faces.len() == MAX_TEMPLATE_FACES {
                    return None;
                }
                let material = renderer.records.get(face.record)?;
                let mut local = Mat4::from_cols_array_2d(&material.model);
                if let Some(anchor) = material.anchor() {
                    local = Mat4::from_cols_array_2d(self.palettes.get(anchor as usize)?) * local;
                }
                faces.push(face_signature(
                    AppearanceFace {
                        geometry,
                        draw: face,
                        material,
                        local,
                        maps: [face.tex_id, face.aux_tex[0], face.aux_tex[1], face.aux_tex[2]],
                    },
                    to_local,
                )?);
            }
        }
        finish(faces)
    }

    pub(super) fn resolve_arrange_sample(&self, renderer: &Renderer, world: &mut World, tool: &mut BuildTool) {
        let Some((root, candidates)) = tool.arrange_sample_match_request(world) else {
            return;
        };
        if world.rlva.camera_texture().is_some() {
            tool.arrange_sample_cancel();
            return;
        }
        // Matching precedes this frame's template-retirement pass. Do not let
        // an overwritten inventory original borrow its previous appearance.
        let changed = self
            .arrange_preview
            .revision
            .and_then(|revision| world.inventory.items.changed_since(revision).map(|ids| ids.collect::<HashSet<_>>()));
        let changed = changed.as_ref();
        let wanted = self.sampled_appearance_signature(renderer, world, root);
        let matches: HashSet<_> = wanted
            .into_iter()
            .flat_map(|wanted| {
                candidates.iter().filter_map(move |id| {
                    if changed.is_none_or(|changed| changed.contains(id)) {
                        return None;
                    }
                    self.arrange_preview
                        .templates
                        .get(id)
                        .filter(|template| *template.appearance_signature.get_or_init(|| template_signature(template)) == Some(wanted))
                        .map(|_| *id)
                })
            })
            .collect();
        tool.finish_arrange_sample_match(world, root, &matches);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn template() -> Template {
        let (_, mut scene, member, _) = crate::scene::picking::tests::scene_with_two_objects();
        let key = scene.gpu[member].geom.unwrap();
        let geometry = scene.geoms.remove(&key).unwrap();
        scene.geoms.insert(
            GeomKey::Prim {
                hash: aurora_prim::VolumeParams::default().cache_key(),
                lod: 3,
            },
            geometry,
        );
        super::super::recipe::fixture().assemble(&scene, Uuid::from_u128(50), 0).unwrap()
    }

    #[test]
    fn appearance_matching_uses_face_uuids_tints_and_mapping_without_pixels() {
        let mut sample = template();
        let original = template_signature(&sample).unwrap();
        sample.faces[0].maps[0] = Uuid::from_u128(51);
        assert_ne!(template_signature(&sample), Some(original));
        let textured = template_signature(&sample).unwrap();
        sample.faces[0].material.base_color[0] = 0.25;
        assert_ne!(template_signature(&sample), Some(textured));
        sample.faces[0].material.base_color[0] = 1.;
        sample.faces[0].material.uv_st[0] = 2.;
        assert_ne!(template_signature(&sample), Some(textured));
    }

    #[test]
    fn appearance_matching_ignores_uniform_size_and_pixel_driven_alpha_classification() {
        let mut sample = template();
        let original = template_signature(&sample).unwrap();
        sample.authored.as_mut().unwrap().0 *= 3.;
        for face in &mut sample.faces {
            face.local = Mat4::from_scale(Vec3::splat(3.)) * face.local;
            face.material.flags[0] |= flags::ALPHA_MASK | flags::ALPHA_BLEND;
        }
        assert_eq!(template_signature(&sample), Some(original));
        sample.faces[0].local = Mat4::from_scale(Vec3::new(2., 1., 1.)) * sample.faces[0].local;
        assert_ne!(template_signature(&sample), Some(original));
    }

    #[test]
    fn appearance_matching_ignores_link_order_but_keeps_every_face() {
        let a = [1; 32];
        let b = [2; 32];
        assert_eq!(finish(vec![a, b]), finish(vec![b, a]));
        assert_ne!(finish(vec![a, b]), finish(vec![a, a]));
        assert_ne!(finish(vec![a, b]), finish(vec![a]));
        assert_eq!(finish(Vec::new()), None);
    }
}

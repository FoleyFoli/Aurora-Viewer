use super::*;
use crate::scene::picking::tests::indexed_scene_with_two_objects;

fn image(values: &[u8]) -> Arc<aurora_render::preview::Image> {
    Arc::new(aurora_render::preview::Image {
        size: [values.len() as u32, 1],
        rgba: values.iter().flat_map(|&a| [255, 255, 255, a]).collect::<Vec<_>>().into(),
    })
}

fn target(world: &World, scene: &Scene, masks: &mut PlacementMasks, u: f32, stacked: bool) -> Option<(usize, f32)> {
    let ray = (Vec3::new(0.0, u - 0.5, 50.0), Vec3::X);
    let mut nearest = None;
    scene.placer_faces(world, ray, 100.0, stacked, &mut Vec::new(), None, masks, |idx, t, _| {
        if nearest.is_none_or(|(_, best)| t < best) {
            nearest = Some((idx, t));
        }
    });
    nearest
}

#[test]
fn blended_panels_are_continuous_and_material_cutouts_use_their_cutoff() {
    let (world, mut scene, front, back) = indexed_scene_with_two_objects();
    let tex = Uuid::from_u128(7681);
    scene.textures.set_local_pixels(tex, image(&[0, 60, 128, 255]));
    let mut masks = PlacementMasks::default();
    for (pass, pbr, legacy) in [
        (Pass::Blend, Some(1), None),
        (Pass::Blend, None, Some(legacy_mat::alpha_mode::BLEND)),
        (Pass::Mask, Some(2), None),
        (Pass::Mask, None, Some(legacy_mat::alpha_mode::MASK)),
        (Pass::Mask, None, None),
        (Pass::Opaque, Some(0), None),
    ] {
        let draw = &mut scene.gpu[front].faces[0];
        draw.tex_id = tex;
        draw.pass = pass;
        draw.pbr_alpha = pbr;
        draw.legacy_alpha = legacy;
        draw.alpha_cutoff = 128.0 / 255.0;
        for _ in 0..4 {
            for (u, visible) in [(0.125, false), (0.375, false), (0.625, true), (0.875, true)] {
                let expected = if pass == Pass::Mask && !visible { back } else { front };
                for stacked in [false, true] {
                    assert_eq!(target(&world, &scene, &mut masks, u, stacked).unwrap().0, expected);
                }
            }
        }
    }
    let draw = &mut scene.gpu[front].faces[0];
    draw.pass = Pass::Mask;
    draw.pbr_alpha = Some(2);
    draw.te_alpha = 0.49;
    assert_eq!(target(&world, &scene, &mut masks, 0.875, false).unwrap().0, back);
    scene.gpu[front].faces[0].alpha_cutoff = 0.0;
    assert_eq!(target(&world, &scene, &mut masks, 0.125, false).unwrap().0, front);
    scene.gpu[front].faces[0].pass = Pass::Hidden;
    assert_eq!(target(&world, &scene, &mut masks, 0.875, false).unwrap().0, back);
}

#[test]
fn folded_mask_searches_later_triangles_of_the_same_material() {
    let (world, mut scene, front, _) = indexed_scene_with_two_objects();
    let tex = Uuid::from_u128(7682);
    scene.textures.set_local_pixels(tex, image(&[0, 255]));
    let source = scene.geom_ready(&scene.gpu[front].geom.unwrap()).unwrap();
    let original = source.pick_faces[0].as_ref().unwrap();
    let mut positions = original.positions.clone();
    positions.extend(original.positions.iter().map(|p| [p[0] + 0.5, p[1], p[2]]));
    let mut indices = original.indices.clone();
    indices.extend(original.indices.iter().map(|i| i + 4));
    let mut uvs = vec![[0.25, 0.5]; 4];
    uvs.extend([[0.75, 0.5]; 4]);
    let mesh = GeomKey::Prim { hash: 7682, lod: 0 };
    scene.geoms.insert(
        mesh,
        GeomEntry {
            refs: 1,
            zero_since: 0,
            state: GeomState::Ready(Arc::new(GpuGeom {
                faces: source.faces.clone(),
                min: source.min,
                max: source.max,
                joint_bounds: Vec::new(),
                pick_faces: vec![Some(PickFace::new(positions, uvs, indices))],
            })),
        },
    );
    scene.gpu[front].geom = Some(mesh);
    let draw = &mut scene.gpu[front].faces[0];
    draw.tex_id = tex;
    draw.pass = Pass::Mask;
    draw.alpha_cutoff = 0.5;
    let mut masks = PlacementMasks::default();
    for _ in 0..32 {
        assert_eq!(target(&world, &scene, &mut masks, 0.5, false), Some((front, 3.0)));
    }
}

#[test]
fn missing_coverage_filters_and_local_reloads_share_the_placement_ray() {
    let (mut world, mut scene, front, back) = indexed_scene_with_two_objects();
    let tex = Uuid::from_u128(7683);
    let draw = &mut scene.gpu[front].faces[0];
    draw.tex_id = tex;
    draw.pass = Pass::Mask;
    draw.alpha_cutoff = 0.75;
    let mut masks = PlacementMasks::default();
    let mut hit = |world: &World, scene: &Scene| target(world, scene, &mut masks, 0.125, false).unwrap().0;
    for _ in 0..32 {
        assert_eq!(hit(&world, &scene), front);
    }
    scene.textures.set_local_pixels(tex, image(&[0, 0, 255, 255]));
    assert_eq!(hit(&world, &scene), back);
    let o = world.objects.get_mut(front).unwrap();
    Arc::make_mut(o.te.as_mut().unwrap()).faces[0].offset_s = 0.5;
    assert_eq!(hit(&world, &scene), front);
    scene.textures.set_local_pixels(tex, image(&[255, 255, 0, 0]));
    assert_eq!(hit(&world, &scene), back);
    scene.gpu[front].faces[0].pass = Pass::Blend;
    scene.gpu[front].faces[0].te_alpha = 0.;
    assert_eq!(hit(&world, &scene), back);
    scene.gpu[front].faces[0].te_alpha = 1.;
    scene.gpu[front].parcel_hidden = true;
    assert_eq!(hit(&world, &scene), back);
    scene.gpu[front].parcel_hidden = false;
    scene.gpu[front].unseen = true;
    assert_eq!(hit(&world, &scene), back);
}

#[test]
fn wrapped_bilinear_alpha_uses_top_down_decoder_rows_and_texel_centres() {
    let pixels = AlphaImage {
        size: [2, 2],
        alpha: vec![0, 128, 64, 255],
    };
    let sample = |u, v| pixels.at(Vec2::new(u, v)) * 255.0;
    assert_eq!(sample(0.25, 0.75), 0.0);
    assert_eq!(sample(0.75, 0.75), 128.0);
    assert_eq!(sample(0.25, 0.25), 64.0);
    assert_eq!(sample(1.75, -0.75), 255.0);
    assert_eq!(sample(0.5, 0.75), 64.0);
    assert_eq!(sample(0.0, 0.25), 159.5);
}

#[test]
fn arrange_stable_ground_skips_a_narrow_top_card_and_finds_bank_in_the_same_mesh() {
    use crate::scene::picking::SupportPick;
    let (world, mut scene, front, _) = indexed_scene_with_two_objects();
    let source = scene.geom_ready(&scene.gpu[front].geom.unwrap()).unwrap();
    let key = GeomKey::Prim { hash: 7684, lod: 0 };
    // A horizontal blade is the hard case: its normal alone looks like level ground.
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for (z, half_width) in [(0.35, 0.025), (0.0, 0.5)] {
        let i = vertices.len() as u16;
        vertices.extend([
            [-half_width, -0.5, z],
            [half_width, -0.5, z],
            [half_width, 0.5, z],
            [-half_width, 0.5, z],
        ]);
        indices.extend([i, i + 1, i + 2, i, i + 2, i + 3]);
    }
    scene.geoms.insert(
        key,
        GeomEntry {
            refs: 1,
            zero_since: 0,
            state: GeomState::Ready(Arc::new(GpuGeom {
                faces: source.faces.clone(),
                min: -Vec3::splat(0.5),
                max: Vec3::splat(0.5),
                joint_bounds: vec![],
                pick_faces: vec![Some(PickFace::new(vertices, vec![[0., 0.]; 8], indices))],
            })),
        },
    );
    scene.gpu[front].geom = Some(key);
    let (model, _) = scene.drawn_geometry(&world, front, Instant::now()).unwrap();
    let ray = (model.transform_point3(Vec3::Z), Vec3::NEG_Z);
    for (policy, height) in [(SupportPick::Exact, 0.35), (SupportPick::Stable, 0.)] {
        let mut picked = None;
        scene.placer_faces_excluding(
            &world,
            ray,
            4.,
            policy,
            &mut Vec::new(),
            |i| i != front,
            &mut PlacementMasks::default(),
            |_, distance, normal| picked = Some((ray.0 + ray.1 * distance, normal)),
        );
        let (point, normal) = picked.expect("surface");
        assert!(point.distance(model.transform_point3(Vec3::Z * height)) < 0.001);
        assert!(normal.z > 0.999);
    }
}

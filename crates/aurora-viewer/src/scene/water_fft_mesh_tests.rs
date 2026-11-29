use super::*;

fn tile(x: f32, y: f32, w: f32, h: f32, z: f32) -> Tile {
    Tile {
        origin: Vec3::new(x, y, z),
        size: Vec2::new(w, h),
        record: 0,
        mesh: None,
        patches: Vec::new(),
    }
}
fn fixture() -> Vec<Tile> {
    vec![
        tile(0.0, 0.0, 257.0, 319.0, 20.0),
        tile(257.0, 0.0, 255.0, 319.0, 20.0),
        tile(-1024.0, -1024.0, 2304.0, 2304.0, 20.0),
        tile(-16384.0, -16384.0, 32768.0, 32768.0, 20.0),
    ]
}
fn vertices(rect: Rect, q: usize) -> (Vec<Vertex>, Vec<u16>) {
    let (_, x, y) = mesh_axes(rect, q);
    mesh_vertices(rect, q, &x, &y)
}
fn edge(rect: Rect, q: usize, axis: usize, value: f32) -> Vec<f32> {
    let (v, _) = vertices(rect, q);
    let mut out: Vec<_> = v
        .into_iter()
        .filter(|v| (rect.origin[axis] + v.pos[axis] - value).abs() < 0.0001)
        // A dense tile adjoining an ordinary edge uses its parent vertices.
        .map(|v| rect.origin[1 - axis] + if rect.dense { v.uv[1 - axis] } else { v.pos[1 - axis] })
        .collect();
    out.sort_by(f32::total_cmp);
    out.dedup_by(|a, b| (*a - *b).abs() < 0.0001);
    out
}

#[test]
fn water_fft_mesh_partial_regions_void_slabs_coverage_and_bounds() {
    let tiles = owned_tiles(&fixture());
    for eye in [
        Vec3::new(0.0, 0.0, 22.0),
        Vec3::new(256.9, 318.9, 22.0),
        Vec3::new(-1024.1, -160.0, 22.0),
        Vec3::new(1280.1, 160.0, 22.0),
        Vec3::new(-5000.0, 5000.0, 100.0),
    ] {
        let p = plan(&tiles, eye);
        let area: f64 = p.iter().map(|r| f64::from(r.size.x) * f64::from(r.size.y)).sum();
        assert_eq!(area, 32768.0_f64.powi(2));
        assert!(p.len() < 512, "{}", p.len());
        assert!(p.iter().filter(|p| p.dense).count() <= MAX_DENSE_DRAWS);
        for (i, a) in p.iter().enumerate() {
            if a.active {
                assert!(a.size.cmple(Vec2::splat(64.0)).all());
            }
            for b in &p[i + 1..] {
                let overlap =
                    (a.origin.truncate() + a.size).min(b.origin.truncate() + b.size) - a.origin.truncate().max(b.origin.truncate());
                assert!(overlap.x <= 0.0 || overlap.y <= 0.0);
            }
        }
        for q in 0..4 {
            let mut unique = HashSet::new();
            let mut nv = 0;
            let mut nt = 0;
            let mut draw_vertices = 0;
            for r in &p {
                let (key, _, _) = mesh_axes(*r, q);
                let (v, i) = vertices(*r, q);
                assert!(v.len() <= 97 * 97 && v.len() <= u16::MAX as usize);
                assert!(i.iter().all(|x| usize::from(*x) < v.len()));
                draw_vertices += v.len();
                if unique.insert(key) {
                    nv += v.len();
                    nt += i.len() / 3;
                }
            }
            assert!(nv < 200_000 && draw_vertices < 1_200_000);
            eprintln!(
                "FFT budget q{q} eye{eye:?}: draws={} meshes={} resident_vertices={nv} resident_triangles={nt} draw_vertices={draw_vertices}",
                p.len(),
                unique.len()
            );
        }
    }
}

#[test]
fn water_fft_mesh_shared_edges_dense_partial_and_negative_coordinates() {
    let tiles = owned_tiles(&fixture());
    for eye in [
        Vec3::new(4.0, 4.0, 20.0),
        Vec3::new(252.0, 316.0, 20.0),
        Vec3::new(-60.0, -156.0, 20.0),
    ] {
        let p = plan(&tiles, eye);
        for q in 0..4 {
            for (i, a) in p.iter().enumerate().filter(|(_, a)| a.active) {
                for b in p[i + 1..].iter().filter(|b| b.active && b.origin.z == a.origin.z) {
                    for axis in 0..2 {
                        let endpoint = a.origin[axis] + a.size[axis];
                        let reverse = b.origin[axis] + b.size[axis];
                        if endpoint != b.origin[axis] && reverse != a.origin[axis] {
                            continue;
                        }
                        let tangent = 1 - axis;
                        let overlap = (a.origin[tangent] + a.size[tangent]).min(b.origin[tangent] + b.size[tangent])
                            - a.origin[tangent].max(b.origin[tangent]);
                        if overlap <= 0.0 {
                            continue;
                        }
                        assert_eq!(a.origin[tangent], b.origin[tangent], "unconforming edge start: {a:?} {b:?}");
                        assert_eq!(a.size[tangent], b.size[tangent], "unconforming edge length: {a:?} {b:?}");
                        let value = if endpoint == b.origin[axis] { endpoint } else { reverse };
                        let ea = edge(*a, q, axis, value);
                        let eb = edge(*b, q, axis, value);
                        assert_eq!(ea.len(), eb.len(), "q{q} {a:?} {b:?}");
                        for (a, b) in ea.iter().zip(&eb) {
                            assert!((a - b).abs() < 0.0001, "{a} {b}");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn water_fft_horizon_has_exact_coverage_and_respects_real_regions() {
    let height = 20.0;
    let inner = tile(0., 0., 256., 256., 22.);
    let plain = horizon_tiles(std::slice::from_ref(&inner), height);
    assert_eq!(plain.len(), 4);
    let remote = tile(VOID_EXTENT - 512., 500., 1024., 256., 25.);
    let regions = [inner, remote];
    let horizon = horizon_tiles(&regions, height);
    let mut covered = owned_tiles(&sources(&regions, height, false));
    for t in &horizon {
        assert_eq!(t.origin.z, height);
        assert!(t.size.cmpgt(Vec2::ZERO).all());
        assert!(covered.iter().all(|other| {
            let a = other.origin.truncate().max(t.origin.truncate());
            let b = (other.origin.truncate() + other.size).min(t.origin.truncate() + t.size);
            !b.cmpgt(a).all()
        }));
        covered.push(tile(t.origin.x, t.origin.y, t.size.x, t.size.y, height));
    }
    let area: f64 = covered.iter().map(|t| f64::from(t.size.x) * f64::from(t.size.y)).sum();
    assert_eq!(area, f64::from(FFT_HORIZON_EXTENT * 2.).powi(2));

    let fov = 60_f32.to_radians();
    let projection = glam::camera::rh::proj::directx::perspective_infinite_reverse(fov, 16. / 9., 0.1);
    for altitude in [24., 90., 256., 1000.] {
        let eye = Vec3::new(37., -51., altitude + height);
        for yaw in [0_f32, 17., 45., 94., 178., 227., 313.] {
            let (x, y) = yaw.to_radians().sin_cos();
            let forward = Vec2::new(x, y);
            let vp = projection * glam::camera::rh::view::look_at_mat4(eye, eye + forward.extend(0.), Vec3::Z);
            let view = crate::scene::CullView::new(vp, eye, 1080., fov);
            let edge_distance = (FFT_HORIZON_EXTENT - 100.) / forward.abs().max_element();
            for distance in [VOID_EXTENT - 2., VOID_EXTENT, VOID_EXTENT + 2., 50_000., 100_001., edge_distance] {
                let xy = eye.truncate() + forward * distance;
                let mut hits = covered
                    .iter()
                    .filter(|t| xy.cmpge(t.origin.truncate()).all() && xy.cmplt(t.origin.truncate() + t.size).all());
                let t = hits.next().expect("uncovered sightline");
                assert!(hits.next().is_none(), "overlapping sightline");
                let center = t.origin + t.size.extend(0.) * 0.5;
                assert!(view.sphere_visible(center, t.size.length() * 0.5 + WATER_DISPLACEMENT_MARGIN));
                let clip = vp * xy.extend(t.origin.z).extend(1.);
                assert!(clip.z > 0. && clip.z < clip.w && clip.x.abs() < clip.w && clip.y.abs() < clip.w);
                if distance == edge_distance {
                    assert!(540. * (clip.y / clip.w).abs() < 1., "visible ocean edge at {yaw}°, {altitude} m");
                }
            }
        }
    }
}

#[test]
fn water_fft_mesh_center_tested_void_gap_is_filled() {
    // A 400 m region covers the old void cell center at x=384, but not its
    // whole 256..512 extent. FFT must not inherit the missing 400..512 strip.
    let tiles = owned_tiles(&sources(&[tile(0.0, 0.0, 400.0, 400.0, 22.0)], 20.0, false));
    let eye = Vec3::new(450.0, 200.0, 23.0);
    let p = plan(&tiles, eye);
    let hit: Vec<_> = p
        .iter()
        .filter(|r| eye.truncate().cmpge(r.origin.truncate()).all() && eye.truncate().cmplt(r.origin.truncate() + r.size).all())
        .collect();
    assert_eq!(hit.len(), 1);
    assert_eq!(hit[0].origin.z, 20.0);
    assert!(hit[0].active);
    let area: f64 = p.iter().map(|r| f64::from(r.size.x) * f64::from(r.size.y)).sum();
    assert_eq!(area, f64::from(VOID_EXTENT * 2.0).powi(2));
}

#[test]
fn water_fft_mesh_old_thresholds_have_coverage_and_flat_outer_interface() {
    let tiles = owned_tiles(&fixture());
    for x in [
        -1280.01, -1024.01, -160.01, -160.0, -64.01, -12.01, 0.0, 11.99, 63.99, 159.99, 160.01, 255.99, 1280.01,
    ] {
        let eye = Vec3::new(x, 63.999, 22.0);
        let p = plan(&tiles, eye);
        let (lo, hi) = window(eye);
        assert!((eye.x - lo.x).min(hi.x - eye.x) > 256.12);
        assert!((eye.y - lo.y).min(hi.y - eye.y) > 256.12);
        // Actual camera is always inside one active leaf; a slab never keeps a
        // giant quad beneath the camera, even far beyond the original 9x9 cells.
        assert_eq!(
            p.iter()
                .filter(|r| r.active
                    && eye.truncate().cmpge(r.origin.truncate()).all()
                    && eye.truncate().cmplt(r.origin.truncate() + r.size).all())
                .count(),
            1
        );
    }
    let tiles = owned_tiles(&[tile(0.0, 0.0, 256.0, 256.0, 20.0), tile(256.0, 0.0, 256.0, 256.0, 22.0)]);
    let p = plan(&tiles, Vec3::new(256.0, 0.0, 20.0));
    assert!(p.iter().any(|r| r.origin.z == 20.0));
    assert!(p.iter().any(|r| r.origin.z == 22.0));
}

#[test]
fn water_fft_mesh_zoom_recenter_triangle_identity() {
    let tiles = owned_tiles(&fixture());
    for q in 0..4 {
        for boundary in [0.0, 8.0, 32.0, 64.0, 128.0] {
            let mut sets = Vec::new();
            for side in [-0.001, 0.001] {
                let eye = Vec3::new(boundary + side, -100.0, 120.0);
                let snap = (eye.truncate() / LOCAL_SIZE).floor();
                let topology_eye = ((snap + Vec2::splat(0.5)) * LOCAL_SIZE).extend(eye.z);
                let mut triangles = HashSet::new();
                for rect in plan(&tiles, topology_eye).into_iter().filter(|r| r.active) {
                    let (v, indices) = vertices(rect, q);
                    for tri in indices.as_chunks::<3>().0 {
                        let p: [Vec3; 3] = std::array::from_fn(|i| rect.origin + Vec3::from(v[usize::from(tri[i])].pos));
                        let center = (p[0] + p[1] + p[2]) / 3.0;
                        if center.x.abs() < 24.0 && center.y.abs() < 24.0 {
                            triangles.insert(p.map(|p| [(p.x * 4096.0).round() as i32, (p.y * 4096.0).round() as i32]));
                        }
                    }
                }
                sets.push(triangles);
            }
            assert_eq!(
                sets[0], sets[1],
                "q{q} boundary={boundary}: remote viewed geometry changed during zoom"
            );
        }
    }
}

#[test]
fn water_fft_refinement_matches_parent_triangles_and_edges_at_every_quality() {
    fn triangles(v: &[Vertex], indices: &[u16], refined_parent: bool) -> Vec<[[u32; 2]; 3]> {
        let mut result = Vec::new();
        for tri in indices.as_chunks::<3>().0 {
            let p = tri.map(|i| {
                let v = &v[usize::from(i)];
                if refined_parent {
                    Vec2::from(v.uv)
                } else {
                    Vec2::new(v.pos[0], v.pos[1])
                }
            });
            let area = (p[1] - p[0]).perp_dot(p[2] - p[0]);
            assert!(area >= 0., "inverted source triangle");
            if area > 0. {
                result.push(p.map(|p| p.to_array().map(f32::to_bits)));
            }
        }
        result.sort_unstable();
        result
    }
    for q in 0..GRID_CELLS.len() {
        for xy in [Vec2::ZERO, Vec2::new(-24., 72.), Vec2::new(80., -104.)] {
            let rect = Rect {
                origin: xy.extend(20.),
                size: Vec2::splat(LOCAL_SIZE),
                active: true,
                dense: true,
            };
            let (fine, indices) = vertices(rect, q);
            let (parent, coarse_indices) = vertices(Rect { dense: false, ..rect }, q);
            for v in &fine {
                let p = [v.pos[0], v.pos[1]];
                for axis in 0..2 {
                    if p[axis] == 0. || p[axis] == LOCAL_SIZE {
                        assert_eq!(p[axis], v.uv[axis], "boundary must remain on the same chart edge");
                        assert!(parent.iter().any(|post| post.pos[..2] == v.uv));
                    }
                }
            }
            let collapsed = triangles(&fine, &indices, true);
            assert_eq!(collapsed, triangles(&parent, &coarse_indices, false), "quality {q} origin {xy:?}");
            assert!(triangles(&fine, &indices, false).len() > 8 * collapsed.len());
        }
    }
}

#[test]
fn water_fft_refinement_enters_and_leaves_only_at_zero_detail() {
    let tiles = owned_tiles(&sources(
        &[
            tile(0., 0., 256., 256., 20.),
            tile(256., 0., 255., 319., 22.5),
            tile(-10.5, -30.25, 8., 8., 21.5),
        ],
        20., false,
    ));
    let patch_key = |r: &Rect| r.origin.to_array().map(f32::to_bits);
    let dense = |eye: Vec3| {
        let snapped = (((eye.truncate() / LOCAL_SIZE).floor() + Vec2::splat(0.5)) * LOCAL_SIZE).extend(eye.z);
        plan(&tiles, snapped)
            .into_iter()
            .filter(|r| r.dense)
            .map(|r| patch_key(&r))
            .collect::<HashSet<_>>()
    };
    // Crosses horizontal, diagonal, upper/lower altitude and mixed-region camera bins.
    let mut changed = 0;
    for (boundary, axis) in [
        (Vec3::new(0., 4., 22.), Vec3::X),
        (Vec3::new(-8., -8., 20.), Vec3::new(1., 1., 0.)),
        (Vec3::new(260., 8., 22.), Vec3::Y),
        (Vec3::new(4., 4., 32.), Vec3::Z),
        (Vec3::new(4., 4., 8.), Vec3::Z),
        (Vec3::new(256., 0., 32.), Vec3::ONE),
        (Vec3::new(260., 4., 40.), Vec3::Z),
    ] {
        let before = dense(boundary - axis * 0.001);
        let after = dense(boundary + axis * 0.001);
        assert!(before.len() <= 9 && after.len() <= 9);
        assert_ne!(before, after, "fixture must exercise a real mesh swap at {boundary:?}");
        for key in before.symmetric_difference(&after) {
            let origin = Vec3::from(key.map(f32::from_bits));
            assert_eq!((origin.truncate() / LOCAL_SIZE).fract(), Vec2::ZERO);
            let center = origin + Vec2::splat(LOCAL_SIZE * 0.5).extend(0.);
            assert!(
                (center - boundary).abs().max_element() >= LOCAL_RADIUS,
                "would swap a refined patch at {origin:?} eye {boundary:?}"
            );
            changed += 1;
        }
    }
    assert!(changed >= 9);
    assert!(!dense(Vec3::new(4., 4., 22.)).is_empty());
    assert!(dense(Vec3::new(4., 4., 120.)).is_empty());
}

// Feasibility measurement only: no planner, shader or runtime changes.
#[test]
fn water_fft_mesh_distant_swell_current_budget_audit() {
    for (scene_name, input) in [("original", sources(&[tile(0., 0., 256., 256., 20.)], 20., false)), ("partial", fixture())] {
        let tiles = owned_tiles(&input);
        for eye in [
            Vec3::new(128., 128., 22.),
            Vec3::new(128., 128., 80.),
            Vec3::new(-5000., 5000., 80.),
        ] {
            let snap = (eye.truncate() / LOCAL_SIZE).floor();
            let topology_eye = ((snap + Vec2::splat(0.5)) * LOCAL_SIZE).extend(eye.z);
            let rectangles = plan(&tiles, topology_eye);
            for q in 0..4 {
                let mut unique = HashSet::new();
                let (mut resident_v, mut resident_t, mut submitted_v, mut submitted_t) = (0, 0, 0, 0);
                let mut sizes = Vec::new();
                for rect in &rectangles {
                    let (key, x, y) = mesh_axes(*rect, q);
                    let (v, i) = mesh_vertices(*rect, q, &x, &y);
                    submitted_v += v.len();
                    submitted_t += i.len() / 3;
                    if unique.insert(key) {
                        resident_v += v.len();
                        resident_t += i.len() / 3;
                    }
                    sizes.push((v.len(), i.len() / 3));
                }
                for (w, h) in [(1920., 1080.), (3440., 1417.)] {
                    let fov = 60f32.to_radians();
                    let forward = Vec3::new(10f32.to_radians().cos(), 0., -10f32.to_radians().sin());
                    let vp = glam::camera::rh::proj::directx::perspective_infinite_reverse(fov, w / h, 0.1)
                        * glam::camera::rh::view::look_at_mat4(eye, eye + forward, Vec3::Z);
                    let view = crate::scene::CullView::new(vp, eye, h, fov);
                    let (mut draws, mut visible_v, mut visible_t) = (0, 0, 0);
                    for (rect, (v, t)) in rectangles.iter().zip(&sizes) {
                        let center = rect.origin + rect.size.extend(0.) * 0.5;
                        if view.sphere_visible(center, rect.size.length() * 0.5 + WATER_DISPLACEMENT_MARGIN) {
                            draws += 1;
                            visible_v += v;
                            visible_t += t;
                        }
                    }
                    eprintln!(
                        "DISTANT_BUDGET scene={scene_name} eye={eye:?} q={q} viewport={w}x{h} draws={} resident_v={resident_v} resident_t={resident_t} payload={} submitted_v={submitted_v} submitted_t={submitted_t} visible_draws={draws} visible_v={visible_v} visible_t={visible_t}",
                        rectangles.len(),
                        resident_v * std::mem::size_of::<Vertex>() + resident_t * 3 * 2
                    );
                }
            }
        }
    }
}

/// Gate audit, NOT a rendered topology acceptance test. The approved strict
/// <=2m irregular-triangle rule cannot be edge-conforming with a4m triangle:
/// its neighbor must share an edge spanning4m. Refining the edge moves the
/// same interface outward; without a revised proof it propagates to all2m.
#[test]
fn water_fft_mesh_distant_transition_constraint_audit() {
    let regular_edge = [Vec2::new(0., 0.), Vec2::new(0., 4.)];
    let irregular_third = Vec2::new(1., 2.);
    let span = regular_edge[0].max(regular_edge[1]).max(irregular_third) - regular_edge[0].min(regular_edge[1]).min(irregular_third);
    assert!(span.max_element() > 2.);
    let reach = |p: f32| {
        let uv = p / 8. - 0.5;
        let base = uv.floor();
        let t = uv - base;
        let u = 1. - t;
        let weights = [
            u * u * u / 6.,
            (3. * t * t * t - 6. * t * t + 4.) / 6.,
            (-3. * t * t * t + 3. * t * t + 3. * t + 1.) / 6.,
            t * t * t / 6.,
        ];
        weights
            .into_iter()
            .enumerate()
            .filter(|(_, w)| *w > 0.)
            .map(|(i, _)| ((base + i as f32 - 1. + 0.5) * 8. - p).abs())
            .fold(0f32, f32::max)
    };
    for (q, n) in GRID_CELLS.iter().copied().enumerate() {
        let mut max = 0f32;
        for origin in [-1024., -320., 0., 320., 1024.] {
            let points = axis(origin, 64., n);
            assert!(
                points.iter().any(|p| ((*p + origin) / 4.).fract() != 0.),
                "actual near edge contains finer endpoints q{q}"
            );
            for p in points {
                max = max.max(reach(origin + p));
            }
        }
        let proposed_bound = max + 4. + 2.34 + 2.;
        assert!(proposed_bound < 24.);
        eprintln!(
            "DISTANT_SEAM_AUDIT q={q} actual_near_max_control_reach={max} proposed4m_triangle_footprint_bound={proposed_bound} superseded_blanket2m_rule_conflict=true"
        );
    }
    let half_phase = (0..64).map(|i| reach(i as f32 * 0.5)).fold(0f32, f32::max);
    assert!((half_phase - 15.5).abs() < 0.00001);
    assert!(half_phase + 4. + 2.34 + 2. < 24.);
    assert!(
        reach(3.9) + 4. + 2.34 + 2. > 24.,
        "unrestricted4m cut fans remain unsafe under24m proof"
    );
}

#[test]
fn water_fft_mesh_distant_outer_actual_geometry() {
    for q in 0..4 {
        for (name, regions, eye) in [
            ("original", vec![tile(0., 0., 256., 256., 20.)], Vec3::new(128., 128., 22.)),
            (
                "partial-mixed",
                vec![tile(0., 0., 257., 319., 21.), tile(257., 0., 255., 319., 20.)],
                Vec3::new(-32., 32., 22.),
            ),
        ] {
            let tiles = owned_tiles(&sources(&regions, 20., false));
            let near = plan(&tiles, eye);
            let start = std::time::Instant::now();
            let built = outer::build(&near, eye, q).expect("ordinary bounded outer plan");
            eprintln!(
                "OUTER_GEOMETRY fixture={name} q={q} {:?} elapsed={:?}",
                built.ledger,
                start.elapsed()
            );
            assert!(built.ledger.draws <= 128 && built.ledger.bytes <= outer::MAX_BYTES && built.ledger.max_bound < 24.);
            let area = built
                .layouts
                .iter()
                .filter(|l| l.displaced)
                .map(|l| f64::from(l.rect.size.x) * f64::from(l.rect.size.y))
                .sum::<f64>();
            assert_eq!(area, 1536f64.powi(2) - 640f64.powi(2));
            let mut edges: HashMap<([i64; 3], [i64; 3]), usize> = HashMap::new();
            let mut triangle_area = 0f64;
            for layout in &built.layouts {
                let payload = &built.payloads[&layout.key];
                for tri in payload.indices.as_chunks::<3>().0 {
                    let p = tri.map(|i| layout.rect.origin + Vec3::from(payload.vertices[i as usize].pos));
                    if layout.displaced {
                        assert!(outer::triangle_bound(p.map(|v| v.truncate())) < 24.);
                    }
                    let a = p[1] - p[0];
                    let b = p[2] - p[0];
                    let signed = a.x as f64 * b.y as f64 - a.y as f64 * b.x as f64;
                    assert!(signed > 0.);
                    triangle_area += signed * 0.5;
                    let rounded = p.map(|p| p.to_array().map(|v| (v as f64 * 1000.).round() as i64));
                    for i in 0..3 {
                        let a = rounded[i];
                        let b = rounded[(i + 1) % 3];
                        let key = if a < b { (a, b) } else { (b, a) };
                        *edges.entry(key).or_default() += 1;
                    }
                }
            }
            assert!(
                (triangle_area - (32768f64.powi(2) - 640f64.powi(2))).abs() < 2.,
                "source coverage exactlyonce to boundedf32error"
            );
            let (lo, hi) = window(eye);
            let anchor = (lo + hi) * 0.5;
            let mut boundaries_x = vec![lo.x, hi.x, anchor.x - 768., anchor.x + 768., -16384., 16384.];
            let mut boundaries_y = vec![lo.y, hi.y, anchor.y - 768., anchor.y + 768., -16384., 16384.];
            for r in &regions {
                boundaries_x.extend([r.origin.x, r.origin.x + r.size.x]);
                boundaries_y.extend([r.origin.y, r.origin.y + r.size.y]);
            }
            for ((a, b), count) in edges {
                assert!(count <= 2, "no overlapping duplicate triangle edges");
                if count == 1 {
                    let vertical = a[0] == b[0] && boundaries_x.iter().any(|p| ((a[0] as f64) / 1000. - *p as f64).abs() < 0.002);
                    let horizontal = a[1] == b[1] && boundaries_y.iter().any(|p| ((a[1] as f64) / 1000. - *p as f64).abs() < 0.002);
                    assert!(vertical || horizontal, "no interior unmatched/Tjunction edge {a:?} {b:?}");
                }
            }
        }
    }
}
#[test]
fn water_fft_mesh_distant_phase_aware_rejects_and_refines() {
    assert!(outer::triangle_bound([Vec2::new(3.9, 0.), Vec2::new(7.9, 0.), Vec2::new(3.9, 4.)]) >= 24.);
    for origin in [Vec2::new(-3.9, -7.9), Vec2::new(3.9, 7.9)] {
        let tiles = owned_tiles(&sources(&[tile(origin.x, origin.y, 257., 319., 21.)], 20., false));
        let eye = Vec3::new(-64., 64., 22.);
        let near = plan(&tiles, eye);
        match outer::build(&near, eye, 1) {
            Ok(p) => {
                assert!(p.ledger.max_bound < 24.);
                assert!(p.ledger.passes <= 8);
            }
            Err(reason) => {
                eprintln!("FRACTIONAL_OUTER wholeplanrefused safely {reason}");
                assert!(reason.contains("cap") || reason.contains("stalled"));
            }
        }
    }
}

#[test]
fn water_fft_mesh_distant_temporal_actual_triangles() {
    fn triangle_at(near: &[Rect], outer: &outer::Plan, p: Vec2, q: usize) -> [Vec2; 3] {
        let mut candidates = Vec::new();
        for r in near
            .iter()
            .filter(|r| r.active && p.cmpge(r.origin.truncate()).all() && p.cmple(r.origin.truncate() + r.size).all())
        {
            let (v, i) = vertices(*r, q);
            candidates.extend(
                i.as_chunks::<3>()
                    .0
                    .iter()
                    .map(|t| t.map(|i| r.origin.truncate() + Vec2::new(v[i as usize].pos[0], v[i as usize].pos[1]))),
            );
        }
        for l in outer
            .layouts
            .iter()
            .filter(|l| p.cmpge(l.rect.origin.truncate()).all() && p.cmple(l.rect.origin.truncate() + l.rect.size).all())
        {
            let data = &outer.payloads[&l.key];
            candidates.extend(data.indices.as_chunks::<3>().0.iter().map(|t| {
                t.map(|i| l.rect.origin.truncate() + Vec2::new(data.vertices[i as usize].pos[0], data.vertices[i as usize].pos[1]))
            }));
        }
        candidates
            .into_iter()
            .find(|t| {
                let a = t[1] - t[0];
                let b = t[2] - t[0];
                let v = p - t[0];
                let det = a.perp_dot(b);
                let u = v.perp_dot(b) / det;
                let w = a.perp_dot(v) / det;
                u >= -0.00001 && w >= -0.00001 && u + w <= 1.00001
            })
            .unwrap()
    }
    fn interpolate(t: [Vec2; 3], p: Vec2, settings: aurora_render::WaterEffects) -> Vec3 {
        let a = t[1] - t[0];
        let b = t[2] - t[0];
        let v = p - t[0];
        let u = v.perp_dot(b) / a.perp_dot(b);
        let w = a.perp_dot(v) / a.perp_dot(b);
        let d = t.map(|p| aurora_render::distant_topology_reference(p, settings, 8.));
        d[0] * (1. - u - w) + d[1] * u + d[2] * w
    }
    let tiles = owned_tiles(&sources(&[tile(0., 0., 256., 256., 20.)], 20., false));
    for q in 0..4 {
        let mut max = 0f32;
        for crossing in [8., 32., 64., 128.] {
            let before = Vec3::new(((crossing - 0.01) / 8f32).floor() * 8. + 4., 0., 22.);
            let after = Vec3::new(((crossing + 0.01) / 8f32).floor() * 8. + 4., 0., 22.);
            let a = plan(&tiles, before);
            let b = plan(&tiles, after);
            let ao = outer::build(&a, before, q).unwrap();
            let bo = outer::build(&b, after, q).unwrap();
            for length in [0.5, 1., 2.] {
                let settings = aurora_render::WaterEffects {
                    experimental_ocean: true,
                    ocean_swell_length: length,
                    ocean_choppiness: 2.,
                    macro_amplitude: 2.,
                    ..Default::default()
                };
                for p in [Vec2::new(320.37, 0.37), Vec2::new(320.37, 57.23), Vec2::new(-256.37, -13.23)] {
                    let ta = triangle_at(&a, &ao, p, q);
                    let tb = triangle_at(&b, &bo, p, q);
                    let delta = (interpolate(ta, p, settings) - interpolate(tb, p, settings)).length();
                    max = max.max(delta);
                }
            }
        }
        eprintln!("OUTER_TEMPORAL q={q} actual_triangles_all_lengths_strong_max_delta_m={max}");
        assert!(max < 0.03, "explicit3cm source-world topology jump budget");
    }
}

#[test]
fn water_fft_mesh_distant_cap_refuses_whole_plan() {
    let regions = (0..70)
        .map(|i| tile(400. + i as f32 * 2., -600., 1., 1200., 20.))
        .collect::<Vec<_>>();
    let owned = owned_tiles(&sources(&regions, 20., false));
    let eye = Vec3::new(0., 0., 22.);
    let baseline = plan(&owned, eye);
    let before = baseline
        .iter()
        .map(|r| {
            (
                r.origin.to_array().map(f32::to_bits),
                r.size.to_array().map(f32::to_bits),
                r.active,
                r.dense,
            )
        })
        .collect::<Vec<_>>();
    assert!(outer::build(&baseline, eye, 1).is_err());
    let after = baseline
        .iter()
        .map(|r| {
            (
                r.origin.to_array().map(f32::to_bits),
                r.size.to_array().map(f32::to_bits),
                r.active,
                r.dense,
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(before, after, "refusal leaves full baseline coverage untouched");
    assert!(!FftWater::default().distant_ready(eye));
}

#[test]
fn water_fft_mesh_distant_async_held_window_preserves_near_plan() {
    let tiles = owned_tiles(&sources(&[tile(0., 0., 256., 256., 20.)], 20., false));
    for x in [28., 36., 44., 52., -28., -36., -44., -52.] {
        let eye = Vec3::new(x, 4., 22.);
        let baseline = plan(&tiles, eye);
        let held = plan_at(&tiles, eye, (Vec2::splat(-320.), Vec2::splat(320.)));
        let signature = |rows: &[Rect]| {
            let mut values = rows
                .iter()
                .filter(|r| {
                    let lo = r.origin.truncate();
                    let hi = lo + r.size;
                    hi.cmpgt(eye.truncate() - Vec2::splat(128.)).all() && lo.cmplt(eye.truncate() + Vec2::splat(128.)).all()
                })
                .map(|r| {
                    (
                        r.origin.to_array().map(f32::to_bits),
                        r.size.to_array().map(f32::to_bits),
                        r.active,
                        r.dense,
                    )
                })
                .collect::<Vec<_>>();
            values.sort();
            values
        };
        assert_eq!(signature(&baseline), signature(&held), "near128 plan identity at {eye:?}");
        assert!((eye.x.abs() + 256. + 8.) <= 320.);
    }
}

#[test]
fn water_fft_mesh_distant_async_prefetch_boundary_is_camera_independent() {
    let tiles = owned_tiles(&sources(&[tile(-3.9, -7.9, 257., 319., 21.)], 20., false));
    let boundary = |eye| {
        let rows = plan(&tiles, eye);
        let (lo, hi) = window(eye);
        let mut points = Vec::new();
        for r in rows.iter().filter(|r| r.active) {
            let a = r.origin.truncate();
            let b = a + r.size;
            for x in [lo.x, hi.x] {
                if a.x == x || b.x == x {
                    for y in axis(a.y, r.size.y, GRID_CELLS[1]) {
                        points.push([x.to_bits(), (a.y + (seam_position(a.y, r.size.y, y) - a.y)).to_bits()]);
                    }
                }
            }
            for y in [lo.y, hi.y] {
                if a.y == y || b.y == y {
                    for x in axis(a.x, r.size.x, GRID_CELLS[1]) {
                        points.push([(a.x + (seam_position(a.x, r.size.x, x) - a.x)).to_bits(), y.to_bits()]);
                    }
                }
            }
        }
        points.sort();
        points.dedup();
        points
    };
    let expected = boundary(Vec3::new(64., 64., 22.));
    for x in [36., 44., 52., 68., 84., 92.] {
        let actual = boundary(Vec3::new(x, 68., 22.));
        assert!(
            actual == expected,
            "prefetch edge endpoint mismatch: x={x} len={} expected={} first={:?}",
            actual.len(),
            expected.len(),
            actual.iter().zip(&expected).find(|(a, b)| a != b)
        );
    }
}

#[test]
fn water_fft_mesh_distant_async_actual_job_publication() {
    let (_, scene, _, _) = super::super::super::picking::tests::scene_with_two_objects();
    let mut work = outer_work::Work::default();
    let key = (1, 0, 0, 1);
    work.observe(Some((1, 1)));
    let start = std::time::Instant::now();
    let tiles = owned_tiles(&sources(&[tile(0., 0., 256., 256., 20.)], 20., false));
    let eye = Vec3::new(0., 0., 22.);
    work.request(key, plan(&tiles, eye), eye, &scene.jobs);
    let queued = start.elapsed();
    assert!(!work.needs(key));
    while !work.has(key) && start.elapsed() < std::time::Duration::from_secs(10) {
        work.observe(Some((1, 1)));
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let built = work.take(key).expect("real background plan published");
    assert!(built.ledger.bytes <= outer::MAX_BYTES && built.ledger.draws <= 128);
    eprintln!(
        "OUTER_ACTUAL_JOB queue_elapsed={queued:?} completion_elapsed={:?} {:?}",
        start.elapsed(),
        built.ledger
    );
}

#[test]
fn water_fft_mesh_distant_async_resident_payload_budget() {
    let tiles = owned_tiles(&sources(&[tile(0., 0., 256., 256., 20.)], 20., false));
    for q in 0..4 {
        let mut union: HashMap<Vec<u32>, Vec<u8>> = HashMap::new();
        for eye in [Vec3::new(4., 4., 22.), Vec3::new(68., 4., 22.)] {
            let rows = plan(&tiles, eye);
            let outer = outer::build(&rows, eye, q).unwrap();
            let mut add = |key: Vec<u32>, vertices: Vec<Vertex>, indices: Vec<u16>| {
                let mut bytes = Vec::new();
                for v in vertices {
                    bytes.extend(v.pos.into_iter().flat_map(f32::to_ne_bytes));
                    bytes.extend(v.normal.into_iter().map(|v| v as u8));
                    bytes.extend(v.uv.into_iter().flat_map(f32::to_ne_bytes));
                }
                bytes.extend(indices.into_iter().flat_map(u16::to_ne_bytes));
                if let Some(old) = union.get(&key) {
                    assert!(old == &bytes, "cache key must preserve exact payload");
                } else {
                    union.insert(key, bytes);
                }
            };
            for (key, p) in outer.payloads {
                add(key, p.vertices, p.indices);
            }
        }
        let bytes: usize = union.values().map(Vec::len).sum();
        eprintln!("OUTER_ASYNC_RESIDENT_UNION q={q} bytes={bytes} cap={}", outer::MAX_BYTES);
        assert!(
            bytes <= outer::MAX_BYTES,
            "original scene old+staged outer must fit; seams use existing mesh buffers"
        );
    }
}

#[test]
fn water_fft_refinement_neighbors_require_a_full_equal_level_tile() {
    // Four internal edges around the central tile, with the eastern region
    // either at the same level, elevated, or split one metre after the seam.
    let eye = Vec3::new(4., 4., 20.5);
    for (level, width, east_connected) in [(20., 64., true), (21., 64., false), (20., 1., false)] {
        let tiles = owned_tiles(&sources(&[
            tile(-64., -64., 72., 128., 20.),
            tile(8., -64., width, 128., level),
        ], 20., false));
        let plan = plan(&tiles, eye);
        let dense: Vec<_> = plan.iter().filter(|r| r.dense).map(|r| r.origin).collect();
        let center = Vec3::new(0., 0., 20.);
        assert!(dense.contains(&center));
        let edges = refined_flags(center, &dense) >> 20;
        assert_eq!(edges & 0b1101, 0b1101);
        assert_eq!(edges & 2 != 0, east_connected);
        for origin in &dense {
            let mask = refined_flags(*origin, &dense) >> 20;
            for (side, delta) in [Vec3::NEG_X, Vec3::X, Vec3::NEG_Y, Vec3::Y].into_iter().enumerate() {
                let peer = *origin + delta * LOCAL_SIZE;
                if mask & (1 << side) != 0 {
                    assert!(dense.contains(&peer));
                    assert_ne!(refined_flags(peer, &dense) >> 20 & (1 << (side ^ 1)), 0);
                } else {
                    assert!(!dense.contains(&peer));
                }
            }
        }
    }
}


#[test]
fn curved_fft_grid_meets_the_horizon_slabs_and_preserves_partial_region_ownership() {
    let regions = [tile(0., 0., 319., 407., 21.)];
    let cells = owned_tiles(&sources(&regions, 20., true));
    let lo = -VOID_CELLS as f32 * 256.;
    let hi = (VOID_CELLS + 1) as f32 * 256.;
    let contains = |cell: &Tile, point: Vec2| {
        let offset = point - cell.origin.truncate();
        offset.cmpge(Vec2::ZERO).all() && offset.cmplt(cell.size).all()
    };
    let area: f32 = cells.iter().map(|c| c.size.x * c.size.y).sum();
    assert_eq!(area, (hi - lo).powi(2));
    for (p, height) in [
        (Vec2::splat(lo), 20.),
        (Vec2::splat(hi - 0.5), 20.),
        (Vec2::new(318.5, 406.5), 21.),
        (Vec2::new(319., 406.5), 20.),
    ] {
        let mut hits = cells.iter().filter(|c| contains(c, p));
        assert_eq!(hits.next().map(|c| c.origin.z), Some(height));
        assert!(hits.next().is_none());
    }
    assert!(cells.iter().all(|c| !contains(c, Vec2::splat(hi))));
}

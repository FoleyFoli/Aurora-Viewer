use super::*;

#[test]
fn water_local_partition_coverage_without_overlap() {
    for size in [Vec2::splat(64.0), Vec2::new(257.0, 319.0), Vec2::new(3.0, 7.0)] {
        let parts: Vec<_> = partition(size, LOCAL_SIZE).collect();
        let area: f32 = parts.iter().map(|(_, s)| s.x * s.y).sum();
        assert_eq!(area, size.x * size.y);
        for (i, (o, s)) in parts.iter().enumerate() {
            assert!(o.cmpge(Vec2::ZERO).all());
            assert!((*o + *s).cmple(size).all());
            for (p, t) in &parts[i + 1..] {
                let overlap = (*o + *s).min(*p + *t) - o.max(*p);
                assert!(overlap.x <= 0.0 || overlap.y <= 0.0);
            }
        }
    }
}

#[test]
fn water_local_distance_and_height_selection() {
    let o = Vec3::new(64.0, 128.0, 20.0);
    let s = Vec2::splat(LOCAL_SIZE);
    let c = o + s.extend(0.0) * 0.5;
    assert!(local_is_dense(c, o, s));
    assert!(local_is_dense(o, o, s));
    assert!(!local_is_dense(c + Vec3::X * LOCAL_RADIUS, o, s));
    assert!(!local_is_dense(c + Vec3::Z * LOCAL_RADIUS, o, s));
    assert_eq!(distance_to_patch(o + Vec3::Z * 10.0, o, s), 10.0);
    assert_eq!(distance_to_patch(o - Vec3::X * 5.0, o, s), 5.0);
}

#[test]
fn water_local_quality_spacing_and_index_bounds() {
    for (q, target) in [0.25_f32, 1.0 / 6.0, 0.125, 0.1].into_iter().enumerate() {
        let n = LOCAL_CELLS[q];
        assert!(LOCAL_SIZE / n as f32 <= target);
        let (vertices, indices) = mesh_data(n, GRID_CELLS[q] / 8);
        assert_eq!(vertices.len(), (n + 1).pow(2));
        assert_eq!(indices.len(), n * n * 6);
        assert!(indices.iter().all(|i| (*i as usize) < vertices.len()));
        assert!(vertices.len() <= u16::MAX as usize);
    }
}

#[test]
fn water_local_stitched_edges_match_ordinary_region_grid() {
    for (q, n) in LOCAL_CELLS.into_iter().enumerate() {
        let edge = GRID_CELLS[q] / 8;
        let mut samples = Vec::new();
        for i in 0..=n {
            let (u, v) = mesh_uv(i, 0, n, edge);
            assert_eq!(v, 0.0);
            assert_eq!(mesh_uv(i, n, n, edge), (u, 1.0));
            assert_eq!(mesh_uv(0, i, n, edge), (0.0, u));
            assert_eq!(mesh_uv(n, i, n, edge), (1.0, u));
            if samples.last() != Some(&u) {
                samples.push(u);
            }
        }
        assert_eq!(samples.len(), edge + 1);
        for (i, u) in samples.into_iter().enumerate() {
            assert!((u - i as f32 / edge as f32).abs() < 1e-6);
            // The region-edge subpatch and unsplit 64 m neighbor agree.
            assert!((u * LOCAL_SIZE - i as f32 * 64.0 / GRID_CELLS[q] as f32).abs() < 1e-5);
        }
        // Every triangle is flat, non-inverted and covers the unit square once.
        let mut area = 0.0;
        for y in 0..n {
            for x in 0..n {
                let a = Vec2::from(mesh_uv(x, y, n, edge));
                let b = Vec2::from(mesh_uv(x + 1, y, n, edge));
                let c = Vec2::from(mesh_uv(x + 1, y + 1, n, edge));
                let d = Vec2::from(mesh_uv(x, y + 1, n, edge));
                for (a, b, c) in [(a, b, c), (a, c, d)] {
                    let signed = (b - a).perp_dot(c - a) * 0.5;
                    assert!(signed >= -1e-7);
                    area += signed;
                }
            }
        }
        assert!((area - 1.0_f32).abs() < 0.0002);
    }
}

#[test]
fn water_local_global_mesh_budget_across_region_edges() {
    // Sweep camera phases across a parent/region boundary. This is a single
    // global lattice, not sixteen dense draws for every parent or region.
    for iy in 0..32 {
        for ix in 0..32 {
            let eye = Vec3::new(ix as f32 * 0.25, iy as f32 * 0.25, 20.0);
            let mut dense = 0;
            for y in -3..=3 {
                for x in -3..=3 {
                    let o = Vec3::new(x as f32 * LOCAL_SIZE, y as f32 * LOCAL_SIZE, 20.0);
                    dense += usize::from(local_is_dense(eye, o, Vec2::splat(LOCAL_SIZE)));
                }
            }
            assert!(dense <= MAX_DENSE_DRAWS);
        }
    }
    let n = LOCAL_CELLS[3];
    assert_eq!(MAX_DENSE_DRAWS * (n + 1).pow(2), 150_544);
    assert_eq!(MAX_DENSE_DRAWS * n * n * 2, 294_912);
    // Four full parents, sixteen dense and 240 ordinary local draws.
    assert_eq!(4 * 64, 256);
    assert_eq!(16 * (n + 1).pow(2) + 240 * 13_usize.pow(2), 191_104);
    assert_eq!(16 * n * n * 2 + 240 * 12 * 12 * 2, 364_032);
}

fn pool_test_tile(origins: &[(u32, Vec3)]) -> Tile {
    Tile {
        origin: Vec3::ZERO,
        size: Vec2::splat(2048.0),
        record: 999,
        mesh: None,
        patches: origins
            .iter()
            .map(|(record, origin)| Patch {
                record: *record,
                origin: *origin,
                size: Vec2::splat(64.0),
            })
            .collect(),
    }
}

#[test]
fn water_local_pool_bound_stable_rebinding_and_release() {
    assert_eq!(LOCAL_RECORDS, 256);
    assert_eq!(std::mem::size_of::<DrawRecord>(), 288);
    assert_eq!(LOCAL_RECORDS * std::mem::size_of::<DrawRecord>(), 73_728);
    let a = Some(LocalBinding {
        parent: 1,
        origin: Vec3::ZERO,
    });
    let b = Some(LocalBinding {
        parent: 2,
        origin: Vec3::X * 64.0,
    });
    let c = Some(LocalBinding {
        parent: 3,
        origin: Vec3::Y * 64.0,
    });
    let old = [a, b, None, None];
    assert_eq!(rebind_local(old, [b, a, None, None]), old);
    assert_eq!(rebind_local(old, [b, c, None, None]), [c, b, None, None]);
    assert_eq!(rebind_local(old, [None; MAX_LOCAL_PARENTS]), [None; MAX_LOCAL_PARENTS]);
    // A region height/origin change invalidates the old placement even when
    // record ids are recycled during ordinary water sync.
    let moved = Some(LocalBinding {
        parent: 1,
        origin: Vec3::Z * 5.0,
    });
    assert_eq!(rebind_local(old, [moved, None, None, None]), [moved, None, None, None]);
}

#[test]
fn water_local_pool_follows_free_camera_and_prioritizes_region_level() {
    let tiles = [pool_test_tile(&[
        (0, Vec3::ZERO),
        (1, Vec3::X * 256.0),
        (2, Vec3::Z * 1.0),
        (3, Vec3::Z * 2.0),
        (4, Vec3::Z * 3.0),
        (5, Vec3::Z * 4.0),
    ])];
    let nearby = select_local_parents(&tiles, Vec3::new(32.0, 32.0, 0.0));
    assert_eq!(nearby.map(|b| b.map(|b| b.parent)), [Some(0), Some(2), Some(3), Some(4)]);
    // Far from the agent/region origin, the actual free-camera eye wins.
    let away = select_local_parents(&tiles, Vec3::new(288.0, 32.0, 0.0));
    assert_eq!(away[0].map(|b| b.parent), Some(1));
    assert!(away[1..].iter().all(Option::is_none));
    assert!(
        select_local_parents(&tiles, Vec3::new(32.0, 32.0, 100.0))
            .iter()
            .all(Option::is_none)
    );
    let mut partial = pool_test_tile(&[(6, Vec3::ZERO)]);
    partial.patches[0].size.x = 63.0;
    assert!(select_local_parents(&[partial], Vec3::ZERO).iter().all(Option::is_none));
}

#[test]
fn water_local_pool_dense_budget_prefers_closest_overlapping_level() {
    let bindings = [
        Some(LocalBinding {
            parent: 0,
            origin: Vec3::Z * 8.0,
        }),
        Some(LocalBinding {
            parent: 1,
            origin: Vec3::Z * 6.0,
        }),
        Some(LocalBinding {
            parent: 2,
            origin: Vec3::Z * 4.0,
        }),
        Some(LocalBinding {
            parent: 3,
            origin: Vec3::ZERO,
        }),
    ];
    let records: Vec<u32> = (0..LOCAL_RECORDS as u32).collect();
    let dense = select_dense(&bindings, &records, Vec3::new(28.0, 28.0, 0.0));
    assert_eq!(dense.iter().flatten().count(), MAX_DENSE_DRAWS);
    // The last pool slot is the closest water level, not starved by earlier
    // slots: its center cell must be first even with overlapping regions.
    assert_eq!(dense[0], Some((3 * LOCAL_PER_PARENT + 3 * 8 + 3) as u32));
    assert!(
        select_dense(&[None; MAX_LOCAL_PARENTS], &records, Vec3::ZERO)
            .iter()
            .all(Option::is_none)
    );
}

#[test]
fn water_local_culling_contains_maximum_controlled_displacement() {
    let vertical = 0.87_f32 + 0.16;
    let horizontal = 0.74_f32;
    const { assert!(WATER_DISPLACEMENT_MARGIN >= 1.3) };
    assert!(vertical.hypot(horizontal) < WATER_DISPLACEMENT_MARGIN);
    let broad = 0.9_f32 * 2.0;
    let detail = 0.075_f32 * 2.0;
    let vertical = broad * 3.0 + detail;
    let horizontal = (broad + detail) * 0.65 * 2.0;
    assert!(vertical.hypot(horizontal) < WATER_DISPLACEMENT_MARGIN);
}

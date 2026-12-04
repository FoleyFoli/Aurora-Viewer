use super::*;
use crate::build::local_draft::DraftEntry;
use aurora_net::inventory::InvItem;
use sha2::{Digest, Sha256};
use std::path::PathBuf;

const ITEM: Uuid = Uuid::from_u128(920_001);
const OWNER: Uuid = Uuid::from_u128(920_002);
const OTHER_OWNER: Uuid = Uuid::from_u128(920_003);

struct Fixture {
    world: World,
    tool: BuildTool,
    path: PathBuf,
    folder: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let mut world = World::new(Arc::new(crate::scene::avatar::AvatarLibrary::load()));
        for event in crate::demo::events() {
            world.apply(event);
        }
        world.inventory.items.insert(
            ITEM,
            InvItem {
                id: ITEM,
                owner: world.agent_id,
                asset_id: Uuid::from_u128(920_004),
                asset_type: 6,
                name: "Measured tree".into(),
                ..Default::default()
            },
        );
        let mut tool = BuildTool::default();
        tool.open_build(Tool::ObjectPlacer);
        tool.use_memory_draft(&world);
        let path = std::env::temp_dir().join(format!("aurora-parcel-review-{}", Uuid::new_v4()));
        let folder = path
            .join("scene_builder_object_info")
            .join(super::super::local_draft::hash_name(&Sha256::digest(b"workshop")));
        tool.object_info = super::super::object_info::ObjectInfoCache::open(&path, world.agent_id, "workshop");
        tool.object_info.cost(&world.inventory.items[&ITEM], Vec3::ONE, Vec3::ONE, 5.2);
        Self { world, tool, path, folder }
    }

    fn add(&mut self, x: f32, scale: f32, saved_cost: Option<u32>) -> Uuid {
        let entry = DraftEntry::new(ITEM, [x, 10., 25.], glam::Quat::IDENTITY.to_array(), [scale; 3], saved_cost);
        let id = entry.id;
        self.tool.draft_book.as_mut().unwrap().add(vec![entry]).unwrap();
        id
    }

    fn cell(&self, x: f32) -> Cell {
        let origin = self.world.region_offset(self.world.main_region.unwrap()).unwrap();
        Cell::at(&self.world, origin + Vec3::new(x, 10., 25.)).unwrap()
    }

    fn report(&mut self, id: i32, x: f32, owner: Uuid, used: i32, maximum: i32, sampled: Instant) {
        let cell = self.cell(x);
        let mut parcel = parcel(cell, id);
        parcel.owner_id = owner;
        parcel.sim_total_prims = used;
        parcel.sim_max_prims = maximum;
        self.tool.draft_parcels.reports.insert(
            (cell.region, id),
            Report {
                cell,
                parcel: Arc::new(parcel),
                sampled,
            },
        );
    }

    fn publication_report(&mut self, id: i32, x: f32, owner: Uuid, used: i32, maximum: i32, sampled: Instant) {
        let cell = self.cell(x);
        let point = self.world.region_offset(cell.region).unwrap() + Vec3::new(x, 10., 25.);
        self.tool.object_placer.parcel.invalidate();
        let Some(BuildCmd::ParcelRequest { sequence, .. }) = self.tool.object_placer.parcel.track(&self.world, Some(point), sampled) else {
            panic!("publication requested a correlated parcel reading")
        };
        let mut parcel = parcel(cell, id);
        parcel.owner_id = owner;
        parcel.sim_total_prims = used;
        parcel.sim_max_prims = maximum;
        self.tool
            .object_placer
            .parcel
            .reply(cell.region, sequence, Arc::new(parcel), sampled);
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if crate::saves::wait_for(&self.folder, Duration::from_secs(5)) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

fn cell(x: u32) -> Cell {
    Cell {
        region: 25,
        x,
        y: 1,
        columns: 64,
    }
}

fn parcel(cell: Cell, id: i32) -> ParcelInfo {
    let mut bitmap = vec![0; (cell.columns * (cell.y + 1)).div_ceil(8) as usize];
    let bit = (cell.columns * cell.y + cell.x) as usize;
    bitmap[bit / 8] |= 1 << (bit % 8);
    ParcelInfo {
        local_id: id,
        name: format!("Parcel {id}"),
        owner_id: OWNER,
        request_result: aurora_net::land::PARCEL_RESULT_SUCCESS,
        sim_total_prims: 80,
        sim_max_prims: 100,
        total_prims: 30,
        max_prims: 50,
        prim_bonus: 1.,
        flags: aurora_net::parcel_flags::CREATE_OBJECTS,
        bitmap,
        ..Default::default()
    }
}

#[test]
fn owner_pools_share_capacity_without_counting_the_same_region_usage_twice() {
    let mut f = Fixture::new();
    let now = Instant::now();
    let a = f.add(10., 1., None);
    let b = f.add(70., 1., None);
    let c = f.add(130., 1., None);
    f.report(1, 10., OWNER, 90, 100, now);
    f.report(2, 70., OWNER, 90, 100, now + Duration::from_millis(1));
    f.report(3, 130., OTHER_OWNER, 20, 100, now);
    let summary = f.tool.draft_parcel_review_at(&f.world, None, now);
    assert_eq!(
        (summary.parcels.len(), summary.pools.len(), summary.addition, summary.unknown),
        (3, 2, 18, 0)
    );
    let shared = summary.pools.iter().find(|pool| pool.key.1 == OWNER).unwrap();
    assert_eq!(
        (shared.current, shared.addition, shared.projected(), shared.over(), shared.parcels),
        (90, 12, 102, 2, 2)
    );
    assert_eq!(summary.issues.get(&a), Some(&DraftParcelIssue::Error));
    assert_eq!(summary.issues.get(&b), Some(&DraftParcelIssue::Error));
    assert!(!summary.issues.contains_key(&c));
    assert!(summary.preflight().is_err());
    let chosen = f.tool.draft_parcel_review_at(&f.world, Some(&[c, c]), now);
    assert_eq!((chosen.count, chosen.pools.len(), chosen.addition), (1, 1, 6));
    assert!(chosen.preflight().is_ok());
}

#[test]
fn same_time_parcels_in_one_owner_pool_keep_conservative_counts_in_both_orders() {
    for (first, second) in [((80, 90), (96, 110)), ((96, 110), (80, 90))] {
        let mut f = Fixture::new();
        let now = Instant::now();
        let a = f.add(10., 1., None);
        let b = f.add(70., 1., None);
        f.report(1, 10., OWNER, first.0, first.1, now);
        f.report(2, 70., OWNER, second.0, second.1, now);
        let summary = f.tool.draft_parcel_review_at(&f.world, None, now);
        assert_eq!(summary.pools.len(), 1);
        let pool = &summary.pools[0];
        assert_eq!(
            (pool.parcels, pool.current, pool.committed, pool.maximum, pool.projected()),
            (2, 96, 96, 90, 108)
        );
        assert_eq!(summary.issues.get(&a), Some(&DraftParcelIssue::Error));
        assert_eq!(summary.issues.get(&b), Some(&DraftParcelIssue::Error));
        assert!(summary.preflight().is_err());
    }
}

#[test]
fn nominal_parcel_share_is_not_the_same_owners_enforced_pool_limit() {
    let mut f = Fixture::new();
    let now = Instant::now();
    f.add(10., 1., None);
    f.report(1, 10., OWNER, 80, 100, now);
    let report = f.tool.draft_parcels.reports.values_mut().next().unwrap();
    let parcel = Arc::make_mut(&mut report.parcel);
    parcel.total_prims = 60;
    parcel.max_prims = 50;
    let summary = f.tool.draft_parcel_review_at(&f.world, None, now);
    assert!(summary.parcels[0].current + summary.parcels[0].addition > summary.parcels[0].allowance);
    assert_eq!(summary.pools[0].projected(), 86);
    assert_eq!(summary.issue(), None);
    assert!(summary.preflight().is_ok());
}

#[test]
fn reservation_is_a_floor_and_is_not_added_again_after_the_simulator_counts_it() {
    let mut f = Fixture::new();
    let now = Instant::now();
    f.add(10., 1., None);
    f.report(1, 10., OWNER, 80, 100, now);
    let pool = (f.world.main_region.unwrap(), OWNER, 0);
    f.tool.object_placer.parcel.reserve_publication(pool, 90, now);
    let before = f.tool.draft_parcel_review_at(&f.world, None, now);
    assert_eq!(
        (before.pools[0].current, before.pools[0].committed, before.pools[0].projected()),
        (80, 90, 96)
    );
    f.report(1, 10., OWNER, 90, 100, now + Duration::from_secs(1));
    let after = f.tool.draft_parcel_review_at(&f.world, None, now + Duration::from_secs(1));
    assert_eq!(
        (after.pools[0].current, after.pools[0].committed, after.pools[0].projected()),
        (90, 90, 96)
    );
    assert!(after.preflight().is_ok());
}

#[test]
fn same_time_draft_and_publication_counts_use_the_higher_usage_and_lower_capacity() {
    for (draft, publication) in [((80, 90), (96, 110)), ((96, 110), (80, 90))] {
        let mut f = Fixture::new();
        let now = Instant::now();
        f.add(10., 1., None);
        f.report(1, 10., OWNER, draft.0, draft.1, now);
        f.publication_report(1, 10., OWNER, publication.0, publication.1, now);
        let summary = f.tool.draft_parcel_review_at(&f.world, None, now);
        let pool = &summary.pools[0];
        assert_eq!((pool.current, pool.committed, pool.maximum, pool.projected()), (96, 96, 90, 102));
        assert!(summary.preflight().is_err());
    }
}

#[test]
fn publication_catch_up_remains_in_review_after_its_reservation_is_cleared_or_the_pointer_changes_owner() {
    let mut f = Fixture::new();
    let now = Instant::now();
    let entry = f.add(10., 1., None);
    f.report(1, 10., OWNER, 80, 100, now);
    let pool = (f.world.main_region.unwrap(), OWNER, 0);
    f.tool.object_placer.parcel.reserve_publication(pool, 90, now);
    f.publication_report(1, 10., OWNER, 96, 100, now + Duration::from_secs(1));
    assert_eq!(
        f.tool.object_placer.parcel.reserved_usage(pool, 80, now),
        80,
        "the publisher has reconciled and removed its floor"
    );
    for second in [1, 2] {
        if second == 2 {
            f.publication_report(3, 130., OTHER_OWNER, 10, 100, now + Duration::from_secs(second));
        }
        let summary = f.tool.draft_parcel_review_at(&f.world, None, now + Duration::from_secs(second));
        let usage = &summary.pools[0];
        assert_eq!((usage.current, usage.committed, usage.projected(), usage.over()), (96, 96, 102, 2));
        assert_eq!(summary.issues.get(&entry), Some(&DraftParcelIssue::Error));
        assert!(
            summary.preflight().is_err(),
            "the old review reading must not understate a confirmed charge"
        );
    }
    f.report(1, 10., OWNER, 83, 90, now + Duration::from_secs(3));
    let fresh = f.tool.draft_parcel_review_at(&f.world, None, now + Duration::from_secs(3));
    assert_eq!(
        (fresh.pools[0].current, fresh.pools[0].projected(), fresh.pools[0].maximum),
        (83, 89, 90),
        "a newer lower simulator count supersedes the historical publication observation"
    );
    assert!(fresh.preflight().is_ok());
    f.publication_report(1, 10., OWNER, 82, 88, now + Duration::from_secs(4));
    let newer = f.tool.draft_parcel_review_at(&f.world, None, now + Duration::from_secs(4));
    assert_eq!(
        (newer.pools[0].current, newer.pools[0].projected(), newer.pools[0].maximum),
        (82, 88, 88),
        "publication observations preserve the latest capacity as well as its count"
    );
    assert!(newer.preflight().is_ok());
}

#[test]
fn recovered_submission_makes_each_possible_pool_provisional_without_charging_observed_li_twice() {
    let mut f = Fixture::new();
    let now = Instant::now();
    let first = f.add(10., 1., None);
    let second = f.add(130., 1., None);
    let old = f.add(10., 1., Some(6));
    f.tool.draft_book.as_mut().unwrap().begin_publish(old).unwrap();
    f.report(1, 10., OWNER, 80, 100, now);
    f.report(2, 130., OTHER_OWNER, 30, 100, now);
    // No living receipt or reservation floor survived the reconnect. The
    // already-counted totals might include that old object, or it may be late.
    let summary = f.tool.draft_parcel_review_at(&f.world, Some(&[first, second]), now);
    assert_eq!((summary.count, summary.addition, summary.unknown), (2, 12, 0));
    assert!(summary.pools.iter().all(|pool| pool.unresolved == 1));
    assert!(
        summary
            .pools
            .iter()
            .all(|pool| pool.current == pool.committed && pool.projected() == pool.current + 6)
    );
    assert_eq!(summary.issues.get(&first), Some(&DraftParcelIssue::Warning));
    assert_eq!(summary.issues.get(&second), Some(&DraftParcelIssue::Warning));
    assert!(
        summary.preflight().is_ok(),
        "the explicit warning preserves the ordinary send-admission policy"
    );
    f.tool.draft_book.as_mut().unwrap().confirm_publish(old, Uuid::new_v4()).unwrap();
    let reconciled = f.tool.draft_parcel_review_at(&f.world, Some(&[first, second]), now);
    assert!(reconciled.pools.iter().all(|pool| pool.unresolved == 0));
    assert_eq!(reconciled.issue(), None);
    assert_eq!(
        reconciled.pools.iter().map(DraftPoolRow::projected).collect::<Vec<_>>(),
        summary.pools.iter().map(DraftPoolRow::projected).collect::<Vec<_>>()
    );
}

#[test]
fn unmeasured_scale_or_changed_inventory_never_reuses_a_saved_li_as_zero_or_exact() {
    let mut f = Fixture::new();
    let now = Instant::now();
    let known = f.add(10., 1., Some(1));
    let resized = f.add(10., 2., Some(1));
    f.report(1, 10., OWNER, 80, 100, now);
    let summary = f.tool.draft_parcel_review_at(&f.world, None, now);
    assert_eq!((summary.addition, summary.unknown), (6, 1));
    assert_eq!(summary.issue(), Some(DraftParcelIssue::Warning));
    assert!(summary.preflight().is_ok());
    f.world.inventory.items.get_mut(&ITEM).unwrap().asset_id = Uuid::new_v4();
    let changed = f.tool.draft_parcel_review_at(&f.world, Some(&[known, resized]), now);
    assert_eq!((changed.addition, changed.unknown), (0, 2));
    assert_eq!(changed.issue(), Some(DraftParcelIssue::Warning));
}

#[test]
fn exact_scope_blocks_missing_rows_stale_reports_denied_land_and_other_regions() {
    let mut f = Fixture::new();
    let now = Instant::now();
    let a = f.add(10., 1., None);
    assert!(f.tool.draft_parcel_review_at(&f.world, Some(&[a]), now).preflight().is_err());
    f.report(1, 10., OWNER, 80, 100, now);
    assert!(f.tool.draft_parcel_review_at(&f.world, Some(&[a]), now).preflight().is_ok());
    let removed = Uuid::new_v4();
    assert!(f.tool.publish_reviewed_local_entries(&f.world, &[a, removed]).is_err());
    assert!(
        !f.tool.draft_publishing(),
        "a changed scope must not enqueue its remaining valid rows"
    );
    let stale = f.tool.draft_parcel_review_at(&f.world, Some(&[a]), now + MAX_AGE);
    assert_eq!(stale.issues.get(&a), Some(&DraftParcelIssue::Pending));
    assert!(stale.preflight().is_err());
    let report = f.tool.draft_parcels.reports.values_mut().next().unwrap();
    Arc::make_mut(&mut report.parcel).flags = 0;
    let denied = f.tool.draft_parcel_review_at(&f.world, Some(&[a]), now);
    assert!(denied.parcels[0].denied);
    assert_eq!(denied.issues.get(&a), Some(&DraftParcelIssue::Error));
    assert!(denied.preflight().is_err());
    let outside = f.add(100_000., 1., None);
    let unsupported = f.tool.draft_parcel_review_at(&f.world, Some(&[outside]), now);
    assert_eq!(unsupported.outside_region, 1);
    assert_eq!(unsupported.issues.get(&outside), Some(&DraftParcelIssue::Error));
}

#[test]
fn permissions_and_auto_return_are_distinct_and_exemptions_follow_the_rez_group() {
    let agent = Uuid::from_u128(99);
    let group = Uuid::from_u128(100);
    let mut p = parcel(cell(1), 1);
    p.other_clean_time = 5;
    assert_eq!(auto_return(&p, agent, Uuid::nil()), Some(5));
    p.owner_id = agent;
    assert_eq!(auto_return(&p, agent, Uuid::nil()), None);
    p.owner_id = OWNER;
    p.group_id = group;
    assert_eq!(auto_return(&p, agent, group), None);
    assert_eq!(auto_return(&p, agent, Uuid::nil()), Some(5));
    p.other_clean_time = 0;
    assert_eq!(auto_return(&p, agent, Uuid::nil()), None);
    let mut f = Fixture::new();
    let now = Instant::now();
    f.add(10., 1., None);
    f.report(1, 10., OWNER, 80, 100, now);
    let report = f.tool.draft_parcels.reports.values_mut().next().unwrap();
    Arc::make_mut(&mut report.parcel).other_clean_time = 10;
    let summary = f.tool.draft_parcel_review_at(&f.world, None, now);
    assert_eq!(summary.parcels[0].auto_return, Some(10));
    assert!(!summary.parcels[0].denied);
    assert_eq!(summary.issue(), Some(DraftParcelIssue::Warning));
    assert!(
        summary.preflight().is_ok(),
        "the explicit confirmation can accept a sandbox return timer"
    );
}

#[test]
fn ownership_not_matching_group_association_controls_pool_identity() {
    let mut a = parcel(cell(1), 1);
    a.group_id = Uuid::from_u128(100);
    let mut b = parcel(cell(2), 2);
    b.group_id = a.group_id;
    b.owner_id = OTHER_OWNER;
    assert_ne!(pool_key(25, &a), pool_key(25, &b));
    b.owner_id = a.owner_id;
    assert_eq!(pool_key(25, &a), pool_key(25, &b));
    a.owner_id = Uuid::nil();
    b.owner_id = Uuid::nil();
    assert_ne!(pool_key(25, &a), pool_key(25, &b));
    assert_ne!(pool_key(25, &a), pool_key(26, &a));
}

#[test]
fn bonus_allowance_is_rounded_and_never_exceeds_known_region_capacity() {
    let mut p = parcel(cell(1), 1);
    p.max_prims = 100;
    p.prim_bonus = 1.5;
    assert_eq!(parcel_allowance(&p, 0), 150);
    assert_eq!(parcel_allowance(&p, 120), 120);
    p.prim_bonus = f32::NAN;
    assert_eq!(parcel_allowance(&p, 0), 100);
}

fn sequence(cmd: BuildCmd) -> i32 {
    let BuildCmd::ParcelRequest { sequence, .. } = cmd else {
        panic!("parcel request")
    };
    sequence
}

#[test]
fn requests_are_throttled_deduplicated_and_late_foreign_or_contradictory_replies_are_rejected() {
    let now = Instant::now();
    let a = cell(1);
    let b = cell(2);
    let mut cache = DraftParcels::default();
    let seq = sequence(cache.request(&BTreeSet::from([a]), now).unwrap());
    assert!(owns_sequence(seq));
    assert!(cache.request(&BTreeSet::from([b]), now).is_none());
    cache.reply(26, seq, Arc::new(parcel(a, 1)), now);
    assert!(cache.reports.is_empty());
    assert!(cache.pending.contains_key(&seq));
    cache.reply(25, seq, Arc::new(parcel(b, 2)), now);
    assert!(cache.reports.is_empty());
    let next = now + REQUEST_INTERVAL;
    let seq = sequence(cache.request(&BTreeSet::from([a]), next).unwrap());
    cache.reply(25, seq, Arc::new(parcel(a, 1)), next + REQUEST_TIMEOUT);
    assert!(cache.reports.is_empty());
    let next = next + REQUEST_TIMEOUT;
    let seq = sequence(cache.request(&BTreeSet::from([a]), next).unwrap());
    cache.reply(25, seq, Arc::new(parcel(a, 1)), next);
    assert!(cache.report(a).is_some());
    assert!(cache.request(&BTreeSet::from([a]), next + REQUEST_INTERVAL).is_none());
}

#[test]
fn an_old_reply_cannot_restore_a_parcel_shape_after_a_newer_subdivision_or_owner_change() {
    let now = Instant::now();
    let a = cell(1);
    let b = cell(2);
    let mut cache = DraftParcels::default();
    let old = sequence(cache.request(&BTreeSet::from([a]), now).unwrap());
    let later = now + REQUEST_INTERVAL;
    let new = sequence(cache.request(&BTreeSet::from([b]), later).unwrap());
    cache.reply(25, new, Arc::new(parcel(b, 2)), later);
    let mut joined = parcel(a, 1);
    let bit = (b.y * b.columns + b.x) as usize;
    joined.bitmap[bit / 8] |= 1 << (bit % 8);
    cache.reply(25, old, Arc::new(joined), later);
    assert_eq!(cache.report(b).unwrap().parcel.local_id, 2);
    assert!(cache.report(a).is_none());
    // A newer merge invalidates the old overlapping shape completely.
    let later = later + REQUEST_INTERVAL;
    let new = sequence(cache.request(&BTreeSet::from([a]), later).unwrap());
    let mut joined = parcel(a, 3);
    joined.bitmap[bit / 8] |= 1 << (bit % 8);
    cache.reply(25, new, Arc::new(joined), later);
    assert_eq!(cache.reports.len(), 1);
    assert_eq!(cache.report(b).unwrap().parcel.local_id, 3);
}

#[test]
fn missing_bitmap_does_not_extend_an_l_shaped_parcel_over_its_hole() {
    let a = cell(1);
    let mut p = parcel(a, 1);
    p.bitmap.clear();
    p.aabb_min = Vec3::ZERO;
    p.aabb_max = Vec3::new(16., 16., 0.);
    p.area = 128;
    let mut report = Report {
        cell: a,
        parcel: Arc::new(p),
        sampled: Instant::now(),
    };
    assert!(report.covers(a));
    assert!(!report.covers(cell(2)));
    Arc::make_mut(&mut report.parcel).area = 256;
    assert!(report.covers(cell(2)));
    assert!(!report.covers(cell(4)));
}

#[test]
fn account_reset_keeps_sequence_isolation_but_discards_old_account_data_and_requests() {
    let now = Instant::now();
    let a = cell(1);
    let mut cache = DraftParcels::default();
    let old = sequence(cache.request(&BTreeSet::from([a]), now).unwrap());
    cache.reset(Some((Uuid::new_v4(), 25, Uuid::new_v4())));
    let new = sequence(cache.request(&BTreeSet::from([a]), now).unwrap());
    assert_ne!(old, new);
    cache.reply(25, old, Arc::new(parcel(a, 1)), now);
    assert!(cache.reports.is_empty());
    cache.reply(25, new, Arc::new(parcel(a, 1)), now);
    assert_eq!(cache.reports.len(), 1);
}

#[test]
fn confirmation_queries_its_exact_scope_before_unrelated_background_drafts() {
    let mut f = Fixture::new();
    let now = Instant::now();
    f.tool.update_draft_parcels(&f.world, &BuildSettings::default(), now);
    f.add(10., 1., None);
    let selected = f.add(130., 1., None);
    f.tool.prioritize_draft_parcels(&[selected]);
    f.tool
        .update_draft_parcels(&f.world, &BuildSettings::default(), now + REQUEST_INTERVAL);
    assert_eq!(f.tool.draft_parcels.pending.len(), 1);
    assert_eq!(f.tool.draft_parcels.pending.values().next().unwrap().cell, f.cell(130.));
}

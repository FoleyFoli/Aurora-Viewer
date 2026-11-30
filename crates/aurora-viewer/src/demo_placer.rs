//! Offline placement workshop. The shipped example starts with two linked
//! originals. The fresh variant exercises import and the measured variant also
//! puts two reference copies in the world.
use super::{HANDLE, floor_at};
use crate::build::{BuildTool, Tool, demo_sim::DemoSim};
use crate::world::{World, inventory::Inventory, objects::ObjKey};
use aurora_net::{
    NetEvent, ParcelInfo, RegionHandle,
    build::BuildCmd,
    inventory::{InvFolder, InvItem},
    objects::ObjectUpdate,
};
use glam::Vec3;
use std::sync::Arc;
use uuid::Uuid;

const BASE: u128 = 0xF170_0000_0000_0000_0000_0000_0000_0000;
const BASALT: Uuid = Uuid::from_u128(BASE + 8);
const LIMESTONE: Uuid = Uuid::from_u128(BASE + 9);

pub fn enabled() -> bool {
    std::env::var("AURORA_DEMO_PLACER").is_ok_and(|v| {
        matches!(
            v.as_str(),
            "1" | "fresh" | "example" | "local" | "boundary" | "parcels" | "parcels-no-entry"
        )
    })
}

fn folder(inv: &mut Inventory, parent: Uuid, slot: u128, name: &str) -> Uuid {
    if let Some(f) = inv
        .folders
        .values()
        .find(|f| f.info.parent == parent && f.info.name == name && !f.library)
    {
        return f.info.id;
    }
    let id = Uuid::from_u128(BASE + slot);
    inv.created_folders(vec![InvFolder {
        id,
        parent,
        name: name.to_owned(),
        type_default: -1,
        version: 1,
        ..Default::default()
    }]);
    id
}

/// The eastern limit is x = 256 m. The two unlinked roots start at
/// x = 251 m and 254 m so the leading root runs out of room first.
fn boundary_focus() -> Vec3 {
    Vec3::new(252.5, 125.5, floor_at(252.5, 125.5).max(23.) + 1.)
}

pub fn seed(world: &mut World, tool: &mut BuildTool, sim: &mut DemoSim) -> Option<Vec3> {
    let mode = std::env::var("AURORA_DEMO_PLACER").unwrap_or_default();
    let boundary = mode == "boundary" && world.main_region == Some(HANDLE);
    if boundary {
        world.agent.position = boundary_focus() + Vec3::new(-5., -5., 1.);
    }
    seed_workshop(world, tool, sim, mode != "fresh", mode == "1" || boundary, boundary);
    if mode == "local" && world.main_region == Some(HANDLE) && !world.inventory.root.is_nil() {
        tool.use_memory_draft(world);
        tool.enter_arrange_select(world);
    }
    if matches!(mode.as_str(), "parcels" | "parcels-no-entry") && world.main_region == Some(HANDLE) {
        let parcels = WorkshopParcels::new(world.agent_id, mode == "parcels");
        world.parcel = parcels.report_at(world.agent.position, std::iter::empty());
        sim.placement_parcels = Some(parcels);
    }
    boundary.then(boundary_focus)
}

fn seed_workshop(world: &mut World, tool: &mut BuildTool, sim: &mut DemoSim, with_pack: bool, references: bool, boundary: bool) {
    if world.main_region != Some(HANDLE) || world.inventory.root.is_nil() {
        return;
    }
    let inv = &mut world.inventory;
    let root = inv.root;
    let pack = with_pack.then(|| {
        let library = folder(inv, root, 1, crate::world::wearable_favorites::ROOT);
        let packs = folder(inv, library, 2, "Asset Packs");
        folder(
            inv,
            packs,
            3,
            if references {
                "Garden paving"
            } else {
                crate::build::object_placer_source::EXAMPLE_PACK
            },
        )
    });
    let objects = inv.system_folder(6).unwrap_or(root);
    let originals = folder(inv, objects, 4, "Workshop paving");
    let mut items = vec![];
    for (id, name) in [(BASALT, "Basalt step"), (LIMESTONE, "Limestone paver")] {
        let original = InvItem {
            id,
            parent: originals,
            owner: world.agent_id,
            creator: world.agent_id,
            name: name.into(),
            asset_type: 6,
            inv_type: 6,
            asset_id: Uuid::from_u128(id.as_u128() + 20),
            base_mask: 0x7fff_ffff,
            owner_mask: 0x7fff_ffff,
            next_owner_mask: 0x7fff_ffff,
            ..Default::default()
        };
        if let Some(pack) = pack {
            items.push(InvItem {
                id: Uuid::from_u128(id.as_u128() + 10),
                parent: pack,
                asset_type: 24,
                asset_id: id,
                ..original.clone()
            });
        }
        items.push(original);
    }
    inv.add_items(items);
    // The two reference stones account for the last 2 LI in the initial 340.
    world.parcel = Some(Arc::new(ParcelInfo {
        local_id: 1,
        owner_id: world.agent_id,
        sim_total_prims: if references { 338 } else { 340 },
        sim_max_prims: 800,
        area: 65536,
        bitmap: vec![255; 512],
        ..Default::default()
    }));
    tool.open_build(Tool::ObjectPlacer);
    tool.selection.clear();
    let Some(pack) = pack else { return };
    tool.object_placer.sources.select(&world.inventory, pack);
    if !references {
        return;
    }
    let mut roots = Vec::new();
    let positions = if boundary {
        [(251., 125.), (254., 126.)]
    } else {
        [(141., 125.), (142., 126.)]
    };
    for (item, (x, y)) in [BASALT, LIMESTONE].into_iter().zip(positions) {
        let height = if boundary { boundary_focus().z } else { floor_at(x, y) };
        let at = Vec3::new(x, y, height);
        let Some(BuildCmd::RezInventory(mut rez)) = crate::app::inventory_drag::placer_request(world, item, at + Vec3::Z * 2., (at, None))
        else {
            continue;
        };
        rez.selected = false;
        for event in sim.reply(world, &BuildCmd::RezInventory(rez)) {
            if let NetEvent::ObjectUpdates { handle, objects } = &event {
                for o in objects {
                    roots.push((item, o.full_id));
                    tool.selection.push(ObjKey {
                        region: *handle,
                        local_id: o.local_id,
                    });
                }
            }
            world.apply(event);
        }
    }
    let select = BuildCmd::Select {
        handle: HANDLE,
        local_ids: tool.selection.iter().map(|k| k.local_id).collect(),
    };
    for event in sim.reply(world, &select) {
        if let Some(NetEvent::ObjectProperties(props)) = world.apply(event) {
            tool.on_properties(world, props);
        }
    }
    // Complete the capability round trip before opening the first preview.
    // Only this request belongs to the fixture; preserve earlier user/UI work.
    let sent = tool.out.len();
    tool.ask_costs(HANDLE, roots.iter().map(|(_, root)| *root).collect());
    for cmd in tool.out.split_off(sent) {
        if let aurora_net::NetCommand::Build(cmd) = cmd {
            for event in sim.reply(world, &cmd) {
                if let Some(NetEvent::CapReply { tag, result }) = world.apply(event) {
                    tool.on_cap_reply(world, tag, result);
                }
            }
        }
    }
    for (item, root) in roots {
        tool.trust_demo_placer_rez(world, sim, item, root);
    }
}

/// Two real, disjoint 4 m cell bitmaps split the plaza at local Y = 128.
pub(crate) struct WorkshopParcels([Arc<ParcelInfo>; 2]);

impl WorkshopParcels {
    pub(crate) fn new(agent: Uuid, north_entry: bool) -> Self {
        use aurora_net::parcel_flags::{ALLOW_ALL_OBJECT_ENTRY, CREATE_OBJECTS};
        Self(std::array::from_fn(|side| {
            let north = side == 1;
            let mut bitmap = vec![0; 512];
            bitmap[side * 256..(side + 1) * 256].fill(255);
            let low = side as f32 * 128.;
            let used = if north { 80 } else { 340 };
            Arc::new(ParcelInfo {
                local_id: side as i32 + 1,
                name: if north { "Workshop North" } else { "Workshop South" }.into(),
                owner_id: if north { crate::demo::DEMO_NOVA } else { agent },
                flags: CREATE_OBJECTS | if !north || north_entry { ALLOW_ALL_OBJECT_ENTRY } else { 0 },
                area: 32768,
                aabb_min: Vec3::new(0., low, 0.),
                aabb_max: Vec3::new(256., low + 128., 0.),
                bitmap,
                prim_bonus: 1.,
                sim_total_prims: used,
                total_prims: used,
                owner_prims: used,
                sim_max_prims: 800,
                max_prims: 800,
                ..Default::default()
            })
        }))
    }

    fn side(point: Vec3) -> Option<usize> {
        ((0.0..256.).contains(&point.x) && (0.0..256.).contains(&point.y)).then_some(usize::from(point.y >= 128.))
    }

    pub(crate) fn entry_allowed(&self, from: Vec3, to: Vec3) -> bool {
        let Some(side) = Self::side(to) else { return false };
        Self::side(from) == Some(side) || self.0[side].flags & aurora_net::parcel_flags::ALLOW_ALL_OBJECT_ENTRY != 0
    }

    /// Both parcels have a different owner, so moving a workshop paver transfers
    /// its 1 LI between their independent SimWideTotalPrims pools.
    pub(crate) fn report_at(&self, point: Vec3, roots: impl Iterator<Item = (Uuid, Vec3)>) -> Option<Arc<ParcelInfo>> {
        let side = Self::side(point)?;
        let mut result = Arc::clone(&self.0[side]);
        for (owner, _) in roots.filter(|(_, p)| Self::side(*p) == Some(side)) {
            let p = Arc::make_mut(&mut result);
            p.sim_total_prims += 1;
            p.total_prims += 1;
            if owner == p.owner_id {
                p.owner_prims += 1;
            } else {
                p.other_prims += 1;
            }
        }
        Some(result)
    }
}

/// Shape the demo simulator uses every time either original is rezzed.
pub fn shape(item: Uuid, o: &mut ObjectUpdate) {
    use aurora_prim::params::{LL_PCODE_PATH_LINE, LL_PCODE_PROFILE_CIRCLE, LL_PCODE_PROFILE_SQUARE};
    let (profile, scale, color) = match item {
        BASALT => (LL_PCODE_PROFILE_CIRCLE, Vec3::new(0.8, 1.15, 0.34), [0.28, 0.36, 0.40, 1.0]),
        LIMESTONE => (LL_PCODE_PROFILE_SQUARE, Vec3::new(1.4, 0.68, 0.22), [0.81, 0.74, 0.57, 1.0]),
        _ => return,
    };
    o.volume = super::shape(LL_PCODE_PATH_LINE, profile, 100, 0, 0);
    o.texture_entry = Some(super::te(color, 0, false, 0.0));
    o.position.z += (scale.z - o.scale.z) / 2.;
    o.scale = scale;
    o.text.clear();
}

/// The offline simulator's declared static walk surface is its fixed plaza
/// and surrounding ground. Newly placed pavers are outside this mesh.
pub fn navpoint(region: RegionHandle, point: [f32; 3]) -> Option<[f32; 3]> {
    let [x, y, z] = point;
    if region != HANDLE || !(0.0..256.0).contains(&x) || !(0.0..256.0).contains(&y) {
        return None;
    }
    let floor = floor_at(x, y);
    ((floor - z).abs() <= 0.7).then_some([x, y, floor])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn workshop_opens_a_measured_pack_with_two_different_assets_and_a_verified_parcel() {
        use aurora_net::NetCommand;
        use std::time::Instant;
        let mut world = World::new(Arc::new(crate::scene::avatar::AvatarLibrary::load()));
        for e in crate::demo::events() {
            world.apply(e);
        }
        crate::world::bridge::demo::seed(&mut world);
        let mut tool = BuildTool::default();
        let mut sim = DemoSim::default();
        seed_workshop(&mut world, &mut tool, &mut sim, true, true, false);
        assert_eq!(tool.tool, Tool::ObjectPlacer);
        assert_eq!(tool.selection.len(), 2);
        tool.object_placer.sources.refresh(&mut world.inventory);
        assert_eq!(tool.object_placer.sources.candidates, vec![BASALT, LIMESTONE]);
        let now = Instant::now();
        let request = tool
            .object_placer
            .parcel
            .track(&world, Some(Vec3::new(140., 130., 25.)), now)
            .unwrap();
        let mut commands = std::mem::take(&mut tool.out);
        commands.push(NetCommand::Build(request));
        for cmd in commands {
            if let NetCommand::Build(cmd) = cmd {
                for event in sim.reply(&world, &cmd) {
                    match world.apply(event) {
                        Some(NetEvent::CapReply { tag, result }) => tool.on_cap_reply(&mut world, tag, result),
                        Some(NetEvent::SelectedParcel { handle, sequence, parcel }) => tool.on_selected_parcel(handle, sequence, parcel),
                        _ => {}
                    }
                }
            }
        }
        tool.observe_selected_placer_sources(&world);
        assert_eq!(tool.object_placer.estimate(BASALT), Some(1));
        assert_eq!(tool.object_placer.estimate(LIMESTONE), Some(1));
        assert_eq!(tool.object_placer.parcel.reading(Instant::now()), Some((340, 800)));
    }

    #[test]
    fn arrange_boundary_workshop_starts_two_separate_roots_close_to_east_edge() {
        let mut world = World::new(Arc::new(crate::scene::avatar::AvatarLibrary::load()));
        for event in crate::demo::events() {
            world.apply(event);
        }
        crate::world::bridge::demo::seed(&mut world);
        let mut tool = BuildTool::default();
        let mut sim = DemoSim::default();
        seed_workshop(&mut world, &mut tool, &mut sim, true, true, true);
        let mut positions: Vec<_> = tool
            .selection
            .iter()
            .filter_map(|key| world.objects.index_of(key))
            .filter_map(|index| world.objects.get(index).map(|o| o.position))
            .collect();
        positions.sort_by(|a, b| a.x.total_cmp(&b.x));
        assert_eq!(positions.len(), 2);
        assert!((positions[0].x - 251.).abs() < 0.01);
        assert!((positions[1].x - 254.).abs() < 0.01);
        assert!(((positions[1] - positions[0]).y - 1.).abs() < 0.01);
    }

    #[test]
    fn placement_example_workshop_opens_ready_without_rezzing_or_prequoting_a_sample() {
        let mut world = World::new(Arc::new(crate::scene::avatar::AvatarLibrary::load()));
        for event in crate::demo::events() {
            world.apply(event);
        }
        let mut tool = BuildTool::default();
        let mut sim = DemoSim::default();
        seed_workshop(&mut world, &mut tool, &mut sim, true, false, false);
        assert_eq!(tool.tool, Tool::ObjectPlacer);
        assert!(tool.selection.is_empty());
        tool.object_placer.sources.refresh(&mut world.inventory);
        let pack = tool.object_placer.sources.selected.unwrap();
        assert_eq!(
            world.inventory.folders[&pack].info.name,
            crate::build::object_placer_source::EXAMPLE_PACK
        );
        assert_eq!(tool.object_placer.sources.candidates, vec![BASALT, LIMESTONE]);
        assert_eq!(tool.object_placer.estimate(BASALT), None);
        assert!(
            world.inventory.folders[&pack]
                .items
                .iter()
                .all(|id| world.inventory.items[id].asset_type == 24)
        );
        assert_eq!(world.parcel.as_ref().unwrap().sim_total_prims, 340);
    }

    #[test]
    fn fresh_placer_workshop_has_inventory_originals_but_no_pack_or_cached_cost() {
        let mut world = World::new(Arc::new(crate::scene::avatar::AvatarLibrary::load()));
        for event in crate::demo::events() {
            world.apply(event);
        }
        crate::world::bridge::demo::seed(&mut world);
        let mut tool = BuildTool::default();
        let mut sim = DemoSim::default();
        seed_workshop(&mut world, &mut tool, &mut sim, false, false, false);
        assert_eq!(tool.tool, Tool::ObjectPlacer);
        assert!(tool.selection.is_empty());
        assert!(crate::build::object_placer_source::pack_root(&world.inventory).is_none());
        tool.object_placer.sources.refresh(&mut world.inventory);
        assert!(tool.object_placer.sources.candidates.is_empty());
        for id in [BASALT, LIMESTONE] {
            assert_eq!(world.inventory.items[&id].asset_type, 6);
            assert_eq!(tool.object_placer.estimate(id), None);
        }
        assert_eq!(world.parcel.as_ref().unwrap().sim_total_prims, 340);
        let source = world.inventory.items[&BASALT].parent;
        tool.object_placer.sources.browse(&world.inventory);
        tool.object_placer.sources.browse_inventory(&world.inventory, None);
        let (change, focus) =
            crate::build::object_placer_source::add_links(&mut world.inventory, None, &[source], &mut tool.object_placer.sources, false)
                .expect("source and destination are loaded")
                .expect("the first manual import has members");
        let request = Uuid::new_v4();
        tool.object_placer.sources.begin_write(request, focus);
        let reply = crate::world::inventory::actions::demo_mutate(&mut world.inventory, world.agent_id, change).unwrap();
        assert!(tool.object_placer.sources.finish_write(request, Some(&reply.created)));
        world.inventory.apply(reply.contents);
        tool.object_placer.sources.refresh(&mut world.inventory);
        assert_eq!(tool.object_placer.sources.picker_item, Some(focus));
        assert!(tool.object_placer.sources.selected.is_none());
        assert!(tool.object_placer.sources.candidates.is_empty());
        assert!(tool.object_placer.sources.confirm_pack_row(&world.inventory, focus));
        tool.object_placer.sources.refresh(&mut world.inventory);
        assert_eq!(tool.object_placer.sources.selected, Some(focus));
        assert!(!tool.arrange_placing());
        assert!(tool.staged_placer_root().is_none());
        assert_eq!(tool.object_placer.sources.candidates, vec![BASALT, LIMESTONE]);
        for id in [BASALT, LIMESTONE] {
            assert_eq!(world.inventory.items[&id].parent, source);
        }
        assert!(
            world.inventory.folders[&focus]
                .items
                .iter()
                .all(|id| world.inventory.items[id].asset_type == 24)
        );
    }

    #[test]
    fn placement_parcel_workshop_has_distinct_pool_reports_and_moves_the_same_paver() {
        use aurora_net::build::{TransformUpdate, derez};
        use std::time::{Duration, Instant};
        fn counts(sim: &mut DemoSim, world: &World, y: f32) -> (i32, i32) {
            let ev = sim.reply(
                world,
                &BuildCmd::ParcelRequest {
                    handle: HANDLE,
                    sequence: 60101,
                    snap: true,
                    west: 140.,
                    south: y,
                    east: 142.,
                    north: y + 1.,
                },
            );
            let [NetEvent::SelectedParcel { parcel, .. }] = ev.as_slice() else {
                panic!("expected selected parcel")
            };
            assert_eq!(parcel.area, 32_768);
            assert_eq!((parcel.max_prims, parcel.sim_max_prims), (800, 800));
            assert_eq!(parcel.bitmap.iter().map(|b| b.count_ones()).sum::<u32>(), 2048);
            let bit = |cy: usize| parcel.bitmap[(cy * 64 + 35) / 8] & (1 << (35 % 8)) != 0;
            assert_eq!((bit(31), bit(32)), (y < 128., y >= 128.));
            assert_eq!(parcel.total_prims, parcel.sim_total_prims);
            (parcel.local_id, parcel.sim_total_prims)
        }
        let mut world = World::new(Arc::new(crate::scene::avatar::AvatarLibrary::load()));
        for event in crate::demo::events() {
            world.apply(event);
        }
        let mut tool = BuildTool::default();
        let mut sim = DemoSim::default();
        seed_workshop(&mut world, &mut tool, &mut sim, true, false, false);
        sim.placement_parcels = Some(WorkshopParcels::new(world.agent_id, true));
        let a = Vec3::new(140., 125., floor_at(140., 125.));
        let b = Vec3::new(140., 131., floor_at(140., 131.) + 0.17);
        let rez = crate::app::inventory_drag::placer_request(&world, BASALT, a + Vec3::Z * 2., (a, None)).unwrap();
        let events = sim.reply(&world, &rez);
        let (id, local_id) = events
            .iter()
            .find_map(|e| {
                if let NetEvent::ObjectUpdates { objects, .. } = e {
                    objects.first().map(|o| (o.full_id, o.local_id))
                } else {
                    None
                }
            })
            .unwrap();
        for e in events {
            world.apply(e);
        }
        assert_eq!(
            (counts(&mut sim, &world, 125.), counts(&mut sim, &world, 131.)),
            ((1, 341), (2, 80))
        );
        let move_to = |p| BuildCmd::Transform {
            handle: HANDLE,
            updates: vec![TransformUpdate {
                local_id,
                position: Some(p),
                rotation: None,
                scale: None,
                linked: true,
                uniform: false,
            }],
        };
        for (target, allow, expect, usage) in [
            (b, true, b, ((1, 340), (2, 81))),
            (a, true, a, ((1, 341), (2, 80))),
            (b, false, a, ((1, 341), (2, 80))),
        ] {
            sim.placement_parcels = Some(WorkshopParcels::new(world.agent_id, allow));
            let mut echoes = sim.reply(&world, &move_to(target));
            // A parcel reply reflects the simulator move even before the viewer
            // processes the returned ObjectUpdate.
            assert_eq!((counts(&mut sim, &world, 125.), counts(&mut sim, &world, 131.)), usage);
            echoes.extend(sim.arrived(Instant::now() + Duration::from_secs(60)));
            assert!(echoes.iter().any(|e| matches!(e,NetEvent::ObjectUpdates{objects,..} if objects.iter().any(|o|o.full_id==id && o.local_id==local_id && o.position==expect))));
            for e in echoes {
                world.apply(e);
            }
        }
        let cmd = BuildCmd::DeRez {
            handle: HANDLE,
            local_ids: vec![local_id],
            destination: derez::TRASH,
            destination_id: Uuid::nil(),
            group_id: Uuid::nil(),
        };
        for e in sim.reply(&world, &cmd) {
            world.apply(e);
        }
        assert!(world.objects.index_of_uuid(&id).is_none());
        assert_eq!(
            (counts(&mut sim, &world, 125.), counts(&mut sim, &world, 131.)),
            ((1, 340), (2, 80))
        );
    }

    #[test]
    fn offline_mesh_accepts_walkable_floor_and_rejects_distant_surfaces() {
        let floor = floor_at(140., 130.);
        assert_eq!(navpoint(HANDLE, [140., 130., floor + 0.2]), Some([140., 130., floor]));
        assert!(navpoint(HANDLE, [140., 130., floor + 2.0]).is_none());
        assert!(navpoint(HANDLE, [256., 130., floor]).is_none());
        assert!(navpoint(HANDLE + 1, [140., 130., floor]).is_none());
    }
}

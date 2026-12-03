//! Inventory gestures create region-local poses. The renderer receives only
//! positions; the same saved poses are handed to the explicit/live rez queue.
use super::*;
use crate::build::{Mods, local_draft::DraftEntry, object_placer_source, placer_surface::SurfaceHit};
use crate::scene::arrange_preview::PreviewInstance;

#[derive(Default)]
pub(super) struct DraftInput {
    ghosts: Vec<DraftEntry>,
    pub(super) panel_dirty: bool,
    context: Option<(Uuid, RegionHandle)>,
    pub(super) press: Option<(f32, f32)>,
    pub(super) handle: Option<(Uuid, Uuid)>,
}

pub(super) fn bits(seed: u64, index: usize) -> u64 {
    let mut v = seed.wrapping_add((index as u64 + 1).wrapping_mul(0x9e3779b97f4a7c15));
    v = (v ^ (v >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    v = (v ^ (v >> 27)).wrapping_mul(0x94d049bb133111eb);
    v ^ (v >> 31)
}

#[derive(Clone, Copy, PartialEq)]
pub(in crate::build) struct LayoutInputs {
    item: Option<Uuid>,
    inventory: u64,
    appearances: u64,
    measurements: u64,
    filter_revision: u64,
    random_item: bool,
    slope: bool,
    stable_terrain: bool,
    max_slope: f32,
    offset_revision: u64,
    transform: LayoutTransform,
    mode: SurfaceMode,
    cap: Option<u32>,
    allow_unmeasured: bool,
}

impl ObjectPlacer {
    pub(in crate::build) fn layout_inputs(
        &mut self,
        world: &World,
        scene: &Scene,
        transform: LayoutTransform,
        measurements: u64,
    ) -> LayoutInputs {
        let item = self.sources.current_item(world);
        LayoutInputs {
            item,
            inventory: world.inventory.generation,
            appearances: scene.arrange_template_revision(),
            measurements,
            filter_revision: self.sources.filter_revision,
            random_item: self.sources.random,
            slope: self.follow_slope,
            stable_terrain: self.stable_terrain,
            max_slope: self.max_slope_degrees,
            offset_revision: self.offsets.poll_revision(),
            transform,
            mode: self.mode,
            cap: self.max_li,
            allow_unmeasured: self.allow_unmeasured,
        }
    }

    pub(in crate::build) fn draft_original_size(&self, world: &World, item: Uuid) -> Option<Vec3> {
        self.samples
            .get(&item)
            .filter(|s| world.inventory.items.get(&item).is_some_and(|row| row.asset_id == s.asset))
            .map(|s| s.authored_size)
            .filter(|s| s.is_finite() && s.min_element() > 0.)
    }

    pub(in crate::build) fn saved_scale_estimate(&self, world: &World, item: Uuid, scale: Vec3) -> Option<u32> {
        let original = self.draft_original_size(world, item)?;
        self.samples.get(&item).filter(|sample| sample.fresh_rez)?.quote(original * scale)
    }

    /// Scale uses the original owned inventory row and a verified, modifiable,
    /// single root. The same check is used for gestures and saved-row edits.
    pub(in crate::build) fn draft_scalable(&self, world: &World, item: Uuid) -> bool {
        self.draft_scale_class(world, item) == PlacementScale::Ready
    }

    pub(in crate::build) fn draft_scale_class(&self, world: &World, item: Uuid) -> PlacementScale {
        use PlacementScale::*;
        let Some(source) = world.inventory.items.get(&item) else {
            return Waiting;
        };
        if object_placer_source::object(&world.inventory, item) != Some(item) {
            return Waiting;
        }
        if crate::world::inventory::actions::held(&world.inventory, source) & crate::world::inventory::actions::MODIFY == 0 {
            return Restricted;
        }
        let Some(sample) = self.samples.get(&item) else { return Waiting };
        if !sample.fresh_rez || sample.asset != source.asset_id {
            return Waiting;
        }
        let Some(idx) = world.objects.index_of_uuid(&sample.root) else {
            return sample.prepared_scale.unwrap_or(Waiting);
        };
        let Some(o) = world.objects.get(idx) else { return Waiting };
        if o.parent_id != 0 || !same_dimensions(o.scale, sample.shown_size) {
            return Waiting;
        }
        if !world.objects.children_of(&o.key).is_empty() {
            return Linked;
        }
        if o.pcode == aurora_prim::params::LL_PCODE_LEGACY_GRASS {
            return NativeGrass;
        }
        if !super::super::can_transform(world, idx, false, super::super::EditMode::Stretch) {
            return Restricted;
        }
        Ready
    }

    /// Call only on the positively identified sample after its
    /// linkset template is complete, while the object still streams.
    pub(super) fn remember_draft_scale(&mut self, world: &World, item: Uuid) {
        let measured = self.draft_scale_class(world, item);
        if let Some(s) = self.samples.get_mut(&item) {
            s.prepared_scale = Some(measured);
        }
    }
}

impl BuildTool {
    /// A scope switch expires every uncommitted input gesture. The closed
    /// region's journal has already recorded every accepted stamp.
    pub(crate) fn reset_draft_gestures(&mut self) {
        self.scene_history = Default::default();
        self.leave_arrange_select();
        self.reset_auto_preparation();
        self.arrange_line = None;
        self.arrange_brush = Default::default();
        self.arrange_batch = None;
        self.clear_arrange_selection();
        let p = &mut self.object_placer;
        p.draft_input = Default::default();
        p.sources.sample = Default::default();
        p.direct.reset(p.sources.manual_revision);
        p.finish_adjustment(true);
        p.variation = None;
        p.locked = None;
        p.released = None;
        p.blur();
        self.placement_aim = Default::default();
    }

    pub(in crate::build) fn missing_draft_scope(&self, world: &World) -> bool {
        self.draft_inventory_input() && (world.teleporting || !self.draft_context_matches(world))
    }

    pub(in crate::build) fn draft_inventory_input(&self) -> bool {
        self.local_mode || self.draft_book.is_some()
    }

    pub(crate) fn has_direct_draft(&self) -> bool {
        self.object_placer.draft_input.handle.is_some()
            && self.arrange_line.is_none()
            && !self.brush_enabled()
            && !self.arrange_sample_busy()
    }

    pub(in crate::build) fn clear_draft_aims(&mut self) {
        self.object_placer.draft_input.handle = None;
        self.object_placer.draft_input.ghosts.clear();
        self.object_placer.draft_input.press = None;
    }

    pub(in crate::build) fn line_aim_entries(&self) -> &[DraftEntry] {
        &self.object_placer.draft_input.ghosts
    }

    pub(in crate::build) fn aims_visible(&self, world: &World) -> bool {
        self.open
            && self.tool == Tool::ObjectPlacer
            && self.draft_context_matches(world)
            && !world.rlva.has("showinv")
            && !world.rlva_drops_picks()
            && !self.arrange_sample_busy()
            && self.object_placer.sources.picker.is_none()
            && self.object_placer.draft_input.context == world.main_region.map(|handle| (world.agent_id, handle))
    }

    pub(crate) fn append_draft_aims(&self, world: &World, out: &mut Vec<PreviewInstance>) {
        if !self.aims_visible(world) {
            return;
        }
        let Some(handle) = world.main_region else { return };
        let input = &self.object_placer.draft_input;
        let Some(off) = world.region_offset(handle) else { return };
        // During a saved-line edit its guide replaces the journal instances.
        // Retain the real slot IDs for hit testing; new tentative slots have none.
        let line = self.active_line_id().and_then(|id| self.draft_book.as_ref()?.line(id));
        out.extend(input.ghosts.iter().enumerate().map(|(slot, e)| {
            let member = line
                .and_then(|line| line.members.get(slot))
                .copied()
                .filter(|id| self.line_replaces_preview(*id));
            PreviewInstance {
                entry_id: member,
                saved_local: member.is_some(),
                review_marker: false,
                item: e.item,
                position: off + Vec3::from_array(e.position),
                rotation: Quat::from_array(e.rotation),
                scale: Vec3::from_array(e.scale),
            }
        }));
    }

    /// The local preview has no simulator UUID. Use the pose actually submitted
    /// to the renderer and the cached linkset's root-relative bounds.
    pub(super) fn direct_draft_guide(&self, world: &World, scene: &Scene) -> Option<(Uuid, TransformGuide)> {
        let p = &self.object_placer;
        let (item, id) = p.draft_input.handle?;
        let aim = p.aim.filter(|a| a.item == item)?;
        let region = world.main_region?;
        if !self.has_direct_draft() || !self.aims_visible(world) {
            return None;
        }
        let [entry] = p.draft_input.ghosts.as_slice() else { return None };
        if entry.item != item {
            return None;
        }
        let root = world.region_offset(region)? + Vec3::from_array(entry.position);
        let rotation = Quat::from_array(entry.rotation);
        let scale = Vec3::from_array(entry.scale);
        let (lo, hi) = scene
            .arrange_template_pose(world, item)
            .map(|(_, _, lo, hi, _)| (lo, hi))
            .unwrap_or_else(|| {
                let half = p
                    .samples
                    .get(&item)
                    .filter(|s| world.inventory.items.get(&item).is_some_and(|it| it.asset_id == s.asset))
                    .map_or(Vec3::splat(0.5), |sample| sample.authored_size * 0.5);
                (-half, half)
            });
        let bounds = super::super::Bounds {
            center: root + rotation * ((lo + hi) * 0.5 * scale),
            rotation,
            half: (hi - lo) * 0.5 * scale,
        };
        Some((
            id,
            TransformGuide {
                bounds,
                turn: Quat::from_rotation_arc(Vec3::Z, placement_axis(p.follow_slope, aim.normal)),
                contact: aim.contact,
                heading: p.current_heading(),
                offset: p.current_offset(item),
                percent: aim.size,
            },
        ))
    }

    /// One deterministic draw per slot. Dragging an anchor, moving the brush,
    /// or changing frame rate cannot shuffle a pack or reroll its transforms.
    pub(in crate::build) fn draft_at_hits(
        &mut self,
        world: &World,
        scene: &Scene,
        hits: &[SurfaceHit],
        seed: u64,
        start: usize,
        line_headings: Option<&[f32]>,
        direct: bool,
        mut accepted: Option<&mut Vec<usize>>,
    ) -> Vec<DraftEntry> {
        if world.teleporting
            || !self.draft_context_matches(world)
            || world.rlva.has("showinv")
            || !world.rlva_can_rez(None)
            || world.rlva_drops_picks()
        {
            return vec![];
        }
        let Some(handle) = world.main_region else { return vec![] };
        let Some(first) = self.object_placer.sources.current_item(world) else {
            return vec![];
        };
        let transform = self
            .arrange_line
            .as_ref()
            .map_or(self.arrange_brush.transform, |line| line.transform);
        let mode = self
            .arrange_line
            .as_ref()
            .and_then(|line| line.surface)
            .unwrap_or(self.object_placer.mode);
        let line = line_headings.is_some();
        let brush = !line && !direct;
        let stable = if brush {
            self.arrange_brush.stable_ground
        } else {
            mode == SurfaceMode::Stable || (mode == SurfaceMode::Terrain && self.object_placer.stable_terrain)
        };
        let tool_height = if line {
            self.arrange_line.as_ref().map_or(0., |line| line.height)
        } else if brush {
            self.arrange_brush.height
        } else {
            0.
        };
        self.object_placer.base_surfaces.sample_roots = self.staged_root_indices(world);
        let p = &mut self.object_placer;
        // Line candidates obey the line's LI policy, including the explicitly
        // selected first slot. Drafts can exceed a parcel's total capacity.
        let eligible = |item| {
            if p.max_li.is_none() && p.allow_unmeasured {
                return true;
            }
            match p.admission_estimate(item) {
                Some(cost) => p.max_li.is_none_or(|cap| cost <= cap),
                None => false,
            }
        };
        let pool: Vec<_> = if line && p.sources.random {
            p.sources.candidates.iter().copied().filter(|id| eligible(*id)).collect()
        } else {
            vec![]
        };
        let first = if line && !eligible(first) {
            let Some(allowed) = pool.first().copied() else { return Vec::new() };
            allowed
        } else {
            first
        };
        let mut entries = Vec::with_capacity(hits.len());
        for (i, hit) in hits.iter().enumerate() {
            let slot = start + i;
            let noise = bits(seed, slot);
            // The inline tree's focused row can move without changing a random
            // line's pool. Include its first slot in the seeded draw as well.
            // Older pack workflows explicitly offered their first placement.
            let item = if !pool.is_empty() && (slot != 0 || p.sources.inline_source) {
                pool[(noise % pool.len() as u64) as usize]
            } else if !line && !direct && slot != 0 {
                p.sources.repeat_variant(noise, first)
            } else {
                first
            };
            if object_placer_source::object(&world.inventory, item) != Some(item) {
                continue;
            }
            let Some((region, off)) = Self::region_at(world, hit.point) else {
                continue;
            };
            if region != handle || !world.rlva_can_place_at(hit.point) {
                continue;
            }
            let normal = hit.normal.normalize_or(Vec3::Z);
            // A mixed pack can have a different correction at every stop or dab.
            // Do not stamp with zero while an existing correction loads from disk.
            let Some(user_offset) = p.prepare_offset(item) else { continue };
            let tangent = line_headings.map_or(0., |headings| headings[i]);
            let tilt = if p.follow_slope {
                Quat::from_rotation_arc(Vec3::Z, normal)
            } else {
                Quat::IDENTITY
            };
            let direct_draw = direct.then(|| {
                let heading = p.sample_angle(item);
                let percent = p.sample_size(item);
                (heading, percent, p.effective_axes(Some(item)))
            });
            let sample = p
                .samples
                .get(&item)
                .filter(|s| world.inventory.items.get(&item).is_some_and(|it| it.asset_id == s.asset));
            let template = scene.arrange_template_pose(world, item);
            let measured = world
                .inventory
                .items
                .get(&item)
                .and_then(|row| self.object_info.get(row))
                .filter(|info| sample.is_none_or(|s| s.authored_size.to_array() == info.authored_size));
            let historical_pose = measured.and_then(|info| info.pose());
            let authored_size = template
                .map(|(_, size, ..)| size)
                .or_else(|| sample.map(|s| s.authored_size))
                .or_else(|| measured.map(|i| Vec3::from(i.authored_size)))
                .unwrap_or(Vec3::ONE)
                .max(Vec3::splat(0.001));
            let authored_rotation = template
                .map(|(rotation, ..)| rotation)
                .or_else(|| sample.map(|s| s.authored_rotation))
                .or_else(|| historical_pose.map(|(rotation, ..)| rotation))
                .unwrap_or(Quat::IDENTITY);
            let live = sample
                .and_then(|s| world.objects.index_of_uuid(&s.root))
                .and_then(|idx| world.objects.get(idx).map(|o| (idx, o)));
            // Simulator resizing is supported by the existing placer for
            // modifiable single roots. Unknown and linked objects retain 1:1.
            let scalable = p.draft_scalable(world, item);
            let (heading, desired) = if let Some((heading, percent, axes)) = direct_draw {
                (heading, axes.dimensions(authored_size, percent))
            } else {
                transform.slot_pose(seed, slot, authored_size)
            };
            let size = if scalable { desired } else { authored_size };
            let scale = size / authored_size;
            let mut rotation = (tilt * Quat::from_rotation_z(heading + tangent) * authored_rotation).normalize();
            let axis = placement_axis(p.follow_slope, normal);
            let contact = hit.point + axis * user_offset;
            let mut root = place::landing(
                &super::super::Bounds {
                    center: Vec3::ZERO,
                    rotation,
                    half: size * 0.5,
                },
                contact,
                normal,
                Quat::IDENTITY,
                0.,
            )
            .to
            .center;
            if let Some((_, _, lo, hi, native_plant)) = template.or_else(|| historical_pose.filter(|_| live.is_none())) {
                root = if native_plant {
                    contact
                } else {
                    let center = (lo + hi) * 0.5 * scale;
                    let bounds = super::super::Bounds {
                        center: rotation * center,
                        rotation,
                        half: (hi - lo) * 0.5 * scale,
                    };
                    place::landing(&bounds, contact, normal, Quat::IDENTITY, 0.).apply(Vec3::ZERO)
                };
            } else if let Some((idx, o)) = live {
                if o.pcode == aurora_prim::params::LL_PCODE_LEGACY_GRASS {
                    root = contact;
                    rotation = authored_rotation;
                } else if o.pcode == aurora_prim::params::LL_PCODE_LEGACY_TREE {
                    root = contact;
                } else if !world.objects.children_of(&o.key).is_empty() {
                    let now = Instant::now();
                    if let Some((origin, rot, _)) = Scene::object_transform(world, idx, now, 0)
                        && let Some(bounds) = bounds_of(world, &[o.key], false, now)
                    {
                        root = place::landing(&bounds, contact, normal, (rotation * rot.inverse()).normalize(), 0.).apply(origin);
                    }
                }
            }
            if stable {
                let raw = SurfaceHit {
                    point: hit.point - if line { Vec3::Z } else { axis } * tool_height,
                    ..*hit
                };
                let shape = super::super::placer_surface::SupportAsset {
                    root_on_surface: root - (contact - raw.point),
                    item,
                    rotation,
                    scale,
                    authored: authored_rotation,
                    size,
                };
                if !p.base_surfaces.supports_asset(world, scene, raw, shape, p.max_slope_degrees) {
                    continue;
                }
            }
            if !world.rlva_can_place_at(root) || Self::region_at(world, root).is_none_or(|(r, _)| r != region) {
                continue;
            }
            let quote = sample.and_then(|s| s.quote(size)).or_else(|| measured.and_then(|i| i.quote(size)));
            if line
                && (p.max_li.is_some() || !p.allow_unmeasured)
                && !sample
                    .filter(|s| s.fresh_rez)
                    .and_then(|s| s.quote(size))
                    .is_some_and(|li| p.max_li.is_none_or(|cap| li <= cap))
            {
                continue;
            }
            // Hover may run at display refresh. Allocate persistent UUIDs only
            // at the accepted gesture, before the journal append.
            if let Some(indices) = accepted.as_deref_mut() {
                indices.push(i);
            }
            entries.push(DraftEntry {
                id: Uuid::nil(),
                item,
                position: (root - off).to_array(),
                rotation: rotation.to_array(),
                scale: scale.to_array(),
                estimated_li: quote,
                status: crate::build::local_draft::DraftStatus::Local,
            });
        }
        entries
    }

    pub(in crate::build) fn set_draft_aims(&mut self, world: &World, entries: Vec<DraftEntry>) {
        self.object_placer.draft_input.context = world.main_region.map(|handle| (world.agent_id, handle));
        self.object_placer.draft_input.ghosts = entries;
    }

    pub(in crate::build) fn save_draft_aims(&mut self, world: &World, group: Option<Uuid>) -> bool {
        if world.teleporting
            || !self.draft_context_matches(world)
            || self.object_placer.draft_input.context != world.main_region.map(|h| (world.agent_id, h))
        {
            return false;
        }
        let mut entries = std::mem::take(&mut self.object_placer.draft_input.ghosts);
        for e in &mut entries {
            e.id = Uuid::new_v4();
        }
        if entries.is_empty() {
            return false;
        }
        let ids: Vec<_> = entries.iter().map(|e| e.id).collect();
        let Some(book) = &mut self.draft_book else { return false };
        let result = match group {
            Some(group) => book.add_grouped(group, entries),
            None => book.add(entries),
        };
        if let Err(error) = result {
            self.status = aurora_i18n::tr!("arrange-draft-input-save-error", error = error.to_string());
            return false;
        }
        self.status.clear();
        self.submit_live_entries(world, &ids);
        true
    }

    pub(in crate::build) fn direct_draft_hover(
        &mut self,
        world: &World,
        settings: &BuildSettings,
        scene: &Scene,
        cursor: (f32, f32),
        mods: Mods,
    ) -> bool {
        let Some(item) = self.object_placer.sources.current_item(world) else {
            self.clear_draft_aims();
            return false;
        };
        let ray = self.placement_aim_ray(cursor);
        let far = settings.select_limit().map_or(512., |d| d + ray.0.distance(world.agent.position));
        let excluded = self.staged_root_indices(world);
        let p = &mut self.object_placer;
        let locked = p.locked.filter(|lock| p.lock_matches(world, *lock));
        let hit = if let Some(lock) = locked {
            Some(SurfaceHit {
                point: lock.point,
                normal: lock.normal,
                target: lock.support.and_then(|id| world.objects.index_of_uuid(&id)),
            })
        } else if let Some(a) = p.adjustment {
            Some(SurfaceHit {
                point: a.aim.contact,
                normal: a.aim.normal,
                target: a.aim.support.and_then(|id| world.objects.index_of_uuid(&id)),
            })
        } else {
            p.parcel
                .pick(world, scene, ray, far, p.mode.exact(), &mut p.candidates, Instant::now(), excluded)
        };
        let Some(hit) = hit.filter(|h| {
            settings.select_limit().is_none_or(|d| h.point.distance(world.agent.position) <= d) && world.rlva_can_place_at(h.point)
        }) else {
            self.clear_draft_aims();
            return false;
        };

        if !self.local_mode
            && !self.arrange_placing()
            && !self.object_placer.adjusting()
            && self.arrange_selects(world, settings, scene, hit, mods)
        {
            self.clear_draft_aims();
            return false;
        }
        self.update_direct_draft_hit(world, scene, hit, locked.map_or(ray, |lock| lock.ray), item)
    }

    /// Numeric controls edit at the original contact while the pointer is over
    /// the inspector. Only an actual control change recomputes the shown pose.
    pub(super) fn refresh_direct_panel_guide(&mut self, world: &World, settings: &BuildSettings, scene: &Scene) {
        let p = &mut self.object_placer;
        if !std::mem::take(&mut p.draft_input.panel_dirty) {
            return;
        }
        let Some(aim) = p.aim else { return };
        let Some((ray, source, item)) = p.last_world else { return };
        if aim.item != item
            || p.draft_input.handle.is_none_or(|(id, _)| id != item)
            || p.sources.selected != source
            || p.sources.current_item(world) != Some(item)
            || settings
                .select_limit()
                .is_some_and(|d| world.agent.position.distance(aim.contact) > d)
            || !world.rlva_can_place_at(aim.contact)
        {
            return;
        }
        let target = aim.support.and_then(|id| world.objects.index_of_uuid(&id));
        if aim.support.is_some() && target.is_none() {
            self.clear_draft_aims();
            return;
        }
        self.update_direct_draft_hit(
            world,
            scene,
            SurfaceHit {
                point: aim.contact,
                normal: aim.normal,
                target,
            },
            ray,
            item,
        );
    }

    fn update_direct_draft_hit(&mut self, world: &World, scene: &Scene, hit: SurfaceHit, ray: (Vec3, Vec3), item: Uuid) -> bool {
        self.object_placer.draft_input.panel_dirty = false;
        let entries = self.draft_at_hits(world, scene, &[hit], 0, 0, None, true, None);
        if entries.is_empty() {
            self.clear_draft_aims();
            return false;
        }
        let p = &mut self.object_placer;
        self.placement_aim.contact = Some(hit.point);
        p.legal_pose = !entries.is_empty();
        if let Some(entry) = entries.first() {
            if p.draft_input.handle.is_none_or(|(it, _)| it != item) {
                p.draft_input.handle = Some((item, Uuid::new_v4()));
            }
            let root = Vec3::from_array(entry.position) + world.main_region.and_then(|h| world.region_offset(h)).unwrap_or(Vec3::ZERO);
            p.aim = Some(Aim {
                support: hit.target.and_then(|i| world.objects.get(i).map(|o| o.full_id)),
                contact: hit.point,
                normal: hit.normal,
                root,
                item,
                turn: Quat::from_array(entry.rotation),
                rotation: Some(Quat::from_array(entry.rotation)),
                size: p.sample_size(item),
                axes: p.effective_axes(Some(item)),
            });
            p.last_world = Some((ray, p.sources.selected, item));
        }
        self.set_draft_aims(world, entries);
        true
    }
}

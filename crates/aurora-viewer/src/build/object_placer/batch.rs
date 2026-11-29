//! Inventory repeats use the ordinary rez/identity/permission/parcel/scale
//! pipeline. A submitted request is never retried by the queue. Every new
//! copy waits for the preceding copy's measured cost and simulator pose.
use super::*;
use crate::build::arrange_brush::LIMIT;

pub(in crate::build) struct Batch {
    points: Vec<Vec3>,
    next: usize,
    source: Uuid,
    revision: u64,
    mode: SurfaceMode,
    handle: RegionHandle,
    agent: Uuid,
    parcel: Option<(i32, Uuid)>,
    sent: Option<Instant>,
    deadline: Instant,
    poll: Instant,
}

impl BuildTool {
    pub(crate) fn arrange_batch_active(&self) -> bool {
        self.arrange_batch.is_some()
    }

    pub(in crate::build) fn batch_progress(&self) -> Option<(usize, usize)> {
        self.arrange_batch.as_ref().map(|b| (b.next, b.points.len()))
    }

    pub(crate) fn start_arrange_batch(&mut self, world: &World, contacts: Vec<Vec3>) -> bool {
        let Some(source) = self.object_placer.sources.selected else {
            return false;
        };
        let Some(handle) = world.main_region else { return false };
        if contacts.is_empty()
            || contacts.len() > LIMIT
            || self.arrange_batch_active()
            || self.object_placer.history.busy()
            || self.object_placer.receipt.is_some()
            || self.object_placer.sources.picker.is_some()
            || self.object_placer.sources.current_item(world).is_none()
            || self.object_placer.mode == SurfaceMode::Navmesh
            || world.rlva.has("showinv")
            || !world.rlva_can_rez(None)
            || !self.open
            || self.tool != Tool::ObjectPlacer
            || contacts
                .iter()
                .any(|p| !p.is_finite() || !world.rlva_can_place_at(*p) || Self::region_at(world, *p).is_none_or(|(h, _)| h != handle))
        {
            self.status = aurora_i18n::tr!("arrange-batch-unavailable").into();
            return false;
        }
        self.clear_arrange_selection();
        self.object_placer.retire_stage();
        self.status.clear();
        let now = Instant::now();
        self.arrange_batch = Some(Batch {
            points: contacts,
            next: 0,
            source,
            revision: self.object_placer.sources.manual_revision,
            mode: self.object_placer.mode,
            handle,
            agent: world.agent_id,
            parcel: None,
            sent: None,
            deadline: now + REPLY_TIMEOUT,
            poll: now,
        });
        self.arrange_brush.clear();
        true
    }

    pub(in crate::build) fn stop_arrange_batch(&mut self, world: &World) {
        if let Some(b) = self.arrange_batch.take() {
            self.object_placer.retire_stage();
            self.update_placer_receipt(world, Instant::now());
            self.status = aurora_i18n::tr!("arrange-batch-stopped", count = b.next).into();
        }
    }

    pub(in crate::build) fn tick_arrange_batch(&mut self, world: &World, s: &BuildSettings, scene: Option<&Scene>, now: Instant) {
        let Some(b) = &self.arrange_batch else { return };
        let p = &self.object_placer;
        if !self.open
            || self.tool != Tool::ObjectPlacer
            || b.agent != world.agent_id
            || world.main_region != Some(b.handle)
            || p.sources.selected != Some(b.source)
            || p.sources.manual_revision != b.revision
            || p.mode != b.mode
            || p.sources.picker.is_some()
            || world.rlva.has("showinv")
            || !world.rlva_can_rez(None)
            || world.rlva_drops_picks()
            || now >= b.deadline
            || p.retry_on_click.is_some()
            || p.receipt
                .as_ref()
                .is_some_and(|r| r.cancelled || r.disputed || r.transfer.is_some())
            || b.sent.is_some_and(|when| p.receipt.as_ref().is_none_or(|r| r.sent_at != when))
        {
            self.stop_arrange_batch(world);
            return;
        }
        let Some(scene) = scene else {
            self.stop_arrange_batch(world);
            return;
        };
        if now < b.poll || p.world_menu_paused || self.arrange_sample_busy() {
            return;
        }
        let point = b.points[b.next];
        let reach = s.select_limit().into_iter().chain(world.rlva_select_limit()).reduce(f32::min);
        if reach.is_some_and(|d| point.distance(world.agent.position) > d) || !world.rlva_can_place_at(point) {
            self.stop_arrange_batch(world);
            return;
        }
        self.arrange_batch.as_mut().unwrap().poll = now + Duration::from_millis(80);
        if let Some(cmd) = self.object_placer.parcel.track(world, Some(point), now) {
            self.send(cmd);
        }
        let b = self.arrange_batch.as_mut().unwrap();
        let parcel = &self.object_placer.parcel;
        if parcel.build_right(world, now) == crate::world::land::BuildRight::Denied {
            self.stop_arrange_batch(world);
            return;
        }
        if parcel.admission(now).is_none() {
            return;
        }
        let Some(current) = parcel.parcel_id(now).zip(parcel.owner_pool(now).map(|(_, owner, _)| owner)) else {
            return;
        };
        if *b.parcel.get_or_insert(current) != current {
            self.stop_arrange_batch(world);
            return;
        }
        // Refuse the entire draft if its accepted positions span multiple
        // parcels. Before each later copy recheck its specific footprint.
        let unchecked = if b.next == 0 { &b.points[..] } else { &b.points[b.next..=b.next] };
        if unchecked.iter().any(|p| parcel.contains(world, *p, now) != Some(true)) {
            self.stop_arrange_batch(world);
            return;
        }
        let sent = b.sent;
        if self.object_placer.sources.current_item(world).is_none() {
            self.stop_arrange_batch(world);
            return;
        }
        self.placer_hover_target(
            world,
            s,
            Some(scene),
            (0., 0.),
            crate::build::Mods::default(),
            false,
            Some((point, now)),
        );
        let p = &self.object_placer;
        let Some(r) = p.receipt.as_ref() else {
            if !self.status.is_empty() && p.next_preview.is_none_or(|t| now >= t) {
                self.stop_arrange_batch(world);
            }
            return;
        };
        if r.cancelled || r.disputed || r.transfer.is_some() {
            self.stop_arrange_batch(world);
            return;
        }
        if sent.is_none() {
            self.arrange_batch.as_mut().unwrap().sent = Some(r.sent_at);
            return;
        }
        let (Some(aim), Some(idx), Some((pos, rot, size, _))) = (p.aim, Self::preview_index(world, r), r.last_pose) else {
            return;
        };
        let Some(o) = world.objects.get(idx) else { return };
        if !p.legal_pose
            || world.objects.awaiting_transform(o.key)
            || r.awaiting_size.is_some()
            || o.position.distance_squared(pos) > 0.002 * 0.002
            || o.rotation.dot(rot).abs() < 0.99999
            || !same_dimensions(o.scale, size)
            || !self.costs.objects.get(&o.full_id).is_some_and(|c| measured(c.linked_set).is_some())
        {
            return;
        }
        if aim.contact.distance_squared(point) > 0.06 * 0.06 || p.parcel.contains(world, aim.root, now) != Some(true) {
            self.stop_arrange_batch(world);
            return;
        }
        // The exact release can flush a more precise final transform. Even
        // that adjustment must complete before advancing the next copy.
        let checked_pose = r.last_pose;
        if !self.follow_preview(world, aim, now, true) || self.object_placer.receipt.as_ref().is_none_or(|r| r.last_pose != checked_pose) {
            return;
        }
        self.keep_placer_copy(world, aim, now);
        let b = self.arrange_batch.as_mut().unwrap();
        b.next += 1;
        if b.next == b.points.len() {
            self.status = aurora_i18n::tr!("arrange-batch-finished", count = b.next).into();
            self.arrange_batch = None;
        } else {
            b.sent = None;
            b.poll = now + Duration::from_millis(200);
            b.deadline = now + REPLY_TIMEOUT;
        }
    }
}

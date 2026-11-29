//! One independent far level; inactive until internal geometry integration.
use super::{Key, Scene, Sources, SupportBound, World, coastal_protection, key};
use aurora_render::ocean_support_far::{EXTENT, FarSupport, SNAP};
use glam::Vec2;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
const PADDING: f32 = 664.;
const RELEVANCE_HALO: f32 = 26.;
struct Answer {
    epoch: u64,
    origin: [f32; 2],
    support: Option<Arc<FarSupport>>,
    work: u64,
}
struct Pending {
    epoch: u64,
    origin: [f32; 2],
    rx: crossbeam_channel::Receiver<Answer>,
}
#[derive(Default)]
pub(in crate::scene) struct FarState {
    /// No user setting/environment variable. Remains false in all shipped paths.
    pub(in crate::scene) enabled: bool,
    bounds: Option<Vec<SupportBound>>,
    key: Option<Key>,
    epoch: u64,
    current: Option<Arc<FarSupport>>,
    ready: Option<Arc<FarSupport>>,
    pending: Option<Pending>,
    refused: Option<[f32; 2]>,
    retry_at: Option<Instant>,
    running: bool,
    last_eye: Option<Vec2>,
    last_motion: Vec2,
    diagnostic: aurora_render::ocean_support_far::Diagnostic,
    diagnostic_reason: &'static str,
    diagnostic_invalidations: u64,
    diagnostic_key_changes: u64,
    diagnostic_placement_changes: u64,
    diagnostic_metadata: Option<&'static str>,
    diagnostic_worker_work: u64,
    #[cfg(test)]
    stale: usize,
}
fn nearest(eye: Vec2) -> [f32; 2] {
    ((eye / SNAP + Vec2::splat(0.5)).floor() * SNAP - Vec2::splat(EXTENT * 0.5)).to_array()
}
fn covers(origin: [f32; 2], eye: Vec2) -> bool {
    let p = eye - Vec2::from_array(origin);
    eye.is_finite() && p.cmpge(Vec2::splat(PADDING)).all() && p.cmple(Vec2::splat(EXTENT - PADDING)).all()
}
/// Predict96m along observed motion, rather than independently speculating
/// slow tangent axes. Hold covered current/ready certificates until handoff.
/// Stationary initialization retains the conservative32m request fallback.
fn target(current: Option<[f32; 2]>, eye: Vec2, motion: Vec2) -> [f32; 2] {
    let Some(origin) = current else { return nearest(eye) };
    if let Some(direction) = motion.try_normalize() {
        return nearest(eye + direction * 96.);
    }
    let center = Vec2::from_array(origin) + Vec2::splat(EXTENT * 0.5);
    let d = eye - center;
    if d.abs().max_element() > SNAP {
        return nearest(eye);
    }
    let shift = Vec2::new(
        if d.x > 32. {
            SNAP
        } else if d.x < -32. {
            -SNAP
        } else {
            0.
        },
        if d.y > 32. {
            SNAP
        } else if d.y < -32. {
            -SNAP
        } else {
            0.
        },
    );
    (Vec2::from_array(origin) + shift).to_array()
}
impl FarState {
    #[cfg(test)]
    pub(in crate::scene::ocean_support) fn test_epoch(&self) -> u64 {
        self.epoch
    }

    pub(in crate::scene) fn observe(&mut self, scan: Result<Vec<SupportBound>, &'static str>) {
        self.diagnostic_metadata = scan.as_ref().err().copied();
        if let Err(reason) = &scan {
            self.diagnostic_reason = reason;
        }
        let next = scan.ok();
        let origins = [
            self.current.as_ref().map(|s| s.origin),
            self.ready.as_ref().map(|s| s.origin),
            self.pending.as_ref().map(|p| p.origin),
            self.refused,
        ];
        let relevant = |b: &&SupportBound| {
            origins.iter().all(Option::is_none)
                || origins.iter().flatten().any(|origin| {
                    let lo = Vec2::from_array(*origin).as_dvec2() - glam::DVec2::splat(RELEVANCE_HALO as f64);
                    let hi = Vec2::from_array(*origin).as_dvec2() + glam::DVec2::splat((EXTENT + RELEVANCE_HALO) as f64);
                    !b.min.truncate().cmpgt(hi).any() && !b.max.truncate().cmplt(lo).any()
                })
        };
        let changed = match (&self.bounds, &next) {
            (Some(a), Some(b)) => !coastal_protection::same_support_exclusions(a.iter().filter(relevant), b.iter().filter(relevant)),
            (None, None) => false,
            _ => true,
        };
        // Always retain COMPLETE current metadata, even disabled/disjoint.
        self.bounds = next;
        if changed {
            self.diagnostic_placement_changes = self.diagnostic_placement_changes.saturating_add(1);
            if self.bounds.is_some() {
                self.diagnostic_reason = "source-placement-invalidated";
            }
            self.invalidate();
        }
    }
    fn invalidate(&mut self) {
        self.diagnostic_invalidations = self.diagnostic_invalidations.saturating_add(1);
        self.epoch = self.epoch.wrapping_add(1);
        self.current = None;
        self.ready = None;
        self.refused = None;
        self.retry_at = None;
        self.last_eye = None;
        self.last_motion = Vec2::ZERO;
        // Keep obsolete worker receiver until it drains: <=ONE job per level.
    }
    fn receive(&mut self) {
        let Some(p) = &self.pending else { return };
        match p.rx.try_recv() {
            Ok(a) => {
                let expected = (p.epoch, p.origin);
                self.pending = None;
                self.diagnostic_worker_work = a.work;
                if a.epoch == self.epoch && (a.epoch, a.origin) == expected && self.running {
                    if let Some(s) = a.support.filter(|s| s.origin == a.origin) {
                        self.diagnostic_reason = "worker-ready";
                        self.ready = Some(s);
                    } else {
                        self.diagnostic_reason = "worker-query-cap-or-origin-refusal";
                        self.refused = Some(a.origin);
                        // build_far Err is the hard query-work cap, not a
                        // transient deadline. Do not burn another32M/500ms.
                        self.retry_at = None;
                    }
                } else {
                    #[cfg(test)]
                    {
                        self.stale += 1;
                    }
                }
            }
            Err(crossbeam_channel::TryRecvError::Disconnected) => {
                if p.epoch == self.epoch && self.running {
                    self.diagnostic_reason = "worker-disconnected";
                    self.refused = Some(p.origin);
                    self.retry_at = Some(Instant::now() + Duration::from_millis(500));
                } else {
                    #[cfg(test)]
                    {
                        self.stale += 1;
                    }
                }
                self.pending = None;
            }
            Err(crossbeam_channel::TryRecvError::Empty) => {}
        }
    }
    fn prepare(&mut self, next: Option<Key>, eye: Vec2, experimental: bool) -> Option<[f32; 2]> {
        let running = self.enabled && experimental;
        if running != self.running {
            self.running = running;
            self.invalidate();
        }
        if next != self.key {
            self.diagnostic_key_changes = self.diagnostic_key_changes.saturating_add(1);
            self.diagnostic_reason = "source-key-invalidated";
            self.key = next;
            self.invalidate();
        }
        self.receive();
        if !running || self.key.is_none() || self.bounds.is_none() || !eye.is_finite() {
            return None;
        }
        if let Some(s) = &self.ready
            && covers(s.origin, eye)
            && (s.origin == nearest(eye) || self.current.as_ref().is_none_or(|c| !covers(c.origin, eye)))
        {
            // Keep the previous valid certificate as the sole ready cache.
            // Immediately after a handoff eye is still on the old side of
            // the new center: reusing this cache avoids reverse-prefetch
            // churn without changing ownership or any validity rule.
            let next = self.ready.take().unwrap();
            self.ready = self.current.replace(next);
        }
        let motion = self.last_eye.replace(eye).map_or(Vec2::ZERO, |old| eye - old);
        if motion.length_squared() > 0. {
            self.last_motion = motion;
        }
        let desired = target(self.current.as_ref().map(|s| s.origin), eye, self.last_motion);
        // Direction reversal may abandon a ready prefetch, never a valid current.
        if self.ready.as_ref().is_some_and(|s| s.origin != desired && !covers(s.origin, eye)) {
            self.ready = None;
        }
        if self.retry_at.is_some_and(|t| Instant::now() >= t) {
            self.refused = None;
            self.retry_at = None;
        }
        if self.pending.is_some()
            || self.current.as_ref().is_some_and(|s| s.origin == desired)
            || self.ready.as_ref().is_some_and(|s| s.origin == desired || covers(s.origin, eye))
            || self.refused == Some(desired)
        {
            None
        } else {
            Some(desired)
        }
    }
    pub(in crate::scene) fn current_for(&self, eye: Vec2) -> Option<Arc<FarSupport>> {
        if !self.running || self.bounds.is_none() || self.key.is_none() {
            return None;
        }
        self.current.as_ref().filter(|s| covers(s.origin, eye)).cloned()
    }
    pub(in crate::scene) fn update(&mut self, scene: &Scene, world: &World, eye: Vec2, experimental: bool) -> Option<Arc<FarSupport>> {
        // Inactive default does not allocate a source Key or gather/queue work.
        if !self.enabled && !self.running {
            self.receive();
            return None;
        }
        if let Some(origin) = self.prepare(key(scene, world), eye, experimental) {
            let started = Instant::now();
            let gathered = Sources::gather_far(scene, world, Vec2::from_array(origin), self.bounds.as_ref().unwrap().clone());
            let reason = gathered.as_ref().err().copied();
            if let Ok(src) = gathered {
                let epoch = self.epoch;
                let (tx, rx) = crossbeam_channel::bounded(1);
                self.diagnostic_reason = "worker-pending";
                self.pending = Some(Pending { epoch, origin, rx });
                scene.jobs.run(move || {
                    let (support, work) = src.build_far(Vec2::from_array(origin));
                    log::debug!("far support worker work={work}/32000000 success={}", support.is_ok());
                    let _ = tx.send(Answer {
                        epoch,
                        origin,
                        support: support.ok().map(Arc::new),
                        work: work as u64,
                    });
                });
            } else {
                self.diagnostic_reason = reason.unwrap_or("gather-refused");
                self.refused = Some(origin);
                if started.elapsed() > Duration::from_millis(8) {
                    self.retry_at = Some(Instant::now() + Duration::from_millis(500));
                }
            }
        }
        self.current_for(eye)
    }
    pub(in crate::scene) fn diagnose(&mut self, eye: Vec2, mesh: &'static str, mesh_ready: bool, flags: u32, published: bool) {
        if !self.enabled {
            return;
        }
        let covered = self.current_for(eye).is_some();
        let state = if !self.running {
            "effective-settings-disabled"
        } else if self.key.is_none() {
            "unknown-source-key"
        } else if self.bounds.is_none() {
            "unknown-source-metadata"
        } else if !mesh_ready {
            mesh
        } else if published {
            "published"
        } else if self.refused.is_some() {
            self.diagnostic_reason
        } else if self.pending.is_some() {
            "worker-pending"
        } else {
            "no-covered-certificate"
        };
        if let Some(suppressed) = self.diagnostic.record(self.enabled, state) {
            log::info!(
                "distant ocean sources key_changes={} placement_changes={} metadata_refusal={:?} last_worker_work={}/32000000",
                self.diagnostic_key_changes,
                self.diagnostic_placement_changes,
                self.diagnostic_metadata,
                self.diagnostic_worker_work
            );
            log::info!(
                "distant ocean scene requested={} flags={flags} state={state} cause={} epoch={} invalidations={} mesh={mesh} mesh_ready={mesh_ready} key_known={} bounds_known={} current_covered={covered} pending={} refused={} retry={} published={published} suppressed={suppressed}",
                self.enabled,
                self.diagnostic_reason,
                self.epoch,
                self.diagnostic_invalidations,
                self.key.is_some(),
                self.bounds.is_some(),
                self.pending.is_some(),
                self.refused.is_some(),
                self.retry_at.is_some()
            );
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    fn field(origin: [f32; 2]) -> Arc<FarSupport> {
        Arc::new(FarSupport {
            origin,
            controls: vec![[20., 1.]; 192 * 192].into(),
            ledger: Default::default(),
        })
    }
    fn fixture() -> (World, Scene, FarState) {
        let (world, scene, _, _) = super::super::super::picking::tests::scene_with_two_objects();
        let state = FarState {
            enabled: true,
            running: true,
            key: key(&scene, &world),
            bounds: Some(vec![]),
            ..Default::default()
        };
        (world, scene, state)
    }
    fn pending(s: &mut FarState, origin: [f32; 2]) -> crossbeam_channel::Sender<Answer> {
        assert!(s.pending.is_none());
        let (tx, rx) = crossbeam_channel::bounded(1);
        s.pending = Some(Pending {
            epoch: s.epoch,
            origin,
            rx,
        });
        tx
    }
    #[test]
    fn water_ocean_far_lifecycle_prefetch_handoff_coverage_toggle_stale_and_refusal() {
        let (_, _, mut s) = fixture();
        let k = s.key.clone();
        let eye = Vec2::ZERO;
        s.current = Some(field(nearest(eye)));
        let old = s.current.clone().unwrap();
        let epoch = s.epoch;
        let target = s.prepare(k.clone(), Vec2::new(33., 0.), true).unwrap();
        assert_eq!(target, [-640., -768.]);
        let tx = pending(&mut s, target);
        tx.send(Answer {
            work: 0,
            epoch,
            origin: target,
            support: Some(field(target)),
        })
        .unwrap();
        s.prepare(k.clone(), Vec2::new(34., 0.), true);
        assert!(Arc::ptr_eq(s.current.as_ref().unwrap(), &old));
        assert!(s.ready.is_some());
        s.prepare(k.clone(), Vec2::new(65., 0.), true);
        assert_eq!(s.current.as_ref().unwrap().origin, target);
        assert_eq!(s.epoch, epoch, "camera-only prefetch does not invalidate source");
        assert!(
            s.prepare(k.clone(), Vec2::new(66., 0.), true).is_none(),
            "no prefetch ping-pong after handoff"
        );
        assert!(s.current_for(Vec2::new(10000., 0.)).is_none(), "out-of-coverage never positive");
        let desired = nearest(Vec2::new(10000., 0.));
        let tx = pending(&mut s, desired);
        s.prepare(k.clone(), eye, false);
        assert!(s.current_for(eye).is_none());
        tx.send(Answer {
            work: 0,
            epoch,
            origin: desired,
            support: Some(field(desired)),
        })
        .unwrap();
        s.prepare(k.clone(), eye, true);
        assert_eq!(s.stale, 1);
        assert!(s.current.is_none());
        let next = nearest(eye);
        let tx = pending(&mut s, next);
        tx.send(Answer {
            work: 0,
            epoch: s.epoch,
            origin: next,
            support: None,
        })
        .unwrap();
        assert!(s.prepare(k.clone(), eye, true).is_none());
        assert_eq!(s.refused, Some(next));
        s.retry_at = Some(Instant::now() - Duration::from_secs(1));
        assert_eq!(s.prepare(k, eye, true), Some(next));
    }
    #[test]
    fn water_ocean_far_lifecycle_source_unknown_key_and_pending_change() {
        let (world, scene, mut s) = fixture();
        let mut r = super::super::super::SurfaceGpu::default().record(glam::Vec3::ZERO);
        r.model = glam::Mat4::IDENTITY.to_cols_array_2d();
        let bounds = coastal_protection::support_bounds(&scene, &world, |_| Some(r)).unwrap();
        s.observe(Ok(bounds.clone()));
        s.current = Some(field(nearest(Vec2::ZERO)));
        let epoch = s.epoch;
        let origin = nearest(Vec2::ZERO);
        let tx = pending(&mut s, origin);
        let mut eq = bounds.clone();
        eq[0].max.z += 0.1;
        s.observe(Ok(eq));
        assert_eq!(s.epoch, epoch);
        let mut changed = bounds.clone();
        changed[0].max.x += 4.;
        s.observe(Ok(changed));
        assert_eq!(s.epoch, epoch + 1);
        assert!(s.pending.is_some(), "obsolete worker still occupies sole job slot");
        tx.send(Answer {
            work: 0,
            epoch,
            origin,
            support: Some(field(origin)),
        })
        .unwrap();
        s.prepare(key(&scene, &world), Vec2::ZERO, true);
        assert_eq!(s.stale, 1);
        assert!(s.current.is_none());
        s.current = Some(field(origin));
        let epoch = s.epoch;
        let mut disjoint = bounds;
        for b in &mut disjoint {
            b.min += glam::DVec3::splat(10000.);
            b.max += glam::DVec3::splat(10000.);
        }
        s.bounds = Some(disjoint.clone());
        s.observe(Ok(disjoint.clone()));
        assert_eq!(s.epoch, epoch);
        disjoint[0].max.x += 4.;
        s.observe(Ok(disjoint.clone()));
        assert_eq!(s.epoch, epoch);
        assert!(s.bounds.as_ref().unwrap() == &disjoint);
        s.observe(Err("metadata deadline"));
        assert_eq!(s.diagnostic_metadata, Some("metadata deadline"));
        assert!(s.diagnostic_placement_changes > 0);
        assert!(s.current_for(Vec2::ZERO).is_none());
        assert!(s.bounds.is_none());
        s.observe(Ok(vec![]));
        s.current = Some(field(origin));
        let epoch = s.epoch;
        let mut k = s.key.clone().unwrap();
        k.coast = k.coast.wrapping_add(1);
        s.prepare(Some(k), Vec2::ZERO, true);
        assert_eq!(s.epoch, epoch + 1);
        assert!(s.diagnostic_key_changes > 0);
        assert!(s.current.is_none());
    }
    #[test]
    fn water_ocean_far_lifecycle_real_query_cap_and_fine_isolation() {
        use super::super::{SIZE, State, Support};
        let (world, scene, mut far) = fixture();
        let mut fine = State {
            current: Some(Arc::new(Support {
                origin: [-384.; 2],
                controls: vec![[20., 1.]; SIZE * SIZE].into(),
            })),
            bounds: Some(vec![]),
            key: key(&scene, &world),
            ..Default::default()
        };
        let fine_epoch = fine.epoch;
        let near = fine.current.clone().unwrap();
        let windows = (0..64)
            .map(|_| super::super::Window {
                offset: Vec2::ZERO,
                size: [2, 2],
                lo: [0, 0],
                width: 0,
                heights: vec![],
                valid: vec![],
                water: 20.,
            })
            .collect();
        let src = Sources {
            windows,
            meshes: vec![],
            occupied: vec![],
            global: glam::DVec2::ZERO,
            bounds: vec![],
        };
        let (result, work) = src.build_far(Vec2::splat(-768.));
        assert!(result.is_err());
        assert!(work <= 32_000_000 && work > 31_999_000);
        far.current = Some(field(nearest(Vec2::ZERO)));
        let epoch = far.epoch;
        let origin = nearest(Vec2::new(65., 0.));
        let tx = pending(&mut far, origin);
        tx.send(Answer {
            work: 0,
            epoch,
            origin,
            support: None,
        })
        .unwrap();
        far.prepare(key(&scene, &world), Vec2::ZERO, true);
        assert!(far.current_for(Vec2::ZERO).is_some(), "failed prefetch retains covered resident");
        fine.observe(Ok(vec![]));
        assert_eq!(fine.epoch, fine_epoch);
        assert!(Arc::ptr_eq(fine.current.as_ref().unwrap(), &near));
        let tx = pending(&mut far, origin);
        far.invalidate();
        drop(tx);
        far.receive();
        assert!(far.refused.is_none(), "stale disconnected answer cannot refuse a new epoch");
        assert!(far.pending.is_none());
    }
    #[test]
    fn water_ocean_far_lifecycle_dual_level_far_only_cells() {
        use super::super::{SIZE, State, Support};
        let (world, scene, mut far) = fixture();
        let mut record = super::super::super::SurfaceGpu::default().record(glam::Vec3::ZERO);
        record.model = glam::Mat4::IDENTITY.to_cols_array_2d();
        let mut bounds = coastal_protection::support_bounds(&scene, &world, |_| Some(record)).unwrap();
        bounds.truncate(1);
        bounds[0].min = glam::DVec3::new(500., 0., 0.);
        bounds[0].max = glam::DVec3::new(502., 2., 2.);
        let resident = Arc::new(Support {
            origin: [-384.; 2],
            controls: vec![[20., 1.]; SIZE * SIZE].into(),
        });
        let mut fine = State {
            current: Some(resident.clone()),
            bounds: Some(bounds.clone()),
            key: key(&scene, &world),
            ..Default::default()
        };
        far.bounds = Some(bounds.clone());
        far.current = Some(field(nearest(Vec2::ZERO)));
        let epoch = far.epoch;
        let fine_epoch = fine.epoch;
        let mut equivalent = bounds.clone();
        equivalent[0].max.x += 0.01;
        far.observe(Ok(equivalent.clone()));
        fine.observe(Ok(equivalent));
        assert_eq!(far.epoch, epoch);
        assert_eq!(fine.epoch, fine_epoch);
        bounds[0].max.x += 4.;
        far.observe(Ok(bounds.clone()));
        fine.observe(Ok(bounds));
        assert_eq!(far.epoch, epoch + 1);
        assert!(far.current.is_none());
        assert_eq!(fine.epoch, fine_epoch);
        assert!(Arc::ptr_eq(fine.current.as_ref().unwrap(), &resident));
    }
    #[test]
    fn water_ocean_far_lifecycle_inactive_and_near_only_changes() {
        use super::super::{SIZE, State, Support};
        let (world, scene, _, _) = super::super::super::picking::tests::scene_with_two_objects();
        let mut inactive = FarState::default();
        inactive.observe(Ok(vec![]));
        assert!(inactive.update(&scene, &world, Vec2::ZERO, true).is_none());
        assert!(
            inactive.key.is_none() && inactive.pending.is_none(),
            "inactive path must not even gatherKey or queue work"
        );
        let mut record = super::super::super::SurfaceGpu::default().record(glam::Vec3::ZERO);
        record.model = glam::Mat4::IDENTITY.to_cols_array_2d();
        let mut bounds = coastal_protection::support_bounds(&scene, &world, |_| Some(record)).unwrap();
        bounds.truncate(1);
        bounds[0].min = glam::DVec3::ZERO;
        bounds[0].max = glam::DVec3::splat(2.);
        let mut fine = State {
            bounds: Some(bounds.clone()),
            current: Some(Arc::new(Support {
                origin: [-384.; 2],
                controls: vec![[20., 1.]; SIZE * SIZE].into(),
            })),
            ..Default::default()
        };
        let far_support = field(nearest(Vec2::splat(2048.)));
        let mut far = FarState {
            enabled: true,
            running: true,
            bounds: Some(bounds.clone()),
            current: Some(far_support.clone()),
            key: key(&scene, &world),
            ..Default::default()
        };
        let epoch = far.epoch;
        bounds[0].max.x += 4.;
        far.observe(Ok(bounds.clone()));
        fine.observe(Ok(bounds));
        assert_eq!(fine.epoch, 1);
        assert!(fine.current.is_none());
        assert_eq!(far.epoch, epoch);
        assert!(Arc::ptr_eq(far.current.as_ref().unwrap(), &far_support));
        assert!(far.current_for(Vec2::splat(2048.)).is_some());
    }
    fn simulate(label: &str, positions: &[Vec2], latency_ms: usize) {
        let (_, _, mut s) = fixture();
        let k = s.key.clone();
        s.current = Some(field(nearest(positions[0])));
        let mut completion: Option<(usize, crossbeam_channel::Sender<Answer>, u64, [f32; 2])> = None;
        let (mut requests, mut completed, mut missing) = (0, 0, 0);
        let epoch = s.epoch;
        for (frame, eye) in positions.iter().copied().enumerate() {
            if completion.as_ref().is_some_and(|(due, _, _, _)| *due <= frame) {
                let (_, tx, epoch, origin) = completion.take().unwrap();
                tx.send(Answer {
                    work: 0,
                    epoch,
                    origin,
                    support: Some(field(origin)),
                })
                .unwrap();
                completed += 1;
            }
            if let Some(origin) = s.prepare(k.clone(), eye, true) {
                let tx = pending(&mut s, origin);
                requests += 1;
                let due = frame + (latency_ms * 60).div_ceil(1000).max(1);
                completion = Some((due, tx, s.epoch, origin));
                if latency_ms == 0 {
                    let (_, tx, epoch, origin) = completion.take().unwrap();
                    tx.send(Answer {
                        work: 0,
                        epoch,
                        origin,
                        support: Some(field(origin)),
                    })
                    .unwrap();
                    completed += 1;
                    s.prepare(k.clone(), eye, true);
                }
            }
            if let Some(f) = s.current_for(eye) {
                assert!(covers(f.origin, eye));
            } else {
                if missing < 3 {
                    eprintln!(
                        "FAR_GAP label={label} latency={latency_ms} frame={frame} eye={eye:?} current={:?} ready={:?} pending={:?}",
                        s.current.as_ref().map(|f| f.origin),
                        s.ready.as_ref().map(|f| f.origin),
                        s.pending.as_ref().map(|p| p.origin)
                    );
                }
                missing += 1;
            }
            assert_eq!(s.epoch, epoch, "camera-only path cannot change source epoch");
        }
        eprintln!(
            "FAR_LATENCY label={label} frames={} latency_ms={latency_ms} requests={requests} completed={completed} out_of_coverage={missing} source_epoch={epoch}",
            positions.len()
        );
        if label != "fast" || latency_ms <= 300 {
            assert_eq!(missing, 0, "smooth path/instant worker must not pulse");
        }
    }
    #[test]
    fn water_ocean_far_lifecycle_deterministic_camera_latency() {
        let slow = (0..1800)
            .map(|i| Vec2::new(i as f32 / 60. * 20., (i as f32 / 180.).sin() * 20.))
            .collect::<Vec<_>>();
        let fast = (0..1800)
            .map(|i| Vec2::new(i as f32 / 60. * 200., (i as f32 / 90.).sin() * 120.))
            .collect::<Vec<_>>();
        for latency in [0, 50, 200, 250, 300, 500] {
            simulate("slow", &slow, latency);
            simulate("fast", &fast, latency);
        }
    }
    #[test]
    #[ignore = "requires preserved local replay fixtures"]
    fn water_ocean_far_lifecycle_actual_trajectories_latency() {
        for (label, var) in [("latest", "AURORA_TEST_CAMERA_REPLAY"), ("previous", "AURORA_TEST_CAMERA_PREVIOUS")] {
            let data: Vec<serde_json::Value> = serde_json::from_slice(&std::fs::read(std::env::var(var).unwrap()).unwrap()).unwrap();
            let points = data
                .iter()
                .map(|f| {
                    Vec2::new(
                        f32::from_bits(f["camera"][0].as_u64().unwrap() as u32),
                        f32::from_bits(f["camera"][1].as_u64().unwrap() as u32),
                    )
                })
                .collect::<Vec<_>>();
            for latency in [0, 50, 200, 500] {
                simulate(label, &points, latency);
            }
        }
    }

    pub(in crate::scene::ocean_support) fn original_async(scene: &Scene, world: &World, bounds: &[SupportBound]) {
        let mut state = FarState {
            enabled: true,
            ..Default::default()
        };
        state.observe(Ok(bounds.to_vec()));
        for eye in [Vec2::new(35., 110.), Vec2::new(163., 110.), Vec2::new(-199., 129.)] {
            let begin = Instant::now();
            let support = loop {
                if let Some(s) = state.update(scene, world, eye, true)
                    && s.origin == nearest(eye)
                {
                    break s;
                }
                assert!(
                    begin.elapsed() < Duration::from_secs(5),
                    "actual far async worker must publish within deadline"
                );
                std::thread::sleep(Duration::from_millis(2));
            };
            assert!(support.controls.contains(&[20., 1.]));
            assert!(
                support.controls.iter().all(|v| v[1] == 0. || v[0] == 20.),
                "positive controls preserve exact original plane"
            );
            eprintln!(
                "FAR_ASYNC_ORIGINAL eye={eye:?} origin={:?} epoch={} elapsed={:?} controls={} refs={} peak={}",
                support.origin,
                state.epoch,
                begin.elapsed(),
                support.controls.len(),
                support.ledger.reference_queries,
                support.ledger.peak_payload_bytes
            );
        }
        let epoch = state.epoch;
        state.observe(Err("injected metadata deadline"));
        assert!(state.current.is_none());
        assert_eq!(state.epoch, epoch + 1);
        state.update(scene, world, Vec2::ZERO, false);
        let teardown = Instant::now();
        while state.pending.is_some() {
            state.update(scene, world, Vec2::ZERO, false);
            assert!(teardown.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(state.current.is_none());
        assert!(state.ready.is_none());
    }
}

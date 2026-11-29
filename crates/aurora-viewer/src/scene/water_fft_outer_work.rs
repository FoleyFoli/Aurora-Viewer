//! One bounded background topology job. GPU publication stays on the frame thread.
use super::{Rect, Vec3, outer};
pub(super) type Key = (u64, i32, i32, u8);
type Result = std::result::Result<outer::Plan, &'static str>;
struct Pending {
    epoch: u64,
    key: Key,
    rx: crossbeam_channel::Receiver<Result>,
}
#[derive(Default)]
pub(super) struct Work {
    source: Option<(u64, u8)>,
    epoch: u64,
    pending: Option<Pending>,
    ready: Option<(Key, outer::Plan)>,
    refused: Option<Key>,
    last_eye: Option<Vec3>,
}
impl Work {
    pub fn observe(&mut self, source: Option<(u64, u8)>) {
        if source != self.source {
            self.source = source;
            self.epoch = self.epoch.wrapping_add(1);
            self.ready = None;
            self.refused = None;
            self.last_eye = None;
            // Retain obsolete receiver until completion: never overlap jobs.
        }
        if let Some(p) = &self.pending {
            let answer = match p.rx.try_recv() {
                Ok(answer) => Some(answer),
                Err(crossbeam_channel::TryRecvError::Disconnected) => Some(Err("outer worker disconnected")),
                Err(crossbeam_channel::TryRecvError::Empty) => None,
            };
            if let Some(answer) = answer {
                let p = self.pending.take().unwrap();
                if p.epoch == self.epoch && self.source == Some((p.key.0, p.key.3)) {
                    match answer {
                        Ok(plan) => self.ready = Some((p.key, plan)),
                        Err(reason) => {
                            log::debug!("distant topology refused: {reason}");
                            self.refused = Some(p.key);
                        }
                    }
                }
            }
        }
    }
    pub fn motion(&mut self, eye: Vec3) -> Vec3 {
        let delta = self.last_eye.map_or(Vec3::ZERO, |old| eye - old);
        self.last_eye = Some(eye);
        delta
    }
    pub fn has(&self, key: Key) -> bool {
        self.ready.as_ref().is_some_and(|(k, _)| *k == key)
    }
    pub fn take(&mut self, key: Key) -> Option<outer::Plan> {
        if self.has(key) { self.ready.take().map(|(_, p)| p) } else { None }
    }
    pub fn refuse(&mut self, key: Key) {
        self.refused = Some(key);
    }
    pub fn needs(&self, key: Key) -> bool {
        self.pending.is_none() && !self.has(key) && self.refused != Some(key)
    }
    pub fn request(&mut self, key: Key, near: Vec<Rect>, eye: Vec3, jobs: &super::super::super::Jobs) {
        if !self.needs(key) || self.source != Some((key.0, key.3)) {
            return;
        }
        // At most one speculative result and one job; replacing speculation
        // does not affect the resident mesh or its certificate.
        self.ready = None;
        let (tx, rx) = crossbeam_channel::bounded(1);
        self.pending = Some(Pending {
            epoch: self.epoch,
            key,
            rx,
        });
        jobs.run(move || {
            let start = std::time::Instant::now();
            let result = outer::build(&near, eye, key.3 as usize);
            log::debug!(
                "distant topology background elapsed={:?} accepted={}",
                start.elapsed(),
                result.is_ok()
            );
            let _ = tx.send(result);
        });
    }
}
/// The held near window must cover256m fine geometry plus8m clearance.
pub(super) fn resident_for(resident: Option<Key>, topology: u64, q: u8, eye: Vec3, enabled: bool) -> Option<Key> {
    resident.filter(|k| {
        enabled
            && k.0 == topology
            && k.3 == q
            && (eye.truncate() - glam::Vec2::new(k.1 as f32, k.2 as f32))
                .abs()
                .cmple(glam::Vec2::splat(56.))
                .all()
    })
}
/// Prefetch before nearest64m ownership changes, without moving the live hole.
pub(super) fn target(resident: Key, eye: Vec3, motion: Vec3) -> Key {
    // Predict along motion, rather than independently guessing both axes:
    // a slow tangent axis must not poison a rapidly approaching X handoff.
    let lead = motion.truncate().try_normalize().unwrap_or_default() * 32.;
    let next = ((eye.truncate() + lead) / 64.).round() * 64.;
    (resident.0, next.x as i32, next.y as i32, resident.3)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pending(w: &mut Work, key: Key) -> crossbeam_channel::Sender<Result> {
        let (tx, rx) = crossbeam_channel::bounded(1);
        w.pending = Some(Pending { epoch: w.epoch, key, rx });
        tx
    }
    fn plan() -> outer::Plan {
        outer::Plan {
            layouts: vec![],
            flat: vec![],
            payloads: Default::default(),
            ledger: Default::default(),
        }
    }
    #[test]
    fn water_fft_mesh_distant_async_rejects_stale_and_keeps_one_job() {
        let mut w = Work::default();
        let a = (1, 0, 0, 1);
        w.observe(Some((1, 1)));
        let tx = pending(&mut w, a);
        w.observe(Some((2, 1)));
        assert!(!w.needs((2, 0, 0, 1)), "obsolete job still owns the slot");
        tx.send(Ok(plan())).unwrap();
        w.observe(Some((2, 1)));
        assert!(!w.has(a));
        assert!(w.needs((2, 0, 0, 1)));
        let b = (2, 64, 0, 1);
        let tx = pending(&mut w, b);
        tx.send(Ok(plan())).unwrap();
        w.observe(Some((2, 1)));
        assert!(w.has(b));
        assert!(w.take(a).is_none());
        assert!(w.take(b).is_some());
        let tx = pending(&mut w, b);
        w.observe(None);
        tx.send(Ok(plan())).unwrap();
        w.observe(None);
        assert!(!w.has(b));
    }
    #[test]
    fn water_fft_mesh_distant_async_refusal_and_prefetch() {
        let mut w = Work::default();
        let a = (1, 0, 0, 1);
        w.observe(Some((1, 1)));
        let tx = pending(&mut w, a);
        tx.send(Err("outer cell cap")).unwrap();
        w.observe(Some((1, 1)));
        assert!(!w.needs(a));
        assert!(w.needs((1, 64, 0, 1)));
        assert_eq!(target(a, Vec3::new(17., -17., 22.), Vec3::new(1., -1., 0.)), (1, 64, -64, 1));
        assert_eq!(target(a, Vec3::new(1., -1., 22.), Vec3::new(1., -1., 0.)), a);
        assert_eq!(
            target((1, 64, 0, 1), Vec3::new(36., 0., 22.), Vec3::X),
            (1, 64, 0, 1),
            "forward motion after handoff must not queue reverse work"
        );
        w.observe(Some((1, 2)));
        assert!(w.needs((1, 0, 0, 2)));
    }
    fn simulate_positions(positions: &[Vec3], latency: usize) -> (usize, usize) {
        let mut work = Work::default();
        work.observe(Some((1, 1)));
        let initial = ((positions[0].truncate() / 8.).floor() + glam::Vec2::splat(0.5)) * 8.;
        let anchor = (initial / 64.).round() * 64.;
        let mut current = Some((1, anchor.x as i32, anchor.y as i32, 1));
        let mut due: Option<(usize, crossbeam_channel::Sender<Result>)> = None;
        let mut gaps = 0;
        let mut requests = 0;
        for (frame, eye) in positions.iter().copied().enumerate() {
            if due.as_ref().is_some_and(|(at, _)| *at <= frame) {
                due.take().unwrap().1.send(Ok(plan())).unwrap();
            }
            work.observe(Some((1, 1)));
            let motion = work.motion(eye);
            let snapped = ((eye.truncate() / 8.).floor() + glam::Vec2::splat(0.5)) * 8.;
            let anchor = (snapped / 64.).round() * 64.;
            let desired = (1, anchor.x as i32, anchor.y as i32, 1);
            let resident = resident_for(current, 1, 1, eye, true);
            let selected = if work.has(desired) { Some(desired) } else { resident };
            let request = selected.map_or(desired, |k| if k != desired { desired } else { target(k, eye, motion) });
            let need = Some(request) != current && work.needs(request);
            let ready = selected.and_then(|k| work.take(k));
            if need {
                due = Some((frame + (latency * 60).div_ceil(1000).max(1), pending(&mut work, request)));
                requests += 1;
            }
            if ready.is_some() {
                current = selected;
            }
            if selected.is_none() {
                if gaps < 3 {
                    eprintln!(
                        "OUTER_GAP frame={frame} latency={latency} eye={eye:?} current={current:?} ready={:?} desired={desired:?}",
                        work.ready.as_ref().map(|(k, _)| k)
                    );
                }
                gaps += 1;
            }
            if let Some(k) = selected {
                assert!(resident_for(Some(k), 1, 1, eye, true).is_some());
            }
        }
        (gaps, requests)
    }
    #[test]
    fn water_fft_mesh_distant_async_camera_latency() {
        for speed in [20., 200.] {
            for latency in [0usize, 50, 100, 200, 500] {
                let positions = (0..1800)
                    .map(|frame| Vec3::new(frame as f32 / 60. * speed, (frame as f32 / 180.).sin() * 20., 22.))
                    .collect::<Vec<_>>();
                let (gaps, requests) = simulate_positions(&positions, latency);
                eprintln!("OUTER_ASYNC_LATENCY speed={speed} latency_ms={latency} gaps={gaps}/1800 requests={requests}");
                if latency <= 100 {
                    assert_eq!(gaps, 0, "native90ms envelope must not pulse");
                }
            }
        }
    }
    #[test]
    #[ignore = "requires preserved local camera fixtures"]
    fn water_fft_mesh_distant_async_recorded_trajectories() {
        for (label, var) in [("latest", "AURORA_TEST_CAMERA_REPLAY"), ("previous", "AURORA_TEST_CAMERA_PREVIOUS")] {
            let frames: Vec<serde_json::Value> = serde_json::from_slice(&std::fs::read(std::env::var(var).unwrap()).unwrap()).unwrap();
            let positions = frames
                .iter()
                .map(|f| {
                    Vec3::new(
                        f32::from_bits(f["camera"][0].as_u64().unwrap() as u32),
                        f32::from_bits(f["camera"][1].as_u64().unwrap() as u32),
                        22.,
                    )
                })
                .collect::<Vec<_>>();
            for latency in [0, 50, 100, 200, 500] {
                let (gaps, requests) = simulate_positions(&positions, latency);
                eprintln!(
                    "OUTER_REPLAY label={label} poses={} latency_ms={latency} gaps={gaps} requests={requests}",
                    positions.len()
                );
                if latency <= 200 {
                    assert_eq!(
                        gaps, 0,
                        "actual camera path must retain geometry at twice measured native planner latency"
                    );
                }
            }
        }
    }
}

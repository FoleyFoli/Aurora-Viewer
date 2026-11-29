//! Opt-in offline CPU packet-state trace, not a water correction or GPU observer.
//! Fixed-size records; only the final bounded dump formats/allocates log lines.
use std::sync::OnceLock;
use std::time::Instant;

pub const CAPACITY: usize = 1800;
const WARMUP_US: u64 = 5_000_000;
const CAPTURE_US: u64 = 30_000_000;
pub fn gate(demo: bool, fft: bool, isolated: bool, value: Option<&str>) -> bool {
    demo && fft && isolated && value == Some("1")
}
pub fn clock_us() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_micros().min(u128::from(u64::MAX)) as u64
}
pub fn hash(words: impl IntoIterator<Item = u32>) -> u64 {
    words
        .into_iter()
        .fold(0xcbf29ce484222325, |h, w| (h ^ u64::from(w)).wrapping_mul(0x100000001b3))
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mesh {
    pub resident: bool,
    /// Actual resident (topology, snappedX, snappedY, snappedZ, quality), not requested eye.
    pub key: [u64; 5],
    pub generation: u64,
    pub signature: u64,
    pub origin: [u32; 2],
    pub draws: u32,
    pub dense: u32,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum Refusal {
    #[default]
    Unknown = 0,
    MetadataDeadline = 1,
    MetadataOther = 2,
    GatherUnknown = 3,
    BuildUnknown = 4,
    Disconnected = 5,
    InvalidSource = 6,
    Coverage = 7,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Support {
    pub epoch: u64,
    pub resident_epoch: u64,
    pub pending_epoch: u64,
    pub pending_epoch_known: bool,
    pub publication: u64,
    pub current: bool,
    pub pending: bool,
    pub returned: bool,
    pub origin: [u32; 2],
    pub requested: [u32; 2],
    pub requested_known: bool,
    pub refused: bool,
    pub refused_origin: [u32; 2],
    pub resident_epoch_known: bool,
    /// Events: invalidate1, request2, publish4, stale8, gather-refuse16,
    /// build-refuse32, disconnect64, coverage-refuse128, metadata-error256.
    pub events: u32,
    /// Diagnostic only: unknown0, metadata-deadline1, metadata-other2,
    /// gather-refused3, build-refused4, disconnected5, invalid-source6, coverage7.
    /// Never changes production Result/Option semantics. Hash identifies exact static error.
    pub reason: Refusal,
    pub reason_hash: u64,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Input {
    pub producer: u64,
    pub produced_us: u64,
    pub mesh: Mesh,
    pub support: Support,
}
/// CPU values submitted for this packet. Uniform and origin retain exact f32 bits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Distant {
    pub compare_uniform: [u32; 4],
    pub spectral_enabled: bool,
    pub far_requested: bool,
    pub layout: bool,
    pub far_supplied: bool,
    pub far_bound: bool,
    pub far_positive: u32,
    pub far_origin: [u32; 2],
    pub far_epoch: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Upload {
    pub distant: Distant,
    pub support_epoch: u64,
    pub ground_epoch: u64,
    pub fft_resource_epoch: u64,
    pub fft_input_known: bool,
    pub fft_active: bool,
    pub fft_wave_bits: [u32; 16],
    pub fft_controls: [u32; 4],
    pub support_valid: bool,
    pub support_matches_packet: bool,
    pub support_origin: [u32; 2],
    pub wave_bits: [u32; 16],
    pub wave_hash: u64,
    pub area: [u32; 4],
    pub controls: [u32; 4],
    pub counts: [u32; 4],
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Record {
    pub input: Option<Input>,
    pub packet: u64,
    pub renderer_frame: u64,
    pub consumed_us: u64,
    pub view: [u32; 16],
    pub proj: [u32; 16],
    pub uploaded_vp: [u32; 16],
    pub uploaded_eye_vp: [u32; 16],
    pub camera: [u32; 4],
    pub upload: Option<Upload>,
    pub water_span: [u64; 2],
    pub selected_signature: u64,
    /// samples, matched prepass, unclipped main selected, presented, near predicate, diagnostic mode.
    pub modes: [u32; 6],
    pub changes: u32,
}
const _: () = assert!(std::mem::size_of::<Record>() * CAPACITY <= 2 * 1024 * 1024);
struct Session {
    ready_us: u64,
    capture_us: Option<u64>,
    records: Vec<Record>,
}
#[derive(Default)]
pub struct Trace {
    session: Option<Session>,
    finished: bool,
}
impl Trace {
    pub fn wants(&self, enabled: bool) -> bool {
        !self.finished && (enabled || self.active())
    }

    pub fn active(&self) -> bool {
        self.session.is_some() && !self.finished
    }

    pub fn observe(&mut self, enabled: bool, ready: bool, now: u64, mut record: Record) {
        if self.finished {
            return;
        }
        if !enabled {
            // Lost offline/FFT authorization: sequence sentinel only, no new
            // camera/wave/scene state, followed by the one final dump.
            if let Some(s) = &mut self.session {
                record = sequence_sentinel(record, now);
                if let Some(old) = s.records.last() {
                    record.changes = changes(old, &record);
                }
                s.records.push(record);
                self.flush("gate-lost");
            }
            return;
        }
        if self.session.is_none() {
            if !enabled || !ready {
                return;
            }
            self.session = Some(Session {
                ready_us: now,
                capture_us: None,
                records: Vec::with_capacity(CAPACITY),
            });
        }
        let s = self.session.as_mut().expect("active trace session");
        if now.saturating_sub(s.ready_us) < WARMUP_US {
            return;
        }
        let start = *s.capture_us.get_or_insert(now);
        record.consumed_us = now;
        if let Some(old) = s.records.last() {
            record.changes = changes(old, &record);
        }
        s.records.push(record);
        if s.records.len() == CAPACITY || now.saturating_sub(start) >= CAPTURE_US {
            self.flush("budget");
        }
    }
    fn flush(&mut self, reason: &str) {
        if self.finished {
            return;
        }
        self.finished = true;
        let Some(s) = self.session.take() else { return };
        let mut counts = [0usize; 12];
        for r in &s.records {
            for (i, n) in counts.iter_mut().enumerate() {
                *n += usize::from(r.changes & (1 << i) != 0);
            }
        }
        log::info!(target:"aurora_water_state_trace","WATER_STATE_TRACE_BEGIN version=2 reason={reason} records={} bytes={} cap={CAPACITY} warmup_us={WARMUP_US} capture_budget_us={CAPTURE_US} ready_us={} capture_us={:?} change_counts={counts:?} evidence=CPU-submitted-packets-not-GPU-readback-or-cause",s.records.len(),s.records.capacity()*std::mem::size_of::<Record>(),s.ready_us,s.capture_us);
        for (i, r) in s.records.iter().enumerate() {
            log::info!(target:"aurora_water_state_trace","WATER_STATE_TRACE_RECORD ordinal={i} json={}",JsonRecord(r));
        }
        log::info!(target:"aurora_water_state_trace","WATER_STATE_TRACE_END records={} flush=bounded-final-formatting-may-hitch logger=existing-async-bounded-queue",s.records.len());
    }
}
impl Drop for Trace {
    fn drop(&mut self) {
        self.flush("orderly-shutdown");
    }
}
fn sequence_sentinel(r: Record, now: u64) -> Record {
    Record {
        packet: r.packet,
        renderer_frame: r.renderer_frame,
        consumed_us: now,
        ..Default::default()
    }
}
fn changes(a: &Record, b: &Record) -> u32 {
    let mut bits = 0;
    let ai = a.input.unwrap_or_default();
    let bi = b.input.unwrap_or_default();
    for (i, on) in [
        ai.mesh != bi.mesh,
        ai.support != bi.support,
        a.upload
            .map(|u| (u.support_epoch, u.support_valid, u.support_origin, u.support_matches_packet))
            != b.upload
                .map(|u| (u.support_epoch, u.support_valid, u.support_origin, u.support_matches_packet)),
        a.upload.map(|u| (u.wave_bits, u.fft_wave_bits, u.fft_resource_epoch, u.fft_active))
            != b.upload.map(|u| (u.wave_bits, u.fft_wave_bits, u.fft_resource_epoch, u.fft_active)),
        a.camera != b.camera
            || a.view != b.view
            || a.proj != b.proj
            || a.uploaded_vp != b.uploaded_vp
            || a.uploaded_eye_vp != b.uploaded_eye_vp,
        b.packet != a.packet.wrapping_add(1),
        a.input.is_some() && b.input.is_some() && bi.producer != ai.producer.wrapping_add(1),
        a.input.is_some() != b.input.is_some(),
        a.modes != b.modes || a.selected_signature != b.selected_signature || a.water_span != b.water_span,
        a.upload.map(|u| (u.ground_epoch, u.area)) != b.upload.map(|u| (u.ground_epoch, u.area)),
        a.upload.map(|u| (u.controls, u.counts)) != b.upload.map(|u| (u.controls, u.counts)),
        a.upload.map(|u| u.distant) != b.upload.map(|u| u.distant),
    ]
    .into_iter()
    .enumerate()
    {
        bits |= u32::from(on) << i;
    }
    bits
}
/// Numeric JSON only; no paths/objects/assets. Formatting is final-dump-only.
pub struct JsonRecord<'a>(pub &'a Record);
impl std::fmt::Display for JsonRecord<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let r = self.0;
        let input = r.input.unwrap_or_default();
        let m = input.mesh;
        let s = input.support;
        let u = r.upload.unwrap_or_default();
        write!(
            f,
            "{{\"input_present\":{},\"producer\":{},\"produced_us\":{},\"packet\":{},\"renderer_frame\":{},\"consumed_us\":{},\"changes\":{},",
            r.input.is_some(),
            input.producer,
            input.produced_us,
            r.packet,
            r.renderer_frame,
            r.consumed_us,
            r.changes
        )?;
        write!(
            f,
            "\"mesh\":{{\"resident\":{},\"key\":{:?},\"generation\":{},\"signature\":{},\"origin\":{:?},\"draws\":{},\"dense\":{}}},",
            m.resident, m.key, m.generation, m.signature, m.origin, m.draws, m.dense
        )?;
        write!(
            f,
            "\"support\":{{\"epoch\":{},\"resident_epoch\":{},\"resident_epoch_known\":{},\"pending_epoch\":{},\"pending_epoch_known\":{},\"publication\":{},\"current\":{},\"pending\":{},\"returned\":{},\"origin\":{:?},\"requested\":{:?},\"requested_known\":{},\"refused\":{},\"refused_origin\":{:?},\"events\":{},\"reason\":{},\"reason_hash\":{}}},",
            s.epoch,
            s.resident_epoch,
            s.resident_epoch_known,
            s.pending_epoch,
            s.pending_epoch_known,
            s.publication,
            s.current,
            s.pending,
            s.returned,
            s.origin,
            s.requested,
            s.requested_known,
            s.refused,
            s.refused_origin,
            s.events,
            s.reason as u32,
            s.reason_hash
        )?;
        write!(
            f,
            "\"upload_present\":{},\"upload\":{{\"support_epoch\":{},\"ground_epoch\":{},\"support_valid\":{},\"support_matches_packet\":{},\"support_origin\":{:?},\"wave_bits\":{:?},\"wave_hash\":{},\"area\":{:?},\"controls\":{:?},\"counts\":{:?}}},",
            r.upload.is_some(),
            u.support_epoch,
            u.ground_epoch,
            u.support_valid,
            u.support_matches_packet,
            u.support_origin,
            u.wave_bits,
            u.wave_hash,
            u.area,
            u.controls,
            u.counts
        )?;
        let d = u.distant;
        write!(
            f,
            "\"distant\":{{\"compare_uniform\":{:?},\"spectral_enabled\":{},\"far_requested\":{},\"layout\":{},\"far_supplied\":{},\"far_bound\":{},\"far_positive\":{},\"far_origin\":{:?},\"far_epoch\":{}}},",
            d.compare_uniform,
            d.spectral_enabled,
            d.far_requested,
            d.layout,
            d.far_supplied,
            d.far_bound,
            d.far_positive,
            d.far_origin,
            d.far_epoch
        )?;
        write!(
            f,
            "\"fft\":{{\"resource_epoch\":{},\"input_known\":{},\"active\":{},\"wave_bits\":{:?},\"controls\":{:?}}},",
            u.fft_resource_epoch, u.fft_input_known, u.fft_active, u.fft_wave_bits, u.fft_controls
        )?;
        write!(
            f,
            "\"view\":{:?},\"proj\":{:?},\"uploaded_vp\":{:?},\"uploaded_eye_vp\":{:?},\"camera\":{:?},\"water_span\":{:?},\"selected_signature\":{},\"modes\":{:?}}}",
            r.view, r.proj, r.uploaded_vp, r.uploaded_eye_vp, r.camera, r.water_span, r.selected_signature, r.modes
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn water_state_trace_gate_default_and_bound() {
        for demo in [false, true] {
            for fft in [false, true] {
                for isolated in [false, true] {
                    for v in [None, Some("0"), Some("1"), Some("true")] {
                        assert_eq!(gate(demo, fft, isolated, v), demo && fft && isolated && v == Some("1"));
                    }
                }
            }
        }
        let mut t = Trace::default();
        t.observe(false, true, 0, Record::default());
        assert!(t.session.is_none());
        t.observe(true, false, 0, Record::default());
        assert!(t.session.is_none());
        t.observe(true, true, 100, Record::default());
        assert!(t.session.as_ref().unwrap().records.is_empty());
        for i in 0..CAPACITY - 1 {
            t.observe(
                true,
                true,
                100 + WARMUP_US + i as u64,
                Record {
                    packet: i as u64,
                    ..Default::default()
                },
            );
        }
        let s = t.session.as_ref().unwrap();
        assert_eq!(s.records.len(), CAPACITY - 1);
        assert_eq!(s.records[17].packet, 17);
        assert!(s.records.capacity() * std::mem::size_of::<Record>() <= 2 * 1024 * 1024);
        t.observe(true, true, 100 + WARMUP_US + CAPACITY as u64, Record::default());
        assert!(t.finished && t.session.is_none());
    }
    #[test]
    fn water_state_trace_packet_producer_gap_and_unknown() {
        let a = Record {
            packet: 4,
            input: Some(Input {
                producer: 8,
                ..Default::default()
            }),
            ..Default::default()
        };
        let b = Record {
            packet: 6,
            input: Some(Input {
                producer: 12,
                support: Support {
                    reason: Refusal::MetadataDeadline,
                    epoch: 3,
                    resident_epoch: 2,
                    pending_epoch: 1,
                    ..Default::default()
                },
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(changes(&a, &b) & ((1 << 5) | (1 << 6)), (1 << 5) | (1 << 6));
        assert_ne!(changes(&a, &b) & 2, 0);
        let missing = Record {
            packet: 7,
            ..Default::default()
        };
        assert_ne!(changes(&b, &missing) & (1 << 7), 0);
        assert_eq!(missing.input, None);
    }
    #[test]
    fn water_state_trace_marks_a_distant_change_on_its_own() {
        let a = Record {
            packet: 6,
            upload: Some(Upload::default()),
            ..Default::default()
        };
        let mut b = Record { packet: 7, ..a };
        assert_eq!(changes(&a, &b), 0);
        b.upload.as_mut().unwrap().distant.far_epoch = 2;
        assert_eq!(changes(&a, &b), 1 << 11);
        b.upload.as_mut().unwrap().distant.compare_uniform[0] = 7_f32.to_bits();
        assert!(JsonRecord(&b).to_string().contains("\"compare_uniform\":[1088421888, 0, 0, 0]"));
    }

    #[test]
    fn water_state_trace_time_budget_shutdown_and_gate_loss() {
        let mut timed = Trace::default();
        timed.observe(true, true, 0, Record::default());
        timed.observe(true, true, WARMUP_US, Record::default());
        assert_eq!(timed.session.as_ref().unwrap().records.len(), 1);
        timed.observe(true, true, WARMUP_US + CAPTURE_US, Record::default());
        assert!(timed.finished && timed.session.is_none());
        let mut short = Trace::default();
        short.observe(true, true, 0, Record::default());
        short.observe(true, true, WARMUP_US, Record::default());
        short.flush("test-orderly-shutdown");
        assert!(short.finished && short.session.is_none());
        short.observe(true, true, WARMUP_US + 1, Record::default());
        assert!(short.session.is_none());
        let private = Record {
            packet: 9,
            renderer_frame: 11,
            camera: [0x12345678; 4],
            input: Some(Input::default()),
            upload: Some(Upload::default()),
            ..Default::default()
        };
        let sentinel = sequence_sentinel(private, 77);
        assert_eq!(sentinel.packet, 9);
        assert_eq!(sentinel.renderer_frame, 11);
        assert_eq!(sentinel.consumed_us, 77);
        assert_eq!(sentinel.input, None);
        assert_eq!(sentinel.upload, None);
        assert_eq!(sentinel.camera, [0; 4]);
        let mut lost = Trace::default();
        lost.observe(true, true, 0, Record::default());
        lost.observe(true, true, WARMUP_US, private);
        lost.observe(false, true, WARMUP_US + 1, private);
        assert!(lost.finished && lost.session.is_none());
        eprintln!(
            "STATE_TRACE_LAYOUT input={} upload={} record={} capacity={} bytes={} default_recorder_heap=0",
            std::mem::size_of::<Input>(),
            std::mem::size_of::<Upload>(),
            std::mem::size_of::<Record>(),
            CAPACITY,
            std::mem::size_of::<Record>() * CAPACITY
        );
    }
}

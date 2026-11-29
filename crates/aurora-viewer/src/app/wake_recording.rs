//! User-triggered comparison of a moving resident boat. Only the recording launcher enables this module.
use aurora_render::{DrawLists, FrameParams, Renderer};
use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const SAMPLES: usize = 6;
const INTERVAL: Duration = Duration::from_secs(1);
const MODES: [&str; 3] = ["off", "hull", "foam"];

pub(super) struct Recorder {
    output: PathBuf,
    contact: bool,
    take: Option<Take>,
}

#[derive(Clone, serde::Serialize)]
struct Sample {
    seconds: f64,
    mesh_sides: usize,
    estimated_sides: usize,
}

struct Take {
    dir: PathBuf,
    region: u64,
    samples: Vec<Sample>,
    start: Instant,
    next: Instant,
    writing: Option<JoinHandle<Result<(), String>>>,
}

impl Recorder {
    pub(super) fn new(output: PathBuf) -> Self {
        Self { output, take: None, contact: std::env::var("AURORA_LIVE_WAKE_RECORDING_MODE").is_ok_and(|m| m == "contact") }
    }

    pub(super) fn arm(&mut self, region: Option<u64>) -> String {
        if self.take.is_some() {
            return "Wake comparison is already recording.".into();
        }
        let Some(region) = region else {
            return "Enter the region and drive the boat before starting a wake comparison.".into();
        };
        let dir = self
            .output
            .join(format!("take-{}", chrono::Local::now().format("%Y%m%d-%H%M%S-%6f")));
        if let Err(err) = fs::create_dir_all(&self.output).and_then(|()| fs::create_dir(&dir)) {
            return format!("Could not create wake recording folder: {err}");
        }
        let now = Instant::now();
        self.take = Some(Take {
            dir,
            region,
            samples: Vec::with_capacity(SAMPLES),
            start: now,
            next: now,
            writing: None,
        });
        "Wake recording started. Continue boating while six comparisons are captured.".into()
    }

    pub(super) fn frame(
        &mut self,
        region: Option<u64>,
        params: &FrameParams,
        lists: &DrawLists,
        renderer: &mut Renderer,
    ) -> Option<String> {
        let take = self.take.as_mut()?;
        if take.writing.as_ref().is_some_and(|job| !job.is_finished()) {
            return None;
        }
        if let Some(job) = take.writing.take() {
            if let Err(err) = job.join().unwrap_or_else(|_| Err("The image writer stopped".into())) {
                self.take = None;
                return Some(format!("Wake recording stopped: {err}"));
            }
            if take.samples.len() == SAMPLES {
                let msg = format!("Wake comparison saved. Open {}", take.dir.join("index.html").display());
                self.take = None;
                return Some(msg);
            }
        }
        let now = Instant::now();
        if region != Some(take.region) {
            self.take = None;
            return Some("Wake recording ended because the world view or region changed. Completed samples are in the take folder.".into());
        }
        if now < take.next {
            return None;
        }
        if !self.contact && take.samples.is_empty() && !lists.water_events.iter().any(|e| e.params[1] == 9.0 && e.params[3] > 0.0) {
            self.take = None;
            return Some("No active boat wake was found. Enable FFT Ocean and Boat wakes, drive the boat, then press F8.".into());
        }
        let contact = self.contact;
        let result = if contact {
            renderer.capture_boat_contact_views(params, lists)
        } else {
            renderer.capture_boat_wake_views(params, lists)
        };
        let images = match result {
            Ok(images) => images,
            Err(message) => {
                self.take = None;
                return Some(format!("Wake recording stopped: {message}"));
            }
        };
        // These are scene-wide collector counts for this captured frame. A contact
        // can be active on the far side of a hull or on another nearby vessel.
        let live = lists.water_events.iter().filter(|event| event.params[1] == 10.0);
        let (mut mesh_sides, mut estimated_sides) = (0, 0);
        for event in live {
            if event.position[2] > 0.0 {
                mesh_sides += 1;
            } else {
                estimated_sides += 1;
            }
        }
        take.samples.push(Sample { seconds: now.duration_since(take.start).as_secs_f64(), mesh_sides, estimated_sides });
        take.next = now + INTERVAL;
        let dir = take.dir.clone();
        let samples = take.samples.clone();
        take.writing = Some(std::thread::spawn(move || save_sample(&dir, &samples, images, contact)));
        None
    }
}

fn save_sample(dir: &Path, samples: &[Sample], images: Vec<(u32, u32, Vec<u8>)>, contact: bool) -> Result<(), String> {
    let modes = if contact { ["surface", "sheet", "spray"] } else { MODES };
    for (mode, (width, height, pixels)) in modes.iter().zip(images) {
        let path = dir.join(format!("sample-{:02}-{mode}.jpg", samples.len()));
        let mut file = BufWriter::new(fs::File::create(&path).map_err(|e| e.to_string())?);
        let rgba = image::RgbaImage::from_raw(width, height, pixels).ok_or("Incomplete wake capture")?;
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut file, 94)
            .encode_image(&rgba)
            .map_err(|e| e.to_string())?;
        file.flush().map_err(|e| e.to_string())?;
    }
    let data = serde_json::to_string(samples).map_err(|e| e.to_string())?;
    let index = include_str!("wake_review.html").replace("SAMPLE_DATA", &data).replace("CONTACT_MODE", if contact { "true" } else { "false" });
    let staging = dir.join("review.tmp");
    fs::write(&staging, index)
        .and_then(|()| fs::rename(staging, dir.join("index.html")))
        .map_err(|e| e.to_string())
}

//! A one-frame, local-only capture of the numeric shore field. No framebuffer
//! readback or change to render state is needed. File I/O runs off the UI thread.
use anyhow::{Context, Result};
use aurora_render::{WaterEffects, WaterGround};
use glam::{Mat4, Vec3};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::mpsc,
};

pub(super) fn command(text: &str) -> bool {
    text.trim().eq_ignore_ascii_case("/watercapture")
}

type Frame = (WaterGround, WaterEffects, Value);
pub(super) enum Request {
    Pending,
    Writing(mpsc::Receiver<Result<PathBuf>>),
}

impl Request {
    pub(super) fn poll(self, frame: impl FnOnce() -> Result<Frame>) -> (Option<Self>, Option<String>) {
        let result = match self {
            Self::Pending => frame().and_then(|(ground, settings, metadata)| {
                let (tx, rx) = mpsc::channel();
                std::thread::Builder::new().name("water-capture".into()).spawn(move || {
                    let result = save(&crate::snapshot::default_folder(), &ground, settings, metadata);
                    let _ = tx.send(result);
                })?;
                Ok(Self::Writing(rx))
            }),
            Self::Writing(rx) => match rx.try_recv() {
                Ok(Ok(path)) => {
                    return (
                        None,
                        Some(aurora_i18n::tr!("water-capture-saved", path = path.display().to_string())),
                    );
                }
                Err(mpsc::TryRecvError::Empty) => return (Some(Self::Writing(rx)), None),
                Ok(Err(err)) => Err(err),
                Err(mpsc::TryRecvError::Disconnected) => Err(anyhow::anyhow!("{}", aurora_i18n::tr!("water-capture-worker-stopped"))),
            },
        };
        match result {
            Ok(next) => (Some(next), None),
            Err(err) => (None, Some(aurora_i18n::tr!("water-capture-failed", error = format!("{err:#}")))),
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn frame_metadata(
    ground: &WaterGround,
    settings: WaterEffects,
    time: f32,
    datum: f32,
    planes: &[[f32; 5]],
    eye: Vec3,
    target: Vec3,
    fov_y: f32,
    view: Mat4,
    projection: Mat4,
) -> Value {
    let wave = settings.resolved_wave_frame(time);
    let level = |p: Vec3| {
        planes
            .iter()
            .find(|v| p.x >= v[0] && p.y >= v[1] && p.x < v[0] + v[2] && p.y < v[1] + v[3])
            .map_or(datum, |v| v[4])
    };
    json!({
        "schema": 1, "kind": "aurora-shore", "atlas_width": aurora_render::shoreward::SIDE,
        "coordinates": "viewer-local metres, Z up", "eye": eye.to_array(), "target": target.to_array(),
        "view_columns": view.to_cols_array_2d(), "projection_columns": projection.to_cols_array_2d(),
        "fov_y_rad": fov_y, "eye_level":level(eye), "target_level":level(target), "main_level":datum, "water_planes_xywh_level":planes,
        "bed_origin":ground.origin, "bed_extent":ground.extent,
        "water_time":time, "macro_state":wave.macro_wave.state, "macro_rotations":wave.macro_wave.rotations,
        "micro_state":wave.micro_wave.state, "micro_rotations":wave.micro_wave.rotations,
        "swell_length":settings.ocean_swell_length.clamp(0.5,2.0), "choppiness":settings.ocean_choppiness.clamp(0.0,2.0),
        "settings_flags":settings.flags(), "quality":settings.quality.min(3),
    })
}

fn save(folder: &Path, ground: &WaterGround, effects: WaterEffects, mut metadata: Value) -> Result<PathBuf> {
    let atlas = ground.capture_shore_atlas(effects);
    let width = aurora_render::shoreward::SIDE;
    metadata["atlas_rows"] = (atlas.len() / width).into();
    metadata["atlas_format"] = "little-endian rgba32f".into();
    let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    archive.start_file("frame.json", options)?;
    serde_json::to_writer_pretty(&mut archive, &metadata)?;
    archive.start_file("shore.rgba32f", options)?;
    let mut row = Vec::with_capacity(width * 16);
    for cells in atlas.chunks_exact(width) {
        row.clear();
        for value in cells.iter().flatten() {
            row.extend_from_slice(&value.to_le_bytes());
        }
        archive.write_all(&row)?;
    }
    let bytes = archive.finish()?.into_inner();
    fs::create_dir_all(folder)?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S-%6f");
    let path = folder.join(format!("Aurora-Water-{stamp}.zip"));
    let mut file = fs::File::create_new(&path).with_context(|| aurora_i18n::tr!("water-capture-create"))?;
    let result = file.write_all(&bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(err) = result {
        let _ = fs::remove_file(&path);
        return Err(err.into());
    }
    Ok(path)
}

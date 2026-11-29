//! Query the native lap-corner chart to produce independent CPU camera/contact samples
//! consumed by scripts/test-shore-travel.py. No graphics adapter is required.
use aurora_render::shoreward::{self, Crossing};
use aurora_render::{WaterEffects, WaterGround};
use glam::Vec2;
use std::{error::Error, fs, io::Write, path::PathBuf, sync::Arc, time::Instant};

fn main() -> Result<(), Box<dyn Error>> {
    let output = PathBuf::from(std::env::args_os().nth(1).ok_or("supply an output directory")?);
    fs::create_dir_all(&output)?;
    let center = Vec2::new(128., 180.);
    let height = |x: f32| [20. + (x - center.x) / 16., 20.];
    let side = shoreward::SIDE;
    let heights: Vec<_> = (0..side * side).map(|i| height(((i % side) as f32 + 0.5) * 4.)).collect();
    let mut chart = shoreward::chart(Vec2::ZERO, &heights, &vec![true; side * side], &[]);
    let contour =
        [[-2.75, -0.75], [-2., -1.65], [0.9, -1.45], [1.1, 1.], [-1.45, 1.62], [-2.55, 0.65]].map(|p| center + Vec2::from_array(p));
    let edges: Vec<_> = (0..contour.len())
        .map(|i| Crossing {
            a: contour[(i + 1) % contour.len()],
            b: contour[i],
            level: 20.,
            source: 0,
        })
        .collect();
    chart.set_rock_fronts(&edges);
    assert!(chart.corner.tile_count() > 0);
    let origin = center - Vec2::splat(64.);
    let local: Vec<_> = (0..64 * 64).map(|i| height(origin.x + ((i % 64) as f32 + 0.5) * 2.)).collect();
    let chart = Arc::new(chart);
    let ground = WaterGround {
        shoreward_controls: Some(chart.frame(Instant::now())),
        origin: origin.to_array(),
        extent: 128.,
        heights: local.into(),
        ..Default::default()
    };
    // Isolate the exact coastal component under the same survey and heading.
    // A level inner contact bed gives zero nearshore FFT displacement at all
    // six faces. The unobstructed replay uses the actual sloping inner bed.
    let isolated = WaterGround {
        heights: vec![[20., 20.]; 4096].into(),
        ..ground.clone()
    };
    let settings = WaterEffects {
        experimental_ocean: true,
        shoreward_waves: true,
        macro_amplitude: 1.,
        micro_amplitude: 0.65,
        ..Default::default()
    };
    let mut file = std::io::BufWriter::new(fs::File::create(output.join("cpu-heights.csv"))?);
    writeln!(
        file,
        "face,frame,camera_relative_z_m,contact_relative_z_m,coastal_only_relative_z_m"
    )?;
    for (i, edge) in edges.iter().enumerate() {
        let p = (edge.a + edge.b) * 0.5;
        for frame in 0..120 {
            let t = frame as f32 / 12.;
            let camera = ground.visual_surface_level(p, t, settings, 20., height(p.x)[0]);
            let contact = ground.visual_surface_level_from_eye(p, center, t, settings, 20., height(p.x)[0]);
            let coastal = isolated.visual_surface_level_from_eye(p, center, t, settings, 20., 20.);
            writeln!(file, "{i},{frame},{:.9},{:.9},{:.9}", camera - 20., contact - 20., coastal - 20.)?;
        }
    }
    Ok(())
}

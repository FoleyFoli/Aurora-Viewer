//! Isolates anatomical producers for the dock raster comparison. All seventeen
//! volumes are submitted; shore and unrelated objects contribute no impulses.
use super::{Bodies, PARTS, Sample};
use aurora_render::WaterEffects;
use glam::{Mat4, Quat, Vec3};
use uuid::Uuid;

#[test]
#[ignore = "Exports controlled anatomical events at the renderer input"]
fn export_dock_body_events() {
    use std::fmt::Write;
    let dir = std::path::PathBuf::from(std::env::var_os("AURORA_BODY_REPLAY").expect("output directory"));
    std::fs::create_dir_all(&dir).unwrap();
    let settings = WaterEffects {
        experimental_ocean: true,
        ..Default::default()
    };
    for (name, wading) in [("feet", true), ("hand", false)] {
        let mut bodies = Bodies::default();
        let mut events = Vec::new();
        for frame in 0..=180 {
            let t = frame as f32 / 60.0;
            for part in 0..PARTS.len() {
                let side = if part % 2 == 0 { -1.0 } else { 1.0 };
                let phase = t * std::f32::consts::TAU / 1.2 + (part % 2) as f32 * std::f32::consts::PI;
                let (mut p, radius) = match part {
                    0 | 1 => (Vec3::new(t, side * 0.2, 0.06 + 0.14 * phase.cos()), Vec3::new(0.14, 0.065, 0.06)),
                    2 | 3 => (
                        Vec3::new(t - 0.05, side * 0.2, 0.30 + 0.12 * phase.cos()),
                        Vec3::new(0.06, 0.065, 0.2),
                    ),
                    4 | 5 => (Vec3::new(t - 0.08, side * 0.17, 0.63), Vec3::new(0.09, 0.08, 0.22)),
                    6 | 7 => (Vec3::new(t, side * 0.41, 0.76), Vec3::new(0.07, 0.09, 0.047)),
                    8 | 9 => (Vec3::new(t - 0.03, side * 0.4, 0.96), Vec3::new(0.065, 0.07, 0.15)),
                    10 | 11 => (Vec3::new(t - 0.06, side * 0.30, 1.21), Vec3::new(0.08, 0.08, 0.16)),
                    12 => (Vec3::new(t, 0., 0.8), Vec3::new(0.16, 0.19, 0.14)),
                    13 => (Vec3::new(t, 0., 1.01), Vec3::new(0.16, 0.19, 0.14)),
                    14 => (Vec3::new(t, 0., 1.23), Vec3::new(0.17, 0.20, 0.16)),
                    15 => (Vec3::new(t, 0., 1.47), Vec3::splat(0.08)),
                    _ => (Vec3::new(t, 0., 1.62), Vec3::new(0.10, 0.10, 0.14)),
                };
                if !wading {
                    // A stationary swimmer with a single hand breaching the surface.
                    // Body centroids stay at a fixed world pose except the left hand.
                    p = Vec3::new(p.z - 0.8, p.y, -0.50);
                    if part == 16 {
                        p = Vec3::new(0.71, 0., 0.18);
                    }
                    if part == 6 {
                        let sweep = ((t - 0.55) / 0.90).clamp(0.0, 1.0);
                        let angle = sweep * std::f32::consts::PI;
                        p = Vec3::new(0.54 - 1.05 * sweep, -0.38 - 0.35 * angle.sin(), 0.11 - 0.14 * angle.sin());
                    }
                }
                p.z += 20.;
                bodies.sample(
                    Sample {
                        id: Uuid::nil(),
                        part,
                        matrix: Mat4::from_scale_rotation_translation(radius, Quat::IDENTITY, p),
                        level: 20.,
                        surface: 20.,
                        ground: if wading { 19.84 } else { 17.5 },
                        carrier_z: 0.,
                    },
                    t,
                    settings,
                    &mut events,
                );
            }
        }
        assert!(events.iter().any(|e| e.params[1] == 4.0));
        assert!(events.iter().any(|e| e.params[1] == 8.0));
        let mut csv = String::new();
        for e in events {
            let line = e
                .position
                .into_iter()
                .chain(e.motion)
                .chain(e.params)
                .map(|v| v.to_string())
                .collect::<Vec<_>>()
                .join(",");
            writeln!(&mut csv, "{line}").unwrap();
        }
        std::fs::write(dir.join(format!("{name}.csv")), csv).unwrap();
    }
}

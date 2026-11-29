//! Rainbow and 22° halo in the offline demo
//! (`AURORA_DEMO_SKY_OPTICS=rainbow|halo|clear`):
//! the region answers its ExtEnvironment with a one-key day whose sky has a
//! moisture level (rainbow) or an ice level (halo), the light placed for the
//! demo camera, which looks east.
//!
//! - `rainbow`: the sun low in the west, behind the camera: the bow stands
//!   over the eastern horizon, around the point opposite the sun.
//! - `halo`: the sun low in the east, in front of the camera, inside its
//!   22° ring.
//! - `clear`: the sky and view of `rainbow` without the bow (before / after).
//!
//! The rainbow and halo textures of Second Life are assets of the grid:
//! offline, [`texture`] draws stand-ins with the same layout (the shader's
//! coordinates), from the optics of the bow and of the halo.

use super::HANDLE;
use crate::world::eep::{DEFAULT_HALO_ID, DEFAULT_RAINBOW_ID};
use aurora_llsd::{Llsd, llsd_map};
use aurora_net::NetEvent;
use glam::{Quat, Vec3};
use std::sync::{Arc, OnceLock};
use uuid::Uuid;

/// Frame of the region answer.
const REGION_FRAME: u64 = 40;
pub(super) const HORIZON_DISK: Uuid = Uuid::from_u128(0x9950_2aa0_0000_0000_0000_0000_0023_0001);

// Local noise tile with an opaque bank, a soft edge and a clear interval.
pub(super) const CLOUD_EDGE_TILE: Uuid = Uuid::from_u128(0x9950_2aa0_0000_0000_0000_0000_0028_0001);
const HORIZON_CLOUD_BANK: Uuid = Uuid::from_u128(0x9950_2aa0_0000_0000_0000_0000_0025_0001);

/// Frozen bank comparisons use an absolute EEP texture phase, independent
/// of how long the default day ran before the offline region answered.
pub(crate) fn is_frozen_cloud_bank(sky: &crate::world::eep::SkyFrame) -> bool {
    matches!(sky.cloud_id, HORIZON_CLOUD_BANK | CLOUD_EDGE_TILE) && sky.cloud_scroll_rate == glam::Vec2::ZERO
}

pub(crate) fn cloud_edge_reference(sky: &crate::world::eep::SkyFrame) -> bool {
    static BASELINE: OnceLock<bool> = OnceLock::new();
    sky.cloud_id == CLOUD_EDGE_TILE
        && *BASELINE.get_or_init(|| std::env::var("AURORA_WATER_CLOUD_EDGE_BASELINE").as_deref() == Ok("1"))
}

fn scenario() -> &'static str {
    static S: OnceLock<String> = OnceLock::new();
    S.get_or_init(|| std::env::var("AURORA_DEMO_SKY_OPTICS").unwrap_or_default().trim().to_owned())
}

fn arr(v: &[f32]) -> Llsd {
    Llsd::Array(v.iter().map(|x| Llsd::Real(*x as f64)).collect())
}

/// A clear afternoon sky with the sun towards `sun` and the given rainbow /
/// halo strengths.
fn sky(sun: Vec3, moisture: f32, ice: f32) -> Llsd {
    let q = Quat::from_rotation_arc(Vec3::X, sun.normalize());
    let m = Quat::from_rotation_arc(Vec3::X, -sun.normalize());
    llsd_map! {
        "type" => "sky",
        "sun_rotation" => arr(&[q.x, q.y, q.z, q.w]),
        "moon_rotation" => arr(&[m.x, m.y, m.z, m.w]),
        "sunlight_color" => arr(&[0.95, 0.9, 0.82]),
        "star_brightness" => 250.0,
        "cloud_scale" => 0.0,
        "moisture_level" => moisture,
        "droplet_radius" => 800.0,
        "ice_level" => ice,
        "legacy_haze" => llsd_map! {
            "blue_horizon" => arr(&[0.25, 0.4, 0.75]),
            "blue_density" => arr(&[0.25, 0.45, 0.8]),
            "ambient" => arr(&[0.3, 0.3, 0.33]),
            "haze_density" => 0.6,
            "haze_horizon" => 0.19,
            "density_multiplier" => 0.00018,
            "distance_multiplier" => 0.8,
        },
    }
}

/// Fixed EEP frames for comparing the sky to its reflection over the open
/// ocean. The two ten-degree skies differ only in the size of the glow.
pub(super) fn ocean_horizon(mode: &str) -> Option<Llsd> {
    use crate::world::eep::SkyFrame;

    let cloud_crossing = mode.starts_with("shadow-cloud-sun") || mode.starts_with("shadow-cloud-moon");
    // Optional repeatable phases of the same passing bank.
    let (mode, phase) = if cloud_crossing {
        mode.rsplit_once('-')
            .filter(|(_, suffix)| matches!(*suffix, "clear" | "thin" | "dense"))
            .map_or((mode, None), |(name, suffix)| (name, Some(suffix)))
    } else {
        (mode, None)
    };
    let (sun_height, moon_height) = match mode {
        "horizon-sun" => (1.0, -28.0),
        "cloud-edge" => (2.0, -32.0),
        "horizon-glare" | "horizon-wide" => (10.0, -28.0),
        "horizon-twilight" => (-2.0, -28.0),
        "horizon-day" => (35.0, -28.0),
        "horizon-limb" => (0.0, -28.0),
        "shadow-sun" | "shadow-cloud-sun" | "boat-sunset" => (5.0, -32.0),
        "shadow-moon" | "shadow-cloud-moon" => (-32.0, 5.0),
        "shadow-day" => (35.0, -32.0),
        "horizon-cloud-sun" => (1.0, -28.0),
        "horizon-moon" | "horizon-cloud-moon" => (-32.0, 1.0),
        _ => return None,
    };
    // The open-ocean demo camera looks west and slightly north.
    let rotation = |azimuth: f32, elevation: f32| {
        let (y, x) = azimuth.to_radians().sin_cos();
        let (z, r) = elevation.to_radians().sin_cos();
        Quat::from_rotation_arc(Vec3::X, Vec3::new(r * x, r * y, z))
    };
    let moon_scene = matches!(mode, "horizon-moon" | "horizon-cloud-moon");
    let mut frame = SkyFrame {
        sun_rotation: rotation(if moon_scene { -16.0 } else { 164.0 }, sun_height),
        moon_rotation: rotation(if moon_scene { 164.0 } else { -16.0 }, moon_height),
        // The offline region has no grid asset server. The same neutral disk
        // for both bodies isolates the effect of the atmosphere and EEP light.
        sun_id: HORIZON_DISK,
        moon_id: HORIZON_DISK,
        cloud_scroll_rate: glam::Vec2::ZERO,
        ..SkyFrame::default()
    };
    if matches!(mode, "shadow-sun" | "shadow-moon" | "shadow-day") || cloud_crossing {
        // Same incidence on the bank for the matched sun and moon casts.
        let (sun_az, moon_az) = if matches!(mode, "shadow-moon" | "shadow-cloud-moon") {
            (55.0, 192.0)
        } else {
            (192.0, 55.0)
        };
        frame.sun_rotation = rotation(sun_az, sun_height);
        frame.moon_rotation = rotation(moon_az, moon_height);
        frame.cloud_scale = 0.0;
    }
    if mode == "boat-sunset" {
        // The rear chase camera looks across the stern toward 111 degrees on the straight.
        frame.sun_rotation = rotation(111.0, sun_height);
        frame.cloud_scale = 0.0;
    }
    if mode == "horizon-limb" {
        frame.cloud_scale = 0.0;
    }
    if matches!(mode, "horizon-cloud-sun" | "horizon-cloud-moon") || cloud_crossing {
        frame.cloud_id = HORIZON_CLOUD_BANK;
        frame.cloud_scale = if cloud_crossing { 0.16 } else { 0.32 };
        frame.cloud_shadow = 0.25;
        frame.cloud_pos_density1 = Vec3::new(0.0, 0.0, 1.0);
        frame.cloud_pos_density2.z = 0.0;
        // A slow drift carries the same edge across both celestial bodies.
        frame.cloud_scroll_rate = glam::Vec2::new(0.0, 2.0);
        if cloud_crossing {
            frame.cloud_variance = 0.0;
            if let Some(phase) = phase {
                frame.cloud_scroll_rate = glam::Vec2::ZERO;
                frame.cloud_pos_density1.y = match phase {
                    "clear" => 0.91015625,
                    "thin" => 0.65234375,
                    _ => 0.40625,
                };
            }
        }
    }
    if mode == "cloud-edge" {
        frame.cloud_id = CLOUD_EDGE_TILE;
        frame.cloud_scale = 0.42;
        frame.cloud_shadow = 0.25;
        frame.cloud_pos_density1 = Vec3::new(0.0, 0.671875, 1.0);
        frame.cloud_pos_density2 = Vec3::new(0.0, 0.0, 0.65);
        frame.cloud_variance = 0.04;
    }
    if matches!(mode, "horizon-glare" | "horizon-wide") {
        // The EEP editor stores size as (2 - size) * 20 and focus as -5 * sharpness.
        let size = if mode == "horizon-wide" { 1.90 } else { 1.75 };
        frame.glow.x = (2.0 - size) * 20.0;
        frame.glow.z = -0.5;
    }
    Some(frame.settings_llsd())
}

/// The scenario's sky, `None` when it is off.
fn scenario_sky() -> Option<Llsd> {
    let elevation = |deg: f32| deg.to_radians();
    match scenario() {
        // west, 12° up: the bow's top 30° over the eastern horizon
        "rainbow" | "clear" => {
            let e = elevation(12.0);
            let moisture = if scenario() == "rainbow" { 1.0 } else { 0.0 };
            Some(sky(Vec3::new(-e.cos(), 0.0, e.sin()), moisture, 0.0))
        }
        // east, 14° up
        "halo" => {
            let e = elevation(14.0);
            Some(sky(Vec3::new(e.cos(), 0.0, e.sin()), 0.0, 1.0))
        }
        _ => None,
    }
}

/// Where the demo camera looks: east, raised to the bow's top or to the halo.
pub fn view_direction() -> Option<Vec3> {
    let up = match scenario() {
        "rainbow" | "clear" => 22.0_f32,
        "halo" => 16.0,
        _ => return None,
    }
    .to_radians();
    Some(Vec3::new(up.cos(), 0.0, up.sin()))
}

/// An ExtEnvironment `environment` map with a one-key day.
fn environment(sky: Llsd) -> Llsd {
    let mut frames = aurora_llsd::Map::new();
    frames.insert("sky".into(), sky);
    frames.insert("water".into(), llsd_map! { "type" => "water" });
    llsd_map! {
        "parcel_id" => -1,
        "region_id" => Uuid::nil(),
        "day_length" => 14400,
        "day_offset" => 57600,
        "track_altitudes" => arr(&[1000.0, 2000.0, 3000.0]),
        "is_default" => false,
        "day_cycle" => llsd_map! {
            "type" => "daycycle",
            "frames" => Llsd::Map(frames),
            "tracks" => Llsd::Array(vec![
                Llsd::Array(vec![llsd_map! {"key_keyframe" => 0.0, "key_name" => "water"}]),
                Llsd::Array(vec![llsd_map! {"key_keyframe" => 0.0, "key_name" => "sky"}]),
            ]),
        },
    }
}

/// Events of this frame for the selected scenario.
pub fn events(frame: u64) -> Vec<NetEvent> {
    let Some(sky) = scenario_sky() else {
        return Vec::new();
    };
    match frame {
        1 => vec![NetEvent::Capabilities {
            handle: HANDLE,
            caps: Arc::new(
                [("ExtEnvironment".to_owned(), "demo://environment".to_owned())]
                    .into_iter()
                    .collect(),
            ),
        }],
        REGION_FRAME => {
            log::info!("demo sky ({}): region answer", scenario());
            vec![NetEvent::Environment {
                handle: HANDLE,
                parcel_id: -1,
                environment: environment(sky),
            }]
        }
        _ => Vec::new(),
    }
}

/// sRGB-like bytes of a color in 0..1.
fn bytes(c: Vec3) -> [u8; 4] {
    let b = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
    [b(c.x), b(c.y), b(c.z), 255]
}

/// Hue of a wavelength band position `p` (0 red .. 1 violet).
fn spectrum(p: f32) -> Vec3 {
    const STOPS: [(f32, [f32; 3]); 6] = [
        (0.0, [0.36, 0.11, 0.08]),
        (0.2, [0.36, 0.2, 0.0]),
        (0.4, [0.27, 0.28, 0.0]),
        (0.6, [0.16, 0.28, 0.16]),
        (0.8, [0.0, 0.23, 0.38]),
        (1.0, [0.22, 0.22, 0.32]),
    ];
    let p = p.clamp(0.0, 1.0);
    let i = STOPS.iter().rposition(|(at, _)| *at <= p).unwrap_or(0).min(STOPS.len() - 2);
    let (a, ca) = STOPS[i];
    let (b, cb) = STOPS[i + 1];
    Vec3::from(ca).lerp(Vec3::from(cb), (p - a) / (b - a))
}

/// The rainbow texture: 8 droplet radii across, 512 rows of skyF's v
/// (rows top to bottom, v up the image). Outside the bow a faint veil; the
/// colored band from red at v 0.18 (42° from the antisolar point) to violet
/// at 0.23; inside it the brighter interior of the bow fading towards v
/// 0.67, where the shader's stretched interior reaches.
fn rainbow() -> (Vec<u8>, u32, u32) {
    const W: u32 = 8;
    const H: u32 = 512;
    let veil = 36.0 / 255.0;
    let mut px = Vec::with_capacity((W * H * 4) as usize);
    for row in 0..H {
        let v = 1.0 - (row as f32 + 0.5) / H as f32;
        for x in 0..W {
            // bigger drops: a slightly brighter, purer bow
            let drop = 0.88 + 0.12 * x as f32 / (W - 1) as f32;
            let c = if (0.178..0.232).contains(&v) {
                let p = (v - 0.178) / 0.054;
                // the band over a background going from the veil (outside)
                // to the interior's grey (inside), with soft edges
                let ground = Vec3::splat(veil + (0.3 * drop - veil) * ((p - 0.7) / 0.3).clamp(0.0, 1.0));
                let edge = (p * 6.0).min((1.0 - p) * 6.0).clamp(0.0, 1.0);
                ground.lerp(spectrum(p) * drop + Vec3::splat(0.04), edge)
            } else if v >= 0.232 {
                // the interior, brightest along the bow
                let k = ((0.67 - v) / (0.67 - 0.232)).clamp(0.0, 1.0);
                Vec3::splat(veil + (0.3 - veil) * k.powf(1.3) * drop)
            } else {
                Vec3::splat(veil)
            };
            px.extend_from_slice(&bytes(c));
        }
    }
    (px, W, H)
}

/// The halo texture: 128 × 128, every column the profile skyF reads at the
/// left edge, rows of v = sin(angle to the light) (top to bottom, v up the
/// image). Dark inside 21.5°, a red inner rim, then white light fading out
/// to about 35° (the halo's tail).
fn halo() -> (Vec<u8>, u32, u32) {
    const N: u32 = 128;
    let mut px = Vec::with_capacity((N * N * 4) as usize);
    for row in 0..N {
        let v = 1.0 - (row as f32 + 0.5) / N as f32;
        let deg = v.clamp(0.0, 1.0).asin().to_degrees();
        let c = if deg < 21.5 {
            Vec3::ZERO
        } else {
            let t = deg - 21.5;
            // rim: red, then orange and yellow in the first degree and a half
            let rim = Vec3::new(0.42, 0.16, 0.02).lerp(Vec3::new(0.44, 0.38, 0.2), (t / 1.5).clamp(0.0, 1.0));
            let fade = (-(t - 1.0).max(0.0) / 4.5).exp();
            rim.lerp(Vec3::splat(0.42), (t / 3.0).clamp(0.0, 1.0)) * fade * (t / 0.4).clamp(0.0, 1.0)
        };
        let p = bytes(c);
        for _ in 0..N {
            px.extend_from_slice(&p);
        }
    }
    (px, N, N)
}

fn cloud_bank() -> (Vec<u8>, u32, u32) {
    let side = 64;
    let mut pixels = Vec::with_capacity((side * side * 4) as usize);
    for y in 0..side {
        for x in 0..side {
            let angle = std::f32::consts::TAU / side as f32;
            let band = (y as f32 * angle + 0.35 * (x as f32 * angle).sin()).cos();
            let noise = ((0.5 + 0.48 * band) * 255.0).round() as u8;
            pixels.extend_from_slice(&[noise, noise, noise, 255]);
        }
    }
    (pixels, side, side)
}

fn horizon_disk() -> (Vec<u8>, u32, u32) {
    const N: u32 = 64;
    let half = N as f32 * 0.5;
    let mut pixels = Vec::with_capacity((N * N * 4) as usize);
    for row in 0..N {
        for col in 0..N {
            let x = col as f32 + 0.5 - half;
            let y = row as f32 + 0.5 - half;
            let coverage = (half - 0.5 - x.hypot(y)).clamp(0.0, 1.0);
            pixels.extend_from_slice(&[255, 255, 255, (255.0 * coverage).round() as u8]);
        }
    }
    (pixels, N, N)
}

/// Pixels of the stand-in textures (RGBA8, rows top to bottom), in the
/// offline demo. Grid sessions fetch their environment's referenced assets.
pub fn texture(id: &Uuid) -> Option<(Vec<u8>, u32, u32)> {
    if std::env::var_os("AURORA_DEMO").is_none() {
        None
    } else if *id == CLOUD_EDGE_TILE {
        let tile = include_bytes!("../assets/demo-cloud-edge.r8");
        let rgba = tile.iter().flat_map(|&v| [v, v, v, 255]).collect();
        Some((rgba, 128, 128))
    } else if *id == HORIZON_CLOUD_BANK {
        Some(cloud_bank())
    } else if *id == HORIZON_DISK {
        Some(horizon_disk())
    } else if view_direction().is_none() {
        None
    } else if *id == DEFAULT_RAINBOW_ID {
        Some(rainbow())
    } else if *id == DEFAULT_HALO_ID {
        Some(halo())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Row of skyF's v in a texture of `h` rows (v runs up the image).
    fn row(v: f32, h: u32) -> usize {
        ((1.0 - v) * h as f32) as usize
    }

    #[test]
    fn rainbow_band_runs_from_red_outside_to_blue_inside() {
        let (px, w, h) = rainbow();
        assert_eq!((w, h, px.len()), (8, 512, 8 * 512 * 4));
        let at = |v: f32| {
            let i = row(v, h) * w as usize * 4 + 4 * 4;
            [px[i], px[i + 1], px[i + 2]]
        };
        let red = at(0.186);
        let blue = at(0.222);
        assert!(red[0] > red[2] + 40, "{red:?}");
        assert!(blue[2] > blue[0] + 40, "{blue:?}");
        // the veil outside, a brighter interior inside
        assert_eq!(at(0.1), [36, 36, 36]);
        assert!(at(0.3)[0] > 60);
    }

    #[test]
    fn halo_is_dark_inside_22_degrees_and_lit_on_its_ring() {
        let (px, n, _) = halo();
        let at = |deg: f32| {
            let v = deg.to_radians().sin();
            let i = row(v, n) * n as usize * 4;
            [px[i], px[i + 1], px[i + 2]]
        };
        assert_eq!(at(15.0), [0, 0, 0]);
        let rim = at(22.2);
        assert!(rim[0] > 60 && rim[0] > rim[2], "{rim:?}");
        assert!(at(26.0)[2] > 40);
        assert!(at(50.0)[0] < 10);
    }

    #[test]
    fn scenarios_put_the_light_where_the_camera_sees_the_effect() {
        let rainbow = sky(Vec3::new(-1.0, 0.0, 0.2), 1.0, 0.0);
        let Some(crate::world::eep::Settings::Sky(s)) = crate::world::eep::Settings::from_llsd(&rainbow) else {
            panic!("a sky");
        };
        assert_eq!((s.moisture_level, s.ice_level, s.droplet_radius), (1.0, 0.0, 800.0));
        assert!(s.sun_direction().x < -0.9);
    }

    #[test]
    fn low_cloud_scenes_share_one_bank_and_put_the_visible_body_at_one_degree() {
        use crate::world::eep::Settings;
        for (key, moon) in [("horizon-cloud-sun", false), ("horizon-cloud-moon", true)] {
            let Some(Settings::Sky(sky)) = Settings::from_llsd(&ocean_horizon(key).unwrap()) else {
                panic!("a sky");
            };
            let direction = if moon { sky.moon_direction() } else { sky.sun_direction() };
            assert!((direction.z.asin().to_degrees() - 1.0).abs() < 0.001);
            assert_eq!(sky.cloud_id, HORIZON_CLOUD_BANK);
            assert!(sky.cloud_scale > 0.0 && sky.cloud_scroll_rate.y > 0.0);
        }
        let (pixels, width, height) = cloud_bank();
        assert_eq!(pixels.len(), (width * height * 4) as usize);
        assert!(pixels.chunks_exact(4).any(|px| px[0] < 16));
        assert!(pixels.chunks_exact(4).any(|px| px[0] > 240));
    }

    #[test]
    fn cloud_edge_uses_frozen_phase_at_two_degrees() {
        use crate::world::eep::Settings;
        let Some(Settings::Sky(sky)) = Settings::from_llsd(&ocean_horizon("cloud-edge").unwrap()) else {
            panic!("expected a sky");
        };
        assert!(is_frozen_cloud_bank(&sky));
        assert_eq!(sky.cloud_id, CLOUD_EDGE_TILE);
        assert!((sky.sun_direction().z.asin().to_degrees() - 2.0).abs() < 0.001);
        assert_eq!(sky.cloud_pos_density1.y, 0.671875);
        assert!(sky.cloud_pos_density2.z > 0.0);
        let tile = include_bytes!("../assets/demo-cloud-edge.r8");
        assert_eq!(tile.len(), 128 * 128);
        assert!(tile.iter().max() > tile.iter().min());
    }

    #[test]
    fn shadow_bank_uses_matched_sources_at_five_degrees() {
        use crate::world::eep::Settings;
        for (name, lunar, elevation) in [
            ("shadow-sun", false, 5.0_f32),
            ("shadow-moon", true, 5.0),
            ("shadow-day", false, 35.0),
        ] {
            let Some(Settings::Sky(sky)) = Settings::from_llsd(&ocean_horizon(name).unwrap()) else {
                panic!("a sky");
            };
            let (source, other) = if lunar {
                (sky.moon_direction(), sky.sun_direction())
            } else {
                (sky.sun_direction(), sky.moon_direction())
            };
            assert!((source.z.asin().to_degrees() - elevation).abs() < 0.001);
            assert!((source.y.atan2(source.x).to_degrees().rem_euclid(360.0) - 192.0).abs() < 0.001);
            assert!(other.z < 0.0);
            assert_eq!(sky.cloud_scale, 0.0);
        }
    }

    #[test]
    fn bank_cloud_crossing_uses_matching_sources_and_repeatable_weather() {
        use crate::world::eep::Settings;
        for body in ["sun", "moon"] {
            let scenario = format!("shadow-cloud-{body}");
            let decode = |key: &str| match Settings::from_llsd(&ocean_horizon(key).unwrap()).unwrap() {
                Settings::Sky(frame) => frame,
                _ => panic!("a sky"),
            };
            let moving = decode(&scenario);
            assert_eq!(moving.cloud_id, HORIZON_CLOUD_BANK);
            assert_eq!(moving.cloud_variance, 0.0);
            assert!(moving.cloud_scroll_rate.y > 0.0);
            let dir = if body == "sun" {
                moving.sun_direction()
            } else {
                moving.moon_direction()
            };
            assert!((dir.z.asin().to_degrees() - 5.0).abs() < 0.001);
            let phases = ["clear", "thin", "dense"].map(|p| decode(&format!("{scenario}-{p}")));
            for fixed in &phases {
                assert_eq!(fixed.cloud_scroll_rate, glam::Vec2::ZERO);
                assert_eq!(fixed.cloud_id, moving.cloud_id);
                assert_eq!(fixed.sun_rotation, moving.sun_rotation);
                assert_eq!(fixed.moon_rotation, moving.moon_rotation);
                assert_eq!(fixed.cloud_shadow, moving.cloud_shadow);
            }
            assert!(
                phases[0].cloud_pos_density1 != phases[1].cloud_pos_density1
                    && phases[1].cloud_pos_density1 != phases[2].cloud_pos_density1
            );
        }
    }

    #[test]
    fn ten_degree_glare_fixtures_differ_only_in_glow_size() {
        use crate::world::eep::Settings;

        let load = |name| match Settings::from_llsd(&ocean_horizon(name).expect("horizon scenario")) {
            Some(Settings::Sky(sky)) => sky,
            _ => panic!("a sky"),
        };
        let standard = load("horizon-glare");
        let mut wide = load("horizon-wide");
        assert!((standard.sun_direction().z.asin().to_degrees() - 10.0).abs() < 0.001);
        assert_eq!(standard.glow.z, -0.5);
        assert_eq!(standard.glow.x, 5.0);
        assert!((wide.glow.x - 2.0).abs() < 0.00001);
        wide.glow.x = standard.glow.x;
        assert_eq!(wide.settings_llsd(), standard.settings_llsd());
    }
}

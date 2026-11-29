//! Deterministic offline water contacts, sent through the ordinary object path.

use crate::camera::Camera;
use crate::settings::Settings;
use crate::world::World;
use aurora_net::NetEvent;
use glam::{Quat, Vec3};
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};
use uuid::Uuid;

#[path = "demo_water_wake.rs"]
mod wake;

#[path = "demo_water_dock.rs"]
mod dock;

#[path = "demo_water_bank.rs"]
mod bank;

#[path = "demo_water_scale.rs"]
mod scale;

pub const CONTACT_ANIM: Uuid = Uuid::from_u128(0x9950_2aa0_0000_0000_0000_0000_0000_0001);

pub fn mode() -> Option<&'static str> {
    static MODE: OnceLock<Option<String>> = OnceLock::new();
    MODE.get_or_init(|| std::env::var("AURORA_DEMO_WATER").ok()).as_deref()
}

/// Wave-shape editing is an offline diagnostic, including in the bank demos.
pub fn wave_authoring(offline: bool) -> bool {
    static REQUESTED: OnceLock<bool> = OnceLock::new();
    offline && *REQUESTED.get_or_init(|| std::env::var("AURORA_DEMO_WAVE_AUTHORING").as_deref() == Ok("1"))
}

/// Evaluated only against the actual application's offline flag, not AURORA_DEMO.
pub fn flicker_diagnostic(offline: bool, fft: bool) -> Option<aurora_render::water_effects::FlickerDiagnostic> {
    static REQUEST: OnceLock<Option<String>> = OnceLock::new();
    let request = REQUEST.get_or_init(|| std::env::var("AURORA_DEMO_WATER_FLICKER").ok());
    parse_flicker(request.as_deref(), offline, fft)
}
fn parse_flicker(request: Option<&str>, offline: bool, fft: bool) -> Option<aurora_render::water_effects::FlickerDiagnostic> {
    use aurora_render::water_effects::FlickerDiagnostic;
    if !offline || !fft {
        return None;
    }
    match request? {
        "baseline" => Some(FlickerDiagnostic::Baseline),
        "no-glint" => Some(FlickerDiagnostic::NoGlint),
        "no-ssr" => Some(FlickerDiagnostic::NoSsr),
        _ => None,
    }
}
pub fn log_flicker(mode: aurora_render::water_effects::FlickerDiagnostic) {
    static LOGGED: OnceLock<()> = OnceLock::new();
    LOGGED.get_or_init(|| {
        log::info!("offline FFT water flicker diagnostic: {mode:?}; frozen wave/EEP normal phase=8.0s; use interactive:still:no-foam comparison scenario")
    });
}

/// Fixed wave and actor phase for same-camera optical comparisons.
pub fn inspection_frozen() -> bool {
    mode().is_some_and(frozen_mode)
}

fn frozen_mode(mode: &str) -> bool {
    mode.contains("optics-") || mode.split(':').any(|part| part == "still")
}

pub fn inspection_time(time: f32, frame: u64) -> f32 {
    inspection_time_for_mode(mode(), time, frame)
}

/// Only the automated wake fixture uses a clock that waits for PNG readbacks.
pub fn record_wake() -> bool {
    mode().is_some_and(|m| wake::enabled(m) && m.split(':').any(|p| p == "record-view"))
}

fn coupling_mode(mode: &str) -> bool {
    mode.split(':').any(|part| part == "coupling")
}

fn ocean_mode(mode: &str) -> bool {
    mode.split(':')
        .any(|part| part == "ocean" || part == "coast" || part == "coast-off")
}

// Terrain replacement is an explicit diagnostic, never implied by enabling coasts.
fn synthetic_coast_mode(mode: &str) -> bool {
    dock::enabled(mode) || bank::mirror_inland(mode).is_some()
        || mode.split(':').any(|part| {
            matches!(
                part,
                "coast-fixture" | "coast-shoreline-fixture" | "surf-beach" | "float-bank" | "mesh-bank" | "coastal-inlet"
            )
        })
}

// Repeating producer-frame sweep: 16 held at either end, 64 frames each way.
// The same integer step on each leg yields the same eye/target, even on a slow GPU.
fn lod_camera(frame: u64, yaw_only: bool) -> (Vec3, Vec3) {
    let phase = frame % 160;
    let step = 80 - phase.abs_diff(80);
    let t = step.saturating_sub(8).min(64) as f32 / 64.;
    let t = t * t * (3. - 2. * t);
    let patch = Vec3::new(-669., 110., 20.);
    if yaw_only {
        let eye = patch + Vec3::new(480., 0., 30.);
        let yaw = (t * 2. - 1.) * 18_f32.to_radians();
        (eye, eye + Quat::from_rotation_z(yaw) * (patch - eye))
    } else {
        let radius = 704. - 592. * t;
        (patch + Vec3::new(radius, 0., radius / 16.), patch)
    }
}

// A matched wide-to-close sweep over open water; interactive mode frames once.
fn ocean_camera(mode: &str, frame: u64) -> Option<(Vec3, Vec3)> {
    ocean_mode(mode).then(|| {
        let t = (frame.saturating_sub(780) as f32 / 600.0).clamp(0.0, 1.0);
        let t = t * t * (3.0 - 2.0 * t);
        if dock::enabled(mode) {
            dock::view(mode)
        } else if mode.split(':').any(|part| part == "lod-dolly") {
            lod_camera(frame, false)
        } else if mode.split(':').any(|part| part == "lod-yaw") {
            lod_camera(frame, true)
        } else if mode.split(':').any(|part| part == "cloud-edge") {
            let eye = Vec3::new(35.0, 110.0, 27.0);
            let (y, x) = 164.0_f32.to_radians().sin_cos();
            (eye, eye + Vec3::new(x, y, 2.0_f32.to_radians().tan()) * 90.0)
        } else if wake::enabled(mode) && mode.split(':').any(|p| p == "record-view") {
            wake::record_camera()
        } else if wake::enabled(mode) {
            wake::camera()
        } else if mode.split(':').any(|p| p == "shadow-bank") {
            (Vec3::new(168.0, 174.0, 25.5), Vec3::new(144.0, 181.0, 21.9))
        } else if bank::enabled(mode) {
            bank::camera(bank::mesh(mode))
        } else if bank::mirror_inland(mode).is_some() {
            bank::mirror_camera()
        } else if mode.split(':').any(|p| p == "coastal-inlet") {
            if mode.split(':').any(|p| p == "cliff-contact") {
                let center = bank::LAP_CENTER.extend(20.);
                (center + Vec3::new(-9.8,-6.4,2.55), center + Vec3::new(-4.96,0.30,0.04))
            } else if mode.split(':').any(|p| p == "lap-corner") {
                let center = bank::LAP_CENTER.extend(20.0);
                let eye = if mode.split(':').any(|p| p == "lap-overhead") {
                    Vec3::new(-2.6, -5.4, 9.0)
                } else {
                    Vec3::new(-5.8, -8.8, 5.2)
                };
                (center + eye, center + Vec3::new(-0.7, 0.35, 0.))
            } else if mode.split(':').any(|p| p == "rock-contact") {
                (Vec3::new(119.1, 177.7, 22.25), Vec3::new(110.6, 184.2, 20.05))
            } else if mode.split(':').any(|p| p == "grazing") {
                // Sight along the steep headland with open water beside it.
                (Vec3::new(127.9, 217.8, 21.35), Vec3::new(128.35, 231.8, 19.2))
            } else if mode.split(':').any(|p| p == "bank-patterns") {
                // Look across several adjacent laps from offshore so their spacing is visible.
                (Vec3::new(118.2, 178.0, 27.6), Vec3::new(109.1, 178.5, 20.0))
            } else if mode.split(':').any(|p| p == "bank-detail") {
                // Frame a few metres of the gentle native bank and its waterline.
                (Vec3::new(108.5, 178.7, 21.45), Vec3::new(109.85, 182.25, 19.96))
            } else {
                bank::inlet_camera()
            }
        } else if mode.split(':').any(|part| part == "surf-beach") {
            (Vec3::new(135.0, 196.0, 23.4), Vec3::new(119.0, 180.0, 20.0))
        } else if mode.split(':').any(|part| part == "coast-shoreline-fixture") {
            (Vec3::new(-24.0, 50.0, 29.0), Vec3::new(0.0, 110.0, 19.5))
        } else if synthetic_coast_mode(mode) {
            (Vec3::new(-42.0, -38.0, 35.0), Vec3::new(8.0, 38.0, 16.0))
        } else if mode.split(':').any(|part| part == "coast-sweep") {
            let eye = Vec3::new(35.0, 110.0, 27.0).lerp(Vec3::new(-650.0, 150.0, 55.0), t);
            (eye, Vec3::new(eye.x - 85.0, eye.y + 20.0, 18.0))
        } else if mode.split(':').any(|part| part == "coast-depth") {
            (Vec3::new(-100.0, 105.0, 10.0), Vec3::new(-200.0, 135.0, -28.0))
        } else if mode.split(':').any(|part| part == "continuity") {
            // Cross the region edge and several old 64/160 m mesh transitions.
            // The final rise exposes the distant fade without changing wave time.
            let rise = ((t - 0.7) / 0.3).clamp(0.0, 1.0);
            let eye =
                Vec3::new(35.0, 110.0, 24.0).lerp(Vec3::new(-190.0, 150.0, 24.0), t) + Vec3::Z * (rise * rise * (3.0 - 2.0 * rise) * 18.0);
            (eye, Vec3::new(eye.x - 85.0, eye.y + 20.0, 20.0))
        } else {
            (
                Vec3::new(35.0, 110.0, 27.0).lerp(Vec3::new(15.0, 130.0, 23.5), t),
                Vec3::new(-55.0, 135.0, 19.0).lerp(Vec3::new(-70.0, 160.0, 20.0), t),
            )
        }
    })
}

fn inspection_time_for_mode(mode: Option<&str>, time: f32, frame: u64) -> f32 {
    if mode.is_some_and(frozen_mode) {
        8.0
    } else if mode.is_some_and(|m| (bank::enabled(m) || ocean_mode(m)) && m.split(':').any(|part| part == "realtime")) {
        // Interactive ocean inspection should lap at the same speed on a
        // 30 Hz or 240 Hz PC. Captures omit realtime to retain matched frames.
        time
    } else if mode.is_some_and(|m| coupling_mode(m) || ocean_mode(m) || scale::enabled(m)) {
        frame as f32 / 60.0
    } else {
        time
    }
}

fn coupling_camera(mode: &str) -> Option<(Vec3, Vec3)> {
    coupling_mode(mode).then_some((Vec3::new(27.0, 125.0, 22.2), Vec3::new(32.0, 132.0, 19.8)))
}

// Pure fixture construction leaves the ordinary demo world untouched.
fn coupling_objects(mode: &str) -> Option<Vec<aurora_net::objects::ObjectUpdate>> {
    coupling_mode(mode).then(|| {
        vec![super::prim(
            99501,
            Vec3::new(32.0, 132.0, 19.5),
            Quat::IDENTITY,
            Vec3::new(1.2, 1.2, 4.0),
            super::shape(
                aurora_prim::params::LL_PCODE_PATH_LINE,
                aurora_prim::params::LL_PCODE_PROFILE_SQUARE,
                100,
                0,
                0,
            ),
            super::te([0.5, 0.45, 0.35, 1.0], 0, false, 0.0),
            Default::default(),
            "",
        )]
    })
}

// Capture fixtures stay deterministic; interactive inspection frames once
// and never takes the camera or effect settings back from the user.
fn fixture_control(mode: &str, first: bool, frame: u64) -> (bool, bool) {
    let interactive = mode.split(':').any(|part| part == "interactive");
    (first || (!interactive && frame == 720), first || !interactive)
}

// Explicit captures do not inherit disabled subeffects from an earlier demo.
// Interactive inspection configures once, then preserves the user's edits.
fn fixture_effects(mode: &str) -> crate::settings::WaterEffectsSettings {
    let has = |part: &str| mode.split(':').any(|p| p == part);
    if dock::enabled(mode) {
        // Exercise the session resolver used on grid; only fixture controls
        // for sea state and the matched effects-off reference differ.
        let mut effects = crate::settings::WaterEffectsSettings { enabled: true, ..Default::default() }.for_session(false);
        if has("calm") { effects.macro_amplitude = 0.35; effects.micro_amplitude = 0.5; }
        if has("no-foam") {
            effects.shore_foam = false; effects.crest_foam = false;
            effects.contact_foam = false; effects.vessel_foam = false;
        }
        if has("no-wake") { effects.interactions = false; effects.splashes = false; effects.bubbles = false; }
        return effects;
    }
    let strength = |prefix: &str| {
        aurora_render::water_controls::amplitude(
            mode.split(':')
                .find_map(|p| p.strip_prefix(prefix)?.parse::<f32>().ok())
                .unwrap_or(1.0),
        )
    };
    crate::settings::WaterEffectsSettings {
        enabled: mode.split(':').next() != Some("off"),
        experimental_ocean: has("fft"),
        shoreward_waves: has("shoreward"),
        extend_ocean_terrain: has("coast"),
        macro_amplitude: strength("macro-"),
        micro_amplitude: strength("micro-"),
        quality: match mode.split(':').next().unwrap_or("") {
            "low" => 0,
            "high" => 2,
            "ultra" => 3,
            _ => 1,
        },
        waves: !has("no-waves"),
        vessel_breaker_detail: if has("hull-surface") {
            0
        } else if has("hull-sheet") || has("no-spray") {
            1
        } else {
            2
        },
        vessel_foam: has("fft") && wake::enabled(mode) && has("wake-foam") && !has("no-wake-foam") && !has("no-foam"),
        interactions: (!ocean_mode(mode) || wake::enabled(mode)) && !has("no-wake") && !mode.contains("waterline") && !frozen_mode(mode),
        wet_ground: !has("no-wet-ground") && crate::settings::WaterEffectsSettings::default().wet_ground,
        absorption: !has("no-absorption"),
        fresnel: !has("no-fresnel"),
        shore_foam: (!ocean_mode(mode) || (has("fft") && has("shore-foam")))
            && !has("no-foam")
            && !has("no-shore-foam")
            && !mode.contains("parts-"),
        contact_foam: !ocean_mode(mode) && !has("no-foam") && !has("no-contact-foam"),
        crest_foam: (!ocean_mode(mode) || (has("fft") && has("crest-foam"))) && !has("no-foam") && !has("no-crest-foam"),
        caustics: !ocean_mode(mode) && !coupling_mode(mode) && !has("no-caustics") && !mode.contains("parts-"),
        splashes: (!ocean_mode(mode) || (has("cliff-contact") && !frozen_mode(mode))) && !has("no-spray"),
        bubbles: !ocean_mode(mode) && !has("no-bubbles"),
        ..Default::default()
    }
}

fn cycle_effects(step: u64) -> crate::settings::WaterEffectsSettings {
    let mut effects = crate::settings::WaterEffectsSettings {
        enabled: true,
        quality: (step % 4) as u8,
        ..Default::default()
    };
    match step % 13 {
        0 => effects.enabled = false,
        1 => effects.waves = false,
        2 => effects.absorption = false,
        3 => effects.fresnel = false,
        4 => effects.shore_foam = false,
        5 => effects.contact_foam = false,
        6 => effects.crest_foam = false,
        7 => effects.interactions = false,
        8 => effects.caustics = false,
        9 => effects.splashes = false,
        10 => effects.bubbles = false,
        11 => effects.wet_ground = false,
        _ => {}
    }
    effects
}

// The floor centre is outside the local water atlas; its near edge still
// crosses the viewed water. This catches centre-distance candidate rejection.
fn authored_bed_object(mode: &str) -> Option<aurora_net::objects::ObjectUpdate> {
    mode.split(':').any(|p| p == "bed-prim").then(|| {
        super::prim(
            99540,
            Vec3::new(-480.0, 128.0, 17.5),
            Quat::IDENTITY,
            Vec3::new(1024.0, 1024.0, 1.0),
            super::shape(
                aurora_prim::params::LL_PCODE_PATH_LINE,
                aurora_prim::params::LL_PCODE_PROFILE_SQUARE,
                100,
                0,
                0,
            ),
            super::te([0.42, 0.34, 0.22, 1.0], 0, false, 0.0),
            Default::default(),
            "",
        )
    })
}

fn coast_fixture(world: &mut World, mode: &str) {
    if !synthetic_coast_mode(mode) {
        return;
    }
    let Some(handle) = world.main_region else { return };
    let Some(region) = world.regions.get_mut(&handle) else { return };
    let w = region.heightmap.size_x;
    let h = region.heightmap.size_y;
    let shoreline = mode.split(':').any(|part| part == "coast-shoreline-fixture");
    let bank = bank::enabled(mode);
    let mesh_bank = bank::mesh(mode);
    let mirror_inland = bank::mirror_inland(mode);
    let inlet = mode.split(':').any(|part| part == "coastal-inlet");
    let lap_corner = mode.split(':').any(|part| matches!(part, "lap-corner" | "cliff-contact"));
    let surf = mode.split(':').any(|part| part == "surf-beach");
    let water = region.info.as_ref().map_or(20.0, |i| i.water_height);
    for py in 0..h / 16 {
        for px in 0..w / 16 {
            let data: Vec<_> = (0..256)
                .map(|i| {
                    let x = (px * 16 + i % 16) as f32;
                    let y = (py * 16 + i / 16) as f32;
                    if dock::enabled(mode) {
                        dock::bed(x, water)
                    } else if bank {
                        bank::elevation(x, y, water, mesh_bank)
                    } else if let Some(inland) = mirror_inland {
                        bank::mirror_elevation(x, water, inland)
                    } else if lap_corner {
                        water + (x - bank::LAP_CENTER.x) / 16.0
                    } else if inlet {
                        bank::inlet_elevation(x, y, water)
                    } else if surf {
                        // Gently curving 1:32 slope rising eastward, well inside the
                        // region and the local simulation grid at the matched view.
                        water + (x - 128.0 - 3.0 * (y / 20.0).sin()) / 32.0
                    } else if shoreline {
                        // Cross the old half-metre mode switch continuously,
                        // including an outward-rising first row below water.
                        water - 0.5 + y / 128.0 - 0.6 * x.min(2.0)
                    } else {
                        // South-west corner underwater; west boundary rises into a cliff.
                        12.0 + 0.18 * y.min(110.0) + 0.01 * x
                    }
                })
                .collect();
            let dirty = region.heightmap.apply_patch(px, py, 16, &data);
            region.dirty_chunks.extend(dirty);
            region.terrain_revision = region.terrain_revision.wrapping_add(1);
        }
    }
    let info = region.info.as_ref().map(|i| (**i).clone());
    if mode.split(':').any(|p| p == "coast-neighbor")
        && let Some(mut info) = info
    {
        // A known neighbor with pending terrain must suppress closure, not
        // become a fictional void just because its height patches are absent.
        info.handle = handle - (256u64 << 32);
        world.apply(NetEvent::RegionHandshake(Arc::new(info)));
    }
}

pub fn update(
    camera: &mut Camera,
    settings: &mut Settings,
    world: &mut World,
    scene: &mut crate::scene::Scene,
    panels: &mut crate::ui::Panels,
    frame: u64,
    time: f32,
) -> bool {
    let Some(mode) = mode() else {
        return false;
    };
    let time = inspection_time_for_mode(Some(mode), time, frame);
    let mut changed = false;
    static CONFIGURED: AtomicBool = AtomicBool::new(false);
    let first = !CONFIGURED.swap(true, Ordering::Relaxed);
    let (configure, frame_camera) = fixture_control(mode, first, frame);
    if configure {
        changed = true;
        // Keep the explicit water fixture clear of restored demo floaters;
        // reassert its view after the loading camera has finished.
        panels.chat = false;
        panels.people = false;
        panels.perf = false;
        panels.minimap = false;
        panels.inventory = false;
        panels.appearance = false;
        if !crate::ao::water_demo::mode().is_some_and(|m| m.starts_with("slots")) {
            panels.ao = false;
        }
        settings.water_effects = fixture_effects(mode);
        if flicker_diagnostic(true, settings.water_effects.experimental_ocean).is_some() {
            settings.water_effects.shore_foam = false;
            settings.water_effects.contact_foam = false;
            settings.water_effects.crest_foam = false;
            settings.water_effects.vessel_foam = false;
        }
        coast_fixture(world, mode);
        if bank::enabled(mode) {
            bank::install(world, scene, bank::mesh(mode), mode.split(':').any(|p| p == "shadow-bank"));
        } else if bank::mirror_inland(mode).is_some() {
            bank::install_mirror_stakes(world);
        } else if mode.split(':').any(|part| part == "coastal-inlet") {
            if mode.split(':').any(|part| part == "cliff-contact") {
                bank::install_cliff_bank(world, scene);
            } else if mode.split(':').any(|part| part == "lap-corner") {
                bank::install_lap_corner(world, scene);
            } else if mode.split(':').any(|part| part == "rock-contact") {
                bank::install_ledge(world, scene);
            }
            if mode.split(':').any(|part| part == "blend-face") {
                bank::install_blend_face(world, scene);
            }
        }
        if let Some(objects) = scale::objects(mode)
            && let Some(handle) = world.main_region
        {
            world.apply(NetEvent::ObjectUpdates { handle, objects });
        }
        if let Some(object) = authored_bed_object(mode)
            && let Some(handle) = world.main_region
        {
            world.apply(NetEvent::ObjectUpdates {
                handle,
                objects: vec![object],
            });
        }
        if scale::enabled(mode) || bank::enabled(mode) {
            settings.water_reflections = 2;
            settings.ssr = true;
        } else if ocean_mode(mode) {
            settings.water_reflections = 0;
            settings.ssr = true;
        }
        if let Some(quality) = mode
            .split(':')
            .find_map(|part| part.strip_prefix("reflection-")?.parse::<u8>().ok())
        {
            settings.water_reflections = quality.min(4);
        }
    }
    if dock::enabled(mode) { dock::update(world, time, mode); }
    let boat_view = if wake::enabled(mode) {
        wake::update(world, time, mode).filter(|_| mode.split(':').any(|part| matches!(part, "bow-view" | "stern-view" | "side-view")))
    } else {
        None
    };
    if (frame_camera || boat_view.is_some()) && crate::ao::water_demo::mode().is_none() && camera.free().is_none() {
        let (eye, target) = if let Some(view) = boat_view {
            view
        } else if mode.split(':').any(|p| p == "agent-view") {
            let agent = world.agent.position;
            (agent + Vec3::new(-4.0, -6.0, 2.0), agent + Vec3::Z * 0.2)
        } else if let Some(view) = scale::camera(mode) {
            view
        } else if let Some(view) = ocean_camera(mode, frame) {
            view
        } else if let Some(view) = coupling_camera(mode) {
            view
        } else if mode.contains("deep-lights") {
            // Looking down at the deep floor of the `deep-lights` set, 48 m
            // under the water line, its lamp in the middle.
            (Vec3::new(32.0, 92.0, -21.0), Vec3::new(40.0, 100.0, -27.6))
        } else if mode.contains("glint") {
            // Looking down 56 degrees at the lagoon from 12 m above it,
            // toward `glint-<heading>` (degrees from east, 45 by default:
            // the sun of AURORA_DEMO_TOD=5), at the sun's glint on the ripples.
            let heading = mode
                .split(':')
                .find_map(|part| part.strip_prefix("glint-")?.parse::<f32>().ok())
                .unwrap_or(45.0)
                .to_radians();
            let target = Vec3::new(40.0, 112.0, 20.0);
            let back = glam::Vec2::new(heading.cos(), heading.sin()) * 8.1;
            (target - back.extend(-12.0), target)
        } else if mode.contains("caustics") {
            // Under the lagoon, down at its sunny bed 2 to 4 m deep.
            (Vec3::new(28.0, 110.0, 19.2), Vec3::new(37.0, 119.0, 15.8))
        } else if mode.contains("puddles") {
            // Down at the plaza's floor south of the arrival, 3 m away:
            // with AURORA_RAIN its puddles, with AURORA_SNOW_AFTER their ice.
            (Vec3::new(128.0, 118.0, 34.6), Vec3::new(132.0, 123.5, 32.0))
        } else if mode.contains("rain-sea") {
            // Across the lagoon from 2.5 m above it: with AURORA_RAIN, the
            // rain on open water.
            (Vec3::new(30.0, 104.0, 22.5), Vec3::new(50.0, 124.0, 19.5))
        } else if mode.contains("exclusion") {
            (Vec3::new(48.0, 111.0, 28.0), Vec3::new(48.0, 127.0, 19.0))
        } else if mode.contains("alpha-layers") || mode.contains("alpha-cross") {
            (Vec3::new(46.0, 117.0, 24.0), Vec3::new(56.0, 130.0, 19.5))
        } else if mode.contains("parts-") {
            let x = if mode.contains("parts-feet") { 62.0 } else { 52.0 };
            if mode.contains("parts-feet") {
                (Vec3::new(x - 1.5, 122.2, 21.2), Vec3::new(x, 124.0, 20.05))
            } else {
                (Vec3::new(x - 2.4, 120.2, 21.9), Vec3::new(x, 124.0, 20.1))
            }
        } else if mode.contains("optics-") {
            let angle = mode
                .split(':')
                .find_map(|part| part.strip_prefix("optics-")?.parse::<f32>().ok())
                .unwrap_or(45.0)
                .clamp(0.0, 89.0)
                .to_radians();
            let eye = Vec3::new(48.0, 120.0, if mode.contains("near-eye") { 19.985 } else { 18.9 });
            let horizontal = glam::Vec2::new(12.0, 10.0).normalize() * angle.cos();
            (eye, eye + horizontal.extend(angle.sin()))
        } else if mode.contains("waterline-split") {
            let xy = glam::Vec2::new(43.0, 118.0);
            let level = aurora_render::water_effects::surface_level(xy, time, settings.water_effects.render(), 20.0, 0.0);
            let eye = xy.extend(level + if mode.contains("under") { -0.01 } else { 0.01 });
            (eye, eye + Vec3::new(12.0, 10.0, 0.0))
        } else if mode.contains("waterline") {
            // Keep a camera above native water under a crest, or below native
            // water in a trough. The old flat-plane switch inverted both views.
            let crest = !mode.contains("trough");
            let mut xy = glam::Vec2::new(12.0, 118.0);
            let sample = |p: glam::Vec2| aurora_render::water_effects::surface_level(p, time, settings.water_effects.render(), 20.0, 0.0);
            for i in 1..96 {
                let candidate = glam::Vec2::new(12.0 + i as f32 * 0.4, 118.0);
                if (crest && sample(candidate) > sample(xy)) || (!crest && sample(candidate) < sample(xy)) {
                    xy = candidate;
                }
            }
            let eye = xy.extend(if crest { 20.05 } else { 19.95 });
            if frame == 900 {
                log::info!("waterline fixture: camera_z={}, macro_level={}, native_level=20", eye.z, sample(xy));
            }
            (eye, eye + Vec3::new(12.0, 10.0, -1.5))
        } else if mode.contains("window-grazing") {
            (Vec3::new(54.0, 128.0, 18.9), Vec3::new(66.0, 143.0, 22.0))
        } else if mode.contains("window") {
            (Vec3::new(55.0, 128.0, 18.9), Vec3::new(59.0, 130.2, 24.0))
        } else if mode.contains("surface") {
            (Vec3::new(45.0, 124.0, 21.5), Vec3::new(49.0, 128.0, 20.0))
        } else if mode.contains("underwater-deep") {
            (Vec3::new(25.0, 110.0, 15.4), Vec3::new(38.0, 124.0, 15.7))
        } else if mode.contains("underwater") {
            (Vec3::new(43.0, 118.0, 18.7), Vec3::new(58.0, 130.0, 18.5))
        } else if mode.split(':').any(|part| part == "foam") {
            (Vec3::new(61.0, 128.7, 22.1), Vec3::new(63.0, 130.0, 19.9))
        } else if mode.contains("avatar") {
            (Vec3::new(58.0, 120.0, 22.0), Vec3::new(60.0, 125.0, 19.7))
        } else if mode.contains("shore") {
            (Vec3::new(72.0, 133.0, 22.2), Vec3::new(48.0, 119.0, 19.4))
        } else if mode.contains("close") {
            (Vec3::new(48.0, 113.0, 21.6), Vec3::new(55.0, 128.0, 19.5))
        } else {
            (Vec3::new(39.0, 108.0, 25.0), Vec3::new(60.0, 131.0, 19.4))
        };
        if mode.split(':').any(|p| matches!(p, "record-view" | "coastal-inlet")) || bank::mirror_inland(mode).is_some() {
            camera.fov_y = crate::camera::DEFAULT_FOV;
        }
        camera.set_view(eye, target, &mut world.agent, &settings.camera);
        camera.position = eye;
        camera.target = target;
    }
    if mode.split(':').next() == Some("cycle") {
        let step = (frame / 60) % 13;
        let mut effects = cycle_effects(step);
        if coupling_mode(mode) {
            effects.caustics = false;
        }
        if effects != settings.water_effects {
            log::info!(
                "water demo cycle: step {step}, quality {}, flags {}",
                effects.quality,
                effects.render().flags()
            );
            settings.water_effects = effects;
            changed = true;
        }
    }
    // Even interactive edits cannot opt this unsupported comparison pass in.
    if coupling_mode(mode) && settings.water_effects.caustics {
        settings.water_effects.caustics = false;
        changed = true;
    }
    if scale::enabled(mode) || ocean_mode(mode) || !frame.is_multiple_of(6) {
        return changed;
    }
    if let Some(objects) = coupling_objects(mode) {
        if let Some(handle) = world.main_region {
            world.apply(NetEvent::ObjectUpdates { handle, objects });
        }
        return changed;
    }
    let mut objects = Vec::new();
    let box_shape = super::shape(
        aurora_prim::params::LL_PCODE_PATH_LINE,
        aurora_prim::params::LL_PCODE_PROFILE_SQUARE,
        100,
        0,
        0,
    );
    if mode.contains("exclusion") {
        // Matched floors remain visible through an invisible face above water
        // (left) and below water (right). Only the left surface must hide water.
        for (id, x, z, scale, color) in [
            (99520, 44.0, 18.5, Vec3::new(6.0, 7.0, 0.3), [0.9, 0.12, 0.04, 1.0]),
            (99521, 52.0, 18.5, Vec3::new(6.0, 7.0, 0.3), [0.04, 0.7, 0.2, 1.0]),
            (99522, 44.0, 20.6, Vec3::new(6.0, 7.0, 0.1), [1.0; 4]),
            (99523, 52.0, 19.2, Vec3::new(6.0, 7.0, 0.1), [1.0; 4]),
        ] {
            let mut te = super::te(color, 0, true, 0.0);
            if id >= 99522 {
                for face in &mut Arc::make_mut(&mut te).faces {
                    face.texture = if mode.contains("exclusion-control") {
                        aurora_prim::te::TRANSPARENT_TEXTURE
                    } else {
                        aurora_prim::te::WATER_EXCLUSION_TEXTURE
                    };
                }
            }
            objects.push(super::prim(
                id,
                Vec3::new(x, 127.0, z),
                Quat::IDENTITY,
                scale,
                box_shape,
                te,
                Default::default(),
                "",
            ));
        }
        if let Some(handle) = world.main_region {
            world.apply(NetEvent::ObjectUpdates { handle, objects });
        }
        return changed;
    }
    for (id, pos, scale, color) in [
        (
            99500,
            Vec3::new(48.0 + 10.0 * (time * 0.28).cos(), 130.0 + 10.0 * (time * 0.28).sin(), 20.0),
            Vec3::new(6.0, 2.0, 0.8),
            [0.65, 0.22, 0.12, 1.0],
        ),
        (
            99501,
            Vec3::new(62.0, 132.0, 19.5),
            Vec3::new(1.2, 1.2, 4.0),
            [0.5, 0.45, 0.35, 1.0],
        ),
        // Colored above-water crossbar makes transmission through the underside
        // distinguishable from sky-only or opaque-fog fallbacks.
        (
            99505,
            Vec3::new(62.0, 132.0, 24.0),
            Vec3::new(4.0, 1.0, 1.0),
            [0.9, 0.18, 0.04, 1.0],
        ),
        (
            99506,
            Vec3::new(64.0, 132.0, 22.0),
            Vec3::new(0.4, 0.4, 4.0),
            [0.08, 0.25, 0.8, 1.0],
        ),
    ] {
        if id == 99500
            && (crate::ao::water_demo::mode().is_some()
                || mode.contains("parts-")
                || mode.contains("waterline")
                || mode.contains("optics-")
                || mode.contains("alpha-layers")
                || mode.contains("alpha-cross"))
        {
            continue;
        }
        objects.push(super::prim(
            id,
            pos,
            Quat::from_rotation_z(time * 0.28 + std::f32::consts::FRAC_PI_2),
            scale,
            box_shape,
            super::te(color, 0, false, 0.0),
            Default::default(),
            "",
        ));
    }
    if mode.contains("deep-lights") {
        // A floor 48 m under the water line (region water at 20 m) with a
        // point light just above it and one at 30 m under: the lamps must
        // light it in their own colour, not as dim as the sunlight down
        // there (water_scene_lit).
        for (id, pos, scale, color, light) in [
            (
                99540,
                Vec3::new(40.0, 100.0, -28.2),
                Vec3::new(16.0, 16.0, 0.4),
                [0.8, 0.8, 0.78, 1.0],
                None,
            ),
            (
                99541,
                Vec3::new(36.0, 104.0, -26.0),
                Vec3::new(1.0, 1.0, 4.0),
                [0.55, 0.5, 0.45, 1.0],
                None,
            ),
            (
                99542,
                Vec3::new(41.0, 99.0, -27.4),
                Vec3::new(0.3, 0.3, 0.3),
                [1.0, 0.85, 0.6, 1.0],
                Some([1.0, 0.8, 0.55, 1.0]),
            ),
            (
                99543,
                Vec3::new(46.0, 104.0, -10.0),
                Vec3::new(4.0, 4.0, 0.3),
                [0.8, 0.8, 0.78, 1.0],
                None,
            ),
            (
                99544,
                Vec3::new(46.0, 104.0, -9.0),
                Vec3::new(0.3, 0.3, 0.3),
                [0.5, 0.8, 1.0, 1.0],
                Some([0.5, 0.8, 1.0, 1.0]),
            ),
        ] {
            objects.push(super::prim(
                id,
                pos,
                Quat::IDENTITY,
                scale,
                box_shape,
                super::te(color, 0, light.is_some(), 0.0),
                aurora_prim::ExtraParams {
                    light: light.map(|color| aurora_prim::LightParams {
                        color,
                        radius: 8.0,
                        cutoff: 0.0,
                        falloff: 0.75,
                    }),
                    ..Default::default()
                },
                "",
            ));
        }
    }
    if mode.contains("optics-") {
        for (id, x, z, color) in [
            (99510, 57.0, 22.5, [1.0, 0.02, 0.02, 1.0]),
            (99511, 60.0, 22.5, [0.02, 1.0, 0.02, 1.0]),
            (99512, 57.0, 25.5, [0.02, 0.02, 1.0, 1.0]),
            (99513, 60.0, 25.5, [1.0, 1.0, 0.02, 1.0]),
        ] {
            objects.push(super::prim(
                id,
                Vec3::new(x, 130.0, z),
                Quat::IDENTITY,
                Vec3::new(2.8, 0.25, 2.8),
                box_shape,
                super::te(color, 0, true, 0.0),
                Default::default(),
                "",
            ));
        }
    }
    if mode.contains("alpha") {
        // #1678: blended (semi-transparent) boxes under the water, across its
        // surface and above it. The one under it and the lower half of the
        // crossing one must be refracted and fogged by the water, not drawn
        // crisp over it; the upper half and the one above stay as they were.
        for (id, x, z, height, color) in [
            (99530, 52.0, 18.0, 2.0, [0.1, 0.9, 0.2, 0.6]),
            (99531, 55.0, 20.0, 4.0, [0.95, 0.85, 0.1, 0.6]),
            (99532, 58.0, 22.5, 1.5, [0.9, 0.1, 0.8, 0.6]),
        ] {
            objects.push(super::prim(
                id,
                Vec3::new(x, 127.0, z),
                Quat::IDENTITY,
                Vec3::new(1.5, 0.3, height),
                box_shape,
                super::te(color, 0, false, 0.0),
                Default::default(),
                "",
            ));
        }
    }
    if mode.contains("alpha-layers") {
        // Blended layers stacked under the water, as the animated surfaces
        // of a pond lying in region water: two wide sheets tilted opposite
        // ways, crossing along a line, and a small tile under both. Each
        // must show through the others on both sides of the crossing; none
        // may cut another along a straight edge.
        for (id, pos, tilt, scale, color) in [
            (
                99533,
                Vec3::new(56.0, 130.0, 19.55),
                0.05,
                Vec3::new(16.0, 12.0, 0.05),
                [0.2, 0.45, 1.0, 0.3],
            ),
            (
                99534,
                Vec3::new(56.0, 130.0, 19.5),
                -0.05,
                Vec3::new(16.0, 12.0, 0.05),
                [1.0, 0.85, 0.3, 0.45],
            ),
            (
                99535,
                Vec3::new(52.0, 128.0, 18.9),
                0.0,
                Vec3::new(2.0, 2.0, 0.05),
                [0.95, 0.1, 0.1, 0.7],
            ),
        ] {
            objects.push(super::prim(
                id,
                pos,
                Quat::from_rotation_y(tilt),
                scale,
                box_shape,
                super::te(color, 0, false, 0.0),
                Default::default(),
                "",
            ));
        }
    }
    if mode.contains("alpha-cross") {
        // A faint blended sheet crossing the water plane, as the animated
        // surface of a pond lying in region water: one half just under the
        // water, the other just above it. The water must keep its fog and
        // its reflection on both sides of the crossing line; the half under
        // the water must not show the bed clear, as through a hole.
        objects.push(super::prim(
            99536,
            Vec3::new(56.0, 130.0, 20.0),
            Quat::from_rotation_y(0.05),
            Vec3::new(16.0, 12.0, 0.02),
            box_shape,
            super::te([0.9, 0.95, 1.0, 0.15], 0, false, 0.0),
            Default::default(),
            "",
        ));
    }
    for (id, pos) in [
        // Shin-deep wading: feet cross the surface during the fixture's gait.
        (
            99502,
            Vec3::new(
                60.0 + 2.0 * (time * if mode.contains("run") { 2.2 } else { 0.8 }).sin(),
                125.0,
                20.55,
            ),
        ),
        (99503, Vec3::new(49.0 + 4.0 * (time * 0.5).sin(), 128.0, 18.2)),
        (99504, Vec3::new(49.0 + 4.0 * (time * 0.5).sin(), 129.0, 20.05)),
    ] {
        if mode.contains("parts-") && id != 99502 {
            continue;
        }
        let pos = if mode.contains("parts-head") {
            Vec3::new(52.0, 124.0, 19.15 + 0.25 * (time * 2.5).sin())
        } else if mode.contains("parts-hands") {
            Vec3::new(52.0, 124.0, 19.8)
        } else if mode.contains("parts-feet") {
            Vec3::new(62.0, 124.0, 20.55)
        } else {
            pos
        };
        let mut avatar = super::action_avatar(false);
        avatar.local_id = id;
        avatar.full_id = Uuid::from_u128(id as u128);
        avatar.position = pos;
        if mode.contains("parts-")
            && let Some(te) = avatar.texture_entry.as_mut()
            && let Some(skirt) = Arc::make_mut(te).faces.get_mut(19)
        {
            skirt.texture = crate::scene::avatar::IMG_INVISIBLE;
        }
        if id == 99504 {
            avatar.rotation = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        }
        avatar.name_values = "FirstName STRING RW SV Water\nLastName STRING RW SV Demo".into();
        objects.push(avatar);
    }
    if let Some(handle) = world.main_region {
        world.apply(NetEvent::ObjectUpdates { handle, objects });
        static ANIMATED: AtomicBool = AtomicBool::new(false);
        if !ANIMATED.swap(true, Ordering::Relaxed) {
            for id in [99502u128, 99503, 99504] {
                world.apply(NetEvent::AvatarAnimations {
                    sources: Vec::new(),
                    avatar: Uuid::from_u128(id),
                    anims: vec![(CONTACT_ANIM, 1)],
                });
            }
        }
    }
    changed
}

/// Local fixture: moving limbs exercise contact emission even without downloaded animations.
pub fn animation() -> aurora_assets::Animation {
    use aurora_assets::anim::{JointMotion, RotKey};
    let mut animation = super::idle_animation();
    let running = mode().is_some_and(|m| m.contains("run")) || crate::ao::water_demo::mode() == Some("wade-run");
    animation.base_priority = 4;
    animation.duration = if running { 0.8 } else { 1.2 };
    animation.loop_in = 0.0;
    animation.loop_out = animation.duration;
    animation.looping = true;
    animation.joints.clear();
    if mode().is_some_and(|m| m.contains("parts-hands")) {
        for (name, sign, elbow) in [
            ("mShoulderLeft", -1.0, false),
            ("mShoulderRight", 1.0, false),
            ("mElbowLeft", -1.0, true),
            ("mElbowRight", 1.0, true),
        ] {
            let rot_keys = (0..=8)
                .map(|i| {
                    let phase = i as f32 * std::f32::consts::TAU / 8.0;
                    let rotation = if elbow {
                        Quat::from_rotation_z(sign * (0.2 + phase.sin() * 0.55))
                    } else {
                        Quat::from_rotation_x(sign * (1.15 + phase.cos() * 0.28))
                    };
                    RotKey {
                        time: i as f32 * 0.15,
                        rotation,
                    }
                })
                .collect();
            animation.joints.push(JointMotion {
                joint_name: name.into(),
                rot_keys,
                pos_keys: Vec::new(),
                priority: 4,
            });
        }
        return animation;
    }
    if mode().is_some_and(|m| m.contains("parts-head")) {
        return animation;
    }
    for (name, phase, kind) in [
        ("mHipLeft", 0.0, 0),
        ("mHipRight", std::f32::consts::PI, 0),
        ("mKneeLeft", 0.0, 1),
        ("mKneeRight", std::f32::consts::PI, 1),
        ("mShoulderLeft", 0.0, 2),
        ("mShoulderRight", std::f32::consts::PI, 3),
    ] {
        let rot_keys = (0..=4)
            .map(|i| {
                let wave = (i as f32 * std::f32::consts::FRAC_PI_2 + phase).sin();
                let rotation = match kind {
                    0 => Quat::from_rotation_y(wave * if running { 0.65 } else { 0.45 }),
                    1 => Quat::from_rotation_y(wave.max(0.0) * 0.8),
                    2 => Quat::from_rotation_x(-1.2) * Quat::from_rotation_y(wave * 0.25),
                    _ => Quat::from_rotation_x(1.2) * Quat::from_rotation_y(wave * 0.25),
                };
                RotKey {
                    time: i as f32 * animation.duration / 4.0,
                    rotation,
                }
            })
            .collect();
        animation.joints.push(JointMotion {
            joint_name: name.into(),
            priority: 4,
            rot_keys,
            pos_keys: Vec::new(),
        });
    }
    animation
}

#[cfg(test)]
mod camera_tests {
    use super::{cycle_effects, fixture_control, fixture_effects, frozen_mode};

    #[test]
    fn dock_and_exposed_cliff_use_live_fft_contact_paths() {
        let dock = "medium:ocean:fft:dock-contact";
        let live = fixture_effects(dock);
        assert!(live.experimental_ocean && live.waves && live.interactions && live.splashes && live.bubbles);
        let clear = fixture_effects(&format!("{dock}:no-foam"));
        assert!(clear.interactions && !clear.shore_foam && !clear.contact_foam && !clear.crest_foam && !clear.vessel_foam);
        let control = fixture_effects(&format!("{dock}:no-wake"));
        assert!(control.waves && !control.interactions && !control.splashes && !control.bubbles);
        let cliff = "medium:ocean:fft:coastal-inlet:shoreward:cliff-contact";
        assert!(fixture_effects(cliff).splashes && !fixture_effects(&format!("{cliff}:still")).splashes);
    }


    #[test]
    fn interactive_bank_uses_elapsed_seconds_and_preserves_capture_time() {
        let live = "medium:ocean:float-bank:realtime:interactive";
        for frame in [30, 60, 240] {
            assert_eq!(super::inspection_time_for_mode(Some(live), 1.0, frame), 1.0);
        }
        let capture = "medium:ocean:mesh-bank";
        assert_eq!(super::inspection_time_for_mode(Some(capture), 999.0, 120), 2.0);
        assert_eq!(
            super::inspection_time_for_mode(Some("medium:ocean:float-bank:realtime:still"), 30.0, 120),
            8.0
        );
    }

    #[test]
    fn water_scale_demo_uses_frame_time_and_respects_still() {
        for frame in [0, 60, 720, 900] {
            let expected = frame as f32 / 60.0;
            for wall_time in [0.0, 2.0, 1000.0] {
                assert_eq!(
                    super::inspection_time_for_mode(Some("medium:fft:scale"), wall_time, frame),
                    expected
                );
                assert_eq!(
                    super::inspection_time_for_mode(Some("medium:fft:scale:still"), wall_time, frame),
                    8.0
                );
            }
        }
    }

    #[test]
    fn water_coast_demo_authored_floor_is_explicit_and_far_centered() {
        assert!(super::authored_bed_object("medium:ocean:coast:fft").is_none());
        let bed = super::authored_bed_object("medium:ocean:coast:fft:bed-prim").unwrap();
        assert_eq!(bed.scale, glam::Vec3::new(1024.0, 1024.0, 1.0));
        assert!(bed.position.x < -400.0);
        assert_eq!(bed.position.x + bed.scale.x * 0.5, 32.0);
        assert_eq!(bed.position.z + bed.scale.z * 0.5, 18.0);
    }

    #[test]
    fn water_coast_demo_shoreline_fixture_is_explicit_and_crosses_waterline() {
        let library = std::sync::Arc::new(crate::scene::avatar::AvatarLibrary::load());
        let mut world = crate::world::World::new(library);
        for event in crate::demo::events() {
            world.apply(event);
        }
        let handle = world.main_region.expect("offline main region");
        let before = world.regions[&handle].heightmap.heights.clone();
        super::coast_fixture(&mut world, "medium:ocean:coast:fft:interactive");
        assert_eq!(world.regions[&handle].heightmap.heights, before);
        let water = world.regions[&handle].info.as_ref().unwrap().water_height;
        super::coast_fixture(&mut world, "medium:ocean:coast:coast-shoreline-fixture:fft");
        let hm = &world.regions[&handle].heightmap;
        assert_eq!(hm.height(0, 0), water - 0.5);
        assert_eq!(hm.height(0, 64), water);
        assert_eq!(hm.height(0, 128), water + 0.5);
        assert!((hm.height(0, 0) - hm.height(1, 0) - 0.6).abs() < 1e-5);
        assert_eq!(
            super::ocean_camera("medium:ocean:coast:coast-shoreline-fixture:fft", 780),
            super::ocean_camera("medium:ocean:coast-off:coast-shoreline-fixture:fft", 780)
        );
    }

    #[test]
    fn traveling_lap_demo_matches_the_metric_bank_and_camera_with_foam_off() {
        let library = std::sync::Arc::new(crate::scene::avatar::AvatarLibrary::load());
        let mut world = crate::world::World::new(library);
        for event in crate::demo::events() {
            world.apply(event);
        }
        let region = world.main_region.expect("offline main region");
        let level = world.regions[&region].info.as_ref().unwrap().water_height;
        let mode = "medium:ocean:coast:fft:coastal-inlet:lap-corner:shoreward:shore-foam:crest-foam:macro-1:micro-0.65";
        super::coast_fixture(&mut world, mode);
        let heights = &world.regions[&region].heightmap;
        for y in [174, 180, 186] {
            for x in [124, 128, 132] {
                assert_eq!(heights.height(x, y), level + (x - 128) as f32 / 16.);
            }
        }
        let clear = format!("{mode}:no-foam");
        let overhead = format!("{clear}:lap-overhead");
        let camera = super::ocean_camera(mode, 780).unwrap();
        assert_eq!(camera, super::ocean_camera(&clear, 780).unwrap());
        let second = super::ocean_camera(&overhead, 780).unwrap();
        assert_eq!(camera.1, second.1);
        assert!(second.0.z > camera.0.z);
        assert!(fixture_effects(mode).shore_foam && !fixture_effects(&clear).shore_foam);
        assert_eq!(fixture_effects(&clear).macro_amplitude, 1.);
    }

    #[test]
    fn water_coast_demo_mirrors_only_the_native_beach() {
        let library = std::sync::Arc::new(crate::scene::avatar::AvatarLibrary::load());
        let mut world = crate::world::World::new(library);
        for event in crate::demo::events() {
            world.apply(event);
        }
        let handle = world.main_region.expect("offline main region");
        let water = world.regions[&handle].info.as_ref().unwrap().water_height;
        let east = "medium:ocean:fft:bank-land-east:shoreward:shore-foam:no-wet-ground:macro-2:micro-0:interactive";
        let west = east.replace("land-east", "land-west");
        for (mode, sign) in [(east, 1.), (west.as_str(), -1.)] {
            super::coast_fixture(&mut world, mode);
            let hm = &world.regions[&handle].heightmap;
            for y in [140, 180, 210] {
                for x in [96, 124, 128, 132, 160] {
                    assert_eq!(hm.height(x, y), water + sign * (x - 128) as f32 / 32.);
                }
            }
            assert_eq!(super::ocean_camera(mode, 780), Some(super::bank::mirror_camera()));
            assert_eq!(super::inspection_time_for_mode(Some(mode), 300.0, 780), 13.);
            let fx = fixture_effects(mode);
            assert!(fx.shoreward_waves && fx.shore_foam && fx.waves && fx.experimental_ocean);
            assert!(!fx.wet_ground && !fx.crest_foam && !fx.contact_foam && !fx.vessel_foam);
        }
    }

    #[test]
    fn water_coast_demo_preserves_normal_terrain_and_avatar() {
        let library = std::sync::Arc::new(crate::scene::avatar::AvatarLibrary::load());
        let mut world = crate::world::World::new(library);
        for event in crate::demo::events() {
            world.apply(event);
        }
        let handle = world.main_region.expect("offline main region");
        let heights = world.regions[&handle].heightmap.heights.clone();
        let received = world.regions[&handle].heightmap.patch_received.clone();
        let revision = world.regions[&handle].terrain_revision;
        let agent = world.agent.position;
        let regions = world.regions.len();
        for mode in [
            "medium:ocean:coast:fft:interactive",
            "medium:ocean:coast:fft:crest-foam:interactive",
            "medium:ocean:coast-off:fft",
            "medium:ocean:coast:coast-neighbor",
        ] {
            super::coast_fixture(&mut world, mode);
            assert_eq!(world.regions[&handle].heightmap.heights, heights);
            assert_eq!(world.regions[&handle].heightmap.patch_received, received);
            assert_eq!(world.regions[&handle].terrain_revision, revision);
            assert_eq!(world.agent.position, agent);
            assert_eq!(world.regions.len(), regions);
            assert_eq!(super::ocean_camera(mode, 780), super::ocean_camera("medium:ocean:fft", 780));
        }
        assert!(fixture_effects("medium:ocean:coast:fft").extend_ocean_terrain);
        assert!(!fixture_effects("medium:ocean:coast-off:fft").extend_ocean_terrain);
        super::coast_fixture(&mut world, "medium:ocean:coast:coast-fixture:fft");
        assert_ne!(world.regions[&handle].heightmap.heights, heights);
        assert_eq!(
            world.agent.position, agent,
            "synthetic diagnostics do not alter simulator-owned movement"
        );
        assert_ne!(
            super::ocean_camera("medium:ocean:coast:coast-fixture:fft", 780),
            super::ocean_camera("medium:ocean:fft", 780)
        );
    }

    #[test]
    fn water_ocean_fixture_is_matched_and_preserves_interactive_camera() {
        let baseline = fixture_effects("medium:ocean");
        let mut fft = fixture_effects("medium:ocean:fft");
        assert!(fft.experimental_ocean);
        fft.experimental_ocean = false;
        assert_eq!(baseline, fft);
        assert!(!baseline.interactions && !baseline.caustics && !baseline.crest_foam);
        assert!(!baseline.contact_foam && !baseline.shore_foam && !baseline.splashes && !baseline.bubbles);
        assert_eq!(super::inspection_time_for_mode(Some("medium:ocean:fft"), 999.0, 900), 15.0);
        let start = super::ocean_camera("medium:ocean", 780).unwrap();
        let end = super::ocean_camera("medium:ocean:fft", 1380).unwrap();
        assert!(start.0.distance(end.0) > 20.0);
        assert!(end.0.z > 23.0);
        assert_eq!(super::ocean_camera("medium:ocean:fft", 780), Some(start));
        assert!(super::ocean_camera("medium:shore", 900).is_none());
        assert_eq!(fixture_control("medium:ocean:fft:interactive", false, 720), (false, false));
    }

    #[test]
    fn water_boat_wake_fixture_compares_only_wakes_at_a_shared_camera_and_time() {
        let capture = "medium:ocean:fft:boat-wake:macro-2:reflection-2:no-foam:no-wet-ground:interactive";
        let live = format!("{capture}:realtime");
        let off = format!("{live}:no-wake");
        let mut on = fixture_effects(&live);
        let baseline = fixture_effects(&off);
        assert!(on.enabled && on.waves && on.experimental_ocean && on.interactions);
        assert_eq!(on.macro_amplitude, 2.0);
        assert!(!on.shore_foam && !on.contact_foam && !on.crest_foam && !on.vessel_foam && !on.wet_ground);
        assert!(!on.caustics && !on.splashes && !on.bubbles);
        assert_eq!(
            on.render().flags() ^ baseline.render().flags(),
            aurora_render::water_effects::VESSEL_INTERACTIONS
        );
        on.interactions = false;
        assert_eq!(on, baseline);
        let view = Some(super::wake::camera());
        assert_ne!(super::ocean_camera("medium:ocean:fft", 0), view);
        for frame in [0, 345, 600, 840, 1290] {
            for mode in [&live, &off] {
                assert_eq!(super::ocean_camera(mode, frame), view);
                assert_eq!(super::inspection_time_for_mode(Some(mode), 17.25, frame), 17.25);
                assert_eq!(fixture_control(mode, frame == 0, frame), (frame == 0, frame == 0));
            }
            assert_eq!(super::ocean_camera(capture, frame), view);
            assert_eq!(super::inspection_time_for_mode(Some(capture), 17.25, frame), frame as f32 / 60.0);
        }
    }

    #[test]
    fn water_boat_foam_fixture_compares_only_the_stern_foam() {
        let mode = "medium:ocean:fft:boat-wake:stern-view:wake-foam:macro-2:reflection-2:no-wet-ground:interactive:realtime";
        let mut on = fixture_effects(mode);
        let off = fixture_effects(&format!("{mode}:no-wake-foam"));
        assert!(on.vessel_foam && on.interactions);
        assert!(!on.shore_foam && !on.contact_foam && !on.crest_foam && !on.splashes && !on.bubbles);
        assert_eq!(
            on.render().flags() ^ off.render().flags(),
            aurora_render::water_effects::VESSEL_FOAM
        );
        on.vessel_foam = false;
        assert_eq!(on, off);
        assert_eq!(fixture_effects(&format!("{mode}:no-foam")), off);
        assert_eq!(fixture_effects(&mode.replace(":wake-foam", "")), off);
        assert_eq!(
            fixture_effects(&format!("{mode}:no-wake")).render().flags() & aurora_render::water_effects::VESSEL_FOAM,
            0
        );
    }

    #[test]
    fn water_fft_shore_foam_fixture_is_explicit_and_animated() {
        let mode = "medium:ocean:fft:surf-beach:shore-foam:interactive";
        let enabled = fixture_effects(mode);
        assert!(enabled.shore_foam && enabled.experimental_ocean && enabled.waves);
        assert!(!enabled.crest_foam && !enabled.contact_foam);
        for off in [
            "medium:ocean:fft:surf-beach",
            "medium:ocean:shore-foam",
            "medium:ocean:fft:shore-foam:no-foam",
            "medium:ocean:fft:shore-foam:no-shore-foam",
        ] {
            assert!(!fixture_effects(off).shore_foam, "{off}");
        }
        let off = format!("{mode}:no-shore-foam");
        assert_eq!(super::ocean_camera(mode, 0), super::ocean_camera(&off, 780));
        assert!(!frozen_mode(mode));
        assert_ne!(
            super::inspection_time_for_mode(Some(mode), 0., 60),
            super::inspection_time_for_mode(Some(mode), 0., 120)
        );
    }

    #[test]
    fn water_ocean_crest_foam_fixture_is_explicit_and_preserves_baseline() {
        let baseline = fixture_effects("medium:ocean:coast:fft:interactive");
        let mode = "medium:ocean:coast:fft:crest-foam:interactive";
        let mut foam = fixture_effects(mode);
        assert!(foam.crest_foam && foam.experimental_ocean && foam.extend_ocean_terrain);
        assert!(!foam.shore_foam && !foam.contact_foam && !foam.interactions);
        assert!(!foam.caustics && !foam.splashes && !foam.bubbles);
        foam.crest_foam = false;
        assert_eq!(baseline, foam);
        for disabled in [
            "medium:ocean:fft",
            "medium:ocean:crest-foam",
            "medium:ocean:fft:crest-foam:no-foam",
            "medium:ocean:fft:no-crest-foam:crest-foam",
            "medium:ocean:fft:not-crest-foam",
        ] {
            assert!(!fixture_effects(disabled).crest_foam, "{disabled}");
        }
        assert_eq!(fixture_control(mode, false, 720), (false, false));
        for frame in [0, 780, 1080, 1380] {
            assert_eq!(super::ocean_camera(mode, frame), super::ocean_camera("medium:ocean:fft", frame));
            assert_eq!(super::inspection_time_for_mode(Some(mode), 999.0, frame), frame as f32 / 60.0);
            assert_eq!(
                super::inspection_time_for_mode(Some("medium:ocean:fft:crest-foam:still"), 999.0, frame),
                8.0
            );
        }
        assert!(fixture_effects("medium:shore").crest_foam);
        assert!(!fixture_effects("medium:shore:no-crest-foam").crest_foam);
    }

    #[test]
    fn water_lod_camera_retraces_dolly_and_fixed_eye_yaw() {
        let dolly = "medium:ocean:coast:fft:still:no-foam:lod-dolly";
        let yaw = "medium:ocean:coast:fft:still:no-foam:lod-yaw";
        let (far, patch) = super::ocean_camera(dolly, 0).unwrap();
        let (near, _) = super::ocean_camera(dolly, 80).unwrap();
        let (pivot, left) = super::ocean_camera(yaw, 0).unwrap();
        let (_, right) = super::ocean_camera(yaw, 80).unwrap();
        assert_eq!((far.x - patch.x, near.x - patch.x), (704., 112.));
        assert_eq!(pivot.x - patch.x, 480.);
        assert!((left.y - pivot.y) * (right.y - pivot.y) < 0.);
        for frame in 0..=80 {
            let (eye, target) = super::ocean_camera(dolly, frame).unwrap();
            assert_eq!(target, patch);
            let delta = eye - target;
            assert_eq!(delta.y, 0.);
            assert!((delta.x / 16. - delta.z).abs() < 1e-5);
            let (eye, target) = super::ocean_camera(yaw, frame).unwrap();
            assert_eq!(eye, pivot);
            assert!((target.z - patch.z).abs() < 1e-4);
            assert!(((target - eye).length() - (patch - pivot).length()).abs() < 1e-4);
            for mode in [dolly, yaw] {
                let sample = super::ocean_camera(mode, frame);
                assert_eq!(sample, super::ocean_camera(mode, 160 - frame));
                assert_eq!(sample, super::ocean_camera(mode, frame + 160));
                assert_eq!(super::inspection_time_for_mode(Some(mode), 100., frame), 8.);
            }
        }
    }

    #[test]
    fn water_ocean_continuity_camera_crosses_region_and_patch_edges() {
        let mode = "medium:ocean:continuity:fft";
        let (start, _) = super::ocean_camera(mode, 780).unwrap();
        let (end, _) = super::ocean_camera(mode, 1380).unwrap();
        assert!(start.x > 0.0 && end.x < -160.0);
        assert!(start.z >= 24.0 && end.z >= 42.0);
        for frame in [780, 900, 1080, 1200, 1380] {
            let camera = super::ocean_camera(mode, frame).unwrap();
            assert!(camera.0.is_finite() && camera.1.is_finite());
            assert_eq!(Some(camera), super::ocean_camera("medium:ocean:continuity", frame));
        }
        assert_eq!(
            fixture_control("medium:ocean:continuity:fft:interactive", false, 720),
            (false, false)
        );
    }

    #[test]
    fn water_coupling_frame_clock_and_frozen_precedence() {
        for frame in [0, 1, 60, 720, 1200] {
            let expected = frame as f32 / 60.0;
            for wall_time in [0.0, 23.5, 999.0] {
                assert_eq!(super::inspection_time_for_mode(Some("medium:coupling"), wall_time, frame), expected);
            }
            for mode in ["medium:coupling:still", "medium:optics-45:coupling"] {
                assert!(frozen_mode(mode));
                assert_eq!(super::inspection_time_for_mode(Some(mode), 999.0, frame), 8.0);
                assert!(!fixture_effects(mode).interactions);
            }
        }
        assert!(!frozen_mode("medium:coupling"));
        assert!(fixture_effects("medium:coupling").interactions);
        for mode in [
            None,
            Some("medium:shore"),
            Some("medium:not-coupling"),
            Some("medium:coupling-contact"),
        ] {
            assert_eq!(super::inspection_time_for_mode(mode, 23.5, 720), 23.5);
        }
    }

    #[test]
    fn water_coupling_camera_and_static_fixture_are_isolated() {
        for mode in ["medium:coupling", "high:coupling:exclusion:parts-feet:alpha:underwater"] {
            assert_eq!(
                super::coupling_camera(mode),
                Some((glam::Vec3::new(27.0, 125.0, 22.2), glam::Vec3::new(32.0, 132.0, 19.8)))
            );
            let objects = super::coupling_objects(mode).expect("coupling fixture");
            assert_eq!(objects.len(), 1);
            let pillar = &objects[0];
            assert_eq!(pillar.local_id, 99501);
            assert_eq!(pillar.position, glam::Vec3::new(32.0, 132.0, 19.5));
            assert_eq!(pillar.scale, glam::Vec3::new(1.2, 1.2, 4.0));
            assert_eq!(pillar.rotation, glam::Quat::IDENTITY);
        }
        for mode in ["medium:shore", "medium:not-coupling", "medium:coupling-contact"] {
            assert!(super::coupling_camera(mode).is_none());
            assert!(super::coupling_objects(mode).is_none());
        }
        assert_eq!(fixture_control("medium:coupling", false, 720), (true, true));
        assert_eq!(fixture_control("medium:coupling:interactive", false, 720), (false, false));
    }

    #[test]
    fn water_coupling_caustics_policy_preserves_other_modes() {
        for mode in [
            "medium:coupling",
            "off:coupling",
            "ultra:coupling:no-caustics",
            "medium:coupling:still",
        ] {
            assert!(!fixture_effects(mode).caustics);
        }
        assert!(fixture_effects("medium:shore").caustics);
        assert!(!fixture_effects("medium:shore:no-caustics").caustics);
        assert!(!fixture_effects("medium:parts-feet").caustics);
    }

    #[test]
    fn water_still_probe_freezes_phases_without_feedback() {
        assert!(frozen_mode("medium:shore:still:macro-0:reflection-4"));
        assert!(frozen_mode("medium:optics-45"));
        assert!(!frozen_mode("medium:shore:interactive"));
        assert!(!fixture_effects("medium:shore:still").interactions);
        assert_eq!(fixture_effects("medium:shore:still:macro-0").macro_amplitude, 0.0);
    }

    #[test]
    fn water_visual_fixture_switches_isolate_displacement_and_foam() {
        let wake = fixture_effects("medium:avatar:run:no-foam:no-spray:no-bubbles");
        assert!(wake.enabled && wake.interactions && wake.waves);
        assert!(!wake.shore_foam && !wake.contact_foam && !wake.crest_foam);
        assert!(!wake.splashes && !wake.bubbles);
        let foam = fixture_effects("high:close:no-wake");
        assert!(foam.enabled && foam.contact_foam && !foam.interactions);
        assert_eq!(foam.quality, 2);
        assert!(!fixture_effects("off:shore").enabled);
        assert_eq!(fixture_effects("ultra:shore").render().flags(), 2047);
        let micro = fixture_effects("medium:shore:macro-0:micro-2:no-foam");
        assert_eq!(micro.macro_amplitude, 0.0);
        assert_eq!(micro.micro_amplitude, 2.0);
        assert!(micro.waves);
        assert_eq!(fixture_effects("medium:micro-NaN").micro_amplitude, 1.0);
        assert_eq!(fixture_effects("medium:macro-9").macro_amplitude, 2.0);
    }

    #[test]
    fn water_visual_cycle_enables_each_effect_except_its_selected_exclusion() {
        assert_eq!(cycle_effects(0).render().flags(), 0);
        let excluded = [1u32, 256, 512, 2, 4, 8, 16, 32, 64, 128, 1024];
        for (i, bit) in excluded.into_iter().enumerate() {
            assert_eq!(cycle_effects(i as u64 + 1).render().flags(), 2047 & !bit);
        }
        assert_eq!(cycle_effects(12).render().flags(), 2047);
    }

    #[test]
    fn water_interactive_demo_releases_camera_and_settings_after_initial_framing() {
        for mode in [
            "medium:shore:interactive",
            "medium:underwater:interactive",
            "medium:avatar:run:interactive",
        ] {
            assert_eq!(fixture_control(mode, true, 600), (true, true));
            for frame in [601, 719, 720, 721, 780, 1000] {
                assert_eq!(fixture_control(mode, false, frame), (false, false), "{mode} frame {frame}");
            }
        }
    }

    #[test]
    fn water_capture_demo_keeps_fixed_camera_and_late_configuration() {
        assert_eq!(fixture_control("medium:shore", true, 600), (true, true));
        assert_eq!(fixture_control("medium:shore", false, 601), (false, true));
        assert_eq!(fixture_control("medium:shore", false, 720), (true, true));
        assert_eq!(fixture_control("medium:shore", false, 780), (false, true));
    }
}

#[cfg(test)]
mod flicker_tests {
    use super::*;
    #[test]
    fn water_flicker_parse_requires_actual_offline_fft() {
        for request in [Some("baseline"), Some("no-glint"), Some("no-ssr")] {
            assert!(parse_flicker(request, true, true).is_some());
            assert!(parse_flicker(request, false, true).is_none());
            assert!(parse_flicker(request, true, false).is_none());
        }
        for request in [None, Some(""), Some("invalid"), Some("NO-SSR")] {
            assert!(parse_flicker(request, true, true).is_none());
        }
        let scenario = "medium:ocean:coast:fft:interactive:still:no-foam";
        let effects = fixture_effects(scenario);
        assert!(effects.enabled && effects.experimental_ocean && effects.extend_ocean_terrain);
        assert!(!effects.shore_foam && !effects.contact_foam && !effects.crest_foam);
        assert_eq!(inspection_time_for_mode(Some(scenario), 1000.0, 900), 8.0);
        assert!(!synthetic_coast_mode(scenario));
    }
    #[test]
    fn water_flicker_frame_source_gate_clock_contract() {
        let app = include_str!("app.rs");
        assert!(app.contains("flicker_diagnostic(self.demo, session_water.experimental_ocean)"));
        assert!(app.contains("let water_time = if water_flicker.is_some() {\n            8.0"));
        assert!(app.contains("time: water_time,"));
        assert!(app.contains("water_flicker_diagnostic: water_flicker.unwrap_or_default()"));
        assert!(app.contains("inspection_frozen() || water_flicker.is_some()"));
    }
}

/// Resolve against actual offline state; an environment variable never authorizes grid telemetry.
pub fn visibility_probe(offline: bool, fft: bool) -> bool {
    static REQUEST: OnceLock<bool> = OnceLock::new();
    visibility_probe_allowed(
        *REQUEST.get_or_init(|| std::env::var("AURORA_DEMO_WATER_VISIBILITY_PROBE").as_deref() == Ok("1")),
        offline,
        fft,
    )
}
fn visibility_probe_allowed(request: bool, offline: bool, fft: bool) -> bool {
    request && offline && fft
}
#[test]
fn water_visibility_probe_requires_actual_offline_fft() {
    for request in [false, true] {
        for offline in [false, true] {
            for fft in [false, true] {
                assert_eq!(visibility_probe_allowed(request, offline, fft), request && offline && fft);
            }
        }
    }
}

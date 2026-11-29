//! Exercise the Rust capture/dispatch path, including a change while a cube is in flight.
use super::{FrameU, diffuse_sky_key};
use crate::probe_skylight::{LiveSkylight, SkyKey};
use crate::probes::{
    Probes,
    tests::{clear_faces, device, read},
};
use bytemuck::Zeroable;
use std::time::{Duration, Instant};

fn sky(level: f32) -> SkyKey {
    let mut f = FrameU::zeroed();
    f.sky_light = [0.0, 0.8, 0.6, 1.0];
    f.sky_sunlight = [level, level, level, 0.27];
    f.sky_blue_horizon = [0.49, 0.50, 0.64, 0.19];
    f.sky_blue_density = [0.24, 0.45, 0.76, 0.7];
    f.sky_ambient = [0.3, 0.4, 0.5, 0.00018];
    f.sky_glow = [5.0, 0.001, -0.48, 1605.0];
    f.sky_cloud_pd2[3] = 1.0;
    f.sky_misc = [0.96, 15000.0, 0.5, 250.0];
    f.sky_optics[3] = 1.0;
    diffuse_sky_key(&f, true)
}

#[test]
#[ignore = "requires a GPU adapter"]
fn live_skylight_updates_resident_cubes_and_restores_the_native_atlas() {
    let _lock = crate::test_gpu::lock();
    let Some((device, queue)) = device() else { return };
    let probes = Probes::new(&device, 3);
    let mut live = LiveSkylight::new(&device, &probes);
    let mut second = Probes::new(&device, 3);
    assert!(second.share_cubes(&probes));
    let start = Instant::now();
    let tick = |live: &mut LiveSkylight, level, face_zero, millis| {
        let mut encoder = device.create_command_encoder(&Default::default());
        live.begin(
            &queue,
            &mut encoder,
            sky(level),
            face_zero,
            true,
            start + Duration::from_millis(millis),
            &[],
        );
        queue.submit([encoder.finish()]);
    };
    let capture = |live: Option<&mut LiveSkylight>, slot, open: bool, local: f64| {
        let mut encoder = device.create_command_encoder(&Default::default());
        let blocker = wgpu::Color {
            r: 0.25,
            g: 0.125,
            b: 0.375,
            a: if open { 0.0 } else { 1.0 },
        };
        let rgb = wgpu::Color {
            r: local,
            g: local,
            b: local,
            a: 1.0,
        };
        clear_faces(&mut encoder, [blocker; 6], |face| probes.capture_target(face));
        clear_faces(&mut encoder, [rgb; 6], |face| probes.irr_capture_target(face));
        probes.filter(&mut encoder, slot, true, true);
        if let Some(live) = live {
            live.publish(&queue, &mut encoder, slot, true);
        }
        queue.submit([encoder.finish()]);
    };
    let face = |p: &Probes, slot: u32| read(&device, &queue, p.irradiance_view.texture(), 0, slot * 6 + 4);
    // Existing resident from before Enhanced was enabled. The capture
    // bindings must see this cube before its first Enhanced recapture.
    capture(None, 2, false, 0.625);
    let native = |live: &LiveSkylight, slot: u32| read(&device, &queue, live.capture_irradiance.texture(), 0, slot * 6 + 4);
    tick(&mut live, 0.0, true, 0);
    assert!(native(&live, 2).iter().all(|pixel| pixel[0] == 0.625));
    capture(Some(&mut live), 0, true, 0.125);
    tick(&mut live, 0.0, true, 16);
    capture(Some(&mut live), 1, false, 0.375);
    let outdoor = face(&probes, 0);
    let indoor = face(&probes, 1);

    // Stage a third capture at full daylight. Existing slots immediately
    // move to this sky, though neither six-face capture is submitted again.
    tick(&mut live, 1.0, true, 120);
    let lit = face(&probes, 0);
    assert!(lit.iter().zip(&outdoor).all(|(now, old)| now[0] > old[0] + 0.005));
    assert_eq!(face(&probes, 1), indoor);
    assert_eq!(face(&second, 0), lit);
    assert_eq!(native(&live, 0), outdoor);
    tick(&mut live, 1.0, false, 240);
    assert_eq!(face(&probes, 0), lit);

    // The editor's A/B toggle restores original output in Legacy and
    // resumes Enhanced using the previous captures without rebuilding them.
    let mut encoder = device.create_command_encoder(&Default::default());
    live.suspend(&mut encoder);
    queue.submit([encoder.finish()]);
    assert_eq!(face(&second, 0), outdoor);
    tick(&mut live, 1.0, true, 280);
    assert_eq!(face(&second, 0), lit);
    assert_eq!(face(&second, 1), indoor);

    // By face six the sky is dark again. Use the third capture's staged
    // daylight as its reference immediately upon native filter completion.
    tick(&mut live, 0.0, false, 360);
    assert_eq!(face(&probes, 0), outdoor);
    capture(Some(&mut live), 2, true, 0.75);
    let dimmed = face(&probes, 2);
    assert!(dimmed.iter().all(|pixel| pixel[0] < 0.745));

    // A region or HDR reset restores captured irradiance for every slot,
    // visible in the secondary camera through its shared texture view too.
    let mut encoder = device.create_command_encoder(&Default::default());
    live.reset(&mut encoder);
    queue.submit([encoder.finish()]);
    assert!(face(&second, 2).iter().all(|pixel| pixel[0] == 0.75));
    assert_eq!(face(&second, 1), indoor);
    tick(&mut live, 1.0, false, 480);
    assert_eq!(face(&second, 0), outdoor);
    // A subsequent capture with no eligible face-zero anchor still
    // replaces the native illumination that other captures sample.
    capture(Some(&mut live), 1, false, 0.5);
    assert!(native(&live, 1).iter().all(|pixel| pixel[0] == 0.5));
}

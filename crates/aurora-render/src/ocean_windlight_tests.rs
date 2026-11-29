use super::*;
use crate::water_controls::{DEFAULT_MACRO, DEFAULT_MICRO, WaveRuntime};

#[test]
fn windlight_mapping_bounds_and_continuous_edits() {
    let run = |m: Vec2, s: Vec2| {
        let mut runtime = WaveRuntime::default();
        runtime.advance_model(0.0, m, s, 1.0, 1.0, true);
        runtime.advance_model(1.0, m, s, 1.0, 1.0, true)
    };
    let centered = run(Vec2::ZERO, Vec2::ZERO);
    for family in [centered.macro_wave, centered.micro_wave] {
        assert_eq!(family.state, [0.75, 0.85, 0.0, 1.0]);
    }
    let normal = run(DEFAULT_MACRO, DEFAULT_MICRO);
    for family in [normal.macro_wave, normal.micro_wave] {
        assert_eq!(family.state, [1.0, 1.0, 0.0, 0.5]);
    }
    for corner in [Vec2::splat(20.0), Vec2::new(-20.0, 20.0)] {
        let paired = run(Vec2::ZERO, corner);
        assert_eq!(paired.macro_wave, centered.macro_wave);
        let max = run(corner, corner);
        for family in [max.macro_wave, max.micro_wave] {
            assert!((1.22..1.25).contains(&family.state[0]));
            assert!((1.13..1.15).contains(&family.state[1]));
            assert!((0.0..0.06).contains(&family.state[3]));
        }
        assert_eq!(paired.micro_wave, max.micro_wave);
        assert!(
            Vec2::from_slice(&max.macro_wave.rotations)
                .rotate(DEFAULT_MACRO.normalize())
                .distance(corner.normalize())
                < 1e-6
        );
    }
    let mut runtime = WaveRuntime::default();
    let a = runtime.advance_model(873.25, DEFAULT_MACRO, DEFAULT_MICRO, 1.0, 1.0, true);
    let offset = runtime.normal_scroll().unwrap();
    let b = runtime.advance_model(873.25, Vec2::ZERO, -DEFAULT_MICRO, 1.0, 1.0, true);
    assert_eq!(runtime.normal_scroll().unwrap(), offset);
    assert_eq!(a.macro_wave, b.macro_wave);
    assert_eq!(a.micro_wave.state[0], b.micro_wave.state[0]);
    let c = runtime.advance_model(877.25, Vec2::ZERO, -DEFAULT_MICRO, 1.0, 1.0, true);
    assert_eq!(c.macro_wave.state[0] - a.macro_wave.state[0], 3.0);
    assert_eq!(c.micro_wave.state[0] - a.micro_wave.state[0], 4.0);
    assert_eq!(runtime.normal_scroll().unwrap()[0], offset[0]);
    assert_ne!(runtime.normal_scroll().unwrap()[1], offset[1]);
}

#[test]
fn windlight_centered_spectrum_balances_travel_and_slopes_without_losing_variance() {
    for band in 0..2 {
        let bins = evolution_modes(band);
        let measure = |variant: usize| {
            let mut sum = [0.0f64; 3];
            let mut travel = glam::DVec2::ZERO;
            let mut slope_axis = glam::DVec2::ZERO;
            for (index, [k, pair]) in bins.iter().enumerate() {
                let a = f64::from(pair[2 * variant]);
                if a <= 0.0 {
                    continue;
                }
                let i = index as u32;
                let mirror = (((N - i / N) % N) * N + (N - i % N) % N) as usize;
                assert_eq!(bins[mirror][1][2 * variant], -pair[2 * variant]);
                assert_eq!(bins[mirror][1][2 * variant + 1], pair[2 * variant + 1]);
                let wavevector = Vec2::new(k[0], k[1]).as_dvec2();
                let direction = wavevector.normalize();
                let power = a * a;
                let slope = power * wavevector.length_squared();
                sum[0] += a;
                sum[1] += power;
                sum[2] += slope;
                travel += power * direction;
                slope_axis += slope * direction.rotate(direction);
            }
            let alignment = slope_axis.length() / sum[2];
            (sum, travel.length() / sum[1], (1.0 + alignment) / (1.0 - alignment))
        };
        let (authored, original_bias, _) = measure(0);
        let (mixed, bias, slope_ratio) = measure(1);
        eprintln!("band {band}: directional {original_bias:.4}, neutral {bias:.4}, slope eigenvalue ratio {slope_ratio:.4}");
        assert!(original_bias > 0.65 && bias < 0.10 && slope_ratio < 1.20);
        for (a, b) in authored.into_iter().zip(mixed) {
            assert!((a - b).abs() / a < 2e-6);
        }
    }
}

#[test]
fn windlight_gpu_matches_direct_reference_and_centered_water_moves() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("adapter");
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("device");
    let mut ocean = OceanGpu::new(&device);
    ocean.enable_distant(true);
    let coefficients = [modes(0), modes(1)];
    let count = (N * N) as usize;
    let bytes = (6 * count * 16) as u64;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("WindLight ocean readback"),
        size: bytes,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    for (large, small) in [
        (Vec2::ZERO, Vec2::ZERO),
        (DEFAULT_MACRO, DEFAULT_MICRO),
        (Vec2::new(-20.0, 20.0), Vec2::new(20.0, -20.0)),
    ] {
        let mut runtime = WaveRuntime::default();
        let mut previous = Vec::new();
        for t in [2.0, 3.0] {
            let frame = runtime.advance_model(t, large, small, 1.0, 1.0, true);
            let settings = crate::WaterEffects {
                experimental_ocean: true,
                wave_frame: Some(frame),
                ..Default::default()
            };
            ocean.prepare(&queue, settings, t);
            let mut encoder = device.create_command_encoder(&Default::default());
            ocean.encode(&mut encoder);
            encoder.copy_buffer_to_buffer(&ocean.buffer, 0, &readback, 0, bytes);
            queue.submit([encoder.finish()]);
            readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("map FFT output"));
            device.poll(wgpu::PollType::wait_indefinitely()).expect("poll");
            let mapped = readback.get_mapped_range(..).expect("mapped");
            let values = crate::readback::f32x4s(&mapped);
            for (i, v) in values.iter().enumerate() {
                assert!(
                    v.iter().all(|a| a.is_finite()) && v[1].abs() < 1e-5 && v[3].abs() < 1e-5,
                    "nonreal index {i}, {v:?} at t={t} large={large:?}"
                );
            }
            for (band, family) in [frame.macro_wave, frame.micro_wave].into_iter().enumerate() {
                let rotation = Vec2::from_slice(&family.rotations);
                let mut solo = frame;
                if band == 0 {
                    solo.micro_wave.state[1] = 0.0;
                } else {
                    solo.macro_wave.state[1] = 0.0;
                }
                let subset = crate::WaterEffects {
                    wave_frame: Some(solo),
                    ..settings
                };
                for (x, y) in [(0, 0), (13, 7), (39, 63), (85, 106)] {
                    let local = Vec2::new(x as f32, y as f32) * ([256.0, 32.0][band] / N as f32);
                    let index = 3 * band * count + y * N as usize + x;
                    let horizontal = rotation.rotate(Vec2::new(values[index + count][0], values[index + 2 * count][0]));
                    let actual = horizontal.extend(values[index][0]);
                    let expected = evaluate(rotation.rotate(local), subset, t, &coefficients);
                    assert!(
                        actual.distance(expected) < 0.00012,
                        "{large:?}, band {band}, pos {local:?}: GPU {actual:?}, CPU {expected:?}"
                    );
                }
            }
            if large == Vec2::ZERO {
                let samples: Vec<_> = [0, 3]
                    .into_iter()
                    .map(|field| {
                        values[field * count..(field + 1) * count]
                            .iter()
                            .map(|v| [v[0], v[2]])
                            .collect::<Vec<_>>()
                    })
                    .collect();
                if !previous.is_empty() {
                    let first: &Vec<Vec<[f32; 2]>> = &previous;
                    for (band, (a, b)) in samples.iter().zip(first).enumerate() {
                        for lane in 0..2 {
                            let rms = (a.iter().zip(b).map(|(x, y)| (x[lane] - y[lane]).powi(2)).sum::<f32>() / count as f32).sqrt();
                            eprintln!("centered field {band} lane {lane}, 1s temporal RMS {rms:.5} m");
                            assert!(rms > 0.0005);
                        }
                    }
                }
                previous = samples;
            }
            drop(mapped);
            readback.unmap();
        }
    }
}

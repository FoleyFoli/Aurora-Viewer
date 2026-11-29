//! Physical scale and retained optical power of the normal-only ripple band.
use super::*;

fn derivative(k: Vec2) -> Vec2 {
    let cell = PATCH_LENGTHS[2] / N as f32;
    let a = k * cell;
    Vec2::new(a.x.sin() * (2.0 + a.y.cos()), a.y.sin() * (2.0 + a.x.cos())) / (3.0 * cell)
}

#[test]
fn water_ocean_fine_spectrum_has_submetre_power_and_unique_pairs() {
    let modes = modes(2);
    let mut energy = [0.0f64; 4];
    let mut highest = 0.0f64;
    let mut height = 0.0f64;
    let mut total = 0.0f64;
    let mut rate = 0.0f64;
    for (index, mode) in modes.iter().enumerate().filter(|(_, m)| m.data[2] > 0.0) {
        let k = Vec2::new(mode.data[0], mode.data[1]);
        let wavelength = std::f32::consts::TAU / k.length();
        assert!((0.0625..0.8).contains(&wavelength));
        let amplitude = f64::from(mode.data[2]);
        let power = 0.5 * amplitude * amplitude * f64::from(derivative(k).length_squared());
        let octave = if wavelength < 0.125 {
            0
        } else if wavelength < 0.25 {
            1
        } else if wavelength < 0.5 {
            2
        } else {
            3
        };
        energy[octave] += power;
        highest = highest.max(power);
        height += amplitude * amplitude * 0.5;
        total += power;
        rate += power * 9.81 * f64::from(k.length());
        let i = index as u32;
        let mirror = (((N - i / N) % N) * N + (N - i % N) % N) as usize;
        assert_eq!(modes[mirror].data[2], 0.0, "one conjugate pair per travelling wave");
        assert!((derivative(k).length_squared() - derivative(mode.mixed).length_squared()).abs() < 0.001);
    }
    assert!((total.sqrt() - f64::from(FINE_SLOPE_RMS)).abs() < 1e-6);
    assert!((0.0015..0.003).contains(&height.sqrt()), "millimetric optical height");
    assert!(highest / total < 0.04, "no single ripple may own four percent of the slope power");
    let fractions = energy.map(|v| v / total);
    // Keep centimetric detail, but place most tilt energy in the slower
    // 0.25--0.8 m waves. Broad ranges allow numerical/platform differences.
    for (fraction, range) in fractions.into_iter().zip([0.04..0.08, 0.18..0.28, 0.45..0.57, 0.16..0.26]) {
        assert!(range.contains(&fraction), "fine slope power balance: {fractions:?}");
    }
    let rate_rms = rate.sqrt();
    let effective_hz = (rate / total).sqrt() / std::f64::consts::TAU;
    // v19 at unit strength had 0.70258/s RMS slope change and 2.79549 Hz
    // effective frequency. These gates cover motion, not only a still's tilt.
    assert!((0.39..0.43).contains(&rate_rms), "fine temporal slope budget: {rate_rms}");
    assert!((2.2..2.45).contains(&effective_hz), "fine frequency balance: {effective_hz}");
    eprintln!(
        "fine spectrum RMS slope={:.6}, RMS optical height={:.6}m, RMS slope rate={rate_rms:.6}/s, effective frequency={effective_hz:.6}Hz, octave fractions={fractions:?}",
        total.sqrt(),
        height.sqrt(),
    );
    let bins = evolution_modes(2);
    for variant in 0..2 {
        let mut power = 0.0f64;
        let mut travel = glam::DVec2::ZERO;
        let mut axis = glam::DVec2::ZERO;
        for (index, [k, pair]) in bins.iter().enumerate().filter(|(_, m)| m[1][2 * variant] > 0.0) {
            let amplitude = pair[2 * variant];
            let i = index as u32;
            let mirror = (((N - i / N) % N) * N + (N - i % N) % N) as usize;
            assert_eq!(bins[mirror][1][2 * variant], -amplitude);
            assert_eq!(bins[mirror][1][2 * variant + 1], pair[2 * variant + 1]);
            let d = derivative(Vec2::new(k[0], k[1])).as_dvec2();
            let a2 = 0.5 * f64::from(amplitude).powi(2);
            power += a2 * d.length_squared();
            travel += d.normalize() * (a2 * d.length_squared());
            axis += glam::DVec2::new(d.x * d.x - d.y * d.y, 2.0 * d.x * d.y) * a2;
        }
        assert!((power - total).abs() < 1e-8);
        if variant == 1 {
            // More power in longer modes means fewer independent headings on
            // the unchanged 2 m chart. Retain a weak net travel and isotropic
            // slopes instead of reorienting the existing wave phases.
            assert!(travel.length() / power < 0.22, "neutral fine waves should have little net travel");
            assert!(axis.length() / power < 0.2, "neutral fine-wave slopes should have no strong axis");
        }
    }
}

fn half(bits: u16) -> f32 {
    let sign = if bits & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exponent = (bits >> 10) & 31;
    let mantissa = bits & 1023;
    match exponent {
        0 => sign * f32::from(mantissa) * 2.0f32.powi(-24),
        31 => {
            if mantissa == 0 {
                sign * f32::INFINITY
            } else {
                f32::NAN
            }
        }
        _ => sign * (1.0 + f32::from(mantissa) / 1024.0) * 2.0f32.powi(i32::from(exponent) - 15),
    }
}

// Reconstruct native slopes from the GPU's full-precision height field. This
// keeps a temporal difference independent of half-float moment quantization.
fn fine_native_slopes(heights: &[[f32; 4]]) -> Vec<glam::DVec2> {
    let size = N as usize;
    assert_eq!(heights.len(), size * size);
    let weights = [1.0 / 6.0, 4.0 / 6.0, 1.0 / 6.0];
    let gradients = [-0.5, 0.0, 0.5];
    let scale = f64::from(N) / f64::from(PATCH_LENGTHS[2]);
    (0..size * size)
        .map(|i| {
            let x = i % size;
            let y = i / size;
            let mut slope = glam::DVec2::ZERO;
            for dy in 0..3 {
                for dx in 0..3 {
                    let index = ((y + size + dy - 1) % size) * size + (x + size + dx - 1) % size;
                    let height = f64::from(heights[index][0]);
                    slope += height * glam::DVec2::new(gradients[dx] * weights[dy], weights[dx] * gradients[dy]);
                }
            }
            slope * scale
        })
        .collect()
}

#[test]
fn water_ocean_fine_fft_and_mips_keep_scale_motion_and_variance_gpu() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("fine ocean adapter");
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("fine ocean device");
    let mut ocean = OceanGpu::new(&device);
    let field_bytes = u64::from(N * N * 16);
    let mip_bytes = u64::from(N * N * 8);
    let bytes = field_bytes + mip_bytes + 256;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("fine FFT and moments readback"),
        size: crate::readback::readback_size(bytes),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut reference = Vec::new();
    for (case, (length, chop, time, strength, neutral, distant)) in [
        (1.0, 1.0, 3.25, 1.0, 0.0, true),
        (0.5, 0.0, 3.25, 1.0, 0.0, false),
        (2.0, 2.0, 3.25, 1.0, 0.0, true),
        (1.0, 1.0, 3.75, 1.0, 0.0, false),
        (1.0, 1.0, 3.25, 2.0, 1.0, true),
        (1.0, 1.0, 3.25, 0.0, 0.0, false),
        (1.0, 1.0, 3.25 + 1.0 / 60.0, 1.0, 0.0, true),
    ]
    .into_iter()
    .enumerate()
    {
        let mut wave = crate::water_controls::WaveFrame::at(time);
        wave.micro_wave.state[1] = strength;
        wave.micro_wave.state[3] = neutral;
        let settings = crate::WaterEffects {
            experimental_ocean: true,
            ocean_swell_length: length,
            ocean_choppiness: chop,
            wave_frame: Some(wave),
            ..Default::default()
        };
        ocean.spectral.enabled = distant;
        ocean.enable_distant(distant);
        ocean.prepare(&queue, settings, time);
        let mut encoder = device.create_command_encoder(&Default::default());
        ocean.encode(&mut encoder);
        encoder.copy_buffer_to_buffer(&ocean.buffer, 6 * field_bytes, &readback, 0, field_bytes);
        for (mip, offset, size) in [(0, field_bytes, N), (7, field_bytes + mip_bytes, 1)] {
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture: &ocean.spectral.texture,
                    mip_level: mip,
                    origin: wgpu::Origin3d { x: 0, y: 0, z: 4 },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &readback,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset,
                        bytes_per_row: Some((size * 8).max(256)),
                        rows_per_image: Some(size),
                    },
                },
                wgpu::Extent3d {
                    width: size,
                    height: size,
                    depth_or_array_layers: 1,
                },
            );
        }
        queue.submit([encoder.finish()]);
        readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("fine moments map"));
        device.poll(wgpu::PollType::wait_indefinitely()).expect("fine moments poll");
        let mapped = readback.get_mapped_range(..).expect("fine moments mapped");
        let heights = crate::readback::f32x4s(&mapped[..field_bytes as usize]);
        for h in &heights {
            assert!(h.iter().all(|v| v.is_finite()));
            assert!(h[1].abs() < 1e-7, "real height field");
            assert_eq!(h[2..], [0.0, 0.0], "no packed geometry or chop");
        }
        if case == 0 {
            reference = heights.clone();
        }
        if case == 1 || case == 2 {
            assert_eq!(heights, reference, "swell length/chop/broad admission must not rescale fine waves");
        }
        if case == 3 {
            assert!(
                heights.iter().zip(&reference).any(|(a, b)| (a[0] - b[0]).abs() > 0.001),
                "the fine surface must animate"
            );
        }
        if case == 6 {
            let dt = f64::from(time - 3.25);
            let before = fine_native_slopes(&reference);
            let after = fine_native_slopes(&heights);
            let measured = before.iter().zip(&after).map(|(a, b)| (*b - *a).length_squared()).sum::<f64>() / (f64::from(N * N) * dt * dt);
            // Spatial orthogonality gives the exact finite-difference power
            // of the travelling coefficients, independently of their phases.
            let expected = modes(2)
                .iter()
                .map(|mode| {
                    let k = Vec2::new(mode.data[0], mode.data[1]);
                    let amplitude = f64::from(mode.data[2]);
                    let omega = (9.81 * f64::from(k.length())).sqrt();
                    let rate = 2.0 * (0.5 * omega * dt).sin() / dt;
                    0.5 * amplitude * amplitude * f64::from(derivative(k).length_squared()) * rate * rate
                })
                .sum::<f64>();
            assert!(
                (measured - expected).abs() < expected * 0.02,
                "native GPU slope-rate power must match unchanged dispersion: {measured} vs {expected}"
            );
            eprintln!(
                "fine native GPU temporal RMS measured={:.6}/s expected={:.6}/s dt={dt:.9}",
                measured.sqrt(),
                expected.sqrt()
            );
        }
        let decode = |base: usize, i: usize| half(u16::from_le_bytes([mapped[base + 2 * i], mapped[base + 2 * i + 1]]));
        let mut variance = 0.0f64;
        for i in 0..(N * N) as usize {
            let sx = decode(field_bytes as usize, i * 4) / 16.0;
            let sy = decode(field_bytes as usize, i * 4 + 1) / 16.0;
            let moment = decode(field_bytes as usize, i * 4 + 2) / 256.0;
            assert!(sx.is_finite() && sy.is_finite() && moment.is_finite());
            assert!((moment - sx * sx - sy * sy).abs() < 0.00008);
            variance += f64::from(moment);
        }
        variance /= f64::from(N * N);
        let expected = f64::from((FINE_SLOPE_RMS * strength).powi(2));
        assert!(
            (variance - expected).abs() < 0.000005,
            "RMS scale case {case}: {variance} vs {expected}"
        );
        let coarse = field_bytes as usize + mip_bytes as usize;
        assert!(decode(coarse, 0).abs() / 16.0 < 0.00001);
        assert!(decode(coarse, 1).abs() / 16.0 < 0.00001);
        let distant_variance = f64::from(decode(coarse, 2) / 256.0);
        assert!(
            (distant_variance - variance).abs() < 0.00002,
            "ripple power must survive all mip reductions"
        );
        eprintln!(
            "fine GPU case{case}: RMS slope={:.6}, far variance={distant_variance:.8}",
            variance.sqrt()
        );
        drop(mapped);
        readback.unmap();
    }
}

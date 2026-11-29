//! Numeric diagnostics read the production WGSL constants; GPU probes execute it.
use super::*;

const SPECTRUM: &str = include_str!("shaders/water_spectrum.wgsl");

fn constants(name: &str) -> Vec<f64> {
    let line = SPECTRUM
        .lines()
        .find(|l| l.starts_with(&format!("const {name}=")))
        .expect("production constant");
    let values = line.split_once(">(").expect("array constructor").1;
    values
        .replace("vec2<f32>(", "")
        .split([',', ')', ';'])
        .filter_map(|v| v.parse().ok())
        .collect()
}

// Independent f64 oracle; signed casts and wrapping arithmetic match WGSL.
fn compact_hash(mut h: u32) -> u32 {
    h = (h ^ (h >> 16)).wrapping_mul(0x7feb352d);
    h = (h ^ (h >> 15)).wrapping_mul(0x846ca68b);
    h ^ (h >> 16)
}
fn compact_random(c: [i32; 2], b: usize, lane: u32) -> f64 {
    (compact_hash(c[0] as u32 ^ compact_hash(c[1] as u32) ^ (b as u32).wrapping_mul(0x9e3779b9) ^ lane.wrapping_mul(0x85ebca6b)) >> 8)
        as f64
        / 16777216.
}
fn packet_center(c: [i32; 2], b: usize) -> [f64; 2] {
    let j = constants("WATER_MICRO_JITTER");
    let l = constants("WATER_MICRO_WIDTHS")[b];
    std::array::from_fn(|i| (c[i] as f64 + j[0] + j[1] * compact_random(c, b, i as u32 + 1)) * l)
}
fn packet(p: [f64; 2], c: [i32; 2], b: usize, t: f64, rotation: [f64; 2]) -> [f64; 6] {
    let l = constants("WATER_MICRO_WIDTHS")[b];
    let inv = 1. / (l * l);
    let center = packet_center(c, b);
    let d = [p[0] - center[0], p[1] - center[1]];
    let q = 1. - (d[0] * d[0] + d[1] * d[1]) * inv;
    if q <= 0. {
        return [0.; 6];
    }
    let dir = constants("WATER_MICRO_DIRECTION");
    let det = constants("WATER_MICRO_DETUNE");
    let angle = dir[0] + (2. * compact_random(c, b, 3) - 1.) * dir[1];
    let freq = constants("WATER_MICRO_CARRIERS")[b] * (det[0] + det[1] * compact_random(c, b, 4));
    let (s, co) = angle.sin_cos();
    let k = [
        (rotation[0] * co - rotation[1] * s) * freq,
        (rotation[1] * co + rotation[0] * s) * freq,
    ];
    let (sn, cs) = (k[0] * d[0] + k[1] * d[1] - t * (9.81 * freq).sqrt() + std::f64::consts::TAU * compact_random(c, b, 5)).sin_cos();
    let w = q.powi(4);
    let g = d.map(|x| -8. * q.powi(3) * inv * x);
    let h = [
        48. * q * q * inv * inv * d[0] * d[0] - 8. * q.powi(3) * inv,
        48. * q * q * inv * inv * d[0] * d[1],
        48. * q * q * inv * inv * d[1] * d[1] - 8. * q.powi(3) * inv,
    ];
    let cross = [2. * g[0] * k[0], g[0] * k[1] + g[1] * k[0], 2. * g[1] * k[1]];
    let kk = [k[0] * k[0], k[0] * k[1], k[1] * k[1]];
    [
        w * sn,
        g[0] * sn + w * cs * k[0],
        g[1] * sn + w * cs * k[1],
        h[0] * sn + cross[0] * cs - w * sn * kk[0],
        h[1] * sn + cross[1] * cs - w * sn * kk[1],
        h[2] * sn + cross[2] * cs - w * sn * kk[2],
    ]
}
fn compact_field(p: [f64; 2], t: f64, q: usize, footprint: f64, rotation: [f64; 2], radius: i32) -> [f64; 6] {
    let widths = constants("WATER_MICRO_WIDTHS");
    let carriers = constants("WATER_MICRO_CARRIERS");
    let amps = constants("WATER_MICRO_AMPLITUDES");
    let det = constants("WATER_MICRO_DETUNE");
    let margin = constants("WATER_MICRO_FILTER_MARGIN")[0];
    let mut out = [0.; 6];
    for b in 0..if q >= 2 { 3 } else { 2 } {
        let range = constants("WATER_MICRO_FILTER_RANGE");
        let f = (((carriers[b] * (det[0] + det[1]) + margin / widths[b]) * footprint - range[0]) / (range[1] - range[0])).clamp(0., 1.);
        let a = amps[b] * (1. - f * f * (3. - 2. * f));
        if a == 0. {
            continue;
        }
        let base = p.map(|x| (x / widths[b]).floor() as i32);
        for y in -radius..=radius {
            for x in -radius..=radius {
                let v = packet(p, [base[0] + x, base[1] + y], b, t, rotation);
                for i in 0..6 {
                    out[i] += a * v[i];
                }
            }
        }
    }
    out
}
fn field(p: [f64; 2], t: f64, q: usize, footprint: f64) -> [f64; 6] {
    compact_field(p, t, q, footprint, [1., 0.], 1)
}

// Closed rectangle interval cover, NOT maxima sampled at 4096 points.
// Every tile bounds all positions and independently every jitter rectangle.
fn compact_interval_bounds() -> (f64, f64) {
    let widths = constants("WATER_MICRO_WIDTHS");
    let carriers = constants("WATER_MICRO_CARRIERS");
    let amps = constants("WATER_MICRO_AMPLITUDES");
    let j = constants("WATER_MICRO_JITTER");
    let det = constants("WATER_MICRO_DETUNE");
    assert!(j[0] >= 0. && j[1] >= 0. && j[0] + j[1] <= 1.);
    let mut maxw = 0.0_f64;
    let mut maxg = [0.0_f64; 3];
    for iy in 0..64 {
        for ix in 0..64 {
            let lo = [ix as f64 / 64., iy as f64 / 64.];
            let hi = [(ix + 1) as f64 / 64., (iy + 1) as f64 / 64.];
            let mut ws = 0.;
            let mut gs = [0.; 3];
            for cy in -1..=1 {
                for cx in -1..=1 {
                    let c = [cx as f64, cy as f64];
                    let mind: [f64; 2] = std::array::from_fn(|i| (c[i] + j[0] - hi[i]).max(lo[i] - (c[i] + j[0] + j[1])).max(0.));
                    let maxd: [f64; 2] = std::array::from_fn(|i| (lo[i] - (c[i] + j[0] + j[1])).abs().max((hi[i] - (c[i] + j[0])).abs()));
                    let rmin = mind[0].hypot(mind[1]);
                    let rmax = maxd[0].hypot(maxd[1]);
                    if rmin >= 1. {
                        continue;
                    }
                    let w = (1. - rmin * rmin).powi(4);
                    let r = (1. / 7.0_f64.sqrt()).clamp(rmin, rmax);
                    let g = 8. * r * (1. - r * r).max(0.).powi(3);
                    ws += w;
                    // Frobenius norm of [grad W, W k] bounds all carrier phases
                    // by sin²+cos²=1; triangle sum over nine cells, then bands.
                    for b in 0..3 {
                        gs[b] += (w * carriers[b] * (det[0] + det[1])).hypot(g / widths[b]);
                    }
                }
            }
            maxw = maxw.max(ws);
            for b in 0..3 {
                maxg[b] = maxg[b].max(gs[b]);
            }
        }
    }
    // Rounded 0.18 / 1.5 limits leave ample floating-point roundoff margin.
    (
        2. * maxw * amps.iter().sum::<f64>(),
        2. * amps.iter().zip(maxg).map(|(a, g)| a * g).sum::<f64>(),
    )
}

#[test]
fn water_spectrum_compact_energy_and_interval_bounds() {
    let (height, slope) = compact_interval_bounds();
    eprintln!("compact strength2 interval bounds: height={height}, slope={slope}");
    assert!(height < 0.18 && slope < 1.5);
    for q in 0..4 {
        let mut energy = [0.; 2];
        for i in 0..1024 {
            let p = [((i * 73) % 1021) as f64 * 0.193 - 91., ((i * 317) % 1019) as f64 * 0.217 - 103.];
            let v = field(p, i as f64 * 0.071, q, 0.);
            energy[0] += v[0] * v[0];
            energy[1] += v[1] * v[1] + v[2] * v[2];
            assert!(2. * v[0].abs() <= height && 2. * v[1].hypot(v[2]) <= slope);
            assert_eq!(field(p, 1.7, q, 1.), [0.; 6]);
        }
        let rms = energy.map(|x| (x / 1024.).sqrt());
        eprintln!("compact q={q} RMS: {rms:?}");
        // Absolute scale guard only, not old-spectrum energy/visual acceptance.
        assert!((0.010..0.015).contains(&rms[0]));
        assert!((0.060..0.100).contains(&rms[1]));
    }
}
#[test]
fn water_caustic_actual_source_footprint_retains_spatial_variation() {
    for q in 0..4 {
        let footprint = caustic_area(Vec2::ZERO, q as u8)[3] as f64;
        let mut range = [f64::INFINITY, f64::NEG_INFINITY];
        for i in 0..64 {
            let h = field(probe_position(i), 1.7, q, footprint)[0];
            range[0] = range[0].min(h);
            range[1] = range[1].max(h);
        }
        eprintln!("caustic q={q} footprint={footprint}, CPU height range={range:?}");
        assert!(range[1] - range[0] > 0.0001, "quality {q}: filtered field extinguished");
    }
}

#[test]
fn water_spectrum_compact_cell_support_and_neighborhood_completeness() {
    for (b, width) in constants("WATER_MICRO_WIDTHS").into_iter().enumerate() {
        for cell in [-11, -1, 0, 1, 13] {
            for axis in 0..2 {
                for eps in [-1e-7, 0., 1e-7] {
                    let mut p = [0.27, -0.41];
                    p[axis] = cell as f64 * width + eps;
                    for rotation in [[1., 0.], [0.6, 0.8]] {
                        let a = compact_field(p, 1.7, 3, 0., rotation, 1);
                        let wide = compact_field(p, 1.7, 3, 0., rotation, 3);
                        assert!(a.iter().zip(wide).all(|(a, b)| (a - b).abs() < 1e-13));
                    }
                }
                let mut l = [0.27, -0.41];
                l[axis] = cell as f64 * width - 1e-7;
                let mut r = l;
                r[axis] += 2e-7;
                assert!(
                    field(l, 1.7, 3, 0.)
                        .iter()
                        .zip(field(r, 1.7, 3, 0.))
                        .all(|(a, b)| (a - b).abs() < 1e-4)
                );
            }
        }
        let cell = [-3, 2];
        let center = packet_center(cell, b);
        for angle in [0.0_f64, 0.7, 2.3] {
            for eps in [1e-3, 1e-5, 1e-7] {
                let pos = |r: f64| [center[0] + r * angle.cos(), center[1] + r * angle.sin()];
                let v = packet(pos(width - eps), cell, b, 1.7, [0.6, 0.8]);
                assert!(
                    v.iter().all(|x| x.abs() < 1000. * eps * eps),
                    "band {b} support epsilon {eps}: {v:?}"
                );
                assert_eq!(packet(pos(width + eps), cell, b, 1.7, [0.6, 0.8]), [0.; 6]);
            }
        }
    }
}

fn correlation(a: &[f64], b: &[f64]) -> f64 {
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    let (ma, mb) = (mean(a), mean(b));
    let (mut ab, mut aa, mut bb) = (0., 0., 0.);
    for (a, b) in a.iter().zip(b) {
        ab += (a - ma) * (b - mb);
        aa += (a - ma).powi(2);
        bb += (b - mb).powi(2);
    }
    ab / (aa * bb).sqrt()
}

#[test]
fn water_spectrum_gradient_hessian_and_boundary_continuity() {
    for q in 0..4 {
        for footprint in [0., 0.04, 0.12, 0.3, 0.6, caustic_area(Vec2::ZERO, q as u8)[3] as f64] {
            for i in -16..17 {
                let p = [i as f64 * 16., i as f64 * 0.731];
                let t = i as f64 * 0.21;
                let v = field(p, t, q, footprint);
                let h = 1e-5;
                assert!(v.iter().all(|x| x.is_finite()));
                for axis in 0..2 {
                    let mut left = p;
                    left[axis] -= h;
                    let mut right = p;
                    right[axis] += h;
                    let l = field(left, t, q, footprint);
                    let r = field(right, t, q, footprint);
                    for (component, derivative) in [(0, 1 + axis), (1, 3 + axis), (2, 4 + axis)] {
                        assert!(((r[component] - l[component]) / (2. * h) - v[derivative]).abs() < 1e-7);
                    }
                    assert!(r.iter().zip(l).all(|(r, l)| (r - l).abs() < 0.001));
                }
            }
        }
    }
}

#[test]
fn water_caustic_patch_anchors_source_lattice_and_fades_without_wrapping() {
    let shader = include_str!("shaders/water_caustics.wgsl");
    let common = include_str!("shaders/common.wgsl");
    assert!(shader.contains("(coverage_area.z+8.0)-4.0"));
    assert!(shader.contains("water_micro_curvature_controlled(in.source,caustic_fx.counts.w,caustic_fx.caustic_area.w,caustic_fx.wave_frame.micro_wave)*depths[in.layer]"));
    assert!(shader.contains("area*pow(256.0/caustic_fx.caustic_area.z,2.0)"));
    let receiver = common
        .split("fn water_caustics(")
        .nth(1)
        .expect("receiver")
        .split("fn water_fx_noise")
        .next()
        .expect("receiver body");
    assert!(!receiver.replace("refract(", "snell(").contains("fract("));
    assert!(receiver.contains("project-water_fx.caustic_center.xy"));
    assert!(receiver.contains("smoothstep(0.0,4.0,edge)"));
    for q in 0..4 {
        let n = [96., 160., 224., 256.][q];
        let cell: f32 = 40. / n;
        let a = caustic_area(Vec2::new(21.13, -13.11), q as u8);
        let step = 1.25;
        assert!((step / cell - [3., 5., 7., 8.][q]).abs() < 1e-5);
        let b = caustic_area(Vec2::new(21.13 + step, -13.11), q as u8);
        assert!((b[0] - a[0] - step).abs() < 1e-5);
        assert_eq!(step / (32.0 / 256.0), 10.0);
        for origin in &a[..2] {
            assert!((origin / cell - (origin / cell).round()).abs() < 1e-4);
        }
        // Retained vertices are identical, rather than rephased patch-relative waves.
        assert!((a[0] + 17. * cell - (b[0] + (17. - step / cell) * cell)).abs() < 1e-5);
        let fade = |d: f32| {
            let x = (d / 4.).clamp(0., 1.);
            x * x * (3. - 2. * x)
        };
        for edge in [0., 4.] {
            assert!((fade(edge + 1e-4) - fade(edge - 1e-4)).abs() < 1e-6);
        }
        // Cross an origin snap while the receiver is in the fade band. The
        // fade follows the actual eye, not the discontinuous map origin.
        let eyes = [16.0 - 0.0001, 16.0 + 0.0001];
        let origins = eyes.map(|x| caustic_area(Vec2::new(x, 16.0), q as u8)[0]);
        assert!((origins[1] - origins[0] - step).abs() < 1e-5);
        let coverage = eyes.map(|x| fade(14.0 - (28.0 - x).abs()));
        assert!((coverage[1] - coverage[0]).abs() < 0.0001);
        // The entire visible patch plus half a reconstruction texel fits.
        for eye in eyes {
            let origin = caustic_area(Vec2::new(eye, 16.0), q as u8)[0];
            assert!(eye - 14.0 > origin + 0.125);
            assert!(eye + 14.0 < origin + 32.0 - 0.125);
        }
    }
}

fn probe_position(sample: usize) -> [f64; 2] {
    if sample < 8 {
        [(sample as i32 - 4) as f64 * 3., 0.27_f32 as f64]
    } else {
        [(sample as f32 * 0.413 - 17.) as f64, (sample as f32 * 0.793) as f64]
    }
}

#[test]
fn water_spectrum_gpu_production_derivatives_and_repetition() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
        eprintln!("SKIP water spectrum GPU probe: no adapter");
        return;
    };
    eprintln!("water spectrum GPU adapter: {:?}", adapter.get_info());
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("GPU device");
    let source = format!(
        "{}\n{}",
        SPECTRUM,
        r#"
@group(0) @binding(0) var<storage,read_write> result:array<vec4<f32>>;
@compute @workgroup_size(1)
fn probe(@builtin(global_invocation_id) id:vec3<u32>) {
    let q=id.x%4u;let sample=id.x/4u;
    var p=vec2<f32>(f32(sample)*0.413-17.0,f32(sample)*0.793);
    // Negative and positive floor-cell boundaries, including exact crossings.
    if(sample<8u){p=vec2<f32>(f32(i32(sample)-4)*3.0,0.27);}
    let t=f32(sample)*0.17;
    let footprint=array<f32,4>(0.0,0.04,0.12,0.3)[sample%4u];
    let w=water_micro(p,t,q,footprint);let c=water_micro_curvature(p,t,q,footprint);
    let offset=array<vec2<f32>,6>(vec2<f32>(2.3,0.0),vec2<f32>(0.0,4.7),vec2<f32>(7.1,3.3),vec2<f32>(16.0,0.0),vec2<f32>(0.0,16.0),vec2<f32>(31.7,-11.3))[sample%6u];
    let unfiltered=water_micro(p,t,q,0.0);
    let shifted=water_micro(p+offset,t,q,0.0);
    result[id.x*6u+4u]=vec4<f32>(unfiltered.z,shifted.z,shifted.xy);
    result[id.x*6u+5u]=vec4<f32>(water_micro_curvature(p+offset,t,q,0.0),water_micro(p,t,q,40.0/array<f32,4>(96.0,160.0,224.0,256.0)[q]).z);
    let h=0.001;
    let x=(water_micro(p+vec2<f32>(h,0.0),t,q,footprint)-water_micro(p-vec2<f32>(h,0.0),t,q,footprint))/(2.0*h);
    let y=(water_micro(p+vec2<f32>(0.0,h),t,q,footprint)-water_micro(p-vec2<f32>(0.0,h),t,q,footprint))/(2.0*h);
    result[id.x*6u]=vec4<f32>(w,0.0);
    result[id.x*6u+1u]=vec4<f32>(c,0.0);
    result[id.x*6u+2u]=vec4<f32>(x.z-w.x,y.z-w.y,x.x-c.x,x.y-c.y);
    result[id.x*6u+3u]=vec4<f32>(y.x-c.y,y.y-c.z,water_micro(p+vec2<f32>(16.0,0.0),t,q,0.0).z-water_micro(p,t,q,0.0).z,water_micro(p+vec2<f32>(0.0,16.0),t,q,0.0).z-water_micro(p,t,q,0.0).z);
}
"#
    );
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("production micro spectrum probe"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &shader,
        entry_point: Some("probe"),
        compilation_options: Default::default(),
        cache: None,
    });
    let bytes = 64 * 4 * 6 * 16;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: bytes,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: bytes,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: output.as_entire_binding(),
        }],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(256, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, bytes);
    queue.submit([encoder.finish()]);
    readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("spectrum readback"));
    device.poll(wgpu::PollType::wait_indefinitely()).expect("GPU completion");
    let mapped = readback.get_mapped_range(..).expect("mapped spectrum");
    let samples = crate::readback::f32x4s(&mapped);
    let mut repetition = [[0.0_f32; 2]; 4];
    let mut caustic_range = [[f64::INFINITY, f64::NEG_INFINITY]; 4];
    let mut correlations: Vec<Vec<(f64, f64)>> = vec![Vec::new(); 24];
    for id in 0..256 {
        let q = id % 4;
        let sample = id / 4;
        let footprint = [0., 0.04, 0.12, 0.3][sample % 4];
        let cpu = field(probe_position(sample), (sample as f32 * 0.17) as f64, q, footprint);
        let offset = [[2.3, 0.], [0., 4.7], [7.1, 3.3], [16., 0.], [0., 16.], [31.7, -11.3]][sample % 6];
        let shifted = field(
            [probe_position(sample)[0] + offset[0], probe_position(sample)[1] + offset[1]],
            sample as f64 * 0.17,
            q,
            0.,
        );
        let pair = samples[id * 6 + 4];
        let shifted_c = samples[id * 6 + 5];
        let cp = probe_position(sample);
        let ct = (sample as f32 * 0.17) as f64;
        let ch = field(cp, ct, q, caustic_area(Vec2::ZERO, q as u8)[3] as f64)[0];
        assert!((shifted_c[3] as f64 - ch).abs() < 0.000002, "actual caustic footprint q={q}");
        caustic_range[q][0] = caustic_range[q][0].min(shifted_c[3] as f64);
        caustic_range[q][1] = caustic_range[q][1].max(shifted_c[3] as f64);
        for (gpu, cpu) in [pair[1], pair[2], pair[3], shifted_c[0], shifted_c[1], shifted_c[2]]
            .into_iter()
            .zip(shifted)
        {
            assert!(gpu.is_finite() && (gpu as f64 - cpu).abs() < 0.0002);
        }
        correlations[q * 6 + sample % 6].push((pair[0] as f64, pair[1] as f64));
        let w = samples[id * 6];
        let c = samples[id * 6 + 1];
        for (gpu, cpu) in [w[2], w[0], w[1], c[0], c[1], c[2]].into_iter().zip(cpu) {
            assert!(gpu.is_finite() && (gpu as f64 - cpu).abs() < 0.0002, "GPU {gpu} vs CPU {cpu}");
        }
        assert!(samples[id * 6 + 2].iter().all(|v| v.abs() < 0.003));
        assert!(samples[id * 6 + 3][..2].iter().all(|v| v.abs() < 0.003));
        for axis in 0..2 {
            repetition[q][axis] = repetition[q][axis].max(samples[id * 6 + 3][axis + 2].abs());
        }
    }
    assert!(repetition.iter().flatten().all(|e| *e > 0.005));
    for (q, r) in caustic_range.iter().enumerate() {
        assert!(r[1] - r[0] > 0.0001, "quality {q}: actual-footprint GPU height variation {r:?}");
    }
    for pairs in correlations {
        let a: Vec<_> = pairs.iter().map(|p| p.0).collect();
        let b: Vec<_> = pairs.iter().map(|p| p.1).collect();
        // Short GPU sample groups: exact-repeat guard, not visual decorrelation acceptance.
        assert!(correlation(&a, &b).abs() < 0.95);
    }
    drop(mapped);
    readback.unmap();
}

#[test]
fn water_caustic_gpu_map_preserves_world_samples_when_camera_scrolls() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
        eprintln!("SKIP caustic scroll GPU probe: no adapter");
        return;
    };
    eprintln!("caustic scroll GPU adapter: {:?}", adapter.get_info());
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("GPU device");
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("world-anchored caustic samples"),
        source: wgpu::ShaderSource::Wgsl(
            r#"
@group(0) @binding(0) var light:texture_2d<f32>;
@group(0) @binding(1) var<uniform> area:vec4<f32>;
@group(0) @binding(2) var<storage,read_write> result:array<vec4<f32>>;
@compute @workgroup_size(8,8)
fn probe(@builtin(global_invocation_id) id:vec3<u32>) {
    // Exact map pixel centres in the shared world-space interior.
    let p=vec2<f32>(8.0625)+vec2<f32>(id.xy)*0.125;
    let cell=vec2<i32>(floor((p-area.xy)*256.0/area.z));
    result[id.y*64u+id.x]=textureLoad(light,cell,0);
}
"#
            .into(),
        ),
    });
    let pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &shader,
        entry_point: Some("probe"),
        compilation_options: Default::default(),
        cache: None,
    });
    let bytes = 64 * 64 * 16;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: bytes,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: bytes,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let area = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 16,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let ground = WaterGround {
        shoreward_controls: Default::default(),
        ocean_compare: Default::default(),
        ocean_gain_layout: false,
        ocean_far_requested: false,
        ocean_far_support: None,
        ocean_support: None,
        region: 1,
        origin: [-64.0; 2],
        extent: 128.0,
        heights: vec![[0.0, 20.0]; 4096].into(),
    };
    for quality in 0..4 {
        let mut gpu = WaterGpu::new(&device, 1);
        let settings = WaterEffects {
            quality,
            waves: false,
            shore_foam: false,
            contact_foam: false,
            crest_foam: false,
            interactions: false,
            splashes: false,
            bubbles: false,
            ..Default::default()
        };
        let mut before = Vec::new();
        for x in [16.0 - 0.0001, 16.0 + 0.0001] {
            let eye = Vec2::new(x, 16.0);
            gpu.prepare(&device, &queue, settings, 8.0, eye, &ground, &[], &[]);
            queue.write_buffer(&area, 0, bytemuck::cast_slice(&caustic_area(eye, quality)));
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &pipeline.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&gpu.caustics_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: area.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: output.as_entire_binding(),
                    },
                ],
            });
            let mut encoder = device.create_command_encoder(&Default::default());
            gpu.encode(&mut encoder);
            {
                let mut pass = encoder.begin_compute_pass(&Default::default());
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, &group, &[]);
                pass.dispatch_workgroups(8, 8, 1);
            }
            encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, bytes);
            queue.submit([encoder.finish()]);
            readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("caustic readback"));
            device.poll(wgpu::PollType::wait_indefinitely()).expect("GPU completion");
            let mapped = readback.get_mapped_range(..).expect("mapped caustics");
            let samples = crate::readback::f32x4s(&mapped);
            assert!(samples.iter().flatten().all(|v| v.is_finite()));
            assert!(samples.iter().any(|v| v[0] > 0.8), "nonempty production map");
            // Deepest RGB receiver layer must vary, not merely contain uniform light.
            let min = samples.iter().map(|v| v[2]).fold(f32::INFINITY, f32::min);
            let max = samples.iter().map(|v| v[2]).fold(f32::NEG_INFINITY, f32::max);
            eprintln!("rendered caustic quality {quality}, eye {x}: deep range {min}..{max}");
            assert!(max - min > 0.0005, "quality {quality}: flat rendered deep caustic layer");
            if before.is_empty() {
                before = samples.to_vec();
            } else {
                let maximum = samples
                    .iter()
                    .zip(&before)
                    .flat_map(|(a, b)| a.iter().zip(b).map(|(x, y)| (x - y).abs()))
                    .fold(0.0_f32, f32::max);
                eprintln!("quality {quality}: caustic shared-world scroll max error {maximum}");
                assert!(maximum < 0.025, "quality {quality}: caustic scroll error {maximum}");
            }
            drop(mapped);
            readback.unmap();
        }
    }
}

// Wind rotates carriers, never the stationary world lattice or envelopes.
fn controlled_field(p: [f64; 2], q: usize, footprint: f64, family: crate::water_controls::WaveFamily) -> [f64; 6] {
    let endpoint = |c: f64, s: f64| compact_field(p, family.state[0] as f64, q, footprint, [c, s], 1);
    let r = family.rotations.map(f64::from);
    let a = endpoint(r[0], r[1]);
    let b = endpoint(r[2], r[3]);
    let t = family.state[2] as f64;
    std::array::from_fn(|i| (a[i] * (1. - t) + b[i] * t) * family.state[1] as f64)
}

#[test]
fn water_controlled_stationary_lattice_convex_endpoints() {
    for q in 0..4 {
        let p = [-3.0000001, 1.65];
        let mut family = crate::water_controls::WaveFamily::at(1.7);
        family.rotations = [0.6, 0.8, -0.8, 0.6];
        family.state[1] = 2.;
        family.state[2] = 0.;
        let a = controlled_field(p, q, 0.04, family);
        family.state[2] = 1.;
        let b = controlled_field(p, q, 0.04, family);
        family.state[2] = 0.37;
        let v = controlled_field(p, q, 0.04, family);
        let t = family.state[2] as f64;
        for i in 0..6 {
            assert!((v[i] - (a[i] * (1. - t) + b[i] * t)).abs() < 1e-14);
        }
        family.state[1] = 0.;
        assert_eq!(controlled_field(p, q, 0.04, family), [0.; 6]);
    }
}

#[test]
fn water_controlled_zero_strength_returns_before_mode_evaluation() {
    for (function, evaluator) in [
        ("water_swell_controlled", "water_swell_raw("),
        ("water_micro_sample_controlled", "water_micro_raw("),
    ] {
        let body = SPECTRUM.split(&format!("fn {function}(")).nth(1).expect("controlled evaluator");
        let guard = body.find("if(family.state.y==0.0){return ").expect("uniform zero-strength return");
        assert!(guard < body.find(evaluator).expect("mode evaluator"));
    }
}

#[test]
fn water_controlled_cap_preserves_invertibility_and_caustic_coverage() {
    let horizontal_bound: f64 = [
        (0.88, 0.475, 0.19, 0.24),
        (0.62, 0.785, 0.32, 0.115),
        (-0.22, 0.975, 0.48, 0.055),
        (0.97, -0.243, 0.71, 0.025),
    ]
    .into_iter()
    .map(|(x, y, k, a)| 2. * a * k * 0.85 * (x * x + y * y))
    .sum();
    // A convex mixture of rotated symmetric positive-definite Jacobians has
    // the same lower eigenvalue bound; the inverse's 0.25 guard is inactive.
    assert!(horizontal_bound < 0.216);
    assert!((1. - horizontal_bound).powi(2) > 0.61);
    let (height, slope) = compact_interval_bounds();
    let normal = glam::DVec3::new(-1.5, 0., 1.).normalize();
    let ray = glam::DVec3::NEG_Z.refract(normal, 0.7501875);
    let shift = ray.x.abs() / (-ray.z) * (7. + 0.18);
    assert!(slope < 1.5 && height < 0.18);
    assert!(shift < 2.30);
    // Worst source cell plus tap/bilinear support; convex rotations preserve bounds.
    assert!(shift + 40. / 96. + 1.4 * 32. / 256. < 4.);
    assert!(include_str!("shaders/water_caustics.wgsl").contains("coverage_area.z+8.0)-4.0"));
}

#[test]
fn water_controlled_micro_cpu_gpu_and_derivatives() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
        eprintln!("SKIP controlled spectrum GPU probe: no adapter");
        return;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("GPU device");
    let source = format!(
        "{}\n{}",
        SPECTRUM,
        r#"
@group(0) @binding(0) var<storage,read_write> result:array<vec4<f32>>;
@compute @workgroup_size(1)
fn probe(@builtin(global_invocation_id) id:vec3<u32>) {
    let i=id.x; let q=i%4u; let scenario=i/4u;
    let p=vec2<f32>(f32(i)*0.173-4.0,f32(i)*0.291-3.0);
    var family=water_family_at(1.7);
    if(scenario>0u){family.rotations=vec4<f32>(0.6,0.8,-0.8,0.6);}
    family.state.y=array<f32,6>(1.0,0.0,0.5,2.0,2.0,1.0)[scenario];
    family.state.z=array<f32,6>(0.0,0.0,1.0,0.37,0.0,1.0)[scenario];
    let sample=water_micro_sample_controlled(p,q,0.04,family);
    result[i*5u]=vec4<f32>(sample.wave,0.0);
    result[i*5u+1u]=vec4<f32>(sample.curvature,0.0);
    let h=0.001;
    let dx=(water_micro_controlled(p+vec2<f32>(h,0.0),q,0.04,family)-water_micro_controlled(p-vec2<f32>(h,0.0),q,0.04,family))/(2.0*h);
    let dy=(water_micro_controlled(p+vec2<f32>(0.0,h),q,0.04,family)-water_micro_controlled(p-vec2<f32>(0.0,h),q,0.04,family))/(2.0*h);
    result[i*5u+2u]=vec4<f32>(dx.z-sample.wave.x,dy.z-sample.wave.y,dx.x-sample.curvature.x,dx.y-sample.curvature.y);
    result[i*5u+3u]=vec4<f32>(dy.x-sample.curvature.y,dy.y-sample.curvature.z,0.0,0.0);
    let swell=water_swell_controlled(p,q,family);
    // Derivative of the displaced height with respect to rendered world XY.
    let xp=water_swell_controlled(p+vec2<f32>(h,0.0),q,family).offset;
    let xm=water_swell_controlled(p-vec2<f32>(h,0.0),q,family).offset;
    let yp=water_swell_controlled(p+vec2<f32>(0.0,h),q,family).offset;
    let ym=water_swell_controlled(p-vec2<f32>(0.0,h),q,family).offset;
    let x=(xp-xm)/(2.0*h);let y=(yp-ym)/(2.0*h);
    let j=vec3<f32>(1.0+x.x,x.y,1.0+y.y);
    let det=j.x*j.z-j.y*j.y;
    let gradient=vec2<f32>(j.z*x.z-j.y*y.z,j.x*y.z-j.y*x.z)/det;
    result[i*5u+4u]=vec4<f32>(swell.gradient-gradient,swell.compression-(1.0-det),det);
}
"#
    );
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("controlled spectrum"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &shader,
        entry_point: Some("probe"),
        compilation_options: Default::default(),
        cache: None,
    });
    let bytes = 24 * 5 * 16;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: bytes,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: bytes,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: output.as_entire_binding(),
        }],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(24, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, bytes);
    queue.submit([encoder.finish()]);
    readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("controlled readback"));
    device.poll(wgpu::PollType::wait_indefinitely()).expect("GPU completion");
    let mapped = readback.get_mapped_range(..).expect("mapped spectrum");
    let samples = crate::readback::f32x4s(&mapped);
    for i in 0..24 {
        let case = i / 4;
        let mut family = crate::water_controls::WaveFamily::at(1.7);
        if case > 0 {
            family.rotations = [0.6, 0.8, -0.8, 0.6];
        }
        family.state[1] = [1., 0., 0.5, 2., 2., 1.][case];
        family.state[2] = [0., 0., 1., 0.37, 0., 1.][case];
        // Mirror f32 coordinate arithmetic before the independent f64 oracle.
        let p = [(i as f32 * 0.173 - 4.) as f64, (i as f32 * 0.291 - 3.) as f64];
        let cpu = controlled_field(p, i % 4, 0.04, family);
        let w = samples[i * 5];
        let c = samples[i * 5 + 1];
        for (gpu, cpu) in [w[2], w[0], w[1], c[0], c[1], c[2]].into_iter().zip(cpu) {
            assert!((gpu as f64 - cpu).abs() < 0.0003, "case {case}: {gpu} vs {cpu}");
        }
        assert!(samples[i * 5 + 2].iter().all(|v| v.abs() < 0.003));
        assert!(samples[i * 5 + 3].iter().all(|v| v.abs() < 0.003));
        assert!(samples[i * 5 + 4][..3].iter().all(|v| v.abs() < 0.0003));
        assert!(samples[i * 5 + 4][3] > 0.61);
    }
    drop(mapped);
    readback.unmap();
}

// Throwaway helper is deliberately absent from production shader assembly.
#[test]
fn water_coupling_gpu_derivatives_and_off_paths() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
        eprintln!("SKIP water_coupling GPU probe: no adapter (NOT a GPU pass)");
        return;
    };
    eprintln!("water_coupling GPU adapter: {:?}", adapter.get_info());
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("GPU device");
    let fixture = |name: &str| {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../spikes/001-water-coupling").join(name);
        std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("reading {}: {error}", path.display()))
    };
    let source = format!(
        "{}\n{}\n{}",
        SPECTRUM,
        fixture("water_coupling.wgsl"),
        r#"
@group(0) @binding(0) var<storage,read_write> result:array<vec4<f32>>;
@compute @workgroup_size(1)
fn probe(@builtin(global_invocation_id) id:vec3<u32>) {
 let i=id.x;let scenario=i/8u;let quality=i%4u;
 let p=vec2<f32>(f32(i%8u)*0.37-1.5,f32(i%7u)*0.29-0.8);
 var large=water_family_at(1.7);var micro=water_family_at(0.9);
 large.state.y=2.0;micro.state.y=2.0;
 large.rotations=vec4<f32>(0.6,0.8,-0.6,-0.8);large.state.z=0.37;
 micro.rotations=vec4<f32>(1.0,0.0,-1.0,0.0);micro.state.z=0.5;
 var t=1.0;var c=1.0;var obstacle=vec4<f32>(-2.0,-1.0,0.85,0.8);
 if(scenario==0u){t=0.0;c=0.0;obstacle.w=0.0;}
 if(scenario==1u){large.state.y=0.0;obstacle.w=0.0;}
 if(scenario==2u){micro.state.y=0.0;}
 if(scenario==3u){large.state.y=0.0;micro.state.y=0.0;}
 if(scenario==4u){t=0.0;}
 if(scenario==5u){c=0.0;}
 if(scenario==6u){obstacle.z=0.0;}
 if(scenario==7u){micro.state.z=0.0;large.state.z=0.0;}
 if(scenario==8u){micro.state.z=1.0;large.state.z=1.0;}
 if(scenario==9u){t=-1.0;c=-1.0;obstacle.z=-1.0;}
 if(scenario==10u){obstacle.w=2.0;t=2.0;c=2.0;}
 if(scenario==11u){large.state.y=0.0;}
 let frame=WaveFrame(large,micro);let h=0.001;
 let v=water_micro_coupled_sample(p,quality,0.04,frame,obstacle,t,c);
 let xp=water_micro_coupled_sample(p+vec2<f32>(h,0.0),quality,0.04,frame,obstacle,t,c);
 let xm=water_micro_coupled_sample(p-vec2<f32>(h,0.0),quality,0.04,frame,obstacle,t,c);
 let yp=water_micro_coupled_sample(p+vec2<f32>(0.0,h),quality,0.04,frame,obstacle,t,c);
 let ym=water_micro_coupled_sample(p-vec2<f32>(0.0,h),quality,0.04,frame,obstacle,t,c);
 let dx=(xp.wave-xm.wave)/(2.0*h);let dy=(yp.wave-ym.wave)/(2.0*h);
 result[i*5u]=vec4<f32>(v.wave,0.0);result[i*5u+1u]=vec4<f32>(v.curvature,0.0);
 result[i*5u+2u]=vec4<f32>(dx.z-v.wave.x,dy.z-v.wave.y,dx.x-v.curvature.x,dx.y-v.curvature.y);
 result[i*5u+3u]=vec4<f32>(dy.x-v.curvature.y,dy.y-v.curvature.z,0.0,0.0);
 let baseline=water_micro_sample_controlled(p,quality,0.04,micro);
 result[i*5u+4u]=vec4<f32>(v.wave-baseline.wave,length(v.curvature-baseline.curvature));
}
"#
    );
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("controlled spectrum"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &shader,
        entry_point: Some("probe"),
        compilation_options: Default::default(),
        cache: None,
    });
    let bytes = 96 * 5 * 16;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: bytes,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: bytes,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: output.as_entire_binding(),
        }],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(96, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, bytes);
    queue.submit([encoder.finish()]);
    readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("controlled readback"));
    device.poll(wgpu::PollType::wait_indefinitely()).expect("GPU completion");
    let mapped = readback.get_mapped_range(..).expect("mapped spectrum");
    let samples = crate::readback::f32x4s(&mapped);
    let expected: Vec<Vec<f64>> = fixture("gpu_oracle.csv")
        .lines()
        .map(|l| l.split(',').map(|v| v.parse().expect("oracle number")).collect())
        .collect();
    let mut max_error = 0.0_f32;
    for i in 0..96 {
        let w = samples[i * 5];
        let h = samples[i * 5 + 1];
        for (actual, target) in [w[2], w[0], w[1], h[0], h[1], h[2]].into_iter().zip(&expected[i]) {
            assert!((actual as f64 - target).abs() < 0.0005, "oracle {i}: {actual} vs {target}");
        }
        for row in &samples[i * 5..i * 5 + 5] {
            assert!(row.iter().all(|v| v.is_finite()), "nonfinite {i}");
        }
        for row in &samples[i * 5 + 2..i * 5 + 4] {
            for v in row {
                max_error = max_error.max(v.abs());
            }
            assert!(row.iter().all(|v| v.abs() < 0.006), "derivative {i}: {row:?}");
        }
        if matches!(i / 8, 0 | 1 | 9) {
            assert_eq!(samples[i * 5 + 4], [0.; 4], "baseline {i}");
        }
        if matches!(i / 8, 2 | 3) {
            assert_eq!(samples[i * 5], [0.; 4]);
            assert_eq!(samples[i * 5 + 1], [0.; 4]);
        }
    }
    eprintln!("water_coupling GPU: 96 cases, max derivative residual {max_error}");
    drop(mapped);
    readback.unmap();
}

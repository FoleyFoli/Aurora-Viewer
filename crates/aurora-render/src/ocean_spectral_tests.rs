//! Production FFT/mip generation and runtime mode dispatch.
use wgpu::util::DeviceExt;
#[test]
fn water_ocean_spectral_admission_and_shader() {
    let mode = crate::OceanCompare::parse(Some("spectral"));
    assert_eq!(mode, crate::OceanCompare::Spectral);
    assert_eq!(mode.uniform(true), [0.; 4]);
    for length in [0.5, 1., 2.] {
        assert_eq!(mode.gain_uniform(true, true, length), [7., 1., 0., 0.]);
    }
    for length in [f32::NAN, f32::INFINITY, 0., 2.01] {
        assert_eq!(mode.gain_uniform(true, true, length), [0.; 4]);
    }
    assert_eq!(mode.gain_uniform(false, true, 1.), [0.; 4]);
    assert_eq!(mode.gain_uniform(true, false, 1.), [0.; 4]);
    let source = crate::COMMON_SHADER.replace("\r\n", "\n");
    let crlf = source.replace("\n", "\r\n").replace("\r\n", "\n");
    assert_eq!(source, crlf, "native source extraction parity");
    let shader = include_str!("shaders/ocean_spectral_build.wgsl");
    let module = naga::front::wgsl::parse_str(shader).unwrap();
    naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
        .validate(&module)
        .unwrap();
}

fn spectral_probe(entry: &str) -> String {
    let common = crate::COMMON_SHADER.replace("\r\n", "\n");
    let weights = crate::ocean_test_kernel();
    let load = &common[common.find("fn ocean_support_load(").unwrap()..common.find("// Dedicated history uses").unwrap()];
    format!(
        "{}
{}
{}
{}
{}",
        r#"
struct Frame { camera_pos:vec4<f32> }
struct Family { rotations:vec4<f32>,state:vec4<f32> }
struct Wave { macro_wave:Family,micro_wave:Family }
struct Fx { area:vec4<f32>,caustic_center:vec4<f32>,wave_frame:Wave,ocean_compare:vec4<f32> }
struct Controls { wave:Wave, params:vec4<f32> }
var<private> frame:Frame;
var<private> water_fx:Fx;
@group(0) @binding(0) var ocean_support:texture_2d<f32>;
@group(0) @binding(1) var<storage,read> ocean_field:array<vec4<f32>>;
@group(0) @binding(2) var<storage,read_write> result:array<vec4<f32>>;
@group(0) @binding(3) var water_ground:texture_2d<f32>;
@group(0) @binding(4) var<uniform> controls:Controls;
fn water_fx_on(bit:u32)->bool{return (u32(controls.params.y)&bit)!=0u;}
fn water_fx_bed(p:vec2<f32>)->vec2<f32>{return vec2<f32>(0.0,20.0);}
"#,
        weights,
        load,
        include_str!("shaders/ocean_distant.wgsl"),
        entry
    )
}

#[test]
fn water_ocean_spectral_runtime_mips() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    eprintln!("spectral GPU {:?}", adapter.get_info());
    let source = spectral_probe(
        r#"
@compute @workgroup_size(1) fn main(@builtin(global_invocation_id) id:vec3<u32>){
 frame.camera_pos=vec4<f32>(0.0);water_fx.area=vec4<f32>(0.0,0.0,1024.0,0.0);
 water_fx.caustic_center=vec4<f32>(0.0,0.0,controls.params.x,0.0);water_fx.wave_frame=controls.wave;
 let r=array<f32,8>(64.0,128.0,128.125,192.0,256.0,640.0,800.0,1024.0)[id.x/7u];
 let fp=array<f32,7>(1.0,3.0,12.0,24.0,48.0,96.0,192.0)[id.x%7u];
 let p=vec2<f32>(r,select(0.375,0.0,r<=128.0));
 water_fx.ocean_compare=vec4<f32>(controls.params.z,controls.params.w,0.0,0.0);
 var variance=0.0;let normal=ocean_spectral_surface(p,20.0,fp,vec2<f32>(fp,0.0),vec2<f32>(0.0,1.0),mat2x3<f32>(),&variance).xyz;let horizontal_variance=variance;let geometry=ocean_visible_displacement(p,20.0);
 let raw=ocean_spectral_band(p,0.0);let wrap=ocean_spectral_endpoint(p,vec2<f32>(1.0,0.0),0.0);
 let wrap2=ocean_spectral_endpoint(p+vec2<f32>(256.0*controls.params.x,0.0),vec2<f32>(1.0,0.0),0.0);
 result[id.x*8u]=vec4<f32>(normal,fp);result[id.x*8u+1u]=vec4<f32>(ocean_spectral_surface(p,20.0,fp,vec2<f32>(1.0,0.0),vec2<f32>(0.0,fp),mat2x3<f32>(),&variance).xyz,r);
 result[id.x*8u+2u]=vec4<f32>(geometry,0.0);result[id.x*8u+3u]=vec4<f32>(geometry,0.0);
 result[id.x*8u+4u]=vec4<f32>(raw.field.d,horizontal_variance);result[id.x*8u+5u]=vec4<f32>(wrap.field.d-wrap2.field.d,variance);
 let exact=ocean_band_sample(p,0u);
 result[id.x*8u+6u]=vec4<f32>(raw.field.d-exact.d,0.0);result[id.x*8u+7u]=vec4<f32>(raw.field.dx-exact.dx,0.0);
}
"#,
    );
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("spectral runtime packed probe"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &shader,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let size = 56 * 8 * 16;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut physical = crate::ocean::OceanGpu::new(&device);
    physical.enable_distant(true);
    physical.spectral.enabled = true;
    let mut water = crate::water_effects::WaterGpu::new(&device, 128);
    let ground = crate::WaterGround {
        extent: 1024.,
        origin: [0.; 2],
        heights: (0..4096)
            .map(|i| [0., if i % 64 < 12 { 20. } else { 21. }])
            .collect::<Vec<_>>()
            .into(),
        ocean_support: Some(std::sync::Arc::new(crate::ocean_support::Support {
            origin: [-384.; 2],
            controls: vec![[20., 1.]; 384 * 384].into(),
        })),
        ocean_far_support: Some(std::sync::Arc::new(crate::ocean_support_far::FarSupport {
            origin: [-768.; 2],
            controls: vec![[20., 1.]; 192 * 192].into(),
            ledger: Default::default(),
        })),
        ..Default::default()
    };
    let mut changed = 0;
    let mut directional = [0.0f64; 2];
    let mut max_d = 0.0f32;
    let mut max_dx = 0.0f32;
    // Repeat case 12 with only the far support texture metadata changed.
    // Capture A/B at identical source, phase, footprints and rotations past 640 m.
    let mut withdrawn_legacy = Vec::new();
    let mut withdrawn_spectral = Vec::new();
    for (case, far_present) in (0..16).map(|case| (case, case != 12)).chain([(12, true)]) {
        let length = if case == 14 { 1. } else { [0.5, 1., 2.][case % 3] };
        let amplitude = if case >= 9 { 1. } else { [0., 1., 2.][case / 3 % 3] };
        let settings = crate::WaterEffects {
            experimental_ocean: true,
            ocean_swell_length: length,
            ocean_choppiness: if (6..=8).contains(&case) { 2. } else { 1. },
            macro_amplitude: amplitude,
            micro_amplitude: amplitude,
            ..Default::default()
        };
        let mut wave = settings.resolved_wave_frame(8.);
        wave.macro_wave.rotations = if case == 3 || case == 6 {
            [1., 0., 1., 0.]
        } else if case == 13 {
            [0.8, 0.6, 0.8, 0.6]
        } else {
            [0.8, 0.6, 0.6, -0.8]
        };
        wave.macro_wave.state[2] = [0., 0.37, 1.][case % 3];
        wave.micro_wave = wave.macro_wave;
        let settings = crate::WaterEffects {
            wave_frame: Some(wave),
            ..settings
        };
        physical.prepare(&queue, settings, 8.);
        let ground_case = crate::WaterGround {
            ocean_far_support: if far_present { ground.ocean_far_support.clone() } else { None },
            ..ground.clone()
        };
        water.prepare(&device, &queue, settings, 8., glam::Vec2::ZERO, &ground_case, &[], &[]);
        let flags = if case == 9 {
            0.
        } else if case == 10 {
            1.
        } else if case == 14 {
            2048.
        } else {
            2049.
        };
        let mut baseline = Vec::new();
        let mut case_changed = 0;
        for mode in [0., 7.] {
            let params = [length, flags, mode, if case == 15 { 0. } else { 1. }];
            let mut data = bytemuck::bytes_of(&wave).to_vec();
            data.extend_from_slice(bytemuck::cast_slice(&params));
            let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: &data,
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &pipeline.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&water.support_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: physical.buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: output.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(&water.ground_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: uniform.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 40,
                        resource: wgpu::BindingResource::TextureView(&physical.spectral.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 41,
                        resource: wgpu::BindingResource::Sampler(&physical.spectral.sampler),
                    },
                ],
            });
            let mut encoder = device.create_command_encoder(&Default::default());
            physical.encode(&mut encoder);
            {
                let mut pass = encoder.begin_compute_pass(&Default::default());
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, &group, &[]);
                pass.dispatch_workgroups(56, 1, 1);
            }
            encoder.copy_buffer_to_buffer(&output, 0, &read, 0, size);
            queue.submit([encoder.finish()]);
            read.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            let mapped = read.get_mapped_range(..).unwrap();
            let values = crate::readback::f32x4s(&mapped);
            assert_eq!(values.len(), 56 * 8, "bounded dispatched output");
            assert!(
                values.iter().flatten().all(|x| x.is_finite()),
                "nonfinite runtime mode{mode} case{case}"
            );
            if case == 12 {
                // Only the two farthest radii. The far-geometry term is identically
                // zero here, so these samples isolate the global optical mode switch.
                let far_normals = values
                    .as_chunks::<8>()
                    .0
                    .iter()
                    .filter(|v| v[1][3] >= 800.)
                    .flat_map(|v| [glam::Vec3::from_slice(&v[0]), glam::Vec3::from_slice(&v[1])])
                    .collect::<Vec<_>>();
                assert_eq!(far_normals.len(), 28);
                match (far_present, mode == 7.) {
                    (false, false) => withdrawn_legacy = far_normals,
                    (false, true) => withdrawn_spectral = far_normals,
                    (true, true) => {
                        assert_eq!(withdrawn_spectral.len(), far_normals.len());
                        assert_eq!(withdrawn_legacy.len(), far_normals.len());
                        let mut squared = 0_f64;
                        for ((bound, stable), legacy) in far_normals.iter().zip(&withdrawn_spectral).zip(&withdrawn_legacy) {
                            assert_eq!(bound.to_array().map(f32::to_bits), stable.to_array().map(f32::to_bits));
                            squared += f64::from(bound.distance_squared(*legacy));
                        }
                        let rms = (squared / far_normals.len() as f64).sqrt();
                        assert!(rms > 0., "the legacy mode switch must change this fixture");
                        eprintln!(
                            "far support withdrawal: {} optical normals at 800/1024 m; legacy jump RMS={rms:.9}, retained spectral RMS=0",
                            far_normals.len()
                        );
                    }
                    (true, false) => {}
                }
            }
            if mode == 0. {
                baseline = values.clone();
                drop(mapped);
                read.unmap();
                continue;
            }
            for (i, v) in values.as_chunks::<8>().0.iter().enumerate() {
                assert!(v.iter().flatten().all(|x| x.is_finite()), "nonfinite case{case} sample{i}");
                assert_eq!(
                    baseline[i * 8 + 2].map(f32::to_bits),
                    v[2].map(f32::to_bits),
                    "geometry case{case} sample{i}"
                );
                max_d = max_d.max(v[6][..3].iter().fold(0.0f32, |m, x| m.max(x.abs())));
                max_dx = max_dx.max(v[7][..3].iter().fold(0.0f32, |m, x| m.max(x.abs())));
                let fp = v[0][3];
                let r = v[1][3];
                assert!(v[4][3] >= 0.0 && v[5][3] >= 0.0);
                if r <= 128. || amplitude == 0. || flags != 2049. || case == 15 {
                    assert_eq!([v[4][3], v[5][3]], [0.; 2], "inactive variance case{case} r={r}");
                }
                if case == 12 && r >= 800. && fp >= 48. {
                    assert!(v[4][3] > 0. && v[5][3] > 0., "subpixel slopes must survive in both footprint axes");
                }
                if r >= 640. && (24. ..=96.).contains(&fp) && (case == 3 || case == 6) {
                    for (sum, value) in directional.iter_mut().zip(&v[..2]) {
                        *sum += f64::from(value[0] * value[0] + value[1] * value[1]);
                    }
                }
                if r <= 128. || amplitude == 0. || flags != 2049. || case == 15 {
                    assert_eq!(
                        baseline[i * 8][..3].iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                        v[0][..3].iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                        "identity case{case} sample{i}"
                    );
                }
                assert!(v[5][..3].iter().all(|x| x.abs() < 0.000001), "periodic wrap case{case} sample{i}");
                if r >= 640. && fp >= 24. && baseline[i * 8][..3] != v[0][..3] {
                    changed += 1;
                    case_changed += 1;
                }
            }
            drop(mapped);
            read.unmap();
        }
        if flags == 2049. && amplitude > 0. && case != 15 {
            assert!(
                case_changed > 0,
                "nonvacuous far continuation case{case} length{length} amplitude{amplitude}"
            );
        } else {
            assert_eq!(case_changed, 0, "inactive far continuation case{case}");
        }
        eprintln!("spectral case{case} length={length} amplitude={amplitude} flags={flags} changed_far={case_changed}");
    }
    eprintln!(
        "spectral directional aggregated normal XY squared aligned={} perpendicular={}",
        directional[0], directional[1]
    );
    assert!(
        directional[1] > directional[0],
        "directional footprint must retain more transverse slopes"
    );
    eprintln!("spectral bilinear half-vs-production cubic max displacement={max_d} max dx={max_dx}");
    assert!(changed > 0, "actual evolved long pack must change active far optical normals");
    eprintln!("spectral: 17 runtime dispatch pairs x56 samples =1904 invocations, changed far normals={changed}; one probe pipeline");
}

fn half_value(bits: u16) -> f32 {
    let sign = if bits & 0x8000 != 0 { -1.0 } else { 1.0 };
    let e = i32::from((bits >> 10) & 31);
    let f = f32::from(bits & 1023);
    if e == 0 {
        sign * f * 2.0f32.powi(-24)
    } else {
        sign * (1.0 + f / 1024.0) * 2.0f32.powi(e - 15)
    }
}
#[test]
fn water_ocean_spectral_constant_and_half_mips_gpu() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    let mut max_error = 0.0f32;
    for constant in [true, false] {
        let mut data = vec![[0.0f32; 4]; 128 * 128 * 7];
        for y in 0..128 {
            for x in 0..128 {
                let h = if constant {
                    0.25
                } else {
                    (std::f32::consts::TAU * (x as f32 * 7.0 + y as f32 * 3.0) / 128.0).sin() * 1.8
                };
                data[y * 128 + x][0] = h;
                data[y * 128 + x + 16384][0] = h * if constant { 0.5 } else { 1.3 };
                data[y * 128 + x + 32768][0] = h * if constant { -0.25 } else { -1.3 };
            }
        }
        let field = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&data),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let mut params = [0.0f32; 20];
        params[16] = 0.5;
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let mut spectral = crate::ocean_spectral::Spectral::new(&device, &field, &uniform);
        spectral.enabled = true;
        let read = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 128 * 256 * 3 * 8,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        spectral.encode(&mut encoder);
        let mut offset = 0u64;
        for mip in 0..8 {
            let n = 128u32 >> mip;
            let row = (n * 8).div_ceil(256) * 256;
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture: &spectral.texture,
                    mip_level: mip,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &read,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset,
                        bytes_per_row: Some(row),
                        rows_per_image: Some(n),
                    },
                },
                wgpu::Extent3d {
                    width: n,
                    height: n,
                    depth_or_array_layers: 3,
                },
            );
            offset += u64::from(row * n * 3);
        }
        queue.submit([encoder.finish()]);
        read.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let mapped = read.get_mapped_range(..).unwrap();
        let mut reference = vec![[[0.0f32; 3]; 3]; 16384];
        let w = [1.0 / 6.0, 4.0 / 6.0, 1.0 / 6.0];
        let g = [-0.5, 0.0, 0.5];
        for y in 0..128i32 {
            for x in 0..128i32 {
                for j in 0..3 {
                    for i in 0..3 {
                        let index = ((y + j - 1).rem_euclid(128) * 128 + (x + i - 1).rem_euclid(128)) as usize;
                        let v = [data[index + 16384][0], data[index + 32768][0], data[index][0]];
                        for (k, value) in v.iter().enumerate() {
                            reference[(y * 128 + x) as usize][0][k] += value * w[i as usize] * w[j as usize];
                            reference[(y * 128 + x) as usize][1][k] += value * g[i as usize] * w[j as usize];
                            reference[(y * 128 + x) as usize][2][k] += value * w[i as usize] * g[j as usize];
                        }
                    }
                }
            }
        }
        if !constant {
            let kx = std::f64::consts::TAU * 7.0 / 128.0;
            let ky = std::f64::consts::TAU * 3.0 / 128.0;
            let bx = (2.0 + kx.cos()) / 3.0;
            let by = (2.0 + ky.cos()) / 3.0;
            let mut fourier_error = 0.0f64;
            for (i, sample) in reference.iter().enumerate() {
                let theta = kx * (i % 128) as f64 + ky * (i / 128) as f64;
                let z = [
                    1.8 * theta.sin() * bx * by,
                    1.8 * theta.cos() * kx.sin() * by,
                    1.8 * theta.cos() * ky.sin() * bx,
                ];
                for (layer, expected_z) in z.iter().enumerate() {
                    for (k, factor) in [1.3, -1.3, 1.0].iter().enumerate() {
                        fourier_error = fourier_error.max((f64::from(sample[layer][k]) - expected_z * factor).abs());
                    }
                }
            }
            // f32 phase construction at <=20pi: conservative32-ULP input reserve.
            assert!(fourier_error < 0.00002, "analytic Fourier/cubic lattice error{fourier_error}");
            eprintln!("spectral analytic Fourier vs f32 cubic lattice max={fourier_error}");
        }
        // The coarsest level covers the whole sinusoid. Its mean slope
        // vanishes, but its second moment must survive the mip chain.
        let mean_slope_square = reference.iter().map(|s| s[1][2] * s[1][2] + s[2][2] * s[2][2]).sum::<f32>() / reference.len() as f32;
        offset = 0;
        for mip in 0..8 {
            let n = 128usize >> mip;
            let row = (n * 8).div_ceil(256) * 256;
            if mip == 7 {
                let b = offset as usize + 6;
                let moment = half_value(u16::from_le_bytes([mapped[b], mapped[b + 1]]));
                assert!(
                    (moment - mean_slope_square).abs() <= 0.008 * mean_slope_square + 1e-7,
                    "terminal slope second moment: measured={moment} expected={mean_slope_square}"
                );
            }
            let mut level_error = 0.0f32;
            for (index, sample) in reference.iter().enumerate() {
                let y = index / n;
                let x = index % n;
                for (layer, components) in sample.iter().enumerate() {
                    for (k, expected) in components.iter().enumerate() {
                        let b = offset as usize + layer * row * n + y * row + x * 8 + k * 2;
                        let value = half_value(u16::from_le_bytes([mapped[b], mapped[b + 1]]));
                        level_error = level_error.max((value - expected).abs());
                        if constant {
                            assert!(
                                (value - expected).abs() < 0.000001,
                                "constant mip{mip} layer{layer} value{value} expected{expected}"
                            );
                        }
                    }
                }
            }
            // Storage conversion may truncate: <=2^-10 relative per store.
            // Averaging is convex; L-infinity error accumulates by at most one
            // base-amplitude ULP per level, plus the f32 stencil reserve.
            let half_bound = 2.34 * (mip + 1) as f32 / 1024.0 + 0.000001;
            assert!(level_error <= half_bound, "half mip{mip} error{level_error} bound{half_bound}");
            max_error = max_error.max(level_error);
            eprintln!("spectral constant={constant} mip={mip} raw-f32-oracle error={level_error}");
            offset += (row * n * 3) as u64;
            if n > 1 {
                let mut next = vec![[[0.0f32; 3]; 3]; n * n / 4];
                for y in 0..n / 2 {
                    for x in 0..n / 2 {
                        for layer in 0..3 {
                            for k in 0..3 {
                                next[y * (n / 2) + x][layer][k] = (reference[(2 * y) * n + 2 * x][layer][k]
                                    + reference[(2 * y) * n + 2 * x + 1][layer][k]
                                    + reference[(2 * y + 1) * n + 2 * x][layer][k]
                                    + reference[(2 * y + 1) * n + 2 * x + 1][layer][k])
                                    * 0.25;
                            }
                        }
                    }
                }
                reference = next;
            }
        }
        drop(mapped);
        read.unmap();
    }
    eprintln!("spectral all-level half quantization max={max_error}");
}

#[path = "ocean_spectral_ensemble_tests.rs"]
mod ensemble;

#[test]
fn water_ocean_micro_slope_mips_with_and_without_broad_admission() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    let kx = std::f32::consts::TAU * 16.0 / 128.0;
    let ky = std::f32::consts::TAU * 3.0 / 128.0;
    let amplitude = 0.012;
    let mut field = vec![[0.0f32; 4]; 7 * 16384];
    for i in 0..16384 {
        field[i][0] = 0.5;
        field[3 * 16384 + i][0] = amplitude * (kx * (i % 128) as f32 + ky * (i / 128) as f32).sin();
    }
    let input = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&field),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&[1.0f32, 0., 1., 0., 0., 1., 0., 0., 1., 0., 1., 0., 0., 1., 0., 0., 1., 1., 0., 0.]),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    let mut spectral = crate::ocean_spectral::Spectral::new(&device, &input, &uniform);
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: crate::readback::readback_size(24 * 2 + 4 * 16),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let source = spectral_probe(
        r#"
@compute @workgroup_size(1)
fn main(@builtin(global_invocation_id) id:vec3u) {
    water_fx.wave_frame=controls.wave;
    var axes=vec2f(0.05,0.05);
    if(id.x==1u){axes=vec2f(1.0,0.1);}
    if(id.x==2u){axes=vec2f(0.1,1.0);}
    var sum=vec4f(0.0);
    // Eight native points span one full cycle in x. Sum signed phase correlation,
    // retained slope power and unresolved variance separately.
    for(var i=0u;i<8u;i++){
        let p=vec2f(f32(i)*0.25,0.0);
        let wind=ocean_wind_pixel(p,vec2f(axes.x,0.0),vec2f(0.0,axes.y),select(1.0,0.0,id.x==3u));
        let slope=vec2f(wind.tangents[0].z,wind.tangents[1].z);
        let exact=ocean_band_sample(p,1u);
        let original=OCEAN_RIPPLE_GAIN*vec2f(exact.dx.z,exact.dy.z);
        sum+=vec4f(dot(original,slope),dot(slope,slope),wind.variance,dot(original,original));
    }
    result[id.x]=sum/8.0;
}
"#,
    );
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("wind ripple footprint regression"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &shader,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let samples = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let layout = pipeline.get_bind_group_layout(0);
    let bindings = [
        (1, input.as_entire_binding()),
        (2, samples.as_entire_binding()),
        (4, uniform.as_entire_binding()),
        (40, wgpu::BindingResource::TextureView(&spectral.view)),
        (41, wgpu::BindingResource::Sampler(&spectral.sampler)),
    ]
    .map(|(binding, resource)| wgpu::BindGroupEntry { binding, resource });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &layout,
        entries: &bindings,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    for (case, broad_enabled) in [false, true].into_iter().enumerate() {
        spectral.enabled = broad_enabled;
        spectral.encode(&mut encoder);
        for (i, (layer, mip)) in [(0, 0), (3, 0), (3, 7)].into_iter().enumerate() {
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture: &spectral.texture,
                    mip_level: mip,
                    origin: wgpu::Origin3d { x: 0, y: 0, z: layer },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &read,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: (case * 24 + i * 8) as u64,
                        ..Default::default()
                    },
                },
                wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
            );
        }
    }
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(4, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&samples, 0, &read, 48, 64);
    queue.submit([encoder.finish()]);
    read.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let map = read.get_mapped_range(..).unwrap();
    // The cubic derivative at integer coordinates has Fourier response i·sin(k).
    // Averaging the squared derivative over this complete sinusoid divides it by two.
    let scale = amplitude * 4.0 * 16.0;
    let dx = scale * kx.sin() * (2.0 + ky.cos()) / 3.0;
    let dy = scale * ky.sin() * (2.0 + kx.cos()) / 3.0;
    let moment = dx * dx + dy * dy;
    for (case, bytes) in map[..48].chunks_exact(24).enumerate() {
        let decode = |i: usize| half_value(u16::from_le_bytes([bytes[2 * i], bytes[2 * i + 1]]));
        assert_eq!(decode(2), if case == 0 { 0.0 } else { 0.5 }, "broad generation gate");
        for (i, expected) in [dx, dy, moment, 0.0, 0.0, 0.0, 0.5 * moment].into_iter().enumerate() {
            assert!((decode(i + 4) - expected).abs() < 0.00002 + 0.008 * expected.abs());
        }
    }
    let responses = crate::readback::f32x4s(&map[48..]);
    let raw = responses[0][3];
    assert!(raw > 1e-5 && responses.iter().flatten().all(|v| v.is_finite()));
    for (i, row) in responses.iter().enumerate() {
        // Filtering redistributes the same energy between the slope and its unresolved variance.
        let mask = if i == 3 { 0.0 } else { 1.0 };
        assert!(row[2] >= 0.0 && ((row[1] + row[2]) / raw - mask).abs() < 0.015);
    }
    let near = responses[0][0] / raw;
    let along = responses[1][0] / raw;
    let across = responses[2][0] / raw;
    eprintln!("signed micro slope response: near={near:.4}, longitudinal={along:.4}, transverse={across:.4}");
    assert!((near - 1.0).abs() < 1e-5);
    assert!(
        (0.54..0.72).contains(&along) && (0.95..1.01).contains(&across),
        "retained signed slopes: near={near}, along={along}, across={across}"
    );
    assert_eq!(&responses[3][..3], &[0.0; 3]);
}

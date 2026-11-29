//! Offline horizon comparison: production evolved/packed FFT, runtime controls.
use wgpu::util::DeviceExt;

#[test]
fn water_ocean_horizon_coefficients_and_admission() {
    use crate::OceanCompare;
    let mode = OceanCompare::Horizon;
    assert_eq!(mode.uniform(true), [0.; 4]);
    assert_eq!(mode.requested_gain(), 1.);
    for length in [0.5, 1., 2.] {
        assert_eq!(mode.gain_uniform(true, true, length), [6., 1., 0., 0.]);
        assert_eq!(mode.gain_uniform(false, true, length), [0.; 4]);
        assert_eq!(mode.gain_uniform(true, false, length), [0.; 4]);
        for f in 0..241 {
            let fp = f as f64 / 10.;
            let smooth = |a: f64, b: f64, x: f64| {
                let t = ((x - a) / (b - a)).clamp(0., 1.);
                t * t * (3. - 2. * t)
            };
            let broad = 1. - smooth(2.25 * f64::from(length), 4.5 * f64::from(length), fp);
            let long = 1. - smooth(6., 12., fp);
            for lambda in 0..201 {
                let pack = smooth(24., 40., lambda as f64);
                for ramp in [0., 0.5, 1.] {
                    let weight = broad + pack * (long - broad).max(0.) * ramp;
                    assert!((0. ..=1.).contains(&weight));
                }
            }
        }
    }
    for length in [f32::NAN, f32::INFINITY, 0., 2.01] {
        assert_eq!(mode.gain_uniform(true, true, length), [0.; 4]);
    }
}

#[test]
fn water_ocean_horizon_gpu_runtime_packed_continuation() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    eprintln!("horizon GPU {:?}", adapter.get_info());
    let common = crate::COMMON_SHADER.replace("\r\n", "\n");
    let weights = crate::ocean_test_kernel();
    let load = &common[common.find("fn ocean_support_load(").unwrap()..common.find("// Dedicated history uses").unwrap()];
    let source = format!(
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
        r#"
@compute @workgroup_size(1) fn main(@builtin(global_invocation_id) id:vec3<u32>){
 frame.camera_pos=vec4<f32>(0.0);water_fx.area=vec4<f32>(0.0,0.0,1024.0,0.0);
 water_fx.caustic_center=vec4<f32>(0.0,0.0,controls.params.x,0.0);water_fx.wave_frame=controls.wave;
 let r=array<f32,8>(64.0,128.0,128.125,192.0,256.0,640.0,800.0,1024.0)[id.x/7u];
 let fp=array<f32,7>(3.0,6.0,7.5,9.0,11.9,12.0,24.0)[id.x%7u];
 let p=vec2<f32>(r,select(0.375,0.0,r<=128.0));
 water_fx.ocean_compare=vec4<f32>(controls.params.z,1.0,0.0,0.0);
 let normal=ocean_visible_optical_normal(p,20.0,fp);let geometry=ocean_visible_displacement(p,20.0);
 let delta=ocean_horizon_delta(p,20.0,fp);
 let old=ocean_distant_envelope(p,128.0,256.0);let shore=ocean_shore_sample(p,20.0);
 let missing=max(1.0-smoothstep(6.0,12.0,fp)-ocean_optical_weight(0u,fp),0.0);
 let s=ocean_long_sample(p);
 let w=missing*(1.0-old.x)*shore.x;
 let wg=missing*(-old.yz*shore.x+(1.0-old.x)*shore.yz);
 let expected=ocean_sample_scale(s,vec3<f32>(w,wg));
 let plus=ocean_horizon_delta(p+vec2<f32>(0.03125,0.0),20.0,fp);
 let minus=ocean_horizon_delta(p-vec2<f32>(0.03125,0.0),20.0,fp);
 let yp=ocean_horizon_delta(p+vec2<f32>(0.0,0.0625),20.0,fp);
 let ym=ocean_horizon_delta(p-vec2<f32>(0.0,0.0625),20.0,fp);
 let yp2=ocean_horizon_delta(p+vec2<f32>(0.0,0.125),20.0,fp);
 let ym2=ocean_horizon_delta(p-vec2<f32>(0.0,0.125),20.0,fp);
 result[id.x*8u]=vec4<f32>(normal,fp);result[id.x*8u+1u]=vec4<f32>(normal,r);
 result[id.x*8u+2u]=vec4<f32>(geometry,0.0);result[id.x*8u+3u]=vec4<f32>(geometry,0.0);
 result[id.x*8u+4u]=vec4<f32>(delta.dx,delta.d.z);
 result[id.x*8u+5u]=vec4<f32>(expected.dx,expected.d.z);
 result[id.x*8u+6u]=vec4<f32>((plus.d-minus.d)/0.0625,0.0);
 result[id.x*8u+7u]=vec4<f32>(delta.dy-(-yp2.d+8.0*yp.d-8.0*ym.d+ym2.d)/0.75,0.0);
}
"#
    );
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("horizon runtime packed probe"),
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
    for case in 0..15 {
        let length = if case == 14 { 1. } else { [0.5, 1., 2.][case % 3] };
        let amplitude = if case >= 9 { 1. } else { [0., 1., 2.][case / 3 % 3] };
        let settings = crate::WaterEffects {
            experimental_ocean: true,
            ocean_swell_length: length,
            macro_amplitude: amplitude,
            micro_amplitude: amplitude,
            ..Default::default()
        };
        let mut wave = settings.resolved_wave_frame(8.);
        wave.macro_wave.rotations = [0.8, 0.6, 0.6, -0.8];
        wave.macro_wave.state[2] = [0., 0.37, 1.][case % 3];
        wave.micro_wave = wave.macro_wave;
        let settings = crate::WaterEffects {
            wave_frame: Some(wave),
            ..settings
        };
        physical.prepare(&queue, settings, 8.);
        let ground_case = crate::WaterGround {
            ocean_far_support: if case == 12 { None } else { ground.ocean_far_support.clone() },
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
        for mode in [0., 6.] {
            let params = [length, flags, mode, 0.];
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
                let fp = v[0][3];
                let r = v[1][3];
                // Both endpoint weights are one below the broad cutoff and
                // zero above the long cutoff. The 9 m wind-sea shoulder makes
                // the two transitions distinct even at double swell length.
                if r <= 128. || fp <= 2.25 * length || fp >= 12. || amplitude == 0. || flags != 2049. || case == 12 {
                    assert_eq!(
                        baseline[i * 8][..3].iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                        v[0][..3].iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                        "identity case{case} sample{i}"
                    );
                }
                if flags == 2049. && case != 12 {
                    for (a, b) in v[4].iter().zip(v[5].iter()) {
                        assert!((a - b).abs() < 1e-7, "residual case{case} sample{i}");
                    }
                    for (j, (a, b)) in v[4].iter().zip(v[6].iter()).take(3).enumerate() {
                        assert!((a - b).abs() < 0.00002, "product rule case{case} sample{i} lane{j}: {} {}", a, b);
                    }
                }
                assert!(
                    v[7][..3].iter().all(|x| x.abs() < 0.00002),
                    "Y product rule case{case} sample{i}: {:?}",
                    v[7]
                );
                if r >= 640. && fp > 6. && fp < 12. && baseline[i * 8][..3] != v[0][..3] {
                    changed += 1;
                    case_changed += 1;
                }
            }
            drop(mapped);
            read.unmap();
        }
        if flags == 2049. && case != 12 && amplitude > 0. {
            assert!(
                case_changed > 0,
                "nonvacuous far continuation case{case} length{length} amplitude{amplitude}"
            );
        } else {
            assert_eq!(case_changed, 0, "inactive far continuation case{case}");
        }
        eprintln!("horizon case{case} length={length} amplitude={amplitude} flags={flags} changed_far={case_changed}");
    }
    assert!(changed > 0, "actual evolved long pack must change active far optical normals");
    eprintln!(
        "horizon: 15 runtime cases x2 mode dispatches x56 samples =1680 invocations, changed far normals={changed}; one probe pipeline"
    );
}

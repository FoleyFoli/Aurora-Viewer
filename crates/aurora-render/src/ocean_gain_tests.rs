use crate::pipeline_cache::CachedPipelines;
use std::sync::Arc;
use wgpu::util::DeviceExt;
#[test]
fn water_ocean_gain_gpu_certificate_geometry_and_near_identity() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    eprintln!("distant helper GPU {:?}", adapter.get_info());
    let common = crate::COMMON_SHADER.replace("\r\n", "\n");
    let weights = crate::ocean_test_kernel();
    let load = &common[common.find("fn ocean_support_load(").unwrap()..common.find("// Dedicated history uses").unwrap()];
    let source = format!(
        "{}\n{}\n{}\n{}\n{}",
        r#"
struct Frame { camera_pos:vec4<f32> }
struct Family { rotations:vec4<f32>,state:vec4<f32> }
struct Wave { macro_wave:Family,micro_wave:Family }
struct Fx { area:vec4<f32>,caustic_center:vec4<f32>,wave_frame:Wave,ocean_compare:vec4<f32> }
var<private> frame:Frame;
var<private> water_fx:Fx;
@group(0) @binding(0) var ocean_support:texture_2d<f32>;
@group(0) @binding(1) var<storage,read> ocean_field:array<vec4<f32>>;
@group(0) @binding(2) var<storage,read_write> result:array<vec4<f32>>;
fn water_fx_on(bit:u32)->bool{return true;}
@group(0) @binding(3) var water_ground:texture_2d<f32>;
fn water_fx_bed(p:vec2<f32>)->vec2<f32>{return vec2<f32>(0.0,20.0);}
"#,
        weights,
        load,
        include_str!("shaders/ocean_distant.wgsl"),
        r#"
@compute @workgroup_size(1) fn main(@builtin(global_invocation_id) id:vec3<u32>){
 frame.camera_pos=vec4<f32>(0.0);water_fx.ocean_compare=vec4<f32>(4.0,1.5,0.0,0.0);
 water_fx.caustic_center=vec4<f32>(0.0,0.0,1.0,0.0);
 water_fx.wave_frame.macro_wave=Family(vec4<f32>(1.0,0.0,1.0,0.0),vec4<f32>(0.0,1.0,0.0,0.0));
 let radius=array<f32,6>(128.0,129.0,256.0,400.0,512.0,640.0)[id.x];
 let p=vec2<f32>(radius,0.0);
 let fine=OceanSample(vec3<f32>(0.03125,-0.0625,0.125),vec3<f32>(0.01,0.02,0.03),vec3<f32>(-0.02,0.04,-0.05));
 let g=ocean_distant_geometry(p,20.0,fine);
 let optical=ocean_distant_optical_extra(p,20.0);
 result[id.x*4u]=vec4<f32>(g.d,g.dx.z);
 let plus=ocean_distant_geometry(p+vec2<f32>(0.025,0.0),20.0,fine);
 let minus=ocean_distant_geometry(p-vec2<f32>(0.025,0.0),20.0,fine);
 result[id.x*4u+1u]=vec4<f32>(g.dy,(plus.d.z-minus.d.z)/0.05);
 result[id.x*4u+2u]=vec4<f32>(optical.d,optical.dx.z);
 result[id.x*4u+3u]=vec4<f32>(ocean_far_eligibility(p,20.0),ocean_support_load(1u).y);
}
@compute @workgroup_size(1) fn actual_main(@builtin(global_invocation_id) id:vec3<u32>){
 frame.camera_pos=vec4<f32>(0.0);water_fx.ocean_compare=vec4<f32>(4.0,1.5,0.0,0.0);water_fx.area=vec4<f32>(-10000.0,-10000.0,1.0,0.0);
 water_fx.caustic_center=vec4<f32>(0.0,0.0,1.0,0.0);
 water_fx.wave_frame.macro_wave=Family(vec4<f32>(1.0,0.0,1.0,0.0),vec4<f32>(0.0,1.0,0.0,0.0));water_fx.wave_frame.micro_wave=water_fx.wave_frame.macro_wave;
 let p=vec2<f32>(array<f32,6>(0.0,64.0,128.0,256.0,400.0,512.0)[id.x],0.0);
 result[id.x*4u]=vec4<f32>(ocean_render_displacement(p,20.0),0.0);
 result[id.x*4u+1u]=vec4<f32>(ocean_visible_displacement(p,20.0),0.0);
 result[id.x*4u+2u]=vec4<f32>(ocean_optical_normal(p,20.0,2.0),0.0);
 result[id.x*4u+3u]=vec4<f32>(ocean_visible_optical_normal(p,20.0,2.0),0.0);
}
@compute @workgroup_size(1) fn seam_main(@builtin(global_invocation_id) id:vec3<u32>){
 let uv=array<vec2<f32>,7>(vec2<f32>(0.0,0.5),vec2<f32>(1.0,0.5),vec2<f32>(0.5,0.0),vec2<f32>(0.5,1.0),vec2<f32>(0.0),vec2<f32>(0.5),vec2<f32>(0.0,0.5))[id.x];
 let edges=array<u32,7>(1u,2u,4u,8u,15u,15u,0u)[id.x];
 let p=vec2<f32>(-1.333333,65.33333);
 result[id.x]=vec4<f32>(ocean_seam_source(p,uv,edges),p);
}
override GAIN_TEST_LENGTH:f32=1.0;
override GAIN_TEST_PLATEAU:f32=1.5;
@compute @workgroup_size(8,8) fn clearance_main(@builtin(global_invocation_id) id:vec3<u32>){
 let i=id.y*65u+id.x;if(id.x>=65u || id.y>=65u){return;}
 frame.camera_pos=vec4<f32>(0.0);water_fx.area=vec4<f32>(-10000.0,-10000.0,1.0,0.0);
 water_fx.caustic_center=vec4<f32>(0.0,0.0,GAIN_TEST_LENGTH,2.0);
 water_fx.wave_frame.macro_wave=Family(vec4<f32>(0.8,0.6,0.6,-0.8),vec4<f32>(17.0,2.0,0.37,0.0));
 let local=vec2<f32>(id.xy)*4.0;
 let p=reusable_outer_source(local,vec4<f32>(128.5,-128.5,383.5,127.5),4.0);
 water_fx.ocean_compare=vec4<f32>(0.0);let baseline=ocean_visible_displacement(p,20.0);
 water_fx.ocean_compare=vec4<f32>(4.0,GAIN_TEST_PLATEAU,0.0,0.0);let candidate=ocean_visible_displacement(p,20.0);
 result[i*2u]=vec4<f32>(vec3<f32>(p,20.0)+baseline,0.0);result[i*2u+1u]=vec4<f32>(vec3<f32>(p,20.0)+candidate,ocean_far_eligibility(p,20.0).x);
}
@group(0) @binding(4) var<uniform> identity_controls:vec4<f32>;
@compute @workgroup_size(1) fn identity_main(@builtin(global_invocation_id) id:vec3<u32>){
 frame.camera_pos=vec4<f32>(-32.0,64.0,0.0,0.0);
 water_fx.ocean_compare=identity_controls;
 water_fx.caustic_center=vec4<f32>(0.0,0.0,1.0,2.0);
 water_fx.wave_frame.macro_wave=Family(vec4<f32>(0.8,0.6,0.6,-0.8),vec4<f32>(17.0,2.0,0.37,0.0));
 let r=array<f32,14>(0.0,64.0,128.0,128.125,160.0,192.0,255.875,256.0,400.0,448.0,512.0,600.0,639.875,640.0)[id.x];
 let p=frame.camera_pos.xy+vec2<f32>(-0.8,0.6)*r;
 let fine=OceanSample(vec3<f32>(0.03125,-0.0625,0.125),vec3<f32>(0.01,0.02,0.03),vec3<f32>(-0.02,0.04,-0.05));
 let g=ocean_distant_geometry(p,20.0,fine);let o=ocean_distant_optical_extra(p,20.0);
 result[id.x*6u]=vec4<f32>(g.d,0.0);result[id.x*6u+1u]=vec4<f32>(g.dx,0.0);result[id.x*6u+2u]=vec4<f32>(g.dy,0.0);
 result[id.x*6u+3u]=vec4<f32>(o.d,0.0);result[id.x*6u+4u]=vec4<f32>(o.dx,0.0);result[id.x*6u+5u]=vec4<f32>(o.dy,0.0);
}
@compute @workgroup_size(1) fn dual_baseline_main(@builtin(global_invocation_id) id:vec3<u32>){
 frame.camera_pos=vec4<f32>(-32.0,64.0,0.0,0.0);water_fx.ocean_compare=vec4<f32>(0.0);
 water_fx.caustic_center=vec4<f32>(0.0,0.0,1.0,2.0);
 water_fx.wave_frame.macro_wave=Family(vec4<f32>(0.8,0.6,0.6,-0.8),vec4<f32>(17.0,2.0,0.37,0.0));
 let r=array<f32,12>(128.0,128.125,160.0,192.0,255.875,256.0,400.0,448.0,512.0,600.0,639.875,640.0)[id.x];
 let p=frame.camera_pos.xy+vec2<f32>(-0.8,0.6)*r;
 let a=ocean_distant_geometry(p,20.0,OceanSample(vec3<f32>(0.0),vec3<f32>(0.0),vec3<f32>(0.0)));
 let optical=ocean_distant_optical_extra(p,20.0);
 water_fx.ocean_compare=vec4<f32>(0.0);
 let b=ocean_distant_geometry(p,20.0,OceanSample(vec3<f32>(0.0),vec3<f32>(0.0),vec3<f32>(0.0)));
 let optical_again=ocean_distant_optical_extra(p,20.0);
 result[id.x]=vec4<f32>(b.d.x-a.d.x,b.d.y-a.d.y,(b.dx.z-a.dx.z)-(optical_again.dx.z-optical.dx.z),0.0);
}
@compute @workgroup_size(1) fn delta_main(@builtin(global_invocation_id) id:vec3<u32>){
 frame.camera_pos=vec4<f32>(-32.0,64.0,0.0,0.0);water_fx.ocean_compare=vec4<f32>(4.0,1.5,0.0,0.0);
 water_fx.caustic_center=vec4<f32>(0.0,0.0,1.0,2.0);
 water_fx.wave_frame.macro_wave=Family(vec4<f32>(0.8,0.6,0.6,-0.8),vec4<f32>(17.0,2.0,0.37,0.0));
 let r=array<f32,12>(128.0,128.125,160.0,192.0,255.875,256.0,400.0,448.0,512.0,600.0,639.875,640.0)[id.x];
 let p=frame.camera_pos.xy+vec2<f32>(-0.8,0.6)*r;
 let d=ocean_gain_delta(p,20.0);let h=0.03125;
 let xp=p+vec2<f32>(h,0.0);let xm=p-vec2<f32>(h,0.0);let yp=p+vec2<f32>(0.0,h);let ym=p-vec2<f32>(0.0,h);
 let gx=(ocean_gain_delta(xp,20.0).d.z-ocean_gain_delta(xm,20.0).d.z)/(xp.x-xm.x);
 let gy=(ocean_gain_delta(yp,20.0).d.z-ocean_gain_delta(ym,20.0).d.z)/(yp.y-ym.y);
 result[id.x*2u]=vec4<f32>(d.dx.z,d.dy.z,gx,gy);
 water_fx.ocean_compare=vec4<f32>(0.0);let baseline=ocean_distant_geometry(p,20.0,OceanSample(vec3<f32>(0.0),vec3<f32>(0.0),vec3<f32>(0.0)));
 let optical=ocean_distant_optical_extra(p,20.0);
 water_fx.ocean_compare=vec4<f32>(4.0,1.5,0.0,0.0);let candidate=ocean_distant_geometry(p,20.0,OceanSample(vec3<f32>(0.0),vec3<f32>(0.0),vec3<f32>(0.0)));
 let optical_gain=ocean_distant_optical_extra(p,20.0);
 result[id.x*2u+1u]=vec4<f32>(candidate.d.x-baseline.d.x,candidate.d.y-baseline.d.y,(candidate.dx.z-baseline.dx.z)-(optical_gain.dx.z-optical.dx.z),d.d.z);
}
@compute @workgroup_size(1) fn sample_main(@builtin(global_invocation_id) id:vec3<u32>){
 let length=array<f32,3>(0.5,1.0,2.0)[id.x%3u];
 let blend=array<f32,3>(0.0,0.37,1.0)[id.x/3u];
 water_fx.caustic_center=vec4<f32>(0.0,0.0,length,0.0);
 water_fx.wave_frame.macro_wave=Family(vec4<f32>(0.8,0.6,0.6,-0.8),vec4<f32>(17.0,1.0,blend,0.0));
 let s=ocean_long_sample(vec2<f32>(123.125,-75.375));
 result[id.x*2u]=vec4<f32>(s.d,0.0);result[id.x*2u+1u]=vec4<f32>(s.dx,0.0);
}
"#
    );
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("actual distant certificate and geometry"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &shader,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let delta_pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &shader,
        entry_point: Some("delta_main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let mut values = vec![[0f32; 4]; 3 * 16384];
    for v in &mut values[..16384] {
        v[0] = 0.25;
        v[2] = 0.25;
    }
    for v in &mut values[16384..32768] {
        v[2] = 0.0625;
    }
    for v in &mut values[32768..] {
        v[2] = -0.03125;
    }
    let ocean = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&values),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 65 * 65 * 2 * 16,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 65 * 65 * 2 * 16,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut gpu = crate::water_effects::WaterGpu::new(&device, 128);
    gpu.enable_state_trace(true);
    let mut ground = crate::WaterGround {
        ocean_support: Some(Arc::new(crate::ocean_support::Support {
            origin: [-384.; 2],
            controls: vec![[20., 1.]; 384 * 384].into(),
        })),
        ..Default::default()
    };
    let support = |plane| {
        Arc::new(crate::ocean_support_far::FarSupport {
            origin: [-768.; 2],
            controls: vec![[plane, 1.]; 192 * 192].into(),
            ledger: Default::default(),
        })
    };
    for (step, plane) in [Some(20.), None, Some(21.), Some(20.), Some(20.), Some(20.), Some(20.), Some(20.)]
        .into_iter()
        .enumerate()
    {
        ground.ocean_far_support = plane.map(support);
        if step == 4 {
            ground.ocean_far_support = Some(Arc::new(crate::ocean_support_far::FarSupport {
                origin: [-768.; 2],
                controls: (0..192 * 192)
                    .map(|i| [20., 0.2 + 0.6 * (i % 192) as f32 / 191.])
                    .collect::<Vec<_>>()
                    .into(),
                ledger: Default::default(),
            }));
        }
        gpu.prepare(
            &device,
            &queue,
            crate::WaterEffects {
                enabled: step != 5,
                experimental_ocean: step != 6,
                ..Default::default()
            },
            0.,
            if step == 7 { glam::Vec2::splat(10000.) } else { glam::Vec2::ZERO },
            &ground,
            &[],
            &[],
        );
        assert_eq!(
            gpu.state_trace_upload().unwrap().support_epoch,
            1,
            "far-only metadata/quality/OFF changes never change fine upload epoch"
        );
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&gpu.support_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: ocean.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: output.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&gpu.ground_view),
                },
            ],
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(6, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&output, 0, &read, 0, 6 * 4 * 16);
        queue.submit([encoder.finish()]);
        read.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let mapped = read.get_mapped_range(..).unwrap();
        let v = crate::readback::f32x4s(&mapped);
        assert_eq!(
            v[0].map(f32::to_bits),
            [0.03125f32, -0.0625, 0.125, 0.03].map(f32::to_bits),
            "near exact early-return step{step}"
        );
        let valid = plane == Some(20.) && step < 5;
        let c = if valid {
            if step == 4 { 0.2 + 0.6 * 145.5 / 191. } else { 1. }
        } else {
            0.
        };
        let expected = 1.5 * 0.25 * c * (1. + 2. * c);
        assert!(
            (v[12][2] - expected).abs() < 0.00001,
            "actual400m geometric Z step{step}: {:?}",
            v[12]
        );
        if step != 4 {
            assert!(v[12][3].abs() < 0.00001, "constant far geometry normal slope");
        }
        for probe in [3usize, 4] {
            assert!(
                (v[probe * 4][3] - v[probe * 4 + 1][3]).abs() < 0.00003,
                "actual product/envelope derivative step{step} probe{probe}: {} vs {}",
                v[probe * 4][3],
                v[probe * 4 + 1][3]
            );
        }
        assert!(
            (v[14][2] - (0.5 * c * c + 0.125 * c * (1. + 2. * c))).abs() < 0.00001,
            "only extra optical Z, not duplicate broad"
        );
        assert!(v[20][2].abs() < 0.00001, "far settles at640m");
        eprintln!(
            "DISTANT_GPU step={step} plane={plane:?} near={:?} far400={:?} optical_extra={:?}",
            v[0], v[12], v[14]
        );
        drop(mapped);
        read.unmap();
    }

    ground.ocean_far_support = Some(support(20.));
    gpu.prepare(
        &device,
        &queue,
        crate::WaterEffects {
            enabled: true,
            experimental_ocean: true,
            ..Default::default()
        },
        0.,
        glam::Vec2::ZERO,
        &ground,
        &[],
        &[],
    );
    ground.ocean_far_support = Some(Arc::new(crate::ocean_support_far::FarSupport {
        origin: [-768.; 2],
        controls: (0..192 * 192)
            .map(|i| {
                let x = (i % 192) as f32;
                let y = (i / 192) as f32;
                [
                    if (i % 192) < 40 { 21. } else { 20. },
                    ((x - 44.) / 120.).clamp(0., 1.) * ((y - 32.) / 100.).clamp(0., 1.),
                ]
            })
            .collect::<Vec<_>>()
            .into(),
        ledger: Default::default(),
    }));
    gpu.prepare(
        &device,
        &queue,
        crate::WaterEffects {
            experimental_ocean: true,
            ..Default::default()
        },
        0.,
        glam::Vec2::ZERO,
        &ground,
        &[],
        &[],
    );
    let delta_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &delta_pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&gpu.support_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: ocean.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: output.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(&gpu.ground_view),
            },
        ],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&delta_pipeline);
        pass.set_bind_group(0, &delta_group, &[]);
        pass.dispatch_workgroups(12, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &read, 0, 24 * 16);
    queue.submit([encoder.finish()]);
    read.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let mapped = read.get_mapped_range(..).unwrap();
    let values = crate::readback::f32x4s(&mapped);
    for (i, pair) in values[..24].as_chunks::<2>().0.iter().enumerate() {
        assert!(
            (pair[0][0] - pair[0][2]).abs() < 0.00003 && (pair[0][1] - pair[0][3]).abs() < 0.00003,
            "2D gain derivative {i} {pair:?}"
        );
        // Compile-time modes in separate inlined calls are not a runtime identity
        // measurement: NVIDIA may optimize their common arithmetic differently.
        // Keep their raw evidence; exact XY is asserted below using one pipeline.
        eprintln!(
            "GAIN_DUAL_CALL_XY sample={i} bits={:08x},{:08x}",
            pair[1][0].to_bits(),
            pair[1][1].to_bits()
        );
        assert!(pair[1][2].abs() < 0.000001, "one shared optical delta");
    }
    drop(mapped);
    read.unmap();
    let dual_pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
        label: Some("identical dual baseline compiler control"),
        layout: None,
        module: &shader,
        entry_point: Some("dual_baseline_main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let dual_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &dual_pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&gpu.support_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: ocean.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: output.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(&gpu.ground_view),
            },
        ],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&dual_pipeline);
        pass.set_bind_group(0, &dual_group, &[]);
        pass.dispatch_workgroups(12, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &read, 0, 12 * 16);
    queue.submit([encoder.finish()]);
    read.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let mapped = read.get_mapped_range(..).unwrap();
    for (i, v) in crate::readback::f32x4s(&mapped)[..12].iter().enumerate() {
        assert_eq!(v[0], 0., "identical dual baseline X sample={i}");
        assert_eq!(v[1], 0., "identical dual baseline Y sample={i}");
        assert_eq!(v[2], 0., "identical dual baseline optical delta sample={i}");
        eprintln!(
            "GAIN_DUAL_BASELINE sample={i} xy_bits={:08x},{:08x}",
            v[0].to_bits(),
            v[1].to_bits()
        );
    }
    drop(mapped);
    read.unmap();
    // One shader entry/pipeline, runtime uniform updates and separate dispatch /
    // readback submissions, matching production mode switching. Check all three
    // displacement/tangent XY pairs for both geometric and optical samples.
    let identity_pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
        label: Some("runtime-uniform gain XY bit identity"),
        layout: None,
        module: &shader,
        entry_point: Some("identity_main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let identity_controls = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 16,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let identity_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &identity_pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&gpu.support_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: ocean.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: output.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(&gpu.ground_view),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: identity_controls.as_entire_binding(),
            },
        ],
    });
    let evaluate = |controls: [f32; 4]| {
        queue.write_buffer(&identity_controls, 0, bytemuck::cast_slice(&controls));
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&identity_pipeline);
            pass.set_bind_group(0, &identity_group, &[]);
            pass.dispatch_workgroups(14, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&output, 0, &read, 0, 14 * 6 * 16);
        queue.submit([encoder.finish()]);
        read.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let mapped = read.get_mapped_range(..).unwrap();
        let data = crate::readback::f32x4s(&mapped)[..14 * 6].to_vec();
        drop(mapped);
        read.unmap();
        data
    };
    let mut checked = 0usize;
    let mut changed_z = 0usize;
    // The first publication above includes a continuous partial certificate and
    // wrong-plane samples; the second supplies full support.
    for full_support in [false, true] {
        if full_support {
            ground.ocean_far_support = Some(support(20.));
            gpu.prepare(
                &device,
                &queue,
                crate::WaterEffects {
                    experimental_ocean: true,
                    ..Default::default()
                },
                0.,
                glam::Vec2::ZERO,
                &ground,
                &[],
                &[],
            );
        }
        let baseline = evaluate([0.; 4]);
        for controls in [
            [0., 0., 0., 0.],
            [4., 1., 0., 0.],
            [4., 1.25, 0., 0.],
            [4., 1.5, 0., 0.],
            [4., 0., 0., 0.],
            [4., 1.75, 0., 0.],
            [3., 1.5, 0., 0.],
        ] {
            let candidate = evaluate(controls);
            let mut mode_changed_z = 0usize;
            for (sample, (a, b)) in baseline.iter().zip(&candidate).enumerate() {
                for lane in 0..2 {
                    assert_eq!(
                        a[lane].to_bits(),
                        b[lane].to_bits(),
                        "runtime uniform XY full={full_support} controls={controls:?} sample={sample} lane={lane} baseline={:08x} candidate={:08x}",
                        a[lane].to_bits(),
                        b[lane].to_bits()
                    );
                    checked += 1;
                }
                let z_changed = a[2].to_bits() != b[2].to_bits();
                changed_z += usize::from(z_changed);
                mode_changed_z += usize::from(z_changed);
                if sample / 6 <= 2 || controls[0] != 4. || !(controls[1] > 1. && controls[1] <= 1.5) {
                    assert_eq!(
                        a[2].to_bits(),
                        b[2].to_bits(),
                        "runtime bypass Z sample={sample} controls={controls:?}"
                    );
                }
            }
            if controls[0] == 4. && controls[1] > 1. && controls[1] <= 1.5 {
                assert!(mode_changed_z > 0, "active uniform gain full={full_support} controls={controls:?}");
            }
        }
    }
    assert!(changed_z > 0, "identity fixture must exercise active gain");
    eprintln!(
        "GAIN_RUNTIME_IDENTITY xy_bits={checked} changed_z={changed_z} pipeline=one dispatches=16 support=partial/full radii=14 geometry/optical=d/dx/dy"
    );
    ground.ocean_far_support = Some(support(20.));
    gpu.prepare(
        &device,
        &queue,
        crate::WaterEffects {
            experimental_ocean: true,
            ..Default::default()
        },
        0.,
        glam::Vec2::ZERO,
        &ground,
        &[],
        &[],
    );
    let reference = |p: glam::Vec2, case: usize| -> Option<[f32; 2]> {
        if case == 1 && p.x > 248. && p.x < 272. {
            return None;
        }
        let level = if case == 2 && p.y > 32. { 21. } else { 20. };
        // Steep reference bank, shelf and depth6+ transition.
        let depth = if p.x < 200. {
            0.25 + (200. - p.x) * 0.05
        } else {
            6.0001 + (p.x - 200.) * 0.8
        };
        Some([20. - depth.min(18.), level])
    };
    let mut physical = crate::ocean::OceanGpu::new(&device);
    physical.enable_distant(true);
    physical.prepare(
        &queue,
        crate::WaterEffects {
            experimental_ocean: true,
            macro_amplitude: 2.,
            micro_amplitude: 2.,
            ocean_choppiness: 2.,
            ..Default::default()
        },
        17.,
    );
    let mut checked = 0usize;
    let mut new_penetrations = 0usize;
    let mut baseline_penetrations = 0usize;
    let mut certified_samples = 0usize;
    for run in 0..9 {
        let case = run % 3;
        let length = [0.5f32, 1., 2.][run / 3];
        let gain = crate::ocean::comparison_gain_cap(length, 1.5);
        let clearance = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &shader,
            entry_point: Some("clearance_main"),
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: &[("GAIN_TEST_LENGTH", f64::from(length)), ("GAIN_TEST_PLATEAU", f64::from(gain))],
                ..Default::default()
            },
            cache: None,
        });
        physical.prepare(
            &queue,
            crate::WaterEffects {
                experimental_ocean: true,
                macro_amplitude: 2.,
                micro_amplitude: 2.,
                ocean_choppiness: 2.,
                ocean_swell_length: length,
                ..Default::default()
            },
            17.,
        );
        let far = crate::ocean_support_far::build_reference(glam::Vec2::splat(-768.), |p| Ok::<_, ()>(reference(p, case))).unwrap();
        ground.ocean_far_support = Some(Arc::new(far));
        gpu.prepare(
            &device,
            &queue,
            crate::WaterEffects {
                experimental_ocean: true,
                ..Default::default()
            },
            17.,
            glam::Vec2::ZERO,
            &ground,
            &[],
            &[],
        );
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &clearance.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&gpu.support_view),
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
                    resource: wgpu::BindingResource::TextureView(&gpu.ground_view),
                },
            ],
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        physical.encode(&mut encoder);
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&clearance);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(9, 9, 1);
        }
        encoder.copy_buffer_to_buffer(&output, 0, &read, 0, 65 * 65 * 2 * 16);
        queue.submit([encoder.finish()]);
        read.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let mapped = read.get_mapped_range(..).unwrap();
        let rows = crate::readback::f32x4s(&mapped);
        let bed = |p: glam::Vec2| {
            let uv = p / 2. - glam::Vec2::splat(0.5);
            let c = uv.floor();
            let f = uv - c;
            let mut height = 0.;
            for y in 0..2 {
                for x in 0..2 {
                    let xy = (c + glam::Vec2::new(x as f32, y as f32) + glam::Vec2::splat(0.5)) * 2.;
                    let v = reference(xy, case)?;
                    height += v[0] * if x == 0 { 1. - f.x } else { f.x } * if y == 0 { 1. - f.y } else { f.y };
                }
            }
            Some(height)
        };
        for y in 0..64 {
            for x in 0..64 {
                let a = y * 65 + x;
                for tri in [[a, a + 1, a + 66], [a, a + 66, a + 65]] {
                    for i in 0..=4 {
                        for j in 0..=4 - i {
                            let w = [i as f32 / 4., j as f32 / 4., 1. - (i + j) as f32 / 4.];
                            let mut points = [glam::Vec3::ZERO; 2];
                            for mode in 0..2 {
                                for k in 0..3 {
                                    points[mode] += glam::Vec3::from_slice(&rows[tri[k] * 2 + mode]) * w[k];
                                }
                            }
                            if let (Some(old), Some(new)) = (bed(points[0].truncate()), bed(points[1].truncate())) {
                                checked += 1;
                                if points[0].z < old {
                                    baseline_penetrations += 1;
                                }
                                if tri.iter().any(|v| rows[v * 2 + 1][3] > 0.) {
                                    certified_samples += 1;
                                    assert!(points[1].z >= new - 0.00001, "certified moved triangle bed penetration case={case}");
                                }
                                if points[0].z >= old && points[1].z < new - 0.00001 {
                                    new_penetrations += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
        drop(mapped);
        read.unmap();
    }
    assert_eq!(
        new_penetrations, 0,
        "actual mapped production displacement versus steep/unknown/mixed bilinear reference"
    );
    assert!(checked > 100000);
    eprintln!(
        "GAIN_REFERENCE_CLEARANCE samples={checked} certified={certified_samples} baseline_penetrations={baseline_penetrations} new_penetrations={new_penetrations} tolerance=0.00001"
    );
    ground.ocean_far_support = Some(support(20.));
    gpu.prepare(
        &device,
        &queue,
        crate::WaterEffects {
            experimental_ocean: true,
            ..Default::default()
        },
        0.,
        glam::Vec2::ZERO,
        &ground,
        &[],
        &[],
    );
    let actual = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
        label: Some("actual shared vertex and optical callers"),
        layout: None,
        module: &shader,
        entry_point: Some("actual_main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &actual.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&gpu.support_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: ocean.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: output.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(&gpu.ground_view),
            },
        ],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&actual);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(6, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &read, 0, 6 * 4 * 16);
    queue.submit([encoder.finish()]);
    read.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let mapped = read.get_mapped_range(..).unwrap();
    let calls = crate::readback::f32x4s(&mapped);
    for i in 0..3 {
        assert_eq!(
            calls[i * 4].map(f32::to_bits),
            calls[i * 4 + 1].map(f32::to_bits),
            "actual vertex near BITexact"
        );
        assert_eq!(
            calls[i * 4 + 2].map(f32::to_bits),
            calls[i * 4 + 3].map(f32::to_bits),
            "actual optical near BITexact"
        );
    }
    assert!(
        calls[16][2].abs() < 0.000001 && (calls[17][2] - 1.125).abs() < 0.00001,
        "actual caller produces geometric farwave"
    );
    assert!(
        calls[23][0] > 0.005 && calls[23][0] < 0.007,
        "one opticalextra derivative, not doubled broad"
    );
    eprintln!(
        "DISTANT_ACTUAL_CALLERS far_old={:?} far_new={:?} normal512_old={:?} new={:?}",
        calls[16], calls[17], calls[22], calls[23]
    );
    drop(mapped);
    read.unmap();
    let seam = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
        label: Some("shared main/prepass seam source"),
        layout: None,
        module: &shader,
        entry_point: Some("seam_main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &seam.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry {
            binding: 2,
            resource: output.as_entire_binding(),
        }],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&seam);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(7, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &read, 0, 6 * 4 * 16);
    queue.submit([encoder.finish()]);
    read.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let mapped = read.get_mapped_range(..).unwrap();
    let seam_values = crate::readback::f32x4s(&mapped);
    for (i, v) in seam_values.iter().take(7).enumerate() {
        let mut expected = [v[2], v[3]];
        if i < 2 {
            expected[1] = (expected[1] * 1024.).round() / 1024.;
        } else if i < 4 {
            expected[0] = (expected[0] * 1024.).round() / 1024.;
        }
        assert_eq!(
            [v[0].to_bits(), v[1].to_bits()],
            expected.map(f32::to_bits),
            "actual seam source case {i}"
        );
    }
    drop(mapped);
    read.unmap();
    let mut pattern = vec![[0f32; 4]; 3 * 16384];
    for y in 0..128 {
        for x in 0..128 {
            let h = (x as f32 * 0.17).sin() * (y as f32 * 0.11).cos() * 0.25;
            pattern[y * 128 + x][2] = h;
            pattern[16384 + y * 128 + x][2] = h * 0.25;
            pattern[32768 + y * 128 + x][2] = -h * 0.125;
        }
    }
    let pattern_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&pattern),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let sampling = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
        label: Some("physical long sampling endpoints"),
        layout: None,
        module: &shader,
        entry_point: Some("sample_main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &sampling.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 1,
                resource: pattern_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: output.as_entire_binding(),
            },
        ],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&sampling);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(9, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &read, 0, 6 * 4 * 16);
    queue.submit([encoder.finish()]);
    read.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let mapped = read.get_mapped_range(..).unwrap();
    let sampled = crate::readback::f32x4s(&mapped);
    let rotate = |p: glam::Vec2, r: glam::Vec2| glam::Vec2::new(r.x * p.x - r.y * p.y, r.y * p.x + r.x * p.y);
    let weights = |t: f32| {
        let u = 1. - t;
        [
            u * u * u / 6.,
            (3. * t * t * t - 6. * t * t + 4.) / 6.,
            (-3. * t * t * t + 3. * t * t + 3. * t + 1.) / 6.,
            t * t * t / 6.,
        ]
    };
    let endpoint = |p: glam::Vec2, r: glam::Vec2, length: f32| {
        let uv = rotate(p, glam::Vec2::new(r.x, -r.y)) * (128. / (256. * length));
        let cell = uv.floor();
        let f = uv - cell;
        let wx = weights(f.x);
        let wy = weights(f.y);
        let mut d = glam::Vec3::ZERO;
        for (y, wy) in wy.iter().copied().enumerate() {
            for (x, wx) in wx.iter().copied().enumerate() {
                let xx = (cell.x as i32 + x as i32 - 1).rem_euclid(128) as usize;
                let yy = (cell.y as i32 + y as i32 - 1).rem_euclid(128) as usize;
                let i = yy * 128 + xx;
                d += glam::Vec3::new(pattern[16384 + i][2], pattern[32768 + i][2], pattern[i][2]) * wx * wy;
            }
        }
        rotate(d.truncate(), r).extend(d.z)
    };
    for (i, row) in sampled.as_chunks::<2>().0.iter().take(9).enumerate() {
        let length = [0.5, 1., 2.][i % 3];
        let blend = [0., 0.37, 1.][i / 3];
        let eval =
            |p| endpoint(p, glam::Vec2::new(0.8, 0.6), length) * (1. - blend) + endpoint(p, glam::Vec2::new(0.6, -0.8), length) * blend;
        let p = glam::Vec2::new(123.125, -75.375);
        let expected = eval(p);
        let derivative = (eval(p + glam::Vec2::X * 0.025) - eval(p - glam::Vec2::X * 0.025)) / 0.05;
        assert!(
            (glam::Vec3::from_array([row[0][0], row[0][1], row[0][2]]) - expected).length() < 0.000002,
            "physical endpoint length{length} blend{blend}"
        );
        assert!(
            (glam::Vec3::from_array([row[1][0], row[1][1], row[1][2]]) - derivative).length() < 0.00003,
            "physical derivative length{length} blend{blend}"
        );
    }
    drop(mapped);
    read.unmap();
}

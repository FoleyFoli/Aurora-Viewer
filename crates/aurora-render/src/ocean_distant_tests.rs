//! Prepared renderer increment: no production geometry activation.
use crate::pipeline_cache::CachedPipelines;
use std::sync::Arc;
use wgpu::util::DeviceExt;
#[test]
fn water_ocean_distant_full_common_shader_valid() {
    let module =
        naga::front::wgsl::parse_str(crate::COMMON_SHADER).unwrap_or_else(|e| panic!("{}", e.emit_to_string(crate::COMMON_SHADER)));
    naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
        .validate(&module)
        .unwrap();
}
#[test]
fn water_ocean_distant_gpu_certificate_geometry_and_near_identity() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    eprintln!("distant helper GPU {:?}", adapter.get_info());
    let common = crate::COMMON_SHADER;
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
 frame.camera_pos=vec4<f32>(0.0);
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
 frame.camera_pos=vec4<f32>(0.0);water_fx.area=vec4<f32>(-10000.0,-10000.0,1.0,0.0);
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
        size: 6 * 4 * 16,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 6 * 4 * 16,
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
        let expected = 0.25 * c * (1. + 2. * c);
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
            (v[14][2] - 0.5 * c * c).abs() < 0.00001,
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
        calls[16][2].abs() < 0.000001 && (calls[17][2] - 0.75).abs() < 0.00001,
        "actual caller produces geometric farwave"
    );
    assert!(
        calls[23][0] > 0.003 && calls[23][0] < 0.004,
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

mod reusable_production {
    use crate::pipeline_cache::CachedPipelines;
    use wgpu::util::DeviceExt;

    fn helpers() -> &'static str {
        include_str!("shaders/ocean_distant.wgsl")
            .split("// Geometry-owned edge flags")
            .next()
            .unwrap()
    }
    const HARNESS: &str = r#"
struct Case { p_uv: vec4<f32>, rect: vec4<f32>, owner: vec4<f32>, controls: vec4<f32> }
@group(0) @binding(0) var<storage, read> cases: array<Case>;
@group(0) @binding(1) var<storage, read_write> result: array<vec4<f32>>;
@compute @workgroup_size(64) fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= arrayLength(&cases)) { return; }
    let c = cases[id.x];
    result[id.x] = vec4<f32>(
        reusable_outer_source(c.p_uv.xy, c.rect, c.controls.x),
        reusable_near_source(c.p_uv.xy, c.p_uv.zw, u32(c.controls.y), c.owner, c.controls.x));
}
"#;
    // Four vec4 lanes, matching WGSL storage alignment without implicit padding.
    type Case = [[f32; 4]; 4];
    fn cpu(c: Case) -> [f32; 4] {
        let [p, rect, owner, control] = c;
        let step = control[0];
        let flags = control[1] as u32;
        let mut out = [0.; 4];
        for axis in 0..2 {
            out[axis] = ((rect[axis] / step).floor() * step + p[axis]).clamp(rect[axis], rect[axis + 2]);
            out[axis + 2] = p[axis];
        }
        if ((flags & 1 != 0 && p[2] == 0.) || (flags & 2 != 0 && p[2] == 1.)) && p[1] != owner[1] && p[1] != owner[3] {
            out[3] = ((p[1] / step).floor() * step).clamp(owner[1], owner[3]);
        }
        if ((flags & 4 != 0 && p[3] == 0.) || (flags & 8 != 0 && p[3] == 1.)) && p[0] != owner[0] && p[0] != owner[2] {
            out[2] = ((p[0] / step).floor() * step).clamp(owner[0], owner[2]);
        }
        out
    }
    fn bits(p: [f32; 4]) -> [u32; 4] {
        p.map(|v| if v == 0. { 0 } else { v.to_bits() })
    }
    #[test]
    fn water_ocean_reusable_production_mapping_shader_lf_crlf() {
        for helper in [helpers().to_owned(), helpers().replace('\n', "\r\n")] {
            let source = format!(
                "{helper}
{HARNESS}"
            );
            let module = naga::front::wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
            naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
                .validate(&module)
                .unwrap();
        }
    }
    #[test]
    fn water_ocean_reusable_production_gpu_actual_mapping_and_ordered_edges() {
        let mut cases: Vec<Case> = Vec::new();
        for step in [4., 2.] {
            for lo in [[0., 0.], [-3.9, -7.9], [3.9, 7.9], [-257., 319.], [257., -319.]] {
                let rect = [lo[0], lo[1], lo[0] + 17.25, lo[1] + 11.5];
                for p in [
                    [0., 0.],
                    [2., 4.],
                    [4., 2.],
                    [16., 12.],
                    [252., 256.],
                    [256., 256.],
                    lo,
                    [rect[2], rect[3]],
                ] {
                    for uv in [[0., 0.], [1., 1.], [0., 0.5], [1., 0.5], [0.5, 0.], [0.5, 1.], [0.5, 0.5]] {
                        for flags in [0., 1., 2., 4., 8., 15.] {
                            cases.push([[p[0], p[1], uv[0], uv[1]], rect, rect, [step, flags, 0., 0.]]);
                        }
                    }
                }
            }
        }
        // True clipped endpoints and artificial endpoints on a tiny vertical seam.
        // Every quality's canonical samples, including thirds, must yield the same
        // ORDERED nonduplicate chain as the clamped template (not merely a set).
        let mut chains = Vec::new();
        for step in [4., 2.] {
            for (lo, hi) in [(-3.9, 13.1), (3.9, 19.1), (-7., 9.)] {
                let bounds = [0., lo, 4., hi];
                let outer_start = cases.len();
                for i in 0..=(256. / step) as usize {
                    cases.push([[0., i as f32 * step, 0., 0.], bounds, bounds, [step, 1., 0., 0.]]);
                }
                let outer_end = cases.len();
                for n in [32, 48, 64, 96] {
                    let mut ys = vec![lo, hi];
                    for i in -192..=192 {
                        let y = (i as f64 * 64. / n as f64) as f32;
                        if y > lo && y < hi {
                            ys.push(y);
                        }
                    }
                    // An artificial partition endpoint must collapse, not survive.
                    ys.push(5.25);
                    ys.sort_by(f32::total_cmp);
                    ys.dedup();
                    let near_start = cases.len();
                    for y in ys {
                        cases.push([[0., y, 0., 0.5], bounds, bounds, [step, 1., 0., 0.]]);
                    }
                    chains.push((outer_start..outer_end, near_start..cases.len()));
                }
            }
        }
        // Tiny clipped two-dimensional template: GPU-produced duplicates must
        // create zero-area triangles, never flips or coverage loss.
        let mut grids = Vec::new();
        for step in [4., 2.] {
            let bounds = [3.9, -3.9, 7.1, -0.5];
            let start = cases.len();
            for y in 0..4 {
                for x in 0..4 {
                    cases.push([[x as f32 * step, y as f32 * step, 0.5, 0.5], bounds, bounds, [step, 0., 0., 0.]]);
                }
            }
            grids.push((start, bounds));
        }
        let _lock = crate::test_gpu::lock();
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
        eprintln!("reusable mapping GPU {:?}, cases={}", adapter.get_info(), cases.len());
        let helper = helpers();
        let source = format!(
            "{helper}
{HARNESS}"
        );
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("test-only reusable mapping"),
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
        let input = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&cases),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let size = cases.len() as u64 * 16;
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
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: input.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: output.as_entire_binding(),
                },
            ],
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups((cases.len() as u32).div_ceil(64), 1, 1);
        }
        encoder.copy_buffer_to_buffer(&output, 0, &read, 0, size);
        queue.submit([encoder.finish()]);
        read.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let mapped = read.get_mapped_range(..).unwrap();
        let values = crate::readback::f32x4s(&mapped);
        for (i, c) in cases.iter().copied().enumerate() {
            assert_eq!(bits(values[i]), bits(cpu(c)), "actual helper mismatch case{i}: {c:?}");
            if c[3][1] == 0. {
                assert_eq!(&bits(values[i])[2..], &bits([0., 0., c[0][0], c[0][1]])[2..], "flags0 identity");
            }
        }
        for (outer, near) in chains {
            let chain = |range: std::ops::Range<usize>, axis: usize| {
                let mut v = range.map(|i| values[i][axis]).collect::<Vec<_>>();
                assert!(v.windows(2).all(|p| p[0] <= p[1]), "nonmonotone edge");
                v.dedup();
                v.into_iter().map(f32::to_bits).collect::<Vec<_>>()
            };
            assert_eq!(chain(outer.clone(), 1), chain(near, 3), "ordered shared edge differs");
            assert!(
                values[outer.end - 1][1] == values[outer.end - 2][1],
                "clamped duplicate row retained"
            );
        }
        for (start, bounds) in grids {
            let mut area = 0.;
            let mut degenerate = 0;
            for y in 0..3 {
                for x in 0..3 {
                    let a = start + y * 4 + x;
                    for tri in [[a, a + 1, a + 5], [a, a + 5, a + 4]] {
                        let p = tri.map(|i| [f64::from(values[i][0]), f64::from(values[i][1])]);
                        let signed = (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[1][1] - p[0][1]) * (p[2][0] - p[0][0]);
                        assert!(signed >= 0., "GPU clamp inverted a triangle");
                        if signed == 0. {
                            degenerate += 1;
                        }
                        area += signed * 0.5;
                    }
                }
            }
            let expected = (f64::from(bounds[2]) - f64::from(bounds[0])) * (f64::from(bounds[3]) - f64::from(bounds[1]));
            assert!((area - expected).abs() < 1e-10, "GPU clipped coverage {area} vs {expected}");
            assert!(degenerate > 0, "duplicate rows must produce actual zero-area triangles");
        }
        drop(mapped);
        read.unmap();
    }
}

#[test]
fn water_ocean_reusable_production_flat_continuation_raster() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    let helper = include_str!("shaders/ocean_distant.wgsl")
        .split("// Geometry-owned edge flags")
        .next()
        .unwrap();
    let source = format!(
        "{helper}{}",
        r#"
@group(0) @binding(0) var<storage,read> points:array<vec4<f32>>;
fn surface(i:u32)->vec4<f32>{
 let v=points[i];var p=v.xy;
 if(v.z>0.0){p=reusable_outer_source(v.xy,vec4<f32>(-128.0,640.0,128.0,768.0),v.z);}
 return vec4<f32>(p.x/127.5,(p.y-767.625)/127.5,0.5,1.0);
}
@vertex fn main_vs(@builtin(vertex_index)i:u32)->@builtin(position)vec4<f32>{return surface(i);}
@vertex fn prepass_vs(@builtin(vertex_index)i:u32)->@builtin(position)vec4<f32>{return surface(i);}
@fragment fn fs()->@location(0)vec4<f32>{return vec4<f32>(1.0);}
"#
    );
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("production mapping flat join raster"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline = |entry| {
        device.create_render_pipeline_cached(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    };
    let main = pipeline("main_vs");
    let prepass = pipeline("prepass_vs");
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 256,
            height: 256,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 256 * 256 * 4,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    for step in [4f32, 2.] {
        let mut points = Vec::<[f32; 4]>::new();
        let n = (256. / step) as usize;
        for y in 0..n {
            for x in 0..n {
                for (xx, yy) in [(x, y), (x + 1, y), (x + 1, y + 1), (x, y), (x + 1, y + 1), (x, y + 1)] {
                    points.push([xx as f32 * step, yy as f32 * step, step, 0.]);
                }
            }
        }
        for (x, y) in [
            (-128., 768.),
            (128., 768.),
            (128., 896.),
            (-128., 768.),
            (128., 896.),
            (-128., 896.),
        ] {
            points.push([x, y, 0., 0.]);
        }
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&points),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let mut previous = None;
        for pipe in [&main, &prepass] {
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &pipe.get_bind_group_layout(0),
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                }],
            });
            let mut e = device.create_command_encoder(&Default::default());
            {
                let mut pass = e.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: None,
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        resolve_target: None,
                        depth_slice: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(pipe);
                pass.set_bind_group(0, &group, &[]);
                pass.draw(0..points.len() as u32, 0..1);
            }
            e.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: 0,
                    origin: Default::default(),
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &read,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(1024),
                        rows_per_image: Some(256),
                    },
                },
                texture.size(),
            );
            queue.submit([e.finish()]);
            read.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            let mapped = read.get_mapped_range(..).unwrap();
            let bytes = mapped.to_vec();
            assert!(bytes.iter().all(|v| *v == 255), "flat continuation raster hole step={step}");
            if let Some(old) = &previous {
                assert_eq!(&bytes, old, "matched raster coverage");
            } else {
                previous = Some(bytes);
            }
            drop(mapped);
            read.unmap();
        }
    }
}

#[test]
fn water_ocean_reusable_production_emergency_actual_shared_vertex_gpu() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    let env = include_str!("shaders/env.wgsl").replace("\r\n", "\n");
    let vertex = &env[env.find("fn ocean_refined_vertex(").unwrap()..env.find("fn analytic_wave(").unwrap()];
    // Actual shared production body and BOTH actual wrappers, callable from compute.
    let vertex = vertex.replace("@vertex", "");
    let mapping = include_str!("shaders/ocean_distant.wgsl")
        .split("// Main and matched prepass")
        .next()
        .unwrap();
    let source = format!(
        "{mapping}{}
{vertex}
{}",
        r#"
struct Rec {model:mat4x4<f32>,flags:vec4<u32>,mat_uv:vec4<f32>,legacy:vec4<f32>}
struct Frame {camera_pos:vec4<f32>,view_proj:mat4x4<f32>}
struct VsIn {pos:vec3<f32>,uv:vec2<f32>,instance:u32}
struct WaterOut {clip:vec4<f32>,world_pos:vec3<f32>,level:f32,ocean_source_xy:vec3<f32>}
var<private> records:array<Rec,1>;var<private> frame:Frame;var<private> fft:bool;
fn water_fx_on(bit:u32)->bool {if(bit==2048u){return fft;}return true;}
fn water_fx_wave(p:vec2<f32>,z:f32)->vec3<f32>{return vec3<f32>(3.0,4.0,5.0);}
fn ocean_visible_displacement(p:vec2<f32>,z:f32)->vec3<f32>{return vec3<f32>(5.0,7.0,11.0);}
@group(0) @binding(0) var<storage,read_write> result:array<vec4<f32>>;
"#,
        r#"
@compute @workgroup_size(1) fn main(@builtin(global_invocation_id)id:vec3<u32>){
 fft=(id.x%2u)==0u;
 let mode=array<u32,6>(262144u,262144u,458767u,458767u,0u,0u)[id.x];
 frame=Frame(vec4<f32>(0.0),mat4x4<f32>(vec4<f32>(1.0,0.0,0.0,0.0),vec4<f32>(0.0,1.0,0.0,0.0),vec4<f32>(0.0,0.0,1.0,0.0),vec4<f32>(0.0,0.0,0.0,1.0)));
 records[0]=Rec(mat4x4<f32>(vec4<f32>(2.0,0.0,0.0,0.0),vec4<f32>(0.0,3.0,0.0,0.0),vec4<f32>(0.0,0.0,1.0,0.0),vec4<f32>(12.0,32.0,20.0,1.0)),vec4<u32>(0u,0u,0u,mode),vec4<f32>(-999.0,-999.0,999.0,999.0),vec4<f32>(4.0,0.0,0.0,0.0));
 let input=VsIn(vec3<f32>(0.25,0.5,0.0),vec2<f32>(0.0,0.5),0u);
 let a=vs_water(input);let b=vs_water_unclipped(input);
 result[id.x*4u]=vec4<f32>(a.world_pos,a.level);
 result[id.x*4u+1u]=vec4<f32>(b.world_pos,b.level);
 result[id.x*4u+2u]=a.clip;
 result[id.x*4u+3u]=vec4<f32>(a.ocean_source_xy.xy,b.clip.xy);
}
"#
    );
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("actual emergency shared water vertex"),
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
    let out = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 6 * 4 * 16,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 6 * 4 * 16,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: out.as_entire_binding(),
        }],
    });
    let mut e = device.create_command_encoder(&Default::default());
    {
        let mut p = e.begin_compute_pass(&Default::default());
        p.set_pipeline(&pipeline);
        p.set_bind_group(0, &group, &[]);
        p.dispatch_workgroups(6, 1, 1);
    }
    e.copy_buffer_to_buffer(&out, 0, &read, 0, 6 * 4 * 16);
    queue.submit([e.finish()]);
    read.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let mapped = read.get_mapped_range(..).unwrap();
    let values = crate::readback::f32x4s(&mapped);
    for (i, r) in values.as_chunks::<4>().0.iter().enumerate() {
        assert_eq!(r[0], r[1], "actual main/prepass source planes");
        let expected = if i < 4 {
            [12.5, 33.5, 20., 20.]
        } else if i == 4 {
            [17.5, 40.5, 31., 20.]
        } else {
            [15.5, 37.5, 25., 20.]
        };
        assert_eq!(r[0], expected, "emergency must suppress FFT AND traditional displacement case{i}");
        assert_eq!(&r[3][..2], &[12.5, 33.5], "mode bits never reach seam mapping");
        assert_eq!(&r[3][2..], &r[2][..2], "matched projected XY");
    }
    drop(mapped);
    read.unmap();
}

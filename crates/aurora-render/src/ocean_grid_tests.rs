//! Actual production reconstruction, not a replacement CPU shader implementation.
use crate::pipeline_cache::CachedPipelines;
use wgpu::util::DeviceExt;

#[path = "ocean_bed_scroll_tests.rs"]
mod bed_scroll;

#[test]
fn water_ocean_grid_smooth_convex_periodic_and_band_partition_gpu() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("grid GPU adapter");
    eprintln!("FFT grid actual GPU: {:?}", adapter.get_info());
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).expect("grid GPU device");
    let source = format!(
        "{}\n{}\n{}",
        r#"
struct Family { rotations:vec4<f32>, state:vec4<f32> }
struct Wave { macro_wave:Family, micro_wave:Family }
struct Fx { area:vec4<f32>, caustic_center:vec4<f32>, wave_frame:Wave,ocean_compare:vec4<f32> }
struct Frame { camera_pos:vec4<f32> }
var<private> water_fx:Fx;var<private> frame:Frame;
@group(0) @binding(2) var water_ground:texture_2d<f32>;
var<private> ocean_support:array<vec2<f32>,2>;
fn ocean_support_load(i:u32)->vec2<f32>{return ocean_support[i];}
@group(0) @binding(0) var<storage,read> ocean_field:array<vec4<f32>>;
@group(0) @binding(1) var<storage,read_write> result:array<vec4<f32>>;
fn water_fx_on(bit:u32)->bool{return true;}
fn water_fx_bed(p:vec2<f32>)->vec2<f32>{return vec2<f32>(0.0,20.0);}
"#,
        crate::ocean_test_kernel(),
        r#"
@compute @workgroup_size(1)
fn main(@builtin(global_invocation_id) id:vec3<u32>){
 water_fx.area=vec4<f32>(0.0);water_fx.caustic_center=vec4<f32>(0.0,0.0,1.0,0.0);
 water_fx.wave_frame.macro_wave=Family(vec4<f32>(1.0,0.0,1.0,0.0),vec4<f32>(0.0,1.0,0.0,0.0));
 water_fx.wave_frame.micro_wave=water_fx.wave_frame.macro_wave;
 let p=vec2<f32>(f32(i32(id.x)-64)*2.0,-7.31);let r=vec2<f32>(1.0,0.0);
 let s=ocean_endpoint_sample(p,0u,r);let left=ocean_endpoint_sample(p-vec2<f32>(0.0001,0.0),0u,r);
 let right=ocean_endpoint_sample(p+vec2<f32>(0.0001,0.0),0u,r);
 let periodic=ocean_endpoint_sample(p+vec2<f32>(256.0,-256.0),0u,r);
 let e=0.01;let fd=(ocean_endpoint(p+vec2<f32>(e,0.0),0u,r)-ocean_endpoint(p-vec2<f32>(e,0.0),0u,r))/(2.0*e);
 result[id.x*6u]=vec4<f32>(s.d,length(left.dx-right.dx));
 result[id.x*6u+1u]=vec4<f32>(s.dx,length(s.d-periodic.d));
 result[id.x*6u+2u]=vec4<f32>(fd,length(ocean_displacement(p,20.0)-s.d));
 water_fx.wave_frame.macro_wave.state.y=0.0;
 result[id.x*6u+3u]=vec4<f32>(ocean_render_displacement(p,20.0),length(ocean_optical_displacement(p,20.0,0.01)));
 result[id.x*6u+4u]=vec4<f32>(ocean_optical_displacement(p,20.0,0.45),length(ocean_optical_displacement(p,20.0,0.3)));
 water_fx.wave_frame.macro_wave=Family(vec4<f32>(cos(0.37),sin(0.37),cos(-0.83),sin(-0.83)),vec4<f32>(0.0,1.0,0.43,0.0));
 let rotated=ocean_band_sample(p,0u);
 let rx=(ocean_band_sample(p+vec2<f32>(e,0.0),0u).d-ocean_band_sample(p-vec2<f32>(e,0.0),0u).d)/(2.0*e);
 let ry=(ocean_band_sample(p+vec2<f32>(0.0,e),0u).d-ocean_band_sample(p-vec2<f32>(0.0,e),0u).d)/(2.0*e);
 result[id.x*6u+5u]=vec4<f32>(length(rotated.dx-rx),length(rotated.dy-ry),0.0,0.0);
}
"#
    );
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("grid reconstruction"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &module,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let mut field = vec![[0.0_f32; 4]; 98304];
    for band in 0..2 {
        for y in 0..128 {
            for x in 0..128 {
                let i = band * 49152 + y * 128 + x;
                field[i][0] = ((x as f32) * 0.14726216).sin() * 0.7;
                field[i + 16384][0] = ((x as f32) * 0.19634955).cos() * 0.5;
                field[i + 32768][0] = ((y as f32) * 0.24543693).sin() * 0.3;
            }
        }
    }
    let input = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&field),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let bytes = 128 * 6 * 16;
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
    let ground = ground_texture(&device, &queue, &vec![[0.0, 20.0]; 4096]);
    let ground_view = ground.create_view(&Default::default());
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(&ground_view),
            },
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
        pass.dispatch_workgroups(128, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, bytes);
    queue.submit([encoder.finish()]);
    readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("grid map"));
    device.poll(wgpu::PollType::wait_indefinitely()).expect("grid poll");
    let mapped = readback.get_mapped_range(..).expect("grid mapped");
    let values = crate::readback::f32x4s(&mapped);
    for v in values.as_chunks::<6>().0 {
        assert!(v[5][0] < 0.0002 && v[5][1] < 0.0002, "rotated blended tensor {v:?}");
        let d = glam::Vec3::from_slice(&v[0]);
        assert!(d.abs().cmple(glam::Vec3::new(0.500001, 0.300001, 0.700001)).all(), "convex {d:?}");
        assert!(v[0][3] < 0.00002, "lattice derivative jump {}", v[0][3]);
        assert!(v[1][3] < 0.00001, "negative/periodic wrap");
        assert!(
            (glam::Vec3::from_slice(&v[1]) - glam::Vec3::from_slice(&v[2])).length() < 0.0001,
            "analytic gradient"
        );
        assert!(v[2][3] < 0.000001, "broad-only geometry");
        assert_eq!(&v[3][..3], &[0.0; 3]);
        assert!(v[3][3] > 0.01, "micro optical retained");
        assert_eq!(&v[4][..3], &[0.0; 3]);
        assert!(v[4][3] < v[3][3], "near optical filtering");
    }
}

// A diagnostic of the existing attenuation law, not proof that a photographed
// line is bathymetry rather than terrain topology or a material/depth boundary.
#[test]
fn water_ocean_edge_steep_bilinear_bed_compresses_taper_and_biases_normal() {
    fn smooth(depth: f64) -> f64 {
        let t = ((depth - 0.08) / 2.32).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }
    // Adjacent 4m bed samples straddle received/generated ownership. Values
    // remain continuous under bilinear interpolation; ownership is not sampled
    // by the shader. A 40m height difference compresses the 2.32m depth taper
    // to 23.2cm in world space even though the bed texels are metres apart.
    let bed_depth = |x: f64| -20.0 + 40.0 * ((x + 2.0) / 4.0).clamp(0.0, 1.0);
    let influence = |x: f64| smooth(bed_depth(x));
    let midpoint = 1.24 / 10.0;
    let exact_gradient: f64 = 1.5 * 10.0 / 2.32;
    let stencil_gradient = (influence(midpoint + 0.12) - influence(midpoint - 0.12)) / 0.24;
    assert!((influence(midpoint) - 0.5).abs() < 1e-12);
    assert!((exact_gradient - 6.46551724137931).abs() < 1e-12);
    assert!((stencil_gradient - 4.166666666666667).abs() < 1e-12);
    // Differentiate the final displaced surface, including horizontal chop.
    let displacement = glam::DVec3::new(0.28, 0.0, 0.7);
    let normal = |gradient: f64| (glam::DVec3::X + displacement * gradient).cross(glam::DVec3::Y).normalize();
    let h = 1e-6;
    let tangent_gradient = (influence(midpoint + h) - influence(midpoint - h)) / (2.0 * h);
    assert!((normal(exact_gradient) - normal(tangent_gradient)).length() < 1e-9);
    let normal_error = normal(exact_gradient).angle_between(normal(stencil_gradient));
    assert!(normal_error.to_degrees() > 4.0);
    assert_eq!(influence(-1.0), 0.0);
    assert_eq!(influence(1.0), 1.0);
    assert_eq!(influence(-100.0), 0.0);
    assert_eq!(influence(100.0), 1.0);
    // A bilinear bed knot within the attenuation interval has a genuine
    // derivative discontinuity without any height crack or ownership query.
    let knot = |x: f64| smooth(1.24 + if x < 0.0 { 0.1 * x } else { 10.0 * x });
    let left = (knot(0.0) - knot(-h)) / h;
    let right = (knot(h) - knot(0.0)) / h;
    assert!((knot(-h) - knot(h)).abs() < 7e-6);
    assert!((normal(left) - normal(right)).length() > 0.8);
    // Naive bounded influence smoothing leaks positive waves onto valid dry
    // points. Restoring the old centre mask also restores its steep derivative.
    let dry_x = 0.0;
    assert_eq!(influence(dry_x), 0.0);
    let naive_filtered = (influence(dry_x - 1.0) + 2.0 * influence(dry_x) + influence(dry_x + 1.0)) / 4.0;
    assert_eq!(naive_filtered, 0.25);
    assert_eq!(naive_filtered * influence(dry_x), 0.0);
    let origin = -256.0;
    assert!((influence((origin + midpoint) - origin) - influence(midpoint)).abs() < 1e-12);
    // Gentle coast slopes resolve much better with this stencil.
    let gentle = |x: f64| smooth(1.24 + 0.1 * x);
    let gentle_fd = (gentle(0.12) - gentle(-0.12)) / 0.24;
    assert!((gentle_fd - 1.5 * 0.1 / 2.32).abs() < 3e-6);
    eprintln!(
        "FFT edge diagnostic: taper=0.232m exact_gradient={exact_gradient:.6}/m stencil_gradient={stencil_gradient:.6}/m chopped_normal_error={:.3}deg",
        normal_error.to_degrees()
    );
}

pub(super) fn ground_texture(device: &wgpu::Device, queue: &wgpu::Queue, raw: &[[f32; 2]]) -> wgpu::Texture {
    let data = crate::water_effects::ocean_ground_upload(raw);
    for (a, b) in data.iter().zip(raw) {
        assert_eq!(a[0].to_bits(), b[0].to_bits());
        assert_eq!(a[1].to_bits(), b[1].to_bits());
    }
    let size = wgpu::Extent3d {
        width: 64,
        height: 64,
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("production FFT ground controls"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        bytemuck::cast_slice(&data),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(64 * 16),
            rows_per_image: None,
        },
        size,
    );
    texture
}

#[test]
fn water_ocean_shore_conservative_continuous_uploaded_gpu() {
    // Plane selection is exact: raster interpolation must not perturb the
    // constant draw height between vertices and the production fragment helper.
    assert!(include_str!("shaders/env.wgsl").contains("@location(1) @interpolate(flat) level: f32"));
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("shore adapter");
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).expect("shore device");
    let common = crate::COMMON_SHADER;
    let weights = &common[common.find("fn ocean_weights(").expect("weights")..common.find("fn ocean_endpoint_sample(").expect("end")];
    let shore = &common[common.find("fn ocean_shore_sample(").expect("shore")..common.find("// Render coverage").expect("end")];
    let source = [
        r#"
struct Fx { area:vec4<f32>, caustic_center:vec4<f32> }
var<private> water_fx:Fx;
@group(0) @binding(0) var water_ground:texture_2d<f32>;
var<private> ocean_support:array<vec2<f32>,2>;
fn ocean_support_load(i:u32)->vec2<f32>{return ocean_support[i];}
@group(0) @binding(1) var<storage,read> probes:array<vec4<f32>>;
@group(0) @binding(2) var<storage,read_write> result:array<vec4<f32>>;
"#,
        weights,
        shore,
        r#"
@compute @workgroup_size(1)
fn main(@builtin(global_invocation_id) id:vec3<u32>) {
    let q=probes[id.x];
    water_fx.area=vec4<f32>(-320.0,-320.0,q.z,0.0);
    water_fx.caustic_center=vec4<f32>(water_fx.area.xy+vec2<f32>(q.z*0.5),0.0,0.0);
    let p=q.xy+water_fx.area.xy;
    let s=ocean_shore_sample(p,q.w);
    let e=0.01;
    let dx=(ocean_shallow_influence(p+vec2<f32>(e,0.0),q.w)-ocean_shallow_influence(p-vec2<f32>(e,0.0),q.w))/(2.0*e);
    let dy=(ocean_shallow_influence(p+vec2<f32>(0.0,e),q.w)-ocean_shallow_influence(p-vec2<f32>(0.0,e),q.w))/(2.0*e);
    result[id.x*2u]=vec4<f32>(s,dx);
    water_fx.area=vec4<f32>(0.0,0.0,q.z,0.0);
    water_fx.caustic_center=vec4<f32>(q.z*0.5,q.z*0.5,0.0,0.0);
    let translated=ocean_shallow_influence(q.xy,q.w);
    result[id.x*2u+1u]=vec4<f32>(dy,textureLoad(water_ground,vec2<i32>(31,31),0).xy,translated);
}
"#,
    ]
    .join(
        "
",
    );
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("production shore regression"),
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
    for fixture in 0..5 {
        let raw: Vec<[f32; 2]> = (0..4096)
            .map(|i| {
                let x = (i % 64) as f32;
                match fixture {
                    0 => [if x < 32.0 { 40.0 } else { 0.0 }, 20.0],
                    1 => [20.0 - ((x - 29.0) * 0.3).max(0.0), 20.0],
                    2 => [0.0, if x < 32.0 { 20.0 } else { 22.0 }],
                    3 => [40.0, 20.0],
                    _ => [0.0, 20.0],
                }
            })
            .collect();
        let ground = ground_texture(&device, &queue, &raw);
        let view = ground.create_view(&Default::default());
        let mut probes = Vec::new();
        for extent in [128.0, 160.0, 192.0, 256.0] {
            for i in 0..513 {
                probes.push([extent * (0.2 + 0.6 * i as f32 / 512.0), extent * 0.5, extent, 20.0]);
            }
            // All atlas joins, corners, and first/last texel-clamp joins.
            for x in [
                -0.01,
                0.0,
                0.01,
                12.0 - 0.01,
                12.0,
                12.0 + 0.01,
                extent / 128.0,
                extent - 0.01,
                extent,
                extent + 0.01,
            ] {
                for y in [0.0, 0.01, 6.0, 12.0, extent * 0.5, extent - 0.01, extent] {
                    probes.push([x, y, extent, 20.0]);
                }
            }
            for x in [30.5, 31.5, 32.5, 33.5, 34.5, 35.5] {
                for delta in [-0.001, 0.0, 0.001] {
                    probes.push([x * extent / 64.0 + delta, extent * 0.5, extent, 20.0]);
                }
            }
            probes.push([extent * 0.5, extent * 0.5, extent, 21.0]);
        }
        let input = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&probes),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let bytes = probes.len() as u64 * 32;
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
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: input.as_entire_binding(),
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
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(probes.len() as u32, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, bytes);
        queue.submit([encoder.finish()]);
        readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("shore map"));
        device.poll(wgpu::PollType::wait_indefinitely()).expect("shore poll");
        let mapped = readback.get_mapped_range(..).expect("mapped");
        let values = crate::readback::f32x4s(&mapped);
        for (i, q) in probes.iter().enumerate() {
            let s = values[i * 2];
            let extra = values[i * 2 + 1];
            assert!(s.iter().all(|v| v.is_finite()));
            assert!((s[0] - extra[3]).abs() < 0.00002, "negative origin / recenter invariance");
            let chop = glam::Vec3::new(0.28, -0.13, 0.7);
            let analytic = (glam::Vec3::X + chop * s[1]).cross(glam::Vec3::Y + chop * s[2]).normalize();
            let numerical = (glam::Vec3::X + chop * s[3]).cross(glam::Vec3::Y + chop * extra[0]).normalize();
            assert!((analytic - numerical).length() < 0.0006, "chopped final tangents");
            assert!(s[0] >= -1e-6 && s[0] <= 1.000001);
            assert!((s[1] - s[3]).abs() < 0.0005, "dx fixture={fixture} q={q:?} s={s:?}");
            assert!((s[2] - extra[0]).abs() < 0.0005, "dy {q:?} {s:?} {extra:?}");
            assert_eq!(extra[1].to_bits(), raw[31 * 64 + 31][0].to_bits());
            assert_eq!(extra[2].to_bits(), raw[31 * 64 + 31][1].to_bits());
            let cell = q[2] / 64.0;
            let interior = q[..2].iter().all(|v| *v >= 3.5 * cell + 12.0 && *v <= q[2] - 5.5 * cell - 12.0);
            if interior {
                let x = (q[0] * 64.0 / q[2] - 0.5).clamp(0.0, 63.0);
                let j = x.floor() as usize;
                let f = x.fract();
                let bed = raw[j][0] * (1.0 - f) + raw[(j + 1).min(63)][0] * f;
                let t = ((q[3] - bed - 0.08) / 2.32).clamp(0.0, 1.0);
                let old = t * t * (3.0 - 2.0 * t);
                assert!(s[0] <= old + 1e-6, "no positive overshoot {q:?} {s:?} old={old}");
                if old == 0.0 || q[3] == 21.0 {
                    assert_eq!(s[0], 0.0);
                }
                if fixture == 4 && q[3] == 20.0 {
                    assert!((s[0] - 1.0).abs() < 1e-6);
                    assert!(s[1].abs() < 1e-6 && s[2].abs() < 1e-6);
                }
                if fixture == 2 && q[0] >= q[2] * 0.5 {
                    assert_eq!(s[0], 0.0, "other plane");
                }
            }
            if q[0] <= 0.0 || q[0] >= q[2] || q[1] <= 0.0 || q[1] >= q[2] {
                assert_eq!(&s[..3], &[1.0, 0.0, 0.0]);
            }
        }
    }
}

// Samples the production field and uploaded conservative controls. This is a
// finite regression sweep, not a universal trough-clearance or facet proof.
#[test]
fn water_ocean_height_actual_field_clearance_and_tangents_gpu() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("height adapter");
    eprintln!("height clearance adapter {:?}", adapter.get_info());
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).expect("height device");
    let common = crate::COMMON_SHADER;
    let load = &common[common.find("fn ocean_support_load(").unwrap()..common.find("// Dedicated history uses").unwrap()];
    let kernels = format!("{}{}", load, crate::ocean_test_kernel());
    let kernel = kernels.as_str();
    let source = [r#"
struct Family { rotations:vec4<f32>, state:vec4<f32> }
struct Wave { macro_wave:Family, micro_wave:Family }
struct Fx { area:vec4<f32>, caustic_center:vec4<f32>, wave_frame:Wave,ocean_compare:vec4<f32> }
struct Frame { camera_pos:vec4<f32> }
var<private> water_fx:Fx;var<private> frame:Frame;
@group(0) @binding(0) var<storage,read> ocean_field:array<vec4<f32>>;
@group(0) @binding(1) var<storage,read> probes:array<vec4<f32>>;
@group(0) @binding(2) var<storage,read_write> result:array<vec4<f32>>;
@group(0) @binding(3) var water_ground:texture_2d<f32>;
@group(0) @binding(4) var ocean_support:texture_2d<f32>;
fn water_fx_on(bit:u32)->bool{return true;}
fn water_fx_bed(p:vec2<f32>)->vec2<f32>{return vec2<f32>(0.0,20.0);}
"#, kernel, r#"
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id:vec3<u32>){
 if(id.x>=arrayLength(&probes)){return;}
 let q=probes[id.x];let p=q.xy;
 water_fx.area=vec4<f32>(0.0,0.0,q.z,0.0);
 water_fx.caustic_center=vec4<f32>(q.z*0.5,q.z*0.5,0.5,0.0);
 water_fx.wave_frame.macro_wave=Family(vec4<f32>(1.0,0.0,1.0,0.0),vec4<f32>(0.0,2.0,0.0,0.0));
 water_fx.wave_frame.micro_wave=water_fx.wave_frame.macro_wave;
 frame.camera_pos=vec4<f32>(q.z*0.5+q.w,q.z*0.5,22.0,0.0);
 let d=ocean_render_displacement(p,20.0);
 let e=0.01;
 let dx=vec3<f32>(1.0,0.0,0.0)+(ocean_render_displacement(p+vec2<f32>(e,0.0),20.0)-ocean_render_displacement(p-vec2<f32>(e,0.0),20.0))/((p.x+e)-(p.x-e));
 let dy=vec3<f32>(0.0,1.0,0.0)+(ocean_render_displacement(p+vec2<f32>(0.0,e),20.0)-ocean_render_displacement(p-vec2<f32>(0.0,e),20.0))/((p.y+e)-(p.y-e));
 result[id.x*4u]=vec4<f32>(d,length(normalize(cross(dx,dy))-ocean_normal(p,20.0)));
 let baseline=ocean_band_sample(p,0u).d*ocean_shallow_influence(p,20.0)*(1.0-smoothstep(128.0,256.0,distance(p,frame.camera_pos.xy)));
 let eligibility=ocean_height_eligibility(p,20.0);
 result[id.x*4u+1u]=vec4<f32>(baseline,eligibility.x);
 let broad=ocean_band_sample(p,0u);let boosted=ocean_height_sample(p,20.0,0u);
 result[id.x*4u+2u]=vec4<f32>(broad.d.z,boosted.d.z,length(ocean_height_sample(p,20.0,1u).d-ocean_band_sample(p,1u).d),0.0);
 let qx=(ocean_height_eligibility(p+vec2<f32>(e,0.0),20.0).x-ocean_height_eligibility(p-vec2<f32>(e,0.0),20.0).x)/((p.x+e)-(p.x-e));
 let qy=(ocean_height_eligibility(p+vec2<f32>(0.0,e),20.0).x-ocean_height_eligibility(p-vec2<f32>(0.0,e),20.0).x)/((p.y+e)-(p.y-e));
 let nx=vec3<f32>(1.0,0.0,0.0)+(dx-vec3<f32>(1.0,0.0,0.0))*((p.x+e)-(p.x-e))/(2.0*e);
 let ny=vec3<f32>(0.0,1.0,0.0)+(dy-vec3<f32>(0.0,1.0,0.0))*((p.y+e)-(p.y-e))/(2.0*e);
 result[id.x*4u+3u]=vec4<f32>(eligibility.y-qx,eligibility.z-qy,ocean_height_eligibility(p,21.0).x,length(normalize(cross(nx,ny))-ocean_normal(p,20.0)));
 let e2=0.02;
 let dx2=vec3<f32>(1.0,0.0,0.0)+(ocean_render_displacement(p+vec2<f32>(e2,0.0),20.0)-ocean_render_displacement(p-vec2<f32>(e2,0.0),20.0))/((p.x+e2)-(p.x-e2));
 let dy2=vec3<f32>(0.0,1.0,0.0)+(ocean_render_displacement(p+vec2<f32>(0.0,e2),20.0)-ocean_render_displacement(p-vec2<f32>(0.0,e2),20.0))/((p.y+e2)-(p.y-e2));
 result[id.x*4u+2u].w=length(normalize(cross(dx2,dy2))-ocean_normal(p,20.0));
}
"#].join("
");
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("height safety production kernels"),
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
    let mut ocean = super::OceanGpu::new(&device);
    let settings = crate::WaterEffects {
        experimental_ocean: true,
        macro_amplitude: 2.0,
        micro_amplitude: 2.0,
        ocean_choppiness: 2.0,
        ocean_swell_length: 0.5,
        ..Default::default()
    };
    let mut introduced = 0;
    let mut normal_failures = 0;
    let mut worst = 0.0_f32;
    for extent in [128.0, 160.0, 192.0, 256.0] {
        for (fixture, slope) in [("gentle", 0.03_f32), ("steep", 4.0), ("deep", 0.0)] {
            // Plane crosses the left atlas apron as well as interior shallow water.
            let raw: Vec<_> = (0..4096)
                .map(|i| {
                    let x = (i % 64) as f32 + 0.5;
                    [
                        if slope == 0.0 {
                            0.0
                        } else {
                            20.0 - (x * extent / 64.0 - 2.0) * slope
                        },
                        20.0,
                    ]
                })
                .collect();
            // Independent fixed2m known-depth lattice. This fixture's bed is
            // exactly the same plane (with the same clamped edge) as raw64.
            let n = crate::ocean_support::SIZE;
            let bed: Vec<_> = (0..n * n)
                .map(|i| {
                    let x = (i % n) as f32 * 2.0 + 1.0;
                    let y = (i / n) as f32 * 2.0 + 1.0;
                    if x >= extent || y >= extent {
                        None
                    } else {
                        let depth = if slope == 0.0 {
                            20.0
                        } else {
                            (x.clamp(extent / 128.0, extent - extent / 128.0) - 2.0) * slope
                        };
                        Some([20.0 - depth, 20.0])
                    }
                })
                .collect();
            let controls = crate::ocean_support::controls(&bed);
            let mut payload = vec![[0.0, 0.0], [1.0, 0.0]];
            payload.extend_from_slice(&controls);
            let support = support_texture(&device, &queue, &payload);
            let support_view = support.create_view(&Default::default());
            let ground = ground_texture(&device, &queue, &raw);
            let view = ground.create_view(&Default::default());
            let mut probes = Vec::new();
            for camera_offset in [0.0, 160.0] {
                for y in 0..64 {
                    for x in 0..256 {
                        probes.push([
                            (x as f32 + 0.25) * extent / 256.0,
                            (y as f32 + 0.37) * extent / 64.0,
                            extent,
                            camera_offset,
                        ]);
                    }
                }
            }
            for x in [-0.01, 0.0, 0.01, extent - 0.01, extent, extent + 0.01] {
                probes.push([x, extent * 0.5, extent, 0.0]);
            }
            let input = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: bytemuck::cast_slice(&probes),
                usage: wgpu::BufferUsages::STORAGE,
            });
            let bytes = probes.len() as u64 * 64;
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
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(&support_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: ocean.buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: input.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: output.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                ],
            });
            let mut baseline_hits = 0;
            let mut candidate_hits = 0;
            let mut max_normal = 0.0_f32;
            let mut max_nominal = 0.0_f32;
            let mut max_refined = 0.0_f32;
            let mut max_q = 0.0_f32;
            for time in [0.0, 3.25, 10.0, 25.0] {
                ocean.prepare(&queue, settings, time);
                let mut encoder = device.create_command_encoder(&Default::default());
                ocean.encode(&mut encoder);
                {
                    let mut pass = encoder.begin_compute_pass(&Default::default());
                    pass.set_pipeline(&pipeline);
                    pass.set_bind_group(0, &group, &[]);
                    pass.dispatch_workgroups((probes.len() as u32).div_ceil(64), 1, 1);
                }
                encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, bytes);
                queue.submit([encoder.finish()]);
                readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("clearance map"));
                device.poll(wgpu::PollType::wait_indefinitely()).expect("clearance poll");
                let mapped = readback.get_mapped_range(..).expect("mapped");
                let values = crate::readback::f32x4s(&mapped);
                for (p, v) in probes.iter().zip(values.as_chunks::<4>().0) {
                    max_normal = max_normal.max(v[0][3]);
                    max_nominal = max_nominal.max(v[3][3]);
                    max_refined = max_refined.max(v[2][3]);
                    max_q = max_q.max(v[1][3]);
                    assert_eq!(&v[0][..2], &v[1][..2], "XY unchanged");
                    if v[1][3] == 0.0 {
                        assert_eq!(&v[0][..3], &v[1][..3], "exact baseline without verified support");
                    }
                    // Exact terrain fixture at moved XY, NOT undisplaced depth.
                    let depth = if slope == 0.0 {
                        20.0
                    } else {
                        ((p[0] + v[0][0]).clamp(extent / 128.0, extent - extent / 128.0) - 2.0) * slope
                    };
                    assert_eq!(v[2][2], 0.0, "micro unchanged");
                    assert!((v[2][1] - v[2][0] * (1.0 + 2.0 * v[1][3])).abs() < 1e-6, "broad gain");
                    assert!(v[3][0].abs() < 0.0002 && v[3][1].abs() < 0.0002, "eligibility gradient");
                    assert_eq!(v[3][2], 0.0, "wrong level");
                    if p[0] <= 0.0 || p[0] >= extent {
                        assert_eq!(v[1][3], 0.0);
                    }
                    if v[1][3] > 0.0 {
                        assert!(depth >= 6.0, "moved corner clearance support");
                        // Independently evaluate the SAME valid2m bilinear bed
                        // used to build support, at actual GPU-moved XY.
                        let x = (p[0] + v[0][0]) * 0.5 - 0.5;
                        let y = (p[1] + v[0][1]) * 0.5 - 0.5;
                        let ix = x.floor() as usize;
                        let iy = y.floor() as usize;
                        let corners = [
                            bed[iy * n + ix],
                            bed[iy * n + ix + 1],
                            bed[(iy + 1) * n + ix],
                            bed[(iy + 1) * n + ix + 1],
                        ];
                        let h = corners.map(|c| {
                            let c = c.expect("positive support requires known moved corners");
                            assert_eq!(c[1], 20.);
                            assert!(20. - c[0] >= 6.);
                            c[0]
                        });
                        let a = h[0] + (h[1] - h[0]) * x.fract();
                        let b = h[2] + (h[3] - h[2]) * x.fract();
                        let moved_depth = 20. - (a + (b - a) * y.fract());
                        assert!(moved_depth + v[0][2] >= -0.0001, "same retained2m bed candidate clearance");
                    }
                    if depth <= 0.0 {
                        continue;
                    }
                    let baseline = depth + v[1][2];
                    let candidate = depth + v[0][2];
                    baseline_hits += usize::from(baseline < -1e-4);
                    candidate_hits += usize::from(candidate < -1e-4);
                    if baseline >= 0.0 && candidate < -1e-4 {
                        introduced += 1;
                        if candidate < worst {
                            worst = candidate;
                            eprintln!(
                                "NEW penetration {fixture} extent={extent} time={time} p={p:?} d={:?} baseline_clearance={baseline} candidate_clearance={candidate}",
                                v[0]
                            );
                        }
                    }
                }
                drop(mapped);
                readback.unmap();
            }
            eprintln!(
                "clearance {fixture} extent={extent} baseline_hits={baseline_hits} candidate_hits={candidate_hits} max_normal_error={max_normal} nominal_e01={max_nominal} represented_e02={max_refined} max_q={max_q}"
            );
            if fixture == "deep" {
                assert!(max_q > 0.9999, "full threefold deep gain exercised");
            }
            normal_failures += usize::from(max_normal >= 0.0002 || max_refined >= 0.0002);
        }
    }
    assert_eq!(
        introduced, 0,
        "STOP PROMOTION: newly introduced wet trough penetration, worst {worst}m; normal failures {normal_failures}"
    );
    assert_eq!(normal_failures, 0, "production analytic tangent tolerance 0.0002");
}

#[test]
fn water_ocean_height_upload_preserves_xyz_without_local_height_eligibility() {
    use crate::water_effects::ocean_ground_upload;
    let mut raw = vec![[0.0, 20.0]; 4096];
    for fixture in 0..6 {
        raw[32 * 64 + 32] = match fixture {
            0 => [0.0, 20.0],
            1 => [14.0, 20.0],
            2 => [-80.0, 20.0], // Actual viewer unknown sentinel.
            3 => [f32::NAN, 20.0],
            4 => [0.0, 22.0],
            _ => [f32::INFINITY, 20.0],
        };
        let uploaded = ocean_ground_upload(&raw);
        for y in 0_i32..64 {
            for x in 0_i32..64 {
                let i = (y * 64 + x) as usize;
                assert_eq!(uploaded[i][0].to_bits(), raw[i][0].to_bits());
                assert_eq!(uploaded[i][1].to_bits(), raw[i][1].to_bits());
                // Independent accepted radius-two Z construction, unchanged.
                let mut z = 1.0_f32;
                for dy in -2..=2 {
                    for dx in -2..=2 {
                        let v = raw[((y + dy).clamp(0, 63) * 64 + (x + dx).clamp(0, 63)) as usize];
                        let t = ((v[1] - v[0] - 0.08) / 2.32).clamp(0.0, 1.0);
                        z = z.min(if v[0].is_finite() && v[1].is_finite() && v[1] == raw[i][1] {
                            t * t * (3.0 - 2.0 * t)
                        } else {
                            0.0
                        });
                    }
                }
                assert_eq!(uploaded[i][2].to_bits(), z.to_bits());
                let mut column = f32::INFINITY;
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        let [bed, plane] = raw[((y + dy).clamp(0, 63) * 64 + (x + dx).clamp(0, 63)) as usize];
                        column = column.min(if bed.is_finite() && plane == raw[i][1] { plane - bed } else { 0.0 });
                    }
                }
                assert_eq!(uploaded[i][3], crate::water_effects::coast_column(column));
            }
        }
    }
}

#[test]
fn water_ocean_height_radius_four_covers_all_moved_bilinear_corners() {
    // Source cell i=0 without loss of generality. Cubic contributors c=-1..2.
    // |Daxis|<=|Dxy|<=2.34m and cell>=2m give moved cell j=-2..2;
    // its corners j,j+1 lie in [-2,3], contained in EVERY [c-4,c+4].
    for extent in [128.0_f64, 160.0, 192.0, 256.0] {
        for f in [0.0, 0.00001, 0.5, 0.99999] {
            for displacement in [-2.34, 0.0, 2.34] {
                let j = (f + displacement / (extent / 64.0)).floor() as i32;
                for c in -1..=2 {
                    for corner in [j, j + 1] {
                        assert!((c - 4..=c + 4).contains(&corner));
                    }
                }
            }
        }
    }
    // Thus positive q means depth>6m at every moved corner; convex bilinear
    // depth>6m exceeds the full broad vertical L1 maximum5.4m by>=0.6m.
    const { assert!(6.0 - 0.9 * 2.0 * super::BROAD_HEIGHT_GAIN >= 0.59999) };
}

#[test]
fn water_ocean_support_fixed_world_recenter_quality_normals_gpu() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("support adapter");
    eprintln!("stable support GPU {:?}", adapter.get_info());
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).expect("support device");
    let common = crate::COMMON_SHADER;
    let load = &common[common.find("fn ocean_support_load(").unwrap()..common.find("// Dedicated history uses").unwrap()];
    let kernels = format!("{}{}", load, crate::ocean_test_kernel());
    let kernel = kernels.as_str();
    let source = [
        r#"
struct Family { rotations:vec4<f32>, state:vec4<f32> }
struct Wave { macro_wave:Family, micro_wave:Family }
struct Fx { area:vec4<f32>, caustic_center:vec4<f32>, wave_frame:Wave,ocean_compare:vec4<f32> }
struct Frame { camera_pos:vec4<f32> }
var<private> water_fx:Fx;var<private> frame:Frame;
@group(0) @binding(0) var<storage,read> ocean_field:array<vec4<f32>>;
@group(0) @binding(1) var ocean_support:texture_2d<f32>;
@group(0) @binding(2) var<storage,read_write> result:array<vec4<f32>>;
@group(0) @binding(3) var water_ground:texture_2d<f32>;
fn water_fx_on(bit:u32)->bool{return true;}
fn water_fx_bed(p:vec2<f32>)->vec2<f32>{return vec2<f32>(0.0,20.0);}
"#,
        kernel,
        r#"
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id:vec3<u32>){
 let index=id.x; if(index>=256u){return;}
 let p=vec2<f32>(-100.0+f32(index%16u)*3.1,-100.0+f32(index/16u)*3.7);
 // Different local quality/anchor deliberately cannot select height support.
 water_fx.area=vec4<f32>(300.0,300.0,ocean_support_load(1u).y,0.0);
 water_fx.caustic_center=vec4<f32>(0.0,0.0,1.0,0.0);
 water_fx.wave_frame.macro_wave=Family(vec4<f32>(1.0,0.0,1.0,0.0),vec4<f32>(0.0,1.0,0.0,0.0));
 water_fx.wave_frame.micro_wave=water_fx.wave_frame.macro_wave;
 frame.camera_pos=vec4<f32>(-64.0+(ocean_support_load(1u).y-128.0)*0.25,-64.0,22.0,0.0);
 let q=ocean_height_eligibility(p,20.0);let s=ocean_height_sample(p,20.0,0u);
 result[index*3u]=vec4<f32>(q,s.d.z);
 result[index*3u+1u]=vec4<f32>(ocean_normal(p,20.0),ocean_optical_displacement(p,20.0,0.0).z);
 let far=vec2<f32>(350.0,p.y);
 let optical_far=ocean_optical_height_sample(far,20.0,0u);let baseline_far=ocean_band_sample(far,0u);
 let far_error=length(optical_far.d-baseline_far.d)+length(optical_far.dx-baseline_far.dx)+length(optical_far.dy-baseline_far.dy);
 result[index*3u+2u]=vec4<f32>(ocean_optical_normal(p,20.0,0.0),far_error);
}
"#,
    ]
    .join("\n");
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("production stable support"),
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
    let mut ocean = super::OceanGpu::new(&device);
    ocean.prepare(
        &queue,
        crate::WaterEffects {
            experimental_ocean: true,
            ..Default::default()
        },
        3.25,
    );
    let ground = ground_texture(&device, &queue, &vec![[0., 20.]; 4096]);
    let view = ground.create_view(&Default::default());
    let bytes = 256 * 3 * 16;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: bytes,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: bytes,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let controls = crate::ocean_support::controls(&vec![Some([0., 20.]); crate::ocean_support::SIZE.pow(2)]);
    let mut reference = None;
    for (origin, quality, mode) in [
        ([-384., -384.], 128., 0),
        ([-416., -352.], 160., 0),
        ([-352., -416.], 192., 0),
        ([-448., -320.], 256., 0),
        ([-384., -384.], 128., 1), // unavailable metadata
        ([-384., -384.], 128., 2), // explicit unknown bed
        ([-384., -384.], 128., 3), // dry bed
        ([-384., -384.], 128., 4), // different plane
        ([-384., -384.], 128., 5), // mixed planes
    ] {
        let mut payload = vec![origin, [if mode == 1 { 0. } else { 1. }, quality]];
        let invalid;
        let selected = if mode >= 2 {
            let value = match mode {
                2 => None,
                3 => Some([20., 20.]),
                _ => Some([0., 21.]),
            };
            let bed = if mode == 5 {
                (0..crate::ocean_support::SIZE.pow(2))
                    .map(|i| Some([0., 20. + (i % 2) as f32]))
                    .collect()
            } else {
                vec![value; crate::ocean_support::SIZE.pow(2)]
            };
            invalid = crate::ocean_support::controls(&bed);
            &invalid
        } else {
            &controls
        };
        payload.extend_from_slice(selected);
        let support = support_texture(&device, &queue, &payload);
        let support_view = support.create_view(&Default::default());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: ocean.buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&support_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: output.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
            ],
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        ocean.encode(&mut encoder);
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(4, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, bytes);
        queue.submit([encoder.finish()]);
        readback.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let mapped = readback.get_mapped_range(..).unwrap();
        let values = crate::readback::f32x4s(&mapped);
        for v in values.as_chunks::<3>().0 {
            let expected = if mode == 0 { 1.0 } else { 0.0 };
            assert!((v[0][0] - expected).abs() < 0.000001);
            assert_eq!(v[2][3], 0.0, "far optical baseline survives cache edges");
        }
        if mode != 0 {
            drop(mapped);
            readback.unmap();
            continue;
        }
        if let Some(ref first) = reference {
            assert_eq!(
                &values, first,
                "fixed-world q/Z/analytic normals must be bit-identical across32m snaps and quality"
            );
        } else {
            reference = Some(values);
        }
        drop(mapped);
        readback.unmap();
    }
}

fn support_texture(device: &wgpu::Device, queue: &wgpu::Queue, payload: &[[f32; 2]]) -> wgpu::Texture {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("actual2m support texture"),
        size: wgpu::Extent3d {
            width: 384,
            height: 385,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rg32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d { x: 0, y: 384, z: 0 },
            aspect: wgpu::TextureAspect::All,
        },
        bytemuck::cast_slice(&payload[..2]),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: None,
            rows_per_image: None,
        },
        wgpu::Extent3d {
            width: 2,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        bytemuck::cast_slice(&payload[2..]),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(384 * 8),
            rows_per_image: None,
        },
        wgpu::Extent3d {
            width: 384,
            height: 384,
            depth_or_array_layers: 1,
        },
    );
    texture
}

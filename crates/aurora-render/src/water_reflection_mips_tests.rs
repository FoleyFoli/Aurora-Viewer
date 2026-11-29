//! Run the real HDR capture, mip reduction and ocean cone filter in order.
use super::*;
use wgpu::util::DeviceExt;

#[path = "water_reflection_lod_tests.rs"]
mod lod;

const STRIPES: &str = r#"
struct Out { @builtin(position) clip:vec4<f32>, @location(0) uv:vec2<f32> }
@vertex fn vs(@builtin(vertex_index) i:u32)->Out {
    let uv=vec2<f32>(f32((i<<1u)&2u),f32(i&2u));
    return Out(vec4<f32>(uv*vec2<f32>(2.,-2.)+vec2<f32>(-1.,1.),0.,1.),uv);
}
@fragment fn fs(in:Out)->@location(0) vec4<f32>{
    return vec4<f32>(0.5+0.4*sin(in.uv.y*6.2831853*48.),0.375,in.uv.y,1.);
}
"#;

#[test]
fn offshore_reflection_filters_capture_at_grazing_and_preserves_wet_ripples_gpu() {
    let _guard = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("adapter");
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).expect("device");
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let capture = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(STRIPES.into()),
    });
    let raster = device.create_render_pipeline_cached(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: None,
        vertex: wgpu::VertexState {
            module: &capture,
            entry_point: Some("vs"),
            buffers: &[],
            compilation_options: Default::default(),
        },
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &capture,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::TextureFormat::Rgba16Float.into())],
        }),
        multiview_mask: None,
        cache: None,
    });
    let source = include_str!("shaders/env.wgsl");
    let cone = &source[source.find("fn ocean_ray_uv_derivative(").unwrap()..source.find("fn ocean_swell_lit_crest(").unwrap()];
    let common = include_str!("shaders/common.wgsl");
    let coverage = &common[common.find("fn ocean_bed_coverage(").unwrap()..common.find("fn ocean_shallow_influence(").unwrap()];
    let wet = &common[common.find("fn ocean_ripple_wetness(").unwrap()..common.find("// Render coverage").unwrap()];
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(
            format!(
                "{cone}\n{coverage}\n{wet}\n{}",
                r#"
struct Fx { area:vec4<f32>, caustic_center:vec4<f32> }
const water_fx=Fx(vec4<f32>(0.,0.,64.,0.),vec4<f32>(32.,32.,0.,0.));
@group(0) @binding(0) var image:texture_2d<f32>;
@group(0) @binding(1) var linear:sampler;
@group(0) @binding(2) var<storage,read_write> result:array<vec4<f32>>;
@group(0) @binding(3) var water_ground:texture_2d<f32>;
@compute @workgroup_size(32)
fn sample_coast(@builtin(global_invocation_id) id:vec3<u32>){
    let distance=array<f32,4>(100.,250.,500.,1000.)[id.y];
    let view=normalize(vec3<f32>(0.,distance,-5.));
    let projection=mat4x4<f32>(vec4<f32>(1.,0.,0.,0.),vec4<f32>(0.,0.,0.,1.),vec4<f32>(0.,1.732,0.,0.),vec4<f32>(0.));
    let uv=vec2<f32>(0.5,0.25+(f32(id.x)+0.5)/512.);
    let sharp=textureSampleLevel(image,linear,uv,0.).rgb;
    let filtered=ocean_planar_radiance(image,linear,uv,projection,view,0.001286,1.);
    let horizon=ocean_planar_radiance(image,linear,uv,projection,view,0.001286,0.);
    let calm=ocean_planar_radiance(image,linear,uv,projection,view,0.,1.);
    let i=id.y*256u+id.x;
    result[i]=vec4<f32>(sharp.x,filtered);
    let wet=ocean_ripple_wetness(vec2<f32>(f32(24u+id.x%16u)+0.5,30.5),20.);
    let fresnel=ocean_filtered_fresnel(-view.z,0.001286,1.0);
    result[1024u+i]=vec4<f32>(length(horizon-sharp)+length(calm-sharp),wet,fresnel,sharp.b);
}"#
            )
            .into(),
        ),
    });
    let measure = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &shader,
        entry_point: Some("sample_coast"),
        compilation_options: Default::default(),
        cache: None,
    });
    let bed: Vec<[f32; 4]> = (0..4096)
        .map(|i| match i % 64 {
            31 => [19., 20., 0., 0.],
            32 => [23., 20., 0., 0.],
            _ => [0., 25., 0., 0.],
        })
        .collect();
    let bed = device
        .create_texture_with_data(
            &queue,
            &wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width: 64,
                    height: 64,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba32Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            bytemuck::cast_slice(&bed),
        )
        .create_view(&Default::default());
    let size = 32768;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: crate::readback::readback_size(size),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    for (width, height) in [(481, 271), (16, 16)] {
        let (surface, mips) = ReflectionMips::new(&device, width, height, &sampler);
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &measure.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&mips.sampled),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: output.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&bed),
                },
            ],
        });
        let mut enc = device.create_command_encoder(&Default::default());
        {
            let mut draw = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &surface,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            draw.set_pipeline(&raster);
            draw.draw(0..3, 0..1);
        }
        mips.encode(&mut enc);
        {
            let mut q = enc.begin_compute_pass(&Default::default());
            q.set_pipeline(&measure);
            q.set_bind_group(0, &group, &[]);
            q.dispatch_workgroups(8, 4, 1);
        }
        enc.copy_buffer_to_buffer(&output, 0, &read, 0, size);
        queue.submit([enc.finish()]);
        read.map_async(wgpu::MapMode::Read, .., |r| r.expect("map"));
        device.poll(wgpu::PollType::wait_indefinitely()).expect("poll");
        let data = crate::readback::f32x4s(&read.get_mapped_range(..).expect("bytes"));
        read.unmap();
        if width > 16 {
            lod::check_handoff(&device, &queue, &mips.sampled, &sampler);
        }
        for (i, records) in data[..1024].chunks_exact(256).enumerate() {
            let mut contrast = [0.0; 2];
            for (x, p) in records.iter().enumerate() {
                let control = data[1024 + i * 256 + x];
                assert_eq!(control[0], 0.0, "horizon/zero wave variance must match the sharp source");
                assert!(
                    (control[1] - f32::from(x % 16 == 7)).abs() < 1e-6,
                    "ripples only on wet ground at the matching level"
                );
                assert!(
                    (p[2] - 0.375).abs() < 0.0005 && (p[3] - control[3]).abs() < 0.004,
                    "constant/ramp bias {p:?}"
                );
                contrast[0] += (p[0] - 0.5).powi(2);
                contrast[1] += (p[1] - 0.5).powi(2);
            }
            if width > 16 {
                let ratio = (contrast[1] / contrast[0]).sqrt();
                eprintln!(
                    "capture {width}x{height}, eye 5m, distance {}m: retained stripe RMS {ratio:.4}, directional Fresnel {:.4}",
                    [100, 250, 500, 1000][i],
                    data[1024 + i * 256][2]
                );
                assert!(ratio < 0.25);
            }
        }
    }
}

#[path = "water_reflection_visibility_tests.rs"]
mod visibility;

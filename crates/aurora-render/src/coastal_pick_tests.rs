//! Production pick entry points: render-only terrain writes neither ID nor depth.
//! Material lighting is irrelevant here; production terrain_depth_mask runs with
//! an opaque constant material. Existing terrain_tests cover textured mask holes.
use crate::pipeline_cache::CachedPipelines;
use crate::{DrawRecord, flags};
use wgpu::util::DeviceExt;
fn structure<'a>(s: &'a str, name: &str) -> &'a str {
    let a = s.find(&format!("struct {name} {{")).unwrap();
    let b = a + s[a..].find("};").unwrap() + 2;
    &s[a..b]
}
fn function<'a>(s: &'a str, name: &str) -> &'a str {
    let a = s.find(&format!("fn {name}(")).unwrap();
    let mut depth = 0;
    for (i, c) in s[a..].char_indices() {
        if c == '{' {
            depth += 1;
        }
        if c == '}' {
            depth -= 1;
            if depth == 0 {
                return &s[a..a + i + 1];
            }
        }
    }
    panic!("missing function end")
}
#[test]
fn water_coast_render_only_pick_writes_no_id_or_depth_on_gpu() {
    let _gpu = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("coastal GPU adapter");
    eprintln!("coastal pick GPU: {:?}", adapter.get_info());
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    let common = include_str!("shaders/common.wgsl");
    let env = include_str!("shaders/env.wgsl");
    let flag_line = common.lines().find(|l| l.starts_with("const FLAG_RENDER_ONLY_TERRAIN:")).unwrap();
    assert!(flag_line.contains(&format!("{}u", flags::RENDER_ONLY_TERRAIN)));
    let mut records = [DrawRecord::default(); 3];
    records[0].flags[0] = flags::TERRAIN | flags::PBR | flags::ALPHA_MASK;
    records[0].params[0] = 0.8;
    records[1] = records[0];
    records[1].flags[0] |= flags::RENDER_ONLY_TERRAIN;
    records[1].params[0] = 0.9;
    records[2] = records[0];
    records[2].params[0] = 0.4;
    let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("ordinary and coastal pick records"),
        contents: bytemuck::cast_slice(&records),
        usage: wgpu::BufferUsages::STORAGE,
    });
    for masked in [false, true] {
        let out = if masked { "TerrainPbrOut" } else { "TerrainOut" };
        let fragment = if masked { "fs_terrain_pick_mask" } else { "fs_terrain_pick" };
        let source = format!(
            r#"
{}
{}
{flag_line}
const FLAG_ALPHA_MASK:u32=2u;
@group(0) @binding(0) var<storage,read> records:array<DrawRecord>;
@group(0) @binding(1) var lin_clamp:sampler;
struct TerrainMaterial {{color:vec4<f32>,cutoff:f32}}
fn terrain_material(input:TerrainPbrOut,dx:vec3<f32>,dy:vec3<f32>,bx:vec2<f32>,by:vec2<f32>,a:bool,s:sampler)->TerrainMaterial{{return TerrainMaterial(vec4<f32>(1.0),0.5);}}
{}
{}
@vertex fn vs(@builtin(vertex_index) v:u32,@builtin(instance_index) record:u32)->{out}{{
    let p=array<vec2<f32>,3>(vec2<f32>(-1.0,-1.0),vec2<f32>(3.0,-1.0),vec2<f32>(-1.0,3.0));
    var o:{out};o.clip=vec4<f32>(p[v],records[record].params.x,1.0);o.record=record;o.uv=vec2<f32>(0.0);return o;
}}
"#,
            structure(common, "DrawRecord"),
            format_args!(
                "{}
{}",
                structure(env, "TerrainOut"),
                structure(env, "TerrainPbrOut")
            ),
            function(env, "terrain_depth_mask"),
            format_args!("@fragment {}", function(env, fragment))
        );
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("production terrain pick cuts"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipe = device.create_render_pipeline_cached(&wgpu::RenderPipelineDescriptor {
            label: Some("coastal pick no-write regression"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Greater),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(fragment),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::TextureFormat::Rgba32Uint.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&Default::default());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });
        let (color, color_view) = crate::renderer::make_view(
            &device,
            "coastal IDs",
            4,
            1,
            wgpu::TextureFormat::Rgba32Uint,
            1,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let (depth, depth_view) = crate::renderer::make_view(
            &device,
            "coastal depth",
            4,
            1,
            wgpu::TextureFormat::Depth32Float,
            1,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 512,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &color_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_pipeline(&pipe);
            pass.set_bind_group(0, &group, &[]);
            for (x, draws) in [vec![1u32], vec![2, 1], vec![1, 2], vec![0, 2]].into_iter().enumerate() {
                pass.set_scissor_rect(x as u32, 0, 1, 1);
                for record in draws {
                    pass.draw(0..3, record..record + 1);
                }
            }
        }
        for (texture, aspect, offset) in [(&color, wgpu::TextureAspect::All, 0), (&depth, wgpu::TextureAspect::DepthOnly, 256)] {
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: Default::default(),
                    aspect,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &readback,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset,
                        bytes_per_row: Some(256),
                        rows_per_image: Some(1),
                    },
                },
                wgpu::Extent3d {
                    width: 4,
                    height: 1,
                    depth_or_array_layers: 1,
                },
            );
        }
        queue.submit([encoder.finish()]);
        readback.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let bytes = readback.get_mapped_range(..).unwrap();
        for (x, (id, z)) in [(0u32, 0.0f32), (3, 0.4), (3, 0.4), (1, 0.8)].into_iter().enumerate() {
            let got = u32::from_le_bytes(bytes[x * 16..x * 16 + 4].try_into().unwrap());
            let depth = f32::from_le_bytes(bytes[256 + x * 4..260 + x * 4].try_into().unwrap());
            assert_eq!(got, id, "masked={masked}, case{x}");
            assert!((depth - z).abs() < 1e-6, "masked={masked}, case{x}: depth{depth} !={z}");
        }
    }
}

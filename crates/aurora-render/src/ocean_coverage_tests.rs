//! Numeric offscreen water raster: production optical helpers and displaced source XY.
use crate::pipeline_cache::CachedPipelines;
use wgpu::util::DeviceExt;
#[test]
fn water_ocean_coverage_native_roi_gpu() {
    run_coverage(false);
}
#[test]
fn water_ocean_horizon_distinct_passes_gpu() {
    run_coverage(true);
}
fn run_coverage(horizon: bool) {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("raster adapter");
    eprintln!("raster adapter {:?}", adapter.get_info());
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: wgpu::Features::FLOAT32_BLENDABLE | wgpu::Features::DEPTH_CLIP_CONTROL,
        ..Default::default()
    }))
    .expect("raster device");
    let env = include_str!("shaders/env.wgsl").replace("\r\n", "\n");
    let c = env.find("fn water_interface_depth(").expect("interface depth");
    let d = c
        + env[c..]
            .find(
                "
}
",
            )
            .expect("depth end")
        + 2;
    let gate_start = env.find("        let depth=water_interface_depth(in.clip.w);").expect("gate");
    let gate_end = gate_start
        + env[gate_start..].find("if(depth+tolerance<first){discard;}").expect("gate end")
        + "if(depth+tolerance<first){discard;}".len();
    let gate = env[gate_start..gate_end]
        .replace("in.world_pos", "in.world")
        .replace("textureLoad(water_interface,", "textureLoad(first_depth,");
    // Historical f0a7dde candidate, retained ONLY in this experiment after
    // human rejection for black horizon bands. Production uses the old gate.
    let old_tolerance = "let tolerance=0.6*(abs(dpdx(depth))+abs(dpdy(depth)))+0.000001;";
    assert!(gate.contains(old_tolerance));
    let gate=gate.replace(old_tolerance, "").replace("if(depth+tolerance<first){discard;}",
        "let tolerance=select(max(depth,first)*0.0000005,0.6*(abs(dpdx(depth))+abs(dpdy(depth)))+0.000001,WATER_MULTISAMPLED);if(depth+tolerance<first){discard;}");
    let source = format!(
        "{}\n{}\n{}\n{}",
        r#"
struct Frame { camera_pos:vec4<f32>,view_proj:mat4x4<f32> }
struct Params { vp:mat4x4<f32>, eye:vec4<f32>, reference_scale:vec4<f32> }
@group(0) @binding(3) var<uniform> params:Params;
@group(0) @binding(5) var first_depth:texture_depth_2d;
struct Family { rotations:vec4<f32>, state:vec4<f32> }
struct Wave { macro_wave:Family, micro_wave:Family }
struct Fx { area:vec4<f32>, caustic_center:vec4<f32>, wave_frame:Wave,ocean_compare:vec4<f32> }
var<private> frame:Frame;
var<private> water_fx:Fx;
var<private> waves_on:bool;
var<private> WATER_MULTISAMPLED:bool;
@group(0) @binding(2) var water_ground:texture_2d<f32>;
var<private> ocean_support:array<vec2<f32>,2>;
fn ocean_support_load(i:u32)->vec2<f32>{if(i==0u){return vec2<f32>(-384.0);}if(i==1u){return vec2<f32>(1.0,0.0);}return vec2<f32>(20.0,params.reference_scale.y);}

@group(0) @binding(4) var<storage,read> mesh_points:array<vec4<f32>>;
@group(0) @binding(1) var<storage,read> ocean_field:array<vec4<f32>>;
fn water_fx_on(bit:u32)->bool{return waves_on;}
fn water_fx_bed(p:vec2<f32>)->vec2<f32>{
    return vec2<f32>(0.0,20.0);
}
"#,
        crate::ocean_test_kernel(),
        &env[c..d],
        r#"
const PI:f32=3.141592653589793;
fn setup(){
 frame.camera_pos=params.eye;frame.view_proj=params.vp;waves_on=true;WATER_MULTISAMPLED=params.reference_scale.z<0.5;
 water_fx.area=vec4<f32>(0.0,0.0,128.0,0.0);water_fx.caustic_center=vec4<f32>(0.0,0.0,0.5,0.0);
 water_fx.wave_frame.macro_wave=Family(vec4<f32>(1.0,0.0,1.0,0.0),vec4<f32>(0.0,1.0,0.0,0.0));
 water_fx.wave_frame.micro_wave=water_fx.wave_frame.macro_wave;
}
struct Out {@builtin(position) clip:vec4<f32>,@location(0) world:vec3<f32>,@location(1) source:vec2<f32>}
fn vertex(i:u32)->Out {
 setup();
 let xy=mesh_points[i].xy;
 let wp=vec3<f32>(xy,20.0)+ocean_render_displacement(xy,20.0);
 return Out(params.vp*vec4<f32>(wp,1.0),wp,xy);
}
@vertex fn vs(@builtin(vertex_index) i:u32)->Out {return vertex(i);}
@vertex fn vs_interface(@builtin(vertex_index) i:u32)->Out {
 var o=vertex(i);o.clip.z=o.clip.w*0.5;return o;
}
struct Pixel {@location(0) normal:vec4<f32>,@location(1) source:vec4<f32>}
@fragment fn fs(in:Out)->Pixel {
 setup();
 PRODUCTION_GATE
 let gap=max(first-depth,0.0);
 return Pixel(vec4<f32>(1.0,gap,0.0,1.0),vec4<f32>(in.source,gap,1.0));
}
@fragment fn interface_fs(in:Out)->@builtin(frag_depth) f32 {
 setup();return water_interface_depth(in.clip.w);
}

"#
    );
    let source = source.replace("PRODUCTION_GATE", &gate);
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("numeric water raster"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline = device.create_render_pipeline_cached(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState {
            unclipped_depth: horizon,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[
                Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba32Float,
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent::REPLACE,
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                }),
                Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba32Float,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                }),
            ],
        }),
        multiview_mask: None,
        cache: None,
    });
    let interface_pipe = device.create_render_pipeline_cached(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_interface"),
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
            entry_point: Some("interface_fs"),
            compilation_options: Default::default(),
            targets: &[],
        }),
        multiview_mask: None,
        cache: None,
    });
    let mut ocean = super::OceanGpu::new(&device);
    ocean.prepare(
        &queue,
        crate::WaterEffects {
            experimental_ocean: true,
            ocean_swell_length: 0.5,
            ocean_choppiness: 2.0,
            ..Default::default()
        },
        3.25,
    );
    let mut encoder = device.create_command_encoder(&Default::default());
    ocean.encode(&mut encoder);
    queue.submit([encoder.finish()]);
    let ground = super::grid_tests::ground_texture(&device, &queue, &vec![[0.0, 20.0]; 4096]);
    let ground_view = ground.create_view(&Default::default());
    let mut baseline_coverage = std::collections::HashMap::new();
    for path in 0..if horizon { 12 } else { 24 } {
        for tick in 0..if horizon { 2 } else { 4 } {
            let range = 100.0 + tick as f32 * 100.0 / 3.0;
            let angle = [0.5_f32, 2.0, 5.0, 15.0, 25.0, 45.0][path as usize % 6].to_radians() * if path < 12 { 1.0 } else { -1.0 };
            let eye = if horizon {
                glam::Vec3::new(127.0 + tick as f32 * 0.3, -128.0, 40.0)
            } else {
                glam::Vec3::new(0.0, -range * angle.cos(), 20.0 + range * angle.sin())
            };
            let z = if horizon {
                glam::Vec3::new((tick as f32 * 0.01).sin() * angle.cos(), -angle.cos(), angle.sin()).normalize()
            } else {
                (eye - glam::Vec3::new(0.0, 0.0, 20.0)).normalize()
            };
            let x = glam::Vec3::Z.cross(z).normalize();
            let y = z.cross(x);
            let view = glam::Mat4::from_cols_array(&[
                x.x,
                y.x,
                z.x,
                0.0,
                x.y,
                y.y,
                z.y,
                0.0,
                x.z,
                y.z,
                z.z,
                0.0,
                -x.dot(eye),
                -y.dot(eye),
                -z.dot(eye),
                1.0,
            ]);
            let f = 1.0 / (30_f32.to_radians().tan());
            let a = 1000.0 / (0.1 - 1000.0);
            let mut proj = glam::Mat4::from_cols_array(&[
                f * 800.0 / 32.0,
                0.0,
                0.0,
                0.0,
                0.0,
                f * 800.0 / 32.0,
                0.0,
                0.0,
                0.0,
                0.0,
                a,
                -1.0,
                0.0,
                0.0,
                a * 0.1,
                0.0,
            ]);
            if horizon {
                proj = glam::camera::rh::proj::directx::perspective_infinite_reverse(std::f32::consts::FRAC_PI_3, 1.6, 0.1);
            }
            let vp = proj * view;
            let mut params = vp.to_cols_array().to_vec();
            params.extend_from_slice(&eye.extend(0.0).to_array());
            params.extend_from_slice(&[1.0, 1.0, ((path % 12) / 6) as f32, 0.0]);
            let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: bytemuck::cast_slice(&params),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
            let mesh = if horizon {
                super::zoom_tests::production_horizon_mesh(eye)
            } else {
                production_mesh(eye)
            };
            let mesh_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: bytemuck::cast_slice(&mesh),
                usage: wgpu::BufferUsages::STORAGE,
            });
            let mut images = Vec::new();
            for &size in if horizon { &[1280_u32][..] } else { &[32_u32, 128, 256][..] } {
                let height = if horizon { 800 } else { size };
                queue.write_buffer(
                    &uniform,
                    80,
                    bytemuck::cast_slice(&[size as f32 / 32.0, 1.0, ((path % 12) / 6) as f32, 0.0]),
                );
                let dt = device.create_texture(&wgpu::TextureDescriptor {
                    label: None,
                    size: wgpu::Extent3d {
                        width: size,
                        height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Depth32Float,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                });
                let dv = dt.create_view(&Default::default());
                let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: None,
                    layout: &pipeline.get_bind_group_layout(0),
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 5,
                            resource: wgpu::BindingResource::TextureView(&dv),
                        },
                        wgpu::BindGroupEntry {
                            binding: 4,
                            resource: mesh_buffer.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: ocean.buffer.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(&ground_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: uniform.as_entire_binding(),
                        },
                    ],
                });
                let igroup = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: None,
                    layout: &interface_pipe.get_bind_group_layout(0),
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 4,
                            resource: mesh_buffer.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: ocean.buffer.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(&ground_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: uniform.as_entire_binding(),
                        },
                    ],
                });
                let textures: Vec<_> = (0..2)
                    .map(|_| {
                        device.create_texture(&wgpu::TextureDescriptor {
                            label: None,
                            size: wgpu::Extent3d {
                                width: size,
                                height,
                                depth_or_array_layers: 1,
                            },
                            mip_level_count: 1,
                            sample_count: 1,
                            dimension: wgpu::TextureDimension::D2,
                            format: wgpu::TextureFormat::Rgba32Float,
                            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                            view_formats: &[],
                        })
                    })
                    .collect();
                let views: Vec<_> = textures.iter().map(|t| t.create_view(&Default::default())).collect();
                let readback = device.create_buffer(&wgpu::BufferDescriptor {
                    label: None,
                    size: u64::from(size * height * 32),
                    usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let mut encoder = device.create_command_encoder(&Default::default());
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: None,
                        color_attachments: &[],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &dv,
                            depth_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::Clear(0.0),
                                store: wgpu::StoreOp::Store,
                            }),
                            stencil_ops: None,
                        }),
                        ..Default::default()
                    });
                    pass.set_pipeline(&interface_pipe);
                    pass.set_bind_group(0, &igroup, &[]);
                    pass.draw(0..mesh.len() as u32, 0..1);
                }
                {
                    let attachments: Vec<_> = views
                        .iter()
                        .map(|view| {
                            Some(wgpu::RenderPassColorAttachment {
                                view,
                                depth_slice: None,
                                resolve_target: None,
                                ops: wgpu::Operations {
                                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                    store: wgpu::StoreOp::Store,
                                },
                            })
                        })
                        .collect();
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: None,
                        color_attachments: &attachments,
                        ..Default::default()
                    });
                    pass.set_pipeline(&pipeline);
                    pass.set_bind_group(0, &group, &[]);
                    pass.draw(0..mesh.len() as u32, 0..1);
                }
                for (i, texture) in textures.iter().enumerate() {
                    encoder.copy_texture_to_buffer(
                        wgpu::TexelCopyTextureInfo {
                            texture,
                            mip_level: 0,
                            origin: Default::default(),
                            aspect: wgpu::TextureAspect::All,
                        },
                        wgpu::TexelCopyBufferInfo {
                            buffer: &readback,
                            layout: wgpu::TexelCopyBufferLayout {
                                offset: i as u64 * u64::from(size * height * 16),
                                bytes_per_row: Some(size * 16),
                                rows_per_image: Some(height),
                            },
                        },
                        texture.size(),
                    );
                }
                queue.submit([encoder.finish()]);
                readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("raster map"));
                device.poll(wgpu::PollType::wait_indefinitely()).expect("raster poll");
                let mapped = readback.get_mapped_range(..).expect("raster data");
                images.push(crate::readback::f32x4s(&mapped));
            }
            for (resolution, image) in images.iter().enumerate() {
                let n = image.len() / 2;
                let mut covered = 0;
                let mut overlap = 0;
                let mut gap = 0_f32;
                for v in &image[..n] {
                    if v[0] > 0.5 {
                        covered += 1;
                    }
                    if v[0] > 1.5 {
                        overlap += 1;
                    }
                    gap = gap.max(v[1]);
                }
                eprintln!("coverage angle={path} tick={tick} resolution={resolution} covered={covered} overlap={overlap} gap={gap}");
                assert!(covered > 0);
                let key = (path / 12, path % 6, tick, resolution);
                if path % 12 < 6 {
                    baseline_coverage.insert(key, image[..n].iter().map(|v| v[0] > 0.5).collect::<Vec<_>>());
                } else {
                    let mask = image[..n].iter().map(|v| v[0] > 0.5).collect::<Vec<_>>();
                    let missing = mask.iter().zip(&baseline_coverage[&key]).filter(|(a, b)| !**a && **b).count();
                    eprintln!("horizon={horizon} path={path} tick={tick} missing={missing}");
                    if !horizon {
                        assert_eq!(Some(&mask), baseline_coverage.get(&key), "nearest coverage must not gain holes");
                    }
                    if !horizon {
                        assert_eq!(overlap, 0, "hidden wave sheet admitted");
                    }
                }
            }
        }
    }
}

use super::zoom_tests::production_mesh;

#[test]
fn water_ocean_fixture_line_endings_preserve_extracted_wgsl() {
    let lf = include_str!("shaders/env.wgsl").replace("\r\n", "\n");
    let crlf = lf.replace('\n', "\r\n");
    let extract = |source: &str| {
        let normalized = source.replace("\r\n", "\n");
        let start = normalized.find("fn water_interface_depth(").expect("interface");
        let end = start + normalized[start..].find("\n}\n").expect("depth end") + 2;
        let gate_start = normalized
            .find("        let depth=water_interface_depth(in.clip.w);")
            .expect("gate");
        let marker = "if(depth+tolerance<first){discard;}";
        let gate_end = gate_start + normalized[gate_start..].find(marker).expect("gate end") + marker.len();
        (normalized[start..end].to_owned(), normalized[gate_start..gate_end].to_owned())
    };
    assert_eq!(extract(&lf), extract(&crlf));
    let common = crate::COMMON_SHADER.replace("\r\n", "\n");
    assert_eq!(common.replace('\n', "\r\n").replace("\r\n", "\n"), common);
}

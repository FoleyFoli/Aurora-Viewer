//! Numeric offscreen water raster: production optical helpers and displaced source XY.
use crate::pipeline_cache::CachedPipelines;
use wgpu::util::DeviceExt;
#[test]
fn water_ocean_motion_raster_gpu() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("raster adapter");
    eprintln!("raster adapter {:?}", adapter.get_info());
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).expect("raster device");
    let env = include_str!("shaders/env.wgsl");
    let c = env.find("fn legacy_water_punctual(").expect("BRDF");
    let d = c + env[c..].find("// Vertical metres").expect("BRDF end");
    let source = format!(
        "{}\n{}\n{}\n{}",
        r#"
struct Frame { camera_pos:vec4<f32> }
struct Params { vp:mat4x4<f32>, eye:vec4<f32>, reference_scale:vec4<f32> }
@group(0) @binding(3) var<uniform> params:Params;
struct Family { rotations:vec4<f32>, state:vec4<f32> }
struct Wave { macro_wave:Family, micro_wave:Family }
struct Fx { area:vec4<f32>, caustic_center:vec4<f32>, wave_frame:Wave,ocean_compare:vec4<f32> }
var<private> frame:Frame;
var<private> water_fx:Fx;
var<private> waves_on:bool;
@group(0) @binding(2) var water_ground:texture_2d<f32>;
var<private> ocean_support:array<vec2<f32>,2>;
fn ocean_support_load(i:u32)->vec2<f32>{return ocean_support[i];}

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
 frame.camera_pos=params.eye;waves_on=true;
 water_fx.area=vec4<f32>(0.0,0.0,128.0,0.0);water_fx.caustic_center=vec4<f32>(0.0,0.0,1.0,0.0);
 water_fx.wave_frame.macro_wave=Family(vec4<f32>(1.0,0.0,1.0,0.0),vec4<f32>(0.0,1.0,0.0,0.0));
 water_fx.wave_frame.micro_wave=water_fx.wave_frame.macro_wave;
}
struct Out {@builtin(position) clip:vec4<f32>,@location(0) world:vec3<f32>,@location(1) source:vec2<f32>}
@vertex fn vs(@builtin(vertex_index) i:u32)->Out {
 setup();
 // Ordinary non-dense grid interior: same a,a+1,b+1 / a,b+1,b topology.
 let cell=i/6u;let corner=array<vec2<u32>,6>(vec2<u32>(0,0),vec2<u32>(1,0),vec2<u32>(1,1),vec2<u32>(0,0),vec2<u32>(1,1),vec2<u32>(0,1))[i%6u];
 let xy=vec2<f32>(vec2<u32>(cell%64u,cell/64u)+corner)*2.0-64.0;
 let wp=vec3<f32>(xy,20.0)+ocean_render_displacement(xy,20.0);
 return Out(params.vp*vec4<f32>(wp,1.0),wp,xy);
}
struct Pixel {@location(0) normal:vec4<f32>,@location(1) source:vec4<f32>}
@fragment fn fs(in:Out)->Pixel {
 setup();
 let dx=dpdx(in.source);let dy=dpdy(in.source);
 let fp=max(length(dx+dy),length(dx-dy))*params.reference_scale.x;
 let n=ocean_optical_normal(in.source,20.0,fp);
 let footprint=max(length(dpdx(in.world.xy)),length(dpdy(in.world.xy)))*params.reference_scale.x;
 let rough=clamp(0.02*0.65+footprint*0.06,0.035,0.25);
 let v=normalize(params.eye.xyz-in.world);
 let glint=legacy_water_punctual(n,v,normalize(vec3<f32>(0.1,0.8,0.6)),rough,vec3<f32>(1.0)).x;
 return Pixel(vec4<f32>(n,glint),vec4<f32>(in.source,fp,1.0));
}
"#
    );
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
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[
                Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba32Float,
                    blend: None,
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
    let mut ocean = super::OceanGpu::new(&device);
    ocean.prepare(
        &queue,
        crate::WaterEffects {
            experimental_ocean: true,
            ..Default::default()
        },
        3.25,
    );
    let mut encoder = device.create_command_encoder(&Default::default());
    ocean.encode(&mut encoder);
    queue.submit([encoder.finish()]);
    let ground = super::grid_tests::ground_texture(&device, &queue, &vec![[0.0, 20.0]; 4096]);
    let ground_view = ground.create_view(&Default::default());
    for path in 0..4 {
        let mut errors = [0.0_f64; 3];
        let mut count = 0;
        let mut temporal = 0.0_f64;
        let mut pairs = 0;
        let mut previous: Option<Vec<([f32; 4], [f32; 4], f32)>> = None;
        for tick in 0..4 {
            let t = tick as f32 / 3.0;
            let mut eye = glam::Vec3::new(0.0, -8.0 + t * 0.7, 26.0);
            if path == 1 {
                eye = glam::Vec3::new(0.0, -40.0 + t * 0.7, 23.0);
            }
            if path == 2 {
                eye = glam::Vec3::new((t * 0.2).sin() * 18.0, -(t * 0.2).cos() * 18.0, 26.0);
            }
            if path == 3 {
                eye.x = t * 2.0;
            }
            let z = (eye - glam::Vec3::new(0.0, 0.0, 20.0)).normalize();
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
            let a = 200.0 / (0.1 - 200.0);
            let proj = glam::Mat4::from_cols_array(&[f, 0.0, 0.0, 0.0, 0.0, f, 0.0, 0.0, 0.0, 0.0, a, -1.0, 0.0, 0.0, a * 0.1, 0.0]);
            let vp = proj * view;
            let mut params = vp.to_cols_array().to_vec();
            params.extend_from_slice(&eye.extend(0.0).to_array());
            params.extend_from_slice(&[1.0, 0.0, 0.0, 0.0]);
            let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: bytemuck::cast_slice(&params),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &pipeline.get_bind_group_layout(0),
                entries: &[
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
            let mut images = Vec::new();
            for size in [32_u32, 128, 256] {
                queue.write_buffer(&uniform, 80, bytemuck::cast_slice(&[size as f32 / 32.0, 0.0, 0.0, 0.0]));
                let textures: Vec<_> = (0..2)
                    .map(|_| {
                        device.create_texture(&wgpu::TextureDescriptor {
                            label: None,
                            size: wgpu::Extent3d {
                                width: size,
                                height: size,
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
                    size: u64::from(size * size * 32),
                    usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let mut encoder = device.create_command_encoder(&Default::default());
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
                    pass.draw(0..64 * 64 * 6, 0..1);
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
                                offset: i as u64 * u64::from(size * size * 16),
                                bytes_per_row: Some(size * 16),
                                rows_per_image: Some(size),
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
            let mut current = Vec::new();
            for y in 4..28 {
                for x in 4..28 {
                    let index = y * 32 + x;
                    let low = images[0][index];
                    let source = images[0][1024 + index];
                    let mut refs = [[0.0_f32; 4]; 2];
                    let mut valid = source[3] > 0.5;
                    for (r, factor) in [4, 8].into_iter().enumerate() {
                        let size = 32 * factor;
                        for j in 0..factor {
                            for i in 0..factor {
                                let k = (y * factor + j) * size + x * factor + i;
                                valid &= images[r + 1][size * size + k][3] > 0.5;
                                for c in 0..4 {
                                    refs[r][c] += images[r + 1][k][c] / (factor * factor) as f32;
                                }
                            }
                        }
                    }
                    if !valid {
                        continue;
                    }
                    assert!(low.iter().all(|x| x.is_finite()));
                    errors[0] += f64::from(low[3] - refs[1][3]).powi(2);
                    errors[1] += f64::from(refs[0][3] - refs[1][3]).powi(2);
                    errors[2] += f64::from((glam::Vec3::from_slice(&low) - glam::Vec3::from_slice(&refs[1])).length_squared());
                    count += 1;
                    let residual = low[3] - refs[1][3];
                    // Approximate source-plane match; coverage was masked above. Not a depth oracle.
                    if let Some(prev) = &previous
                        && let Some(best) = prev.iter().min_by(|a, b| {
                            let dist = |s: &[f32; 4]| (s[0] - source[0]).powi(2) + (s[1] - source[1]).powi(2);
                            dist(&a.1).total_cmp(&dist(&b.1))
                        })
                    {
                        let distance = ((best.1[0] - source[0]).powi(2) + (best.1[1] - source[1]).powi(2)).sqrt();
                        if distance < source[2] * 0.25 {
                            temporal += f64::from(residual - best.2).powi(2);
                            pairs += 1;
                        }
                    }
                    current.push((low, source, residual));
                }
            }
            previous = Some(current);
        }
        assert!(count > 100);
        assert!(pairs > 10);
        eprintln!(
            "raster path={path} samples={count} matched={pairs} glint_rmse={:.8} ref4vs8={:.8} normal_rmse={:.8} temporal_residual={:.8}",
            (errors[0] / f64::from(count)).sqrt(),
            (errors[1] / f64::from(count)).sqrt(),
            (errors[2] / f64::from(count)).sqrt(),
            (temporal / f64::from(pairs)).sqrt()
        );
    }
}

// SSR's production traversal against an analytic screen-space plane. This isolates
// discrete hit confidence, not a replacement scene renderer or a visual capture.
#[test]
fn water_ocean_motion_ssr_gpu() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("SSR adapter");
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).expect("SSR device");
    let common = crate::COMMON_SHADER;
    let a = common.find("fn ssr_trace(").expect("SSR start");
    let b = a + common[a..].find("// Pixels of a photo tile").expect("SSR end");
    let source = format!(
        "{}\n{}\n{}",
        r#"
struct Frame{view_proj:mat4x4<f32>,camera_pos:vec4<f32>}
var<private> frame:Frame;
@group(0) @binding(0) var<storage,read_write> output:array<vec4<f32>>;
@group(0) @binding(1) var scene_tex:texture_2d<f32>;
@group(0) @binding(2) var lin_clamp:sampler;
fn scene_depth_at(uv:vec2<f32>)->f32{return select(0.0,0.5,uv.x>0.35 && uv.x<0.65);}
fn world_from_depth(uv:vec2<f32>,d:f32)->vec3<f32>{return vec3<f32>(uv.x*2.0-1.0,1.0-uv.y*2.0,d);}
fn ssr_edge_fade(uv:vec2<f32>)->f32{return clamp(min(min(uv.x,1.0-uv.x),min(uv.y,1.0-uv.y))*10.0,0.0,1.0);}
"#,
        &common[a..b],
        r#"
@compute @workgroup_size(1) fn main(@builtin(global_invocation_id) id:vec3<u32>){
 frame.view_proj=mat4x4<f32>(vec4<f32>(1,0,0,0),vec4<f32>(0,1,0,0),vec4<f32>(0,0,1,0),vec4<f32>(0,0,0,1));
 frame.camera_pos=vec4<f32>(0.0,0.0,1.0,0.0);
 let x=-0.4+f32(id.x%256u)*0.8/255.0;let quality=(id.x/256u)%4u;
 let ray=normalize(vec3<f32>(0.12,0.0,-1.0));
 let start=vec3<f32>(x,0.0,0.9);
 if(id.x<1024u){output[id.x]=ssr_trace(start,ray,16+i32(quality)*12);}
 else{output[id.x]=ssr_trace_filtered(start,ray,16+i32(quality)*12,0.0013);}
}
"#
    );
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("production SSR confidence"),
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
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 32768,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 32768,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 256,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: Default::default(),
            aspect: wgpu::TextureAspect::All,
        },
        &(0..256)
            .flat_map(|x| [if x % 2 == 0 { 255 } else { 0 }, 128, 128, 255])
            .collect::<Vec<u8>>(),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(1024),
            rows_per_image: Some(1),
        },
        texture.size(),
    );
    let view = texture.create_view(&Default::default());
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: output.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(&sampler),
            },
        ],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(2048, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, 32768);
    queue.submit([encoder.finish()]);
    readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("SSR map"));
    device.poll(wgpu::PollType::wait_indefinitely()).expect("SSR wait");
    let mapped = readback.get_mapped_range(..).expect("SSR read");
    let values = crate::readback::f32x4s(&mapped);
    for quality in 0..4 {
        let row = &values[quality * 256..(quality + 1) * 256];
        let hits = row.iter().filter(|x| x[3] > 0.0).count();
        let jump = row.windows(2).map(|p| (p[1][3] - p[0][3]).abs()).fold(0.0_f32, f32::max);
        assert!(hits > 0 && hits < 256);
        assert!(jump > 0.1);
        let rough = &values[(quality + 4) * 256..(quality + 5) * 256];
        let mut sharp_energy = 0.0;
        let mut rough_energy = 0.0;
        for (a, b) in row.iter().zip(rough) {
            assert_eq!(a[3] > 0.0, b[3] > 0.0, "roughness must keep the same ray hit");
            if a[3] > 0.0 {
                assert!(
                    b[3] < a[3] && (a[1] - b[1]).abs() < 0.001,
                    "constant radiance and bounded confidence"
                );
                sharp_energy += (a[0] - 0.5).powi(2);
                rough_energy += (b[0] - 0.5).powi(2);
            }
        }
        assert!(
            sharp_energy > 0.1 && rough_energy < sharp_energy * 0.05,
            "subpixel reflection detail should integrate across each hit"
        );

        eprintln!("SSR quality={quality} hits={hits}/256 max_confidence_step={jump}");
    }
}

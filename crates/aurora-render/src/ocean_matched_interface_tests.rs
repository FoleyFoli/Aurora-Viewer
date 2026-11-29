//! Matched-interface acceptance ONLY; original ROI assertions are unchanged.
use crate::pipeline_cache::CachedPipelines;
use glam::{Mat4, Vec3};
use wgpu::util::DeviceExt;
#[test]
fn water_matched_interface_admission_gpu() {
    run(true, false);
    run(false, false);
}
#[test]
fn water_distant_matched_interface_admission_gpu() {
    run(true, true);
}
#[test]
fn water_ocean_gain_matched_interface_gpu() {
    run_gain(true);
    run_gain(false);
}
fn run_gain(hardware: bool) {
    run_mode(hardware, true, true);
}
fn run(hardware: bool, distant: bool) {
    run_mode(hardware, distant, false);
}
fn run_mode(hardware: bool, distant: bool, gain: bool) {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    eprintln!("MATCHED adapter={:?} hardware={hardware}", adapter.get_info());
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: wgpu::Features::FLOAT32_BLENDABLE
            | if hardware {
                wgpu::Features::DEPTH_CLIP_CONTROL
            } else {
                wgpu::Features::empty()
            },
        ..Default::default()
    }))
    .unwrap();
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
    let mut source = format!(
        "{} {}\n{} {} {}",
        r#"
struct Frame {camera_pos:vec4<f32>,view_proj:mat4x4<f32>}
struct Params {vp:mat4x4<f32>,eye:vec4<f32>,controls:vec4<f32>}
@group(0)@binding(3)var<uniform>params:Params;
@group(0)@binding(5)var first_depth:texture_depth_2d;
@group(0)@binding(6)var water_exclusion_mask:texture_2d<f32>;
struct Family{rotations:vec4<f32>,state:vec4<f32>}
struct Wave{macro_wave:Family,micro_wave:Family}
struct Fx{area:vec4<f32>,caustic_center:vec4<f32>,wave_frame:Wave,ocean_compare:vec4<f32>}
var<private> frame:Frame;var<private> water_fx:Fx;
@group(0)@binding(4)var<storage,read>mesh_points:array<vec4<f32>>;
@group(0)@binding(1)var<storage,read>ocean_field:array<vec4<f32>>;
@group(0)@binding(2)var water_ground:texture_2d<f32>;
fn ocean_support_load(i:u32)->vec2<f32>{if(i==0u){return vec2<f32>(-384.0);}if(i==1u){return vec2<f32>(1.0,0.0);}return vec2<f32>(20.0,1.0);}
fn water_fx_on(bit:u32)->bool{return true;}
fn water_fx_bed(p:vec2<f32>)->vec2<f32>{return vec2<f32>(0.0,20.0);}
"#,
        crate::ocean_test_kernel(),
        include_str!("shaders/ocean_distant.wgsl"),
        &env[c..d],
        r#"
const PI:f32=3.141592653589793;
fn setup(){frame.camera_pos=params.eye;frame.view_proj=params.vp;
water_fx.area=vec4<f32>(0.0,0.0,128.0,0.0);water_fx.caustic_center=vec4<f32>(0.0,0.0,1.0,1.0);
water_fx.wave_frame.macro_wave=Family(vec4<f32>(1.0,0.0,1.0,0.0),vec4<f32>(0.0,1.0,0.0,0.0));water_fx.wave_frame.micro_wave=water_fx.wave_frame.macro_wave;}
struct Out{@builtin(position)clip:vec4<f32>,@location(0)world:vec3<f32>,@location(1)@interpolate(flat)layer:u32}
// ONE shared displaced vertex function for BOTH passes. Layer1 is a true
// second sheet one metre lower; layer2 is an explicit coplanar duplicate.
fn surface(i:u32,layer:u32)->Out{setup();let xy=mesh_points[i].xy;let level=select(20.0,19.0,layer==1u);let wp=vec3<f32>(xy,level)+ocean_visible_displacement(xy,level);var clip=params.vp*vec4<f32>(wp,1.0);if(params.controls.x>0.5){clip.z=clip.w*0.5;}return Out(clip,wp,layer);}
@vertex fn vs(@builtin(vertex_index)i:u32,@builtin(instance_index)layer:u32)->Out{return surface(i,layer);}
@fragment fn fs_interface(in:Out)->@builtin(frag_depth)f32{setup();return water_interface_depth(in.clip.w);}
fn water_excluded(world_pos:vec3<f32>) -> bool {
    let clip=frame.view_proj*vec4<f32>(world_pos,1.0);
    if(clip.w<=0.0){return false;}
    let uv=clip.xy/clip.w*vec2<f32>(0.5,-0.5)+vec2<f32>(0.5);
    let size=vec2<i32>(textureDimensions(water_exclusion_mask));
    let pixel=clamp(vec2<i32>(uv*vec2<f32>(size)),vec2<i32>(0),size-vec2<i32>(1));
    return textureLoad(water_exclusion_mask,pixel,0).r<0.5;
}
struct Numeric{@location(0)counts:vec4<f32>,@location(1)hidden:vec4<f32>}
fn counts(in:Out)->Numeric{setup();if(water_excluded(in.world)){discard;}let d=water_interface_depth(in.clip.w);let first=textureLoad(first_depth,vec2<i32>(in.clip.xy),0);
let old=!(d+0.6*(abs(dpdx(d))+abs(dpdy(d)))+0.000001<first);
let tight=!(d+max(d,first)*0.0000005<first);
// Classification only: >=5cm actual view-depth separation (both sides),
// far from coplanar round-off/shared edges. Does NOT alter either gate.
let separated=first>0.0&&(1.0/d-1.0)-(1.0/first-1.0)>0.05;
let tie=in.layer==2u&&first>0.0&&abs((1.0/d-1.0)-(1.0/first-1.0))<0.0005;
return Numeric(vec4<f32>(1.0,select(0.0,1.0,tight),select(0.0,1.0,old),select(0.0,1.0,tight&&separated)),vec4<f32>(select(0.0,1.0,separated),select(0.0,1.0,old&&separated),select(0.0,1.0,tie&&tight),select(0.0,1.0,tie)));}
@fragment fn fs(in:Out)->Numeric{return counts(in);}
struct Portable{@location(0)counts:vec4<f32>,@location(1)hidden:vec4<f32>,@builtin(frag_depth)depth:f32}
@fragment fn fs_portable(in:Out)->Portable{let v=counts(in);let clip=params.vp*vec4<f32>(in.world,1.0);return Portable(v.counts,v.hidden,clamp(clip.z/max(clip.w,0.000001),0.0,1.0));}
struct Sky{@builtin(position)p:vec4<f32>}
@vertex fn vs_opaque(@builtin(vertex_index)i:u32)->Sky{let p=array<vec2<f32>,3>(vec2<f32>(-1.0,-1.0),vec2<f32>(3.0,-1.0),vec2<f32>(-1.0,3.0));return Sky(vec4<f32>(p[i],0.0,1.0));}
@fragment fn fs_opaque(in:Sky)->@builtin(frag_depth)f32{if(in.p.x>=128.0){discard;}return 1.0;}
"#
    );

    if distant {
        source = source
            .replace("vec2<f32>(1.0,0.0)", "vec2<f32>(1.0,640.0)")
            .replace("if(i==0u)", "if(i==147458u){return vec2<f32>(-768.0);}if(i==0u)");
    }
    if gain {
        let vertex_start = env.find("struct WaterOut {").unwrap();
        let vertex_end = env.find("fn analytic_wave(").unwrap();
        let production = &env[vertex_start..vertex_end];
        source.push_str(
            r#"
struct VsIn {@location(0) pos:vec3<f32>,@location(1) uv:vec2<f32>,@builtin(instance_index) instance:u32}
struct TestRecord {model:mat4x4<f32>,flags:vec4<u32>,mat_uv:vec4<f32>,legacy:vec4<f32>}
var<private> records:array<TestRecord,1>;
fn water_fx_wave(p:vec2<f32>,level:f32)->vec3<f32>{return vec3<f32>(0.0);}
"#,
        );
        source.push_str(&production.replace("@vertex", ""));
        let begin = source.find("fn surface(").unwrap();
        let end = source[begin..].find("@vertex fn vs(").unwrap() + begin;
        source.replace_range(begin..end,r#"fn surface(i:u32,layer:u32)->Out{
            setup();let xy=mesh_points[i].xy;let level=select(20.0,19.0,layer==1u);
            records[0]=TestRecord(mat4x4<f32>(vec4<f32>(1.0,0.0,0.0,0.0),vec4<f32>(0.0,1.0,0.0,0.0),vec4<f32>(0.0,0.0,1.0,0.0),vec4<f32>(0.0,0.0,level,1.0)),vec4<u32>(0u),vec4<f32>(0.0),vec4<f32>(4.0,0.0,0.0,0.0));
            let input=VsIn(vec3<f32>(xy,0.0),vec2<f32>(0.5),0u);
            var result=vs_water(input);if(params.controls.x>0.5){result=vs_water_unclipped(input);}
            return Out(result.clip,result.world_pos,layer);
        }
"#);
    }
    if gain {
        source = source.replace("fn setup(){", "fn setup(){water_fx.ocean_compare=vec4<f32>(4.0,1.5,0.0,0.0);");
    }
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("matched original-metric admission"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let max = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    };
    let pipeline = |kind: u32, near: bool| {
        device.create_render_pipeline_cached(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some(if kind == 2 { "vs_opaque" } else { "vs" }),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                unclipped_depth: hardware && kind != 2,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(kind != 1),
                depth_compare: Some(if kind == 2 {
                    wgpu::CompareFunction::Always
                } else {
                    wgpu::CompareFunction::Greater
                }),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(if kind == 0 {
                    "fs_interface"
                } else if kind == 2 {
                    "fs_opaque"
                } else if near && !hardware {
                    "fs_portable"
                } else {
                    "fs"
                }),
                compilation_options: Default::default(),
                targets: &if kind != 1 {
                    Vec::new()
                } else {
                    (0..2)
                        .map(|_| {
                            Some(wgpu::ColorTargetState {
                                format: wgpu::TextureFormat::Rgba32Float,
                                blend: Some(wgpu::BlendState { color: max, alpha: max }),
                                write_mask: wgpu::ColorWrites::ALL,
                            })
                        })
                        .collect()
                },
            }),
            multiview_mask: None,
            cache: None,
        })
    };
    let ip = pipeline(0, false);
    let main = pipeline(1, false);
    let portable = pipeline(1, true);
    let opaque = pipeline(2, false);
    let mut ocean = super::OceanGpu::new(&device);
    ocean.enable_distant(distant);
    ocean.prepare(
        &queue,
        crate::WaterEffects {
            experimental_ocean: true,
            ..Default::default()
        },
        8.0,
    );
    let mut e = device.create_command_encoder(&Default::default());
    ocean.encode(&mut e);
    queue.submit([e.finish()]);
    let ground = super::grid_tests::ground_texture(&device, &queue, &vec![[0.0, 20.0]; 4096]);
    let gv = ground.create_view(&Default::default());
    let texture = |format, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: 256,
                height: 256,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
    };
    let interface = texture(
        wgpu::TextureFormat::Depth32Float,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let iv = interface.create_view(&Default::default());
    let physical = texture(wgpu::TextureFormat::Depth32Float, wgpu::TextureUsages::RENDER_ATTACHMENT);
    let pv = physical.create_view(&Default::default());
    let exclusion = texture(
        wgpu::TextureFormat::Rgba32Float,
        wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let xv = exclusion.create_view(&Default::default());
    let targets: Vec<_> = (0..2)
        .map(|_| {
            texture(
                wgpu::TextureFormat::Rgba32Float,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            )
        })
        .collect();
    let views: Vec<_> = targets.iter().map(|t| t.create_view(&Default::default())).collect();
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 256 * 256 * 32,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut totals = [0_u64; 5];
    for case in 0..if distant { 3 } else { 18 } {
        let (eye, target, near) = if case < 12 {
            let angle = [0.5_f32, 2.0, 45.0][case % 3].to_radians();
            let distance = if case % 6 < 3 { 100.0 } else { 200.0 };
            let sign = if case < 6 { 1.0 } else { -1.0 };
            (
                Vec3::new(0.0, -distance * angle.cos(), 20.0 + sign * distance * angle.sin()),
                Vec3::new(0.0, 0.0, 20.0),
                false,
            )
        } else {
            let dz = [-0.11, -0.05, 0.0, 0.05, 0.11, 0.5][case - 12];
            (Vec3::new(0.0, -8.0, 20.0 + dz), Vec3::new(0.0, 8.0, 20.0), true)
        };
        let z = (eye - target).normalize();
        let x = Vec3::Z.cross(z).normalize();
        let y = z.cross(x);
        let view = Mat4::from_rows(x.extend(-x.dot(eye)), y.extend(-y.dot(eye)), z.extend(-z.dot(eye)), glam::Vec4::W);
        let proj = glam::camera::rh::proj::directx::perspective_infinite_reverse(std::f32::consts::FRAC_PI_3, 1.0, 0.1);
        let vp = proj * view;
        let mesh = if distant {
            let center = (eye.truncate() / 64.).round() * 64.;
            let mut out = Vec::new();
            for y in 0..384 {
                for x in 0..384 {
                    let a = center - glam::Vec2::splat(768.) + glam::Vec2::new(x as f32 * 4., y as f32 * 4.);
                    let b = a + glam::Vec2::splat(4.);
                    for p in [a, glam::Vec2::new(b.x, a.y), b, a, b, glam::Vec2::new(a.x, b.y)] {
                        out.push([p.x, p.y, 0., 0.]);
                    }
                }
            }
            out
        } else {
            super::zoom_tests::production_mesh(eye)
        };
        let mb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&mesh),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let mut params = vp.to_cols_array().to_vec();
        params.extend_from_slice(&eye.extend(8.0).to_array());
        params.extend_from_slice(&[f32::from(near && !hardware), 0.0, 0.0, 0.0]);
        let ub = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let bind = |p: &wgpu::RenderPipeline, main: bool| {
            let mut entries = vec![
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: ocean.buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&gv),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: ub.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: mb.as_entire_binding(),
                },
            ];
            if main {
                entries.push(wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&iv),
                });
                entries.push(wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(&xv),
                });
            }
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &p.get_bind_group_layout(0),
                entries: &entries,
            })
        };
        let mp = if near && !hardware { &portable } else { &main };
        let ig = bind(&ip, false);
        let mg = bind(mp, true);
        for interaction in 0..3 {
            let mask: Vec<[f32; 4]> = (0..256 * 256)
                .map(|i| if interaction == 2 && i % 256 < 64 { [0.0; 4] } else { [1.0; 4] })
                .collect();
            queue.write_texture(
                exclusion.as_image_copy(),
                bytemuck::cast_slice(&mask),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256 * 16),
                    rows_per_image: Some(256),
                },
                exclusion.size(),
            );
            let mut reference = None;
            let mut reference_counts: Option<[u64; 5]> = None;
            for order in 0..3 {
                let sequence = if order == 1 { [2_u32, 1, 0] } else { [0, 1, 2] };
                let repeat = if order == 2 { 2 } else { 1 };
                let mut e = device.create_command_encoder(&Default::default());
                {
                    let mut p = e.begin_render_pass(&wgpu::RenderPassDescriptor {
                        color_attachments: &[],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &iv,
                            depth_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::Clear(0.0),
                                store: wgpu::StoreOp::Store,
                            }),
                            stencil_ops: None,
                        }),
                        ..Default::default()
                    });
                    p.set_pipeline(&ip);
                    p.set_bind_group(0, &ig, &[]);
                    for layer in sequence {
                        p.draw(0..mesh.len() as u32, layer..layer + 1);
                    }
                }
                {
                    let mut p = e.begin_render_pass(&wgpu::RenderPassDescriptor {
                        color_attachments: &[],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &pv,
                            depth_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::Clear(0.0),
                                store: wgpu::StoreOp::Store,
                            }),
                            stencil_ops: None,
                        }),
                        ..Default::default()
                    });
                    if interaction == 1 {
                        p.set_pipeline(&opaque);
                        p.draw(0..3, 0..1);
                    }
                }
                {
                    let at: Vec<_> = views
                        .iter()
                        .map(|v| {
                            Some(wgpu::RenderPassColorAttachment {
                                view: v,
                                depth_slice: None,
                                resolve_target: None,
                                ops: wgpu::Operations {
                                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                    store: wgpu::StoreOp::Store,
                                },
                            })
                        })
                        .collect();
                    let mut p = e.begin_render_pass(&wgpu::RenderPassDescriptor {
                        color_attachments: &at,
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &pv,
                            depth_ops: None,
                            stencil_ops: None,
                        }),
                        ..Default::default()
                    });
                    p.set_pipeline(mp);
                    p.set_bind_group(0, &mg, &[]);
                    for _ in 0..repeat {
                        for layer in sequence {
                            p.draw(0..mesh.len() as u32, layer..layer + 1);
                        }
                    }
                }
                for (i, t) in targets.iter().enumerate() {
                    e.copy_texture_to_buffer(
                        t.as_image_copy(),
                        wgpu::TexelCopyBufferInfo {
                            buffer: &read,
                            layout: wgpu::TexelCopyBufferLayout {
                                offset: i as u64 * 256 * 256 * 16,
                                bytes_per_row: Some(256 * 16),
                                rows_per_image: Some(256),
                            },
                        },
                        t.size(),
                    );
                }
                queue.submit([e.finish()]);
                read.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
                device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
                let data = read.get_mapped_range(..).unwrap();
                let values = crate::readback::f32x4s(&data);
                let mut counts = [0_u64; 5];
                let mut union = Vec::new();
                for i in 0..256 * 256 {
                    let c = values[i];
                    let h = values[256 * 256 + i];
                    assert!(c.iter().chain(&h).all(|v| v.is_finite()));
                    counts[0] += u64::from(c[0] > 0.5 && c[1] < 0.5);
                    counts[1] += c[3] as u64;
                    counts[2] += h[0] as u64;
                    counts[3] += h[1] as u64;
                    counts[4] += h[2] as u64;
                    union.push(c[1] > 0.5);
                }
                eprintln!(
                    "MATCHED hardware={hardware} case={case} near={near} interaction={interaction} order={order} repeat={repeat} missing_union={} admitted_separated={} proven_separated={} old_admitted_separated={} coplanar_tie_admissions={}",
                    counts[0], counts[1], counts[2], counts[3], counts[4]
                );
                if let Some(previous) = reference_counts {
                    for i in 1..5 {
                        assert_eq!(
                            counts[i],
                            previous[i] * repeat as u64,
                            "fragment admissions must scale only with repeated draw count, not order"
                        );
                    }
                } else {
                    reference_counts = Some(counts);
                }
                if let Some(ref previous) = reference {
                    assert_eq!(&union, previous, "union must not depend on repeated/reversed draws");
                } else {
                    reference = Some(union);
                }
                for i in 0..5 {
                    totals[i] += counts[i];
                }
                drop(data);
                read.unmap();
            }
        }
    }
    eprintln!("MATCHED_TOTAL hardware={hardware} {totals:?}");
    assert_eq!(totals[0], 0, "nearest eligible union lost");
    assert_eq!(totals[1], 0, "genuinely separated hidden sheet admitted");
    assert!(
        totals[2] > 0 && totals[4] > 0,
        "must exercise separate sheets and explicit coplanar ties"
    );
}

//! Test-only full viewport replay of recorded camera bits and literal production vertices.
use super::*;
use bytemuck::Zeroable;
use std::collections::BTreeMap;
use wgpu::util::DeviceExt;
#[path = "water_real_topology_tests.rs"]
mod topology;
include!("water_real_poses_tests.rs");
const W: u32 = 3440;
const H: u32 = 1417;
enum Resource {
    Buffer(wgpu::Buffer),
    View(wgpu::TextureView),
    Sampler(wgpu::Sampler),
}
impl Resource {
    fn binding(&self) -> wgpu::BindingResource<'_> {
        match self {
            Self::Buffer(b) => b.as_entire_binding(),
            Self::View(v) => wgpu::BindingResource::TextureView(v),
            Self::Sampler(s) => wgpu::BindingResource::Sampler(s),
        }
    }
}
fn texture(
    device: &wgpu::Device,
    w: u32,
    h: u32,
    layers: u32,
    format: wgpu::TextureFormat,
    dimension: wgpu::TextureViewDimension,
) -> (wgpu::Texture, wgpu::TextureView) {
    let t = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("water color fixture"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: layers,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: if dimension == wgpu::TextureViewDimension::D3 { wgpu::TextureDimension::D3 } else { wgpu::TextureDimension::D2 },
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | if dimension == wgpu::TextureViewDimension::D3 { wgpu::TextureUsages::empty() } else { wgpu::TextureUsages::RENDER_ATTACHMENT }
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let v = t.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(dimension),
        ..Default::default()
    });
    (t, v)
}
fn upload(queue: &wgpu::Queue, t: &wgpu::Texture, data: &[[f32; 4]]) {
    queue.write_texture(
        t.as_image_copy(),
        bytemuck::cast_slice(data),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(t.width() * 16),
            rows_per_image: Some(t.height()),
        },
        t.size(),
    );
}

const NUMERIC: &str = r#"
@fragment fn real_numeric(in:WaterOut)->@location(0)vec4<f32>{
 let d=water_interface_depth(in.clip.w);let first=textureLoad(water_interface,vec2<i32>(in.clip.xy),0);
 let old=d+0.6*(abs(dpdx(d))+abs(dpdy(d)))+0.000001>=first;
 let tight=d+max(d,first)*0.0000005>=first;
 let raster=1.0/(1.0+1.0/in.clip.w);
 return vec4<f32>(select(0.0,1.0,old),select(0.0,1.0,tight),select(0.0,1.0,raster>=first),select(0.0,1.0,!water_excluded(in.world_pos)));
}
@fragment fn real_interface_recip(in:WaterOut)->@builtin(frag_depth)f32{return 1.0/(1.0+1.0/in.clip.w); }
struct Diagnostic{@location(0) depths:vec4<f32>,@location(1) world:vec4<f32>};
@fragment fn real_residual(in:WaterOut)->Diagnostic{
 let d=water_interface_depth(in.clip.w);let first=textureLoad(water_interface,vec2<i32>(in.clip.xy),0);

 return Diagnostic(vec4<f32>(d,first,in.clip.z,in.clip.w),vec4<f32>(in.world_pos,1.0));
}
"#;
#[test]
fn water_real_recorded_fullview_gpu() {
    replay(false, false);
}
#[test]
fn water_production_mask_replay_integration_gpu() {
    replay(true, false);
}
// Execute the literal production admission prefix without rebuilding optical shading.
fn production_gate(source: &str) -> String {
    let source = source.replace("\r\n", "\n");
    let prefix = source
        .split("fn water_pixel(in: WaterOut) -> vec4<f32> {")
        .nth(1)
        .unwrap()
        .split("    let uv = screen_uv(in.clip.xy);")
        .next()
        .unwrap();
    format!("@fragment fn real_candidate(in:WaterOut)->@location(0)vec4<f32>{{{prefix}return vec4<f32>(1.0);}}")
}
#[test]
fn water_production_gate_extraction_line_endings() {
    let source = include_str!("shaders/env.wgsl");
    assert_eq!(
        production_gate(source),
        production_gate(&source.replace("\r\n", "\n").replace("\n", "\r\n"))
    );
    let gate = production_gate(source);
    assert!(gate.contains("water_excluded(in.world_pos)"));
    assert!(gate.contains("MATCHED_WATER_INTERFACE && water_fx_on(2048u)"));
}
#[test]
fn water_postmatched_detail_raster_zoom_gpu() {
    replay(false, true);
}
#[test]
fn water_postmatched_detail_raster_zoom_extended_gpu() {
    for quality in 1..=3 {
        replay_case(false, true, quality, true);
    }
}
fn replay(integration: bool, detail: bool) {
    replay_case(integration, detail, 1, false);
}
fn replay_case(integration: bool, detail: bool, quality: u8, repeat: bool) {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    eprintln!("real replay adapter {:?}", adapter.get_info());
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: wgpu::Features::FLOAT32_FILTERABLE | wgpu::Features::FLOAT32_BLENDABLE | wgpu::Features::DEPTH_CLIP_CONTROL,
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .unwrap();
    let source = format!(
        "{} {} {} {} {}",
        crate::COMMON_SHADER,
        crate::object_shader_source(wgpu::Features::empty()),
        include_str!("shaders/env.wgsl"),
        NUMERIC,
        production_gate(include_str!("shaders/env.wgsl"))
    )
    .replace("enable wgpu_binding_array;", "")
    .replace("binding_array<texture_2d_array<f32>>", "texture_2d_array<f32>")
    .replace("tex_pages[texture_page_index(loc)]", "tex_pages")
    .replace("tex_pages[texture_page_index(ramp_loc)]", "tex_pages");
    let source = if detail {
        let gate = production_gate(include_str!("shaders/env.wgsl"));
        let prefix = gate.split_once('{').unwrap().1.rsplit_once("return vec4<f32>(1.0);}").unwrap().0;
        source.replace(NUMERIC, r#"
@fragment fn real_numeric(in:WaterOut)->@location(0)vec4<f32>{
 let dx=dpdx(in.ocean_source_xy.xy);let dy=dpdy(in.ocean_source_xy.xy);
 let fp=max(length(dx+dy),length(dx-dy));
 return vec4<f32>(ocean_optical_weight(1u,fp),ocean_optical_weight(2u,fp),ocean_optical_weight(0u,fp),1.0);
}
@fragment fn real_interface_recip(in:WaterOut)->@builtin(frag_depth)f32{return 1.0/(1.0+1.0/in.clip.w);}
struct Diagnostic{@location(0) depths:vec4<f32>,@location(1) world:vec4<f32>};
@fragment fn real_residual(in:WaterOut)->Diagnostic{
 let dx=dpdx(in.ocean_source_xy.xy);let dy=dpdy(in.ocean_source_xy.xy);
 let fp=max(length(dx+dy),length(dx-dy));
 return Diagnostic(vec4<f32>(fp,ocean_optical_normal(in.ocean_source_xy.xy,in.level,fp)),vec4<f32>(in.ocean_source_xy.xy,in.world_pos.z,1.0));
}"#).replace("real_numeric(in:WaterOut)->@location(0)vec4<f32>{",&format!("real_numeric(in:WaterOut)->@location(0)vec4<f32>{{{prefix}"))
          .replace("real_residual(in:WaterOut)->Diagnostic{",&format!("real_residual(in:WaterOut)->Diagnostic{{{prefix}"))
    } else {
        source
    };
    let module = naga::front::wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
        .validate(&module)
        .unwrap();
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("actual vertex numeric replay"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let entries = [
        ("vs_water_unclipped", "fs_water_interface"),
        ("vs_water", "real_numeric"),
        ("vs_water", "real_residual"),
        ("vs_water", "fs_water_interface"),
        ("vs_water", "real_interface_recip"),
        ("vs_water_unclipped", "fs_water_mask"),
        ("vs_main", "fs_water_exclusion"),
        ("vs_main", "fs_water_exclusion_interface"),
        ("vs_water", "real_candidate"),
    ];
    let used = |handle: naga::Handle<naga::GlobalVariable>, names: (&str, &str)| {
        module
            .entry_points
            .iter()
            .enumerate()
            .any(|(i, e)| (e.name == names.0 || e.name == names.1) && !info.get_entry_point(i)[handle].is_empty())
    };
    let mut resources = BTreeMap::new();
    for (handle, g) in module.global_variables.iter() {
        let Some(binding) = g.binding.as_ref() else { continue };
        if !entries.iter().any(|&e| used(handle, e)) {
            continue;
        }
        let key = (binding.group, binding.binding);
        let name = g.name.as_deref().unwrap_or("");
        let resource = match &module.types[g.ty].inner {
            naga::TypeInner::Sampler { comparison } => Resource::Sampler(device.create_sampler(&wgpu::SamplerDescriptor {
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                compare: comparison.then_some(wgpu::CompareFunction::LessEqual),
                ..Default::default()
            })),
            naga::TypeInner::Image { dim, arrayed, class } => {
                let depth = matches!(class, naga::ImageClass::Depth { .. });
                let format = if depth {
                    wgpu::TextureFormat::Depth32Float
                } else if matches!(
                    class,
                    naga::ImageClass::Sampled {
                        kind: naga::ScalarKind::Uint,
                        ..
                    }
                ) {
                    wgpu::TextureFormat::Rgba32Uint
                } else {
                    wgpu::TextureFormat::Rgba32Float
                };
                let dimension = match (dim, arrayed) {
                    (naga::ImageDimension::Cube, true) => wgpu::TextureViewDimension::CubeArray,
                    (naga::ImageDimension::Cube, false) => wgpu::TextureViewDimension::Cube,
                    (naga::ImageDimension::D3, _) => wgpu::TextureViewDimension::D3,
                    (_, true) => wgpu::TextureViewDimension::D2Array,
                    _ => wgpu::TextureViewDimension::D2,
                };
                let layers = if *dim == naga::ImageDimension::Cube { 6 } else { 1 };
                let (w, h) = if name == "ocean_support" { (384, 385) } else { (64, 64) };
                let (t, v) = texture(&device, w, h, layers, format, dimension);
                if !depth {
                    let value = if name == "water_exclusion_mask" {
                        [1.0; 4]
                    } else if name == "water_ground" {
                        [0.0, 20.0, 1.0, 0.0]
                    } else if name == "ocean_support" {
                        [20.0, 1.0, 0.0, 0.0]
                    } else {
                        [0.0; 4]
                    };
                    let mut data = vec![value; (w * h * layers) as usize];
                    if name == "ocean_support" {
                        data[(384 * 384) as usize] = [-384.0, -384.0, 0.0, 0.0];
                        data[(384 * 384 + 1) as usize] = [1.0, 0.0, 0.0, 0.0];
                    }
                    if name == "tex_pages" {
                        for y in 0..h {
                            for x in 0..w {
                                data[(y * w + x) as usize] =
                                    [0.5 + 0.1 * (x as f32 * 0.7).sin(), 0.5 + 0.1 * (y as f32 * 0.6).cos(), 1.0, 1.0];
                            }
                        }
                    }
                    upload(&queue, &t, &data);
                }
                Resource::View(v)
            }
            _ => {
                let size = if g.space == naga::AddressSpace::Uniform {
                    match module.types[g.ty].inner {
                        naga::TypeInner::Struct { span, .. } => u64::from(span),
                        _ => 64,
                    }
                } else {
                    1024 * 1024
                };
                Resource::Buffer(device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(name),
                    size,
                    usage: wgpu::BufferUsages::COPY_DST
                        | if g.space == naga::AddressSpace::Uniform {
                            wgpu::BufferUsages::UNIFORM
                        } else {
                            wgpu::BufferUsages::STORAGE
                        },
                    mapped_at_creation: false,
                }))
            }
        };
        resources.insert(key, resource);
    }

    let (interface, interface_view) = texture(&device, W, H, 1, wgpu::TextureFormat::Depth32Float, wgpu::TextureViewDimension::D2);
    resources.insert((0, 20), Resource::View(interface_view.clone()));
    let (mask, mask_view) = texture(&device, W, H, 1, wgpu::TextureFormat::R8Unorm, wgpu::TextureViewDimension::D2);
    if integration {
        resources.insert((0, 23), Resource::View(mask_view.clone()));
    }
    let mut ocean = crate::ocean::OceanGpu::new(&device);
    let settings = crate::WaterEffects {
        experimental_ocean: true,
        quality,
        ..Default::default()
    };
    ocean.prepare(&queue, settings, 8.0);
    let mut e = device.create_command_encoder(&Default::default());
    ocean.encode(&mut e);
    queue.submit([e.finish()]);
    resources.insert((0, 36), Resource::Buffer(ocean.buffer.clone()));
    resources.insert((0, 40), Resource::View(ocean.spectral.view.clone()));
    resources.insert((0, 41), Resource::Sampler(ocean.spectral.sampler.clone()));
    let mut fx = vec![0_u32; 64];
    fx[14] = 1 | 2048 | 256 | 512;
    fx[15] = u32::from(quality);
    fx[22] = 1_f32.to_bits();
    fx[23] = 1_f32.to_bits();
    let wave = settings.resolved_wave_frame(8.0);
    let mut bytes = bytemuck::cast_slice(&fx).to_vec();
    bytes[96..96 + std::mem::size_of_val(&wave)].copy_from_slice(bytemuck::bytes_of(&wave));
    if let Resource::Buffer(b) = &resources[&(0, 17)] {
        queue.write_buffer(b, 0, &bytes[..96 + std::mem::size_of_val(&wave)]);
    }
    let max = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Max,
    };
    let pipelines: Vec<_> = entries
        .iter()
        .enumerate()
        .map(|(i, &(vs, fs))| {
            device.create_render_pipeline_cached(&wgpu::RenderPipelineDescriptor {
                label: Some(fs),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers: &[Some(vertex_layout()), Some(skin_layout())],
                },
                primitive: wgpu::PrimitiveState {
                    unclipped_depth: matches!(i, 1..=4 | 8),
                    cull_mode: if matches!(i, 6 | 7) { Some(wgpu::Face::Back) } else { None },
                    ..Default::default()
                },
                depth_stencil: if matches!(i, 0 | 3 | 4 | 5 | 6 | 7) {
                    Some(wgpu::DepthStencilState {
                        format: DEPTH_FORMAT,
                        depth_write_enabled: Some(true),
                        depth_compare: Some(wgpu::CompareFunction::Greater),
                        stencil: Default::default(),
                        bias: Default::default(),
                    })
                } else {
                    None
                },
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs),
                    compilation_options: wgpu::PipelineCompilationOptions {
                        constants: &[("MATCHED_WATER_INTERFACE", 1.0)],
                        ..Default::default()
                    },
                    targets: &(0..if matches!(i, 0 | 3 | 4 | 5 | 6 | 7) {
                        if matches!(i, 5 | 6) { 1 } else { 0 }
                    } else if i == 1 || i == 8 {
                        1
                    } else {
                        2
                    })
                        .map(|_| {
                            Some(wgpu::ColorTargetState {
                                format: if matches!(i, 5 | 6) {
                                    wgpu::TextureFormat::R8Unorm
                                } else {
                                    wgpu::TextureFormat::Rgba32Float
                                },
                                blend: if i == 1 || i == 8 {
                                    Some(wgpu::BlendState { color: max, alpha: max })
                                } else {
                                    None
                                },
                                write_mask: wgpu::ColorWrites::ALL,
                            })
                        })
                        .collect::<Vec<_>>(),
                }),
                multiview_mask: None,
                cache: None,
            })
        })
        .collect();
    let targets: Vec<_> = (0..4)
        .map(|_| texture(&device, W, H, 1, wgpu::TextureFormat::Rgba32Float, wgpu::TextureViewDimension::D2))
        .collect();
    let row = (W * 16).div_ceil(256) * 256;
    let stride = u64::from(row) * u64::from(H);
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: stride * 4,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut frames = vec![POSE0, POSE1, POSE2, POSE3];
    if detail {
        let vp = Mat4::from_cols_array(&POSE0.0.map(f32::from_bits));
        let forward = Vec3::new(vp.x_axis.w, vp.y_axis.w, vp.z_axis.w).normalize();
        let steps: Vec<_> = if repeat {
            (0..16).chain((0..15).rev()).chain(1..16).collect()
        } else {
            (0..16).collect()
        };
        frames = steps
            .into_iter()
            .map(|i| {
                let delta = forward * (i as f32 * 0.25);
                let v = vp * Mat4::from_translation(-delta);
                (v.to_cols_array().map(f32::to_bits), (Vec3::from_array(POSE0.1) + delta).to_array())
            })
            .collect();
    }
    let mut detail_previous: Option<BTreeMap<(i32, i32), DetailSample>> = None;
    for (pose, (bits, eye)) in frames.into_iter().enumerate() {
        let eye = Vec3::from_array(eye);
        let vp = Mat4::from_cols_array(&bits.map(f32::from_bits));
        assert_eq!(vp.to_cols_array().map(f32::to_bits), bits);
        if integration && pose != 0 {
            continue;
        }
        let (mut vertices, mut indices, mut records, draws) = if detail {
            topology::geometry_quality(eye, vp, quality as usize)
        } else {
            topology::geometry(eye, vp)
        };
        if detail {
            eprintln!(
                "POSTMATCHED_DETAIL_PLAN frame={pose} snap8m={:?} quality={quality} repeated={repeat} complete_plan=true draws={} spectrum_storage_buffer=unchanged support_uniform=valid",
                (eye / 8.0).floor(),
                draws.len()
            );
        }
        // Controlled screen rectangles transformed to WORLD, then processed by
        // actual vs_main: front-near, back-near, front-far, and a second direct
        // draw span standing for the production BIN_WATER_EXCLUSION draw list.
        let mut exclusions = Vec::new();
        if integration {
            let rec = records.len() as u32;
            records.push(crate::DrawRecord {
                model: Mat4::IDENTITY.to_cols_array_2d(),
                ..Default::default()
            });
            for (x0, x1, d, back) in [
                (-0.8, -0.4, 2.0, false),
                (-0.3, 0.0, 2.0, true),
                (0.1, 0.4, 100000.0, false),
                (0.5, 0.8, 2.0, false),
            ] {
                let base = vertices.len() as u32;
                let first = indices.len() as u32;
                for (x, y) in [(x0, -0.8), (x1, -0.8), (x1, -0.4), (x0, -0.4)] {
                    let q = vp.inverse() * glam::Vec4::new(x, y, 0.1 / d, 1.0);
                    let world = q.truncate() / q.w;
                    vertices.push(crate::Vertex {
                        pos: world.to_array(),
                        ..bytemuck::Zeroable::zeroed()
                    });
                }
                let tri = if back { [0, 2, 1, 0, 3, 2] } else { [0, 1, 2, 0, 2, 3] };
                indices.extend(tri.map(|v| base + v));
                exclusions.push((first, 6, rec));
            }
        }
        if !detail {
            // All four flat horizon slabs pass the sphere test for these
            // recorded cameras. Preserve the measured original draw counts.
            assert_eq!(draws.len(), [93, 100, 110, 102][pose] + 4, "recorded draws with horizon coverage");
        }
        eprintln!(
            "replay pose={pose} full_plan_draws={} vertices={} indices={}",
            draws.len(),
            vertices.len(),
            indices.len()
        );
        let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let skin = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: vertices.len() as u64 * 8,
            usage: wgpu::BufferUsages::VERTEX,
            mapped_at_creation: false,
        });
        let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&indices),
            usage: wgpu::BufferUsages::INDEX,
        });
        if let Resource::Buffer(b) = &resources[&(1, 0)] {
            queue.write_buffer(b, 0, bytemuck::cast_slice(&records));
        }
        let mut frame = FrameU::zeroed();
        frame.view_proj = vp.to_cols_array_2d();
        frame.eye_view_proj = vp.to_cols_array_2d();
        frame.camera_pos = eye.extend(8.0).to_array();
        frame.screen = [W as f32, H as f32, 1.0 / W as f32, 1.0 / H as f32];
        if let Resource::Buffer(b) = &resources[&(0, 0)] {
            queue.write_buffer(b, 0, bytemuck::bytes_of(&frame));
        }
        for variant in [0, 3] {
            if (integration || detail) && variant != 3 {
                continue;
            }
            let groups: Vec<Vec<_>> = entries
                .iter()
                .enumerate()
                .map(|(i, _)| {
                    (0..2)
                        .map(|group| {
                            let entries: Vec<_> = module
                                .global_variables
                                .iter()
                                .filter(|(h, g)| g.binding.as_ref().is_some_and(|b| b.group == group) && used(*h, entries[i]))
                                .map(|(_, g)| {
                                    let b = g.binding.as_ref().unwrap();
                                    wgpu::BindGroupEntry {
                                        binding: b.binding,
                                        resource: resources[&(group, b.binding)].binding(),
                                    }
                                })
                                .collect();
                            device.create_bind_group(&wgpu::BindGroupDescriptor {
                                label: None,
                                layout: &pipelines[i].get_bind_group_layout(group),
                                entries: &entries,
                            })
                        })
                        .collect()
                })
                .collect();
            let mut e = device.create_command_encoder(&Default::default());
            let mask_row = W.div_ceil(256) * 256;
            let mask_stride = u64::from(mask_row) * u64::from(H);
            let mask_read = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("mask before after"),
                size: mask_stride * 2,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            if integration {
                // Literal original producer: water then front-facing exclusion,
                // with the last span issued separately (BIN equivalent).
                let colors = [Some(wgpu::RenderPassColorAttachment {
                    view: &mask_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                        store: wgpu::StoreOp::Store,
                    },
                })];
                let mut pass = e.begin_render_pass(&wgpu::RenderPassDescriptor {
                    color_attachments: &colors,
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &interface_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(0.0),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                });
                pass.set_vertex_buffer(0, vb.slice(..));
                pass.set_vertex_buffer(1, skin.slice(..));
                pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                for (i, span) in [(5, draws.as_slice()), (6, &exclusions[..3]), (6, &exclusions[3..])] {
                    pass.set_pipeline(&pipelines[i]);
                    for (g, b) in groups[i].iter().enumerate() {
                        pass.set_bind_group(g as u32, b, &[]);
                    }
                    for &(first, count, rec) in span {
                        pass.draw_indexed(first..first + count, 0, rec..rec + 1);
                    }
                }
                drop(pass);
                e.copy_texture_to_buffer(
                    mask.as_image_copy(),
                    wgpu::TexelCopyBufferInfo {
                        buffer: &mask_read,
                        layout: wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(mask_row),
                            rows_per_image: Some(H),
                        },
                    },
                    mask.size(),
                );
            }
            for i in [variant, 1, 2, 8] {
                let attachments: Vec<_> = if i == variant {
                    Vec::new()
                } else {
                    (if i == 1 {
                        0..1
                    } else if i == 8 {
                        3..4
                    } else {
                        1..3
                    })
                    .map(|j| {
                        Some(wgpu::RenderPassColorAttachment {
                            view: &targets[j].1,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                store: wgpu::StoreOp::Store,
                            },
                        })
                    })
                    .collect()
                };
                let mut pass = e.begin_render_pass(&wgpu::RenderPassDescriptor {
                    color_attachments: &attachments,
                    depth_stencil_attachment: if i == variant {
                        Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &interface_view,
                            depth_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::Clear(0.0),
                                store: wgpu::StoreOp::Store,
                            }),
                            stencil_ops: None,
                        })
                    } else {
                        None
                    },
                    ..Default::default()
                });
                pass.set_pipeline(&pipelines[i]);
                for (g, b) in groups[i].iter().enumerate() {
                    pass.set_bind_group(g as u32, b, &[]);
                }
                pass.set_vertex_buffer(0, vb.slice(..));
                pass.set_vertex_buffer(1, skin.slice(..));
                pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                for &(first, count, record) in &draws {
                    pass.draw_indexed(first..first + count, 0, record..record + 1);
                }
                if integration && i == variant {
                    pass.set_pipeline(&pipelines[7]);
                    for (g, b) in groups[7].iter().enumerate() {
                        pass.set_bind_group(g as u32, b, &[]);
                    }
                    for span in [&exclusions[..3], &exclusions[3..]] {
                        for &(first, count, rec) in span {
                            pass.draw_indexed(first..first + count, 0, rec..rec + 1);
                        }
                    }
                }
            }
            if integration {
                e.copy_texture_to_buffer(
                    mask.as_image_copy(),
                    wgpu::TexelCopyBufferInfo {
                        buffer: &mask_read,
                        layout: wgpu::TexelCopyBufferLayout {
                            offset: mask_stride,
                            bytes_per_row: Some(mask_row),
                            rows_per_image: Some(H),
                        },
                    },
                    mask.size(),
                );
            }
            for (j, (t, _)) in targets.iter().enumerate() {
                e.copy_texture_to_buffer(
                    t.as_image_copy(),
                    wgpu::TexelCopyBufferInfo {
                        buffer: &read,
                        layout: wgpu::TexelCopyBufferLayout {
                            offset: stride * j as u64,
                            bytes_per_row: Some(row),
                            rows_per_image: Some(H),
                        },
                    },
                    t.size(),
                );
            }
            queue.submit([e.finish()]);
            read.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            let data = read.get_mapped_range(..).unwrap();
            if detail {
                let current = detail_samples(&data, row, stride, vp);
                if let Some(previous) = &detail_previous {
                    let mut max_weights = [0.0f32; 3];
                    let mut max_height = 0.0f32;
                    let mut max_normal = 0.0f32;
                    let mut source_pair_error = 0.0f32;
                    let mut source_target_error = 0.0f32;
                    let mut flips = 0;
                    let mut broad_flips = 0;
                    let mut long_flips = 0;
                    let mut paired = 0;
                    for (key, now) in &current {
                        if let Some(old) = previous.get(key) {
                            for (i, weight) in max_weights.iter_mut().enumerate() {
                                *weight = weight.max((now.weights[i] - old.weights[i]).abs());
                            }
                            max_height = max_height.max((now.height - old.height).abs());
                            max_normal = max_normal.max(now.normal.distance(old.normal));
                            source_pair_error = source_pair_error.max(now.source.distance(old.source));
                            source_target_error = source_target_error.max(now.source_error.max(old.source_error));
                            flips += usize::from(
                                (now.weights[0] > 0.75 && old.weights[0] < 0.25) || (now.weights[0] < 0.25 && old.weights[0] > 0.75),
                            );
                            long_flips += usize::from(
                                (now.weights[1] > 0.75 && old.weights[1] < 0.25) || (now.weights[1] < 0.25 && old.weights[1] > 0.75),
                            );
                            broad_flips += usize::from(
                                (now.weights[2] > 0.75 && old.weights[2] < 0.25) || (now.weights[2] < 0.25 && old.weights[2] > 0.75),
                            );
                            paired += 1;
                        }
                    }
                    assert!(paired > 20);
                    assert!(source_pair_error <= 0.20001 && source_target_error <= 0.10001);
                    eprintln!(
                        "POSTMATCHED_DETAIL frame={pose} eye={eye:?} quality={quality} repeated={repeat} fixed_time=8 fixed_support=true paired_world_points={paired} weight_max_delta={max_weights:?} fine_coarse_flips={flips} long_subset_on_off_flips={long_flips} broad_on_off_flips={broad_flips} interpolated_z_max_delta={max_height} normal_l2_max_delta={max_normal} source_pair_max_m={source_pair_error} source_target_max_m={source_target_error}; closest9x9 raster search, controlled0.25m dolly, not exact same-point or user trajectory"
                    );
                }
                detail_previous = Some(current);
            } else {
                summarize(&data, row, stride, pose, variant, integration);
            }
            if integration {
                mask_read.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
                device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
                let m = mask_read.get_mapped_range(..).unwrap();
                assert_eq!(
                    &m[..mask_stride as usize],
                    &m[mask_stride as usize..],
                    "original mask bytes unchanged after replay"
                );
                for (x, expected) in [(0.2, 0u8), (0.425, 255), (0.625, 255), (0.825, 0)] {
                    let xx = (x * W as f32) as usize;
                    let yy = (0.8 * H as f32) as usize;
                    assert_eq!(m[yy * mask_row as usize + xx], expected, "front/back/near/far ordering x={x}");
                    let offset = 3 * stride as usize + yy * row as usize + xx * 16;
                    let admission = f32::from_le_bytes(data[offset..offset + 4].try_into().unwrap());
                    assert_eq!(admission > 0.5, expected == 255, "known nearest water or exclusion consumer x={x}");
                }
                let mut accepted = 0;
                let mut excluded = 0;
                for y in 0..H as usize {
                    for x in 0..W as usize {
                        let offset = 3 * stride as usize + y * row as usize + x * 16;
                        let admitted = f32::from_le_bytes(data[offset..offset + 4].try_into().unwrap()) > 0.5;
                        let mask = m[y * mask_row as usize + x];
                        if admitted {
                            accepted += 1;
                        }
                        if mask == 0 {
                            excluded += 1;
                        }
                    }
                }
                assert!(accepted > 100000 && excluded > 10000);
                eprintln!(
                    "PRODUCTION_MASK_REPLAY mask_bytes_identical=true front_near_excluded=true back_near_culled=true front_far_water_wins=true bin_span_excluded=true accepted={accepted} excluded={excluded}"
                );
                drop(m);
                mask_read.unmap();
            }
            drop(data);
            read.unmap();
        }
    }
    let _ = interface;
}
fn summarize(data: &[u8], row: u32, stride: u64, pose: usize, variant: usize, integration: bool) {
    let pixel = |target: usize, x: u32, y: u32| -> [f32; 4] {
        let i = target * stride as usize + y as usize * row as usize + x as usize * 16;
        std::array::from_fn(|c| f32::from_le_bytes(data[i + c * 4..i + c * 4 + 4].try_into().unwrap()))
    };
    let (mut old, mut tight, mut raster, mut lost) = (0, 0, 0, 0);
    let mut repro_bbox = [W, H, 0, 0];
    let mut repro_gaps = Vec::new();
    let mut repro_rho = Vec::new();
    let mut repro_world_min = [f32::INFINITY; 3];
    let mut repro_world_max = [f32::NEG_INFINITY; 3];
    let mut repro_lost = 0usize;
    let mut raster_lost = 0usize;
    let mut delta = Vec::new();
    let mut rd = Vec::new();
    let mut physical = Vec::new();
    let mut reciprocal = Vec::new();
    let mut outside_envelope = 0usize;
    let mut world_min = [f32::INFINITY; 3];
    let mut world_max = [f32::NEG_INFINITY; 3];
    let mut bbox = [W, H, 0, 0];
    for y in 0..H {
        for x in 0..W {
            let p = pixel(0, x, y);
            old += usize::from(p[0] > 0.5);
            tight += usize::from(p[1] > 0.5);
            raster += usize::from(p[2] > 0.5);
            if p[0] > 0.5 && p[1] < 0.5 {
                repro_bbox[0] = repro_bbox[0].min(x);
                repro_bbox[1] = repro_bbox[1].min(y);
                repro_bbox[2] = repro_bbox[2].max(x);
                repro_bbox[3] = repro_bbox[3].max(y);
                let d = pixel(1, x, y);
                let w = pixel(2, x, y);
                if w[3] > 0.5 {
                    repro_gaps.push(d[1] - d[0]);
                    repro_rho.push(d[3]);
                    for c in 0..3 {
                        repro_world_min[c] = repro_world_min[c].min(w[c]);
                        repro_world_max[c] = repro_world_max[c].max(w[c]);
                    }
                }
            }
            repro_lost += usize::from(p[0] > 0.5 && p[1] < 0.5);
            raster_lost += usize::from(p[0] > 0.5 && p[2] < 0.5);
            if p[0] > 0.5 && (p[1] < 0.5 || p[2] < 0.5) {
                lost += 1;
                let d = pixel(1, x, y);
                let w = pixel(2, x, y);
                if w[3] > 0.5 {
                    delta.push(d[1] - d[0]);
                    rd.push(d[1] - 1.0 / (1.0 + 1.0 / d[3]));
                    physical.push(0.1 * d[1] / (1.0 - d[1]) - d[2]);
                    reciprocal.push(d[3]);
                    outside_envelope += usize::from(
                        (Vec3::from_slice(&w) - Vec3::from_array([POSE0, POSE1, POSE2, POSE3][pose].1))
                            .truncate()
                            .length()
                            > 256.0,
                    );
                    for c in 0..3 {
                        world_min[c] = world_min[c].min(w[c]);
                        world_max[c] = world_max[c].max(w[c]);
                    }
                }
                bbox[0] = bbox[0].min(x);
                bbox[1] = bbox[1].min(y);
                bbox[2] = bbox[2].max(x);
                bbox[3] = bbox[3].max(y);
            }
        }
    }
    repro_gaps.sort_by(f32::total_cmp);
    repro_rho.sort_by(f32::total_cmp);
    delta.sort_by(f32::total_cmp);
    rd.sort_by(f32::total_cmp);
    physical.sort_by(f32::total_cmp);
    reciprocal.sort_by(f32::total_cmp);
    let stats = |v: &[f32]| {
        if v.is_empty() {
            [0.0; 3]
        } else {
            [v[0], v[v.len() / 2], v[v.len() - 1]]
        }
    };
    eprintln!(
        "REAL_REPLAY pose={pose} prepass={variant} old={old} tight={tight} raster={raster} reproject_union_loss={repro_lost} reciprocal_union_loss={raster_lost} lost_either_metric={lost} bbox={bbox:?} first_minus_reproject_min_med_max={:?} first_minus_recipw_min_med_max={:?} lost_world_min={world_min:?} max={world_max:?}",
        stats(&delta),
        stats(&rd)
    );
    eprintln!(
        "REAL_DEPTH pose={pose} prepass={variant} first_as_physical_minus_builtin_z={:?} reciprocal_w={:?} selected_failure_fragments_outside256={outside_envelope}/{}; last-fragment diagnostics, not nearest-sheet proof",
        stats(&physical),
        stats(&reciprocal),
        delta.len()
    );
    eprintln!(
        "REAL_REPROJECT_LOSS pose={pose} prepass={variant} count={repro_lost} bbox={repro_bbox:?} gap_min_med_max={:?} reciprocal_w_min_med_max={:?} world_min={repro_world_min:?} max={repro_world_max:?}; last-fragment diagnostics",
        stats(&repro_gaps),
        stats(&repro_rho)
    );
    let mut actual_candidate = 0;
    let mut predicate_mismatch = 0;
    for y in 0..H {
        for x in 0..W {
            let p = pixel(0, x, y);
            let actual = pixel(3, x, y)[0] > 0.5;
            actual_candidate += usize::from(actual);
            if variant == 3 {
                predicate_mismatch += usize::from(actual != (p[1] > 0.5 && p[3] > 0.5));
            }
        }
    }
    eprintln!("PRODUCTION_GATE pose={pose} prepass={variant} admitted={actual_candidate} mismatch_tight={predicate_mismatch}");
    // Integration exclusion intentionally removes union. In no-exclusion replay
    // literal production predicate equals tight numeric path, on all four poses.
    if variant == 3 {
        assert_eq!(
            predicate_mismatch, 0,
            "literal production predicate equals tested numeric predicate including projected mask"
        );
    }
    if variant == 3 && !integration {
        assert_eq!(actual_candidate, tight);
        assert_eq!(repro_lost, 0);
    }
    assert!(old > 0);
}

#[derive(Clone, Copy)]
struct DetailSample {
    weights: [f32; 3],
    height: f32,
    normal: Vec3,
    source: glam::Vec2,
    source_error: f32,
}
// Closest actual sourceXY in a9x9 raster neighborhood, <=0.1m target error.
// Consecutive accepted samples may still differ by<=0.2m. This is NOT exact
// fixed-barycentric tracking or the user's camera/mesh-residency history.
fn detail_samples(data: &[u8], row: u32, stride: u64, vp: Mat4) -> BTreeMap<(i32, i32), DetailSample> {
    let mut out = BTreeMap::new();
    for y in (90..180).step_by(2) {
        for x in (-120..30).step_by(2) {
            let p = Vec3::new(x as f32, y as f32, 20.0);
            let clip = vp * p.extend(1.0);
            if clip.w <= 0.0 {
                continue;
            }
            let ndc = clip.truncate() / clip.w;
            let sx = ((ndc.x * 0.5 + 0.5) * W as f32) as i32;
            let sy = ((0.5 - ndc.y * 0.5) * H as f32) as i32;
            let mut closest = None;
            let mut error = 0.1f32;
            for yy in sy - 4..=sy + 4 {
                for xx in sx - 4..=sx + 4 {
                    if xx < 0 || xx >= W as i32 || yy < 0 || yy >= H as i32 {
                        continue;
                    }
                    let pixel = |target: usize, c: usize| {
                        let i = target * stride as usize + yy as usize * row as usize + xx as usize * 16 + c * 4;
                        f32::from_le_bytes(data[i..i + 4].try_into().unwrap())
                    };
                    if pixel(2, 3) < 0.5 {
                        continue;
                    }
                    let source = glam::Vec2::new(pixel(2, 0), pixel(2, 1));
                    let distance = source.distance(p.truncate());
                    if distance < error {
                        error = distance;
                        closest = Some(DetailSample {
                            weights: [pixel(0, 0), pixel(0, 1), pixel(0, 2)],
                            height: pixel(2, 2),
                            normal: Vec3::new(pixel(1, 1), pixel(1, 2), pixel(1, 3)),
                            source,
                            source_error: distance,
                        });
                    }
                }
            }
            if let Some(v) = closest {
                out.insert((x, y), v);
            }
        }
    }
    out
}

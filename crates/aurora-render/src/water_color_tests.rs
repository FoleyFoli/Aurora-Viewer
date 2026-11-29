//! Full production water_pixel and helpers; controlled scene inputs, no replacement water RGB.
use super::FrameU;
use crate::pipeline_cache::CachedPipelines;
use bytemuck::Zeroable;
use glam::{Mat4, Vec3};
use std::collections::BTreeMap;
use wgpu::util::DeviceExt;

#[path = "water_material_tests.rs"]
mod material;
#[path = "water_scale_material_tests.rs"]
mod scale_material;

#[path = "shore_material_tests.rs"]
mod shore_material;

#[path = "sky_horizon_tests.rs"]
mod sky_horizon;

const W: u32 = 3440;
const H: u32 = 1417;
const ROI: u32 = 32;

// A cropped numeric experiment, not original-island scene or final postprocessing.
fn source() -> String {
    let common = crate::COMMON_SHADER
        .replace("\r\n", "\n")
        .replace("enable wgpu_binding_array;", "")
        .replace("binding_array<texture_2d_array<f32>>", "texture_2d_array<f32>")
        .replace("tex_pages[texture_page_index(loc)]", "tex_pages");
    let mut env = include_str!("shaders/env.wgsl")
        .replace("\r\n", "\n")
        .replace("tex_pages[texture_page_index(loc)]", "tex_pages")
        .replace("tex_pages[texture_page_index(ramp_loc)]", "tex_pages");
    let begin = env.find("    if(water_excluded(in.world_pos)){discard;}").unwrap();
    let end = begin + env[begin..].find("    let uv = screen_uv").unwrap();
    let gate = env[begin..end].to_string();
    env.replace_range(
        begin..end,
        "let test_reject=test_rejected(in);if(test_controls.z<1.5 && test_reject){discard;}\n",
    );
    env = env.replace(
        "    if(below) {",
        "    test_normal=vec4<f32>(n,select(0.0,1.0,below));\n    if(below) {",
    );
    env = env.replace(
        "    var fb:vec3<f32>;",
        "    test_refraction=vec4<f32>(distort2,ref_pos.z,1.0);\n    var fb:vec3<f32>;",
    );
    env=env.replace("    color = clamp(select(color,", "    test_raw=vec4<f32>(color,select(0.0,1.0,all(color==color) && all(abs(color)<vec3<f32>(3.4e38))));\n    color = clamp(select(color,");
    env = env.replace(
        "    return vec4<f32>(color, 1.0);\n}\n\n@fragment\nfn fs_water",
        "    if(test_controls.z>1.5 && test_reject){discard;}\n    return vec4<f32>(color, 1.0);\n}\n\n@fragment\nfn fs_water",
    );
    env=env.replace("return vec4<f32>(water_underside(in.world_pos,in.level,view_vec,n,breaker,cloud),1.0);", "let underside=water_underside(in.world_pos,in.level,view_vec,n,breaker,cloud);test_raw=vec4<f32>(underside,select(0.0,1.0,all(underside==underside)));if(test_controls.z>1.5 && test_reject){discard;}return vec4<f32>(underside,1.0);");
    let reject = gate
        .replace(
            "if(water_excluded(in.world_pos)){discard;}",
            "if(water_excluded(in.world_pos)){return true;}",
        )
        .replace(
            "let tolerance=0.6*(abs(dpdx(depth))+abs(dpdy(depth)))+0.000001;",
            "",
        )
        .replace("if(depth+tolerance<first)","let tolerance=select(0.6*(abs(dpdx(depth))+abs(dpdy(depth)))+0.000001,max(depth,first)*0.0000005,test_controls.z>0.5);if(depth+tolerance<first)")
        .replace("{discard;}", "{return true;}");
    format!(
        "{common}\n{}\n{env}\n{}\nfn test_rejected(in:WaterOut)->bool {{{reject} return false;}}",
        crate::object_shader_source(wgpu::Features::empty()).replace("\r\n", "\n").replace("tex_pages[texture_page_index(loc)]", "tex_pages"),
        r#"
@group(3) @binding(0) var<storage,read> test_points:array<vec4<f32>>;
@group(3) @binding(1) var<uniform> test_controls:vec4<f32>;
var<private> test_normal:vec4<f32>;
var<private> test_raw:vec4<f32>;
var<private> test_refraction:vec4<f32>;
fn test_vertex(i:u32)->WaterOut {
 let p=test_points[i].xyz;let world=p+ocean_render_displacement(p.xy,p.z);
 return WaterOut(frame.view_proj*vec4<f32>(world,1.0),world,p.z,vec3<f32>(p.xy,1.0));
}
@vertex fn test_mask_vs(@builtin(vertex_index)i:u32)->WaterOut {var o=test_vertex(i);o.clip.z=o.clip.w*0.5;return o;}
@vertex fn test_water_vs(@builtin(vertex_index)i:u32)->WaterOut {
 var o=test_vertex(i);
 let center=(test_controls.xy+vec2<f32>(16.0))/frame.screen.xy*2.0-1.0;
 o.clip.x=(o.clip.x-center.x*o.clip.w)*frame.screen.x/32.0;
 o.clip.y=(o.clip.y+center.y*o.clip.w)*frame.screen.y/32.0;
 return o;
}
struct TestPixel {@location(0) color:vec4<f32>,@location(1) normal:vec4<f32>,@location(2) raw:vec4<f32>,@location(3) refraction:vec4<f32>};
@fragment fn test_water_fs(input:WaterOut)->TestPixel {
 var v=input;v.clip=vec4<f32>(input.clip.xy+test_controls.xy,input.clip.zw);
 let color=water_pixel(v);
 return TestPixel(color,test_normal,test_raw,test_refraction);
}
@fragment fn test_depth_copy(in:SkyOut)->@builtin(frag_depth) f32 {return textureLoad(depth_tex,vec2<i32>(in.clip.xy+test_controls.xy),0);}
struct ScenePixel {@location(0) color:vec4<f32>,@builtin(frag_depth) depth:f32};
@fragment fn test_scene(in:SkyOut)->ScenePixel {
 let dir=normalize(sky_ray(in.ndc));
 var color=sky_pixel(in);var depth=0.0;
 // Controlled submerged bed / sloping beach, not a substitute water shader.
 let bed=test_controls.w;let t=(bed-frame.camera_pos.z)/min(dir.z,-0.000001);
 if(dir.z<0.0 && t>0.0){
  let p=frame.camera_pos.xyz+dir*t;let clip=frame.view_proj*vec4<f32>(p,1.0);
  let sand=mix(vec3<f32>(0.08,0.13,0.12),vec3<f32>(0.35,0.29,0.17),0.5+0.5*sin(p.x*0.07)*sin(p.y*0.09));
  color=vec4<f32>(ll_haze(sand,ll_atmos_eye(p-frame.camera_pos.xyz)),1.0);depth=clamp(clip.z/clip.w,0.0,1.0);
 }
 return ScenePixel(color,depth);
}
"#
    )
}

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

fn frame(vp: Mat4, eye: Vec3) -> FrameU {
    let mut u = FrameU::zeroed();
    let s = crate::SkyParams::default();
    let w = crate::WaterParams::default();
    u.view_proj = vp.to_cols_array_2d();
    u.inv_view_proj = vp.inverse().to_cols_array_2d();
    u.inv_view_proj_rot = (Mat4::from_translation(-eye) * vp.inverse()).to_cols_array_2d();
    u.eye_view_proj = u.view_proj;
    u.camera_pos = eye.extend(3.25).to_array();
    u.params = [1.0, 20.0, 0.0, 0.0];
    u.screen = [W as f32, H as f32, 1.0 / W as f32, 1.0 / H as f32];
    u.cam_up = [0.0, 0.0, 1.0, 20.0];
    u.sun_dir = s.sun_dir.extend(1.0).to_array();
    u.sun_color = s.sunlight.extend(1.0).to_array();
    u.water_fog = [0.0012, 0.0194, 0.0512, w.fog_density];
    u.water_params = [1.0 / s.light_norm.x.max(0.3), w.fresnel_scale, w.fresnel_offset, w.blur_multiplier];
    u.water_normal = w.normal_scale.extend(2.0_f32.powf(0.25)).to_array();
    u.water_waves = w.normal_scroll(u.camera_pos[3]);
    u.misc = [0.0, 1.0, 0.0, 0.0];
    u.sky_light = s.light_norm.extend(s.sun_moon_glow_factor).to_array();
    u.sky_sunlight = s.sunlight.extend(s.cloud_shadow).to_array();
    u.sky_ambient = s.ambient.extend(s.density_multiplier).to_array();
    u.sky_blue_horizon = s.blue_horizon.extend(s.haze_horizon).to_array();
    u.sky_blue_density = s.blue_density.extend(s.haze_density).to_array();
    u.sky_glow = s.glow.extend(s.max_y).to_array();
    u.sky_cloud_color = s.cloud_color.extend(s.cloud_scale).to_array();
    u.sky_cloud_pd1 = s.cloud_pos_density1.extend(s.cloud_variance).to_array();
    u.sky_cloud_pd2 = s.cloud_pos_density2.extend(s.hdr_scale).to_array();
    u.sky_sun = s.sun_dir.extend(s.sun_scale).to_array();
    u.sky_moon = s.moon_dir.extend(s.moon_scale).to_array();
    u.sky_misc = [s.dome_offset, s.dome_radius, s.moon_brightness, s.star_brightness];
    u.sky_ll = [1.0, s.distance_multiplier, 0.0, 0.0];
    u.sky_obj_light = s.object_sunlight.extend(0.0).to_array();
    u.tex_lod[1..].copy_from_slice(&s.surface_sunlight.to_array());
    u.sky_optics[3] = s.surface_shadow_weight;
    u.sky_stars = s.stars.uniform();
    u.tex_slots = [0, 0, 0, 1];
    u
}

fn resource_used(
    module: &naga::Module,
    info: &naga::valid::ModuleInfo,
    handle: naga::Handle<naga::GlobalVariable>,
    names: (&str, &str),
) -> bool {
    module
        .entry_points
        .iter()
        .enumerate()
        .any(|(i, entry)| (entry.name == names.0 || entry.name == names.1) && !info.get_entry_point(i)[handle].is_empty())
}

fn fixture_resources(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    module: &naga::Module,
    info: &naga::valid::ModuleInfo,
    entries: &[(&str, &str)],
) -> BTreeMap<(u32, u32), Resource> {
    let mut resources = BTreeMap::new();
    for (handle, g) in module.global_variables.iter() {
        let Some(binding) = g.binding.as_ref() else { continue };
        if !entries.iter().any(|&e| resource_used(module, info, handle, e)) {
            continue;
        }
        let key = (binding.group, binding.binding);
        let name = g.name.as_deref().unwrap_or("");
        let resource = match &module.types[g.ty].inner {
            naga::TypeInner::Image { .. } if name == "ocean_foam_pattern" => Resource::View(crate::ocean_foam::pattern_view(device, queue)),
            naga::TypeInner::Sampler { .. } if name == "vessel_foam_sampler" => Resource::Sampler(crate::ocean_foam::vessel_sampler(device)),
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
                let (t, v) = texture(device, w, h, layers, format, dimension);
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
                    upload(queue, &t, &data);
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
    resources
}

#[test]
fn water_final_color_early_vs_late_discard_gpu() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("color adapter");
    eprintln!("full water color adapter {:?}", adapter.get_info());
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: wgpu::Features::FLOAT32_FILTERABLE | wgpu::Features::DEPTH_CLIP_CONTROL,
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .expect("color device");
    let source = source();
    let module = naga::front::wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
        .validate(&module)
        .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("complete production water color"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let entries = [
        ("vs_sky", "test_scene"),
        ("test_mask_vs", "fs_water_interface"),
        ("test_water_vs", "test_water_fs"),
        ("vs_sky", "test_depth_copy"),
    ];
    let used = |handle: naga::Handle<naga::GlobalVariable>, names: (&str, &str)| {
        module
            .entry_points
            .iter()
            .enumerate()
            .any(|(i, e)| (e.name == names.0 || e.name == names.1) && !info.get_entry_point(i)[handle].is_empty())
    };
    let mut resources = fixture_resources(&device, &queue, &module, &info, &entries);
    let (scene, scene_view) = texture(&device, W, H, 1, wgpu::TextureFormat::Rgba32Float, wgpu::TextureViewDimension::D2);
    let (_scene_depth, depth_view) = texture(&device, W, H, 1, wgpu::TextureFormat::Depth32Float, wgpu::TextureViewDimension::D2);
    let (_interface, interface_view) = texture(&device, W, H, 1, wgpu::TextureFormat::Depth32Float, wgpu::TextureViewDimension::D2);
    resources.insert((0, 7), Resource::View(scene_view.clone()));
    resources.insert((0, 8), Resource::View(depth_view.clone()));
    resources.insert((0, 20), Resource::View(interface_view.clone()));
    let mut ocean = crate::ocean::OceanGpu::new(&device);
    let settings = crate::WaterEffects {
        experimental_ocean: true,
        ..Default::default()
    };
    ocean.prepare(&queue, settings, 3.25);
    let mut encoder = device.create_command_encoder(&Default::default());
    ocean.encode(&mut encoder);
    queue.submit([encoder.finish()]);
    resources.insert((0, 36), Resource::Buffer(ocean.buffer.clone()));
    resources.insert((0, 40), Resource::View(ocean.spectral.view.clone()));
    resources.insert((0, 41), Resource::Sampler(ocean.spectral.sampler.clone()));
    let mut fx = vec![0_u32; 64];
    for (i, v) in [-128_f32, -128.0, 256.0, 0.25].iter().enumerate() {
        fx[i] = v.to_bits();
    }
    fx[14] = 1 | 2048 | 256 | 512;
    fx[15] = 3;
    fx[22] = 1_f32.to_bits();
    let wave = settings.resolved_wave_frame(3.25);
    let wave_bytes = bytemuck::bytes_of(&wave);
    let mut bytes = bytemuck::cast_slice(&fx).to_vec();
    bytes[96..96 + wave_bytes.len()].copy_from_slice(wave_bytes);
    if let Resource::Buffer(b) = &resources[&(0, 17)] {
        queue.write_buffer(b, 0, &bytes[..96 + wave_bytes.len()]);
    }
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
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState {
                    cull_mode: None,
                    unclipped_depth: i == 2,
                    ..Default::default()
                },
                depth_stencil: {
                    Some(wgpu::DepthStencilState {
                        format: wgpu::TextureFormat::Depth32Float,
                        depth_write_enabled: Some(i != 2),
                        depth_compare: Some(if i == 0 || i == 3 {
                            wgpu::CompareFunction::Always
                        } else {
                            wgpu::CompareFunction::Greater
                        }),
                        stencil: Default::default(),
                        bias: Default::default(),
                    })
                },
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &(0..if i == 2 {
                        4
                    } else if i == 0 {
                        1
                    } else {
                        0
                    })
                        .map(|_| {
                            Some(wgpu::ColorTargetState {
                                format: wgpu::TextureFormat::Rgba32Float,
                                blend: None,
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
    let make_groups = |i: usize, resources: &BTreeMap<(u32, u32), Resource>| {
        (0..4)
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
                    label: Some("full shader reflected bindings"),
                    layout: &pipelines[i].get_bind_group_layout(group),
                    entries: &entries,
                })
            })
            .collect::<Vec<_>>()
    };
    let targets: Vec<_> = (0..4)
        .map(|_| {
            texture(
                &device,
                ROI,
                ROI,
                1,
                wgpu::TextureFormat::Rgba32Float,
                wgpu::TextureViewDimension::D2,
            )
        })
        .collect();
    let (_roi_depth, roi_depth_view) = texture(
        &device,
        ROI,
        ROI,
        1,
        wgpu::TextureFormat::Depth32Float,
        wgpu::TextureViewDimension::D2,
    );
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(ROI * ROI * 16 * 4),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    for pose in 0..8 {
        let case = pose / 2;
        let tick = (pose % 2) as f32;
        let angle = [5_f32, 5.0, 45.0, -5.0][case].to_radians();
        let eye = Vec3::new(tick * 0.2, -100.0 + tick * 0.1, 20.0 + 100.0 * angle.sin());
        let target = eye + Vec3::new(0.0, angle.cos(), -angle.sin());
        let view = glam::camera::rh::view::look_at_mat4(eye, target, Vec3::Z);
        let projection =
            glam::camera::rh::proj::directx::perspective_infinite_reverse(std::f32::consts::FRAC_PI_3, W as f32 / H as f32, 0.1);
        let vp = projection * view;
        let u = frame(vp, eye);
        if let Resource::Buffer(b) = &resources[&(0, 0)] {
            queue.write_buffer(b, 0, bytemuck::bytes_of(&u));
        }
        let points = crate::ocean::zoom_tests::production_horizon_mesh(eye);
        resources.insert(
            (3, 0),
            Resource::Buffer(device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: bytemuck::cast_slice(&points),
                usage: wgpu::BufferUsages::STORAGE,
            })),
        );
        let groups: Vec<_> = (0..4).map(|i| make_groups(i, &resources)).collect();
        let roi_y = if case == 0 {
            H as f32 * (0.5 - angle.tan() / (2.0 * 30_f32.to_radians().tan())) + 4.0
        } else {
            (H / 2 - 16) as f32
        };
        let roi_origin = wgpu::Origin3d {
            x: W / 2 - 16,
            y: roi_y as u32,
            z: 0,
        };
        let mut mode_pixels = Vec::new();
        for mode in 0..3 {
            if let Resource::Buffer(b) = &resources[&(3, 1)] {
                queue.write_buffer(
                    b,
                    0,
                    bytemuck::cast_slice(&[
                        (W / 2 - 16) as f32,
                        roi_origin.y as f32,
                        mode as f32,
                        if case == 2 { 19.5 } else { 0.0 },
                    ]),
                );
            }
            let mut encoder = device.create_command_encoder(&Default::default());
            for i in 0..3 {
                if i == 2 {
                    {
                        let (src, dst) = (&scene, &targets[0].0);
                        let mut from = src.as_image_copy();
                        from.origin = roi_origin;
                        encoder.copy_texture_to_texture(from, dst.as_image_copy(), dst.size());
                    }
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("native depth crop"),
                        color_attachments: &[],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &roi_depth_view,
                            depth_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::Clear(0.0),
                                store: wgpu::StoreOp::Store,
                            }),
                            stencil_ops: None,
                        }),
                        ..Default::default()
                    });
                    pass.set_pipeline(&pipelines[3]);
                    for (g, b) in groups[3].iter().enumerate() {
                        pass.set_bind_group(g as u32, b, &[]);
                    }
                    pass.draw(0..3, 0..1);
                }
                let colors: Vec<_> = if i == 0 {
                    vec![Some(wgpu::RenderPassColorAttachment {
                        view: &scene_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })]
                } else if i == 2 {
                    targets
                        .iter()
                        .enumerate()
                        .map(|(index, (_, v))| {
                            Some(wgpu::RenderPassColorAttachment {
                                view: v,
                                depth_slice: None,
                                resolve_target: None,
                                ops: wgpu::Operations {
                                    load: if index == 0 {
                                        wgpu::LoadOp::Load
                                    } else {
                                        wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                                    },
                                    store: wgpu::StoreOp::Store,
                                },
                            })
                        })
                        .collect()
                } else {
                    vec![]
                };
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some(entries[i].1),
                    color_attachments: &colors,
                    depth_stencil_attachment: {
                        Some(wgpu::RenderPassDepthStencilAttachment {
                            view: if i == 0 {
                                &depth_view
                            } else if i == 1 {
                                &interface_view
                            } else {
                                &roi_depth_view
                            },
                            depth_ops: Some(wgpu::Operations {
                                load: if i == 2 { wgpu::LoadOp::Load } else { wgpu::LoadOp::Clear(0.0) },
                                store: wgpu::StoreOp::Store,
                            }),
                            stencil_ops: None,
                        })
                    },
                    ..Default::default()
                });
                pass.set_pipeline(&pipelines[i]);
                for (g, b) in groups[i].iter().enumerate() {
                    pass.set_bind_group(g as u32, b, &[]);
                }
                pass.draw(0..if i == 0 { 3 } else { points.len() as u32 }, 0..1);
            }
            for (i, (t, _)) in targets.iter().enumerate() {
                encoder.copy_texture_to_buffer(
                    t.as_image_copy(),
                    wgpu::TexelCopyBufferInfo {
                        buffer: &readback,
                        layout: wgpu::TexelCopyBufferLayout {
                            offset: (i as u64) * u64::from(ROI * ROI * 16),
                            bytes_per_row: Some(ROI * 16),
                            rows_per_image: Some(ROI),
                        },
                    },
                    t.size(),
                );
            }
            queue.submit([encoder.finish()]);
            readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("full color map"));
            device.poll(wgpu::PollType::wait_indefinitely()).expect("full color GPU");
            let mapped = readback.get_mapped_range(..).expect("color data");
            let data = crate::readback::f32x4s(&mapped);
            let covered = data[1024..2048].iter().filter(|p| p[..3].iter().any(|v| v.abs() > 0.01)).count();
            let black = data[..1024]
                .iter()
                .filter(|p| p[3] > 0.5 && p[..3].iter().all(|v| *v < 0.00001))
                .count();
            let invalid = data[..1024].iter().filter(|p| p.iter().any(|v| !v.is_finite())).count();
            eprintln!("fullcolor pose={pose} mode={mode} covered={covered} black={black} invalid={invalid}");
            // Color alpha is already one in the copied background: it cannot mark water.
            // Cleared diagnostic targets remain zero when a fragment is discarded.
            let water_written = |i: usize| data[1024 + i][..3].iter().any(|v| v.abs() > 0.01);
            let unshaded = (0..1024).filter(|&i| !water_written(i)).count();
            let bad_raw = (0..1024)
                .filter(|&i| water_written(i) && (data[2048 + i][3] < 0.5 || data[2048 + i][..3].iter().any(|v| !v.is_finite())))
                .count();
            let invalid_diagnostics = (0..1024)
                .filter(|&i| {
                    water_written(i)
                        && [1024, 2048, 3072]
                            .iter()
                            .any(|&offset| data[offset + i].iter().any(|v| !v.is_finite()))
                })
                .count();
            eprintln!(
                "fullcolor pose={pose} mode={mode} unshaded={unshaded} shaded_raw_nonfinite={bad_raw} invalid_diagnostics={invalid_diagnostics}"
            );
            assert_eq!(covered + unshaded, 1024);
            assert_eq!(invalid_diagnostics, 0, "shaded diagnostic output must be finite");
            assert_eq!(bad_raw, 0, "raw water color must be finite before production sanitization");
            assert_eq!(invalid, 0);
            assert!(covered > 0, "water fixture must shade real fragments");
            mode_pixels.push(data);
            drop(mapped);
            readback.unmap();
        }
        for (a, b) in [(0, 1), (1, 2)] {
            let mut count = 0;
            let mut squared = 0.0_f64;
            let mut maximum = 0_f32;
            let mut normals = 0_f32;
            let mut below_changes = 0;
            let mut refr = 0_f32;
            let mut coverage_changes = 0;
            for i in 0..1024 {
                let covered = |m: usize| mode_pixels[m][1024 + i][..3].iter().any(|v| v.abs() > 0.01);
                coverage_changes += usize::from(covered(a) != covered(b));
                if !(covered(a) && covered(b)) {
                    continue;
                }
                count += 1;
                for (left, right) in mode_pixels[a][i][..3].iter().zip(&mode_pixels[b][i][..3]) {
                    let delta = (left - right).abs();
                    squared += f64::from(delta).powi(2);
                    maximum = maximum.max(delta);
                }
                for (left, right) in mode_pixels[a][1024 + i][..3].iter().zip(&mode_pixels[b][1024 + i][..3]) {
                    normals = normals.max((left - right).abs());
                }
                below_changes += usize::from(mode_pixels[a][1024 + i][3] != mode_pixels[b][1024 + i][3]);
                for (left, right) in mode_pixels[a][3072 + i][..2].iter().zip(&mode_pixels[b][3072 + i][..2]) {
                    refr = refr.max((left - right).abs());
                }
            }
            assert!(count > 0, "comparison must contain common shaded fragments");
            assert!(squared.is_finite() && maximum.is_finite() && normals.is_finite() && refr.is_finite());
            eprintln!(
                "colorAB pose={pose} modes={a}/{b} common={count} coverage_changes={coverage_changes} rgb_rmse={} rgb_max={maximum} normal_max={normals} below_changes={below_changes} refr_uv_max={refr}",
                (squared / (3 * count).max(1) as f64).sqrt()
            );
        }
    }
    drop(scene);
}

/// Execute the production water material with its actual FFT/mip fields. A
/// patterned-minus-black planar capture isolates reflected-light contribution
/// without replacing or instrumenting any part of water_pixel.
#[test]
fn water_fine_band_changes_production_reflections_without_moving_geometry_gpu() {
    const WIDTH: u32 = 256;
    const HEIGHT: u32 = 160;
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("fine reflection adapter");
    eprintln!("full fine reflection adapter {:?}", adapter.get_info());
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: wgpu::Features::FLOAT32_FILTERABLE,
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .expect("fine reflection device");
    let source = format!(
        "{}\n{}\n{}\n{}",
        crate::COMMON_SHADER,
        crate::object_shader_source(wgpu::Features::empty()),
        include_str!("shaders/env.wgsl"),
        r#"
@group(3) @binding(0) var<storage,read> fine_points:array<vec4<f32>>;
@group(3) @binding(1) var<uniform> fine_capture:vec4<f32>;
@vertex fn fine_water_vs(@builtin(vertex_index) i:u32)->WaterOut {
 let p=fine_points[i].xyz;let world=p+ocean_visible_displacement(p.xy,p.z);
 return WaterOut(frame.view_proj*vec4<f32>(world,1.0),world,p.z,vec3<f32>(p.xy,1.0));
}
struct FinePixel {@location(0) color:vec4<f32>,@location(1) geometry:vec4<f32>}
@fragment fn fine_water_fs(input:WaterOut)->FinePixel {
 return FinePixel(water_pixel(input),vec4<f32>(input.world_pos,1.0));
}
@fragment fn fine_capture_fs(input:SkyOut)->@location(0)vec4<f32> {
 // A controlled reflected target, not an approximation of water shading.
 let bands=0.5+0.5*sin(input.clip.x*0.19)*cos(input.clip.y*0.13);
 let color=mix(vec3<f32>(0.015,0.025,0.045),vec3<f32>(0.65,0.75,0.85),bands);
 return vec4<f32>(color*fine_capture.x,1.0);
}
"#
    )
    .replace("enable wgpu_binding_array;", "")
    .replace("binding_array<texture_2d_array<f32>>", "texture_2d_array<f32>")
    .replace("tex_pages[texture_page_index(loc)]", "tex_pages")
    .replace("tex_pages[texture_page_index(ramp_loc)]", "tex_pages");
    let module = naga::front::wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
        .validate(&module)
        .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("unmodified water material fine reflection regression"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let entries = [("vs_sky", "fine_capture_fs"), ("fine_water_vs", "fine_water_fs")];
    let mut resources = fixture_resources(&device, &queue, &module, &info, &entries);
    let pipelines: Vec<_> = entries
        .iter()
        .enumerate()
        .map(|(index, &(vs, fs))| {
            let targets = vec![
                Some(wgpu::ColorTargetState {
                    format: if index == 0 {
                        wgpu::TextureFormat::Rgba16Float
                    } else {
                        wgpu::TextureFormat::Rgba32Float
                    },
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                });
                if index == 0 { 1 } else { 2 }
            ];
            device.create_render_pipeline_cached(&wgpu::RenderPipelineDescriptor {
                label: Some(fs),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState {
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &targets,
                }),
                multiview_mask: None,
                cache: None,
            })
        })
        .collect();
    let make_groups = |index: usize, resources: &BTreeMap<(u32, u32), Resource>| {
        (0..4)
            .map(|group| {
                let bindings: Vec<_> = module
                    .global_variables
                    .iter()
                    .filter(|(h, g)| {
                        g.binding.as_ref().is_some_and(|b| b.group == group) && resource_used(&module, &info, *h, entries[index])
                    })
                    .map(|(_, g)| {
                        let binding = g.binding.as_ref().unwrap();
                        wgpu::BindGroupEntry {
                            binding: binding.binding,
                            resource: resources[&(group, binding.binding)].binding(),
                        }
                    })
                    .collect();
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("fine full-water resources"),
                    layout: &pipelines[index].get_bind_group_layout(group),
                    entries: &bindings,
                })
            })
            .collect::<Vec<_>>()
    };
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let (capture, capture_mips) = crate::water_reflection_mips::ReflectionMips::new(&device, WIDTH, HEIGHT, &sampler);
    resources.insert((0, 5), Resource::View(capture_mips.sampled.clone()));
    // The unmodified admission path reads a full-size empty interface/depth.
    for binding in [8, 20] {
        let (_, view) = texture(
            &device,
            WIDTH,
            HEIGHT,
            1,
            wgpu::TextureFormat::Depth32Float,
            wgpu::TextureViewDimension::D2,
        );
        resources.insert((0, binding), Resource::View(view));
    }
    let mut points = Vec::new();
    for y in 0..32 {
        for x in 0..32 {
            for (dx, dy) in [(0, 0), (1, 0), (1, 1), (0, 0), (1, 1), (0, 1)] {
                points.push([-64.0 + (x + dx) as f32 * 4.0, -32.0 + (y + dy) as f32 * 4.0, 20.0, 1.0]);
            }
        }
    }
    resources.insert(
        (3, 0),
        Resource::Buffer(device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("fixed metric water mesh"),
            contents: bytemuck::cast_slice(&points),
            usage: wgpu::BufferUsages::STORAGE,
        })),
    );
    let targets: Vec<_> = (0..2)
        .map(|_| {
            texture(
                &device,
                WIDTH,
                HEIGHT,
                1,
                wgpu::TextureFormat::Rgba32Float,
                wgpu::TextureViewDimension::D2,
            )
        })
        .collect();
    let plane_bytes = u64::from(WIDTH * HEIGHT * 16);
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("production reflection RGB and geometry"),
        size: plane_bytes * 2,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let original = include_str!("shaders/ocean.wgsl");
    let fine_write = "destination[6u*SIZE+index]=vec4<f32>(h,0.0,0.0)";
    assert!(
        original.contains(fine_write),
        "test-only fine suppression must target the appended field"
    );
    let no_fine = original.replace(fine_write, "destination[6u*SIZE+index]=vec4<f32>(0.0)");
    let mut oceans = [
        crate::ocean::OceanGpu::with_shader(&device, &no_fine),
        crate::ocean::OceanGpu::new(&device),
    ];
    let settings = crate::WaterEffects {
        experimental_ocean: true,
        ..Default::default()
    };
    for ocean in &mut oceans {
        ocean.prepare(&queue, settings, 3.25);
        let mut encoder = device.create_command_encoder(&Default::default());
        ocean.encode(&mut encoder);
        queue.submit([encoder.finish()]);
    }
    let mut fx = vec![0_u32; 64];
    for (i, v) in [-128_f32, -128.0, 256.0, 0.25].iter().enumerate() {
        fx[i] = v.to_bits();
    }
    fx[14] = 1 | 2048 | 256 | 512;
    fx[15] = 3;
    fx[22] = 1_f32.to_bits();
    fx[23] = 1_f32.to_bits();
    let wave = settings.resolved_wave_frame(3.25);
    let mut bytes = bytemuck::cast_slice(&fx).to_vec();
    bytes[96..96 + std::mem::size_of_val(&wave)].copy_from_slice(bytemuck::bytes_of(&wave));
    if let Resource::Buffer(buffer) = &resources[&(0, 17)] {
        queue.write_buffer(buffer, 0, &bytes[..96 + std::mem::size_of_val(&wave)]);
    }
    let mut contact_sheet = Vec::new();
    for (pose, eye) in [Vec3::new(0.0, -5.0, 21.6), Vec3::new(0.0, -25.0, 25.0)].into_iter().enumerate() {
        let view = glam::camera::rh::view::look_at_mat4(eye, Vec3::new(0.0, 4.0, 20.0), Vec3::Z);
        let projection =
            glam::camera::rh::proj::directx::perspective_infinite_reverse(std::f32::consts::FRAC_PI_3, WIDTH as f32 / HEIGHT as f32, 0.1);
        let vp = projection * view;
        let mut u = frame(vp, eye);
        u.screen = [WIDTH as f32, HEIGHT as f32, 1.0 / WIDTH as f32, 1.0 / HEIGHT as f32];
        u.motion_vp = (vp * Mat4::from_translation(eye)).to_cols_array_2d();
        u.misc[1] = 0.0;
        u.misc[2] = 1.0;
        if let Resource::Buffer(buffer) = &resources[&(0, 0)] {
            queue.write_buffer(buffer, 0, bytemuck::bytes_of(&u));
        }
        let mut cases = Vec::new();
        for ocean in &oceans {
            resources.insert((0, 36), Resource::Buffer(ocean.buffer.clone()));
            resources.insert((0, 40), Resource::View(ocean.spectral.view.clone()));
            resources.insert((0, 41), Resource::Sampler(ocean.spectral.sampler.clone()));
            let groups = [make_groups(0, &resources), make_groups(1, &resources)];
            for pattern in [0.0f32, 1.0] {
                if let Resource::Buffer(buffer) = &resources[&(3, 1)] {
                    queue.write_buffer(buffer, 0, bytemuck::cast_slice(&[pattern, 0.0, 0.0, 0.0]));
                }
                let mut encoder = device.create_command_encoder(&Default::default());
                for pass_index in 0..2 {
                    if pass_index == 1 {
                        capture_mips.encode(&mut encoder);
                    }
                    let views: Vec<_> = if pass_index == 0 {
                        vec![&capture]
                    } else {
                        targets.iter().map(|(_, view)| view).collect()
                    };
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
                        label: Some(entries[pass_index].1),
                        color_attachments: &attachments,
                        ..Default::default()
                    });
                    pass.set_pipeline(&pipelines[pass_index]);
                    for (index, group) in groups[pass_index].iter().enumerate() {
                        pass.set_bind_group(index as u32, group, &[]);
                    }
                    pass.draw(0..if pass_index == 0 { 3 } else { points.len() as u32 }, 0..1);
                }
                for (index, (target, _)) in targets.iter().enumerate() {
                    encoder.copy_texture_to_buffer(
                        target.as_image_copy(),
                        wgpu::TexelCopyBufferInfo {
                            buffer: &readback,
                            layout: wgpu::TexelCopyBufferLayout {
                                offset: index as u64 * plane_bytes,
                                bytes_per_row: Some(WIDTH * 16),
                                rows_per_image: Some(HEIGHT),
                            },
                        },
                        target.size(),
                    );
                }
                queue.submit([encoder.finish()]);
                readback.map_async(wgpu::MapMode::Read, .., |result| result.expect("fine reflection map"));
                device
                    .poll(wgpu::PollType::wait_indefinitely())
                    .expect("fine reflection completion");
                let mapped = readback.get_mapped_range(..).unwrap();
                let pixels = crate::readback::f32x4s(&mapped);
                assert!(pixels.iter().flatten().all(|value| value.is_finite()));
                cases.push(pixels);
                drop(mapped);
                readback.unmap();
            }
        }
        let pixels = (WIDTH * HEIGHT) as usize;
        for case in &cases[1..] {
            assert_eq!(
                &cases[0][pixels..],
                &case[pixels..],
                "fine optics must not alter geometry or coverage"
            );
        }
        let mut covered = 0;
        let mut reflection_energy = 0.0f64;
        let mut reflection_delta = 0.0f64;
        let mut rgb_delta = 0.0f64;
        for i in 0..pixels {
            if cases[0][pixels + i][3] == 0.0 {
                continue;
            }
            covered += 1;
            for channel in 0..3 {
                let baseline = cases[1][i][channel] - cases[0][i][channel];
                let fine = cases[3][i][channel] - cases[2][i][channel];
                reflection_energy += f64::from(fine).powi(2);
                reflection_delta += f64::from(fine - baseline).powi(2);
                rgb_delta += f64::from(cases[3][i][channel] - cases[1][i][channel]).powi(2);
            }
        }
        assert!(covered > pixels / 4, "the full material must shade a useful water area");
        let reflection_rms = (reflection_energy / (3 * covered) as f64).sqrt();
        let reflected_change = (reflection_delta / (3 * covered) as f64).sqrt();
        let color_change = (rgb_delta / (3 * covered) as f64).sqrt();
        assert!(
            reflection_rms > 0.005,
            "the patterned capture must contribute actual reflected light"
        );
        assert!(reflected_change > 0.00001, "fine slopes/variance must reach actual reflected RGB");
        assert!(color_change > 0.00001, "the active fine band must change final water RGB");
        eprintln!(
            "fine fullwater pose={pose}: covered={covered}, reflected RMS={reflection_rms:.8}, reflection change={reflected_change:.8}, final RGB change={color_change:.8}, geometry identical"
        );
        contact_sheet.push(cases[1][..pixels].to_vec());
        contact_sheet.push(cases[3][..pixels].to_vec());
    }
    // Optional raw visual evidence: two columns (suppressed / active fine band),
    // near pose above the farther pose. No image assets or outputs are tracked.
    if let Some(path) = std::env::var_os("AURORA_WATER_FINE_CAPTURE") {
        let mut ppm = format!("P6\n{} {}\n255\n", WIDTH * 2, HEIGHT * 2).into_bytes();
        for row in 0..2 {
            for y in 0..HEIGHT {
                for column in 0..2 {
                    for x in 0..WIDTH {
                        let color = contact_sheet[row * 2 + column][(y * WIDTH + x) as usize];
                        for value in &color[..3] {
                            ppm.push((value.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0).round() as u8);
                        }
                    }
                }
            }
        }
        std::fs::write(path, ppm).expect("optional fine reflection contact sheet");
    }
}

#[test]
fn water_fft_horizon_air_uses_directional_sky_gpu() {
    let _lock = crate::test_gpu::lock();
    let adapter = pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default())).expect("horizon adapter");
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .expect("horizon device");
    // Keep the viewing direction and underlying radiance fixed while the
    // optical path changes. A second surface measures transmitted contrast.
    let shader_source = source()
        + r#"
@group(0) @binding(220) var<storage, read_write> samples:array<vec4<f32>>;
@compute @workgroup_size(1)
fn sample_water_air(@builtin(global_invocation_id) gid:vec3<u32>) {
    let range = array<f32,6>(64.0, 1024.0, 4096.0, 8192.0, 16384.0, 65536.0)[gid.x];
    let bearing = array<vec2<f32>,2>(vec2<f32>(0.0,1.0), vec2<f32>(1.0,0.0))[gid.y];
    let dir = normalize(vec3<f32>(bearing, select(-0.001, -0.15, gid.z != 0u)));
    let transmission = ll_atmos(dir * range).atten;
    let surface = vec3<f32>(0.10, 0.06, 0.03);
    let base = ocean_air_haze(surface, dir, transmission);
    let alt = ocean_air_haze(surface + vec3<f32>(0.25), dir, transmission);
    let i = ((gid.z*2u + gid.y)*6u + gid.x)*4u;
    samples[i] = vec4<f32>(base, 0.0);
    samples[i+1u] = vec4<f32>(sky_color(dir), 0.0);
    samples[i+2u] = vec4<f32>(transmission, 0.0);
    samples[i+3u] = vec4<f32>(alt-base, 0.0);
}"#;
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("water horizon scattering"),
        source: wgpu::ShaderSource::Wgsl(shader_source.into()),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("water horizon scattering"),
        layout: None,
        module: &shader,
        entry_point: Some("sample_water_air"),
        compilation_options: Default::default(),
        cache: None,
    });
    let buf = |size, usage| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size,
            usage,
            mapped_at_creation: false,
        })
    };
    let uniforms = buf(
        std::mem::size_of::<FrameU>() as u64,
        wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    );
    let bytes = 6 * 2 * 2 * 4 * 16;
    let result = buf(bytes, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
    let readback = buf(bytes, wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniforms.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 220,
                resource: result.as_entire_binding(),
            },
        ],
    });
    let eye = Vec3::new(0.0, 0.0, 27.0);
    let vp = glam::camera::rh::proj::directx::perspective_infinite_reverse(1.0, 1.0, 0.1)
        * glam::camera::rh::view::look_at_mat4(eye, eye + Vec3::Y, Vec3::Z);
    let surface = Vec3::new(0.10, 0.06, 0.03);
    for elevation in [6_f32, 45.] {
        for density in [0., 0.0000001, 0.00001, 0.00004, 0.00009, 0.0001799, 0.00036, 0.002] {
            let mut u = frame(vp, eye);
            let (z, y) = elevation.to_radians().sin_cos();
            let light = Vec3::new(0.0, y, z);
            u.sky_light = light.extend(u.sky_light[3]).to_array();
            u.sun_dir = light.extend(u.sun_dir[3]).to_array();
            u.sky_ambient[3] = density;
            queue.write_buffer(&uniforms, 0, bytemuck::bytes_of(&u));
            let mut encoder = device.create_command_encoder(&Default::default());
            {
                let mut pass = encoder.begin_compute_pass(&Default::default());
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, &group, &[]);
                pass.dispatch_workgroups(6, 2, 2);
            }
            encoder.copy_buffer_to_buffer(&result, 0, &readback, 0, bytes);
            queue.submit([encoder.finish()]);
            readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("map horizon samples"));
            device.poll(wgpu::PollType::wait_indefinitely()).expect("horizon GPU");
            let mapped = readback.get_mapped_range(..).expect("horizon samples");
            let data = crate::readback::f32x4s(&mapped);
            let mut last = Vec3::ZERO;
            for (index, sample) in data.chunks_exact(4).enumerate() {
                let [current, sky, atten, contrast] = std::array::from_fn(|i| Vec3::from_array(sample[i][..3].try_into().unwrap()));
                let range = index % 6;
                let expected = sky + (surface - sky) * atten;
                assert!(
                    current.abs_diff_eq(expected, 1e-5),
                    "sun={elevation} density={density} range={range}: {current:?} {expected:?}"
                );
                assert!(
                    contrast.abs_diff_eq(atten * 0.25, 1e-5),
                    "transmitted contrast {index}: {contrast:?} {atten:?}"
                );
                let error = (current - sky).abs();
                if range > 0 {
                    assert!(
                        error.cmple(last + Vec3::splat(1e-5)).all(),
                        "air colour reversed along the ray: {last:?} to {error:?}"
                    );
                }
                last = error;
                if density == 0.0 {
                    assert!(current.abs_diff_eq(surface, 1e-6));
                }
                if range == 5 && density >= 0.0001799 && index < 12 {
                    assert!(error.max_element() < 0.001, "far horizon: {current:?}, sky={sky:?}");
                }
            }
            drop(mapped);
            readback.unmap();
        }
    }
}

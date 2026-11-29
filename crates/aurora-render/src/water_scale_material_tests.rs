//! Measured scene inputs around the production water material. The opaque
//! references are analytic geometry, not imported grid assets or the viewer's
//! mesh planner. FFT evolution, slope reconstruction, planar mip generation
//! and water_pixel all execute their production code.
use super::*;

const WIDTH: u32 = 384;
const HEIGHT: u32 = 240;
const PIXELS: usize = (WIDTH * HEIGHT) as usize;
const ENTRIES: [(&str, &str); 3] = [
    ("vs_sky", "scale_scene_fs"),
    ("vs_sky", "scale_capture_fs"),
    ("scale_water_vs", "scale_water_fs"),
];

const SCENE: &str = r#"
@group(3) @binding(0) var<storage,read> scale_points:array<vec4<f32>>;
@group(3) @binding(1) var<uniform> scale_capture:vec4<f32>;
struct ScaleHit {distance:f32, normal:vec3<f32>, id:f32};
fn scale_box(ro:vec3<f32>,rd:vec3<f32>,lo:vec3<f32>,hi:vec3<f32>,id:f32)->ScaleHit {
 let inv=1.0/select(vec3<f32>(1e-7),rd,abs(rd)>vec3<f32>(1e-7));
 let a=(lo-ro)*inv;let b=(hi-ro)*inv;let enter=min(a,b);let leave=max(a,b);
 let near=max(enter.x,max(enter.y,enter.z));let far=min(leave.x,min(leave.y,leave.z));
 if(near>far || far<=0.0){return ScaleHit(1e8,vec3<f32>(0.0),0.0);}
 let n=-sign(rd)*select(vec3<f32>(0.0),vec3<f32>(1.0),enter>=vec3<f32>(near));
 return ScaleHit(max(near,0.0),n,id);
}
fn scale_hull(ro0:vec3<f32>,rd:vec3<f32>)->ScaleHit {
 // Exactly 6 m overall, 2.2 m maximum beam; a tapered bow and V bottom.
 let ro=ro0-vec3<f32>(2.5,2.0,20.0);
 let planes=array<vec4<f32>,10>(
  vec4<f32>(1.,0.,0.,1.1),vec4<f32>(-1.,0.,0.,1.1),
  vec4<f32>(0.,1.,0.,3.2),vec4<f32>(0.,-1.,0.,2.8),
  vec4<f32>(0.,0.,1.,.75),vec4<f32>(0.,0.,-1.,.55),
  vec4<f32>(1.,.6,0.,2.2),vec4<f32>(-1.,.6,0.,2.2),
  vec4<f32>(1.,0.,-.8,.8),vec4<f32>(-1.,0.,-.8,.8));
 var near=0.0;var far=1e8;var normal=vec3<f32>(0.,0.,1.);
 for(var i=0u;i<10u;i++){
  let p=planes[i];let den=dot(p.xyz,rd);let distance=p.w-dot(p.xyz,ro);
  if(abs(den)<1e-7){if(distance<0.0){return ScaleHit(1e8,normal,0.0);}continue;}
  let t=distance/den;
  if(den<0.0){if(t>near){near=t;normal=normalize(p.xyz);}}else{far=min(far,t);}
 }
 if(near>far || far<=0.0){return ScaleHit(1e8,normal,0.0);}
 return ScaleHit(near,normal,1.0);
}
fn scale_closer(a:ScaleHit,b:ScaleHit)->ScaleHit {if(b.distance<a.distance){return b;}return a;}
fn scale_hit(ro:vec3<f32>,rd:vec3<f32>)->ScaleHit {
 var h=scale_hull(ro,rd);
 h=scale_closer(h,scale_box(ro,rd,vec3<f32>(1.65,.2,20.75),vec3<f32>(3.35,1.8,21.15),2.));
 h=scale_closer(h,scale_box(ro,rd,vec3<f32>(1.6,2.2,20.75),vec3<f32>(3.4,2.3,21.45),2.));
 // Quay metre joints and a 1.8 m figure supply independent scale anchors.
 h=scale_closer(h,scale_box(ro,rd,vec3<f32>(-7.,-3.,16.),vec3<f32>(-3.5,6.,20.7),3.));
 h=scale_closer(h,scale_box(ro,rd,vec3<f32>(-5.1,.8,21.5),vec3<f32>(-4.7,1.1,22.2),4.));
 h=scale_closer(h,scale_box(ro,rd,vec3<f32>(-5.08,.83,22.2),vec3<f32>(-4.72,1.08,22.5),4.));
 h=scale_closer(h,scale_box(ro,rd,vec3<f32>(-5.08,.83,20.7),vec3<f32>(-4.92,1.08,21.5),4.));
 h=scale_closer(h,scale_box(ro,rd,vec3<f32>(-4.88,.83,20.7),vec3<f32>(-4.72,1.08,21.5),4.));
 h=scale_closer(h,scale_box(ro,rd,vec3<f32>(-14.,7.,16.),vec3<f32>(-7.,31.,35.),5.));
 h=scale_closer(h,scale_box(ro,rd,vec3<f32>(-8.,15.,16.),vec3<f32>(-6.,21.,31.),5.));
 // A distant upright makes reflection continuity legible away from the hull.
 h=scale_closer(h,scale_box(ro,rd,vec3<f32>(7.5,26.,19.),vec3<f32>(8.,26.5,27.),6.));
 if(rd.z<-.00001){let t=(0.0-ro.z)/rd.z;if(t>0.0 && t<h.distance){h=ScaleHit(t,vec3<f32>(0.,0.,1.),7.);}}
 return h;
}
fn scale_color(p:vec3<f32>,h:ScaleHit,rd:vec3<f32>)->vec3<f32> {
 if(h.id==0.0){return sky_color(vec3<f32>(rd.xy,abs(rd.z)));}
 var color=vec3<f32>(.46,.39,.29);
 if(h.id==1.0){color=select(vec3<f32>(.62,.51,.34),vec3<f32>(.28,.025,.015),p.z<20.08);}
 if(h.id==2.0){color=vec3<f32>(.095,.065,.045);}
 if(h.id==3.0){color*=mix(.65,1.0,smoothstep(.025,.07,abs(fract(p.y)-.5)));}
 if(h.id==4.0){color=vec3<f32>(.10,.18,.23);}
 if(h.id==5.0){color=vec3<f32>(.09,.08,.065)*(0.85+0.15*cos(p.y*2.0));}
 if(h.id==6.0){color=select(vec3<f32>(.07,.10,.12),vec3<f32>(.5,.54,.56),fract(p.z*.5)<.2);}
 if(h.id==7.0){color=vec3<f32>(.16,.19,.11);}
 return color*(.36+.64*max(dot(h.normal,normalize(vec3<f32>(-.4,-.5,1.))),0.0));
}
struct ScaleScenePixel {
 @location(0) color:vec4<f32>,@location(1) geometry:vec4<f32>,@builtin(frag_depth) depth:f32
};
@fragment fn scale_scene_fs(input:SkyOut)->ScaleScenePixel {
 let rd=sky_ray(input.ndc);let ro=frame.camera_pos.xyz;let hit=scale_hit(ro,rd);
 let p=ro+rd*hit.distance;let clip=frame.view_proj*vec4<f32>(p,1.0);
 let geometry=select(vec4<f32>(p,hit.id),vec4<f32>(0.0),hit.id==0.0);
 let depth=select(clamp(clip.z/clip.w,0.0,1.0),0.0,hit.id==0.0);
 return ScaleScenePixel(vec4<f32>(scale_color(p,hit,rd),1.0),geometry,depth);
}
struct ScaleCapturePixel {@location(0) color:vec4<f32>,@builtin(frag_depth) depth:f32};
@fragment fn scale_capture_fs(input:SkyOut)->ScaleCapturePixel {
 let original=sky_ray(input.ndc);let rd=vec3<f32>(original.xy,-original.z);
 var ro=vec3<f32>(frame.camera_pos.xy,40.0-frame.camera_pos.z);
 // The production planar pass clips below its nominal water plane.
 if(rd.z<=0.00001){return ScaleCapturePixel(vec4<f32>(sky_color(vec3<f32>(rd.xy,abs(rd.z)))*scale_capture.x,1.0),0.0);}
 ro+=rd*max((20.0001-ro.z)/rd.z,0.0);
 let hit=scale_hit(ro,rd);let p=ro+rd*hit.distance;
 let color=scale_color(p,hit,rd);
 let clip=frame.water_refl_vp*vec4<f32>(p,1.0);
 let depth=select(clamp(clip.z/clip.w,0.0,1.0),0.0,hit.id==0.0);
 return ScaleCapturePixel(vec4<f32>(color*scale_capture.x,1.0),depth);
}
@vertex fn scale_water_vs(@builtin(vertex_index)i:u32)->WaterOut {
 let p=scale_points[i].xyz;
 var world=p;if(water_fx_on(2048u)){world+=ocean_visible_displacement(p.xy,p.z);}
 return WaterOut(frame.view_proj*vec4<f32>(world,1.0),world,p.z,vec3<f32>(p.xy,1.0));
}
struct ScaleWaterPixel {@location(0) color:vec4<f32>,@location(1) geometry:vec4<f32>};
@fragment fn scale_water_fs(input:WaterOut)->ScaleWaterPixel {
 return ScaleWaterPixel(water_pixel(input),vec4<f32>(input.world_pos,-1.0));
}
"#;

struct Material {
    module: naga::Module,
    info: naga::valid::ModuleInfo,
    pipelines: Vec<wgpu::RenderPipeline>,
}
impl Material {
    fn new(device: &wgpu::Device, env: &str) -> Self {
        let source = format!("{}\n{}\n{env}\n{SCENE}", crate::COMMON_SHADER, crate::object_shader_source(wgpu::Features::empty()))
            .replace("enable wgpu_binding_array;", "")
            .replace("binding_array<texture_2d_array<f32>>", "texture_2d_array<f32>")
            .replace("tex_pages[texture_page_index(loc)]", "tex_pages")
            .replace("tex_pages[texture_page_index(ramp_loc)]", "tex_pages");
        let module = naga::front::wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
        let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
            .validate(&module)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("production water scale scene"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let pipelines = ENTRIES
            .iter()
            .enumerate()
            .map(|(index, &(vs, fs))| {
                let capture = index == 1;
                let targets = vec![
                    Some(wgpu::ColorTargetState {
                        format: if capture {
                            wgpu::TextureFormat::Rgba16Float
                        } else {
                            wgpu::TextureFormat::Rgba32Float
                        },
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    });
                    if capture { 1 } else { 2 }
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
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: wgpu::TextureFormat::Depth32Float,
                        depth_write_enabled: Some(index <= 1),
                        depth_compare: Some(if index <= 1 {
                            wgpu::CompareFunction::Always
                        } else {
                            wgpu::CompareFunction::GreaterEqual
                        }),
                        stencil: Default::default(),
                        bias: Default::default(),
                    }),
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
        Self { module, info, pipelines }
    }
    fn groups(&self, device: &wgpu::Device, index: usize, resources: &BTreeMap<(u32, u32), Resource>) -> Vec<wgpu::BindGroup> {
        let last_group = self
            .module
            .global_variables
            .iter()
            .filter(|(handle, _)| resource_used(&self.module, &self.info, *handle, ENTRIES[index]))
            .filter_map(|(_, g)| g.binding.as_ref().map(|b| b.group))
            .max()
            .unwrap_or(0);
        (0..=last_group)
            .map(|group| {
                let bindings: Vec<_> = self
                    .module
                    .global_variables
                    .iter()
                    .filter_map(|(handle, g)| {
                        let b = g.binding.as_ref()?;
                        (b.group == group && resource_used(&self.module, &self.info, handle, ENTRIES[index])).then(|| {
                            wgpu::BindGroupEntry {
                                binding: b.binding,
                                resource: resources[&(group, b.binding)].binding(),
                            }
                        })
                    })
                    .collect();
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("production scale fixture resources"),
                    layout: &self.pipelines[index].get_bind_group_layout(group),
                    entries: &bindings,
                })
            })
            .collect()
    }
}

#[derive(Clone, Copy)]
struct Case {
    name: &'static str,
    material: usize,
    ocean: usize,
    blur: f32,
    eep: bool,
    legacy: bool,
}

fn write_uniform(queue: &wgpu::Queue, resources: &BTreeMap<(u32, u32), Resource>, key: (u32, u32), bytes: &[u8]) {
    let Resource::Buffer(buffer) = &resources[&key] else {
        panic!("fixture uniform must be a buffer")
    };
    queue.write_buffer(buffer, 0, bytes);
}

fn write_ppm(path: &std::path::Path, pixels: &[[f32; 4]]) {
    let mut bytes = format!("P6\n{WIDTH} {HEIGHT}\n255\n").into_bytes();
    for pixel in pixels {
        for channel in &pixel[..3] {
            bytes.push((channel.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0).round() as u8);
        }
    }
    std::fs::write(path, bytes).expect("optional scale fixture image");
}

fn native_slope_rms(device: &wgpu::Device, queue: &wgpu::Queue, ocean: &crate::ocean::OceanGpu) -> [f64; 3] {
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("native reconstructed production slope moments"),
        size: crate::readback::readback_size(128 * 128 * 5 * 8),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        ocean.spectral.texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(128 * 8),
                rows_per_image: Some(128),
            },
        },
        ocean.spectral.texture.size(),
    );
    queue.submit([encoder.finish()]);
    readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("native slope moments map"));
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("native slope moments completion");
    let mapped = readback.get_mapped_range(..).unwrap();
    let values: Vec<_> = mapped
        .chunks_exact(2)
        .map(|v| {
            let bits = u16::from_le_bytes([v[0], v[1]]);
            let exponent = (bits >> 10) & 31;
            let fraction = f64::from(bits & 1023);
            assert_ne!(exponent, 31, "finite native half-float moments");
            let value = if exponent == 0 {
                fraction * 2_f64.powi(-24)
            } else {
                (1.0 + fraction / 1024.0) * 2_f64.powi(i32::from(exponent) - 15)
            };
            if bits & 0x8000 == 0 { value } else { -value }
        })
        .collect();
    let average =
        |layer: usize, channel: usize| (0..128 * 128).map(|i| values[(layer * 128 * 128 + i) * 4 + channel]).sum::<f64>() / 16384.0;
    // These are the actual native chart's vertical slope moments. They exclude
    // nonlinear horizontal chop, camera footprints and cross-band covariance.
    let result = [
        average(0, 3).sqrt() * 3.0,
        average(3, 2).sqrt() * (6.0 / 16.0),
        average(4, 2).sqrt() / 16.0,
    ];
    assert!(result.iter().all(|v| v.is_finite() && *v > 0.0));
    drop(mapped);
    readback.unmap();
    result
}

/// Real water_pixel A/B evidence, including reflected opaque geometry, not a
/// replacement analytic water shader. Optional captures are display-gamma raw
/// linear outputs, without the viewer's final exposure/TAA/postprocessing.
#[test]
fn water_scale_scene_production_material_and_band_ablation_gpu() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("scale scene adapter");
    eprintln!("scale scene adapter {:?}", adapter.get_info());
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: wgpu::Features::FLOAT32_FILTERABLE,
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .expect("scale scene device");
    let mut materials = vec![Material::new(&device, include_str!("shaders/env.wgsl"))];
    if let Some(path) = std::env::var_os("AURORA_WATER_SCALE_REFERENCE") {
        let source = std::fs::read_to_string(path).expect("reference env.wgsl path");
        materials.push(Material::new(&device, &source));
    }
    let mut resources = BTreeMap::new();
    for material in &materials {
        for (binding, resource) in fixture_resources(&device, &queue, &material.module, &material.info, &ENTRIES) {
            resources.entry(binding).or_insert(resource);
        }
    }
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        ..Default::default()
    });
    let (capture, capture_mips) = crate::water_reflection_mips::ReflectionMips::new(&device, WIDTH, HEIGHT, &sampler);
    resources.insert((0, 5), Resource::View(capture_mips.sampled.clone()));
    let image = |format| texture(&device, WIDTH, HEIGHT, 1, format, wgpu::TextureViewDimension::D2);
    let scene: Vec<_> = (0..2).map(|_| image(wgpu::TextureFormat::Rgba32Float)).collect();
    let targets: Vec<_> = (0..2).map(|_| image(wgpu::TextureFormat::Rgba32Float)).collect();
    let (scene_depth, scene_depth_view) = image(wgpu::TextureFormat::Depth32Float);
    let (water_depth, water_depth_view) = image(wgpu::TextureFormat::Depth32Float);
    let (_, capture_depth_view) = image(wgpu::TextureFormat::Depth32Float);
    resources.insert((0, 43), Resource::View(capture_depth_view.clone()));
    let (_, interface) = image(wgpu::TextureFormat::Depth32Float);
    resources.insert((0, 7), Resource::View(scene[0].1.clone()));
    resources.insert((0, 8), Resource::View(scene_depth_view.clone()));
    resources.insert((0, 20), Resource::View(interface));
    let mut points = Vec::new();
    for y in 0..64 {
        for x in 0..64 {
            for (dx, dy) in [(0, 0), (1, 0), (1, 1), (0, 0), (1, 1), (0, 1)] {
                points.push([-64.0 + (x + dx) as f32 * 2.0, -32.0 + (y + dy) as f32 * 2.0, 20.0, 1.0]);
            }
        }
    }
    resources.insert(
        (3, 0),
        Resource::Buffer(device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("metric scene water mesh; fixed tessellation"),
            contents: bytemuck::cast_slice(&points),
            usage: wgpu::BufferUsages::STORAGE,
        })),
    );
    let plane_bytes = (PIXELS * 16) as u64;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("scale scene color and world-position evidence"),
        size: crate::readback::readback_size(plane_bytes * 2),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let original = include_str!("shaders/ocean.wgsl");
    let anchor = "    // Fine ripples have one appended height field.";
    assert!(
        original.contains(anchor),
        "band ablation must follow both travelling coefficient accumulations"
    );
    let mut oceans = vec![crate::ocean::OceanGpu::new(&device)];
    for band in 0..3 {
        let source = original.replace(anchor, &format!("    if(id.z=={band}u){{h=vec2<f32>(0.0);}}\n{anchor}"));
        oceans.push(crate::ocean::OceanGpu::with_shader(&device, &source));
    }
    let settings = crate::WaterEffects {
        experimental_ocean: true,
        ..Default::default()
    };
    for ocean in &mut oceans {
        ocean.spectral.enabled = true;
        ocean.prepare(&queue, settings, 3.25);
        let mut encoder = device.create_command_encoder(&Default::default());
        ocean.encode(&mut encoder);
        queue.submit([encoder.finish()]);
    }
    let native_slopes = native_slope_rms(&device, &queue, &oceans[0]);
    eprintln!("native vertical slope RMS (broad with height gain / short with optical gain / fine): {native_slopes:?}");
    let mut fx = vec![0_u32; 64];
    for (i, value) in [-128_f32, -128.0, 256.0, 0.25].iter().enumerate() {
        fx[i] = value.to_bits();
    }
    fx[14] = 1 | 2048 | 256 | 512;
    fx[15] = 3;
    fx[22] = 1_f32.to_bits();
    fx[23] = 1_f32.to_bits();
    fx[40] = 7_f32.to_bits();
    fx[41] = 1_f32.to_bits();
    let wave = settings.resolved_wave_frame(3.25);
    let mut fx_bytes = bytemuck::cast_slice(&fx).to_vec();
    fx_bytes[96..96 + std::mem::size_of_val(&wave)].copy_from_slice(bytemuck::bytes_of(&wave));
    let default = Case {
        name: "current",
        material: 0,
        ocean: 0,
        blur: 0.04,
        eep: true,
        legacy: false,
    };
    let mut cases = vec![default];
    if materials.len() > 1 {
        cases.push(Case {
            name: "reference",
            material: 1,
            ..default
        });
    }
    cases.extend([
        Case {
            name: "no_broad",
            ocean: 1,
            ..default
        },
        Case {
            name: "no_short",
            ocean: 2,
            ..default
        },
        Case {
            name: "no_fine",
            ocean: 3,
            ..default
        },
        Case {
            name: "no_eep",
            eep: false,
            ..default
        },
        Case {
            name: "blur_min",
            blur: 0.0,
            ..default
        },
        Case {
            name: "blur_max",
            blur: 1.0,
            ..default
        },
        Case {
            name: "legacy_current",
            legacy: true,
            ..default
        },
    ]);
    if materials.len() > 1 {
        cases.push(Case {
            name: "legacy_reference",
            material: 1,
            legacy: true,
            ..default
        });
    }
    let output = std::env::var_os("AURORA_WATER_SCALE_CAPTURE").map(std::path::PathBuf::from);
    if let Some(path) = &output {
        std::fs::create_dir_all(path).expect("scale fixture capture directory");
    }
    let mut report = String::from("pose\tcase\twater_pixels\thull_pixels\treflected_rms\tchange_from_current\n");
    for (pose, eye) in [Vec3::new(8.0, -12.0, 24.2), Vec3::new(3.0, -9.0, 21.65)].into_iter().enumerate() {
        let view = glam::camera::rh::view::look_at_mat4(eye, Vec3::new(0.0, 5.0, 20.5), Vec3::Z);
        let projection =
            glam::camera::rh::proj::directx::perspective_infinite_reverse(std::f32::consts::FRAC_PI_3, WIDTH as f32 / HEIGHT as f32, 0.1);
        let vp = projection * view;
        let mut u = frame(vp, eye);
        u.screen = [WIDTH as f32, HEIGHT as f32, 1.0 / WIDTH as f32, 1.0 / HEIGHT as f32];
        u.motion_vp = (vp * Mat4::from_translation(eye)).to_cols_array_2d();
        let reflected_vp = projection * (view * super::super::reflection_matrix(Vec3::Z, -20.0));
        u.water_refl_vp = reflected_vp.to_cols_array_2d();
        u.water_refl_inv_vp = reflected_vp.inverse().to_cols_array_2d();
        u.cam_right = view.inverse().x_axis.to_array();
        u.cam_up = view.inverse().y_axis.truncate().extend(20.0).to_array();
        u.misc[1] = 0.0;
        u.misc[2] = 1.0;
        let mut results: BTreeMap<&str, Vec<[f32; 4]>> = BTreeMap::new();
        for case in &cases {
            // Two poses for the complete material; one is enough for controls/ablations.
            if pose == 1 && !matches!(case.name, "current" | "reference") {
                continue;
            }
            u.water_params[3] = case.blur;
            u.tex_slots[3] = u32::from(case.eep);
            write_uniform(&queue, &resources, (0, 0), bytemuck::bytes_of(&u));
            let flags = if case.legacy { 0_u32 } else { fx[14] };
            fx_bytes[56..60].copy_from_slice(&flags.to_ne_bytes());
            write_uniform(&queue, &resources, (0, 17), &fx_bytes[..176]);
            let ocean = &oceans[case.ocean];
            resources.insert((0, 36), Resource::Buffer(ocean.buffer.clone()));
            resources.insert((0, 40), Resource::View(ocean.spectral.view.clone()));
            resources.insert((0, 41), Resource::Sampler(ocean.spectral.sampler.clone()));
            let material = &materials[case.material];
            let groups: Vec<_> = (0..3).map(|i| material.groups(&device, i, &resources)).collect();
            let mut images = Vec::new();
            for capture_enabled in [0.0_f32, 1.0] {
                write_uniform(&queue, &resources, (3, 1), bytemuck::cast_slice(&[capture_enabled, 0.0, 0.0, 0.0]));
                let mut encoder = device.create_command_encoder(&Default::default());
                for pass_index in 0..3 {
                    if pass_index == 2 {
                        capture_mips.encode(&mut encoder);
                        for (source, target) in scene.iter().zip(&targets) {
                            encoder.copy_texture_to_texture(source.0.as_image_copy(), target.0.as_image_copy(), source.0.size());
                        }
                        // Keep sampled scene depth distinct from the depth attachment.
                        encoder.copy_texture_to_texture(scene_depth.as_image_copy(), water_depth.as_image_copy(), scene_depth.size());
                    }
                    let views: Vec<_> = match pass_index {
                        0 => scene.iter().map(|(_, v)| v).collect(),
                        1 => vec![&capture],
                        _ => targets.iter().map(|(_, v)| v).collect(),
                    };
                    let attachments: Vec<_> = views
                        .iter()
                        .map(|view| {
                            Some(wgpu::RenderPassColorAttachment {
                                view,
                                depth_slice: None,
                                resolve_target: None,
                                ops: wgpu::Operations {
                                    load: if pass_index == 2 {
                                        wgpu::LoadOp::Load
                                    } else {
                                        wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                                    },
                                    store: wgpu::StoreOp::Store,
                                },
                            })
                        })
                        .collect();
                    let depth = Some(wgpu::RenderPassDepthStencilAttachment {
                        view: match pass_index {
                            0 => &scene_depth_view,
                            1 => &capture_depth_view,
                            _ => &water_depth_view,
                        },
                        depth_ops: Some(wgpu::Operations {
                            load: if pass_index <= 1 {
                                wgpu::LoadOp::Clear(0.0)
                            } else {
                                wgpu::LoadOp::Load
                            },
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    });
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some(ENTRIES[pass_index].1),
                        color_attachments: &attachments,
                        depth_stencil_attachment: depth,
                        ..Default::default()
                    });
                    pass.set_pipeline(&material.pipelines[pass_index]);
                    for (index, group) in groups[pass_index].iter().enumerate() {
                        pass.set_bind_group(index as u32, group, &[]);
                    }
                    pass.draw(0..if pass_index == 2 { points.len() as u32 } else { 3 }, 0..1);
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
                readback.map_async(wgpu::MapMode::Read, .., |result| result.expect("scale scene map"));
                device.poll(wgpu::PollType::wait_indefinitely()).expect("scale scene completion");
                let mapped = readback.get_mapped_range(..).unwrap();
                let pixels = crate::readback::f32x4s(&mapped);
                assert!(
                    pixels.iter().flatten().all(|v| v.is_finite()),
                    "{} pose {pose} finite material",
                    case.name
                );
                images.push(pixels);
                drop(mapped);
                readback.unmap();
            }
            assert_eq!(
                &images[0][PIXELS..],
                &images[1][PIXELS..],
                "capture intensity cannot move scene or water"
            );
            let water_pixels = images[1][PIXELS..].iter().filter(|p| p[3] == -1.0).count();
            let hull_pixels = images[1][PIXELS..].iter().filter(|p| p[3] == 1.0).count();
            assert!(water_pixels > PIXELS / 4, "useful water area for {}", case.name);
            assert!(hull_pixels > 250, "measured hull must be visible for {}", case.name);
            let mut reflection = 0.0;
            let mut change = 0.0;
            let mut common = 0;
            for i in 0..PIXELS {
                if images[1][PIXELS + i][3] != -1.0 {
                    continue;
                }
                for channel in 0..3 {
                    reflection += f64::from(images[1][i][channel] - images[0][i][channel]).powi(2);
                }
                if let Some(current) = results.get("current") {
                    if current[PIXELS + i][3] == -1.0 {
                        common += 1;
                        for channel in 0..3 {
                            change += f64::from(images[1][i][channel] - current[i][channel]).powi(2);
                        }
                    }
                }
            }
            let rms = (reflection / (3 * water_pixels) as f64).sqrt();
            let change = (change / (3 * common).max(1) as f64).sqrt();
            assert!(rms > 0.001, "actual reflected scene must reach water RGB for {}", case.name);
            if matches!(case.name, "no_broad" | "no_short" | "no_fine" | "no_eep") {
                assert!(change > 0.000001, "{} ablation must change actual water RGB", case.name);
            }
            eprintln!(
                "scale pose={pose} case={} water={water_pixels} hull={hull_pixels} reflected_rms={rms:.8} change={change:.8}",
                case.name
            );
            report.push_str(&format!(
                "{pose}\t{}\t{water_pixels}\t{hull_pixels}\t{rms:.9}\t{change:.9}\n",
                case.name
            ));
            if let Some(path) = &output {
                write_ppm(&path.join(format!("pose{pose}_{}.ppm", case.name)), &images[1][..PIXELS]);
            }
            results.insert(case.name, images.remove(1));
        }
        let current = &results["current"];
        for label in ["reference", "no_short", "no_fine", "no_eep", "blur_min", "blur_max"] {
            if let Some(other) = results.get(label) {
                assert_eq!(
                    &current[PIXELS..],
                    &other[PIXELS..],
                    "{label} must not move water or opaque references"
                );
            }
        }
        if let (Some(a), Some(b)) = (results.get("legacy_current"), results.get("legacy_reference")) {
            assert_eq!(
                a, b,
                "material change must leave disabled enhanced-water RGB and geometry identical"
            );
        }
        if let (Some(lo), Some(hi)) = (results.get("blur_min"), results.get("blur_max")) {
            let mut change = 0.0;
            for i in 0..PIXELS {
                if current[PIXELS + i][3] == -1.0 {
                    for channel in 0..3 {
                        change += f64::from(lo[i][channel] - hi[i][channel]).powi(2);
                    }
                }
            }
            assert!(change > 0.001, "the full-range EEP blur setting must reach actual material RGB");
        }
    }
    if let Some(path) = &output {
        std::fs::write(path.join("metrics.tsv"), report).expect("scale fixture metrics");
        std::fs::write(
            path.join("native_slope_rms.tsv"),
            format!(
                "broad_with_height_gain\tshort_with_optical_gain\tfine\n{:.9}\t{:.9}\t{:.9}\n",
                native_slopes[0], native_slopes[1], native_slopes[2],
            ),
        )
        .expect("native slope metrics");
    }
}

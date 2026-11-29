//! One camera and reverse-depth buffer for both sides of a 1:32 bank. The
//! second water attachment records which pixels were actually won by water
//! geometry, independently of brightness, foam, or terrain coloration.
use super::super::*;
#[path = "dock_contact_replay.rs"]
mod dock_contact_replay;

const WIDTH: u32 = 192;
const HEIGHT: u32 = 112;
const FRAMES: usize = 24;
const DIAGONAL_REFERENCE: [usize; 2] = [3, 15];
const PASSES: [(&str, &str); 5] = [
    ("bank_terrain_vs", "fs_terrain"),
    ("bank_reflection_vs", "bank_post_fs"),
    ("bank_water_vs", "bank_water_fs"),
    ("bank_transect_vs", "bank_transect_fs"),
    ("bank_water_vs", "fs_water_mask"),
];
const VERTICES: u32 = 48 * 48 * 6;
const CORNER_ROCK: [[f32; 3]; 6] = [
    [-2.75, -0.75, 0.62],
    [-2.0, -1.65, 0.55],
    [0.9, -1.45, 0.61],
    [1.1, 1.0, 0.76],
    [-1.45, 1.62, 0.79],
    [-2.55, 0.65, 0.68],
];
const FIXTURE: &str = r#"
fn bank_xy(i:u32,flip:bool)->vec2f {
    let corners=array<vec2f,6>(vec2f(0,0),vec2f(1,0),vec2f(1,1),vec2f(0,0),vec2f(1,1),vec2f(0,1));
    let cell=i/6u;
    let v=corners[i%6u];
    return vec2f(232,232)+vec2f(f32(cell%48u),f32(cell/48u))+select(v,vec2f(1.-v.x,v.y),flip);
}
// An upright painted post provides a fixed above-water position and reflection.
fn bank_post(i:u32)->vec3f {
    let corners=array<vec2f,6>(vec2f(0,0),vec2f(1,0),vec2f(1,1),vec2f(0,0),vec2f(1,1),vec2f(0,1));
    let uv=corners[i%6u];
    let ends=array<vec2f,4>(vec2f(-0.18,-0.18),vec2f(.18,-.18),vec2f(.18,.18),vec2f(-.18,.18));
    let face=i/6u;
    return vec3f(vec2f(254.5,254)+mix(ends[face],ends[(face+1u)%4u],uv.x),19.7+2.*uv.y);
}
fn bank_out(p:vec3f,n:vec3f,material:f32)->TerrainOut {
    return TerrainOut(frame.view_proj*vec4f(p,1),p,n,p.xy,material,0u);
}
@vertex fn bank_terrain_vs(@builtin(vertex_index)i:u32,@builtin(instance_index)diagonal:u32)->TerrainOut {
    if(i>=13824u){
        let p=bank_post(i-13824u);var o=bank_out(p,vec3f(0,-1,0),select(1.,3.,fract(p.z*2.)<.55));o.record=1u;return o;
    }
    let xy=bank_xy(i,diagonal!=0u);let p=vec3f(xy,20.+(xy.x-256.)*BANK_GRADE);
    return bank_out(p,normalize(vec3f(-BANK_GRADE,0,1)),0.);
}
@vertex fn bank_reflection_vs(@builtin(vertex_index)i:u32)->TerrainOut {
    let p=bank_post(i);var o=bank_out(p,vec3f(0,-1,0),0.);
    o.clip=frame.view_proj*vec4f(p.xy,40.-p.z,1);return o;
}
@fragment fn bank_post_fs(o:TerrainOut)->@location(0) vec4f {
    if(o.world_pos.z<20.){discard;}
    return vec4f(select(vec3f(.09,.06,.03),vec3f(.68,.54,.34),fract(o.world_pos.z*2.)<.55),1);
}
@vertex fn bank_water_vs(@builtin(vertex_index)i:u32)->WaterOut {
    var v:VsIn;v.pos=vec3f(bank_xy(i,false),20.);return water_vertex(v);
}
// Project exactly one row of the same water grid onto a diagnostic strip.
// Its interpolation and depth relative to the real ramp are independent of
// oblique camera occlusion or disconnected patches joining outside the camera.
@vertex fn bank_transect_vs(@builtin(vertex_index)i:u32)->WaterOut {
    let uvs=array<vec2f,6>(vec2f(0,0),vec2f(1,0),vec2f(1,1),vec2f(0,0),vec2f(1,1),vec2f(0,1));
    let uv=uvs[i%6u];let coord=f32(i/6u)+uv.x;
    var v:VsIn;v.pos=vec3f(248.+coord,252.,20.);
    var w=water_vertex(v);w.clip=vec4f(coord/8.-1.,2.*uv.y-1.,.5,1.);return w;
}
@fragment fn bank_transect_fs(w:WaterOut)->@location(0) vec4f {
    let inland=w.world_pos.x-256.;return vec4f(inland,w.world_pos.z-20.-inland*BANK_GRADE,0.,1.);
}
struct BankPixel {@location(0) color:vec4f, @location(1) surface:vec4f};
@fragment fn bank_water_fs(i:WaterOut)->BankPixel {
    return BankPixel(water_pixel(i),vec4f(i.world_pos-vec3f(256.,252.,20.),1.));
}
"#;

// The ignored optics replay captures the production water and opaque terrain before
// and after composition. Each case may be compared to an earlier source tree.
#[derive(Clone, Copy)]
struct ContactReplay {
    grade: f32,
    survey: bool,
    foam: bool,
}

fn replay_shader(directory: &std::path::Path, features: wgpu::Features) -> String {
    ["common", "water_spectrum", "ocean_distant", "shoreward_wave", "object", "env"]
        .map(|name| {
            let source = std::fs::read_to_string(directory.join(format!("{name}.wgsl"))).expect("water shader source");
            if name == "object" { crate::specialize_object_shader(source.into(), features) } else { source }
        })
        .join("\n")
}

/// Replay uniforms may come from a previous shader ABI. The named members
/// have the same meaning even when Aurora inserts a new member before them.
fn frame_ranges(module: &naga::Module) -> (usize, BTreeMap<&str, std::ops::Range<usize>>) {
    let ty = module.types.iter().find(|(_, ty)| ty.name.as_deref() == Some("Frame")).unwrap().1;
    let naga::TypeInner::Struct { members, span } = &ty.inner else { panic!("expected frame struct") };
    let ranges = members.iter().enumerate().map(|(i, member)| {
        let end = members.get(i + 1).map_or(*span, |next| next.offset);
        (member.name.as_deref().unwrap(), member.offset as usize..end as usize)
    }).collect();
    (*span as usize, ranges)
}

fn writes(queue: &wgpu::Queue, resources: &BTreeMap<(u32, u32), Resource>, key: (u32, u32), bytes: &[u8]) {
    let Resource::Buffer(buffer) = &resources[&key] else {
        panic!("fixture binding {key:?} must be a buffer")
    };
    queue.write_buffer(buffer, 0, bytes);
}

fn write_replay_layout(dir: &std::path::Path, width: u32, height: u32, grade: f32) {
    std::fs::write(dir.join("layout.txt"), format!("{width} {height} {grade}\nlinear RGBA32F: composited water, water ownership XYZ relative to (256,252,20), opaque receiver\n")).unwrap();
}

fn save_frame(dir: &std::path::Path, step: usize, width: u32, height: u32, pixels: &[[f32; 4]]) {
    let mut bytes = format!("P6\n{width} {height}\n255\n").into_bytes();
    for p in pixels {
        for &v in &p[..3] {
            bytes.push((v.clamp(0., 1.).powf(1. / 2.2) * 255.).round() as u8);
        }
    }
    std::fs::write(dir.join(format!("shore-{step:02}.ppm")), bytes).unwrap();
}

/// Store the signed linear RGB difference between the final water pixel and the
/// opaque colour already rendered at that exact pixel on the open sloping bank.
fn save_calm_bank_edge(dir: &std::path::Path, step: usize, width: usize, pixels: &[[f32; 4]]) {
    let n = pixels.len() / 3;
    let colors = &pixels[..n];
    let owned = &pixels[n..2 * n];
    let bed = &pixels[2 * n..];
    let mut deltas = Vec::<[f32; 3]>::new();
    for index in width..n - width {
        let [x, y, _, water] = owned[index];
        if water < 0.5 || x.abs() >= 3. || !(2.0..4.8).contains(&y.abs())
            || index % width == 0 || index % width == width - 1 {
            continue;
        }
        let is_edge = [index - 1, index + 1, index - width, index + width]
            .into_iter().any(|j| owned[j][3] < 0.5 && bed[j][..3] != [0.17, 0.27, 0.41]);
        if is_edge {
            deltas.push(std::array::from_fn(|c| colors[index][c] - bed[index][c]));
        }
    }
    std::fs::write(dir.join(format!("edge-{step:03}.rgb32f")), bytemuck::cast_slice(&deltas)).unwrap();
}

// Flood-fill the rasterized interface from open water. An isolated shader
// mark or detached inland water triangle cannot pass as a connected swash.
fn connected_to_sea(owners: &[[f32; 4]]) -> Vec<bool> {
    let mut seen = vec![false; owners.len()];
    let mut open = Vec::new();
    for (index, pixel) in owners.iter().enumerate() {
        if pixel[3] > 0.5 && pixel[0] < -2.0 {
            seen[index] = true;
            open.push(index);
        }
    }
    while let Some(index) = open.pop() {
        let x = index % WIDTH as usize;
        let y = index / WIDTH as usize;
        for (dx, dy) in [(-1isize, 0isize), (1, 0), (0, -1), (0, 1)] {
            let Some(nx) = x.checked_add_signed(dx).filter(|&xx| xx < WIDTH as usize) else {
                continue;
            };
            let Some(ny) = y.checked_add_signed(dy).filter(|&yy| yy < HEIGHT as usize) else {
                continue;
            };
            let j = ny * WIDTH as usize + nx;
            if !seen[j] && owners[j][3] > 0.5 {
                seen[j] = true;
                open.push(j);
            }
        }
    }
    seen
}
#[test]
fn shore_composite_water_crosses_the_beach_without_a_separate_terrain_film() {
    render_bank(None);
}

#[test]
#[ignore = "optional paired optics replay; writes linear GPU buffers to the requested directory"]
fn shore_contact_receiver_color_replay() {
    if std::env::var_os("AURORA_SHORE_TEST_FRAMES").is_none() {
        return;
    }
    let grade: f32 = std::env::var("AURORA_SHORE_REPLAY_GRADE")
        .unwrap_or_else(|_| "0.125".into())
        .parse()
        .unwrap();
    assert!((0.0..=8.0).contains(&grade));
    let survey = std::env::var("AURORA_SHORE_REPLAY_SURVEY").as_deref() != Ok("0");
    let foam = std::env::var("AURORA_SHORE_REPLAY_FOAM").as_deref() == Ok("1");
    render_bank(Some(ContactReplay { grade, survey, foam }));
}

// Two real array layers keep the uniform texture slot and page indirection of live
// EEP normals. Downsample the encoded normals so unresolved slope energy is lost
// from the mean exactly as it is in an imported normal texture.
fn seam_texture_page(device: &wgpu::Device, queue: &wgpu::Queue, sand: &[[f32; 4]]) -> wgpu::TextureView {
    let extent = wgpu::Extent3d { width: 128, height: 128, depth_or_array_layers: 2 };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("seam replay two-layer EEP page"), size: extent, mip_level_count: 8,
        sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, view_formats: &[],
    });
    for layer in 0..2 {
        let mut pixels = if layer == 0 { sand.to_vec() } else {
            (0..128*128).map(|i| {
                let x = (i%128) as f32 * std::f32::consts::TAU/128.0;
                let y = (i/128) as f32 * std::f32::consts::TAU/128.0;
                let nx = 0.43*(3.*x+5.*y).sin()+0.35*(11.*x-20.*y).cos()+0.2*(39.*x+29.*y).sin();
                let ny = 0.33*(6.*x-2.*y).sin()+0.42*(21.*x+13.*y).cos()+0.21*(31.*x-40.*y).sin();
                let n = (Vec3::new(nx, ny, 1.).normalize() + Vec3::ONE)*0.5;
                [n.x,n.y,n.z,1.]
            }).collect()
        };
        for mip in 0..8 {
            let size = 128 >> mip;
            queue.write_texture(wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: mip,
                origin: wgpu::Origin3d { x: 0, y: 0, z: layer }, aspect: wgpu::TextureAspect::All },
                bytemuck::cast_slice(&pixels), wgpu::TexelCopyBufferLayout { offset: 0,
                    bytes_per_row: Some(16*size), rows_per_image: Some(size) },
                wgpu::Extent3d { width: size, height: size, depth_or_array_layers: 1 });
            let small = size as usize / 2;
            pixels = (0..small*small).map(|i| {
                let j=(i/small)*2*size as usize + (i%small)*2;
                std::array::from_fn(|c| (pixels[j][c] + pixels[j+1][c] + pixels[j+size as usize][c]
                    + pixels[j+size as usize+1][c])*0.25)
            }).collect();
        }
    }
    texture.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() })
}

fn render_bank(replay: Option<ContactReplay>) {
    let corner = replay.is_some() && std::env::var("AURORA_SHORE_CORNER").as_deref() == Ok("1");
    // Offline-only mesh diagnosis. All versions use the identical chart, reflector,
    // native FFT, material, camera, temporal phase, and interface prepass.
    let seam_step = replay.and_then(|_| std::env::var("AURORA_WATER_SEAM_GRID").ok())
        .map(|step| step.parse::<f32>().expect("water seam grid spacing in metres"));
    let dock = replay.and_then(|_| dock_contact_replay::Dock::read());
    let particles = dock.is_some() && std::env::var("AURORA_DOCK_PARTICLES").as_deref() == Ok("1");
    let rigid_speed = std::env::var("AURORA_DOCK_ENTRY_SPEED").ok().map(|v| v.parse::<f32>().expect("rigid entry speed"));
    let seam = seam_step.is_some();
    assert!(dock.is_none() || seam);
    let step = seam_step.unwrap_or(1.0);
    if seam { assert!([0.5, 1.0, 2.0, 4.0].contains(&step)); }
    let seam_side = (48.0 / step) as u32;
    let deep = seam && std::env::var("AURORA_WATER_SEAM_DEEP").as_deref() == Ok("1");
    let islands = seam && std::env::var("AURORA_WATER_SEAM_TWO_BANKS").as_deref() == Ok("1");
    let rock_kind = std::env::var("AURORA_SHORE_REPLAY_ROCK").unwrap_or_default();
    let rock = seam && matches!(rock_kind.as_str(), "isolated" | "inlet");
    let inlet = rock && rock_kind == "inlet";
    // A closed mesh with enough relief to turn the shoreward train. The
    // alternative inlet adds two real heightfield banks to this same rock.
    let rock_points = [[-9.,-3.,1.7], [-3.,-6.,1.5], [5.,-4.,2.1], [10.,-1.,1.8],
        [11.,2.,1.45], [4.,5.,2.2], [-7.,5.,2.4], [-10.,2.,1.55]]
        .map(|[x, y, z]| [256.+x, 256.+y, 20.+z]);
    let (width, height) = if seam || corner {
        (384, 240)
    } else if replay.is_some() {
        (320u32, 192u32)
    } else {
        (WIDTH, HEIGHT)
    };
    // The corner scene shares its fixed 1:16 bank with the native offline camera.
    let grade = if corner { 1.0 / 16.0 } else { replay.map_or(1.0 / 32.0, |r| r.grade) };
    let _guard = crate::test_gpu::lock();
    let adapter = pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: wgpu::Features::FLOAT32_FILTERABLE | if particles { wgpu::Features::FLOAT32_BLENDABLE } else { wgpu::Features::empty() },
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .unwrap();
    // Replay baseline and candidate through the identical device, scene and raster pipeline.
    let production = if let (Some(_), Some(dir)) = (replay, std::env::var_os("AURORA_SHORE_REPLAY_SHADERS")) {
        replay_shader(std::path::Path::new(&dir), device.features())
    } else {
        format!(
            "{}\n{}\n{}",
            crate::COMMON_SHADER,
            crate::object_shader_source(device.features()),
            include_str!("shaders/env.wgsl")
        )
    };
    let fixture = if seam {
        let flip = std::env::var("AURORA_WATER_SEAM_FLIP").as_deref() == Ok("1");
        let source = if dock.is_some() { include_str!("dock_contact_replay.wgsl").replace("BODY_SPEED", &format!("{:.4}", rigid_speed.unwrap_or(0.))) } else if rock {
            let points = rock_points.map(|[x, y, z]| format!("vec3f({x:.4},{y:.4},{z:.4})")).join(",");
            include_str!("shore_rock_replay.wgsl").replace("ROCK_POINTS", &points).replace("INLET", &inlet.to_string())
        } else { include_str!("shore_seam_replay.wgsl").to_owned() };
        source
            .replace("GRID_SIDE", &seam_side.to_string())
            .replace("GRID_SPACING", &format!("{step:.2}"))
            .replace("FLIP_DIAGONAL", &flip.to_string())
            .replace("DEEP_WATER", &deep.to_string())
            .replace("TWO_BANKS", &islands.to_string())
    } else if corner {
        let points = CORNER_ROCK.map(|[x, y, z]| format!("vec3f({x:.4},{y:.4},{z:.4})")).join(",");
        include_str!("shore_corner_replay.wgsl").replace("ROCK_POINTS", &points)
    } else {
        FIXTURE.replace("BANK_GRADE", &format!("{grade:.8}"))
    };
    let source = format!("{production}\n{fixture}")
        .replace("enable wgpu_binding_array;", "")
        .replace("binding_array<texture_2d_array<f32>>", "texture_2d_array<f32>")
        .replace("tex_pages[loc >> 16u]", "tex_pages")
        .replace("tex_pages[ramp_loc >> 16u]", "tex_pages")
        .replace("tex_pages[texture_page_index(loc)]", "tex_pages")
        .replace("tex_pages[texture_page_index(ramp_loc)]", "tex_pages");
    let module = naga::front::wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
        .validate(&module)
        .unwrap();
    let common = include_str!("shaders/common.wgsl");
    let fields_end = common.find("struct Frame {").unwrap();
    let frame_end = fields_end + common[fields_end..].find("};").unwrap() + 2;
    let current = naga::front::wgsl::parse_str(&common[..frame_end]).expect("current frame ABI");
    let (current_span, current_ranges) = frame_ranges(&current);
    let (replay_span, replay_ranges) = frame_ranges(&module);
    assert_eq!(current_span, std::mem::size_of::<FrameU>());
    let frame_copies: Vec<_> = replay_ranges.iter().filter_map(|(name, dst)| {
        let src = current_ranges.get(name)?;
        assert_eq!(src.len(), dst.len(), "frame member {name} changed size");
        Some((src.clone(), dst.clone()))
    }).collect();
    let mut replay_uniform = vec![0u8; replay_span];
    let binding = |name: &str| {
        let (_, var) = module.global_variables.iter().find(|(_, var)| var.name.as_deref() == Some(name)).unwrap();
        let location = var.binding.as_ref().expect("bound resource");
        (location.group, location.binding)
    };
    let mut pass_names = PASSES;
    if seam { pass_names[0].1 = "seam_opaque_fs"; }
    let mut entries = if replay.is_some() { &pass_names[..] } else { &pass_names[..4] }.to_vec();
    if particles {
        entries.extend([("vs_water_particle", "fs_water_particle_under"), ("vs_water_particle", "fs_water_particle")]);
    }
    let mut resources = fixture_resources(&device, &queue, &module, &info, &entries);
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("joined shore and water"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let pipelines: Vec<_> = entries
        .iter()
        .enumerate()
        .map(|(i, &(vs, fs))| {
            let targets = vec![
                Some(wgpu::ColorTargetState {
                    format: if seam && i == 1 { wgpu::TextureFormat::Rgba16Float } else { wgpu::TextureFormat::Rgba32Float },
                    // Scene alpha is the glow channel in Aurora. Particles
                    // absorb existing glow and premultiply their RGB contribution.
                    blend: (i >= 5).then_some(wgpu::BlendState {
                        color: wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING.color,
                        alpha: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                            operation: wgpu::BlendOperation::Add,
                        },
                    }),
                    write_mask: wgpu::ColorWrites::ALL
                });
                if i == 2 { 2 } else { 1 }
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
                depth_stencil: (i != 3).then_some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(i < 5),
                    depth_compare: Some(wgpu::CompareFunction::Greater),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs),
                    compilation_options: wgpu::PipelineCompilationOptions {
                        constants: if replay.is_some() && (i == 0 || i == 2) {
                            &[("MATCHED_WATER_INTERFACE", 1.0)]
                        } else {
                            &[]
                        },
                        ..Default::default()
                    },
                    targets: &targets,
                }),
                multiview_mask: None,
                cache: None,
            })
        })
        .collect();
    let groups = |i: usize, resources: &BTreeMap<(u32, u32), Resource>| {
        let bindings: Vec<_> = module
            .global_variables
            .iter()
            .filter(|(h, _)| resource_used(&module, &info, *h, entries[i]))
            .filter_map(|(_, g)| g.binding.as_ref())
            .collect();
        (0..=bindings.iter().map(|b| b.group).max().unwrap_or(0))
            .map(|group| {
                let entries: Vec<_> = bindings
                    .iter()
                    .filter(|b| b.group == group)
                    .map(|b| wgpu::BindGroupEntry {
                        binding: b.binding,
                        resource: resources[&(group, b.binding)].binding(),
                    })
                    .collect();
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("shore fixture"),
                    layout: &pipelines[i].get_bind_group_layout(group),
                    entries: &entries,
                })
            })
            .collect::<Vec<_>>()
    };
    let make = |format| texture(&device, width, height, 1, format, wgpu::TextureViewDimension::D2);
    let (scene, scene_view) = make(wgpu::TextureFormat::Rgba32Float);
    let (depth, depth_view) = make(wgpu::TextureFormat::Depth32Float);
    let (_reflection, single_reflection) = make(wgpu::TextureFormat::Rgba32Float);
    let mip_chain = seam.then(|| {
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default()
        });
        crate::water_reflection_mips::ReflectionMips::new(&device, width, height, &sampler)
    });
    let reflection_view = mip_chain.as_ref().map_or(single_reflection, |(base, _)| base.clone());
    let (_mirror_depth, mirror_depth_view) = make(wgpu::TextureFormat::Depth32Float);
    let map_width = if corner { 128 } else { width };
    let map_height = if corner { 128 } else { 1 };
    let (strip, strip_view) = texture(
        &device,
        map_width,
        map_height,
        1,
        wgpu::TextureFormat::Rgba32Float,
        wgpu::TextureViewDimension::D2,
    );
    let (image, image_view) = make(wgpu::TextureFormat::Rgba32Float);
    let (surface, surface_view) = make(wgpu::TextureFormat::Rgba32Float);
    let (z, z_view) = make(wgpu::TextureFormat::Depth32Float);
    let center = if corner {
        glam::Vec2::new(128., 180.)
    } else {
        glam::Vec2::new(256., 252.)
    };
    let bed_origin = if rock { glam::Vec2::new(208., 184.) } else if islands { glam::Vec2::new(176.,208.) } else if seam { glam::Vec2::splat(64.) } else if corner {
        center - glam::Vec2::splat(64.)
    } else {
        glam::Vec2::splat(192.)
    };
    let bank_distance = |x: f32, y: f32| {
        ((x-185.).hypot(y-248.)-29.).min((x-289.).hypot(y-260.)-16.)
    };
    let height_at = |x: f32, y: f32| {
        let h = if dock.is_some() { 17.5 } else if inlet { (20.+(x-298.)*0.18).max(20.+(212.-y)*0.18) } else if rock { 15.0 } else if deep { 8.0 } else if islands { 20.0 - bank_distance(x,y)/16.0 } else if seam {
            let axis = 128.0 + 1.7 * ((y - 128.0) * 0.13).sin();
            20.0 + 0.12 * ((x - axis).abs() - 13.3)
        } else { 20. + (x - center.x) * grade };
        [h, 20.]
    };
    let side = crate::shoreward::SIDE;
    let heights: Vec<_> = (0..side * side).map(|i| height_at(((i % side) as f32 + 0.5) * 4., ((i / side) as f32 + 0.5) * 4.)).collect();
    let mut rock_edges = Vec::new();
    if rock {
        let point = |i: usize| glam::Vec2::new(rock_points[i][0], rock_points[i][1]);
        rock_edges.extend((0..rock_points.len()).map(|i| crate::shoreward::Crossing {
            a: point((i + 1) % rock_points.len()), b: point(i), level: 20., source: 1,
        }));
    }
    let mut chart = crate::shoreward::chart(glam::Vec2::ZERO, &heights, &vec![true; heights.len()], &rock_edges);
    if rock {
        assert!(chart.active, "isolated mesh was not accepted by the automatic survey");
        chart.set_rock_fronts(&rock_edges);
    }
    let stress_chart = islands && std::env::var("AURORA_WATER_SEAM_STRESS").as_deref() == Ok("1");
    if stress_chart {
        // Independent circular banks provide an exact reference near the
        // equidistant channel. Match the production distance encoding and
        // full measured confidence used by test-shore-grid-seams.py.
        for (i, cell) in chart.cells.iter_mut().enumerate() {
            let x=(i%side) as f32*4.+2.; let y=(i/side) as f32*4.+2.;
            let distance=bank_distance(x,y);
            let packed=((64.-distance).clamp(0.,127.99)*128.).round() as u32;
            *cell=[height_at(x,y)[0],20.,0.,((packed<<8) | 255) as f32];
        }
    }
    let surveyed_corner = corner && production.contains("fn shore_corner_sample(");
    if surveyed_corner {
        let point = |i: usize| center + glam::Vec2::new(CORNER_ROCK[i][0], CORNER_ROCK[i][1]);
        // Raster winding is CCW. The survey stores outward water on the left.
        let closed = (0..CORNER_ROCK.len())
            .map(|i| crate::shoreward::Crossing {
                a: point((i + 1) % CORNER_ROCK.len()),
                b: point(i),
                level: 20.,
                source: 0,
            })
            .collect::<Vec<_>>();
        chart.set_rock_fronts(&closed);
        assert!(chart.corner.tile_count() > 0, "corner survey absent");
    }
    let atlas_height = if surveyed_corner || rock {
        crate::shoreward::CORNER_ATLAS_HEIGHT
    } else {
        side as u32 + 65
    };
    if replay.is_none() {
        assert!(chart.active);
    }
    let (atlas, atlas_view) = texture(
        &device,
        side as u32,
        atlas_height,
        1,
        wgpu::TextureFormat::Rgba32Float,
        wgpu::TextureViewDimension::D2,
    );
    let ground: Vec<_> = (0..64 * 64)
        .map(|i| height_at(bed_origin.x + ((i % 64) as f32 + 0.5) * 2., bed_origin.y + ((i / 64) as f32 + 0.5) * 2.))
        .collect();
    let controls = crate::water_effects::ocean_ground_upload(&ground);
    let mut texels = vec![[0.; 4]; side * atlas_height as usize];
    for y in 0..64 {
        texels[y * side..y * side + 64].copy_from_slice(&controls[y * 64..y * 64 + 64]);
    }
    texels[64 * side] = [0., 0., 512., 1.];
    if replay.is_none_or(|r| r.survey) {
        let start = 65 * side;
        texels[start..start + chart.cells.len()].copy_from_slice(&chart.cells);
        if surveyed_corner || rock {
            let offset = (65 + side) * side;
            let data = chart.corner.atlas_rows();
            texels[offset..offset + data.len()].copy_from_slice(data);
        }
    }
    if corner || rock {
        let dir = std::path::PathBuf::from(std::env::var_os("AURORA_SHORE_TEST_FRAMES").unwrap());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("chart.rgba32f"), bytemuck::cast_slice(&texels)).unwrap();
    }
    upload(&queue, &atlas, &texels);
    resources.insert((0, 18), Resource::View(atlas_view));
    let mut dock_gpu = dock.as_ref().map(|_| crate::water_effects::WaterGpu::new(&device, 256));
    if let Some(gpu) = &dock_gpu {
        resources.insert((0, 15), Resource::View(gpu.view.clone()));
        resources.insert((0, 16), Resource::Buffer(gpu.events.clone()));
        resources.insert((0, 17), Resource::Buffer(gpu.uniform.clone()));
        resources.insert((0, 18), Resource::View(gpu.ground_view.clone()));
    }
    let dock_ground = crate::WaterGround {
        region: 1, origin: bed_origin.to_array(), extent: 128.,
        heights: ground.clone().into(), ..Default::default()
    };
    let mut ocean = crate::ocean::OceanGpu::new(&device);
    if seam { ocean.spectral.enabled = true; }
    resources.insert(binding("ocean_field"), Resource::Buffer(ocean.buffer.clone()));
    resources.insert(binding("ocean_spectral"), Resource::View(ocean.spectral.view.clone()));
    resources.insert(binding("ocean_spectral_sampler"), Resource::Sampler(ocean.spectral.sampler.clone()));
    // A low-contrast repeating sand texture gives a stationary reference
    // visible through the thin water even when all foam and wetness are off.
    let (sand_texture, sand_view) = texture(
        &device,
        128,
        128,
        1,
        wgpu::TextureFormat::Rgba32Float,
        wgpu::TextureViewDimension::D2Array,
    );
    let close = replay.is_some() && std::env::var("AURORA_SHORE_REPLAY_CLOSE").as_deref() == Ok("1");
    let sand = (0..128 * 128)
        .map(|i| {
            let x = (i % 128) as f32 * std::f32::consts::TAU / 128.;
            let y = (i / 128) as f32 * std::f32::consts::TAU / 128.;
            let grain = 1.
                + 0.032 * (x * 3. + y * 4. + 0.7 * (2. * y).sin()).sin()
                + 0.028 * (12. * x + 7. * y + (3. * x - y).cos()).sin()
                + 0.018 * (27. * x - 35. * y).cos();
            if close {
                // An ochre, layered bed gives the close view warm dry grains and
                // a water-colour contrast like the reported bank. Both revisions
                // use this same procedural terrain material and lighting.
                let vein = (7.0 * x + 3.0 * y + 0.8 * (2.0 * y).sin()).sin();
                let shale = 0.88 + 0.14 * vein + 0.08 * (3.0 * x - y).cos();
                [0.76 * grain * shale, 0.47 * grain * shale, 0.28 * grain * shale, 1.]
            } else {
                [0.69 * grain, 0.60 * grain, 0.46 * grain, 1.]
            }
        })
        .collect::<Vec<_>>();
    let eep = seam && std::env::var("AURORA_WATER_SEAM_EEP").as_deref() == Ok("1");
    upload(&queue, &sand_texture, &sand);
    let sand_view = if eep {
        writes(&queue, &resources, (2, 2), bytemuck::cast_slice(&[0u32, 1]));
        seam_texture_page(&device, &queue, &sand)
    } else { sand_view };
    resources.insert((2, 0), Resource::View(sand_view));
    resources.insert(
        (2, 1),
        Resource::Sampler(device.create_sampler(&wgpu::SamplerDescriptor {
            mipmap_filter: if eep { wgpu::MipmapFilterMode::Linear } else { wgpu::MipmapFilterMode::Nearest },
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        })),
    );
    // Use the captured water plane and its exclusion mask for both the opaque
    // and surface shaders. The opaque depth used by refraction is separate.
    let (_mask, mask_view) = make(wgpu::TextureFormat::Rgba32Float);
    let (_interface, interface_view) = make(wgpu::TextureFormat::Depth32Float);
    let mask_groups = replay.map(|_| groups(4, &resources));
    if replay.is_some() {
        resources.insert((0, 20), Resource::View(interface_view.clone()));
        resources.insert((0, 23), Resource::View(mask_view.clone()));
        resources.insert(binding("water_refl_depth"), Resource::View(mirror_depth_view.clone()));
    }
    let land_groups = groups(0, &resources);
    let mirror_groups = groups(1, &resources);
    resources.insert((0, 5), Resource::View(mip_chain.as_ref().map_or_else(|| reflection_view.clone(), |(_, m)| m.sampled.clone())));
    resources.insert((0, 7), Resource::View(scene_view.clone()));
    resources.insert((0, 8), Resource::View(depth_view.clone()));
    let water_groups = groups(2, &resources);
    let transect_groups = groups(3, &resources);
    let particle_passes = particles.then(|| {
        let above = groups(6, &resources);
        // A writable attachment cannot also be sampled by the sheet optics.
        // Save opaque color/depth for the submerged shader before adding bubbles.
        let (opaque, opaque_view) = make(wgpu::TextureFormat::Rgba32Float);
        let (opaque_depth, opaque_depth_view) = make(wgpu::TextureFormat::Depth32Float);
        let color = resources.insert((0, 7), Resource::View(opaque_view)).unwrap();
        let depth = resources.insert((0, 8), Resource::View(opaque_depth_view)).unwrap();
        let below = groups(5, &resources);
        resources.insert((0, 7), color);
        resources.insert((0, 8), depth);
        (above, below, opaque, opaque_depth)
    });
    let mut record = [0_u32; 36];
    let model = Mat4::IDENTITY.to_cols_array();
    record[..16].copy_from_slice(bytemuck::cast_slice(&model));
    record[24] = 6f32.to_bits();
    record[32] = 1;
    writes(&queue, &resources, (1, 0), bytemuck::cast_slice(&record[..32]));
    if let Resource::Buffer(b) = &resources[&(1, 0)] {
        queue.write_buffer(b, 128, bytemuck::cast_slice(&record[32..]));
    }
    let (eye, target) = if dock.is_some() && rigid_speed.is_some() {
        (Vec3::new(125.6,166.8,22.4),Vec3::new(121.5,172.46,20.08))
    } else if dock.is_some() {
        (Vec3::new(118.45,169.9,21.21),Vec3::new(117.05,172.7,19.99))
    } else if rock {
        (Vec3::new(290., 227., 27.), Vec3::new(273., 248., 20.))
    } else if islands {
        (Vec3::new(235.5, 264.0, 21.5), Vec3::new(240.0, 271.6787, 20.0))
    } else if seam {
        (Vec3::new(133.0, 116.0, 22.2), Vec3::new(127.0, 135.0, 20.0))
    } else if corner {
        let c = center.extend(20.);
        (c + Vec3::new(-5.8, -8.8, 5.2), c + Vec3::new(-0.7, 0.35, 0.))
    } else if close {
        (Vec3::new(256.8, 249.3, 20.95), Vec3::new(255.7, 251.8, 20.0))
    } else {
        (Vec3::new(250.5, 244.5, 21.65), Vec3::new(256., 252., 20.))
    };
    let view = glam::camera::rh::view::look_at_mat4(eye, target, Vec3::Z);
    let proj = glam::camera::rh::proj::directx::perspective_infinite_reverse(
        if corner { 44f32 } else { 55f32 }.to_radians(),
        width as f32 / height as f32,
        0.1,
    );
    let vp = proj * view;
    let mut scene_frame = frame(vp, eye);
    scene_frame.screen = [width as f32, height as f32, 1. / width as f32, 1. / height as f32];
    scene_frame.motion_vp = vp.to_cols_array_2d();
    if replay.is_some() {
        scene_frame.water_air[1..3].copy_from_slice(&[19.65, 20.35]); // conservative displaced altitude band
    }
    if replay.is_some() && std::env::var("AURORA_SHORE_REPLAY_HAZE").as_deref() == Ok("1") {
        // Probe-ambiance sky with nonzero air haze for the just-uncovered receiver.
        scene_frame.sky_ll[0] = 0.0;
        scene_frame.fog = [0.22, 0.28, 0.42, 0.025];
    }
    if seam {
        let mirror = vp * crate::renderer::reflection_matrix(Vec3::Z, -20.0);
        scene_frame.water_refl_vp = mirror.to_cols_array_2d();
        scene_frame.water_refl_inv_vp = mirror.inverse().to_cols_array_2d();
        scene_frame.motion_vp = (vp * Mat4::from_translation(eye)).to_cols_array_2d();
        scene_frame.cam_right = view.inverse().x_axis.to_array();
        scene_frame.cam_up = view.inverse().y_axis.truncate().extend(20.0).to_array();
    }
    scene_frame.tex_slots[3] = u32::from(eep);
    scene_frame.misc = [0., 0., 1., 0.];
    let calm = replay.is_some() && std::env::var("AURORA_SHORE_REPLAY_CALM").as_deref() == Ok("1");
    let (macro_amplitude, micro_amplitude) = if rock || dock.is_some() {
        (2.0, 1.0)
    } else if calm {
        (0.45, 0.60)
    } else if corner || seam {
        (1.0, 0.65)
    } else {
        (2.0, 0.0)
    };
    let settings = crate::WaterEffects {
        experimental_ocean: true,
        shoreward_waves: true,
        macro_amplitude,
        micro_amplitude,
        ..Default::default()
    };
    let movie = replay.is_some() && std::env::var("AURORA_SHORE_REPLAY_MOVIE").as_deref() == Ok("1");
    let phases: Vec<usize> = if dock.is_some() { (0..24).collect() } else if rock { vec![0, 1, 2, 3, 4, 5] } else if seam { vec![0, 5, 10] } else if corner {
        (0..120).collect()
    } else if movie {
        (0..96).collect()
    } else if replay.is_some() {
        (0..12).map(|i| i * 2).collect()
    } else {
        (0..FRAMES).chain(DIAGONAL_REFERENCE).collect()
    };
    let calm_edge = corner && calm;
    let channels = if calm_edge {
        3u64
    } else if movie || corner {
        1u64
    } else if replay.is_some() {
        3u64
    } else {
        2u64
    };
    let tex_bytes = (width * height * 16) as u64;
    let map_bytes = (map_width * map_height * 16) as u64;
    // Save the close calm replay one frame at a time, including the opaque
    // receiver. Queuing twelve complete FFT draws can exhaust a software GPU.
    let stream_raw = seam || (calm && !corner && !movie);
    let streamed = corner || stream_raw;
    let batch = if streamed { 1 } else { phases.len() };
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("shore sequence"),
        size: (tex_bytes * channels + map_bytes) * batch as u64,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let output = std::env::var_os("AURORA_SHORE_TEST_FRAMES").map(std::path::PathBuf::from);
    if let Some(path) = &output {
        std::fs::create_dir_all(path).unwrap();
    }
    for (step, &phase) in phases.iter().enumerate() {
        let slot = if streamed { 0 } else { step };
        let t = if let Some(d) = &dock { d.time(phase) } else if rock { 2. + 1.23*phase as f32 } else if islands { 24.7 + phase as f32 * 0.06 } else if movie || corner {
            phase as f32 / 12.0
        } else {
            phase as f32 * 0.30
        };
        scene_frame.camera_pos[3] = t;
        if rock || dock.is_some() {
            scene_frame.water_waves = crate::WaterParams::default().normal_scroll(t);
        }
        let current_bytes = bytemuck::bytes_of(&scene_frame);
        for (src, dst) in &frame_copies {
            replay_uniform[dst.clone()].copy_from_slice(&current_bytes[src.clone()]);
        }
        writes(&queue, &resources, (0, 0), &replay_uniform);
        let mut fx = [0u32; 44];
        for (i, v) in [bed_origin.x, bed_origin.y, 128., 1.].into_iter().enumerate() {
            fx[i] = v.to_bits();
        }
        fx[14] = 1 | 256 | 512 | 2048 | 16384;
        if let Some(r) = replay {
            fx[14] |= 1024; // wet-ground material lives in the opaque pass
            if r.foam {
                fx[14] |= 2;
            }
            if std::env::var("AURORA_SHORE_REPLAY_AIR").as_deref() == Ok("1") {
                fx[14] &= !256; // air-only reference keeps the same surface wetness
            }
        }
        fx[15] = 1;
        fx[20] = eye.x.to_bits();
        fx[21] = eye.y.to_bits();
        fx[22] = 1f32.to_bits();
        fx[23] = 1f32.to_bits();
        let mut fxbytes = bytemuck::cast_slice(&fx).to_vec();
        let mut wave_frame = settings.resolved_wave_frame(t);
        if islands || rock {
            // Live clients encode the wrapped shared phase using -1 - phase.
            wave_frame.macro_wave.state[0] = -1. - t;
            wave_frame.micro_wave.state[0] = -1. - t;
        }
        fxbytes[96..160].copy_from_slice(bytemuck::bytes_of(&wave_frame));
        if let (Some(d), Some(gpu)) = (&dock, &mut dock_gpu) {
            let live = crate::WaterEffects {
                waves: true, contact_foam: false, crest_foam: false, vessel_foam: particles,
                shore_foam: false, wet_ground: false, splashes: particles, bubbles: particles,
                shoreward_waves: false, wave_frame: Some(wave_frame), ..settings
            };
            d.field(gpu, &device, &queue, eye.truncate(), &dock_ground, live, t);
        } else {
            writes(&queue, &resources, (0, 17), &fxbytes);
        }
        ocean.prepare(&queue, if islands || rock { crate::WaterEffects { wave_frame: Some(wave_frame), ..settings } } else { settings }, t);
        let mut enc = device.create_command_encoder(&Default::default());
        ocean.encode(&mut enc);
        let water_vertices = if seam { seam_side * seam_side * 6 } else if corner { 80 * 80 * 6 } else { VERTICES };
        let rigid_vertices = if dock.is_some() { if rigid_speed.is_some() { 648 } else { 612 } } else if rock { rock_points.len() as u32 * 9 } else if corner { 54 } else if seam { 6 } else { 24 };
        if let Some(binds) = &mask_groups {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &mask_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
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
            pass.set_pipeline(&pipelines[4]);
            for (i, b) in binds.iter().enumerate() {
                pass.set_bind_group(i as u32, b, &[]);
            }
            pass.draw(0..water_vertices, 0..1);
        }
        for (i, views, depth_target, binds, count) in [
            (0, vec![&scene_view], &depth_view, &land_groups, water_vertices + rigid_vertices),
            (1, vec![&reflection_view], &mirror_depth_view, &mirror_groups, rigid_vertices),
            (2, vec![&image_view, &surface_view], &z_view, &water_groups, water_vertices),
        ] {
            if i == 2 {
                enc.copy_texture_to_texture(scene.as_image_copy(), image.as_image_copy(), image.size());
                enc.copy_texture_to_texture(depth.as_image_copy(), z.as_image_copy(), z.size());
            }
            let sky = wgpu::Color {
                r: 0.17,
                g: 0.27,
                b: 0.41,
                a: 1.,
            };
            let colors: Vec<_> = views
                .iter()
                .enumerate()
                .map(|(channel, v)| {
                    Some(wgpu::RenderPassColorAttachment {
                        view: v,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: if i == 2 && channel == 0 {
                                wgpu::LoadOp::Load
                            } else {
                                wgpu::LoadOp::Clear(if channel == 0 { sky } else { wgpu::Color::TRANSPARENT })
                            },
                            store: wgpu::StoreOp::Store,
                        },
                    })
                })
                .collect();
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &colors,
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth_target,
                    depth_ops: Some(wgpu::Operations {
                        load: if i == 2 { wgpu::LoadOp::Load } else { wgpu::LoadOp::Clear(0.) },
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_pipeline(&pipelines[i]);
            for (g, b) in binds.iter().enumerate() {
                pass.set_bind_group(g as u32, b, &[]);
            }
            let diagonal = u32::from(i == 0 && replay.is_none() && step >= FRAMES);
            pass.draw(0..count, diagonal..diagonal + 1);
            drop(pass);
            if let (Some((above, below, opaque, opaque_depth)), Some(gpu)) = (&particle_passes, &dock_gpu) {
                if i == 0 && gpu.ordinary_particles > 0 {
                    enc.copy_texture_to_texture(scene.as_image_copy(), opaque.as_image_copy(), scene.size());
                    enc.copy_texture_to_texture(depth.as_image_copy(), opaque_depth.as_image_copy(), depth.size());
                    dock_contact_replay::draw_particles(&mut enc, &pipelines[5], below, &scene_view, &depth_view, gpu, false);
                } else if i == 2 && gpu.particles > 0 {
                    dock_contact_replay::draw_particles(&mut enc, &pipelines[6], above, &image_view, &z_view, gpu, true);
                }
            }
            if i == 1 {
                if let Some((_, mips)) = &mip_chain { mips.encode(&mut enc); }
            }
        }
        for (channel, tex) in [&image, &surface, &scene].into_iter().take(channels as usize).enumerate() {
            enc.copy_texture_to_buffer(
                tex.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &read,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: tex_bytes * (slot as u64 * channels + channel as u64),
                        bytes_per_row: Some(width * 16),
                        rows_per_image: Some(height),
                    },
                },
                tex.size(),
            );
        }
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &strip_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&pipelines[3]);
            for (g, b) in transect_groups.iter().enumerate() {
                pass.set_bind_group(g as u32, b, &[]);
            }
            pass.draw(0..if corner { 48 * 48 * 6 } else { 16 * 6 }, 0..1);
        }
        enc.copy_texture_to_buffer(
            strip.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &read,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: tex_bytes * channels * batch as u64 + map_bytes * slot as u64,
                    bytes_per_row: Some(map_width * 16),
                    rows_per_image: Some(map_height),
                },
            },
            strip.size(),
        );
        queue.submit([enc.finish()]);
        if streamed {
            read.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            let pixels = crate::readback::f32x4s(&read.get_mapped_range(..).unwrap());
            let n = (width * height) as usize;
            let dir = output.as_ref().expect("replay output directory");
            if stream_raw {
                let frame = &pixels[..3 * n];
                assert!(frame.iter().flatten().all(|c| c.is_finite()), "non-finite replay output");
                std::fs::write(dir.join(format!("frame-{phase:02}.rgba32f")), bytemuck::cast_slice(frame)).unwrap();
                read.unmap();
                continue;
            }
            save_frame(dir, step, width, height, &pixels[..n]);
            let color_end = n * channels as usize;
            if calm_edge {
                save_calm_bank_edge(dir, step, width as usize, &pixels[..color_end]);
            }
            let heights: Vec<i16> = pixels[color_end..]
                .iter()
                .map(|p| {
                    assert!(p[0].is_finite());
                    if p[3] < 0.5 { i16::MIN } else { (1000. * p[0]).round() as i16 }
                })
                .collect();
            std::fs::write(dir.join(format!("height-{step:03}.i16")), bytemuck::cast_slice(&heights)).unwrap();
            read.unmap();
        }
    }
    if streamed {
        if stream_raw {
            let dir = output.as_ref().unwrap();
            if seam {
                std::fs::write(dir.join("layout.txt"), format!("{width} {height}\nlinear RGBA32F: final color, water source XY in metres and surface altitude / ownership, opaque scene\n")).unwrap();
            } else { write_replay_layout(dir, width, height, grade); }
        }
        return;
    }
    read.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let data = crate::readback::f32x4s(&read.get_mapped_range(..).unwrap());
    let n = (width * height) as usize;
    let output = std::env::var_os("AURORA_SHORE_TEST_FRAMES").map(std::path::PathBuf::from);
    if let Some(d) = &output {
        std::fs::create_dir_all(d).unwrap();
    }
    if replay.is_some() {
        let dir = output.expect("AURORA_SHORE_TEST_FRAMES must name an output directory for the replay");
        for (step, &phase) in phases.iter().enumerate() {
            if movie {
                save_frame(&dir, step, width, height, &data[step * n..(step + 1) * n]);
                continue;
            }
            let frame = &data[step * n * 3..(step + 1) * n * 3];
            assert!(frame.iter().flatten().all(|c| c.is_finite()), "non-finite replay output");
            std::fs::write(dir.join(format!("frame-{phase:02}.rgba32f")), bytemuck::cast_slice(frame)).unwrap();
        }
        if movie {
            return;
        }
        write_replay_layout(&dir, width, height, grade);
        return;
    }
    let strips = &data[n * 2 * (FRAMES + DIAGONAL_REFERENCE.len())..];
    let mut split_frames = Vec::new();
    let mut biggest_barrier = 0f32;
    for (step, strip) in strips.chunks_exact(WIDTH as usize).take(FRAMES).enumerate() {
        assert!(
            strip.iter().all(|p| p[3] == 1. && p[1].is_finite()),
            "complete water geometry transect"
        );
        // A dry barrier more than 5 mm above the interface, with accepted
        // water again on its landward side, splits the flowing sheet.
        let Some(last_wet) = strip.iter().rposition(|p| p[1] > 0.005) else {
            panic!("missing ocean side at {step}");
        };
        let mut barrier = 0f32;
        for p in &strip[..last_wet] {
            barrier = barrier.max(-p[1]);
        }
        if barrier > 0.005 {
            split_frames.push((step, barrier));
        }
        biggest_barrier = biggest_barrier.max(barrier);
    }
    eprintln!(
        "fixed cross-shore cut: {} split frames, largest dry barrier {:.3} m, split samples {split_frames:?}",
        split_frames.len(),
        biggest_barrier
    );
    let mut hits = vec![0; n];
    let mut furthest = Vec::new();
    let mut innermost = f32::INFINITY;
    for step in 0..FRAMES {
        let colors = &data[step * 2 * n..(step * 2 + 1) * n];
        let owners = &data[(step * 2 + 1) * n..(step * 2 + 2) * n];
        assert!(colors.iter().all(|p| p.iter().all(|v| v.is_finite())), "finite shoreline colors");
        if let Some(dir) = &output {
            save_frame(dir, step, width, height, colors);
        }
        // Restrict to a 2 m wide portion of the surveyed coast. Ranges from
        // other crests far alongshore cannot mask a static edge in this one.
        let connected = connected_to_sea(owners);
        let mut isolated_inland = 0;
        let mut reach = -10f32;
        for (j, p) in owners.iter().enumerate() {
            if p[3] > 0.5 && p[1].abs() <= 1. && p[0] > -10. {
                reach = reach.max(p[0]);
                innermost = innermost.min(p[0]);
                if p[0] > 0.10 {
                    hits[j] += 1;
                    isolated_inland += usize::from(!connected[j]);
                }
            }
        }
        assert!(
            isolated_inland <= 2,
            "{isolated_inland} detached inland water pixels at frame {step}"
        );
        furthest.push(reach);
    }
    let min = furthest.iter().copied().fold(f32::INFINITY, f32::min);
    let max = furthest.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let cycling = hits.iter().filter(|&&h| h > 0 && h < FRAMES).count();
    eprintln!(
        "composited bank, centre 2 m: shore crossing [{min:.3},{max:.3}] m; {cycling} screen pixels occupied intermittently by above-rest-line water; {furthest:.2?}"
    );
    assert!(innermost < -2., "central transect actually observes the sea");
    assert!(
        max > 0.18 && min < max - 0.32 && max < 8. && cycling >= 8,
        "a visible ocean crest must cover and uncover initially dry bank in the composed scene"
    );
    // The same mathematical plane with the opposite diagonal should give the
    // same front and color. Compare pixels over the whole frame, including the
    // shoreline, separately for a retreat and an advance.
    for (trial, reference) in DIAGONAL_REFERENCE.into_iter().enumerate() {
        let altered = FRAMES + trial;
        let input = |step: usize, channel: usize| &data[(step * 2 + channel) * n..(step * 2 + channel + 1) * n];
        let changed = input(reference, 1)
            .iter()
            .zip(input(altered, 1))
            .filter(|(a, b)| a[3] != b[3])
            .count();
        let color_diffs = input(reference, 0)
            .iter()
            .zip(input(altered, 0))
            .filter(|(a, b)| (0..3).any(|i| (a[i] - b[i]).abs() > 0.008))
            .count();
        let mut max_gap = 0f32;
        for (j, (a, b)) in input(reference, 1)
            .iter()
            .zip(input(altered, 1))
            .enumerate()
            .filter(|(_, (a, b))| a[3] != b[3])
        {
            let w = if a[3] > 0.5 { a } else { b };
            let gap = (w[2] - w[0] / 32.).abs();
            max_gap = max_gap.max(gap);
            if gap > 0.003 {
                eprintln!("disagree pixel {j}: x={:.3} y={:.3} dz={:.5}", w[0], w[1], gap);
            }
        }
        eprintln!(
            "coplanar shoreline triangle reversal at frame {reference}: {changed} subpixel owner changes (maximum bed gap {max_gap:.6} m) and {color_diffs} RGB changes above 0.008 / {n} pixels"
        );
        assert!(
            max_gap < 0.003 && color_diffs < n / 200,
            "changing a coplanar diagonal must not cut a visible strip into the beach"
        );
    }
    assert!(
        split_frames.is_empty(),
        "a rising planar beach with a gentle incident wave should have one moving water front"
    );
}

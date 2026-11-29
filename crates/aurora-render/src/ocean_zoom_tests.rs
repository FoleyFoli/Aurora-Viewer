//! Numeric offscreen water raster: production optical helpers and displaced source XY.
use crate::pipeline_cache::CachedPipelines;
use wgpu::util::DeviceExt;
#[test]
fn water_ocean_zoom_native_roi_gpu() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("raster adapter");
    eprintln!("raster adapter {:?}", adapter.get_info());
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).expect("raster device");
    let env = include_str!("shaders/env.wgsl").replace("\r\n", "\n");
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
fn ocean_detail_source(world_xy:vec2<f32>,seed:vec2<f32>,level:f32)->vec2<f32>{
 var p=seed;for(var i=0u;i<3u;i++){p+=clamp(world_xy-p-ocean_render_displacement(p,level).xy,vec2<f32>(-0.5),vec2<f32>(0.5));}return p;
}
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
 let xy=mesh_points[i].xy;
 let wp=vec3<f32>(xy,20.0)+ocean_render_displacement(xy,20.0);
 return Out(params.vp*vec4<f32>(wp,1.0),wp,xy);
}
struct Pixel {@location(0) normal:vec4<f32>,@location(1) source:vec4<f32>}
@fragment fn fs(in:Out)->Pixel {
 setup();
 let solved=ocean_detail_source(in.world.xy,in.source,20.0);let chart=select(in.source,solved,params.reference_scale.z>0.5);
 let dx=dpdx(chart);let dy=dpdy(chart);
 let fp=max(length(dx+dy),length(dx-dy))*params.reference_scale.x;
 let n=ocean_optical_normal(chart,20.0,fp);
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

        for tick in 0..4 {
            let range = 100.0 + tick as f32 * 100.0 / 3.0;
            let eye = glam::Vec3::new(
                0.0,
                -range * std::f32::consts::FRAC_1_SQRT_2,
                20.0 + range * std::f32::consts::FRAC_1_SQRT_2,
            );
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
            let a = 1000.0 / (0.1 - 1000.0);
            let proj = glam::Mat4::from_cols_array(&[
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
            let vp = proj * view;
            let mut params = vp.to_cols_array().to_vec();
            params.extend_from_slice(&eye.extend(0.0).to_array());
            params.extend_from_slice(&[1.0, (path % 2) as f32, (path / 2) as f32, 0.0]);
            let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: bytemuck::cast_slice(&params),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
            let mesh = production_mesh(eye);
            let mesh_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: bytemuck::cast_slice(&mesh),
                usage: wgpu::BufferUsages::STORAGE,
            });
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &pipeline.get_bind_group_layout(0),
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
            let mut images = Vec::new();
            for size in [32_u32, 128, 256] {
                queue.write_buffer(
                    &uniform,
                    80,
                    bytemuck::cast_slice(&[size as f32 / 32.0, (path % 2) as f32, (path / 2) as f32, 0.0]),
                );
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
                }
            }
        }
        assert!(count > 100);

        eprintln!(
            "raster path={path} samples={count} glint_rmse={:.8} ref4vs8={:.8} normal_rmse={:.8}",
            (errors[0] / f64::from(count)).sqrt(),
            (errors[1] / f64::from(count)).sqrt(),
            (errors[2] / f64::from(count)).sqrt()
        );
    }
}

// Production topology functions copied verbatim and source-identity guarded below.
use crate::Vertex;
use glam::{Vec2, Vec3};
const GRID_CELLS: [usize; 4] = [32, 48, 64, 96];
const LOCAL_CELLS: [usize; 4] = GRID_CELLS;
const LOCAL_SIZE: f32 = 8.0;
#[derive(Clone, Copy)]
struct Rect {
    origin: Vec3,
    size: Vec2,
    active: bool,
    dense: bool,
}
fn axis(origin: f32, size: f32, n: usize) -> Vec<f32> {
    // Use f64 only during topology preparation: equivalent 64 m cells must
    // share one cached local mesh, not one per world-coordinate rounding phase.
    let start = f64::from(origin);
    let end = start + f64::from(size);
    let mut points = vec![0.0];
    for cell in (start / 64.0).floor() as i32..=(end / 64.0).floor() as i32 {
        for i in 0..=n {
            let p = f64::from(cell) * 64.0 + i as f64 / n as f64 * 64.0;
            if p > start && p < end {
                points.push((p - start) as f32);
            }
        }
    }
    points.push(size);
    points.sort_by(f32::total_cmp);
    points.dedup();
    points
}

fn mesh_axes(rect: Rect, q: usize) -> (Vec<u32>, Vec<f32>, Vec<f32>) {
    if !rect.active {
        return (vec![0], Vec::new(), Vec::new());
    }
    if rect.dense {
        return (vec![1, q as u32], Vec::new(), Vec::new());
    }
    let x = axis(rect.origin.x, rect.size.x, GRID_CELLS[q]);
    let y = axis(rect.origin.y, rect.size.y, GRID_CELLS[q]);
    let mut key = vec![2, x.len() as u32, y.len() as u32];
    key.extend(x.iter().chain(&y).map(|p| p.to_bits()));
    (key, x, y)
}

fn mesh_vertices(rect: Rect, q: usize, x: &[f32], y: &[f32]) -> (Vec<Vertex>, Vec<u16>) {
    if !rect.active {
        return mesh_data(1, 1);
    }
    if rect.dense {
        let edges = GRID_CELLS[q] / 8;
        let parent = axis(0.0, LOCAL_SIZE, GRID_CELLS[q]);
        let (mut vertices, indices) = mesh_data(LOCAL_CELLS[q], LOCAL_CELLS[q]);
        for v in &mut vertices {
            // Position is the fine grid and UV is its parent. The shared vertex
            // shader pins only the edges that border an ordinary or absent tile.
            v.pos[0] *= LOCAL_SIZE;
            v.pos[1] *= LOCAL_SIZE;
            v.uv = v.uv.map(|u| parent[(u * edges as f32).round() as usize]);
        }
        return (vertices, indices);
    }
    let mut vertices = Vec::with_capacity(x.len() * y.len());
    for &v in y {
        for &u in x {
            vertices.push(Vertex::new([u, v, 0.0], [0.0, 0.0, 1.0], [u / rect.size.x, v / rect.size.y]));
        }
    }
    let mut indices = Vec::with_capacity((x.len() - 1) * (y.len() - 1) * 6);
    for j in 0..y.len() - 1 {
        for i in 0..x.len() - 1 {
            let a = (j * x.len() + i) as u16;
            let b = a + x.len() as u16;
            indices.extend_from_slice(&[a, a + 1, b + 1, a, b + 1, b]);
        }
    }
    (vertices, indices)
}

fn mesh_data(n: usize, edge: usize) -> (Vec<Vertex>, Vec<u16>) {
    let mut vertices = Vec::with_capacity((n + 1) * (n + 1));
    for y in 0..=n {
        for x in 0..=n {
            let (u, v) = mesh_uv(x, y, n, edge);
            vertices.push(Vertex::new([u, v, 0.0], [0.0, 0.0, 1.0], [u, v]));
        }
    }
    let mut indices = Vec::with_capacity(n * n * 6);
    for y in 0..n {
        for x in 0..n {
            let i = (y * (n + 1) + x) as u16;
            let j = i + (n + 1) as u16;
            indices.extend_from_slice(&[i, i + 1, j + 1, i, j + 1, j]);
        }
    }
    (vertices, indices)
}

fn mesh_uv(x: usize, y: usize, n: usize, edge: usize) -> (f32, f32) {
    let u = x as f32 / n as f32;
    let v = y as f32 / n as f32;
    if x == 0 || x == n || y == 0 || y == n {
        ((u * edge as f32).round() / edge as f32, (v * edge as f32).round() / edge as f32)
    } else {
        (u, v)
    }
}

// Fixed ordinary mesh: this raster probe does not exercise refined parent-UV
// interpolation, changing tile residency or the viewer's animated handoff.
pub(super) fn production_mesh(_eye: Vec3) -> Vec<[f32; 4]> {
    let rect = Rect {
        origin: Vec3::new(-64.0, -64.0, 20.0),
        size: Vec2::splat(128.0),
        active: true,
        dense: false,
    };
    let (_, x, y) = mesh_axes(rect, 0);
    let (v, i) = mesh_vertices(rect, 0, &x, &y);
    i.iter()
        .map(|i| (rect.origin + Vec3::from(v[usize::from(*i)].pos)).extend(0.0).to_array())
        .collect()
}

#[test]
fn water_ocean_zoom_production_mesh_and_pixel_contract() {
    // Exact 32-pixel crop of a 1280x800, 60-degree vertical-FOV projection.
    let f = 1.0 / 30_f32.to_radians().tan();
    for x in 0..32 {
        for y in 0..32 {
            let full = Vec2::new(
                ((624 + x) as f32 + 0.5) / 1280.0 * 2.0 - 1.0,
                ((384 + y) as f32 + 0.5) / 800.0 * 2.0 - 1.0,
            ) / Vec2::new(f / 1.6, f);
            let crop = Vec2::new((x as f32 + 0.5) / 32.0 * 2.0 - 1.0, (y as f32 + 0.5) / 32.0 * 2.0 - 1.0) / (f * 800.0 / 32.0);
            assert!((full - crop).length() < 1e-7);
        }
    }
    let original = include_str!("../../aurora-viewer/src/scene/water_fft_mesh.rs").replace("\r\n", "\n");
    let water = include_str!("../../aurora-viewer/src/scene/water.rs").replace("\r\n", "\n");
    let this = include_str!("ocean_zoom_tests.rs").replace("\r\n", "\n");
    for (src, name) in [
        (original.as_str(), "axis"),
        (original.as_str(), "mesh_axes"),
        (original.as_str(), "mesh_vertices"),
        (water.as_str(), "mesh_data"),
        (water.as_str(), "mesh_uv"),
    ] {
        let key = format!("fn {name}(");
        let a = &src[src.find(&key).unwrap()..];
        let b = &this[this.find(&key).unwrap()..];
        let a = &a[..a
            .find(
                "
}
",
            )
            .unwrap()
            + 2];
        let b = &b[..b
            .find(
                "
}
",
            )
            .unwrap()
            + 2];
        assert_eq!(
            a.split_whitespace().collect::<String>(),
            b.split_whitespace().collect::<String>(),
            "{name}"
        );
    }
    for (q, &cells) in LOCAL_CELLS.iter().enumerate() {
        let r = Rect {
            origin: Vec3::ZERO,
            size: Vec2::splat(8.0),
            active: true,
            dense: true,
        };
        let (v, i) = mesh_vertices(r, q, &[], &[]);
        assert_eq!(v.len(), (cells + 1).pow(2));
        assert_eq!(i.len(), cells.pow(2) * 6);
    }
}

// Same 64 m support cells and four flat remainders as FftWater::plan for
// one deep-water plane, with the actual production mesh constructors above.
// These rectangles also omit the viewer's refined tiles and their morph.
pub(crate) fn production_horizon_mesh(eye: Vec3) -> Vec<[f32; 4]> {
    let anchor = (eye.truncate() / 64.0).round() * 64.0;
    let lo = anchor - Vec2::splat(320.0);
    let hi = anchor + Vec2::splat(320.0);
    let mut rects = Vec::new();
    for y in 0..10 {
        for x in 0..10 {
            rects.push(Rect {
                origin: (lo + Vec2::new(x as f32 * 64.0, y as f32 * 64.0)).extend(20.0),
                size: Vec2::splat(64.0),
                active: true,
                dense: false,
            });
        }
    }
    let a = Vec2::splat(-16384.0);
    let b = Vec2::splat(16384.0);
    for (l, h) in [
        (a, Vec2::new(b.x, lo.y)),
        (Vec2::new(a.x, hi.y), b),
        (Vec2::new(a.x, lo.y), Vec2::new(lo.x, hi.y)),
        (Vec2::new(hi.x, lo.y), Vec2::new(b.x, hi.y)),
    ] {
        rects.push(Rect {
            origin: l.extend(20.0),
            size: h - l,
            active: false,
            dense: false,
        });
    }
    let mut points = Vec::new();
    for r in rects {
        let (_, x, y) = mesh_axes(r, 0);
        let (v, i) = mesh_vertices(r, 0, &x, &y);
        for j in i {
            let mut p = Vec3::from(v[usize::from(j)].pos);
            if !r.active {
                p.x *= r.size.x;
                p.y *= r.size.y;
            }
            points.push((p + r.origin).extend(0.0).to_array());
        }
    }
    points
}

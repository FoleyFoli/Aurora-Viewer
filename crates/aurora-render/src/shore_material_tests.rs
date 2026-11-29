//! On a measured 1:32 beach, the opaque ground can receive residue and dampness.
//! Active water is separately depth-tested in the composed scene regression.
use super::*;

const WIDTH: u32 = 128;
// Sample four authored two-metre alongshore cells. A single transect can
// land in a real gap between stamps even throughout a complete set of laps.
const HEIGHT: u32 = 32;
const PIXELS: usize = (WIDTH * HEIGHT) as usize;
const FRAME_COUNT: usize = 48;
const ENTRY: (&str, &str) = ("shore_fixture_vertex", "fs_terrain");

#[test]
fn shore_material_leaves_active_water_to_the_ocean_and_preserves_dry_sand() {
    let _guard = crate::test_gpu::lock();
    let adapter = pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default())).expect("shore material GPU");
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: wgpu::Features::FLOAT32_FILTERABLE,
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .expect("shore material device");
    let vertex = r#"
@vertex fn shore_fixture_vertex(@builtin(vertex_index) i:u32)->TerrainOut {
    let tri=array<vec2<f32>,3>(vec2<f32>(-1.,-1.),vec2<f32>(3.,-1.),vec2<f32>(-1.,3.));
    let n=tri[i];
    let inland=(n.x+1.)*8.;
    let p=vec3<f32>(256.+inland,251.5+4.*n.y,20.+inland/32.);
    return TerrainOut(vec4<f32>(n,0.5,1.),p,normalize(vec3<f32>(-1./32.,0.,1.)),p.xy,0.,0u);
}
"#;
    let source = format!(
        "{}\n{}\n{}\n{vertex}",
        crate::COMMON_SHADER,
        crate::object_shader_source(wgpu::Features::empty()),
        include_str!("shaders/env.wgsl")
    )
    .replace("enable wgpu_binding_array;", "")
    .replace("binding_array<texture_2d_array<f32>>", "texture_2d_array<f32>")
    .replace("tex_pages[texture_page_index(loc)]", "tex_pages")
    .replace("tex_pages[texture_page_index(ramp_loc)]", "tex_pages");
    let module = naga::front::wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
        .validate(&module)
        .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
    let mut resources = fixture_resources(&device, &queue, &module, &info, &[ENTRY]);
    let side = crate::shoreward::SIDE;
    let heights: Vec<_> = (0..side * side)
        .map(|i| [20. + ((i % side) as f32 * 4. + 2. - 256.) / 32., 20.])
        .collect();
    let chart = crate::shoreward::chart(glam::Vec2::ZERO, &heights, &vec![true; heights.len()], &[]);
    assert!(chart.active);
    let (atlas, ground) = texture(
        &device,
        side as u32,
        side as u32 + 65,
        1,
        wgpu::TextureFormat::Rgba32Float,
        wgpu::TextureViewDimension::D2,
    );
    let mut cells = vec![[0.; 4]; side * (side + 65)];
    for y in 0..64 {
        for x in 0..64 {
            cells[y * side + x] = [20. + ((x as f32 + 0.5) * 2. - 64.) / 32., 20., 0., 0.];
        }
    }
    cells[64 * side] = [0., 0., 512., 1.];
    cells[65 * side..].copy_from_slice(&chart.cells);
    upload(&queue, &atlas, &cells);
    resources.insert((0, 18), Resource::View(ground));
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("shore material raster results"),
        size: crate::readback::readback_size((FRAME_COUNT * PIXELS * 16 * 4) as u64),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("production classic beach"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline = device.create_render_pipeline_cached(&wgpu::RenderPipelineDescriptor {
        label: Some("shore material raster"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some(ENTRY.0),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some(ENTRY.1),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba32Float,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    });
    let groups: Vec<_> = (0..=2)
        .filter_map(|index| {
            let entries: Vec<_> = resources
                .iter()
                .filter(|(key, _)| key.0 == index)
                .map(|(key, resource)| wgpu::BindGroupEntry {
                    binding: key.1,
                    resource: resource.binding(),
                })
                .collect();
            if entries.is_empty() {
                return None;
            }
            Some((
                index,
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: None,
                    layout: &pipeline.get_bind_group_layout(index),
                    entries: &entries,
                }),
            ))
        })
        .collect();
    let write = |key, data: &[u8]| {
        let Resource::Buffer(buffer) = &resources[&key] else {
            panic!("expected uniform")
        };
        queue.write_buffer(buffer, 0, data);
    };
    let mut scene = frame(Mat4::IDENTITY, Vec3::new(248., 250., 21.6));
    scene.screen = [WIDTH as f32, HEIGHT as f32, 1. / WIDTH as f32, 1. / HEIGHT as f32];
    write((0, 0), bytemuck::bytes_of(&scene));
    let (image, view) = texture(
        &device,
        WIDTH,
        HEIGHT,
        1,
        wgpu::TextureFormat::Rgba32Float,
        wgpu::TextureViewDimension::D2,
    );
    let settings = crate::WaterEffects {
        enabled: true,
        experimental_ocean: true,
        waves: true,
        shoreward_waves: true,
        macro_amplitude: 2.,
        ..Default::default()
    };
    for (case, flags) in [0u32, 1 | 2048 | 16384, 1 | 2048 | 16384 | 1024, 1 | 2048 | 16384 | 1024 | 2]
        .into_iter()
        .enumerate()
    {
        for step in 0..FRAME_COUNT {
            let time = step as f32 * 0.25;
            let mut fx = [0u32; 44];
            fx[..4].copy_from_slice(&[192.0f32.to_bits(), 192.0f32.to_bits(), 128.0f32.to_bits(), 1.0f32.to_bits()]);
            fx[14] = flags;
            fx[22] = 1f32.to_bits();
            fx[23] = 1f32.to_bits();
            let mut bytes = bytemuck::cast_slice(&fx).to_vec();
            let family = settings.resolved_wave_frame(time);
            bytes[96..160].copy_from_slice(bytemuck::bytes_of(&family));
            write((0, 17), &bytes);
            let mut encoder = device.create_command_encoder(&Default::default());
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                });
                pass.set_pipeline(&pipeline);
                for (i, g) in &groups {
                    pass.set_bind_group(*i, g, &[]);
                }
                pass.draw(0..3, 0..1);
            }
            encoder.copy_texture_to_buffer(
                image.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &read,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: ((case * FRAME_COUNT + step) * PIXELS * 16) as u64,
                        bytes_per_row: Some(WIDTH * 16),
                        rows_per_image: Some(HEIGHT),
                    },
                },
                image.size(),
            );
            queue.submit([encoder.finish()]);
        }
    }
    read.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let data = crate::readback::f32x4s(&read.get_mapped_range(..).unwrap());
    assert!(data.iter().all(|v| v.iter().all(|c| c.is_finite()) && v[3] == 1.));
    let pixel = |case: usize, t: usize, index: usize| data[(case * FRAME_COUNT + t) * PIXELS + index];
    let delta = |a: [f32; 4], b: [f32; 4]| (0..3).map(|i| (a[i] - b[i]).abs()).fold(0., f32::max);
    let mut changed_film_samples = 0;
    let mut wet_difference = 0.;
    let mut foam_difference = 0.;
    let mut peak_foam_difference = 0.0_f32;
    let mut foam_pixels = 0;
    let mut visible_rows = [false; HEIGHT as usize];
    let mut visible_frames = [false; FRAME_COUNT];
    for index in 0..PIXELS {
        let x = index % WIDTH as usize;
        let dry = pixel(0, 0, index);
        for t in 0..FRAME_COUNT {
            assert_eq!(pixel(0, t, index), dry);
            let film = pixel(1, t, index);
            let wet = pixel(2, t, index);
            let foam = pixel(3, t, index);
            changed_film_samples += usize::from(delta(dry, film) > 0.00001);
            wet_difference += delta(film, wet);
            let foam_change = delta(wet, foam);
            foam_difference += foam_change;
            peak_foam_difference = peak_foam_difference.max(foam_change);
            if foam_change > 1.0 / 255.0 {
                foam_pixels += 1;
                visible_rows[index / WIDTH as usize] = true;
                visible_frames[t] = true;
            }
            if x >= 72 {
                // At 9 m inland this 1:32 beach is just 28 cm above the
                // waterline: the legacy 45 cm band would visibly reappear.
                assert_eq!(foam, dry, "surveyed upper beach beyond the wash stays dry at x={x}");
            }
        }
    }
    // Preserve the historical per-transect sensitivity as row count grows.
    wet_difference /= HEIGHT as f32;
    foam_difference /= HEIGHT as f32;
    eprintln!(
        "1:32 terrain-only pass: {changed_film_samples} changed samples with wet ground and foam off; wet-ground RGB delta sum {wet_difference:.4}, foam delta sum {foam_difference:.4}, peak foam RGB change {peak_foam_difference:.4}, {foam_pixels} changes above one linear byte"
    );
    assert_eq!(
        changed_film_samples, 0,
        "the terrain pass cannot produce an independent active water film"
    );
    assert!(wet_difference > 0.2, "dampness must change the ground");
    assert!(foam_difference > 0.2, "residue must retain visible integrated coverage");
    // Uniform haze can pass an integrated-delta threshold. An authored
    // residue must also produce visible fragments in several frames and rows.
    assert!(peak_foam_difference > 0.02, "an individual residue fragment must be visible");
    assert!(visible_rows.iter().filter(|&&v| v).count() >= 2, "residue needs alongshore extent");
    assert!(visible_frames.iter().filter(|&&v| v).count() >= 2, "residue must survive multiple frames");
}

#[path = "shore_composite_tests.rs"]
mod composite;

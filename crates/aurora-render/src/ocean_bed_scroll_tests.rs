//! Freeze the wave train and move only the eye across a two-cell atlas snap.
use wgpu::util::DeviceExt;

#[test]
fn camera_crosses_bed_anchor_without_a_shore_or_reflection_pop() {
    let _lock = crate::test_gpu::lock();
    let gpu = wgpu::Instance::default();
    let adapter = pollster::block_on(gpu.request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    let common = crate::COMMON_SHADER;
    let part = |begin, end| &common[common.find(begin).unwrap()..common.find(end).unwrap()];
    let shader = [
        r#"
struct Fx {area:vec4<f32>, caustic_center:vec4<f32>}
var<private> water_fx:Fx;
struct Coast {surface:vec3<f32>, weight:vec3<f32>, distance:f32, distance_gradient:vec2<f32>}
fn water_fx_on(bit:u32)->bool{return true;}
fn ocean_shoreward_wave(p:vec2<f32>,level:f32)->Coast {
    // Constant incident train observed on a submerged shelf, outside the wash.
    return Coast(vec3<f32>(0.125,0.,0.),vec3<f32>(1.,0.,0.),16.,vec2<f32>(0.));
}
@group(0) @binding(0) var water_ground:texture_2d<f32>;
@group(0) @binding(1) var<uniform> window:vec4<f32>;
@group(0) @binding(2) var<storage,read_write> samples:array<vec4<f32>>;
"#,
        part("fn ocean_weights(", "fn ocean_endpoint_sample("),
        part("fn ocean_shore_sample(", "// Render coverage"),
        part("fn ocean_shoal_lift(", "fn water_fx_on("),
        r#"
@compute @workgroup_size(8,8)
fn probe(@builtin(global_invocation_id) id:vec3<u32>) {
    let extent=array<f32,4>(128.,160.,192.,256.)[id.z];
    let cell=extent/64.;
    let plane=select(20.,21.,(id.y%7u)==0u);
    var point=(vec2<f32>(id.xy)-vec2<f32>(35.125,35.625))*cell;
    if(id.y>=66u && id.y<=68u){
        point=vec2f(array<f32,3>(243.9,255.99,256.01)[id.y-66u],0.);
    }
    let eye=vec2<f32>(window.x);
    let origin=vec2<f32>(window.y-32.)*cell;
    water_fx.area=vec4<f32>(origin,extent,0.);
    water_fx.caustic_center=vec4<f32>(eye,0.,0.);
    let shore=ocean_shore_sample(point,plane);
    let lift=ocean_shoal_lift(point,plane,shore);
    let optical=ocean_optical_bed(point,plane);
    let i=2u*(id.x+72u*(id.y+72u*id.z));
    samples[i]=vec4<f32>(shore,optical.x);
    samples[i+1u]=vec4<f32>(lift,optical.y);
}
"#,
    ]
    .join("\n");
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("camera crossing a ground window"),
        source: wgpu::ShaderSource::Wgsl(shader.into()),
    });
    let pipe = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &module,
        entry_point: Some("probe"),
        compilation_options: Default::default(),
        cache: None,
    });
    const COUNT: u64 = 4 * 72 * 72;
    let bytes = COUNT * 32;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: bytes,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: crate::readback::readback_size(bytes * 2),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    for (frame, (eye, shift)) in [(-0.001_f32, -2_i32), (0.001, 0)].into_iter().enumerate() {
        // Both windows sample the same unchanging world. Include shore, varying
        // height, an adjacent water plane and a few deep patches.
        let bed: Vec<_> = (0..4096)
            .map(|i| {
                let x = i % 64 + shift - 32;
                let y = i / 64 + shift - 32;
                let plane = if (x + 2 * y).rem_euclid(31i32) < 4 { 21. } else { 20. };
                let depth = match (x - y).rem_euclid(19i32) {
                    0 => -0.5,
                    1 => 5.,
                    n => 0.12 + 0.035 * n as f32,
                };
                [plane - depth, plane]
            })
            .collect();
        // The same shallow shelf remains surveyed outside the small interaction
        // window. It belongs to plane 20. The neighbouring plane stays unknown.
        let mut texels = vec![[0.0f32; 4]; 128 * 193];
        for (y, row) in crate::water_effects::ocean_ground_upload(&bed).chunks_exact(64).enumerate() {
            texels[128 * y..128 * y + 64].copy_from_slice(row);
        }
        texels[128 * 64] = [-256.0, -256.0, 512.0, 1.0];
        texels[128 * 65..].fill([19.9, 20.0, 0.0, (6144 * 256 + 255) as f32]);
        let tex = device.create_texture_with_data(
            &queue,
            &wgpu::TextureDescriptor {
                label: Some("camera-local bed and wide shore survey"),
                size: wgpu::Extent3d {
                    width: 128,
                    height: 193,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba32Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            bytemuck::cast_slice(&texels),
        );
        let view = tex.create_view(&Default::default());
        let window = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&[eye, shift as f32, 0., 0.]),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipe.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: window.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: output.as_entire_binding(),
                },
            ],
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipe);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(9, 9, 4);
        }
        encoder.copy_buffer_to_buffer(&output, 0, &read, frame as u64 * bytes, bytes);
        queue.submit([encoder.finish()]);
    }
    read.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let data = crate::readback::f32x4s(&read.get_mapped_range(..).unwrap());
    let (before, after) = data.split_at(COUNT as usize * 2);
    for frame in [before, after] {
        for quality in 0..4 {
            let depth = |row: usize| frame[2 * (71 + 72 * (row + 72 * quality)) + 1][3];
            assert!((depth(36) - 0.1f32).abs() < 0.0001, "lost shallow shelf outside the near bed");
            assert_eq!(depth(35), 12.0, "survey depths crossed neighbouring water planes");
            assert!((depth(66) - 0.1f32).abs() < 0.0001, "survey lost its supported interior");
            assert!((depth(67) - depth(68)).abs() < 0.0001, "hard cutoff at outer survey border");
            assert_eq!(depth(68), 12.0);
        }
    }
    let mut worst = [0.0f32; 8];
    let mut live_lift = 0.0f32;
    for (a, b) in before.chunks_exact(2).zip(after.chunks_exact(2)) {
        for (i, change) in worst.iter_mut().enumerate() {
            let delta = (a[i / 4][i % 4] - b[i / 4][i % 4]).abs();
            assert!(delta.is_finite());
            *change = change.max(delta);
        }
        live_lift = live_lift.max(b[1][0]);
    }
    eprintln!(
        "{COUNT} fixed points across four quality levels and all borders. Largest two-mm camera deltas [mask, dx, dy, wetness, lift, dx, dy, depth]: {worst:?}"
    );
    assert!(live_lift > 0.03, "shallow coastal train must participate");
    assert!(
        worst[..7].iter().all(|v| *v < 0.001) && worst[7] < 0.008,
        "discontinuous camera scroll: {worst:?}"
    );
}

#[test]
fn visual_contact_follows_a_continuously_moving_bed_window() {
    use crate::shoreward::{CELL, ChartFrame, EXTENT, SIDE, chart};
    use glam::Vec2;
    use std::sync::Arc;

    let bed = |x: f32| [20. - x * 0.09, 20.];
    let full: Vec<_> = (0..SIDE * SIDE)
        .map(|i| bed(((i % SIDE) as f32 + 0.5) * CELL - EXTENT * 0.5))
        .collect();
    let chart = Arc::new(chart(Vec2::splat(-EXTENT * 0.5), &full, &vec![true; full.len()], &[]));
    assert!(chart.active);
    let settings = crate::WaterEffects {
        experimental_ocean: true,
        shoreward_waves: true,
        ..Default::default()
    };
    let mut largest = 0.0f32;
    let mut largest_motion = 0.0f32;
    for extent in [128.0, 160., 192., 256.] {
        let pitch = extent / 64.;
        let window = |shift| {
            let origin = Vec2::splat(-extent * 0.5 + shift * pitch);
            let raw: Vec<_> = (0..4096).map(|i| bed(origin.x + ((i % 64) as f32 + 0.5) * pitch)).collect();
            crate::WaterGround {
                origin: origin.to_array(),
                extent,
                heights: raw.into(),
                shoreward_controls: Some(ChartFrame {
                    chart: chart.clone(),
                    arrival: 1.0,
                    zones: Default::default(),
                }),
                ..Default::default()
            }
        };
        let old = window(-2.);
        let new = window(0.);
        for i in 0..33 {
            let radius = extent * 0.5 - i as f32;
            for y in [-radius, radius] {
                let point = Vec2::new(6.25, y);
                let bottom = bed(point.x)[0];
                let a = old.visual_surface_level_from_eye(point, Vec2::splat(-0.001), 1.7, settings, 20., bottom);
                let b = new.visual_surface_level_from_eye(point, Vec2::splat(0.001), 1.7, settings, 20., bottom);
                largest = largest.max((a - b).abs());
                largest_motion = largest_motion.max((a - 20.).abs());
            }
        }
    }
    assert!(
        largest_motion > 0.01 && largest < 0.0002,
        "contact swell {largest_motion}, scroll delta {largest}"
    );
}

//! Execute production solver helpers on Vulkan, plus the actual CPU step policy.
use super::*;

#[path = "water_contact_tests.rs"]
mod contact;

#[test]
fn water_sim_cadence_consumes_elapsed_and_impulses_once() {
    for hz in [30, 60, 144] {
        let mut total = 0.0;
        let mut injections = 0;
        for frame in 0..hz {
            let previous = frame as f32 / hz as f32;
            let now = (frame + 1) as f32 / hz as f32;
            let (count, dt, reset) = simulation_steps(previous, now);
            assert!(!reset);
            assert!(count <= 4 && dt <= 1.0 / 30.0 + 1e-6);
            for step in 0..count {
                let start = previous + step as f32 * dt;
                let end = if step + 1 == count {
                    now
                } else {
                    previous + (step + 1) as f32 * dt
                };
                injections += usize::from(0.417 > start && 0.417 <= end);
                total += dt;
            }
        }
        assert!((total - 1.0_f32).abs() < 1e-5);
        assert_eq!(injections, 1);
    }
    let (count, dt, reset) = simulation_steps(0.0, 0.1);
    assert_eq!(count, 3);
    assert!(!reset);
    assert_eq!(
        (0..count).filter(|i| 0.05 > *i as f32 * dt && 0.05 <= (*i + 1) as f32 * dt).count(),
        1
    );
    assert_eq!(simulation_steps(1.0, 5.0), (1, 0.0, true));
    assert_eq!(simulation_steps(5.0, 1.0), (1, 0.0, true));
}

#[test]
fn water_sim_gpu_shared_faces_and_shore_source() {
    let _gpu = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
        eprintln!("SKIP water solver GPU: no adapter");
        return;
    };
    eprintln!("water solver GPU: {:?}", adapter.get_info());
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("GPU device");
    let source = format!(
        "{}\n{}",
        crate::water_sim_source(),
        r#"
@group(1) @binding(0) var<storage,read_write> result:array<vec4<f32>>;
@compute @workgroup_size(1)
fn probe(@builtin(global_invocation_id) id:vec3<u32>) {
    let a=vec2<f32>(-0.05,0.0); let b=vec2<f32>(-2.0,0.0);
    let ab=face_coefficient(a,b,9.0); let ba=face_coefficient(b,a,9.0);
    let t=f32(id.x)*0.013;
    result[id.x]=vec4<f32>(ab*(0.1-0.1),ab*(0.2-0.1)+ba*(0.1-0.2),
        face_coefficient(a,vec2<f32>(1.0,0.0),9.0),face_coefficient(a,vec2<f32>(-2.0,1.0),9.0));
    result[128u+id.x]=vec4<f32>(shore_front(vec2<f32>(t,3.0),t,0.2),
        shore_front(vec2<f32>(t+0.00001,3.0),t,0.2),face_coefficient(a,a,9.0),face_coefficient(b,b,9.0));
    let angle=t*4.0;
    let inland=vec2<f32>(cos(angle),sin(angle));
    let slope=inland*0.15;
    let unknown=vec2<f32>(0.0);
    let swash=foam_velocity(slope,0.16,1.0,0.42,unknown,0.0);
    let mirrored=swash+foam_velocity(-slope,0.16,1.0,0.42,unknown,0.0);
    let backwash=foam_velocity(slope,0.16,1.0,-0.35,unknown,0.0);
    let old=vec2<f32>(0.16,0.07);
    result[256u+id.x]=vec4<f32>(dot(swash,normalize(slope)),length(mirrored),dot(backwash,normalize(slope)),
        length(foam_velocity(slope,1.5,1.0,-0.35,inland,1.0)-old)+length(foam_velocity(slope,0.16,0.0,-0.35,inland,1.0)-old));

    let gentle=inland*select(1.0/32.0,1.0/80.0,id.x%2u==0u);
    let along=vec2<f32>(-inland.y,inland.x);
    let rush=foam_velocity(gentle,0.16,1.0,0.42,inland,1.0);
    let ebb=foam_velocity(gentle,0.16,1.0,-0.35,inland,1.0);
    let opposite=foam_velocity(-gentle,0.16,1.0,-0.35,-inland,1.0);
    result[384u+id.x]=vec4<f32>(dot(rush,inland),dot(ebb,inland),dot(opposite,-inland),
        abs(dot(rush-old,along))+abs(dot(ebb-old,along))+abs(dot(opposite-old,along)));
    let fallback=mix(old,-0.35*inland,smoothstep(0.01,0.08,length(gentle)));
    let partial=foam_velocity(gentle,0.16,1.0,-0.35,inland,0.5);
    result[512u+id.x]=vec4<f32>(
        length(foam_velocity(gentle,0.16,1.0,-0.35,inland,0.0)-fallback),
        length(foam_velocity(gentle,0.16,1.0,-0.35,unknown,1.0)-fallback),
        length(partial-mix(fallback,ebb,0.5)),
        length(foam_velocity(inland,0.16,1.0,-0.35,inland,1.0)+0.35*inland));
}"#
    );
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("production water solver probe"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &module,
        entry_point: Some("probe"),
        compilation_options: Default::default(),
        cache: None,
    });
    let bytes = 640 * 16;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: bytes,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: crate::readback::readback_size(bytes),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(1),
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: output.as_entire_binding(),
        }],
    });
    // The probe's unused production bindings are eliminated, but group 0 exists.
    let empty = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &empty, &[]);
        pass.set_bind_group(1, &group, &[]);
        pass.dispatch_workgroups(128, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, bytes);
    queue.submit([encoder.finish()]);
    readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("solver readback"));
    device.poll(wgpu::PollType::wait_indefinitely()).expect("GPU completion");
    let mapped = readback.get_mapped_range(..).expect("mapped solver");
    let samples = crate::readback::f32x4s(&mapped);
    for sample in &samples[..128] {
        assert_eq!(*sample, [0.0; 4], "constant field, shared flux, dry and level walls");
    }
    for sample in &samples[128..256] {
        assert!(sample.iter().all(|v| v.is_finite()));
        assert!((sample[0] - sample[1]).abs() < 0.0001);
        assert!(sample[2] < sample[3] * 0.1, "shallow propagation coefficient");
    }
    for sample in &samples[256..384] {
        assert!((sample[0] - 0.42).abs() < 1e-5, "foam travels toward the measured shallows");
        assert!(sample[1].abs() < 1e-6, "mirrored beaches");
        assert!((sample[2] + 0.35).abs() < 1e-5, "foam drains downslope in backwash");
        assert!(sample[3].abs() < 1e-6, "deep water and disabled surf keep the current");
    }
    for sample in &samples[384..512] {
        assert!((sample[0] - 0.42).abs() < 1e-5, "uprush on a gentle beach");
        assert!(
            (sample[1] + 0.35).abs() < 1e-5 && (sample[2] + 0.35).abs() < 1e-5,
            "backwash on mirrored gentle beaches"
        );
        assert!(sample[3] < 1e-5, "alongshore current survives reversal");
    }
    for sample in &samples[512..640] {
        assert!(
            sample.iter().all(|v| *v < 1e-5),
            "chart blend, missing heading and steep-bank fallbacks: {sample:?}"
        );
    }
}

/// Reads the real top half after WaterGpu::prepare/encode, including substeps,
/// atlas copies and impulse packing. No duplicated solver in the test.
fn read_field(device: &wgpu::Device, queue: &wgpu::Queue, gpu: &WaterGpu) -> Vec<[f32; 4]> {
    read_atlas_rows(device, queue, gpu, 0, 1)
}

fn read_atlas_rows(device: &wgpu::Device, queue: &wgpu::Queue, gpu: &WaterGpu, strip: u32, rows: u32) -> Vec<[f32; 4]> {
    assert!(rows > 0 && strip + rows <= 3);
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("water simulation readback"),
        source: wgpu::ShaderSource::Wgsl(
            r#"
@group(0) @binding(0) var field:texture_2d<f32>;
@group(0) @binding(1) var<storage,read_write> output:array<vec4<f32>>;
@compute @workgroup_size(8,8)
fn read(@builtin(global_invocation_id) id:vec3<u32>) {
    let n=textureDimensions(field).x;
    if(id.x>=n || id.y*n+id.x>=arrayLength(&output)){return;}
    output[id.y*n+id.x]=textureLoad(field,vec2<i32>(id.xy+vec2u(0u,STRIP*n)),0);
}"#
            .replace("STRIP", &format!("{strip}u")).into(),
        ),
    });
    let pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &module,
        entry_point: Some("read"),
        compilation_options: Default::default(),
        cache: None,
    });
    let bytes = u64::from(gpu.size * gpu.size * rows) * 16;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: bytes,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: crate::readback::readback_size(bytes),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&gpu.view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: output.as_entire_binding(),
            },
        ],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(gpu.size.div_ceil(8), (gpu.size * rows).div_ceil(8), 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, bytes);
    queue.submit([encoder.finish()]);
    readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("field readback"));
    device.poll(wgpu::PollType::wait_indefinitely()).expect("field completion");
    let mapped = readback.get_mapped_range(..).expect("mapped field");
    crate::readback::f32x4s(&mapped)
}

#[test]
fn water_sim_gpu_pulses_boundaries_cadence_and_reset() {
    let _gpu = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
        eprintln!("SKIP water simulation integration: no adapter");
        return;
    };
    eprintln!("water simulation integration GPU: {:?}", adapter.get_info());
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("device");
    let settings = WaterEffects {
        quality: 0,
        waves: false,
        shore_foam: false,
        contact_foam: false,
        crest_foam: false,
        caustics: false,
        splashes: false,
        bubbles: false,
        ..Default::default()
    };
    let ground = WaterGround {
        shoreward_controls: Default::default(),
        ocean_compare: Default::default(),
        ocean_gain_layout: false,
        ocean_far_requested: false,
        ocean_far_support: None,
        ocean_support: None,
        region: 1,
        origin: [-16.; 2],
        extent: 32.,
        heights: vec![[-2., 0.]; 4096].into(),
    };
    let event = WaterEvent {
        position: [-2., 0., 0., 0.005],
        motion: [0., 0., 0., 0.2],
        params: [0.4, 3., 0., 0.],
    };
    let mut gpu = WaterGpu::new(&device, 128);
    let mut region = 1;
    let mut run = |bed: &WaterGround, times: &[f32]| {
        region += 1;
        let bed = WaterGround { region, ..bed.clone() };
        for &time in std::iter::once(&0.0).chain(times.iter()) {
            gpu.prepare(&device, &queue, settings, time, Vec2::ZERO, &bed, &[event], &[]);
            let mut encoder = device.create_command_encoder(&Default::default());
            gpu.encode(&mut encoder);
            queue.submit([encoder.finish()]);
        }
        read_field(&device, &queue, &gpu)
    };
    let times: Vec<_> = (1..=120).map(|i| i as f32 / 60.).collect();
    let deep = run(&ground, &times);
    let shallow = run(
        &WaterGround {
            heights: vec![[-0.08, 0.]; 4096].into(),
            ..ground.clone()
        },
        &times,
    );
    let spread = |field: &[[f32; 4]]| {
        let mut mass = 0.;
        let mut moment = 0.;
        for (i, p) in field.iter().enumerate() {
            assert!(p.iter().all(|v| v.is_finite()));
            assert!(p[0].abs() <= 0.3 && p[1].abs() <= 2.);
            let x = (i % 128) as f32 * 0.25 - 15.875 + 2.;
            let y = (i / 128) as f32 * 0.25 - 15.875;
            mass += p[0].abs();
            moment += p[0].abs() * (x * x + y * y);
        }
        assert!(mass > 0.0001, "pulse must exist");
        moment / mass
    };
    let (deep_radius, shallow_radius) = (spread(&deep), spread(&shallow));
    eprintln!("water pulse squared radii deep={deep_radius}, shallow={shallow_radius}");
    assert!(deep_radius > shallow_radius * 2., "finite depth must slow the actual pulse");
    for right in [[1., 0.], [-2., 1.], [-2., 0.1]] {
        let heights = (0..4096).map(|i| if i % 64 >= 32 { right } else { [-2., 0.] }).collect::<Vec<_>>();
        let field = run(
            &WaterGround {
                heights: heights.into(),
                ..ground.clone()
            },
            &times,
        );
        assert!(
            field
                .iter()
                .enumerate()
                .filter(|(i, _)| i % 128 >= 64)
                .all(|(_, p)| p[0] == 0. && p[1] == 0.),
            "dry/level boundary transmits no pulse"
        );
    }
    let peak = deep.iter().map(|p| p[0].abs()).fold(0.0_f32, f32::max);
    let across = deep
        .iter()
        .enumerate()
        .filter(|(i, _)| i % 128 >= 64)
        .map(|(_, p)| p[0].abs())
        .fold(0.0_f32, f32::max);
    assert!(
        across > peak * 0.05 && across > 1e-6,
        "control pulse crosses absent wall: peak={peak}, across={across}"
    );
    let at30 = run(&ground, &(1..=30).map(|i| i as f32 / 30.).collect::<Vec<_>>());
    let at60 = run(&ground, &(1..=60).map(|i| i as f32 / 60.).collect::<Vec<_>>());
    let at144 = run(&ground, &(1..=144).map(|i| i as f32 / 144.).collect::<Vec<_>>());
    let difference = |a: &[[f32; 4]], b: &[[f32; 4]]| {
        a.iter().zip(b).map(|(a, b)| (a[0] - b[0]).abs()).sum::<f32>() / b.iter().map(|b| b[0].abs()).sum::<f32>().max(0.0001)
    };
    let errors = [difference(&at30, &at60), difference(&at144, &at60)];
    eprintln!("water cadence relative L1 errors: {errors:?}");
    assert!(errors.into_iter().all(|e| e < 0.4), "same elapsed pulse across frame cadences");
    let slow = run(&ground, &[0.1]);
    let split = run(&ground, &[1. / 30., 2. / 30., 0.1]);
    assert!(difference(&slow, &split) < 0.002, "slow frame preserves substeps and injects once");
    let paused = run(&ground, &[0.1, 5.]);
    assert!(paused.iter().all(|p| p[0] == 0. && p[1] == 0.), "long pause clears stale history");
    // Changing region at a slow frame resets without constructing future clocks.
    for quality in 0..4 {
        let mut settings = settings;
        settings.quality = quality;
        let mut bed = ground.clone();
        bed.region = 100 + u64::from(quality);
        gpu.prepare(&device, &queue, settings, 6.0, Vec2::ZERO, &bed, &[], &[]);
        bed.region += 100;
        gpu.prepare(&device, &queue, settings, 6.1, Vec2::ZERO, &bed, &[], &[]);
        assert_eq!(gpu.steps, 1);
        let mut encoder = device.create_command_encoder(&Default::default());
        gpu.encode(&mut encoder);
        queue.submit([encoder.finish()]);
        assert!(read_field(&device, &queue, &gpu).iter().all(|p| p[0] == 0. && p[1] == 0.));
    }
}

#[test]
fn water_sim_gpu_scroll_substeps_and_boundary_events() {
    let _gpu = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
        eprintln!("SKIP water scroll integration: no adapter");
        return;
    };
    eprintln!("water scroll integration GPU: {:?}", adapter.get_info());
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("device");
    for quality in 0..4 {
        let settings = WaterEffects {
            quality,
            waves: false,
            shore_foam: false,
            contact_foam: false,
            crest_foam: false,
            caustics: false,
            splashes: false,
            bubbles: false,
            ..Default::default()
        };
        let size = settings.resolution() as usize;
        let mut gpu = WaterGpu::new(&device, size as u32);
        let mut bed = WaterGround {
            shoreward_controls: Default::default(),
            ocean_compare: Default::default(),
            ocean_gain_layout: false,
            ocean_far_requested: false,
            ocean_far_support: None,
            ocean_support: None,
            region: 1,
            origin: [-16.; 2],
            extent: 32.,
            heights: vec![[-2., 0.]; 4096].into(),
        };
        let pulse = WaterEvent {
            position: [-2., 0., 0., 0.005],
            motion: [0., 0., 0., 0.2],
            params: [0.4, 3., 0., 0.],
        };
        let (steps, dt, _) = simulation_steps(0.1, 0.2);
        let boundary = 0.1 + dt;
        let event = WaterEvent {
            position: [1., 0., 0., boundary],
            ..pulse
        };
        let mut run = |shift: f32, split: bool| {
            bed.region += 1;
            bed.origin = [-16.; 2];
            for time in [0., 0.1] {
                gpu.prepare(&device, &queue, settings, time, Vec2::ZERO, &bed, &[pulse], &[]);
                let mut encoder = device.create_command_encoder(&Default::default());
                gpu.encode(&mut encoder);
                queue.submit([encoder.finish()]);
            }
            bed.origin[0] += shift;
            let times = if split {
                (1..=steps)
                    .map(|i| if i == steps { 0.2 } else { 0.1 + i as f32 * dt })
                    .collect::<Vec<_>>()
            } else {
                vec![0.2]
            };
            for (i, time) in times.into_iter().enumerate() {
                // Split reference supplies the event only to its ending interval;
                // batched execution must not inject it again in later substeps.
                let events = if i == 0 { std::slice::from_ref(&event) } else { &[] };
                gpu.prepare(&device, &queue, settings, time, Vec2::ZERO, &bed, events, &[]);
                let mut encoder = device.create_command_encoder(&Default::default());
                gpu.encode(&mut encoder);
                queue.submit([encoder.finish()]);
            }
            read_field(&device, &queue, &gpu)
        };
        let still = run(0., false);
        let scroll = run(0.5, false);
        let split = run(0.5, true);
        let shift_cells = size / 64;
        let mut scroll_error = 0.;
        let mut split_error = 0.;
        let mut mass = 0.;
        for y in size / 4..size * 3 / 4 {
            for x in size / 4..size * 3 / 4 {
                let i = y * size + x;
                for channel in 0..2 {
                    mass += scroll[i][channel].abs();
                    scroll_error += (scroll[i][channel] - still[i + shift_cells][channel]).abs();
                    split_error += (scroll[i][channel] - split[i][channel]).abs();
                }
            }
        }
        assert!(mass > 0.001, "nonzero pulse at quality {quality}");
        eprintln!(
            "water scroll quality={quality}: shift={}, split={}",
            scroll_error / mass,
            split_error / mass
        );
        assert!(scroll_error / mass < 0.005, "world anchored existing pulse");
        assert!(split_error / mass < 0.005, "scroll once and boundary impulse once");
    }
}

#[test]
fn water_sim_gpu_obstacles_independent_of_foam_and_no_stale_mask() {
    let _gpu = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
        eprintln!("SKIP water obstacle integration: no adapter");
        return;
    };
    eprintln!("water obstacle GPU: {:?}", adapter.get_info());
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("device");
    let settings = WaterEffects {
        quality: 0,
        waves: false,
        shore_foam: false,
        contact_foam: false,
        crest_foam: false,
        caustics: false,
        splashes: false,
        bubbles: false,
        ..Default::default()
    };
    let ground = WaterGround {
        shoreward_controls: Default::default(),
        ocean_compare: Default::default(),
        ocean_gain_layout: false,
        ocean_far_requested: false,
        ocean_far_support: None,
        ocean_support: None,
        region: 1,
        origin: [-16.; 2],
        extent: 32.,
        heights: vec![[-2., 0.]; 4096].into(),
    };
    let wall = WaterEvent {
        position: [0.; 4],
        motion: [0., 1., 0., 0.],
        params: [20., 2., 0., 0.1],
    };
    let pulse = WaterEvent {
        position: [-2., 0., 0., 0.005],
        motion: [0., 0., 0., 0.2],
        params: [0.4, 3., 0., 0.],
    };
    let mut gpu = WaterGpu::new(&device, 128);
    let mut region = 1;
    // The same persistent WaterGpu exercises clearing, scrolling and switches.
    let mut run = |contacts: &[WaterEvent], foam: bool, interactions: bool, remove: bool, scroll: bool, impulse: bool| {
        region += 1;
        let mut bed = WaterGround { region, ..ground.clone() };
        for frame in 0..=120 {
            if scroll && frame == 30 {
                bed.origin[0] += 0.5;
            }
            let active = if remove && frame >= 1 { &[][..] } else { contacts };
            gpu.prepare(
                &device,
                &queue,
                WaterEffects {
                    contact_foam: foam,
                    interactions,
                    ..settings
                },
                frame as f32 / 60.,
                Vec2::ZERO,
                &bed,
                if impulse { std::slice::from_ref(&pulse) } else { &[] },
                active,
            );
            let mut encoder = device.create_command_encoder(&Default::default());
            gpu.encode(&mut encoder);
            queue.submit([encoder.finish()]);
        }
        read_field(&device, &queue, &gpu)
    };
    let control = run(&[], false, true, false, false, true);
    let blocked = run(&[wall], false, true, false, false, true);
    let foamy = run(&[wall], true, true, false, false, true);
    let phantom = run(
        &[WaterEvent {
            motion: [0., 1., -1., 0.],
            ..wall
        }],
        true,
        true,
        false,
        false,
        true,
    );
    let removed = run(&[wall], false, true, true, false, true);
    let disabled = run(&[wall], false, false, false, false, false);
    let pier = WaterEvent {
        motion: [0.70710677, 0.70710677, 0., 0.],
        params: [1.5, 2., 0., 0.15],
        ..wall
    };
    let partial = run(&[pier], false, true, false, false, true);
    let still = run(&[pier], false, true, false, false, false);
    let scrolled = run(&[wall], false, true, false, true, true);
    let energy = |field: &[[f32; 4]], right: bool| {
        field
            .iter()
            .enumerate()
            .filter(|(i, _)| !right || i % 128 >= 66)
            .map(|(_, p)| p[0].abs() + p[1].abs())
            .sum::<f32>()
    };
    assert!(energy(&control, true) > 0.001);
    assert_eq!(energy(&blocked, true), 0., "full thin wall closes every face");
    assert_eq!(energy(&scrolled, true), 0., "raster uses new origin before all substeps");
    assert!(
        energy(&partial, true) > 0.0001,
        "partial rotated pier permits diffraction around its ends"
    );
    assert!(
        blocked.iter().zip(&control).any(|(a, b)| (a[0] - b[0]).abs() > 0.00001),
        "wall reflects, not just an unchanged control"
    );
    for (a, b) in blocked.iter().zip(&foamy) {
        assert_eq!(&a[..2], &b[..2], "foam is cosmetic");
    }
    for field in [&phantom, &removed] {
        for (a, b) in field.iter().zip(&control) {
            assert_eq!(&a[..2], &b[..2]);
        }
    }
    for field in [&disabled, &still] {
        assert_eq!(energy(field, false), 0., "stationary occupancy creates no waves");
    }
    for field in [&blocked, &partial, &scrolled] {
        assert!(
            field
                .iter()
                .all(|p| p.iter().all(|v| v.is_finite()) && p[0].abs() <= 0.3 && p[1].abs() <= 2.)
        );
    }
    // A nonzero history makes stale occupancy observable even at dt=0.
    // Seed a constant field, then removal/disable must leave former wall cells
    // untouched rather than clearing their height on the next solver pass.
    let seed = vec![[0x2e66_u16, 0, 0, 0]; 128 * 128]; // half-float ~0.1
    for (case, (contacts, interactions)) in [(&[][..], true), (std::slice::from_ref(&wall), false)].into_iter().enumerate() {
        let ground = WaterGround {
            region: 900 + case as u64,
            ..ground.clone()
        };
        gpu.prepare(&device, &queue, settings, 4., Vec2::ZERO, &ground, &[], &[wall]);
        let mut encoder = device.create_command_encoder(&Default::default());
        gpu.encode(&mut encoder);
        queue.submit([encoder.finish()]);
        queue.write_texture(
            gpu.textures[0].as_image_copy(),
            bytemuck::cast_slice(&seed),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(128 * 8),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: 128,
                height: 128,
                depth_or_array_layers: 1,
            },
        );
        gpu.prepare(
            &device,
            &queue,
            WaterEffects {
                interactions,
                contact_foam: true,
                ..settings
            },
            4.,
            Vec2::ZERO,
            &ground,
            &[],
            contacts,
        );
        let mut encoder = device.create_command_encoder(&Default::default());
        gpu.encode(&mut encoder);
        queue.submit([encoder.finish()]);
        assert!(
            read_field(&device, &queue, &gpu).iter().all(|p| p[0] > 0.09),
            "removed/disabled mask must be empty"
        );
    }
    // Objects on another region's plane, and dry terrain, are not occupied.
    for (bed, obstacle) in [
        (
            ground.clone(),
            WaterEvent {
                params: [20., 2., 1., 0.1],
                ..wall
            },
        ),
        (
            WaterGround {
                heights: vec![[1., 0.]; 4096].into(),
                ..ground.clone()
            },
            wall,
        ),
    ] {
        gpu.prepare(&device, &queue, settings, 5., Vec2::ZERO, &bed, &[], &[obstacle]);
        let mut encoder = device.create_command_encoder(&Default::default());
        gpu.encode(&mut encoder);
        queue.submit([encoder.finish()]);
        // Probe the actual mask directly with the same production read helper.
        let field_view = std::mem::replace(&mut gpu.view, gpu.obstacle_view.clone());
        assert!(
            read_field(&device, &queue, &gpu).iter().all(|p| p[0] == 0.),
            "dry/incompatible plane cannot be occupied"
        );
        gpu.view = field_view;
    }
    // Nonempty masks must allocate/rasterize successfully at every quality.
    for quality in 0..4 {
        let s = WaterEffects { quality, ..settings };
        gpu.prepare(&device, &queue, s, 3., Vec2::ZERO, &ground, &[], &[pier]);
        let mut encoder = device.create_command_encoder(&Default::default());
        gpu.encode(&mut encoder);
        queue.submit([encoder.finish()]);
        assert_eq!(gpu.size, s.resolution());
        assert!(read_field(&device, &queue, &gpu).iter().all(|p| p[0] == 0. && p[1] == 0.));
    }
}

#[test]
fn water_sim_fft_breakers_follow_incident_crests_in_wet_cells() {
    let _gpu = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
        eprintln!("SKIP FFT shore readback: no adapter");
        return;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).expect("shore test device");
    let mut settings = WaterEffects {
        quality: 0,
        experimental_ocean: true,
        micro_amplitude: 0.0,
        crest_foam: false,
        contact_foam: false,
        ..Default::default()
    };
    let mut ground = WaterGround {
        region: 1,
        origin: [-64.; 2],
        extent: 128.,
        heights: (0..4096)
            .map(|i| match i % 64 {
                0..8 => [-16., 0.],
                56..64 => [1., 0.],
                _ => [-0.14, 0.],
            })
            .collect::<Vec<_>>()
            .into(),
        ..Default::default()
    };
    let mut gpu = WaterGpu::new(&device, 128);
    let mut step = |ground: &WaterGround, settings: WaterEffects, time: f32| {
        gpu.prepare(&device, &queue, settings, time, Vec2::ZERO, ground, &[], &[]);
        let mut encoder = device.create_command_encoder(&Default::default());
        gpu.encode(&mut encoder);
        queue.submit([encoder.finish()]);
        read_field(&device, &queue, &gpu)
    };
    let dt = 1.0 / 30.0;
    for (phase, rotation) in [(2.0, 0.0_f32), (8.0, 0.8)] {
        // A fixed FFT phase isolates generation from advection, old history and
        // wall-clock time. Exercise both settled and blended rotated endpoints.
        let mut frame = crate::water_controls::WaveFrame::at(phase).with_amplitudes(1., 0.);
        frame.macro_wave.rotations = [1., 0., rotation.cos(), rotation.sin()];
        frame.macro_wave.state[2] = if rotation == 0.0 { 0.0 } else { 0.6 };
        settings.wave_frame = Some(frame);
        ground.region += 1;
        let reset = step(&ground, settings, 0.);
        assert!(reset.iter().all(|p| p[2] == 0.));
        let generated = step(&ground, settings, dt);
        let mut crests = 0;
        let mut troughs = 0;
        for y in (4..124).step_by(3) {
            for x in (2..126).step_by(3) {
                let p = generated[y * 128 + x];
                assert_eq!([p[0], p[1]], [0., 0.], "foam must not drive height or velocity");
                if x < 12 || x > 115 {
                    assert_eq!(p[2], 0., "deep water and dry land");
                } else if (20..108).contains(&x) {
                    let world = Vec2::new(x as f32 - 63.5, y as f32 - 63.5);
                    // Independent truncated CPU spectrum. Wide margins on
                    // the classified points allow for interpolation differences.
                    let h = crate::ocean::displacement(world, settings, dt).z;
                    if h > 0.10 {
                        assert!(p[2] > 0.10, "crest at {world:?}: h={h} foam={}", p[2]);
                        crests += 1;
                    } else if h < -0.05 {
                        assert_eq!(p[2], 0., "interior trough at {world:?}");
                        troughs += 1;
                    }
                }
            }
        }
        assert!(crests > 5 && troughs > 5, "active controls {crests}/{troughs}");
        eprintln!("FFT shore phase={phase} CPU-confirmed crests={crests} troughs={troughs}");
    }
    settings.wave_frame = None;
    settings.macro_amplitude = 0.0;
    // With the source stopped, shallow foam should survive half a second.
    // Applying shallow velocity damping to foam erased this residual.
    for i in 2..16 {
        step(&ground, settings, i as f32 * dt);
    }
    let residual = step(&ground, settings, 16.0 * dt);
    assert!(residual.iter().any(|p| p[2] > 0.1), "foam survives a receding crest");
    ground.region += 1;
    step(&ground, settings, 0.);
    assert!(
        step(&ground, settings, dt).iter().all(|p| p[2] == 0.),
        "calm water generates no foam"
    );
}

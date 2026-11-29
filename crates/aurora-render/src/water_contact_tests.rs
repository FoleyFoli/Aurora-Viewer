//! The production FFT contact branch admits existing film without creating it.
use super::*;

fn shader() -> String {
    let env = include_str!("shaders/env.wgsl").replace("\r\n", "\n");
    let contact = &env[env.find("fn ocean_object_contact(").expect("contact helper")..env.find("fn water_pixel(").expect("water pixel")];
    let begin = env
        .find("        if(water_fx_on(4u) && d0>0.0 && water_fx_on(2048u)) {")
        .expect("FFT contact branch");
    let end = begin + env[begin..].find("        } else if(water_fx_on(4u)").expect("legacy branch");
    let branch = &env[begin..end];
    let begin = env
        .find("        foam=clamp(foam,0.0,1.0)*smoothstep(0.0,0.06,depth);")
        .expect("foam wet admission");
    let end = begin + env[begin..].find("        let nl=").expect("foam lighting");
    let union = &env[begin..end];
    format!(
        "{contact}\n{}\n{branch}\n}}\n{union}\nresult[id.x]=vec4f(foam,traditional_foam,depth,located);\n}}",
        r#"
struct WaterOut { world_pos:vec3f }
var<private> flags:u32;
var<private> near_weight:f32;
fn water_fx_on(bit:u32)->bool{return (flags&bit)!=0u;}
fn water_contact_near(p:vec2f)->f32{return near_weight;}
@group(0) @binding(0) var<storage,read_write> result:array<vec4f>;
@compute @workgroup_size(1)
fn probe(@builtin(global_invocation_id) id:vec3u){
    let scenario=id.x/64u;let view=id.x%64u;
    let angle=f32(view)*6.28318530718/64.0;
    let axis=vec2f(cos(angle),sin(angle));
    // Exercise all azimuths, changing opaque depth and derivative magnitude,
    // plus every blend between the coarse and fine contact candidate atlases.
    near_weight=f32(view)/63.0;
    flags=2052u;
    let in=WaterOut(vec3f(0.0));let p=in.world_pos.xy;
    var opaque_hit=-vec3f(axis*(0.01+0.02*near_weight),0.02);
    var contact_normal=vec3f(axis,0.0)*exp2(f32(i32(view)-32)*0.25);
    var field=vec4f(0.0,0.0,0.0,1.0);
    var wake=vec4f(0.0,0.0,0.0,near_weight);
    var d0=1.0;var depth=0.5;
    var foam=0.0;var spectral_foam=0.0;
    if(scenario==1u || scenario>=3u){foam=0.2;}
    if(scenario==2u || scenario==3u){spectral_foam=0.3;}
    if(scenario>=4u){depth=0.0;}
    if(scenario==5u){contact_normal=vec3f(0.0,0.0,1.0);}
    if(scenario==6u){opaque_hit=-vec3f(axis,1.0);}
    if(scenario==7u || scenario==9u){field.w=0.0;wake.w=0.0;}
    if(scenario==8u){opaque_hit.z=0.1;}
    if(scenario==9u){depth=0.06;}
    if(scenario==10u){d0=0.0;}
    if(scenario==11u){flags=2048u;}
    let located=ocean_object_contact(in.world_pos-opaque_hit,contact_normal,field.w*(1.0-near_weight)+wake.w);
"#
    )
}

#[test]
fn water_fft_quiet_contact_preserves_existing_film_without_emission_gpu() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("contact GPU adapter");
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).expect("contact GPU device");
    eprintln!("quiet contact GPU {:?}", adapter.get_info());
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("production FFT contact and film union"),
        source: wgpu::ShaderSource::Wgsl(shader().into()),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &module,
        entry_point: Some("probe"),
        compilation_options: Default::default(),
        cache: None,
    });
    let bytes = 12 * 64 * 16;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: bytes,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: bytes,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: output.as_entire_binding(),
        }],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(12 * 64, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, bytes);
    queue.submit([encoder.finish()]);
    readback.map_async(wgpu::MapMode::Read, .., |result| result.expect("map contact probe"));
    device.poll(wgpu::PollType::wait_indefinitely()).expect("contact poll");
    let mapped = readback.get_mapped_range(..).expect("contact output");
    let values = crate::readback::f32x4s(&mapped);
    for (case, rows) in values.chunks_exact(64).enumerate() {
        let expected = [0.0, 0.2, 0.3, 0.3, 0.2, 0.0, 0.0, 0.0, 0.0, 0.2, 0.0, 0.0][case];
        for (view, value) in rows.iter().enumerate() {
            assert!(value.iter().all(|v| v.is_finite()), "case{case}/view{view}: {value:?}");
            assert!(
                (value[0] - expected).abs() < 1e-6,
                "case{case}/view{view}: {value:?}, expected{expected}"
            );
            if case <= 4 {
                assert!(value[3] > 0.999, "fixture must actually locate a waterline: {value:?}");
            }
            if (5..=8).contains(&case) {
                assert_eq!(
                    value[3], 0.0,
                    "flat floor, remote surface, absent proxy and emerged hit are not contacts"
                );
            }
        }
    }
    drop(mapped);
    readback.unmap();

    // Verify the producer separately: the persistent upper field must retain
    // contact occupancy but never accumulate static contact foam in FFT mode.
    let settings = WaterEffects {
        experimental_ocean: true,
        quality: 0,
        macro_amplitude: 0.0,
        micro_amplitude: 0.0,
        shore_foam: false,
        crest_foam: false,
        contact_foam: true,
        ..Default::default()
    };
    let ground = WaterGround {
        region: 700,
        origin: [-16.; 2],
        extent: 32.,
        heights: vec![[-2., 0.]; 4096].into(),
        ..Default::default()
    };
    let contact = WaterEvent {
        position: [0.; 4],
        motion: [1., 0., 0., 0.],
        params: [3., 2., 0., 1.],
    };
    let mut gpu = WaterGpu::new(&device, 128);
    for frame in 0..=120 {
        gpu.prepare(&device, &queue, settings, frame as f32 / 60., Vec2::ZERO, &ground, &[], &[contact]);
        let mut encoder = device.create_command_encoder(&Default::default());
        gpu.encode(&mut encoder);
        queue.submit([encoder.finish()]);
    }
    let field = read_field(&device, &queue, &gpu);
    assert!(
        field.iter().any(|pixel| pixel[3] > 0.9),
        "quiet fixture must have actual contact candidates"
    );
    assert!(
        field.iter().all(|pixel| pixel[2] == 0.0),
        "static FFT contact emitted persistent foam"
    );
}

/// Exercise the live FFT renderer with overlapping actors and a real prepared
/// event buffer. Input records here are explicit stimuli rather than a log of
/// a user's avatar. The three returned rows are actual rendered atlas strips.
#[test]
fn fft_dock_motion_survives_foam_off_and_shares_boat_particle_budget_gpu() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("contact GPU adapter");
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).expect("GPU device");
    let base = WaterEffects {
        experimental_ocean: true,
        waves: true,
        shoreward_waves: true,
        macro_amplitude: 2.0,
        micro_amplitude: 1.0,
        quality: 0,
        particle_budget: 20,
        shore_foam: false,
        crest_foam: false,
        ..Default::default()
    };
    let size = base.resolution();
    let ground = WaterGround {
        region: 7,
        origin: [-64.0; 2],
        extent: 128.0,
        heights: vec![[-3.0, 0.0]; 4096].into(),
        ..Default::default()
    };
    let ev = |x: f32, y, z, kind, radius, velocity, tail| WaterEvent {
        position: [x, y, z, 1.0],
        motion: velocity,
        params: [radius, kind, 0.0, tail],
    };
    let events = [
        ev(-1.5, 0., 0., 8., 0.16, [0.05, 0., -1.5, 0.65], 1.),   // left foot
        ev(0.6, 0.3, 0., 4., 0.18, [1.4, -0.3, 0.1, 0.12], 0.28), // hand sweep
        ev(2.5, 2.5, 0., 6., 0.75, [0.0, 0., -3., 1.1], 0.),      // rigid entry
        ev(-1.5, 0., 0., 7., 0.16, [0.05, 0., -1.5, 0.65], 1.),   // foot spray
        ev(-1.3, 1., -0.2, 1., 0.06, [0.1, 0., 0., 0.18], 0.),    // bubbles
        ev(7., -4., 0., 9., 1.1, [4., 0., 3., 0.24], 0.75),       // boat
        ev(7., -3.2, 0., 10., 1.1, [1., 0., 1., 0.7], 0.8),       // attached sheet
    ];
    let run = |s: WaterEffects| {
        let mut gpu = WaterGpu::new(&device, size);
        for i in 0..=9 {
            let time = 0.975 + i as f32 / 30.0;
            let records: &[WaterEvent] = if i == 0 { &[] } else { &events };
            gpu.prepare(&device, &queue, s, time, Vec2::ZERO, &ground, records, &[]);
            let mut enc = device.create_command_encoder(&Default::default());
            gpu.encode(&mut enc);
            queue.submit(Some(enc.finish()));
        }
        assert_eq!(gpu.ordinary_particles, 8, "separate foot spray and bubble emitters");
        let hull_count = gpu.particles - gpu.ordinary_particles;
        assert_eq!(hull_count, if s.vessel_foam { 4 } else { 0 });
        assert!(hull_count == 0 || gpu.first_vessel_particle >= gpu.ordinary_particles);
        assert!(gpu.particles <= s.particle_budget);
        assert_ne!(gpu.flags & IMPULSE_FIELD_ACTIVE, 0);
        assert_ne!(gpu.flags & FINE_CONTACT_ACTIVE, 0);
        assert_ne!(gpu.flags & VESSEL_FIELD_ACTIVE, 0);
        read_atlas_rows(&device, &queue, &gpu, 0, 3)
    };
    let bare = run(WaterEffects {
        contact_foam: false,
        vessel_foam: false,
        ..base
    });
    let covered = run(base);
    assert!(bare.iter().chain(&covered).flatten().all(|x| x.is_finite()));
    let strip = (size * size) as usize;
    for (row, channel) in [(0, 0), (1, 2), (2, 2)] {
        let samples = row * strip..(row + 1) * strip;
        let peak = bare[samples.clone()].iter().map(|p| p[channel].abs()).fold(0.0, f32::max);
        eprintln!("FFT mixed dock local maximum in strip {row}: {peak:.6} m");
        assert!(peak > 0.001, "missing visible-scale displacement in strip {row}");
        for (a, b) in bare[samples.clone()].iter().zip(&covered[samples]) {
            assert_eq!(a[channel], b[channel], "foam changed height at strip {row}");
            assert_eq!(a[if row == 0 { 2 } else { 3 }], 0.0, "foam disabled in strip {row}");
        }
    }
    let fore = |a: [f32; 4]| a[2].abs() > 0.0003 && a[0].abs() + a[1].abs() > 0.004;
    for (center_x, center_y) in [(-1.5, 0.0), (0.6, 0.3)] {
        assert!(
            bare[strip..2 * strip].iter().enumerate().any(|(i, p)| {
                let position = Vec2::new((i % size as usize) as f32 + 0.5, (i / size as usize) as f32 + 0.5) * (32.0 / size as f32)
                    - Vec2::splat(16.0);
                position.distance(Vec2::new(center_x, center_y)) < 0.8 && fore(*p)
            }),
            "expected a local signed front around each separate contact"
        );
    }
    if let Some(dir) = std::env::var_os("AURORA_DOCK_ATLAS_OUTPUT") {
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, pixels) in [("bare", bare), ("covered", covered)] {
            std::fs::write(dir.join(format!("{name}.rgba32f")), bytemuck::cast_slice(&pixels)).unwrap();
        }
    }
}

#[test]
fn fft_piling_front_splits_and_travels_with_all_foam_off() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("piling GPU");
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).expect("device");
    let settings = WaterEffects {
        experimental_ocean: true,
        waves: true,
        macro_amplitude: 2.0,
        micro_amplitude: 1.0,
        shore_foam: false,
        crest_foam: false,
        contact_foam: false,
        vessel_foam: false,
        ..Default::default()
    };
    let size = settings.resolution();
    let mut gpu = WaterGpu::new(&device, size);
    let mut ground = WaterGround {
        region: 387,
        origin: [-80.; 2],
        extent: 160.,
        heights: vec![[17.5, 20.]; 4096].into(),
        ..Default::default()
    };
    let event = WaterEvent {
        position: [0., 0., 20., 1.0],
        motion: [1., 0., 1.05, 0.0272],
        params: [0.16, 12., 20., 0.16],
    };
    let mut capture = |age: f32, ground: &WaterGround| {
        gpu.prepare(&device, &queue, settings, 1. + age, Vec2::ZERO, ground, &[event], &[]);
        let mut encoder = device.create_command_encoder(&Default::default());
        gpu.encode(&mut encoder);
        queue.submit([encoder.finish()]);
        read_atlas_rows(&device, &queue, &gpu, 1, 1)
    };
    let mut distances = Vec::new();
    for age in [0.28, 0.58, 0.88] {
        let pixels = capture(age, &ground);
        let mut peak = [(0f32, Vec2::ZERO); 2];
        for (i, v) in pixels.iter().enumerate() {
            let p = (Vec2::new((i % size as usize) as f32 + 0.5, (i / size as usize) as f32 + 0.5) * 32. / size as f32) - Vec2::splat(16.);
            assert!(v.iter().all(|x| x.is_finite()));
            assert_eq!(v[3], 0.);
            if p.length() > 2.9 {
                assert_eq!(v[2], 0.);
            }
            let side = usize::from(p.y > 0.);
            if v[2] > peak[side].0 {
                peak[side] = (v[2], p);
            }
        }
        for (h, _) in peak {
            assert!(h > 0.00010, "age {age} peak {peak:?}");
        }
        assert!((peak[0].0 - peak[1].0).abs() < 0.00015);
        assert!(peak[0].1.y < 0. && peak[1].1.y > 0.);
        distances.push(peak[0].1);
        eprintln!("piling age={age} left={:?} right={:?}", peak[0], peak[1]);
    }
    // The crest has moved a visible fraction of a metre relative to the post.
    assert!(distances[0].distance(distances[2]) > 0.23);
    assert!(capture(2.05, &ground).iter().all(|p| p.iter().all(|x| *x == 0.0)));
    ground.heights = vec![[21., 20.]; 4096].into();
    assert!(capture(0.3, &ground).iter().all(|p| p.iter().all(|x| *x == 0.0)));
}

#[test]
fn fft_entry_has_compression_and_drawdown_across_subcell_translations_gpu() {
    let _lock = crate::test_gpu::lock();
    let adapter = pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default())).expect("entry GPU adapter");
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).expect("GPU device");
    let settings = WaterEffects {
        experimental_ocean: true, quality: 0, contact_foam: false, crest_foam: false, shore_foam: false,
        ..Default::default()
    };
    let mut ground = WaterGround {
        region: 47, origin: [-64.;2], extent: 128., heights: vec![[-6.,0.];4096].into(), ..Default::default()
    };
    let mut gpu = WaterGpu::new(&device, settings.resolution());
    for radius in [0.24, 0.75, 1.4] {
        let mut extremes = [f32::MAX,0.0f32];
        for dx in [0.,0.25,0.5] {
            for dy in [0.,0.25,0.5] {
                ground.region += 1;
                let impact = WaterEvent {
                    position: [0.5+dx,0.5+dy,-0.22,0.015],
                    motion: [0.,0.,-3.,1.], params:[radius,6.,0.,0.],
                };
                for (time,records) in [(0.0,&[][..]),(0.03,std::slice::from_ref(&impact))] {
                    gpu.prepare(&device,&queue,settings,time,Vec2::ZERO,&ground,records,&[]);
                    let mut commands=device.create_command_encoder(&Default::default());
                    gpu.encode(&mut commands);
                    queue.submit([commands.finish()]);
                }
                let pixels=read_field(&device,&queue,&gpu);
                let positive = pixels.iter().map(|p| p[1].max(0.0)).sum::<f32>();
                let negative = pixels.iter().map(|p| (-p[1]).max(0.0)).sum::<f32>();
                assert!(positive>0.001 && negative>0.001,"missing compression or drawdown at {dx},{dy}");
                assert!((positive-negative).abs()<0.002*(positive+negative),
                    "net velocity injected at {dx},{dy}, {positive} vs {negative}");
                let norm = pixels.iter().map(|p| p[1]*p[1]).sum::<f32>().sqrt();
                extremes=[extremes[0].min(norm),extremes[1].max(norm)];
            }
        }
        eprintln!("FFT {radius}m entry subcell velocity norm range: {extremes:?}");
        assert!(extremes[0]>0.75*extremes[1],"severe sub-texel position alias at {radius}m");
    }
}

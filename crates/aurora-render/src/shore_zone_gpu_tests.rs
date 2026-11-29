//! Surf-zone modulation on the same coastal water vertices and optical normals used in the scene.
use wgpu::util::DeviceExt;

#[test]
fn local_surf_profiles_change_the_actual_water_vertex_and_normal_gpu() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    let env = include_str!("shaders/env.wgsl");
    let vertex = &env[env.find("struct WaterOut {").unwrap()..env.find("@vertex\nfn vs_water(").unwrap()];
    let shader = format!(
        "{}\n{}\n{}\n{}\n{}",
        r#"
struct Family { rotations:vec4<f32>, state:vec4<f32> }
struct Wave { macro_wave:Family, micro_wave:Family }
struct Fx { area:vec4<f32>, caustic_center:vec4<f32>, wave_frame:Wave,ocean_compare:vec4<f32> }
struct Frame { camera_pos:vec4<f32>,view_proj:mat4x4<f32> }
struct Record {model:mat4x4<f32>,flags:vec4<u32>,mat_uv:vec4<f32>,legacy:vec4<f32>}
struct VsIn {instance:u32,pos:vec3<f32>,uv:vec2<f32>}
var<private> water_fx:Fx;var<private> frame:Frame;var<private> records:array<Record,1>;

@group(0) @binding(0) var water_ground:texture_2d<f32>;
@group(0) @binding(1) var<storage,read> ocean_field:array<vec4<f32>>;
@group(0) @binding(2) var<storage,read_write> result:array<vec4<f32>>;
@group(0) @binding(3) var<uniform> step:vec4<u32>;
fn ocean_support_load(i:u32)->vec2<f32>{return vec2<f32>(0.0);}
fn water_fx_on(bit:u32)->bool{return true;}
fn water_fx_wave(p:vec2<f32>,h:f32)->vec3<f32>{return vec3<f32>(0.0);}
fn vessel_wave(p:vec2<f32>,h:f32)->vec4<f32>{return vec4<f32>(0.0);}
"#,
        crate::ocean_test_kernel(),
        include_str!("shaders/ocean_distant.wgsl"),
        vertex,
        r#"
@compute @workgroup_size(16)
fn sample(@builtin(global_invocation_id) id:vec3<u32>){
 let extreme=step.x>=7u;
 let t=select(f32(id.x)*0.14,f32(id.x/192u)*0.11,extreme);
 let p=vec2<f32>(select(257.,224.+f32(id.x%192u)*0.25,extreme),252.);
 water_fx.area=vec4<f32>(128.,128.,256.,0.);
 water_fx.caustic_center=vec4<f32>(256.,252.,bitcast<f32>(step.y),1.);
 water_fx.wave_frame=Wave(Family(vec4<f32>(1.,0.,1.,0.),vec4<f32>(t,select(1.,2.,extreme),0.,1.)),
                          Family(vec4<f32>(1.,0.,1.,0.),vec4<f32>(t,0.,0.,1.)));
 frame.camera_pos=vec4<f32>(256.,252.,24.,0.);
 let identity=mat4x4<f32>(vec4<f32>(1.,0.,0.,0.),vec4<f32>(0.,1.,0.,0.),vec4<f32>(0.,0.,1.,0.),vec4<f32>(0.,0.,0.,1.));
 frame.view_proj=identity;records[0].model=identity;
 let v=water_vertex(VsIn(0u,vec3<f32>(p,20.),vec2<f32>(0.5)));
 if(extreme){
   result[step.z+id.x]=vec4<f32>(v.world_pos.z-20.-(v.world_pos.x-256.)/80.,0.,0.,0.);
   return;
 }
 let n=ocean_visible_optical_normal(p,20.,0.1);
 let left=water_vertex(VsIn(0u,vec3<f32>(p-vec2<f32>(0.,0.02),20.),vec2<f32>(0.5)));
 let right=water_vertex(VsIn(0u,vec3<f32>(p+vec2<f32>(0.,0.02),20.),vec2<f32>(0.5)));
 result[step.z+id.x]=vec4<f32>(v.world_pos.z-20.,dot(n,(right.world_pos-left.world_pos)/0.04),-n.y/n.z,v.world_pos.x-p.x);
}
"#
    );
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("local zone on the actual water mesh"),
        source: wgpu::ShaderSource::Wgsl(shader.into()),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &module,
        entry_point: Some("sample"),
        compilation_options: Default::default(),
        cache: None,
    });
    use crate::shore_zones::{Zone, Zones};
    use glam::Vec2;
    const SIDE: usize = crate::shoreward::SIDE;
    const FRAMES: usize = 96;
    let bed = |x: f32| 20. + (x - 256.) / 32.;
    let heights: Vec<_> = (0..SIDE * SIDE).map(|i| [bed(((i % SIDE) as f32 + 0.5) * 4.), 20.]).collect();
    let chart = std::sync::Arc::new(crate::shoreward::chart(Vec2::ZERO, &heights, &vec![true; SIDE * SIDE], &[]));
    let local: Vec<_> = (0..4096).map(|i| [bed(128. + ((i % 64) as f32 + 0.5) * 4.), 20.]).collect();
    let mut atlas = vec![[0.; 4]; SIDE * 65];
    for (y, row) in crate::water_effects::ocean_ground_upload(&local).chunks(64).enumerate() {
        atlas[y * SIDE..y * SIDE + 64].copy_from_slice(row);
    }
    atlas[64 * SIDE] = [0., 0., 512., 1.];
    atlas.extend_from_slice(&chart.cells);
    let zone = Zone {
        center: Vec2::new(256., 248.),
        half_size: Vec2::new(24., 18.),
        travel: Vec2::X,
        gain: 2.,
        spill: 1.,
        level: 20.,
    };
    let quiet = Zone {
        gain: 0.,
        spill: 0.,
        ..zone
    };
    let mut variants = vec![Zones::default(); 7];
    variants[1].push(quiet);
    variants[2].push(zone);
    variants[3].push(Zone {
        travel: Vec2::new(0.6, 0.8),
        ..zone
    });
    variants[4].push(zone);
    variants[4].push(quiet);
    variants[5].push(Zone { level: 22., ..zone });
    for i in 0..7 {
        variants[6].push(Zone {
            center: Vec2::new(50. * i as f32, 32.),
            ..zone
        });
    }
    variants[6].push(zone);
    // A high-energy short train can pull a dry trench across the otherwise
    // connected water. Include the actual maximum settings and a 1:80 beach.
    let mut strongest = Zones::default();
    strongest.push(Zone {
        center: Vec2::new(256., 252.),
        travel: Vec2::new(0.75, 0.6614378),
        gain: 3.,
        ..zone
    });
    // The normal live length and the transition to short waves both matter:
    // the envelope and carrier must share their run-up head at maximum gain.
    const STRONG_LENGTHS: [f32; 3] = [0.5, 0.75, 1.0];
    variants.extend(std::iter::repeat_n(strongest, STRONG_LENGTHS.len()));
    const POSITIONS: usize = 192;
    const STRONG_FRAMES: usize = 160;
    let size = ((7 * FRAMES + STRONG_LENGTHS.len() * POSITIONS * STRONG_FRAMES) * 16) as u64;
    let buffer = |size, usage| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size,
            usage,
            mapped_at_creation: false,
        })
    };
    let result = buffer(size, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
    let read = buffer(
        crate::readback::readback_size(size),
        wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
    );
    let step = buffer(16, wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST);
    let spectrum = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 6 * 128 * 128 * 16,
        usage: wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    });
    for (i, zones) in variants.iter().enumerate() {
        let extreme = i >= 7;
        if i == 7 {
            let shallow = |x: f32| [20. + (x - 256.) / 80., 20.];
            let cells: Vec<_> = (0..SIDE * SIDE).map(|j| shallow(((j % SIDE) as f32 + 0.5) * 4.)).collect();
            let chart = crate::shoreward::chart(Vec2::ZERO, &cells, &vec![true; SIDE * SIDE], &[]);
            atlas[65 * SIDE..].copy_from_slice(&chart.cells);
            let inner: Vec<_> = (0..4096).map(|j| shallow(128. + ((j % 64) as f32 + 0.5) * 4.)).collect();
            for (y, row) in crate::water_effects::ocean_ground_upload(&inner).chunks(64).enumerate() {
                atlas[y * SIDE..y * SIDE + 64].copy_from_slice(row);
            }
        }
        let header = zones.header();
        atlas[64 * SIDE + 3..64 * SIDE + 3 + header.len()].copy_from_slice(&header);
        let tex = device.create_texture_with_data(
            &queue,
            &wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width: SIDE as u32,
                    height: SIDE as u32 + 65,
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
            bytemuck::cast_slice(&atlas),
        );
        let view = tex.create_view(&Default::default());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: spectrum.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: result.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: step.as_entire_binding(),
                },
            ],
        });
        let (length, offset) = if extreme {
            (STRONG_LENGTHS[i - 7], 7 * FRAMES + (i - 7) * POSITIONS * STRONG_FRAMES)
        } else {
            (1.0, i * FRAMES)
        };
        queue.write_buffer(&step, 0, bytemuck::cast_slice(&[i as u32, length.to_bits(), offset as u32, 0]));
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &group, &[]);
            let samples = if extreme { POSITIONS * STRONG_FRAMES } else { FRAMES };
            pass.dispatch_workgroups(samples as u32 / 16, 1, 1);
        }
        if i + 1 == variants.len() {
            encoder.copy_buffer_to_buffer(&result, 0, &read, 0, size);
        }
        queue.submit([encoder.finish()]);
    }
    read.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let data = crate::readback::f32x4s(&read.get_mapped_range(..).unwrap());
    let (regular, extreme) = data.split_at(7 * FRAMES);
    for (sample_index, transect) in extreme.chunks_exact(POSITIONS).enumerate() {
        let length = STRONG_LENGTHS[sample_index / STRONG_FRAMES];
        let tick = sample_index % STRONG_FRAMES;
        let first_dry = transect.iter().position(|v| v[0] < -0.005).expect("dry upper bank");
        assert!(
            !transect[first_dry..].iter().any(|v| v[0] > 0.005),
            "detached active water behind dry sand, maximum surf length {length} frame {tick}"
        );
    }
    let series: Vec<_> = regular.chunks_exact(FRAMES).collect();
    let rms = |row: &[[f32; 4]]| (row.iter().map(|v| v[0] * v[0]).sum::<f32>() / FRAMES as f32).sqrt();
    assert!(rms(series[0]) > 0.012);
    assert!(rms(series[2]) > 1.5 * rms(series[0]));
    assert!(rms(series[1]) < 0.0002 && rms(series[4]) < 0.0002, "shelter and overlap");
    assert_eq!(series[0], series[5], "other water plane");
    assert_eq!(series[2], series[6], "eight zones with seven outside the probe");
    assert!(
        series[2]
            .iter()
            .zip(series[3])
            .any(|(a, b)| (a[0] - b[0]).abs() > 0.025 && (a[2] - b[2]).abs() > 0.005),
        "rotated surf changes the actual crest and its normal"
    );
    assert!(
        regular.iter().all(|v| v[1].abs() < 0.001 && v[3] == 0.),
        "finite difference optical/geometry normal or horizontal movement"
    );
    let wavelength = crate::WaterEffects {
        experimental_ocean: true,
        shoreward_waves: true,
        micro_amplitude: 0.,
        ..Default::default()
    };
    let mut worst = 0.0_f32;
    for (i, zones) in variants.into_iter().take(7).enumerate() {
        let mut observed = chart.frame(std::time::Instant::now());
        observed.zones = zones;
        let ground = crate::WaterGround {
            shoreward_controls: Some(observed),
            origin: [128., 128.],
            extent: 256.,
            heights: local.clone().into(),
            ..Default::default()
        };
        for (tick, v) in series[i].iter().enumerate().step_by(7) {
            let time = tick as f32 * 0.14;
            let mut wave = wavelength.resolved_wave_frame(time);
            wave.macro_wave.rotations = [1., 0., 1., 0.];
            wave.macro_wave.state = [time, 1., 0., 1.];
            let settings = crate::WaterEffects {
                wave_frame: Some(wave),
                ..wavelength
            };
            let cpu = crate::shoreward::visual_level(&ground, Vec2::new(256., 252.), Vec2::new(257., 252.), 20., time, settings).unwrap();
            worst = worst.max((cpu - 20. - v[0]).abs());
        }
    }
    eprintln!(
        "Water vertex at 1m inland | auto RMS {:.5}m, sheltered {:.5}m, spilling {:.5}m; max CPU/GPU difference {:.6}m",
        rms(series[0]),
        rms(series[1]),
        rms(series[2]),
        worst
    );
    assert!(worst < 0.0003, "CPU visual contact and GPU geometry {worst}");
}

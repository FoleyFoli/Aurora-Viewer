//! Vertex/optical regression for a gradual, shallow shelf on each side of a sandbar.
//! Drive the real GPU FFT through time and measure the final water vertices.
use wgpu::util::DeviceExt;

#[test]
fn surveyed_wet_shelf_carries_shoreward_vertices_and_normals_gpu() {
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
var<private> enabled:bool;
@group(0) @binding(0) var water_ground:texture_2d<f32>;
@group(0) @binding(1) var<storage,read> ocean_field:array<vec4<f32>>;
@group(0) @binding(2) var<storage,read_write> result:array<vec4<f32>>;
@group(0) @binding(3) var<uniform> step:vec4<u32>;
fn ocean_support_load(i:u32)->vec2<f32>{return vec2<f32>(0.0);}
fn water_fx_on(bit:u32)->bool{return bit!=16384u || enabled;}
fn water_fx_wave(p:vec2<f32>,h:f32)->vec3<f32>{return vec3<f32>(0.0);}
// No vessel contacts in this exposed-shelf fixture.
fn vessel_wave(p:vec2<f32>,h:f32)->vec4<f32>{return vec4<f32>(0.0);}
"#,
        crate::ocean_test_kernel(),
        include_str!("shaders/ocean_distant.wgsl"),
        vertex,
        r#"
@compute @workgroup_size(16)
fn sample(@builtin(global_invocation_id) id:vec3<u32>){
 let t=f32(step.x)*0.37;
 let sign=select(-1.0,1.0,(id.x&1u)!=0u);
 let depth_offset=array<f32,4>(-3.,6.,10.,18.)[(id.x/2u)%4u];
 let p=vec2<f32>(sign*(72.+depth_offset),100.);
 enabled=id.x<8u;
 water_fx.area=vec4<f32>(-128.,-28.,256.,0.);
 water_fx.caustic_center=vec4<f32>(0.,100.,1.,1.);
 water_fx.wave_frame=Wave(Family(vec4<f32>(1.,0.,1.,0.),vec4<f32>(t,1.,0.,0.)),
                           Family(vec4<f32>(1.,0.,1.,0.),vec4<f32>(t,0.,0.,0.)));
 frame.camera_pos=vec4<f32>(p.x,80.,24.,0.);
 let identity=mat4x4<f32>(vec4<f32>(1.,0.,0.,0.),vec4<f32>(0.,1.,0.,0.),vec4<f32>(0.,0.,1.,0.),vec4<f32>(0.,0.,0.,1.));
 frame.view_proj=identity;records[0].model=identity;
 let v=water_vertex(VsIn(0u,vec3<f32>(p,20.),vec2<f32>(0.5)));
 let n=ocean_visible_optical_normal(v.ocean_source_xy.xy,v.level,0.1);
 let left=water_vertex(VsIn(0u,vec3<f32>(p-vec2<f32>(0.02,0.),20.),vec2<f32>(0.5)));
 let right=water_vertex(VsIn(0u,vec3<f32>(p+vec2<f32>(0.02,0.),20.),vec2<f32>(0.5)));
 // Compare the lighting normal with the finite-difference tangent to actual
 // displaced vertices. This includes horizontal FFT chop.
 let tangent=(right.world_pos-left.world_pos)/0.04;
 result[step.x*16u+id.x]=vec4<f32>(v.world_pos.z-v.level,-n.x/n.z,dot(n,tangent),v.world_pos.x-p.x);
}
"#
    );
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("wet shelf vertex and optics"),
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
    const SIDE: usize = crate::shoreward::SIDE;
    let bed = |x: f32| 20. - (x.abs() - 72.) * 0.09;
    let heights: Vec<_> = (0..SIDE * SIDE)
        .map(|i| [bed(-256. + ((i % SIDE) as f32 + 0.5) * 4.), 20.])
        .collect();
    let chart = crate::shoreward::chart(glam::Vec2::new(-256., -128.), &heights, &vec![true; SIDE * SIDE], &[]);
    assert!(chart.active);
    let local: Vec<_> = (0..4096).map(|i| [bed(-128. + ((i % 64) as f32 + 0.5) * 4.), 20.]).collect();
    let mut atlas = vec![[0.; 4]; SIDE * 65];
    for (y, row) in crate::water_effects::ocean_ground_upload(&local).chunks(64).enumerate() {
        atlas[y * SIDE..y * SIDE + 64].copy_from_slice(row);
    }
    atlas[64 * SIDE] = [chart.origin.x, chart.origin.y, chart.extent, 1.];
    atlas.extend(chart.cells);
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
    const FRAMES: usize = 48;
    let size = (16 * 16 * FRAMES) as u64;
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
    let mut ocean = crate::ocean::OceanGpu::new(&device);
    let settings = crate::WaterEffects {
        experimental_ocean: true,
        shoreward_waves: true,
        micro_amplitude: 0.,
        ..Default::default()
    };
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
                resource: ocean.buffer.as_entire_binding(),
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
    for tick in 0..FRAMES {
        ocean.prepare(&queue, settings, tick as f32 * 0.37);
        queue.write_buffer(&step, 0, bytemuck::cast_slice(&[tick as u32, 0, 0, 0]));
        let mut encoder = device.create_command_encoder(&Default::default());
        ocean.encode(&mut encoder);
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(1, 1, 1);
        }
        if tick == FRAMES - 1 {
            encoder.copy_buffer_to_buffer(&result, 0, &read, 0, size);
        }
        queue.submit([encoder.finish()]);
    }
    read.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let data = crate::readback::f32x4s(&read.get_mapped_range(..).unwrap());
    for i in 0..8 {
        let row: Vec<_> = data.chunks_exact(16).map(|v| v[i]).collect();
        let rms = (row.iter().map(|v| v[0] * v[0]).sum::<f32>() / FRAMES as f32).sqrt();
        let sign = if i % 2 == 0 { 1. } else { -1. };
        let signed_flux = row.windows(3).map(|a| -sign * (a[2][0] - a[0][0]) * a[1][1]).sum::<f32>();
        let error = row.iter().map(|v| v[2].abs()).fold(0., f32::max);
        eprintln!(
            "shelf offset {} side {sign:+}: vertical RMS {rms:.5}m, inward flux {signed_flux:.6}, tangent residual {error:.6}",
            [-3, 6, 10, 18][i / 2]
        );
        assert!(error < 0.001, "vertex/optics disagree");
        if i < 2 {
            // A triangle can move vertically below a raised, dry shelf. It
            // must stay behind the true bed and contribute no horizontal chop.
            let dry_floor = bed(72. - 3.);
            assert!(row.iter().all(|v| 20. + v[0] < dry_floor && v[3] == 0.), "raised shelf must stay dry");
            assert!(rms > 0.005, "the same wave surface must continue under the bank");
        } else if i >= 4 {
            assert!(rms > 0.008 && signed_flux > 0.00001, "missing incoming motion at a wet shelf");
        }
        // The extra vertical degree of freedom must not introduce a new
        // horizontal motion on a slope or push a trough through the ground.
        let p = 72. + [-3., 6., 10., 18.][i / 2];
        for v in row {
            if i >= 2 {
                assert!(20. + v[0] > bed(p - sign * v[3]), "submerged trough");
            }
        }
    }
}

//! The optical fine band keeps metric scale and transfers filtered slope power.
use wgpu::util::DeviceExt;

fn probe_shader() -> String {
    let source = include_str!("shaders/ocean_distant.wgsl");
    let moments = &source[source.find("fn ocean_ripple_endpoint(").unwrap()..source.find("fn ocean_wind_moments(").unwrap()];
    let filter = &source[source.find("fn ocean_fine_pixel(").unwrap()..source.find("fn ocean_spectral_surface(").unwrap()];
    format!(
        "{}\n{moments}\n{filter}\n{}",
        r#"
struct Family { rotations:vec4f, state:vec4f }
struct Wave { micro_wave:Family }
struct Fx { wave_frame:Wave }
struct OceanWind { tangents:mat2x3f, variance:f32 }
var<private> water_fx:Fx;
var<private> waves:bool;
@group(0) @binding(0) var ocean_spectral:texture_2d_array<f32>;
@group(0) @binding(1) var ocean_spectral_sampler:sampler;
@group(0) @binding(2) var<storage,read_write> output:array<vec4f>;
fn water_fx_on(bit:u32)->bool{return waves;}
fn ocean_rotate(p:vec2f,r:vec2f)->vec2f{return vec2f(r.x*p.x-r.y*p.y,r.y*p.x+r.x*p.y);}
"#,
        r#"
@compute @workgroup_size(1)
fn main(@builtin(global_invocation_id) id:vec3u){
    let c=id.x;
    waves=c!=7u;
    water_fx.wave_frame.micro_wave=Family(vec4f(1.0,0.0,1.0,0.0),vec4f(0.0,1.0,0.0,0.0));
    if(c==8u){water_fx.wave_frame.micro_wave.state.y=0.0;}
    var axes=vec2f(0.001);
    if(c==1u || c==16u || c==17u){axes=vec2f(0.03125);}
    if(c==2u || c==5u || c==6u || c==7u || c==8u){axes=vec2f(0.125);}
    if(c==3u || c==4u){axes=vec2f(0.06,0.004);}
    if(c==18u){axes=vec2f(0.004,0.06);}
    if(c==9u || c==10u || c==11u){axes=vec2f(4.0);}
    if(c==12u){axes=vec2f(0.03125-0.000001);}
    if(c==13u){axes=vec2f(0.03125+0.000001);}
    if(c==14u){axes=vec2f(2.0-0.00001);}
    if(c==15u){axes=vec2f(2.0+0.00001);}
    if(c==10u){water_fx.wave_frame.micro_wave.rotations=vec4f(cos(0.8),sin(0.8),1.0,0.0);}
    if(c==11u){
        water_fx.wave_frame.micro_wave.rotations=vec4f(1.0,0.0,cos(1.1),sin(1.1));
        water_fx.wave_frame.micro_wave.state.z=0.5;
    }
    var jx=vec2f(axes.x,0.0);var jy=vec2f(0.0,axes.y);
    if(c==4u){
        // Rotate the screen basis, preserving the identical world footprint.
        let x=jx;let y=jy;
        jx=x*cos(1.27)+y*sin(1.27);jy=-x*sin(1.27)+y*cos(1.27);
    }
    var wet=1.0;
    if(c==5u){wet=0.4;}
    if(c==6u){wet=0.0;}
    var sum=vec4f(0.0);var first=vec4f(0.0);var horizontal=0.0;
    for(var i=0u;i<8u;i++){
        var p=vec2f(f32(i)/64.0,0.0);
        if(c==16u){p-=vec2f(2.0);}
        if(c==17u){p+=vec2f(512.0);}
        let fine=ocean_fine_pixel(p,jx,jy,wet);
        let slope=vec2f(fine.tangents[0].z,fine.tangents[1].z);
        sum+=vec4f(slope*cos(f32(i)*0.7853981633974483),dot(slope,slope),fine.variance);
        horizontal+=dot(abs(fine.tangents[0].xy)+abs(fine.tangents[1].xy),vec2f(1.0));
        if(i==0u){first=vec4f(slope,fine.variance,0.0);}
    }
    output[c*2u]=sum/8.0;
    output[c*2u+1u]=vec4f(first.xyz,horizontal);
}
"#
    )
}

#[test]
fn water_ocean_fine_filter_preserves_scale_energy_and_camera_roll_gpu() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    eprintln!("fine ripple filter GPU {:?}", adapter.get_info());

    // A single Fourier mode with a known physical wavelength (about 12.3 cm).
    // Its derivative and second moment have a closed-form reference, independent
    // of the production FFT/mipmap/filter implementation.
    let kx = std::f32::consts::TAU * 16.0 / 128.0;
    let ky = std::f32::consts::TAU * 3.0 / 128.0;
    let amplitude = 0.001;
    let mut field = vec![[0.0f32; 4]; 7 * 16384];
    for i in 0..16384 {
        field[6 * 16384 + i][0] = amplitude * (kx * (i % 128) as f32 + ky * (i / 128) as f32).sin();
    }
    let input = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("single fine sinusoid"),
        contents: bytemuck::cast_slice(&field),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let params = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&[1.0f32, 0., 1., 0., 0., 1., 0., 0., 1., 0., 1., 0., 0., 1., 0., 0., 1., 1., 0., 0.]),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    let mut spectral = crate::ocean_spectral::Spectral::new(&device, &input, &params);
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("production fine optical filter probe"),
        source: wgpu::ShaderSource::Wgsl(probe_shader().into()),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &shader,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let size = 19 * 2 * 16;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 2 * size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&spectral.view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&spectral.sampler),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: output.as_entire_binding(),
            },
        ],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    for (case, broad_enabled) in [false, true].into_iter().enumerate() {
        spectral.enabled = broad_enabled;
        spectral.encode(&mut encoder);
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(19, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&output, 0, &read, case as u64 * size, size);
    }
    queue.submit([encoder.finish()]);
    read.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let map = read.get_mapped_range(..).unwrap();
    let result = crate::readback::f32x4s(&map);

    // Integer-lattice cubic reconstruction differentiates sin(k*i) with
    // sin(k)/spacing and smooths the orthogonal axis by (2+cos(k))/3.
    let dx = amplitude * 64.0 * kx.sin() * (2.0 + ky.cos()) / 3.0;
    let dy = amplitude * 64.0 * ky.sin() * (2.0 + kx.cos()) / 3.0;
    let reference = 0.5 * (dx * dx + dy * dy);
    assert!(reference > 1e-4);
    assert!(result.iter().flatten().all(|v| v.is_finite()));
    for rows in result.chunks_exact(38) {
        let energy = |i: usize| rows[2 * i][2] + rows[2 * i][3];
        for i in [0, 1, 2, 3, 4, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18] {
            assert!(
                (energy(i) / reference - 1.0).abs() < 0.025,
                "case{i}: energy={} reference={reference}",
                energy(i)
            );
            assert!(rows[2 * i][3] >= 0.0, "case{i}: negative variance");
            assert_eq!(rows[2 * i + 1][3], 0.0, "fine ripples must not add horizontal chop");
        }
        let near = rows[0];
        assert!((near[0] / (0.5 * dx) - 1.0).abs() < 0.005);
        assert!((near[1] / (0.5 * dy) - 1.0).abs() < 0.005);
        assert_eq!(near[3], 0.0, "resolved ripple does not also blur reflections");
        let far = rows[18];
        assert!(far[2] < reference * 1e-5 && far[3] > reference * 0.98);
        for (a, b) in [(3, 4), (1, 16), (1, 17), (12, 13), (14, 15)] {
            for component in 0..4 {
                assert!(
                    (rows[2 * a][component] - rows[2 * b][component]).abs() < 1e-5,
                    "continuous metric footprint: cases{a}/{b} component{component}"
                );
            }
        }
        for i in [6, 7, 8] {
            assert_eq!(rows[2 * i], [0.0; 4], "disabled/dry case{i}");
        }
        assert!(
            (energy(5) / reference - 0.16).abs() < 0.004,
            "wetness scales variance quadratically"
        );
        assert!(rows[6][0] < near[0] * 0.9, "long pixel axis filters the fine waves");
        assert!(rows[36][0] > rows[6][0] * 1.2, "orthogonal narrow axis retains more signed detail");
    }
    assert_eq!(
        &result[..38],
        &result[38..],
        "fine ripples remain active with distant swell shading off"
    );
}

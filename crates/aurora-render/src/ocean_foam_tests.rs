//! Production IFFT, history compute and presentation coverage on an actual adapter.
use super::*;
use glam::{DMat2, DVec2};
use wgpu::util::DeviceExt;

fn settings(amplitude: f32, chop: f32) -> crate::WaterEffects {
    crate::WaterEffects {
        experimental_ocean: true,
        macro_amplitude: amplitude,
        ocean_choppiness: chop,
        shore_foam: false,
        contact_foam: false,
        interactions: false,
        ..Default::default()
    }
}
fn function(source: &str, name: &str) -> String {
    let start = source.find(&format!("fn {name}(")).expect("production function");
    let open = start + source[start..].find('{').expect("body");
    let mut depth = 0;
    for (offset, c) in source[open..].char_indices() {
        if c == '{' {
            depth += 1;
        }
        if c == '}' {
            depth -= 1;
            if depth == 0 {
                return source[start..=open + offset].to_owned();
            }
        }
    }
    panic!("unterminated function");
}
fn device() -> (wgpu::Device, wgpu::Queue) {
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("foam test requires an actual GPU adapter");
    eprintln!("crest foam actual GPU: {:?}", adapter.get_info());
    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("foam GPU device")
}
fn read_buffer(device: &wgpu::Device, queue: &wgpu::Queue, output: &wgpu::Buffer, bytes: u64) -> Vec<[f32; 4]> {
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("foam readback"),
        size: crate::readback::readback_size(bytes),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_buffer_to_buffer(output, 0, &readback, 0, bytes);
    queue.submit([encoder.finish()]);
    readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("foam map"));
    device.poll(wgpu::PollType::wait_indefinitely()).expect("foam poll");
    crate::readback::f32x4s(&readback.get_mapped_range(..).expect("foam mapped"))
}
struct Probe {
    pipeline: wgpu::ComputePipeline,
    group: wgpu::BindGroup,
    output: wgpu::Buffer,
}
impl Probe {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue, ocean: &wgpu::Buffer, foam: &OceanFoam) -> Self {
        let common = include_str!("shaders/common.wgsl");
        let mut source = super::shader_source();
        source.push_str(
            "
struct Frame { camera_pos:vec4<f32>,sun_dir:vec4<f32> };
const frame=Frame(vec4<f32>(0.0,0.0,22.0,3.0),vec4<f32>(0.8,0.0,0.6,1.0));
",
        );
        for name in [
            "water_hash_u32",
            "water_fx_hash",
            "water_fx_noise",
            "water_foam_coverage",
            "ocean_film_footprint",
            "ocean_foam_film",
            "shore_wash_foam_pattern",
        ] {
            source.push_str(&function(common, name));
        }
        source.push_str(
            r#"
struct ShorewardWave { weight:vec3<f32>, surface:vec3<f32>, transmission:vec3<f32> };
fn ocean_shoreward_wave(p:vec2<f32>,level:f32)->ShorewardWave{return ShorewardWave(vec3<f32>(0.0),vec3<f32>(0.0),vec3<f32>(1.,0.,0.));}
struct Fx { counts:vec4<u32> };
var<private> water_fx:Fx;
fn water_fx_bed(p:vec2<f32>)->vec2<f32>{
    if(foam.controls.y==4.0){return vec2<f32>(21.0,20.0);}
    if(foam.controls.y==5.0){return vec2<f32>(0.0,19.0);}
    return vec2<f32>(0.0,20.0);
}
fn ocean_shallow_influence(p:vec2<f32>,level:f32)->f32{return select(1.0,0.0,foam.controls.y==6.0);}
@group(0) @binding(5) var lin_clamp:sampler;
@group(0) @binding(6) var ocean_foam_pattern:texture_2d_array<f32>;
@group(0) @binding(7) var ocean_spectral_sampler:sampler;
@group(0) @binding(8) var vessel_foam_sampler:sampler;
"#,
        );
        for name in ["ocean_bubble_mass", "ocean_crest_material"] {
            source.push_str(
                &function(common, name)
                    .replace("ocean_foam.", "foam.")
                    .replace("ocean_foam_history", "old"),
            );
        }
        source.push_str(
            r#"
@group(0) @binding(4) var<storage,read_write> result:array<vec4<f32>>;
@compute @workgroup_size(8,8)
fn probe(@builtin(global_invocation_id) id:vec3<u32>){
    let p=foam.area.xy+(vec2<f32>(id.xy)+0.5)*2.0;
    if(foam.controls.w==9.0){
        let tile=(vec2<f32>(id.xy)+0.5)*(10.24/256.0);
        let q=vec2<f32>(0.8*tile.x+0.6*tile.y,-0.6*tile.x+0.8*tile.y);
        let a=foam.controls.y;let fp=foam.controls.z;
        let dx=vec2<f32>(fp,0.0);let dy=vec2<f32>(0.0,fp);
        let local=shore_wash_foam_pattern(q,a,dx,dy);
        let neighbor=shore_wash_foam_pattern(q+vec2<f32>(256.0,-256.0),a,dx,dy);
        let v37=a*ocean_foam_film(q*(9.5/10.24),vec2<f32>(0.50+0.50*a,0.35+0.50*a),ocean_film_footprint(dx,dy)*(9.5/10.24));
        result[id.y*256u+id.x]=vec4<f32>(local,neighbor,shore_wash_foam_pattern(q,0.0,dx,dy),v37);
        return;
    }
    if(foam.controls.w==2.0){
        let q=(vec2<f32>(id.xy)+0.5)*0.04+vec2<f32>(1.7,-3.1);
        let a=foam.controls.y;let fp=foam.controls.z;
        result[id.y*256u+id.x]=vec4<f32>(water_foam_coverage(q,a,fp),ocean_foam_film(q,vec2<f32>(a,0.7),fp),ocean_foam_film(q,vec2<f32>(a,0.0),fp),0.0);
        return;
    }
    if(foam.controls.w==6.0){
        // One strongly foreshortened pixel and the same pixel in rotated screen axes.
        let a=vec2<f32>(0.30,0.0);let b=vec2<f32>(0.0,0.015);
        let angle=f32(id.x)*1.5707963/255.0;
        let dx=a*cos(angle)+b*sin(angle);let dy=b*cos(angle)-a*sin(angle);
        let h=vec2<f32>(0.4,0.5);
        result[id.y*256u+id.x]=vec4<f32>(
            ocean_foam_film(p,h,ocean_film_footprint(a,b)),ocean_foam_film(p,h,ocean_film_footprint(dx,dy)),
            ocean_foam_film(p,h,length(a)+length(b)),ocean_foam_film(p,h,length(dx)+length(dy)));
        return;
    }
    if(foam.controls.w==3.0){
        // Uniformly cover one complete world tile at texel-pair centers.
        let tile=(vec2<f32>(id.xy)+0.5)*(9.5/256.0);
        let q=vec2<f32>(0.8*tile.x+0.6*tile.y,-0.6*tile.x+0.8*tile.y);
        let h=vec2<f32>(foam.controls.y,foam.controls.x);let fp=foam.controls.z;
        let full=ocean_foam_film(q,h,0.0);
        let mip=ocean_foam_film(q,h,fp);
        let shifted=ocean_foam_film(q+vec2<f32>(0.5,-0.25),h,fp);
        result[id.y*256u+id.x]=vec4<f32>(full,mip,shifted,0.0);
        return;
    }
    let history=textureLoad(old,vec2<i32>(id.xy),0).xy;
    water_fx.counts=vec4<u32>(0u,0u,2057u,0u);
    if(foam.controls.y==1.0){water_fx.counts.z=9u;}
    if(foam.controls.y==2.0){water_fx.counts.z=2049u;}
    if(foam.controls.y==3.0){water_fx.counts.z=2056u;}
    if(foam.controls.w==5.0){
        let film=ocean_crest_material(p,20.0,0.08,vec3<f32>(0.0,0.0,-1.0),0.0).x;
        let height=foam_surface(p).d.z;
        result[id.y*256u+id.x]=vec4<f32>(film,height,history);
        return;
    }
    if(foam.controls.w==4.0){
        let material=ocean_crest_material(p,20.0,0.02,vec3<f32>(0.6,0.0,-0.8),0.0);
        result[id.y*256u+id.x]=vec4<f32>(textureLoad(old,vec2<i32>(id.xy),0).z,material);
        return;
    }
    if(foam.controls.w==1.0){
        let first=ocean_endpoint_sample(p,0u,foam.family.rotations.xy).d.z;
        let last=ocean_endpoint_sample(p,0u,foam.family.rotations.zw).d.z;
        result[id.y*256u+id.x]=vec4<f32>(history,compression(surface_strain(foam_surface(p))),mix(first,last,foam.family.state.z));
        return;
    }
    result[id.y*256u+id.x]=vec4<f32>(compression(surface_strain(foam_surface(p))),history.x,ocean_foam_film(p,history,0.02),ocean_crest_material(p,20.0,0.02,vec3<f32>(0.0,0.0,-1.0),0.0).x);
}
"#,
        );
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("production foam probe"),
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
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(SIZE * SIZE * 16),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let old = foam.textures[1].create_view(&Default::default());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let pattern = super::pattern_view(device, queue);
        let pore_sampler = super::vessel_sampler(device);
        let pattern_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: foam.uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: ocean.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&old),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: output.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(&pattern),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::Sampler(&pattern_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::Sampler(&pore_sampler),
                },
            ],
        });
        Self { pipeline, group, output }
    }
    fn read(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> Vec<[f32; 4]> {
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.group, &[]);
            pass.dispatch_workgroups(32, 32, 1);
        }
        queue.submit([encoder.finish()]);
        read_buffer(device, queue, &self.output, u64::from(SIZE * SIZE * 16))
    }
}
fn step(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    ocean: &mut crate::ocean::OceanGpu,
    foam: &mut OceanFoam,
    s: crate::WaterEffects,
    time: f32,
    eye: Vec2,
) {
    ocean.prepare(queue, s, time);
    foam.prepare(queue, s, time, eye, 7);
    let mut encoder = device.create_command_encoder(&Default::default());
    ocean.encode(&mut encoder);
    foam.encode(&mut encoder);
    queue.submit([encoder.finish()]);
}

#[test]
fn water_ocean_foam_real_fft_coverage_and_zero_gpu() {
    let _lock = crate::test_gpu::lock();
    let (device, queue) = device();
    eprintln!("budget: two 256x256 rgba16float = 1048576 bytes; one 32x32x1 dispatch/frame and 524288-byte copy; macro only");
    let mut coverage_areas = Vec::new();
    for (label, amplitude, chop) in [
        ("zero", 0.0, 1.0),
        ("unchopped", 2.0, 0.0),
        ("calm", 0.25, 1.0),
        ("default", 1.0, 1.0),
        ("energetic", 2.0, 1.6),
    ] {
        let mut ocean = crate::ocean::OceanGpu::new(&device);
        let mut foam = OceanFoam::new(&device, &ocean.buffer);
        let probe = Probe::new(&device, &queue, &ocean.buffer, &foam);
        let mut s = settings(amplitude, chop);
        // Fixed integrated spectral clock, advancing display/history time. This
        // separates source/decay calibration from wave phase and verifies EEP
        // zero-playback can retain stationary source without changing amplitude.
        s.wave_frame = Some(crate::water_controls::WaveFrame::at(3.0).with_amplitudes(amplitude, 1.0));
        for frame in 0..=60 {
            step(&device, &queue, &mut ocean, &mut foam, s, frame as f32 / 30.0, Vec2::ZERO);
        }
        let values = probe.read(&device, &queue);
        assert!(
            values
                .iter()
                .all(|v| v.iter().all(|x| x.is_finite()) && (0.0..=1.0).contains(&v[1]) && (0.0..=1.0).contains(&v[2]))
        );
        let compression = values.iter().map(|v| v[0]).fold(0.0, f32::max);
        let history = values.iter().map(|v| v[1]).fold(0.0, f32::max);
        let coverage = values.iter().map(|v| v[2]).fold(0.0, f32::max);
        let visible = values.iter().filter(|v| v[2] > 0.01).count();
        let presented = values.iter().filter(|v| v[3] > 0.01).count();
        if label == "energetic" {
            assert!(presented > 20, "actual presentation helper must retain visible coverage");
        }
        eprintln!(
            "foam {label}: compression max={compression:.7}, history max={history:.7}, styled coverage max={coverage:.7}, visible {visible}/65536"
        );
        if label == "zero" || label == "unchopped" || label == "calm" {
            assert_eq!(history, 0.0);
            assert_eq!(coverage, 0.0);
        }
        coverage_areas.push(values.iter().map(|v| v[2]).sum::<f32>());
        if label == "energetic" {
            assert!(compression > 0.025 && compression < 0.2);
            assert!(history > 0.3 && history < 0.95);
            assert!(coverage > 0.1 && visible > 50 && visible < 16384);
        }
    }
    assert!(
        coverage_areas[4] > coverage_areas[3] && coverage_areas[3] > 0.0,
        "energetic > restrained default > calm in integrated coverage; opaque film peaks may saturate equally"
    );
}

#[test]
fn water_ocean_foam_smooth_rotated_blend_gpu() {
    let _lock = crate::test_gpu::lock();
    let (device, queue) = device();
    let mut values = vec![[0.0_f32; 4]; (128 * 128 * 6) as usize];
    for y in 0..128 {
        for x in 0..128 {
            let p = Vec2::new(x as f32, y as f32);
            let i = y * 128 + x;
            values[i + 16384][0] = (p.x * 0.15).sin() * 0.4 + (p.y * 0.12).cos() * 0.2;
            values[i + 32768][0] = (p.y * 0.10).sin() * 0.3 + (p.x * 0.13).cos() * 0.25;
        }
    }
    let ocean = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("synthetic sampled displacement"),
        contents: bytemuck::cast_slice(&values),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let mut foam = OceanFoam::new(&device, &ocean);
    let probe = Probe::new(&device, &queue, &ocean, &foam);
    let a = Vec2::from_angle(0.37);
    let b = Vec2::from_angle(-0.83);
    let blend = 0.43;
    let mut family = crate::water_controls::WaveFamily::at(3.0);
    family.rotations = [a.x, a.y, b.x, b.y];
    family.state[2] = blend;
    let s = crate::WaterEffects {
        wave_frame: Some(crate::water_controls::WaveFrame {
            macro_wave: family,
            micro_wave: family,
        }),
        ocean_swell_length: 0.7,
        ..settings(1.0, 1.0)
    };
    foam.prepare(&queue, s, 0.0, Vec2::new(-17.2, -9.9), 7);
    let actual = probe.read(&device, &queue);
    // Double-precision independent reference avoids subtracting two f32
    // positions hundreds of metres from the origin over a 2 mm stencil.
    let endpoint = |p: DVec2, rotation: Vec2| {
        let rotation = rotation.as_dvec2();
        let r = DMat2::from_cols(rotation, rotation.perp());
        let uv = r.transpose() * p * (128.0 / (256.0 * f64::from(0.7_f32)));
        let c = uv.floor().as_ivec2();
        let f = uv.fract_gl();
        let value = |x: i32, y: i32| {
            let i = (y.rem_euclid(128) * 128 + x.rem_euclid(128)) as usize;
            DVec2::new(f64::from(values[i + 16384][0]), f64::from(values[i + 32768][0]))
        };
        let weights = |t: f64| {
            [
                (1.0 - t).powi(3) / 6.0,
                (3.0 * t.powi(3) - 6.0 * t * t + 4.0) / 6.0,
                (-3.0 * t.powi(3) + 3.0 * t * t + 3.0 * t + 1.0) / 6.0,
                t.powi(3) / 6.0,
            ]
        };
        let mut d = DVec2::ZERO;
        for (y, wy) in weights(f.y).iter().enumerate() {
            for (x, wx) in weights(f.x).iter().enumerate() {
                d += value(c.x + x as i32 - 1, c.y + y as i32 - 1) * wx * wy;
            }
        }
        r * d
    };
    let field = |p: DVec2| endpoint(p, a).lerp(endpoint(p, b), f64::from(blend));
    let mut checked = 0;
    for y in (0..256).step_by(13) {
        for x in (0..256).step_by(11) {
            let p = foam.history.origin + (Vec2::new(x as f32, y as f32) + Vec2::splat(0.5)) * 2.0;
            let e = 0.001;
            let point = p.as_dvec2();
            let dx = (field(point + DVec2::X * e) - field(point - DVec2::X * e)) / (2.0 * e);
            let dy = (field(point + DVec2::Y * e) - field(point - DVec2::Y * e)) / (2.0 * e);
            let expected = (1.0 - (DMat2::IDENTITY + DMat2::from_cols(dx, dy)).determinant()).max(0.0) as f32;
            assert!(
                (actual[y * 256 + x][0] - expected).abs() < 0.00015,
                "sample {p:?}: {} vs {expected}",
                actual[y * 256 + x][0]
            );
            checked += 1;
        }
    }
    assert!(checked > 300);
}

#[test]
fn water_ocean_foam_history_decay_freeze_scroll_and_cadence_gpu() {
    let _lock = crate::test_gpu::lock();
    let (device, queue) = device();
    let ocean = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("zero source"),
        size: 128 * 128 * 6 * 16,
        usage: wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    });
    let mut foam = OceanFoam::new(&device, &ocean);
    let probe = Probe::new(&device, &queue, &ocean, &foam);
    let s = settings(1.0, 1.0);
    foam.prepare(&queue, s, 0.0, Vec2::ZERO, 7);
    let mut encoder = device.create_command_encoder(&Default::default());
    foam.encode(&mut encoder);
    queue.submit([encoder.finish()]);
    // Seed an exact half-float unit impulse into previous history.
    let mut seed = vec![0_u8; (SIZE * SIZE * 8) as usize];
    let index = (128 * 256 + 128) * 8;
    seed[index..index + 2].copy_from_slice(&0x3c00_u16.to_le_bytes());
    seed[index + 2..index + 4].copy_from_slice(&0x3800_u16.to_le_bytes());
    seed[index + 4..index + 6].copy_from_slice(&0x3400_u16.to_le_bytes());
    let upload = |foam: &OceanFoam| {
        queue.write_texture(
            foam.textures[1].as_image_copy(),
            &seed,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(SIZE * 8),
                rows_per_image: Some(SIZE),
            },
            wgpu::Extent3d {
                width: SIZE,
                height: SIZE,
                depth_or_array_layers: 1,
            },
        )
    };
    upload(&foam);
    foam.prepare(&queue, s, 0.0, Vec2::ZERO, 7);
    assert!(!foam.dispatch);
    let before = probe.read(&device, &queue);
    assert_eq!(before[128 * 256 + 128][1], 1.0);
    foam.prepare(&queue, s, 0.0, Vec2::new(2.0, -4.0), 7);
    assert!(foam.dispatch);
    let mut encoder = device.create_command_encoder(&Default::default());
    foam.encode(&mut encoder);
    queue.submit([encoder.finish()]);
    let moved = probe.read(&device, &queue);
    assert_eq!(moved[130 * 256 + 127][1], 1.0);
    assert_eq!(moved.iter().map(|v| v[1]).sum::<f32>(), 1.0);
    let mut raw_params = foam.history.advance(s, 0.0, Vec2::new(2.0, -4.0), 7).0;
    raw_params.controls[3] = 1.0;
    queue.write_buffer(&foam.uniform, 0, bytemuck::bytes_of(&raw_params));
    let raw = probe.read(&device, &queue);
    assert_eq!(raw[130 * 256 + 127][1], 0.5);
    assert_eq!(raw.iter().map(|v| v[1]).sum::<f32>(), 0.5);
    assert!(
        moved
            .iter()
            .enumerate()
            .filter(|(i, _)| i % 256 == 255 || i / 256 < 2)
            .all(|(_, v)| v[1] == 0.0)
    );
    raw_params.controls[3] = 4.0;
    queue.write_buffer(&foam.uniform, 0, bytemuck::bytes_of(&raw_params));
    let bubbles = probe.read(&device, &queue);
    assert_eq!(
        bubbles[130 * 256 + 127][0],
        0.25,
        "submerged state follows an exact frozen camera scroll"
    );
    assert!(bubbles[130 * 256 + 127][2] > 0.03, "seeded subsurface mass affects transmission");

    let mut totals = Vec::new();
    for hz in [30, 60] {
        let mut foam = OceanFoam::new(&device, &ocean);
        let probe = Probe::new(&device, &queue, &ocean, &foam);
        foam.prepare(&queue, s, 0.0, Vec2::ZERO, 7);
        upload(&foam);
        for frame in 1..=hz {
            foam.prepare(&queue, s, frame as f32 / hz as f32, Vec2::ZERO, 7);
            let mut encoder = device.create_command_encoder(&Default::default());
            foam.encode(&mut encoder);
            queue.submit([encoder.finish()]);
        }
        let value = probe.read(&device, &queue);
        let total = value.iter().map(|v| v[1]).sum::<f32>();
        assert!(total < 1.0 && total > 0.4);
        assert!(value[128 * 256 + 129][1] > 0.01);
        assert!(value[128 * 256 + 128][1] < 0.3);
        let mut raw_params = foam.history.advance(s, 1.0, Vec2::ZERO, 7).0;
        raw_params.controls[3] = 1.0;
        queue.write_buffer(&foam.uniform, 0, bytemuck::bytes_of(&raw_params));
        let raw = probe.read(&device, &queue);
        let fresh = raw.iter().map(|v| v[1]).sum::<f32>();
        assert!((fresh - 0.5 * (-3.2_f32).exp()).abs() < 0.002);
        assert!(fresh < total * 0.05);
        assert_eq!(raw[128 * 256 + 129][1], 0.0, "fresh must not blur");
        eprintln!("foam impulse {hz} Hz: residual mass {total}, fresh {fresh}");
        raw_params.controls[3] = 4.0;
        queue.write_buffer(&foam.uniform, 0, bytemuck::bytes_of(&raw_params));
        let bubbles = probe.read(&device, &queue);
        let bubble_mass: f32 = bubbles.iter().map(|v| v[0]).sum();
        assert!(
            (bubble_mass - 0.25 * (-0.75_f32).exp()).abs() < 0.004,
            "entrained air decays independently"
        );
        assert!(bubbles[128 * 256 + 129][0] > 0.01, "bubbles disperse into neighboring columns");

        totals.push((total, value));
    }
    // New history-only tolerance: half-float rounding and split convex diffusion,
    // not a widened tolerance on any pre-existing renderer regression.
    assert!((totals[0].0 - totals[1].0).abs() < 0.015);
    let l1: f32 = totals[0].1.iter().zip(&totals[1].1).map(|(a, b)| (a[1] - b[1]).abs()).sum();
    assert!(l1 < 0.025, "30/60 Hz dispersion L1 {l1}");
}

#[test]
fn water_ocean_foam_reset_policy_is_bounded_and_frame_independent() {
    let s = settings(1.0, 1.0);
    let mut state = History::default();
    let advance = |state: &mut History, s, time, eye, region| state.advance(s, time, eye, region);
    let (p, dispatch) = advance(&mut state, s, 1.0, Vec2::ZERO, 7);
    assert!(dispatch);
    assert_eq!(p.previous[2..], [1.0, 0.0]);
    let (p, dispatch) = advance(&mut state, s, 1.0, Vec2::ZERO, 7);
    assert!(!dispatch);
    assert_eq!(p.previous[2..], [0.0, 0.0]);
    let (p, dispatch) = advance(&mut state, s, 1.0, Vec2::new(-2.1, 0.0), 7);
    assert!(dispatch);
    assert_eq!(p.previous[2..], [0.0, 0.0]);
    assert_eq!(p.area[0], -260.0);
    for edited in [
        crate::WaterEffects { enabled: false, ..s },
        crate::WaterEffects { waves: false, ..s },
        crate::WaterEffects { crest_foam: false, ..s },
        crate::WaterEffects {
            experimental_ocean: false,
            ..s
        },
        settings(0.0, 1.0),
        settings(1.0, 0.0),
    ] {
        let (p, dispatch) = advance(&mut state, edited, 1.0, Vec2::ZERO, 7);
        assert!(!dispatch);
        assert_eq!(p.area[3], 0.0);
        let (p, dispatch) = advance(&mut state, s, 1.0, Vec2::ZERO, 7);
        assert!(dispatch);
        assert_eq!(p.previous[2..], [1.0, 0.0]);
    }
    for (time, eye, region) in [
        (0.9, Vec2::ZERO, 7),
        (3.2, Vec2::ZERO, 7),
        (3.2, Vec2::splat(900.0), 7),
        (3.2, Vec2::splat(900.0), 8),
    ] {
        let (p, dispatch) = advance(&mut state, s, time, eye, region);
        assert!(dispatch);
        assert_eq!(p.previous[2..], [1.0, 0.0]);
    }
    let eye = Vec2::splat(900.0);
    let short = crate::WaterEffects {
        ocean_swell_length: 0.5,
        ..s
    };
    assert_eq!(advance(&mut state, short, 3.25, eye, 8).0.previous[2], 1.0, "new spatial scale");
    let choppy = crate::WaterEffects {
        ocean_choppiness: 1.5,
        ..short
    };
    let (p, dispatched) = advance(&mut state, choppy, 3.5, eye, 8);
    assert!(dispatched);
    assert_eq!(p.previous[2..], [0.0, 0.25], "chop edit and slow frame preserve film");
    for time in [f32::NAN, f32::INFINITY] {
        let (p, dispatch) = advance(&mut state, s, time, Vec2::ZERO, 7);
        assert!(!dispatch);
        assert_eq!(p.area[3], 0.0);
        let (p, dispatch) = advance(&mut state, s, 1.0, Vec2::ZERO, 7);
        assert!(dispatch);
        assert_eq!(p.previous[2], 1.0);
    }
    let mut frame = crate::water_controls::WaveFrame::at(2.0);
    let mut s = crate::WaterEffects {
        wave_frame: Some(frame),
        ..s
    };
    let mut state = History::default();
    state.advance(s, 1.0, Vec2::ZERO, 7);
    let r = Vec2::from_angle(0.7);
    frame.macro_wave.rotations[2..].copy_from_slice(&r.to_array());
    s.wave_frame = Some(frame);
    assert_eq!(
        state.advance(s, 1.01, Vec2::ZERO, 7).0.previous[2],
        0.0,
        "direction edits retain existing film"
    );
    for blend in [0.3, 0.7, 1.0] {
        frame.macro_wave.state[2] = blend;
        frame.macro_wave.state[1] *= 0.9;
        frame.macro_wave.state[0] += 0.01;
        s.wave_frame = Some(frame);
        assert_eq!(state.advance(s, 1.02, Vec2::ZERO, 7).0.previous[2], 0.0);
    }
    frame.macro_wave.rotations[..2].copy_from_slice(&r.to_array());
    frame.macro_wave.state[2] = 0.0;
    s.wave_frame = Some(frame);
    assert_eq!(
        state.advance(s, 1.03, Vec2::ZERO, 7).0.previous[2],
        0.0,
        "transition completion is not a new target"
    );
    frame.macro_wave.state[0] -= 1.0;
    s.wave_frame = Some(frame);
    assert_eq!(state.advance(s, 1.04, Vec2::ZERO, 7).0.previous[2], 1.0, "family clock rewind");
}

#[test]
fn water_ocean_foam_presentation_masks_and_reset_gpu() {
    let _lock = crate::test_gpu::lock();
    let (device, queue) = device();
    let ocean = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("zero foam source"),
        size: 128 * 128 * 6 * 16,
        usage: wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    });
    let mut foam = OceanFoam::new(&device, &ocean);
    let probe = Probe::new(&device, &queue, &ocean, &foam);
    let s = settings(1.0, 1.0);
    let (mut params, _) = foam.history.advance(s, 0.0, Vec2::ZERO, 7);
    let mut seed = vec![0u8; (SIZE * SIZE * 8) as usize];
    for pixel in seed.as_chunks_mut::<8>().0 {
        pixel[..2].copy_from_slice(&0x3c00u16.to_le_bytes());
    }
    queue.write_texture(
        foam.textures[1].as_image_copy(),
        &seed,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(SIZE * 8),
            rows_per_image: Some(SIZE),
        },
        wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        },
    );
    for mode in 0..=6 {
        params.controls[1] = mode as f32;
        queue.write_buffer(&foam.uniform, 0, bytemuck::bytes_of(&params));
        let values = probe.read(&device, &queue);
        if mode == 0 {
            assert!(values.iter().filter(|v| v[3] > 0.1).count() > 1000);
            for (i, v) in values.iter().enumerate() {
                let p = Vec2::new((i % 256) as f32, (i / 256) as f32) * 2.0 - Vec2::splat(255.0);
                if p.length() >= 240.0 {
                    assert_eq!(v[3], 0.0);
                }
                if p.length() < 128.0 {
                    assert!((v[2] - v[3]).abs() < 1e-6);
                }
            }
        } else {
            assert!(values.iter().all(|v| v[3] == 0.0), "presentation mask {mode}");
        }
    }
    // Disabling hides seeded stale history immediately; re-enable really clears
    // GPU storage before any fragment may see it again.
    foam.prepare(&queue, crate::WaterEffects { crest_foam: false, ..s }, 0.0, Vec2::ZERO, 7);
    assert!(probe.read(&device, &queue).iter().all(|v| v[3] == 0.0));
    foam.prepare(&queue, s, 0.0, Vec2::ZERO, 7);
    let mut encoder = device.create_command_encoder(&Default::default());
    foam.encode(&mut encoder);
    queue.submit([encoder.finish()]);
    assert!(probe.read(&device, &queue).iter().all(|v| v[1] == 0.0 && v[3] == 0.0));
}

#[test]
fn water_ocean_foam_advancing_fft_remains_visible_gpu() {
    let _lock = crate::test_gpu::lock();
    let (device, queue) = device();
    let mut ocean = crate::ocean::OceanGpu::new(&device);
    let mut foam = OceanFoam::new(&device, &ocean.buffer);
    let probe = Probe::new(&device, &queue, &ocean.buffer, &foam);
    let s = settings(2.0, 1.6);
    for frame in 0..=120 {
        step(&device, &queue, &mut ocean, &mut foam, s, frame as f32 / 30.0, Vec2::ZERO);
    }
    let mut params = foam.history.advance(s, 4.0, Vec2::ZERO, 7).0;
    params.controls[3] = 5.0;
    queue.write_buffer(&foam.uniform, 0, bytemuck::bytes_of(&params));
    let values = probe.read(&device, &queue);
    let count = values.iter().filter(|v| v[0] > 0.01).count();
    let film: f32 = values.iter().map(|v| v[0]).sum();
    let on_raised_faces: f32 = values.iter().filter(|v| v[1] > 0.0).map(|v| v[0]).sum();
    eprintln!(
        "advancing FFT visible foam {count}/65536; raised-face film share {}",
        on_raised_faces / film
    );
    assert!(
        on_raised_faces > 0.90 * film,
        "bright surface film should follow moving raised faces"
    );
    assert!(
        count > 20 && count < 32768,
        "moving-wave history must survive final presentation without a white sheet"
    );
}

#[test]
fn water_ocean_short_crests_survive_motion_and_long_frames_gpu() {
    let _lock = crate::test_gpu::lock();
    let (device, queue) = device();
    let mut ocean = crate::ocean::OceanGpu::new(&device);
    let mut foam = OceanFoam::new(&device, &ocean.buffer);
    let probe = Probe::new(&device, &queue, &ocean.buffer, &foam);
    let s = crate::WaterEffects {
        ocean_swell_length: 0.5,
        ..settings(1.5, 2.0)
    };
    let sample = |foam: &mut OceanFoam, time: f32, eye: Vec2| {
        let mut params = foam.history.advance(s, time, eye, 7).0;
        params.controls[3] = 5.0;
        queue.write_buffer(&foam.uniform, 0, bytemuck::bytes_of(&params));
        let values = probe.read(&device, &queue);
        // The same 160 m square of water after each integer atlas scroll.
        let mut film = Vec::with_capacity(6400);
        for y in -40..40 {
            for x in -40..40 {
                let ix = x - (params.area[0] * 0.5) as i32;
                let iy = y - (params.area[1] * 0.5) as i32;
                film.push(values[(iy * SIZE as i32 + ix) as usize][0]);
            }
        }
        film
    };
    for frame in 0..=24 {
        step(&device, &queue, &mut ocean, &mut foam, s, frame as f32 / 30.0, Vec2::ZERO);
    }
    let mut previous = sample(&mut foam, 24.0 / 30.0, Vec2::ZERO);
    let eye = Vec2::new(6.0, -4.0);
    step(&device, &queue, &mut ocean, &mut foam, s, 24.0 / 30.0, eye);
    assert_eq!(previous, sample(&mut foam, 24.0 / 30.0, eye), "frozen camera scroll");
    let mut total = 0.0;
    let mut squared_delta = 0.0;
    for frame in 25..=36 {
        let time = frame as f32 / 30.0;
        step(&device, &queue, &mut ocean, &mut foam, s, time, eye);
        let current = sample(&mut foam, time, eye);
        total += current.iter().sum::<f32>();
        squared_delta += current.iter().zip(&previous).map(|(a, b)| (a - b).powi(2)).sum::<f32>();
        previous = current;
    }
    let count = (previous.len() * 12) as f32;
    let mean = total / count;
    assert!((0.06..0.20).contains(&mean), "resolved area coverage {mean}");
    let relative_change = (squared_delta / count).sqrt() / mean;
    assert!(relative_change < 0.54, "frame-to-frame film variation {relative_change}");
    let before = previous.iter().sum::<f32>();
    let late_time = 36.0 / 30.0 + 0.20;
    step(&device, &queue, &mut ocean, &mut foam, s, late_time, eye);
    let after = sample(&mut foam, late_time, eye).iter().sum::<f32>();
    assert!(after > 0.5 * before && after < 1.5 * before, "200 ms frame: {before} -> {after}");
}

#[test]
fn water_ocean_foam_film_material_diagnostic_gpu() {
    let _lock = crate::test_gpu::lock();
    let (device, queue) = device();
    let ocean = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 128 * 128 * 6 * 16,
        usage: wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    });
    let mut foam = OceanFoam::new(&device, &ocean);
    let probe = Probe::new(&device, &queue, &ocean, &foam);
    let mut params = foam.history.advance(settings(1.0, 1.0), 0.0, Vec2::ZERO, 7).0;
    for amount in [0.05f32, 0.25, 0.65, 1.0] {
        for footprint in [0.01, 1.0] {
            params.controls = [1.0, amount, footprint, 9.0];
            queue.write_buffer(&foam.uniform, 0, bytemuck::bytes_of(&params));
            let samples = probe.read(&device, &queue);
            assert!(samples.iter().all(|v| v[2] == 0.0 && (0.0..=amount.sqrt() + 1e-6).contains(&v[0])));
            assert!(
                samples.iter().all(|v| (v[0] - v[1]).abs() < 0.008),
                "foam pores match after a simulator rebase"
            );
            let mean = |channel: usize| samples.iter().map(|v| f64::from(v[channel])).sum::<f64>() / samples.len() as f64;
            assert!(
                (mean(0) - mean(3)).abs() < 0.02 * f64::from(amount),
                "the broad wash and its replacement cover comparable areas"
            );
            assert!(mean(0) > 0.55 * f64::from(amount), "active wash leaves visible foam");
        }
    }
    let output = std::env::var_os("AURORA_FOAM_FILM_DIAGNOSTIC");
    for amount in [0.0, 0.2, 0.45, 0.7] {
        for footprint in [0.01, 0.1, 0.5, 2.0] {
            params.controls = [1.0, amount, footprint, 2.0];
            queue.write_buffer(&foam.uniform, 0, bytemuck::bytes_of(&params));
            let values = probe.read(&device, &queue);
            assert!(
                values
                    .iter()
                    .all(|v| v[..3].iter().all(|x| x.is_finite() && (0.0..=1.0).contains(x)))
            );
            assert!(values.iter().all(|v| v[1] >= v[2]));
            if amount == 0.0 {
                assert!(values.iter().all(|v| v[..3] == [0.0; 3]));
            }
            if amount == 0.45 && footprint == 0.01 {
                assert!(values.iter().filter(|v| v[1] > 0.98).count() > 1000, "fresh opaque film interiors");
                assert!(values.iter().filter(|v| v[2] < 0.01).count() > 1000, "old open channels");
                assert!(
                    values.iter().filter(|v| v[1] < 0.01).count() > 1000,
                    "fresh crests must also retain open holes"
                );
            }
            if let Some(ref output) = output {
                let path = std::path::Path::new(output).join(format!("foam-film-a{amount:.2}-fp{footprint:.2}.f32"));
                std::fs::write(path, bytemuck::cast_slice(&values)).expect("diagnostic output directory");
            }
        }
    }
}

#[test]
fn water_ocean_foam_fresh_source_support_gpu() {
    let _lock = crate::test_gpu::lock();
    let (device, queue) = device();
    let mut ocean = crate::ocean::OceanGpu::new(&device);
    let mut foam = OceanFoam::new(&device, &ocean.buffer);
    let probe = Probe::new(&device, &queue, &ocean.buffer, &foam);
    let s = settings(2.0, 1.6);
    step(&device, &queue, &mut ocean, &mut foam, s, 0.0, Vec2::ZERO);
    step(&device, &queue, &mut ocean, &mut foam, s, 1.0 / 30.0, Vec2::ZERO);
    let mut params = foam.history.advance(s, 1.0 / 30.0, Vec2::ZERO, 7).0;
    params.controls[3] = 1.0;
    queue.write_buffer(&foam.uniform, 0, bytemuck::bytes_of(&params));
    let values = probe.read(&device, &queue);
    assert!(
        values
            .iter()
            .all(|v| v[..2].iter().all(|x| x.is_finite() && (0.0..=1.0).contains(x)))
    );
    let fresh = values.iter().filter(|v| v[1] > 0.01).count();
    let above_mean = values.iter().filter(|v| v[1] > 0.01 && v[3] > 0.0).count();
    eprintln!("fresh GPU cells on positive wave faces: {above_mean}/{fresh}");
    assert!(fresh > 20);
    assert_eq!(above_mean, fresh, "new foam forms on compressed, raised faces");
    assert!(
        values.iter().filter(|v| v[2] <= 0.020).all(|v| v[0] == 0.0 && v[1] == 0.0),
        "first-step fresh and residual require actual compression"
    );
    // A long display gap really clears both GPU channels, not only CPU state.
    foam.prepare(&queue, s, 5.0, Vec2::ZERO, 7);
    let mut encoder = device.create_command_encoder(&Default::default());
    foam.encode(&mut encoder);
    queue.submit([encoder.finish()]);
    let mut params = foam.history.advance(s, 5.0, Vec2::ZERO, 7).0;
    params.controls[3] = 1.0;
    queue.write_buffer(&foam.uniform, 0, bytemuck::bytes_of(&params));
    assert!(probe.read(&device, &queue).iter().all(|v| v[0] == 0.0 && v[1] == 0.0));
}

#[test]
fn water_ocean_height_gain_preserves_xy_detail_foam_gpu() {
    let _lock = crate::test_gpu::lock();
    let (device, queue) = device();
    // Height calibration is downstream; the production IFFT stays baseline.
    let baseline = include_str!("shaders/ocean.wgsl")
        .replace("scratch:array<vec4<f32>,128>", "scratch:array<vec2<f32>,128>")
        .replace(
            "scratch[lane]=source[field*SIZE+index];",
            "scratch[lane]=source[field*SIZE+index].xy;",
        )
        .replace(
            "let b=vec4<f32>(multiply(v.xy,twiddle),multiply(v.zw,twiddle));",
            "let b=multiply(v,twiddle);",
        )
        .replace(
            "destination[field*SIZE+index_out]=scratch[lane]/128.0;",
            "destination[field*SIZE+index_out]=vec4<f32>(scratch[lane]/128.0,0.0,0.0);",
        );
    let mut a = crate::ocean::OceanGpu::with_shader(&device, &baseline);
    let mut b = crate::ocean::OceanGpu::new(&device);
    let mut fa = OceanFoam::new(&device, &a.buffer);
    let mut fb = OceanFoam::new(&device, &b.buffer);
    let pa = Probe::new(&device, &queue, &a.buffer, &fa);
    let pb = Probe::new(&device, &queue, &b.buffer, &fb);
    for (strength, length, chop) in [(0.0, 0.5, 2.0), (1.0, 1.0, 1.0), (2.0, 0.5, 2.0), (2.0, 2.0, 0.0)] {
        let s = crate::WaterEffects {
            ocean_swell_length: length,
            crest_foam: true,
            ..settings(strength, chop)
        };
        let mut frozen = crate::water_controls::WaveFrame::at(3.25).with_amplitudes(strength, 1.0);
        frozen.macro_wave.rotations = [0.93232733, 0.36161545, 0.67487574, -0.7379314];
        frozen.macro_wave.state[2] = 0.43;
        for time in [0.0, 3.25, 3.25, 10.0] {
            let s = crate::WaterEffects {
                wave_frame: Some(frozen),
                ..s
            };
            step(&device, &queue, &mut a, &mut fa, s, time, Vec2::ZERO);
            step(&device, &queue, &mut b, &mut fb, s, time, Vec2::ZERO);
            let va = read_buffer(&device, &queue, &a.buffer, 98304 * 16);
            let vb = read_buffer(&device, &queue, &b.buffer, 98304 * 16);
            for (a, b) in va.iter().zip(&vb) {
                assert_eq!(
                    &a[..2],
                    &b[..2],
                    "baseline complex broad/detail unchanged; packed subset uses zw only"
                );
            }
            assert_eq!(
                pa.read(&device, &queue),
                pb.read(&device, &queue),
                "production foam source/history/presentation unchanged"
            );
        }
    }
}

// Explicit area coverage must survive mip filtering across a full material tile.
#[test]
fn water_ocean_foam_mips_conserve_film_area_gpu() {
    let _lock = crate::test_gpu::lock();
    let (device, queue) = device();
    let ocean = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 128 * 128 * 6 * 16,
        usage: wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    });
    let mut foam = OceanFoam::new(&device, &ocean);
    let probe = Probe::new(&device, &queue, &ocean, &foam);
    let mut params = foam.history.advance(settings(1.0, 1.0), 0.0, Vec2::ZERO, 7).0;
    for fresh in [0.0, 0.7] {
        for amount in [0.0, 0.1, 0.3, 0.6] {
            for footprint in [0.03125, 0.25, 1.0, 4.0, 16.0, 32.0] {
                params.controls = [fresh, amount, footprint, 3.0];
                queue.write_buffer(&foam.uniform, 0, bytemuck::bytes_of(&params));
                let values = probe.read(&device, &queue);
                assert_eq!(values, probe.read(&device, &queue), "stationary determinism");
                assert!(values.iter().flatten().all(|x| x.is_finite() && (0.0..=1.0).contains(x)));
                let mean = |c: usize| values.iter().map(|v| v[c] as f64).sum::<f64>() / values.len() as f64;
                // Rgba8 quantization and a finite sampling lattice at the reference mip.
                assert!(
                    (mean(0) - mean(1)).abs() < 0.009,
                    "area: fresh {fresh}, amount {amount}, footprint {footprint}"
                );
                if footprint >= 9.5 {
                    assert!(
                        values.iter().all(|v| v[1] == v[2] && v[1] == values[0][1]),
                        "unresolved mean cannot glitter"
                    );
                }
            }
        }
    }
    params.controls[3] = 6.0;
    queue.write_buffer(&foam.uniform, 0, bytemuck::bytes_of(&params));
    let turned = probe.read(&device, &queue);
    let peak = |a: usize, b: usize| turned.iter().map(|v| (v[a] - v[b]).abs()).fold(0.0_f32, f32::max);
    assert!(peak(2, 3) > 0.03, "fixture must expose orientation-dependent coverage");
    assert!(peak(0, 1) < 0.001, "rotating screen axes changes foam coverage");
}

#[test]
fn water_ocean_foam_refinement_lighting_gpu() {
    let _lock = crate::test_gpu::lock();
    let (device, queue) = device();
    let env = include_str!("shaders/env.wgsl");
    let start = env.find("        let traditional_foam=foam;").expect("foam start");
    let end = env[start..].find("\n    }\n    // waterF.glsl: frag_color").expect("foam end") + start;
    let block = &env[start..end];
    let block = block.replace("normalize(vec3<f32>(filtered_ocean.xy*0.65,filtered_ocean.z))", "test_normal");
    assert!(!block.contains("ocean_optical_normal"));
    let prefix = r#"
const PI=3.14159265359;
// This comparison isolates foam shading under unobscured direct light.
const cloud=1.0;
struct Frame {sky_horizon:vec4<f32>,sky_zenith:vec4<f32>,sun_color:vec4<f32>,sun_dir:vec4<f32>};
const ground_water=vec3<f32>(0.08,0.16,0.24);
var<private> frame:Frame;
var<private> classic:bool;
fn is_classic_sky()->bool{return classic;}
@group(0) @binding(0) var<storage,read_write> result:array<vec4<f32>>;
fn candidate(t:f32,films:vec3<f32>,test_normal:vec3<f32>,shadow:f32,
             n:vec3<f32>,vessel_film:f32,vessel_relief:f32)->vec4<f32>{
 let ambient_film=films.x;let shore_film=films.y;let shore_relief=films.z;
 let spectral_foam=max(ambient_film,shore_film);
 let breaker=vec3<f32>(ambient_film,0.0,-0.08);let vv=vec3<f32>(0.0,0.0,1.0);var foam=t;var color=ground_water;
"#;
    let split = block
        .find("        // Partition the existing max-union")
        .expect("lighting variant boundary");
    let baseline = &block[..split];
    let light = function(env, "ocean_film_light") + &function(env, "vessel_film_light");
    let source = format!(
        "{prefix}{block}\nreturn vec4<f32>(color,foam*0.9+0.98*vessel_area);}}\nfn baseline(t:f32,spectral_foam:f32,shadow:f32)->vec4<f32>{{var foam=t;{baseline}\nreturn vec4<f32>(mix(ground_water,max(foam_light,vec3<f32>(0.0)),foam*0.9),foam*0.9);}}\n"
    ) + &light
        + r#"
@compute @workgroup_size(64)
fn probe(@builtin(global_invocation_id) id:vec3<u32>){
 let i=id.x; classic=(i&1u)!=0u;
 let shadow=select(0.0,0.73,(i&2u)!=0u);
 frame=Frame(vec4<f32>(0.2,0.3,0.4,1.0),vec4<f32>(0.36,0.48,0.62,1.0),vec4<f32>(4.0,3.0,2.0,1.0),vec4<f32>(0.8,0.0,0.6,0.0));
 let t=f32((i/4u)%4u)/3.0;let s=f32((i/16u)%4u)/3.0;
 let normal=normalize(vec3<f32>(select(-0.6,0.6,(i&64u)!=0u),0.0,0.8));
 let c=candidate(t,vec3<f32>(s,0.0,0.0),normal,shadow,normal,0.0,0.0);
 let wake_normal=vec3<f32>(-normal.x,normal.yz);
 let w=candidate(t,vec3<f32>(0.0),normal,shadow,wake_normal,s,0.12);
 let old=baseline(t,s,shadow);
 result[i*6u]=c;result[i*6u+1u]=old;result[i*6u+2u]=w;
 let dense=vessel_film_light(wake_normal,0.12,vec3<f32>(0.,0.,1.),shadow);
 let traditional=baseline(t,0.0,shadow);
 let excess=0.98*max(s-t,0.0);
 result[i*6u+3u]=traditional+vec4<f32>((dense-ground_water)*excess,excess);
 // Independent coverage owns its optical relief; coastal excess mixes in
 // proportion to the additional area above the ambient-crest footprint.
 let ambient=0.5*s;
 result[i*6u+4u]=candidate(0.0,vec3<f32>(ambient,s,0.12),normal,shadow,normal,0.0,0.0);
 let expected=ocean_film_light(normal,0.02,vec3<f32>(0.,0.,1.),shadow);
 result[i*6u+5u]=vec4<f32>(mix(ground_water,expected,0.9*s),0.9*s);
}
"#;
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("production foam lighting block"),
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
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 128 * 6 * 16,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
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
        pass.dispatch_workgroups(2, 1, 1);
    }
    queue.submit([encoder.finish()]);
    let values = read_buffer(&device, &queue, &output, 128 * 6 * 16);
    let mut changed = 0;
    let mut changed_vessel = 0;
    for (i, pair) in values.as_chunks::<6>().0.iter().enumerate() {
        let t = ((i / 4) % 4) as f32 / 3.0;
        let s = ((i / 16) % 4) as f32 / 3.0;
        assert_eq!(pair[0][3], t.max(s) * 0.9, "max union alpha, not double opacity");
        if s <= t {
            assert_eq!(pair[0], pair[1], "traditional exact identity");
            assert_eq!(pair[2], pair[1], "foreground traditional foam retains priority");
        }
        for (actual, expected) in pair[2].iter().zip(pair[3]) {
            assert!(
                (actual - expected).abs() < 1e-5,
                "vessel light replaces only the uncovered water area"
            );
        }
        for (actual, expected) in pair[4].iter().zip(pair[5]) {
            assert!((actual - expected).abs() < 1e-5, "breaking-shore excess uses its own relief");
        }
        if t == 0.0 && s > 0.0 {
            changed_vessel += usize::from(pair[0] != pair[2]);
        }
        if pair[0] != pair[1] {
            changed += 1;
        }
        assert!(pair.iter().flatten().all(|x| x.is_finite() && *x >= 0.0));
    }
    assert!(changed > 0, "broad orientation must affect spectral light");
    assert!(changed_vessel > 0, "test light must distinguish the two surfaces");
}

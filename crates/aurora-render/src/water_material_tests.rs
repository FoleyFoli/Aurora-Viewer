//! Optical-budget tests against independent normal samples and a reflected
//! resolution target. Full water_pixel/legacy A/B coverage lives in the
//! adjacent calibrated boat-and-cliff fixture.
use crate::pipeline_cache::CachedPipelines;
use wgpu::util::DeviceExt;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Case {
    a: [f32; 4],
    b: [f32; 4],
    c: [f32; 4],
    gains: [f32; 4], // overlay gain xy, EEP blur, horizon aperture
    uv: [f32; 4],    // capture coordinate xy, footprint-query flag
}

fn flat(blur: f32, y: f32) -> Case {
    Case {
        a: [0.0, 0.0, 1.0, 0.0],
        b: [0.0, 0.0, 1.0, 0.0],
        c: [0.0, 0.0, 1.0, 0.0],
        gains: [0.05, 0.05, blur, 1.0],
        uv: [0.5, y, 0.0, 0.0],
    }
}

fn production_function(name: &str) -> &str {
    let source = include_str!("shaders/env.wgsl");
    let start = source.find(&format!("fn {name}(")).unwrap();
    let brace = start + source[start..].find('{').unwrap();
    let mut depth = 0;
    for (offset, c) in source[brace..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return &source[start..brace + offset + 1];
                }
            }
            _ => {}
        }
    }
    panic!("unclosed production function {name}");
}

#[test]
fn water_crest_transmission_scales_once_with_directional_visibility() {
    // Exercise the shipping visibility and additive RGB expressions at runtime.
    // Each sample supplies atlas visibility, ownership, emitter state and cloud transmission.
    let water = production_function("water_pixel");
    let (_, crest) = water.split_once("let crest=ocean_swell_lit_crest(").expect("FFT crest lighting");
    let (_, contribution) = crest.split_once("color+=").expect("additive direct light");
    let (contribution, _) = contribution.split_once(';').expect("end of crest contribution");
    let visibility = water
        .split_once("let legacy_visibility = ")
        .and_then(|(_, rest)| rest.split_once(';'))
        .expect("directional visibility for legacy water")
        .0;
    let source = format!(
        "struct Frame {{ water_fog:vec4f }}
         const frame=Frame(vec4f(0.25,1.0,0.0625,1.0));
         const sunlit_linear=vec3f(1.0,0.5,0.25);
         const transmission=0.125;
         @group(0) @binding(0) var<storage, read_write> result:array<vec4f,8>;
         @compute @workgroup_size(8) fn run(@builtin(local_invocation_index) i:u32) {{
             let sample=array<vec4f,8>(vec4f(0,1,1,1),vec4f(0.25,1,1,1),vec4f(1,1,1,1),
                                       vec4f(0,0,1,1),vec4f(0,0.25,1,1),vec4f(1,1,0,1),
                                       vec4f(1,1,1,0),vec4f(0.5,1,1,0.5))[i];
             let shadow=sample.x;
             let legacy_map_weight=sample.y;
             let legacy_lit=sample.z>0.0;
             let legacy_cloud=sample.w;
             let legacy_visibility={visibility};
             result[i]=vec4f({contribution},1.0);
         }}"
    );
    for (rgb, scale) in water_samples(&source).iter().zip([0.0, 0.25, 1.0, 1.0, 0.75, 0.0, 0.0, 0.25]) {
        assert_eq!(*rgb, [0.0625 * scale, 0.0625 * scale, 0.0078125 * scale, 1.0]);
    }
}

// Both programs run one workgroup and write eight vec4 values.
fn water_samples(source: &str) -> Vec<[f32; 4]> {
    let _lock = crate::test_gpu::lock();
    let adapter = pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default())).expect("water test adapter");
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).expect("water test device");
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("water material probe"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
        label: Some("water material probe"),
        layout: None,
        module: &shader,
        entry_point: Some("run"),
        compilation_options: Default::default(),
        cache: None,
    });
    const BYTES: u64 = 8 * 16;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("water material samples"),
        size: BYTES,
        mapped_at_creation: false,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("water material readback"),
        size: crate::readback::readback_size(BYTES),
        mapped_at_creation: false,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("crest output"),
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
        pass.dispatch_workgroups(1, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, BYTES);
    queue.submit([encoder.finish()]);
    readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("water material readback"));
    device.poll(wgpu::PollType::wait_indefinitely()).expect("water material completion");
    let mapped = readback.get_mapped_range(..).expect("water material samples");
    crate::readback::f32x4s(&mapped).to_vec()
}

#[test]
fn water_refraction_rejects_dry_and_shallow_foreground_and_preserves_open_water_gpu() {
    let water = production_function("water_pixel");
    let (selection, _) = water.split_once("    var fb:vec3<f32>;").unwrap();
    let (_, selection) = selection.split_once("    var d1 = ").unwrap();
    let source = format!(
        r#"
struct Frame {{camera_pos:vec4f,screen:vec4f}}
const frame=Frame(vec4f(0,0,1,0),vec4f(256,256,0,0));
struct WaterIn {{world_pos:vec3f,level:f32}}
var<private> scenario:u32;
var<private> measured:bool;
fn water_fx_on(bit:u32)->bool {{return bit==1u || bit==2048u;}}
fn world_from_depth(uv:vec2f,depth:f32)->vec3f {{
    let ray=vec3f(uv.x-0.5,1.0,0.25-uv.y);
    return frame.camera_pos.xyz+ray*(0.1/depth);
}}
fn scene_depth_at(uv:vec2f)->f32 {{
    if(scenario==3u){{return 0.0;}}
    if(uv.y<0.5) {{
        if(scenario==0u){{return 0.1/4.5;}} // bright dry object 10 cm above the surface
        if(scenario==1u){{return 0.1/5.25;}} // immersed object 5 cm under the surface
    }}
    return 0.1/24.0;
}}
{path}
fn ocean_refraction_receiver_path(uv:vec2f,surface:vec3f,source:vec3f)->f32 {{
    // The second set supplies a displaced interface half a metre in front
    // of a source that is above the nominal water plane.
    let interface_key=select(0.0,1.0/5.0,measured && uv.y<0.5);
    return ocean_refraction_path(surface,source,frame.camera_pos.xyz,interface_key,source.y);
}}
{warp}
@group(0) @binding(0) var<storage,read_write> result:array<vec4f,8>;
@compute @workgroup_size(8) fn run(@builtin(local_invocation_index) index:u32) {{
    scenario=index%4u;
    measured=index>=4u;
    let uv=vec2f(0.5,0.65);
    var distort2=vec2f(0.5,0.45);
    let in=WaterIn(vec3f(0.0,2.5,0.0),0.0);
    let surf_dist=distance(in.world_pos,frame.camera_pos.xyz);
    let no_hit_dist=100000.0;
    let view_vec=normalize(in.world_pos-frame.camera_pos.xyz);
    let d0=scene_depth_at(uv);
    var opaque_hit=frame.camera_pos.xyz+view_vec*no_hit_dist;
    if(d0>0.0){{opaque_hit=world_from_depth(uv,d0);}}
    let refr_dist=distance(opaque_hit,frame.camera_pos.xyz);
    var d1 = {selection}
    result[index]=vec4f(distort2,d1,ref_pos.z);
}}
"#,
        path = production_function("ocean_refraction_path"),
        warp = production_function("ocean_refraction_warp"),
    );
    let samples = water_samples(&source);
    for (i, group) in samples.chunks_exact(4).enumerate() {
        if i == 0 {
            assert!((group[0][1] - 0.65).abs() < 1e-5, "dry foreground must return to the original ray");
            assert!(
                (0.64..0.65).contains(&group[1][1]),
                "shallow object cannot borrow the deep-bed offset"
            );
        } else {
            assert!(
                (0.63..0.65).contains(&group[0][1]),
                "the raised surface covers this nominally dry sample"
            );
            assert!(group[1][1] < samples[1][1], "the deeper actual water path must retain more bend");
        }
        assert!((group[2][1] - 0.45).abs() < 1e-5, "consistent deep bed keeps its refraction");
        assert!(
            (group[3][1] - 0.45).abs() < 1e-5 && group[3][2] == 0.0,
            "empty open water keeps its original path"
        );
        assert!(group.iter().all(|row| row[3] < 0.0 && row[3].is_finite()));
    }
}

// A texel block of four independently constructed unit directions. Encode
// and quantize exactly as an 8-bit normal texture, then average its channels.
// The oracle measures XY covariance from those source samples, not from the
// shader's length-deficit formula.
fn normal_block(degrees: f32) -> ([f32; 3], f32) {
    let a = degrees.to_radians();
    let mut samples = [[0.0_f32; 3]; 4];
    for (i, p) in samples.iter_mut().enumerate() {
        let angle = i as f32 * std::f32::consts::FRAC_PI_2;
        *p = [a.sin() * angle.cos(), a.sin() * angle.sin(), a.cos()];
        for value in p {
            *value = ((*value * 0.5 + 0.5) * 255.0).round() / 255.0 * 2.0 - 1.0;
        }
    }
    let mean = std::array::from_fn(|axis| samples.iter().map(|p| p[axis]).sum::<f32>() * 0.25);
    let variance = samples
        .iter()
        .map(|p| (p[0] - mean[0]).powi(2) + (p[1] - mean[1]).powi(2))
        .sum::<f32>()
        * 0.25;
    (mean, variance)
}

#[test]
fn water_material_budget_filters_reflected_light_without_erasing_broad_structure_gpu() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("material adapter");
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: wgpu::Features::FLOAT32_FILTERABLE,
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .expect("material device");

    let mut cases = Vec::new();
    for step in 0..=100 {
        cases.push(flat(step as f32 * 0.01, 0.5));
    }
    let mut oracles = Vec::new();
    for angle in [0.0, 5.0, 10.0, 20.0, 30.0, 45.0, 60.0] {
        let blocks = [normal_block(angle), normal_block(angle * 0.8), normal_block(angle * 1.2)];
        let oracle = (0.25 * blocks[0].1 + 0.04 * blocks[1].1 + 0.09 * blocks[2].1) * 0.05_f32.powi(2);
        let mut c = flat(0.04, 0.5);
        let packed = |i: usize| [blocks[i].0[0], blocks[i].0[1], blocks[i].0[2], 4.0];
        c.a = packed(0);
        c.b = packed(1);
        c.c = packed(2);
        oracles.push((cases.len(), oracle, angle));
        cases.push(c);
    }
    let native_start = cases.len();
    for normal in [[0.0, 0.0, 0.0], [0.3, 0.0, 0.4], [0.0, 0.0, 0.98], [0.7, -0.4, 1.2]] {
        for texels in [0.0, 0.5, 1.0] {
            let mut c = flat(0.04, 0.5);
            c.a = [normal[0], normal[1], normal[2], texels];
            c.b = c.a;
            c.c = c.a;
            cases.push(c);
        }
    }
    let native_end = cases.len();
    let continuity_start = cases.len();
    let mut mean = flat(0.04, 0.5);
    mean.a = [0.0, 0.0, 0.7, 0.0];
    for step in 0..=80 {
        mean.a[3] = step as f32 * 0.0625;
        mean.b = mean.a;
        mean.c = mean.a;
        cases.push(mean);
    }
    let continuity_end = cases.len();
    let roll_start = cases.len();
    // A 2.4 x 0.6 texel ellipse, in the middle of roughness admission.
    // Right multiplication by a camera roll changes its screen derivatives,
    // not the projected ellipse or the material it should select.
    for degrees in (0..=180).step_by(5) {
        let angle = (degrees as f32).to_radians();
        let mut c = flat(0.04, 0.5);
        c.a = [2.4 * angle.cos(), 0.6 * angle.sin(), 0.0, 0.0];
        c.b = [-2.4 * angle.sin(), 0.6 * angle.cos(), 0.0, 0.0];
        c.uv[2] = 1.0;
        cases.push(c);
    }
    let roll_end = cases.len();

    // The red target has broad 64-texel structure, green has 8-texel detail,
    // and blue is constant radiance. An area-averaged pyramid is independent
    // of the production cone filter whose result is measured below.
    const SIZE: u32 = 256;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("independent reflected resolution target"),
        size: wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 5,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba32Float,
        usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let mut pixels: Vec<[f32; 4]> = (0..SIZE * SIZE)
        .map(|i| {
            let y = (i / SIZE) as f32 + 0.5;
            [
                0.5 + 0.45 * (std::f32::consts::TAU * y / 64.0).sin(),
                0.5 + 0.45 * (std::f32::consts::TAU * y / 8.0).sin(),
                0.37,
                1.0,
            ]
        })
        .collect();
    for mip in 0..5 {
        let size = SIZE >> mip;
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                mip_level: mip,
                ..target.as_image_copy()
            },
            bytemuck::cast_slice(&pixels),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size * 16),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
        );
        if mip < 4 {
            let mut next = Vec::new();
            for y in 0..size / 2 {
                for x in 0..size / 2 {
                    next.push(std::array::from_fn(|channel| {
                        [(0, 0), (1, 0), (0, 1), (1, 1)]
                            .iter()
                            .map(|&(dx, dy)| pixels[((y * 2 + dy) * size + x * 2 + dx) as usize][channel])
                            .sum::<f32>()
                            * 0.25
                    }));
                }
            }
            pixels = next;
        }
    }
    let target_start = cases.len();
    for blur in [0.0, 0.04, 0.25, 1.0] {
        for y in 0..SIZE {
            cases.push(flat(blur, (y as f32 + 0.5) / SIZE as f32));
        }
    }
    let aperture_start = cases.len();
    for y in 0..SIZE {
        let mut c = flat(1.0, (y as f32 + 0.5) / SIZE as f32);
        c.gains[3] = 0.0;
        cases.push(c);
    }

    let helpers = [
        "ocean_material_variance",
        "ocean_overlay_variance",
        "ocean_overlay_footprint",
        "ocean_ray_uv_derivative",
        "ocean_planar_mip",
        "ocean_planar_radiance",
        "ocean_sun_response",
    ]
    .map(production_function)
    .join("\n");
    let source = format!(
        "{helpers}\n{}",
        r#"
struct Case {a:vec4f,b:vec4f,c:vec4f,gains:vec4f,uv:vec4f}
@group(0) @binding(0) var<storage,read> cases:array<Case>;
@group(0) @binding(1) var<storage,read_write> result:array<vec4f>;
@group(0) @binding(2) var reflected_texture:texture_2d<f32>;
@group(0) @binding(3) var linear:sampler;
@compute @workgroup_size(64) fn run(@builtin(global_invocation_id) id:vec3u) {
 if(id.x>=arrayLength(&cases)){return;}
 let c=cases[id.x];
 let baseline=ocean_material_variance(c.gains.z);
 var a=c.a.xyz;var b=c.b.xyz;var d=c.c.xyz;
 var texels=vec3f(c.a.w,c.b.w,c.c.w);
 var span=0.;
 if(c.uv.z>0.){
  span=ocean_overlay_footprint(c.a.xy,c.b.xy,0.);
  texels=vec3f(span);a=vec3f(0.,0.,0.7);b=a;d=a;
 }
 let overlay=ocean_overlay_variance(a,b,d,texels,c.gains.xy);
 let view=normalize(vec3f(0.,1.,-0.35));
 let ray=reflect(view,vec3f(0.,0.,1.));
 let peak=ocean_sun_response(vec3f(0.,0.,1.),-view,ray,ray,vec3f(0.),vec3f(0.),0.0274,0.5*(baseline+overlay));
 result[id.x*2u]=vec4f(baseline,overlay,select(baseline+overlay,span,c.uv.z>0.),peak);
 let projection=mat4x4f(vec4f(1.,0.,0.,0.),vec4f(0.,0.,0.,1.),vec4f(0.,1.,0.,0.),vec4f(0.));
 result[id.x*2u+1u]=vec4f(ocean_planar_radiance(reflected_texture,linear,c.uv.xy,projection,view,baseline+overlay,c.gains.w),1.);
}
"#
    );
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("production material budget and reflection kernels"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
        label: Some("water material oracle"),
        layout: None,
        module: &shader,
        entry_point: Some("run"),
        compilation_options: Default::default(),
        cache: None,
    });
    let input = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("normal samples and reflected target queries"),
        contents: bytemuck::cast_slice(&cases),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let bytes = cases.len() as u64 * 32;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("water material measurements"),
        size: bytes,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("water material readback"),
        size: bytes,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        min_filter: wgpu::FilterMode::Linear,
        mag_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let view = target.create_view(&Default::default());
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("water material target and samples"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: input.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: output.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(&sampler),
            },
        ],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups((cases.len() as u32).div_ceil(64), 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, bytes);
    queue.submit([encoder.finish()]);
    readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("material readback"));
    device.poll(wgpu::PollType::wait_indefinitely()).expect("material completion");
    let mapped = readback.get_mapped_range(..).unwrap();
    let measured = crate::readback::f32x4s(&mapped);
    assert!(measured.iter().flatten().all(|x| x.is_finite()));
    let budget = |case: usize| measured[2 * case];
    let color = |case: usize| measured[2 * case + 1];

    for i in 1..=100 {
        assert!(budget(i)[0] > budget(i - 1)[0], "EEP blur must remain monotonic");
        assert!(budget(i)[3] <= budget(i - 1)[3] + 1e-7, "a broader solar lobe must lower its peak");
    }
    assert!(budget(0)[0] >= 1e-6 && budget(100)[0] < 0.004, "bounded calm-to-rough material");
    assert!(budget(4)[0] > 10.0 * budget(0)[0], "default should materially differ from minimum");
    for (index, oracle, angle) in oracles {
        let estimated = budget(index)[1];
        assert!(
            estimated <= oracle + 0.000005,
            "conservative source-normal covariance: angle={angle}, estimated={estimated}, oracle={oracle}"
        );
        assert!(
            oracle - estimated < 0.00004,
            "quantization allowance must not discard most overlay energy: angle={angle}, estimated={estimated}, oracle={oracle}"
        );
        if angle >= 20.0 {
            assert!(estimated > 0.0, "minified genuine normal variation must reach the budget");
        }
    }
    for index in native_start..native_end {
        assert_eq!(
            budget(index)[1],
            0.0,
            "native-resolution non-unit authored normals must not create filtering variance"
        );
    }
    for index in continuity_start + 1..continuity_end {
        let previous = budget(index - 1)[1];
        let current = budget(index)[1];
        assert!(
            current >= previous && current - previous < 0.00002,
            "normal filtering admission must remain continuous"
        );
    }
    for index in roll_start..roll_end {
        assert!(
            (budget(index)[2] - 2.4).abs() < 2e-6,
            "camera roll must preserve the known projected ellipse"
        );
        assert!(
            (budget(index)[1] - budget(roll_start)[1]).abs() < 1e-8,
            "camera roll must not change EEP overlay filtering loss"
        );
    }
    let mut contrast = [[0.0; 2]; 4];
    for (case, values) in contrast.iter_mut().enumerate() {
        for y in 16..SIZE - 16 {
            let rgb = color(target_start + case * SIZE as usize + y as usize);
            assert!((rgb[2] - 0.37).abs() < 1e-5, "roughness must preserve constant reflected radiance");
            for channel in 0..2 {
                values[channel] += f64::from(rgb[channel] - 0.5).powi(2);
            }
        }
        for v in values {
            *v = (*v / f64::from(SIZE - 32)).sqrt();
        }
    }
    assert!(
        contrast[1][1] < 0.9 * contrast[0][1],
        "default blur must visibly filter fine reflected detail: {contrast:?}"
    );
    assert!(
        contrast[1][0] > 0.85 * contrast[0][0],
        "default must retain broad reflected structure: {contrast:?}"
    );
    assert!(contrast[3][1] < 0.25 * contrast[1][1], "high blur must still respond: {contrast:?}");
    for y in 0..SIZE {
        let rgb = color(aperture_start + y as usize);
        let original = 0.5 + 0.45 * (std::f32::consts::TAU * (y as f32 + 0.5) / 8.0).sin();
        assert!(
            (rgb[1] - original).abs() < 1e-5,
            "closed horizon aperture must retain its existing unfiltered path"
        );
    }
    eprintln!(
        "material variance min/default/max={:?}; reflected target RMS broad/fine={contrast:?}; sun peak min/default/max={:?}",
        [budget(0)[0], budget(4)[0], budget(100)[0]],
        [budget(0)[3], budget(4)[3], budget(100)[3]]
    );
}

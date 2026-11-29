//! Actual fragment derivatives and diagnostic material helpers, not a scene replay.
use crate::pipeline_cache::CachedPipelines;

fn helpers(source: &str) -> String {
    let source = source.replace("\r\n", "\n");
    let start = source.find("fn ocean_compare_triangle_normal(").expect("diagnostic start");
    let end = source[start..].find("fn water_pixel(").expect("diagnostic end") + start;
    let unit = source.find("fn water_unit(").expect("water unit vector");
    let unit_end = source[unit..].find("\n}").expect("water unit end") + unit + 2;
    format!("{}\n{}", &source[unit..unit_end], &source[start..end])
}

#[test]
fn water_ocean_compare_raster_extraction_crlf() {
    let source = include_str!("shaders/env.wgsl").replace("\r\n", "\n");
    assert_eq!(helpers(&source), helpers(&source.replace('\n', "\r\n")));
}

fn render_water_comparison(fragment: &str) -> Vec<[f32; 4]> {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("comparison adapter");
    eprintln!("comparison raster {:?}", adapter.get_info());
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).expect("comparison device");
    let source = format!(
        "{}\n{}\n{}",
        helpers(include_str!("shaders/env.wgsl")),
        r#"
struct Out { @builtin(position) clip:vec4<f32>, @location(0) world:vec3<f32> }
@vertex fn vs(@builtin(vertex_index) i:u32)->Out {
 let p=array<vec2<f32>,3>(vec2<f32>(-1.0,-1.0),vec2<f32>(3.0,-1.0),vec2<f32>(-1.0,3.0))[i];
 return Out(vec4<f32>(p,0.375,1.0),vec3<f32>(p,0.25*p.x-0.125*p.y));
}
"#,
        fragment
    );
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("production comparison helpers in fragment raster"),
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
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs"),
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
    let extent = wgpu::Extent3d {
        width: 64,
        height: 4,
        depth_or_array_layers: 1,
    };
    let texture = |format| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        })
    };
    let color = texture(wgpu::TextureFormat::Rgba32Float);
    let depth = texture(wgpu::TextureFormat::Depth32Float);
    let color_view = color.create_view(&Default::default());
    let depth_view = depth.create_view(&Default::default());
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 5120,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &color_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&pipeline);
        pass.draw(0..3, 0..1);
    }
    for (tex, offset, bytes_per_row, aspect) in [
        (&color, 0, 1024, wgpu::TextureAspect::All),
        (&depth, 4096, 256, wgpu::TextureAspect::DepthOnly),
    ] {
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: tex,
                mip_level: 0,
                origin: Default::default(),
                aspect,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset,
                    bytes_per_row: Some(bytes_per_row),
                    rows_per_image: Some(4),
                },
            },
            extent,
        );
    }
    queue.submit([encoder.finish()]);
    readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("comparison map"));
    device.poll(wgpu::PollType::wait_indefinitely()).expect("comparison poll");
    let mapped = readback.get_mapped_range(..).expect("comparison bytes");
    let pixels = crate::readback::f32x4s(&mapped[..4096]);
    for bytes in mapped[4096..].as_chunks::<4>().0 {
        assert_eq!(f32::from_le_bytes(*bytes).to_bits(), 0.375f32.to_bits());
    }
    pixels
}

#[test]
fn water_ocean_compare_raster_material_identity_gpu() {
    let pixels = render_water_comparison(
        r#"
@fragment fn fs(in:Out)->@location(0) vec4<f32> {
 let geometry=ocean_compare_triangle_normal(dpdx(in.world),dpdy(in.world));
 let optical=normalize(vec3<f32>(0.5,0.25,1.0));
 let baseline=vec3<f32>(0.125,0.25,0.375);
 let column=u32(in.clip.x)/8u;
 let mode=array<f32,8>(0.0,1.0,2.0,3.0,4.0,1.0,1.0,1.0)[column];
 let weight=array<f32,8>(1.0,1.0,1.0,1.0,1.0,0.0,1.0,0.5)[column];
 let degenerate=ocean_compare_triangle_normal(vec3<f32>(0.0),vec3<f32>(0.0));
 let n=select(geometry,degenerate,column==6u);
 return vec4<f32>(ocean_compare_material(baseline,mode,weight,n,optical),1.0);
}
"#,
    );
    let geometry = glam::Vec3::new(-0.25, 0.125, 1.0).normalize() * 0.5 + glam::Vec3::splat(0.5);
    let optical = glam::Vec3::new(0.5, 0.25, 1.0).normalize() * 0.5 + glam::Vec3::splat(0.5);
    let base = glam::Vec3::new(0.125, 0.25, 0.375);
    for (i, pixel) in pixels.iter().enumerate() {
        let col = (i % 64) / 8;
        let expected = match col {
            1 => geometry,
            2 => optical,
            6 => glam::Vec3::new(0.5, 0.5, 1.0),
            7 => base.lerp(geometry, 0.5),
            _ => base,
        };
        assert!(pixel.iter().all(|x| x.is_finite()));
        assert_eq!(pixel[3].to_bits(), 1f32.to_bits(), "coverage {i}");
        for c in 0..3 {
            if matches!(col, 0 | 3 | 4 | 5) {
                assert_eq!(pixel[c].to_bits(), expected[c].to_bits(), "identity {i}:{c}");
            } else {
                assert!(
                    (pixel[c] - expected[c]).abs() < 2e-6,
                    "normal {i}:{c} {} != {}",
                    pixel[c],
                    expected[c]
                );
            }
        }
    }
    eprintln!(
        "comparison fragment: 256 covered pixels; baseline/non-diagnostic/zero-weight bit identity; raster vs optical normals; finite degenerate normal; unchanged depth"
    );
}

#[test]
fn water_spectral_swell_lighting_raster_gpu() {
    // Synthetic tilted water facet. Use the production gate and shading
    // helpers at both sides of the distance transfer and at the horizon.
    let pixels = render_water_comparison(
        r#"
@fragment fn fs(in:Out)->@location(0) vec4<f32> {
    let column=u32(in.clip.x)/8u;
    let row=u32(in.clip.y);
    let radius=array<f32,8>(64.0,128.0,160.0,192.0,224.0,256.0,448.0,1024.0)[column];
    let near_height=0.5*(1.0-smoothstep(128.0,256.0,radius));
    var raster_height=0.75;
    if(column==6u){raster_height=-0.25;}
    if(column==7u){raster_height=0.0;}
    let flags=vec2<f32>(select(0.0,1.0,(row&1u)!=0u),select(0.0,1.0,(row&2u)!=0u));
    let weight=ocean_swell_light_weights(vec4<f32>(7.0,1.0,flags),vec2<f32>(0.0,radius));
    let view=normalize(vec3<f32>(0.8,0.0,-0.6));
    let normal=normalize(vec3<f32>(0.125,0.0,1.0));
    let sky=ocean_swell_sky_ray(view,normal,normal,weight.y);
    return vec4<f32>(weight.xy,ocean_swell_lit_crest(near_height,raster_height,weight.x),sky.z);
}
"#,
    );
    let view = glam::Vec3::new(0.8, 0., -0.6);
    let normal = glam::Vec3::new(0.125, 0., 1.).normalize();
    for (i, pixel) in pixels.iter().enumerate() {
        let col = (i % 64) / 8;
        let row = i / 64;
        let ramp = [0., 0., 0.15625, 0.5, 0.84375, 1., 1., 1.][col];
        let crest_weight = if row & 1 != 0 { ramp } else { 0. };
        let sky_weight = if row & 2 != 0 { ramp } else { 0. };
        let near_height = 0.5 * (1. - ramp);
        let mesh_height = match col {
            6 => -0.25,
            7 => 0.,
            _ => 0.75,
        };
        let crest = f32::max(0., near_height * (1. - crest_weight) + mesh_height * crest_weight);
        let sky_normal = glam::Vec3::Z.lerp(normal, 0.6 + 0.4 * sky_weight).normalize();
        let sky_z = view.reflect(sky_normal).z.abs();
        let expected = [crest_weight, sky_weight, crest, sky_z];
        for (actual, expected) in pixel.iter().zip(expected) {
            assert!((actual - expected).abs() < 2e-6, "swell lighting row={row} col={col}: {pixel:?}");
        }
    }
}

#[test]
fn water_planar_wave_bend_rotates_with_the_camera() {
    let pixels = render_water_comparison(
        r#"
@fragment fn fs(in:Out)->@location(0) vec4<f32> {
    // A camera facing +Y with X right and Z up. Rotate the whole scene
    // around Z; the same tilted facet must bend the same screen pixels.
    let projection=mat4x4<f32>(vec4<f32>(1,0,0,0),vec4<f32>(0,0,0,1),
                               vec4<f32>(0,1,0,0),vec4<f32>(0,0,0,0));
    let turn=mat4x4<f32>(vec4<f32>(0,1,0,0),vec4<f32>(-1,0,0,0),
                         vec4<f32>(0,0,1,0),vec4<f32>(0,0,0,1));
    let v=normalize(vec3<f32>(0.1,1.0,-0.4));
    let n=normalize(vec3<f32>(0.08,-0.04,1.0));
    let sky=reflect(v,n);
    let a=ocean_planar_bend(projection,v,sky,9.0,1.0);
    let rotated=ocean_planar_bend(projection*transpose(turn),(turn*vec4<f32>(v,0)).xyz,(turn*vec4<f32>(sky,0)).xyz,9.0,1.0);
    let flat=ocean_planar_bend(projection,v,vec3<f32>(v.xy,-v.z),9.0,1.0);
    let dry=ocean_planar_bend(projection,v,sky,0.0,0.0);
    let grazing=ocean_planar_bend(projection,vec3<f32>(0.0,1.0,0.0),sky,9.0,1.0);
    let behind=ocean_planar_bend(projection,-v,sky,9.0,1.0);
    return vec4<f32>(length(a),distance(a,rotated),length(flat),length(dry)+length(grazing)+length(behind));
}
"#,
    );
    for pixel in pixels {
        assert!(pixel[0] > 0.01 && pixel[0] < 0.07, "bounded visible bend {pixel:?}");
        assert!(pixel[1] < 1e-6, "yaw changed screen distortion {pixel:?}");
        assert_eq!(&pixel[2..], &[0.0, 0.0], "flat, dry, horizon or negative-W bend");
    }
}

#[test]
fn water_spectral_swell_contrast_bounds_indirect_and_preserves_flat_water_gpu() {
    let pixels = render_water_comparison(
        r#"
@fragment fn fs(in:Out)->@location(0) vec4<f32> {
    let i=u32(in.clip.x)/8u;
    let h=array<f32,8>(0.12,0.0,0.12,-0.12,10.0,-10.0,0.24,-0.24)[i];
    let row=u32(in.clip.y);
    let control=array<f32,4>(0.0,1.0,2.0,3.0)[row];
    let radius=select(320.0,128.0,i==0u);
    let weight=ocean_swell_light_weights(vec4<f32>(7.0,1.0,0.0,control),vec2<f32>(radius,0.0)).z;
    let ocean=vec4<f32>(0.04,-0.025,0.9989,h);
    let scale=ocean_swell_indirect_scale(ocean,0.04,7.0,vec2<f32>(1.0,0.0),weight);
    let elevated=ocean_swell_indirect_scale(ocean,0.4,7.0,vec2<f32>(1.0,0.0),weight);
    let reversed=ocean_swell_indirect_scale(ocean,0.04,90.0,vec2<f32>(-1.0,0.0),weight);
    let flat=ocean_swell_indirect_scale(vec4<f32>(0.0,0.0,1.0,h),0.04,90.0,vec2<f32>(1.0,0.0),weight);
    return vec4<f32>(scale,elevated,reversed,flat);
}
"#,
    );
    for (i, pixel) in pixels.iter().enumerate() {
        let col = i % 64 / 8;
        let enabled = i / 64 >= 2 && col > 0;
        let h: f32 = [0.12, 0., 0.12, -0.12, 10., -10., 0.24, -0.24][col];
        let relief = if enabled { h / h.hypot(0.08) } else { 0. };
        let expected = 1. + 0.16 * relief;
        assert!((pixel[0] - expected).abs() < 2e-6, "contrast {i}: {pixel:?}");
        assert!((0.84..=1.16).contains(&pixel[0]));
        let face = if enabled { 0.105 * 0.04 / 0.04_f32.hypot(0.020) } else { 0. };
        assert!((pixel[1] - (1. + face)).abs() < 2e-6, "lit wave face {i}: {pixel:?}");
        assert!((pixel[2] - (1. - face)).abs() < 2e-6, "opposite wave face {i}: {pixel:?}");
        assert_eq!(pixel[3], 1., "level facet seen from above {i}");
    }
}

#[test]
fn water_ocean_compare_glint_params_gpu() {
    use wgpu::util::DeviceExt;
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("glint adapter");
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).expect("glint device");
    eprintln!("glint params GPU {:?}", adapter.get_info());
    let env = include_str!("shaders/env.wgsl").replace("\r\n", "\n");
    let begin = env.find("fn ocean_compare_glint_params(").expect("glint helper");
    let end = env[begin..].find("// These diagnostic helpers").expect("glint end") + begin;
    let brdf_begin = env.find("fn legacy_water_punctual(").expect("punctual");
    let brdf_end = env[brdf_begin..].find("// Vertical metres").expect("punctual end") + brdf_begin;
    let source = format!(
        "{}\n{}\n{}",
        &env[begin..end],
        &env[brdf_begin..brdf_end],
        r#"
const PI:f32=3.141592653589793;
struct Input { controls:vec4<f32>, sample:vec4<f32> }
@group(0) @binding(0) var<storage,read> inputs:array<Input>;
@group(0) @binding(1) var<storage,read_write> outputs:array<vec4<f32>>;
@compute @workgroup_size(64) fn main(@builtin(global_invocation_id) id:vec3<u32>){
 if(id.x>=arrayLength(&inputs)){return;}
 let c=inputs[id.x].controls;let s=inputs[id.x].sample;
 let result=ocean_compare_glint_params(c.x,s.x,c.y,c.z,c.w);
 let n=normalize(vec3<f32>(0.04,-0.025,1.0));
 let v=normalize(vec3<f32>(0.15,-0.8,0.6));let l=normalize(vec3<f32>(0.1,0.8,0.6));
 let rough=clamp(clamp(c.w,0.02,1.0)*0.65+s.x*0.06,0.035,0.25);
 let base=legacy_water_punctual(n,v,l,rough,vec3<f32>(1.0)).x;
 var candidate=base;
 if(result.y>0.0){candidate=mix(base,legacy_water_punctual(n,v,l,result.x,vec3<f32>(1.0)).x,result.y);}
 outputs[id.x]=vec4<f32>(result,base,candidate);
}
"#
    );
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("actual glint params and punctual"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &shader,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let mut cases = Vec::<[[f32; 4]; 2]>::new();
    for mode in [0., 3., 4., 5.] {
        for amp in [0., 0.001, 0.5, 1., 2.] {
            for blend in [0., 0.37, 1.] {
                for blur in [0., 0.02, 0.1, 0.3, 1.] {
                    for fp in [0., 0.225, 0.3, 0.45, 0.75, 1., 8.] {
                        cases.push([[mode, amp, blend, blur], [fp, 0., 0., 0.]]);
                    }
                }
            }
        }
    }
    let input = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&cases),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let size = cases.len() as u64 * 16;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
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
        ],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups((cases.len() as u32).div_ceil(64), 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &read, 0, size);
    queue.submit([encoder.finish()]);
    read.map_async(wgpu::MapMode::Read, .., |r| r.expect("glint map"));
    device.poll(wgpu::PollType::wait_indefinitely()).expect("glint poll");
    let mapped = read.get_mapped_range(..).expect("glint bytes");
    let actual = crate::readback::f32x4s(&mapped);
    let smooth = |a: f64, b: f64, x: f64| {
        let t = ((x - a) / (b - a)).clamp(0., 1.);
        t * t * (3. - 2. * t)
    };
    let mut changes = 0;
    for (case, v) in cases.iter().zip(&actual) {
        let [mode, amp, blend, blur] = case[0].map(f64::from);
        let fp = f64::from(case[1][0]);
        let valid = (mode == 3. || mode == 5.) && amp > 0. && (blend == 0. || blend == 1.);
        let expected = if valid {
            let a = 1. - smooth(0.225, 0.45, fp);
            let b = a + (1. - a) * (1. - smooth(0.5, 1., fp));
            let missing = amp * amp * ((1. - a * a) * 1.1619777086e-5 + (1. - b * b) * 2.4108897131e-5);
            let weight = (missing / (1.1619777086e-5 + 2.4108897131e-5)).clamp(0., 1.);
            let base = (blur.clamp(0.02, 1.) * 0.65).clamp(0.035, 0.25);
            let k = if mode == 5. { 0. } else { 0.004 };
            [((base.powi(4) + k * missing).sqrt().sqrt()).clamp(0.035, 0.25), weight]
        } else {
            [0., 0.]
        };
        assert!(v.iter().all(|x| x.is_finite()));
        for c in 0..2 {
            assert!((f64::from(v[c]) - expected[c]).abs() < 2e-6, "case {case:?}: {v:?} vs {expected:?}");
        }
        if expected[1] == 0. {
            assert_eq!(v[2].to_bits(), v[3].to_bits(), "zero-delta identity {case:?}");
        } else if v[2].to_bits() != v[3].to_bits() {
            changes += 1;
        }
    }
    assert!(changes > 0, "candidate must actually change some direct-sun response");
    eprintln!(
        "glint actual GPU cases={} changed={} zero-mode/amplitude/omitted-energy and unsettled-blend identity passed",
        cases.len(),
        changes
    );
}

#[test]
fn water_spectral_sun_filters_source_and_pixel_without_clipping_gpu() {
    let pixels = render_water_comparison(
        r#"
@fragment fn fs(input:Out)->@location(0) vec4<f32> {
    let n = vec3<f32>(0.0, 0.0, 1.0);
    let ray = normalize(vec3<f32>(0.0, 1.0, 0.15));
    let view = reflect(-ray, n);
    let delta = (input.clip.x - 32.0) * 0.002;
    let sun = normalize(ray + vec3<f32>(delta, 0.0, 0.0));
    let zero = vec3<f32>(0.0);
    let dx = vec3<f32>(0.05, 0.0, 0.0);
    return vec4<f32>(
        ocean_sun_response(n, view, sun, ray, zero, zero, 0.025, 0.0),
        ocean_sun_response(n, view, sun, ray, dx, zero, 0.025, 0.0),
        ocean_sun_response(n, view, sun, ray, zero, zero, 0.025, 2e-4),
        ocean_sun_response(n, view, -sun, ray, zero, zero, 0.025, 0.0)
    );
}
"#,
    );
    let center = pixels[31];
    assert!(center[0] > center[1] && center[0] > center[2] && center[2] > 0.);
    assert!(pixels[8][1] > pixels[8][0]); // filtering widens the flanks
    let mut integral = [0.; 2];
    for (i, pixel) in pixels[..64].iter().enumerate() {
        assert!(pixel.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v)));
        assert_eq!(pixel[3], 0.);
        if i < 31 {
            assert!(pixel[0] < pixels[i + 1][0]); // no flat-topped peak
        }
        for j in 0..2 {
            integral[j] += pixel[j];
        }
    }
    assert!((integral[1] / integral[0] - 1.0_f32).abs() < 0.01);
}

#[test]
fn water_reflection_variance_matches_the_resolved_ray_tilt_gpu() {
    // Use a small physical tilt so the squared angular-gain comparison is in
    // the same linear regime as the unresolved-slope covariance.
    let pixels = render_water_comparison(
        r#"
@fragment fn fs(input:Out)->@location(0) vec4<f32> {
    let restoration=clamp((input.clip.x-0.5)/63.0,0.0,1.0);
    let up=vec3<f32>(0.,0.,1.);
    let normal=normalize(vec3<f32>(0.01,0.,1.));
    let ray=ocean_swell_sky_ray(-up,normal,normal,restoration);
    let full=reflect(-up,normal);
    return vec4<f32>(ray.x*ray.x/(full.x*full.x),ocean_reflection_variance(1.,restoration),
                     ocean_reflection_variance(1.,0.),ocean_reflection_variance(1.,1.));
}"#,
    );
    for pixel in pixels {
        assert!((pixel[0] - pixel[1]).abs() < 0.0002, "ray tilt and variance disagree: {pixel:?}");
        assert!((pixel[2] - 0.36).abs() < 1e-6 && (pixel[3] - 1.).abs() < 1e-6);
    }
}

#[test]
fn water_ripple_lod_preserves_total_optical_variance_gpu() {
    fn section<'a>(source: &'a str, first: &str, next: &str) -> &'a str {
        let start = source.find(first).expect(first);
        &source[start..start + source[start..].find(next).expect(next)]
    }

    let common = include_str!("shaders/common.wgsl");
    let env = include_str!("shaders/env.wgsl");
    let sample = section(common, "const OCEAN_RIPPLE_GAIN:", "fn ocean_displacement(");
    let weights = section(common, "fn ocean_optical_weight(", "// Analytic spectral tensor");
    let trace = section(env, "const MICRO_SLOPE_TRACE", "// These diagnostic helpers");
    // Exercise the analytic two-band variance retained for offline glint comparisons.
    // The live directional filter is checked against its actual FFT moments.
    // Orthogonal short/long slopes give an exact reference at every LOD.
    // Band 1 contains both components and band 2 contains the same long one.
    let fragment = format!(
        r#"
struct OceanSample {{d:vec3<f32>, dx:vec3<f32>, dy:vec3<f32>}}
struct Frame {{camera_pos:vec4<f32>,misc:vec4<f32>}}
struct Micro {{state:vec4<f32>}}
struct Wave {{micro_wave:Micro}}
struct Fx {{caustic_center:vec4<f32>, wave_frame:Wave}}
var<private> frame:Frame; var<private> water_fx:Fx; var<private> flags:u32;
const ripple_position=vec2<f32>(0.0);const ripple_level=20.0;
fn ocean_optical_bed(p:vec2<f32>,level:f32)->vec2<f32> {{return vec2<f32>(1.0,12.0);}}
fn water_fx_on(bit:u32)->bool {{return (flags & bit)!=0u;}}
fn ocean_height_sample_factor(p:vec2<f32>,level:f32,band:u32,factor:vec3<f32>)->OceanSample {{
 let amp=water_fx.wave_frame.micro_wave.state.y; let s=sqrt(MICRO_SLOPE_TRACE)*amp;
 return OceanSample(vec3<f32>(0.),vec3<f32>(0.,0.,select(0.,s.x,band==1u)),vec3<f32>(0.,0.,s.y));
}}
fn ocean_mix_shoreward(p:vec2<f32>,level:f32,s:OceanSample)->OceanSample {{return s;}}
{sample}
{weights}
{trace}
@fragment fn fs(input:Out)->@location(0) vec4<f32> {{
 let row=u32(input.clip.y);
 flags=array<u32,4>(1u,2048u,2049u,2049u)[row];
 water_fx.wave_frame.micro_wave.state.y=select(1.,0.,row==2u);
 let ocean_wave_footprint=input.clip.x/48.;
 let p=vec2<f32>(0.); let a=ocean_optical_height_sample(p,20.,1u); let b=ocean_optical_height_sample(p,20.,2u);
 let f=ocean_optical_weight(1u,ocean_wave_footprint); let g=ocean_optical_weight(2u,ocean_wave_footprint);
 let slope=vec2<f32>(a.dx.z*f+b.dx.z*g,a.dy.z*f+b.dy.z*g);
 let missing=ocean_missing_micro_trace(water_fx.wave_frame.micro_wave.state.y*OCEAN_RIPPLE_GAIN,f,f+g);
 return vec4<f32>(dot(slope,slope),select(0.,missing,water_fx_on(1u) && water_fx_on(2048u)),dot(MICRO_SLOPE_TRACE,vec2<f32>(1.)),0.);
}}"#
    );
    let pixels = render_water_comparison(&fragment);
    assert!(
        pixels[..192].iter().all(|p| p[1] == 0.0),
        "traditional water, waves off, and zero fine-wave amplitude"
    );
    let active = &pixels[192..];
    let total = active[0][0];
    assert!(
        total > 25.0 * active[0][2] && active[0][1] == 0.0,
        "the resolved wind spectrum has optical gain"
    );
    assert_eq!(active.last().unwrap()[0], 0.0, "the largest footprint filters both bands");
    for pixel in active {
        assert!(
            (pixel[0] + pixel[1] - total).abs() < total * 1e-5,
            "lost or double-counted LOD energy: {pixel:?}"
        );
    }
}

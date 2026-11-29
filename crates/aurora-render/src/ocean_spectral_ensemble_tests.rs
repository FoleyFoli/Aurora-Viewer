//! Registered linear-field ensemble, not unit-normal or image statistics.
use wgpu::util::DeviceExt;
const SIDE: usize = 64;
const POINTS: usize = SIDE * SIDE;
#[derive(Clone, Copy)]
struct Case {
    major: f32,
    minor: f32,
    angle: f32,
    rotation: [f32; 2],
    blend: f32,
}
fn request(c: Case) -> [[f32; 4]; 4] {
    let (s, cosa) = c.angle.sin_cos();
    [
        [c.major * cosa, c.major * s, -c.minor * s, c.minor * cosa],
        [c.rotation[0], c.rotation[1], c.rotation[0], c.rotation[1]],
        [c.blend, 0., 0., 0.],
        [0.; 4],
    ]
}
fn rotate(p: [f32; 2], r: [f32; 2]) -> [f32; 2] {
    [r[0] * p[0] - r[1] * p[1], r[1] * p[0] + r[0] * p[1]]
}
// Values are GPU-produced half texels decoded exactly, not a second f32 texture.
type Mips = Vec<Vec<[[f32; 3]; 3]>>;
fn bilinear(mips: &Mips, p: [f32; 2], level: usize, layer: usize) -> ([f32; 3], [f32; 3]) {
    let n = 128usize >> level;
    let u = (p[0] / 256. + 0.5 / 128.) * n as f32 - 0.5;
    let v = (p[1] / 256. + 0.5 / 128.) * n as f32 - 0.5;
    let x = u.floor() as i32;
    let y = v.floor() as i32;
    let fx = u - u.floor();
    let fy = v - v.floor();
    let get = |xx: i32, yy: i32| mips[level][yy.rem_euclid(n as i32) as usize * n + xx.rem_euclid(n as i32) as usize][layer];
    let a = get(x, y);
    let b = get(x + 1, y);
    let c = get(x, y + 1);
    let d = get(x + 1, y + 1);
    let value = std::array::from_fn(|k| (a[k] * (1. - fx) + b[k] * fx) * (1. - fy) + (c[k] * (1. - fx) + d[k] * fx) * fy);
    let error =
        std::array::from_fn(|k| ((b[k] - a[k]).abs().max((d[k] - c[k]).abs()) + (c[k] - a[k]).abs().max((d[k] - b[k]).abs())) / 256.);
    (value, error)
}
fn cpu_filtered(mips: &Mips, p: [f32; 2], c: Case) -> ([[f32; 3]; 3], [[f32; 3]; 3]) {
    let taps = ((c.major / c.minor.max(2.)).ceil().clamp(1., 16.)) as usize;
    let lod = ((c.minor.max(c.major / taps as f32) / 2.).max(1.)).log2().clamp(0., 7.);
    let lo = lod.floor() as usize;
    let hi = (lo + 1).min(7);
    let f = lod - lo as f32;
    let (s, cosa) = c.angle.sin_cos();
    let mut result = [[0.; 3]; 3];
    let mut result_error = [[0.; 3]; 3];
    for i in 0..taps {
        let off = c.major * ((i as f32 + 0.5) / taps as f32 - 0.5);
        let q = [p[0] + cosa * off, p[1] + s * off];
        let local = rotate(q, [c.rotation[0], -c.rotation[1]]);
        let mut a = [[0.; 3]; 3];
        let mut error = [[0.; 3]; 3];
        for (layer, value) in a.iter_mut().enumerate() {
            let (low, le) = bilinear(mips, local, lo, layer);
            let (high, he) = bilinear(mips, local, hi, layer);
            for k in 0..3 {
                value[k] = low[k] * (1. - f) + high[k] * f;
                // Validation target:8 fractional filter-weight bits, plus f32 reserve.
                // This is an explicit accuracy gate, not a WGSL/backend guarantee.
                error[layer][k] = le[k] * (1. - f) + he[k] * f + (high[k] - low[k]).abs() / 256. + 0.000002;
            }
        }
        let r = c.rotation;
        let dx = std::array::from_fn::<_, 3, _>(|k| a[1][k] * r[0] - a[2][k] * r[1]);
        let dy = std::array::from_fn::<_, 3, _>(|k| a[1][k] * r[1] + a[2][k] * r[0]);
        let ex = std::array::from_fn::<_, 3, _>(|k| error[1][k] * r[0].abs() + error[2][k] * r[1].abs());
        let ey = std::array::from_fn::<_, 3, _>(|k| error[1][k] * r[1].abs() + error[2][k] * r[0].abs());
        for (layer, value) in [error[0], ex, ey].iter().enumerate() {
            let world = [
                value[0] * r[0].abs() + value[1] * r[1].abs(),
                value[0] * r[1].abs() + value[1] * r[0].abs(),
                value[2],
            ];
            for k in 0..3 {
                result_error[layer][k] += world[k] / taps as f32;
            }
        }
        for (layer, value) in [a[0], dx, dy].iter().enumerate() {
            let xy = rotate([value[0], value[1]], r);
            let world = [xy[0], xy[1], value[2]];
            for k in 0..3 {
                result[layer][k] += world[k] / taps as f32;
            }
        }
    }
    (result, result_error)
}
fn slope_delta_rms(left: &[[f32; 4]], right: &[[f32; 4]]) -> f64 {
    assert_eq!(left.len(), POINTS * 3);
    assert_eq!(right.len(), left.len());
    let mut square = 0.0;
    for (left, right) in left.as_chunks::<3>().0.iter().zip(right.as_chunks::<3>().0) {
        assert!(left.iter().chain(right).flatten().all(|v| v.is_finite()));
        for layer in 1..=2 {
            square += (f64::from(left[layer][2]) - f64::from(right[layer][2])).powi(2);
        }
    }
    (square / POINTS as f64).sqrt()
}
#[test]
fn water_ocean_spectral_registered_direction_ensemble_gpu() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    eprintln!("registered spectral {:?}", adapter.get_info());
    let mut ocean = crate::ocean::OceanGpu::new(&device);
    ocean.enable_distant(true);
    ocean.spectral.enabled = true;
    ocean.prepare(
        &queue,
        crate::WaterEffects {
            experimental_ocean: true,
            micro_amplitude: 0.,
            ..Default::default()
        },
        8.,
    );
    let mut cases = Vec::new();
    for (rotation, blend) in [([1., 0.], 0.), ([0., 1.], 0.), ([1., 0.], 0.37)] {
        for major in [24., 48., 96.] {
            for angle in [0., std::f32::consts::FRAC_PI_2] {
                cases.push(Case {
                    major,
                    minor: 1.,
                    angle,
                    rotation,
                    blend,
                });
            }
        }
    }
    cases.extend([
        Case {
            major: 48.,
            minor: 1.,
            angle: std::f32::consts::FRAC_PI_4,
            rotation: [1., 0.],
            blend: 0.,
        },
        Case {
            major: 4096.,
            minor: 0.001,
            angle: 0.,
            rotation: [1., 0.],
            blend: 0.,
        },
        Case {
            major: 0.,
            minor: 0.,
            angle: 0.,
            rotation: [1., 0.],
            blend: 0.,
        },
    ]);
    // Leave the original registered cases and independent midpoint oracle intact.
    let registered = cases.len();
    let settled = Case {
        major: 0.,
        minor: 0.,
        angle: 0.,
        rotation: [1., 0.],
        blend: 0.,
    };
    let mut boundaries = Vec::new();
    for (minor, angle) in [(1_f32, 0.), (0., 0.), (8., std::f32::consts::FRAC_PI_4)] {
        for n in 1..=16 {
            let major = n as f32 * minor.max(2.);
            let before = Case {
                major: major - 0.00001,
                minor,
                angle,
                ..settled
            };
            let after = Case {
                major: major + 0.00001,
                ..before
            };
            boundaries.push((before, after));
        }
    }
    // Integer mip boundaries (especially the manual/hardware LOD1 splice),
    // and axis sign/diagonal ties and nearly circular eigenvalue crossing.
    for major in [64., 128., 256.] {
        boundaries.push((
            Case {
                major: major - 0.00002,
                minor: 1.,
                ..settled
            },
            Case {
                major: major + 0.00002,
                minor: 1.,
                ..settled
            },
        ));
    }
    for angle in [0., std::f32::consts::FRAC_PI_4, std::f32::consts::FRAC_PI_2] {
        let a = Case {
            major: 17.1,
            minor: 1.,
            angle: angle - 0.000001,
            ..settled
        };
        boundaries.push((
            a,
            Case {
                angle: angle + 0.000001,
                ..a
            },
        ));
    }
    boundaries.push((
        Case {
            major: 8.00001,
            minor: 8.,
            ..settled
        },
        Case {
            major: 8.00001,
            minor: 8.,
            angle: std::f32::consts::FRAC_PI_2,
            ..settled
        },
    ));
    boundaries.push((settled, Case { major: 0.00001, ..settled }));
    for &(a, b) in &boundaries {
        cases.extend([a, b]);
    }
    let source = include_str!("shaders/ocean_distant.wgsl").replace("\r\n", "\n");
    assert_eq!(
        source,
        source.replace("\n", "\r\n").replace("\r\n", "\n"),
        "native LF/CRLF extraction equivalence"
    );
    let guard = source[source.find("fn ocean_spectral_correction(").unwrap()..source.find(" let xx=jx.x*jx.x").unwrap()]
        .replace("fn ocean_spectral_correction(", "fn guard_probe(")
        + "return OceanSample(vec3<f32>(0.0,0.0,-1.0),vec3<f32>(0.0),vec3<f32>(0.0));}";
    let endpoints = &source[source.find("fn ocean_spectral_lookup(").unwrap()..source.find("fn ocean_spectral_correction(").unwrap()];
    // Interpose only the lookup declaration in the test module. All tap math and
    // production sampling remain the extracted shader, not a second implementation.
    let endpoints = endpoints.replacen("fn ocean_spectral_lookup(", "fn production_lookup(", 1);
    let body =
        &source[source.find(" let xx=jx.x*jx.x").unwrap()..source.find(" let base=ocean_sample_scale(ocean_band_sample(p,0u)").unwrap()];
    let shader_source = format!(
        r#"
struct OceanSample {{d:vec3<f32>,dx:vec3<f32>,dy:vec3<f32>}}
struct Family {{rotations:vec4<f32>,state:vec4<f32>}}
struct Wave {{macro_wave:Family}}
struct Fx {{caustic_center:vec4<f32>,wave_frame:Wave,ocean_compare:vec4<f32>}}
struct Frame {{camera_pos:vec4<f32>}}
var<private> frame:Frame;
var<private> water_fx:Fx;
struct Request {{axes:vec4<f32>,rotations:vec4<f32>,params:vec4<f32>,reserved:vec4<f32>}}
@group(0) @binding(0) var<storage,read> requests:array<Request>;
@group(0) @binding(1) var<storage,read_write> output:array<vec4<f32>>;
@group(0) @binding(40) var ocean_spectral:texture_2d_array<f32>;
@group(0) @binding(41) var ocean_spectral_sampler:sampler;
fn ocean_rotate(p:vec2<f32>,r:vec2<f32>)->vec2<f32>{{return vec2<f32>(r.x*p.x-r.y*p.y,r.y*p.x+r.x*p.y);}}
fn water_fx_on(bit:u32)->bool{{return true;}}
fn ocean_shore_sample(p:vec2<f32>,level:f32)->vec3<f32>{{return vec3<f32>(1.0,0.0,0.0);}}
fn ocean_sample_scale(s:OceanSample,q:vec3<f32>)->OceanSample{{return OceanSample(s.d*q.x,s.dx*q.x+s.d*q.y,s.dy*q.x+s.d*q.z);}}
fn ocean_visible_optical_normal(p:vec2<f32>,level:f32,fp:f32)->vec3<f32>{{return vec3<f32>(0.0,0.0,1.0);}}
{guard}
{endpoints}
var<private> probe_mode:f32;
var<private> probe_uv:vec2<f32>;
fn ocean_spectral_lookup(uv:vec2<f32>,layer:i32,lod:f32)->vec4<f32>{{
 if(probe_mode==1.0 && lod>=1.0){{return textureSampleLevel(ocean_spectral,ocean_spectral_sampler,uv,layer,lod);}}
 if(probe_mode==2.0){{return production_lookup(probe_uv,layer,2.0);}}
 return production_lookup(uv,layer,lod);
}}
fn filtered(p:vec2<f32>,level:f32,jx:vec2<f32>,jy:vec2<f32>)->OceanSample{{
{body}
 return filtered;
}}
@compute @workgroup_size(64) fn main(@builtin(global_invocation_id) id:vec3<u32>){{
 if(id.x>={count}u){{return;}}
 let req=requests[id.x/{points}u];let i=id.x%{points}u;
 let p=vec2<f32>(512.0)+(vec2<f32>(f32(i%64u),f32(i/64u))+vec2<f32>(0.37,0.61))*4.0;
 water_fx.caustic_center=vec4<f32>(0.0,0.0,1.0,0.0);water_fx.wave_frame.macro_wave=Family(req.rotations,vec4<f32>(8.0,1.0,req.params.x,0.0));
 probe_mode=req.reserved.x;
 probe_uv=p/256.0+vec2<f32>(0.5/128.0);
 let a=filtered(p,20.0,req.axes.xy,req.axes.zw);
 output[id.x*3u]=vec4<f32>(a.d,0.0);output[id.x*3u+1u]=vec4<f32>(a.dx,0.0);output[id.x*3u+2u]=vec4<f32>(a.dy,0.0);
}}
@compute @workgroup_size(64) fn guards(@builtin(global_invocation_id) id:vec3<u32>){{
 if(id.x>=9u){{return;}}frame.camera_pos=vec4<f32>(0.0);water_fx.caustic_center=vec4<f32>(0.0,0.0,1.0,0.0);water_fx.ocean_compare=vec4<f32>(7.0,1.0,0.0,0.0);
 var p=vec2<f32>(512.0);var jx=vec2<f32>(96.0,0.0);var jy=vec2<f32>(0.0,1.0);var fp=96.0;
 if(id.x==0u){{jx.x=bitcast<f32>(0x7fc00000u);}}if(id.x==1u){{jy.y=bitcast<f32>(0x7f800000u);}}if(id.x==2u){{jx.x=1e9;}}
 if(id.x==3u){{jx=vec2<f32>(0.0);jy=jx;}}if(id.x==4u){{water_fx.ocean_compare.x=0.0;}}if(id.x==5u){{water_fx.ocean_compare.y=0.0;}}
 if(id.x==6u){{p=vec2<f32>(64.0,0.0);}}if(id.x==7u){{fp=bitcast<f32>(0x7fc00000u);}}if(id.x==8u){{p.x=bitcast<f32>(0x7fc00000u);}}
 var variance=0.0;var height=0.0;let correction=guard_probe(p,20.0,fp,jx,jy,vec3<f32>(1.,0.,0.),0.,&variance,&height);output[{count}u*3u+id.x]=vec4<f32>(0.,0.,select(1.,-1.,correction.d.z<0.),f32(id.x));
}}
"#,
        count = cases.len() * POINTS,
        points = POINTS
    );
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("registered production filter body"),
        source: wgpu::ShaderSource::Wgsl(shader_source.into()),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &shader,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let guard_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("production fail-closed guard"),
        layout: None,
        module: &shader,
        entry_point: Some("guards"),
        compilation_options: Default::default(),
        cache: None,
    });
    let requests: Vec<_> = cases.iter().copied().map(request).collect();
    let input = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&requests),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let size = ((cases.len() * POINTS * 3 + 9) * 16) as u64;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let texture_read = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 786432,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bind = |input: &wgpu::Buffer, output: &wgpu::Buffer| {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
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
                wgpu::BindGroupEntry {
                    binding: 40,
                    resource: wgpu::BindingResource::TextureView(&ocean.spectral.view),
                },
                wgpu::BindGroupEntry {
                    binding: 41,
                    resource: wgpu::BindingResource::Sampler(&ocean.spectral.sampler),
                },
            ],
        })
    };
    let group = bind(&input, &output);
    let guard_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &guard_pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry {
            binding: 1,
            resource: output.as_entire_binding(),
        }],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    ocean.encode(&mut encoder);
    let mut offset = 0;
    for mip in 0..8 {
        let n = 128u32 >> mip;
        let row = (n * 8).div_ceil(256) * 256;
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &ocean.spectral.texture,
                mip_level: mip,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &texture_read,
                layout: wgpu::TexelCopyBufferLayout {
                    offset,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(n),
                },
            },
            wgpu::Extent3d {
                width: n,
                height: n,
                depth_or_array_layers: 3,
            },
        );
        offset += u64::from(row * n * 3);
    }
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups((cases.len() * POINTS).div_ceil(64) as u32, 1, 1);
        pass.set_pipeline(&guard_pipeline);
        pass.set_bind_group(0, &guard_group, &[]);
        pass.dispatch_workgroups(1, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &read, 0, size);
    queue.submit([encoder.finish()]);
    // Pair 32 is the recorded near-isotropic crossing of mip 2 on native.
    // Same compiled main entry point and FFT texture, separate runtime dispatches.
    const MIP_PAIR: usize = 32;
    let (a, b) = boundaries[MIP_PAIR];
    assert!(a.major < 8. && b.major > 8. && a.minor == 8. && b.minor == 8.);
    let mut pair = [request(a), request(b)];
    let probe_input = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("pair 32 runtime sampling controls"),
        contents: bytemuck::cast_slice(&pair),
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
    });
    let output_descriptor = |usage| wgpu::BufferDescriptor {
        label: None,
        size: 0,
        usage,
        mapped_at_creation: false,
    };
    let probe_size = (2 * POINTS * 3 * 16) as u64;
    let probe_output = device.create_buffer(&wgpu::BufferDescriptor {
        size: probe_size,
        ..output_descriptor(wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC)
    });
    let probe_read = device.create_buffer(&wgpu::BufferDescriptor {
        size: probe_size,
        ..output_descriptor(wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST)
    });
    let probe_bind = bind(&probe_input, &probe_output);
    for (mode, label) in [(1., "old-fractional"), (0., "new-integer-blend"), (2., "locked-UV-LOD2")] {
        pair.iter_mut().for_each(|req| req[3][0] = mode);
        queue.write_buffer(&probe_input, 0, bytemuck::cast_slice(&pair));
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &probe_bind, &[]);
            pass.dispatch_workgroups((2 * POINTS).div_ceil(64) as u32, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&probe_output, 0, &probe_read, 0, probe_size);
        queue.submit([encoder.finish()]);
        probe_read.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let bytes = probe_read.get_mapped_range(..).unwrap();
        let values = crate::readback::f32x4s(&bytes);
        let (left, right) = values.split_at(POINTS * 3);
        let rms = slope_delta_rms(left, right);
        eprintln!("spectral mip pair {MIP_PAIR} {label}: dz slope delta RMS={rms:.12e}");
        // The historical fractional path need not jump on other adapters.
        assert!(mode == 1. || rms < 5e-6, "pair {MIP_PAIR} {label}: {rms}");
        drop(bytes);
        probe_read.unmap();
    }
    read.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    texture_read.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let texture_bytes = texture_read.get_mapped_range(..).unwrap();
    let bytes = read.get_mapped_range(..).unwrap();
    let values = crate::readback::f32x4s(&bytes);
    for (i, value) in values[cases.len() * POINTS * 3..].iter().enumerate() {
        let expected = [0., 0., if i == 3 { -1. } else { 1. }, i as f32];
        assert_eq!(value.map(f32::to_bits), expected.map(f32::to_bits), "production guard{i}");
    }
    let mut mips = Vec::new();
    let mut offset = 0;
    for mip in 0..8 {
        let n = 128usize >> mip;
        let row = (n * 8).div_ceil(256) * 256;
        let mut level = vec![[[0.; 3]; 3]; n * n];
        for (i, sample) in level.iter_mut().enumerate() {
            for (layer, components) in sample.iter_mut().enumerate() {
                for (k, value) in components.iter_mut().enumerate() {
                    let b = offset + layer * row * n + (i / n) * row + (i % n) * 8 + k * 2;
                    *value = super::half_value(u16::from_le_bytes([texture_bytes[b], texture_bytes[b + 1]]));
                }
            }
        }
        mips.push(level);
        offset += row * n * 3;
    }
    // For the explicit8bit-filter validation target, a convex bilinear
    // then mip blend perturbs any component by <=3/256 of its global range.
    // Rotation can sum two components twice; factor4 bounds that tensor transform.
    let ranges: [f32; 3] = std::array::from_fn(|layer| {
        let mut lo = f32::INFINITY;
        let mut hi = f32::NEG_INFINITY;
        for level in &mips {
            for sample in level {
                for v in sample[layer] {
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
            }
        }
        hi - lo
    });
    let bounds = ranges.map(|r| r * 12. / 256. + 0.000002);
    let mut traces = Vec::new();
    let mut variance_bounds = Vec::new();
    let mut max_error = [0.0f32; 3];
    for (case, c) in cases[..registered].iter().copied().enumerate() {
        let mut gpu_trace = 0.;
        let mut cpu_trace = 0.;
        let mut absolute_bound = 0.0;
        let mut cpu_sum = [0.; 2];
        let mut gpu_sum = [0.; 2];
        let mut error_sum = [0.; 2];
        for i in 0..POINTS {
            let p = [512. + ((i % SIDE) as f32 + 0.37) * 4., 512. + ((i / SIDE) as f32 + 0.61) * 4.];
            let (expected, local_bound) = cpu_filtered(&mips, p, c);
            let actual = &values[(case * POINTS + i) * 3..(case * POINTS + i + 1) * 3];
            for (layer, (a, e)) in actual.iter().zip(expected.iter()).enumerate() {
                for k in 0..3 {
                    assert!(a[k].is_finite());
                    let error = (a[k] - e[k]).abs();
                    max_error[layer] = max_error[layer].max(error);
                    assert!(
                        error <= local_bound[layer][k],
                        "case{case} p{i} layer{layer} lane{k} {a:?} vs{e:?} error{error} bound{}",
                        local_bound[layer][k]
                    );
                }
            }
            for k in 0..2 {
                let av = f64::from(actual[k + 1][2]);
                let ev = f64::from(expected[k + 1][2]);
                gpu_trace += av * av;
                cpu_trace += ev * ev;
                let eps = f64::from(local_bound[k + 1][2]);
                absolute_bound += (2. * eps * ev.abs() + eps * eps) / POINTS as f64;
                gpu_sum[k] += av / POINTS as f64;
                cpu_sum[k] += ev / POINTS as f64;
                error_sum[k] += eps / POINTS as f64;
            }
        }
        gpu_trace /= POINTS as f64;
        cpu_trace /= POINTS as f64;
        for k in 0..2 {
            gpu_trace -= gpu_sum[k] * gpu_sum[k];
            cpu_trace -= cpu_sum[k] * cpu_sum[k];
            absolute_bound += 2. * cpu_sum[k].abs() * error_sum[k] + error_sum[k] * error_sum[k];
        }
        assert!((gpu_trace - cpu_trace).abs() <= absolute_bound, "variance case{case}");
        eprintln!(
            "registered case{case} major={} minor={} angle={} rotation={:?} blend={} GPUtrace={gpu_trace:.12e} CPUtrace={cpu_trace:.12e} variance_bound={absolute_bound:.4e}",
            c.major, c.minor, c.angle, c.rotation, c.blend
        );
        traces.push((gpu_trace, cpu_trace));
        variance_bounds.push(absolute_bound);
    }
    for row in 0..3 {
        let x = row * 2;
        let cpu_ratio = traces[x + 1].1 / traces[x].1;
        let gpu_ratio = traces[x + 1].0 / traces[x].0;
        assert!(cpu_ratio > 1., "reference directional nonvacuity");
        // Reference-derived ratio gate: propagate the local8bit-filter/f32 error envelope,
        // not an unrelated changed-normal or generic ratio threshold.
        let reference_gap = traces[x + 1].1 - traces[x].1;
        assert!(
            reference_gap > variance_bounds[x] + variance_bounds[x + 1],
            "reference gap must exceed representation uncertainty"
        );
        let ratio_lo = (traces[x + 1].1 - variance_bounds[x + 1]) / (traces[x].1 + variance_bounds[x]);
        let ratio_hi = (traces[x + 1].1 + variance_bounds[x + 1]) / (traces[x].1 - variance_bounds[x]);
        assert!(gpu_ratio >= ratio_lo && gpu_ratio <= ratio_hi, "reference-derived ratio interval");
        eprintln!(
            "registered major={} reference ratio interval=[{ratio_lo:.8},{ratio_hi:.8}]",
            cases[x].major
        );
        assert!(traces[x + 1].0 > traces[x].0, "GPU must preserve reference directional sign");
        assert!(
            (traces[x + 1].0 - traces[x].0 - reference_gap).abs() < variance_bounds[x] + variance_bounds[x + 1],
            "registered directional gap"
        );
        eprintln!("registered major={} CPU_Y/X={cpu_ratio:.8} GPU_Y/X={gpu_ratio:.8}", cases[x].major);
        let r = x + 6;
        let rotated_cpu = traces[r + 1].1 / traces[r].1;
        let rotated_gpu = traces[r + 1].0 / traces[r].0;
        let rotated_lo = (traces[r + 1].1 - variance_bounds[r + 1]) / (traces[r].1 + variance_bounds[r]);
        let rotated_hi = (traces[r + 1].1 + variance_bounds[r + 1]) / (traces[r].1 - variance_bounds[r]);
        assert!(
            rotated_hi < 1.,
            "90degree reference must reverse directional ordering beyond uncertainty"
        );
        assert!(
            rotated_gpu >= rotated_lo && rotated_gpu <= rotated_hi,
            "90degree endpoint swap interval"
        );
        eprintln!(
            "registered rotated90 major={} CPU_Y/X={rotated_cpu:.8} GPU_Y/X={rotated_gpu:.8} interval=[{rotated_lo:.8},{rotated_hi:.8}]",
            cases[x].major
        );
        for (a, b) in [(x, x + 12), (x + 1, x + 13)] {
            for i in 0..POINTS {
                for layer in 0..3 {
                    let av = &values[(a * POINTS + i) * 3 + layer];
                    let bv = &values[(b * POINTS + i) * 3 + layer];
                    for (av, bv) in av[..3].iter().zip(&bv[..3]) {
                        assert!(
                            (av - bv).abs() <= 32. * f32::EPSILON * ranges[layer],
                            "equal endpoint blend identity"
                        );
                    }
                }
            }
        }
    }
    let mut worst = 0.0_f64;
    for (pair, &(a, b)) in boundaries.iter().enumerate() {
        let start = (registered + pair * 2) * POINTS * 3;
        let middle = start + POINTS * 3;
        let end = middle + POINTS * 3;
        let rms = slope_delta_rms(&values[start..middle], &values[middle..end]);
        worst = worst.max(rms);
        // Mechanism gate (not a replacement for the unchanged pointwise accuracy oracle):
        // separated from the 1.33e-4 legacy 1->2 jump, with room for sampler rounding.
        assert!(
            rms < 5e-6,
            "continuity pair{pair} major{}->{} minor{} angle{}->{} rms{rms}",
            a.major,
            b.major,
            a.minor,
            a.angle,
            b.angle
        );
    }
    eprintln!(
        "spectral continuity: {} x{POINTS} registered boundary pairs; worst dz slope delta RMS={worst:.8e}",
        boundaries.len()
    );
    eprintln!(
        "registered {} cases x{POINTS}={} source points; max component error={max_error:?}, representation bounds={bounds:?}; no normal statistics or frame timing",
        registered,
        registered * POINTS
    );
}

#[test]
fn water_ocean_spectral_registered_admission_rejections_gpu() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    let mut gpu = crate::water_effects::WaterGpu::new(&device, 128);
    let ground = crate::WaterGround {
        ocean_far_requested: true,
        ocean_compare: crate::OceanCompare::Spectral,
        ocean_gain_layout: true,
        ocean_support: Some(std::sync::Arc::new(crate::ocean_support::Support {
            origin: [-384.; 2],
            controls: vec![[20., 1.]; 384 * 384].into(),
        })),
        ocean_far_support: Some(std::sync::Arc::new(crate::ocean_support_far::FarSupport {
            origin: [-768.; 2],
            controls: vec![[20., 1.]; 192 * 192].into(),
            ledger: Default::default(),
        })),
        ..Default::default()
    };
    for step in 0..11 {
        let mut g = ground.clone();
        let mut eye = glam::Vec2::ZERO;
        let mut settings = crate::WaterEffects {
            experimental_ocean: true,
            ..Default::default()
        };
        match step {
            1 => eye = glam::Vec2::splat(200.),
            3 => g.ocean_far_support = None,
            4 => {
                g.ocean_far_support = Some(std::sync::Arc::new(crate::ocean_support_far::FarSupport {
                    origin: [-768.; 2],
                    controls: vec![[20., 1.]; 2].into(),
                    ledger: Default::default(),
                }))
            }
            5 => {
                g.ocean_far_support = Some(std::sync::Arc::new(crate::ocean_support_far::FarSupport {
                    origin: [f32::NAN, 0.],
                    controls: vec![[20., 1.]; 192 * 192].into(),
                    ledger: Default::default(),
                }))
            }
            6 => settings.waves = false,
            7 => g.ocean_gain_layout = false,
            8 => g.ocean_compare = crate::OceanCompare::Baseline,
            9 => settings.macro_amplitude = 0.,
            _ => {}
        }
        gpu.prepare(&device, &queue, settings, 8., eye, &g, &[], &[]);
        // This flag is assigned exactly from the CURRENT compare_uniform.x==7.
        assert_eq!(
            gpu.ocean.spectral.enabled,
            [0, 2, 10].contains(&step),
            "current CPU mode7 admission step{step}"
        );
    }
    eprintln!(
        "registered admission:11current CPU states PASS, including retained Arc out-of-coverage/refused metadata/lost snapshot/settings/layout/token/zero amplitude and recovery"
    );
}

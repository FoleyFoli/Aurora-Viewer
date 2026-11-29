//! A reflected striped target viewed across two joined water meshes and an underwater shelf.
use crate::pipeline_cache::CachedPipelines;

pub(super) fn check_handoff(device: &wgpu::Device, queue: &wgpu::Queue, capture: &wgpu::TextureView, sampler: &wgpu::Sampler) {
    let env = include_str!("shaders/env.wgsl");
    let optics = &env[env.find("fn ocean_optical_footprint(").unwrap()..env.find("fn ocean_sky_cone_ray(").unwrap()];
    let shore = &env[env.find("fn water_planar_shore_weight(").unwrap()..env.find("// Limited offline").unwrap()];
    let planar = &env
        [env.find("        let planar_depth=").unwrap()..env.find("    } else if (frame.misc.y > 0.5 && !(water_fx_on(2048u)").unwrap()];
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("water reflection mesh handoff"),
        source: wgpu::ShaderSource::Wgsl(
            format!(
                "{optics}\n{shore}\n{}\n{planar}\nreturn vec4f(radiance.r,footprint,confidence,1.); }}",
                r#"
struct Frame { motion_vp:mat4x4f }
const frame=Frame(mat4x4f(vec4f(1.,0.,0.,0.),vec4f(0.,0.,0.,1.),vec4f(0.,1.,0.,0.),vec4f(0.)));
fn water_fx_on(b:u32)->bool {return b==1u || b==2048u;}
// This fixture has no reflected depth; the production fallback is unchanged.
fn ocean_reflector_coverage(uv:vec2f,level:f32)->f32{return 0.;}
fn ocean_planar_resolve(surface:vec3f,level:f32,ray:vec3f,uv:vec2f)->vec4f{return vec4f(0.);}
@group(0) @binding(0) var water_refl_tex:texture_2d<f32>;
@group(0) @binding(1) var lin_clamp:sampler;
struct Out { @builtin(position) clip:vec4f, @location(0) source:vec2f, @location(1) world_pos:vec3f,
             @location(2) @interpolate(flat) camera:f32, @location(3) @interpolate(flat) level:f32, @location(4) @interpolate(flat) reference:u32 }
@vertex fn vs(@builtin(vertex_index) vertex:u32,@builtin(instance_index) instance:u32)->Out {
    // Sixteen segments per side in the reference. The mixed mesh replaces
    // the right side by one chord, sharing the complete edge with the left.
    let right=(instance&1u)==1u;
    let count=select(16u,1u,right && (instance&2u)!=0u);
    let index=min(vertex/6u,count);
    let corner=array<vec2u,6>(vec2u(0,0),vec2u(0,1),vec2u(1,0),vec2u(1,0),vec2u(0,1),vec2u(1,1))[vertex%6u];
    let x=select(-16.,0.,right)+16.*f32(min(index+corner.x,count))/f32(count);
    let y=mix(5.,100.,f32(corner.y));
    let eye_case=(instance/4u)%4u;
    let camera=array<f32,4>(2.,3.,0.25,0.08)[eye_case];
    let scale=select(1.,camera/2.,eye_case>=2u);
    let world=vec3f(x*scale,y*scale,scale*0.55*sin(0.392699*x)-camera);
    return Out(vec4f(world.x,world.z,0.001,world.y),world.xy,world,camera,0.,instance/16u);
}
@fragment fn fs(in:Out)->@location(0) vec4f {
    let uv=in.clip.xy/256.;
    let view_vec=normalize(in.world_pos);
    let mesh=mat2x2f(dpdx(in.source),dpdy(in.source));
    let source=vec3f(in.source,-in.camera);
    var axes=ocean_optical_footprint(source,source.y,vec3f(2./256.,0.,0.),vec3f(0.,0.,-2./256.),mesh);
    if(in.reference==1u){
        // v43 blended the face derivatives back in below one metre.
        let w=smoothstep(0.15,1.,in.camera);
        let rx=vec2f(2./256.,0.)*source.y;
        let ry=source.y*source.xy/source.z*(2./256.);
        axes=mat2x2f(mix(mesh[0],rx,w),mix(mesh[1],ry,w));
    }
    let footprint=max(length(axes[0]+axes[1]),length(axes[0]-axes[1]));
    // A long striped reflection is broken up by resolved sloping facets.
    // The subpixel part broadens the source in the production HDR cone filter.
    let grain_scale=select(1.,in.camera/2.,in.camera<1.);
    let resolved=1.-smoothstep(0.225*grain_scale,0.45*grain_scale,footprint);
    let n=normalize(vec3f(0.,0.12*resolved,1.));
    let reflected=reflect(view_vec,n);
    let sky_dir=vec3f(reflected.xy,abs(reflected.z));
    let environment_variance=0.0008*(1.-resolved*resolved);
    let optical_bed=vec2f(1.,4.);
    let exposed_break=0.; // Four-metre shelf, outside the depth-limited swash.
    let horizon_aperture=1.;
    let legacy_water=false;
    let dmod=1.;
    let surf_dist=length(in.world_pos);
    // The left side sees a near-surface object, the right open depth. The
    // mirrored tree is present across both, over the same surveyed water.
    let d0=select(0.,1.,in.source.x<0.);
    let refr_dist=surf_dist+0.165/abs(view_vec.z);
    var radiance=vec3f(0.1);
    var solar_sky_share=1.0;
    var sky_fallback_weight=1.0;
"#
            )
            .into(),
        ),
    });
    let pipeline = device.create_render_pipeline_cached(&wgpu::RenderPipelineDescriptor {
        label: Some("water reflection handoff"),
        layout: None,
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs"),
            buffers: &[],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs"),
            targets: &[Some(wgpu::TextureFormat::Rgba32Float.into())],
            compilation_options: Default::default(),
        }),
        multiview_mask: None,
        cache: None,
    });
    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(capture),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });
    let extent = wgpu::Extent3d {
        width: 256,
        height: 256,
        depth_or_array_layers: 1,
    };
    let color = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: crate::readback::readback_size(256 * 256 * 16 * 16),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    let view = color.create_view(&Default::default());
    for case in 0..16 {
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.draw(0..96, case * 2..case * 2 + 2);
        }
        encoder.copy_texture_to_buffer(
            color.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &read,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: u64::from(case) * 256 * 256 * 16,
                    bytes_per_row: Some(256 * 16),
                    rows_per_image: None,
                },
            },
            extent,
        );
    }
    queue.submit([encoder.finish()]);
    read.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let map = read.get_mapped_range(..).unwrap();
    let samples = crate::readback::f32x4s(&map);
    let mut controls = [[0.0f32; 2]; 4];
    for (eye, frames) in samples.chunks_exact(2 * 256 * 256).enumerate() {
        let (fine, mixed) = frames.split_at(256 * 256);
        let mut squared = [0.; 2];
        let mut min_confidence = 1.0f32;
        let mut count = 0;
        for row in 146..166 {
            for col in 126..130 {
                let a = fine[row * 256 + col];
                let b = mixed[row * 256 + col];
                assert!(a[1] > 0. && b[1] > 0., "water mesh missing");
                min_confidence = min_confidence.min(b[2]);
                for i in 0..2 {
                    squared[i] += (a[i] - b[i]).powi(2);
                }
                count += 1;
            }
        }
        let rms = squared.map(|v| (v / count as f32).sqrt());
        eprintln!(
            "reflection at {}m eye, dense vs mixed mesh: radiance RMS {}, footprint RMS {}, minimum capture weight {}",
            [2.0, 3.0, 0.25, 0.08][eye % 4],
            rms[0],
            rms[1],
            min_confidence
        );
        if eye < 4 {
            controls[eye] = rms;
            assert!(rms[0] < 0.025 && rms[1] < 0.012, "reflection follows tessellation");
        } else if eye >= 6 {
            let current = controls[eye - 4];
            eprintln!("old/new near-level radiance RMS: {} / {}", rms[0], current[0]);
            assert!(current[0] < rms[0] * 0.35, "grazing reflection retains a mesh-dependent edge");
        }
        assert!(min_confidence > 0.999, "submerged foreground removes the reflection");
    }
}

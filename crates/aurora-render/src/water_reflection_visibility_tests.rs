//! A vertical wall and a horizontal overhang with an opening in a bright sky capture.
use super::ReflectionMips;

#[test]
fn water_planar_visibility_resolves_a_near_wall_without_covering_open_sky_gpu() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("reflection adapter");
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).expect("reflection device");
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let (width, height) = (128, 64);
    let (surface, mips) = ReflectionMips::new(&device, width, height, &sampler);
    let depth = device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("wall, overhang and open sky capture depth"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&Default::default());
    let env = include_str!("shaders/env.wgsl");
    let visibility = &env[env.find("fn ocean_planar_project(").unwrap()..env.find("fn ocean_planar_resolve(").unwrap()];
    let radiance = &env[env.find("fn ocean_ray_uv_derivative(").unwrap()..env.find("fn ocean_sky_cone_ray(").unwrap()];
    let wet_support = env[env.find("fn ocean_reflector_coverage(").unwrap()..env.find("// pbrPunctual (").unwrap()]
        .replace("water_refl_depth", "capture_depth")
        .replace("lin_clamp", "linear")
        .replace("frame.params.y", "20.0");
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("finite planar visibility"),
        source: wgpu::ShaderSource::Wgsl(
            format!(
                "{visibility}\n{radiance}\n{wet_support}\n{}",
                r#"
@vertex fn vs(@builtin(vertex_index) i:u32)->@builtin(position) vec4f {
    return vec4f(array<vec2f,3>(vec2f(-1.,-1.),vec2f(3.,-1.),vec2f(-1.,3.))[i],0.,1.);
}
struct Fixture { @location(0) color:vec4f, @builtin(frag_depth) depth:f32 }
@fragment fn fs(@builtin(position) p:vec4f)->Fixture {
    let wall = p.x < 64.0 && p.y < 32.0;
    let uv=p.xy/vec2f(128.,64.);
    if(p.x>=8. && p.x<40. && p.y>=42. && p.y<56.){
        // Two adjoining opaque faces at very different depths, both dark.
        return Fixture(vec4f(0.04,0.04,0.04,1.),select(0.1/12.,0.1/24.,p.x>=24.));
    }
    if(uv.x>0.72 && uv.x<0.93 && uv.y>0.36 && uv.y<0.48 && !(uv.x>0.85 && uv.x<0.878)){
        // The underside is the horizontal plane z=1. From the reflected eye
        // at z=-1, its forward distance is 2/(1-2*v), unlike the fixed-depth wall.
        return Fixture(vec4f(vec3f(0.1875),1.),0.1*(1.-2.*uv.y)/2.);
    }
    return Fixture(vec4f(vec3f(select(1.0,0.02,wall)),1.0),select(0.,0.1/12.,wall));
}
@group(0) @binding(0) var capture_depth:texture_depth_2d;
@group(0) @binding(1) var capture:texture_2d<f32>;
@group(0) @binding(2) var linear:sampler;
@group(0) @binding(3) var<storage,read_write> result:array<vec4f>;
@compute @workgroup_size(1)
fn check(@builtin(global_invocation_id) id:vec3u) {
    // Reflected eye at (0,0,-1), +Y forward. Reversed, infinite projection.
    let vp=mat4x4f(vec4f(1,0,0,0),vec4f(0,0,0,1),vec4f(0,1,0,0),vec4f(0,1,0.1,0));
    let inv=mat4x4f(vec4f(1,0,0,0),vec4f(0,0,1,0),vec4f(0,0,-10,10),vec4f(0,1,0,0));
    if(id.x>=17u){
        // The same wall covers the light in both views. Receivers in front
        // cast toward it; a receiver beyond it is already in open light.
        let origin=array<vec3f,5>(vec3f(-1.,10.,0.), vec3f(-1.,18.,0.),
            vec3f(6.8,10.,0.),vec3f(8.2,10.,0.),vec3f(1.,100.,0.))[id.x-17u];
        var direction=normalize(vec3f(0.,1.,0.08));
        if(id.x==19u || id.x==20u){direction=normalize(vec3f(0.30,1.,0.40));}
        if(id.x==21u){direction=normalize(vec3f(2.,1.,0.05));}
        result[id.x]=vec4f(ocean_light_visibility(capture_depth,linear,vp,origin,direction),0.,0.,0.);return;
    }
    if(id.x>=14u){
        let x=array<f32,3>(23.5,24.5,17.5)[id.x-14u];
        let uv=vec2f(x,48.5)/vec2f(128.,64.);
        let depth=ocean_planar_depth_at(capture_depth,uv);
        let face=ocean_planar_unproject(inv,uv,depth);
        let ray=normalize(face-vec3f(0.,0.,-1.));
        // Each ray reaches the measured center in exactly 2 m. The two
        // edge neighborhoods cannot support a continuous plane between faces.
        result[id.x]=ocean_planar_surface_hit(capture_depth,vp*vec4f(face-2.*ray,1.),vp*vec4f(ray,0.),uv,depth);
        return;
    }
    if(id.x>=5u && id.x<11u){
        let pixels=array<vec2f,6>(vec2f(63.75,31.75),vec2f(64.25,31.75),vec2f(63.75,32.25),
            vec2f(64.25,32.25),vec2f(0.,0.),vec2f(128.,64.));
        let uv=pixels[id.x-5u]/vec2f(128.,64.);
        let ray=normalize(ocean_planar_unproject(inv,uv,0.1/12.) - vec3f(0.,0.,-1.));
        let receiver=vec3f(0.,0.,-1.)+ray*4.0;
        result[id.x]=vec4f(ocean_planar_candidate(capture_depth,linear,inv,uv,vec3f(0.,10.,0.)),
            ocean_light_visibility(capture_depth,linear,vp,receiver,ray),ocean_reflector_coverage(uv,20.),ocean_reflector_coverage(uv,25.));
        return;
    }
    var origin:vec3f;var ray:vec3f;
    if(id.x>=11u){
        origin=vec3f(select(6.8,8.2,id.x==12u),10.,0.);
        ray=normalize(vec3f(0.30,1.,0.40));
    }else{
        let start_x=array<f32,5>(-1.,1.4,-0.2,0.9,-1.)[id.x];
        let slope=array<f32,5>(0.2,0.2,0.5,-0.2,0.2)[id.x];
        origin=vec3f(start_x,select(10.,18.,id.x==4u),0.);
        ray=normalize(vec3f(slope,1.0,0.08));
    }
    let uv=ocean_planar_project(vp*vec4f(ray,0.)).xy;
    let local=ocean_planar_local_hit(capture_depth,linear,vp,inv,origin,ray,uv);
    if(id.x==13u){
        let size=vec2f(textureDimensions(capture_depth));
        let center=(floor(local.xy*size)+0.5)/size;
        let d=ocean_planar_depth_at(capture_depth,center);
        result[id.x]=vec4f(local.xy,d,ocean_planar_unproject(inv,center,d).z);
        return;
    }
    let original=ocean_planar_radiance(capture,linear,uv,vp,ray,0.0025,1.).r;
    var corrected=original;
    if(local.z>0.){corrected=mix(original,ocean_planar_radiance(capture,linear,local.xy,vp,ray,0.0025,local.w).r,local.z);}
    result[id.x]=vec4f(original,corrected,local.z,local.w);
}
"#
            )
            .into(),
        ),
    });
    let raster = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs"),
            buffers: &[],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs"),
            targets: &[Some(wgpu::TextureFormat::Rgba16Float.into())],
            compilation_options: Default::default(),
        }),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        primitive: Default::default(),
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });
    let compute = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &shader,
        entry_point: Some("check"),
        compilation_options: Default::default(),
        cache: None,
    });
    let bytes = 22 * 16;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: bytes,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: bytes,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let entries = [
        wgpu::BindingResource::TextureView(&depth),
        wgpu::BindingResource::TextureView(&mips.sampled),
        wgpu::BindingResource::Sampler(&sampler),
        output.as_entire_binding(),
    ];
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &compute.get_bind_group_layout(0),
        entries: &std::array::from_fn::<_, 4, _>(|i| wgpu::BindGroupEntry {
            binding: i as u32,
            resource: entries[i].clone(),
        }),
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &surface,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0.),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&raster);
        pass.draw(0..3, 0..1);
    }
    mips.encode(&mut encoder);
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&compute);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(22, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &read, 0, bytes);
    queue.submit([encoder.finish()]);
    read.map_async(wgpu::MapMode::Read, .., |result| result.expect("map visibility results"));
    device.poll(wgpu::PollType::wait_indefinitely()).expect("reflection poll");
    let mapped = read.get_mapped_range(..).unwrap();
    let values = crate::readback::f32x4s(&mapped);
    eprintln!("planar wall/sky [old radiance, corrected radiance, confidence, finite cone scale]: {values:?}");
    let wall = values[0];
    assert!(
        wall[0] > 0.9 && wall[1] < 0.08 && wall[2] > 0.99 && (wall[3] - 2.0 / 12.0).abs() < 0.001,
        "near wall: {wall:?}"
    );
    for (sample, expected) in values[5..11].iter().zip([0.5625, 0.1875, 0.1875, 0.0625, 0.25, 0.0]) {
        assert!(
            (sample[0] - expected).abs() < 0.001,
            "bilinear coverage {sample:?} expected {expected}"
        );
    }
    for (sample, expected) in values[5..11].iter().zip([0.5625, 0.1875, 0.1875, 0.0625, 1.0, 0.0]) {
        assert!(
            (sample[2] - expected).abs() < 0.001,
            "shallow wall footprint {sample:?}, expected {expected}"
        );
        assert_eq!(sample[3], 0.0, "another water plane cannot prove a reflected wall");
    }
    // Open texels can supply analytic solar radiance. Opaque texels and a
    // clamped corner covered by the wall have zero visible sky.
    for (sample, clear) in values[5..11].iter().zip([0.4375, 0.8125, 0.8125, 0.9375, 0.0, 1.0]) {
        assert!((sample[1] - clear).abs() < 0.001, "visible sky {sample:?}, expected {clear}");
    }
    for (label, v) in ["open sky", "ray clears the wall", "silhouette depth jump", "wall behind ray origin"]
        .into_iter()
        .zip(&values[1..5])
    {
        assert_eq!(v[2], 0.0, "false positive for {label}: {v:?}");
        assert_eq!(v[0], v[1], "fallback changed for {label}");
    }
    let roof = values[11];
    assert!(
        roof[0] > 0.9 && (roof[1] - 0.1875).abs() < 0.01 && roof[2] > 0.99,
        "roof radiance: {roof:?}"
    );
    let opening = values[12];
    assert!(
        opening[0] > 0.9 && opening[2] == 0.0 && opening[1] == opening[0],
        "roof opening: {opening:?}"
    );
    // Ray/plane intersection in world space is (7.55, 12.5, 1), projected
    // to (0.802, 0.42). Allow the spatial uncertainty of the depth texel.
    let hit = values[13];
    assert!(
        (hit[0] - 0.802).abs() < 2.0 / 128.0 && (hit[1] - 0.42).abs() < 2.0 / 64.0,
        "roof hit UV: {hit:?}"
    );
    assert!(
        (hit[2] - 0.1 / 12.5).abs() < 0.001 && (hit[3] - 1.0).abs() < 0.001,
        "roof underside depth: {hit:?}"
    );
    for (value, expected) in values[17..].iter().zip([0., 1., 0., 1., 1.]) {
        assert!(
            (value[0] - expected).abs() < 0.001,
            "receiver-to-light visibility {value:?}, expected {expected}"
        );
    }
    assert_eq!(values[14], [0.0; 4], "fit bridged near side of opaque depth step");
    assert_eq!(values[15], [0.0; 4], "fit bridged far side of opaque depth step");
    assert!((values[16][3] - 2.0).abs() < 0.001, "same-face positive control: {:?}", values[16]);
}

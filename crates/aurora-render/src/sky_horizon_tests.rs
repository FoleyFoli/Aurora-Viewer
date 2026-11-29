//! Sample the production sky and its foreground / celestial composite using
//! the same packed directions as the viewer on either side of sunset.
use super::*;

#[test]
fn low_sun_and_moon_light_the_horizon_through_the_dominant_light_handoff_gpu() {
    let _lock = crate::test_gpu::lock();
    let adapter = pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default())).expect("sky adapter");
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: wgpu::Features::FLOAT32_FILTERABLE,
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .expect("sky device");

    let src = source()
        + r#"
@group(0) @binding(220) var<storage,read_write> sky_samples:array<vec4<f32>>;
// Directions in this fixture use zero azimuth for the sun. Excluding the
// disc here measures the directional atmosphere itself.
fn clear_solar_sample(azimuth: f32, elevation: f32) -> vec4f {
    let az = radians(azimuth);
    let el = asin(frame.sky_sun.z) + radians(elevation);
    let ray = vec3f(cos(az) * cos(el), sin(az) * cos(el), sin(el));
    return vec4f(sky_color(ray), 1.0);
}
// The fixture disables the halo, rainbow and stars. Removing just the
// celestial emission leaves the lit cloud and the ordinary airlight.
fn cloud_backdrop(ray: vec3f) -> vec4f {
    let d = normalize(ray);
    let haze = clamp(atmos_eval(d, false).color * 2.0, vec3f(0.0), vec3f(5.0));
    let layer = sky_clouds(d);
    return vec4f(srgb_to_linear(mix(haze, layer.color, layer.opacity)) * frame.sky_cloud_pd2.w, 1.0);
}
@compute @workgroup_size(1) fn sample_horizon() {
    sky_samples[0] = vec4f(sky_color(normalize(vec3f(1.0,0.0875,0.0175))), 1.0);
    sky_samples[1] = vec4f(sky_color(normalize(vec3f(-1.0,0.0,0.0175))), 1.0);
    sky_samples[2] = vec4f(sky_color(normalize(vec3f(1.0,0.0,0.4663))), 1.0);
    let moon = frame.sky_moon.xyz;
    sky_samples[3] = vec4f(sky_color(moon), 1.0);
    sky_samples[4] = vec4f(sky_full_at(moon, SkyFootprint(vec3f(0.0,0.001,0.0),vec3f(0.0,0.0,0.001))), 1.0);
    sky_samples[5] = clear_solar_sample(0.0, 0.0);
    sky_samples[6] = clear_solar_sample(0.0, 9.5);
    sky_samples[7] = clear_solar_sample(5.0, 0.0);
    sky_samples[8] = clear_solar_sample(160.0, 0.0);
    sky_samples[9] = clear_solar_sample(15.0, 0.0);
    sky_samples[10] = vec4f(sky_full_at(frame.sky_sun.xyz, SkyFootprint(vec3f(0,0.001,0),vec3f(0,0,0.001))), 1.0);
    sky_samples[11] = cloud_backdrop(frame.sky_sun.xyz);
    sky_samples[12] = cloud_backdrop(moon);
    let at = ll_surface_atmos(vec3f(2.0, 1.0, 0.0));
    for (var i = 0u; i < 3u; i++) {
        let direct_and_ambient = ll_classic_sun_ambient(vec3f(1.0), vec3f(0.0, 0.0, 1.0),
            0.5 * f32(i), 1.0, vec2f(0.5), at);
        sky_samples[13u + i] = vec4f(direct_and_ambient, 1.0);
    }
    let receiver = vec3f(2.0, 1.0, 0.0);
    let weather = cloud_direct_visibility(receiver, frame.sun_dir.xyz);
    sky_samples[16] = vec4f(ll_classic_sun_ambient(vec3f(1.0), frame.sun_dir.xyz, 1.0, weather, vec2f(0.5), at), 1.0);
    sky_samples[17] = vec4f(ll_classic_sun_ambient(vec3f(1.0), frame.sun_dir.xyz, 0.0, weather, vec2f(0.5), at), 1.0);
    sky_samples[18] = vec4f(weather, sky_clouds(frame.sun_dir.xyz).transmission,
                             cloud_direct_visibility(receiver + vec3f(0.0, 0.0, 3200.0), frame.sun_dir.xyz), 1.0);
    if (frame.photo.z == 28.0) {
        var errors = vec3f(0.0);
        // The weather tile varies along world X. At grazing view angles
        // a vertical sky pixel spans multiple thin bands along this axis.
        for (var i = 0u; i < 32u; i++) {
            let d = normalize(vec3f(1.0, 0.0, 0.008 + f32(i) * 0.0018));
            let ax = vec3f(0.0, 0.0018, 0.0);
            let ay = cross(d, ax);
            let point = sky_clouds(d).transmission;
            let area = sky_cloud_layer_at(frame.camera_pos.xyz, d, ax, ay).transmission;
            var reference = 0.0;
            for (var j = 0u; j < 64u; j++) {
                let xy = (vec2f(f32(j % 8u), f32(j / 8u)) + 0.5) / 8.0 - 0.5;
                reference += sky_clouds(d + ax * xy.x + ay * xy.y).transmission / 64.0;
            }
            errors += vec3f(abs(point - reference), abs(area - reference), abs(area - point));
        }
        sky_samples[19] = vec4f(errors / 32.0, 1.0);
    }
}"#;
    let module = naga::front::wgsl::parse_str(&src).unwrap();
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
        .validate(&module)
        .unwrap();
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("horizon airlight and celestial composite"),
        source: wgpu::ShaderSource::Wgsl(src.into()),
    });
    let pipe = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &shader,
        entry_point: Some("sample_horizon"),
        compilation_options: Default::default(),
        cache: None,
    });
    let mut resources = fixture_resources(&device, &queue, &module, &info, &[("", "sample_horizon")]);
    // Cloud noise repeats in world coordinates, including the 16x detail tile.
    resources.insert(
        (2, 1),
        Resource::Sampler(device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        })),
    );
    const BYTES: u64 = 20 * 16;
    let buffer = |usage| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: BYTES,
            usage,
            mapped_at_creation: false,
        })
    };
    resources.insert(
        (0, 220),
        Resource::Buffer(buffer(wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC)),
    );
    let readback = buffer(wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ);
    let groups: Vec<_> = (0..=resources.keys().map(|key| key.0).max().unwrap())
        .map(|index| {
            let entries: Vec<_> = resources
                .range((index, 0)..=(index, u32::MAX))
                .map(|(&(_, binding), resource)| wgpu::BindGroupEntry {
                    binding,
                    resource: resource.binding(),
                })
                .collect();
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &pipe.get_bind_group_layout(index),
                entries: &entries,
            })
        })
        .collect();

    // Use a constant tile for checking energy conservation across the disk.
    // Other probes keep their original patterned disk and cloud fixture.
    let (tile, tile_view) = texture(
        &device,
        1,
        1,
        1,
        wgpu::TextureFormat::Rgba32Float,
        wgpu::TextureViewDimension::D2Array,
    );
    upload(&queue, &tile, &[[0.5, 0.5, 1.0, 1.0]]);
    let tile_entries: Vec<_> = resources
        .range((2, 0)..=(2, u32::MAX))
        .map(|(&(_, binding), resource)| wgpu::BindGroupEntry {
            binding,
            resource: if binding == 0 {
                wgpu::BindingResource::TextureView(&tile_view)
            } else {
                resource.binding()
            },
        })
        .collect();
    let constant_tile = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("uniform cloud optical depth"),
        layout: &pipe.get_bind_group_layout(2),
        entries: &tile_entries,
    });

    let Resource::Buffer(uniform) = &resources[&(0, 0)] else {
        unreachable!()
    };
    let Resource::Buffer(result) = &resources[&(0, 220)] else {
        unreachable!()
    };
    let frame_at = |sun_deg: f32, moon_deg: f32, moon_brightness: f32, focus: f32, size: f32| {
        let mut f = frame(Mat4::IDENTITY, Vec3::ZERO);
        let (sz, sx) = sun_deg.to_radians().sin_cos();
        let (mz, mx) = moon_deg.to_radians().sin_cos();
        let sun = Vec3::new(sx, 0.0, sz);
        let moon = Vec3::new(-mx, 0.0, mz);
        let active = if sz >= 0.0 { sun } else { moon };
        let gain = if sz >= 0.0 { 1.0 } else { moon_brightness * 0.25 };
        f.sky_glow[0] = (2.0 - size) * 20.0;
        f.sky_glow[2] = -5.0 * focus;
        f.sky_sun = sun.extend(1.0).to_array();
        f.sky_moon = moon.extend(1.0).to_array();
        f.sky_light = active.extend(gain).to_array();
        for channel in &mut f.sky_sunlight[..3] {
            *channel *= if sz >= 0.0 { 1.0 } else { 0.7 };
        }
        f.sky_misc[2] = moon_brightness;
        f.tex_slots = [0, 0, 1, 0];
        f.sky_stars[0][3] = -1.0;
        f.sky_stars[1][3] = 0.0;
        f
    };
    let sample_with = |f: FrameU, uniform_tile: bool| {
        queue.write_buffer(uniform, 0, bytemuck::bytes_of(&f));
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipe);
            for (index, group) in groups.iter().enumerate() {
                pass.set_bind_group(index as u32, if uniform_tile && index == 2 { &constant_tile } else { group }, &[]);
            }
            pass.dispatch_workgroups(1, 1, 1);
        }
        encoder.copy_buffer_to_buffer(result, 0, &readback, 0, BYTES);
        queue.submit([encoder.finish()]);
        readback.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let out: Vec<Vec3> = crate::readback::f32x4s(&readback.get_mapped_range(..).unwrap())
            .iter()
            .map(|v| Vec3::from_slice(v))
            .collect();
        readback.unmap();
        out
    };
    let sample_frame = |f: FrameU| sample_with(f, false);
    let sample = |sun, moon, brightness, focus, size| sample_frame(frame_at(sun, moon, brightness, focus, size));

    let above = sample(0.02, 45.0, 0.5, 0.09598, 1.75);
    let below = sample(-0.02, 45.0, 0.5, 0.09598, 1.75);
    // Preserve a warm directional difference after sunset calibration and
    // catch the large v23 gain as well as the old extinguished horizon.
    let red_haze = above[0].x - above[1].x;
    assert!((0.06..0.18).contains(&red_haze), "directional low solar airlight: {above:?}");
    for (day, night) in above[..10].iter().zip(&below[..10]) {
        assert!(
            day.abs_diff_eq(*night, 0.015),
            "sun handed off to independent moon: {day:?}, {night:?}"
        );
    }
    let lit = sample(-40.0, 1.0, 0.5, 0.09598, 1.75);
    let unlit = sample(-40.0, 1.0, 0.0, 0.09598, 1.75);
    let luma = |v: Vec3| v.dot(Vec3::new(0.2126, 0.7152, 0.0722));
    assert!(luma(lit[3]) > luma(unlit[3]) + 0.003, "moon must illuminate the surrounding haze");
    assert!(luma(lit[4]) > luma(lit[3]), "the lunar disc must retain the haze in front of it");
    assert!(
        unlit[4].abs_diff_eq(unlit[3], 0.001),
        "dark lunar texels must not cut a hole in airlight"
    );

    let near_horizon = sample(1.0, -32.0, 0.5, 0.10, 1.75);
    assert!(
        luma(near_horizon[5]) > 1.12 * luma(near_horizon[6]),
        "the source-centered glare must exceed the detached v23 maximum: {near_horizon:?}"
    );
    let normal = sample(10.0, -32.0, 0.5, 0.10, 1.75);
    let wide = sample(10.0, -32.0, 0.5, 0.10, 1.90);
    assert!(
        luma(normal[7]) < luma(wide[7]) && luma(wide[7]) < 1.0,
        "a wider aura must remain adjustable without large-area clipping: {normal:?} {wide:?}"
    );
    let negative = sample(10.0, -32.0, 0.5, -2.0, 1.75);
    let positive = sample(10.0, -32.0, 0.5, 2.0, 1.75);
    assert!(
        luma(negative[8]) > luma(positive[8]) && luma(positive[5]) > luma(negative[5]),
        "the signed EEP control must retain its direction"
    );
    for value in [negative[8], positive[5]] {
        assert!(value.is_finite() && luma(value) < 4.0, "unstable extreme glare: {value:?}");
    }
    let strong = sample(20.0, -32.0, 0.5, 2.0, 1.75);
    assert!(
        luma(strong[9]) < 1.0 && luma(strong[9]) < luma(strong[5]),
        "strong focus must keep the bright core distinct from its outer halo: {strong:?}"
    );

    // At 4° the incidence on flat ground is only 0.07. A PCF result
    // of 0.5 should remove half the direct radiance after ambient is deducted.
    // At ordinary elevations both WindLight paths retain their historic min().
    for mode in [1.0, 2.0] {
        for degrees in [4.0, 24.0] {
            let mut f = frame_at(degrees, -45.0, 0.5, 0.1, 1.75);
            f.sun_dir = f.sky_sun;
            f.sky_ll[0] = mode;
            f.tex_lod[1..].copy_from_slice(&[0.6, 0.45, 0.33]);
            let samples = sample_frame(f);
            let direct = luma(samples[15] - samples[13]);
            assert!(direct > 0.0001);
            let fraction = luma(samples[14] - samples[13]) / direct;
            let expected = if degrees == 4.0 { 0.5 } else { 1.0 };
            assert!(
                (fraction - expected).abs() < 0.0001,
                "mode {mode}, elevation {degrees}, fraction {fraction}"
            );
        }
    }

    // A cloud changes just the direct increment. A uniform tile makes the
    // camera and receiver see the same weather. The elevated receiver clears it.
    for mode in [1.0, 2.0] {
        for (sun, moon) in [(5.0, -35.0), (-35.0, 5.0)] {
            let surface = |density| {
                let mut f = frame_at(sun, moon, 0.5, 0.1, 1.75);
                f.sun_dir = if sun > 0.0 { f.sky_sun } else { f.sky_moon };
                f.sun_color[3] = if sun > 0.0 { 1.0 } else { 0.0 };
                f.sky_ll[0] = mode;
                f.tex_lod[1..].copy_from_slice(&[0.6, 0.45, 0.33]);
                f.tex_slots[0] = 1;
                f.sky_cloud_pd1[2] = density;
                f.sky_cloud_pd1[3] = 0.0;
                f.sky_cloud_pd2[2] = 0.0;
                f.sky_sunlight[3] = 1.0;
                let r = sample_with(f, true);
                assert!(
                    (r[18].x - r[18].y).abs() < 0.0001,
                    "uniform tile, sun {sun}, density {density}, transmission {:?}",
                    r[18]
                );
                assert_eq!(r[18].z, 1.0);
                (luma(r[16] - r[17]), luma(r[17]), r[18].x)
            };
            let clear = surface(0.0);
            let thin = surface(0.04);
            let dense = surface(1.0);
            assert!(clear.0 > 0.01 && (0.1..0.8).contains(&thin.2));
            assert!((thin.0 / clear.0 - thin.2).abs() < 0.0001);
            assert!(dense.0.abs() < 0.0001 && dense.2 == 0.0);
            assert!((clear.1 - dense.1).abs() < 0.0001);
        }
    }

    // In the last degree an opaque cloud still fades toward the colour of
    // the haze. Its foreground colour must survive, with no bright disc added.
    for (sun, moon, sun_texture, body, backdrop) in [(1.0, -40.0, 1, 10, 11), (1.0, -40.0, 0, 10, 11), (-40.0, 1.0, 1, 4, 12)] {
        let direct = |density| {
            let mut f = frame_at(sun, moon, 0.5, 0.1, 1.75);
            f.tex_slots = [1, sun_texture, 1, 0];
            f.sky_sunlight[3] = 1.0;
            f.sky_cloud_pd1[2] = density;
            f.sky_cloud_pd1[3] = 0.0;
            f.sky_cloud_pd2[2] = 0.0;
            let result = sample_frame(f);
            assert!(luma(result[backdrop]) > 0.0);
            luma(result[body] - result[backdrop])
        };
        let clear = direct(0.0);
        let thin = direct(0.04);
        let dense = direct(1.0);
        assert!(
            clear > 0.01 && (0.1..0.8).contains(&(thin / clear)),
            "clear {clear}, partial {thin}"
        );
        assert!(dense.abs() < 0.0001, "the horizon cloud leaked {dense} from body {body}");
    }
    let mut edge = frame_at(2.0, -32.0, 0.5, 0.1, 1.75);
    edge.photo[2] = 28.0;
    edge.sky_cloud_color[3] = 0.42;
    edge.sky_sunlight[3] = 0.25;
    edge.sky_cloud_pd1 = [0.0, 0.671875, 1.0, 0.04];
    edge.sky_cloud_pd2 = [0.0, 0.0, 0.65, 1.0];
    edge.tex_slots[0] = 1;
    let measured = sample_frame(edge)[19];
    assert!(
        measured.x > 0.01 && measured.y < measured.x * 0.65,
        "point and filtered transmission errors: {measured:?}"
    );
    edge.features[0] |= 2;
    let baseline = sample_frame(edge)[19];
    assert!(baseline.z < 1e-6 && (baseline.y - measured.x).abs() < 1e-5);
}

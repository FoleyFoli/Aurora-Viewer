// Appended to probe_filter.wgsl. Only the broad, open-sky part of the native
// filtered cube changes. Slots are physical, including both ends of a fade.
@group(0) @binding(4) var sky_mask: texture_2d_array<f32>;
@group(0) @binding(5) var<storage, read> current_sky: array<vec4<f32>>;
@group(0) @binding(6) var<storage, read> frozen_sky: array<vec4<f32>>;
@group(0) @binding(7) var<storage, read> jobs: array<u32>;
@group(0) @binding(8) var delta_out: texture_storage_2d_array<rgba16float, write>;
@group(0) @binding(9) var delta_cube: texture_cube_array<f32>;
@group(0) @binding(10) var original_irradiance: texture_2d_array<f32>;

// Reduce the 8x8 capture mask after multiplying by the directional change.
// The native 128x128 irradiance capture always samples its 2x2 mip: even
// the smallest LOD at cos(theta)=1 exceeds 6 before its clamp.
@compute @workgroup_size(2, 2, 1)
fn cs_project_probe_sky(@builtin(global_invocation_id) id: vec3<u32>) {
    let slot = jobs[id.z / 6u];
    let face = id.z % 6u;
    let layer = i32(slot * 6u + face);
    var delta = vec3<f32>(0.0);
    for (var y = 0u; y < 4u; y++) {
        for (var x = 0u; x < 4u; x++) {
            let xy = id.xy * 4u + vec2<u32>(x, y);
            let i = face * 64u + xy.y * 8u + xy.x;
            let openness = textureLoad(sky_mask, xy, layer, 0).a;
            delta += (current_sky[i].rgb - frozen_sky[slot * 384u + i].rgb) * openness;
        }
    }
    textureStore(delta_out, id.xy, layer, vec4<f32>(delta / 16.0, 1.0));
}

// Filter once at low angular resolution. The normal-dependent light from a
// 2x2 cube is smooth, even for an opening with a hard geometric edge.
@compute @workgroup_size(4, 4, 1)
fn cs_filter_probe_sky(@builtin(global_invocation_id) id: vec3<u32>) {
    let slot = jobs[id.z / 6u];
    let face = id.z % 6u;
    let n = face_dir(face, (vec2<f32>(id.xy) + 0.5) / vec2<f32>(textureDimensions(delta_out)));
    let up = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(0.0, 0.0, 1.0), abs(n.y) > 0.999);
    let t = normalize(cross(up, n));
    let b = cross(n, t);
    var color = vec3<f32>(0.0);
    for (var i = 0u; i < IRR_SAMPLES; i++) {
        let ray = irradiance_direction(i, n, t, b);
        color += textureSampleLevel(delta_cube, lin, ray.xyz, i32(slot), 0.0).rgb;
    }
    textureStore(delta_out, id.xy, i32(slot * 6u + face), vec4<f32>(color / f32(IRR_SAMPLES), 1.0));
}

@compute @workgroup_size(8, 8, 1)
fn cs_apply_probe_sky(@builtin(global_invocation_id) id: vec3<u32>) {
    let slot = jobs[id.z / 6u];
    let face = id.z % 6u;
    let layer = i32(slot * 6u + face);
    let n = face_dir(face, (vec2<f32>(id.xy) + 0.5) / vec2<f32>(textureDimensions(delta_out)));
    let original = textureLoad(original_irradiance, id.xy, layer, 0).rgb;
    let delta = textureSampleLevel(delta_cube, lin, n, i32(slot), 0.0).rgb;
    let corrected = max(original + delta, vec3<f32>(0.0));
    textureStore(delta_out, id.xy, layer, vec4<f32>(select(min(corrected, vec3<f32>(1.0)), corrected, current_sky[0].w > 0.5), 1.0));
}

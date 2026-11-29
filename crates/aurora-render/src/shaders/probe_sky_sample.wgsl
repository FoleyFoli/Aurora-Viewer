// Only the broad, cloudless sky participates in the fast diffuse update.
// The host supplies the same sky table as the dedicated irradiance capture.
// Both exclude surface ambient. Celestial textures and stars stay in the residual.
struct DiffuseSkyFrame {
    sky_light: vec4<f32>, sky_sunlight: vec4<f32>, sky_blue_horizon: vec4<f32>, sky_blue_density: vec4<f32>,
    sky_glow: vec4<f32>, sky_misc: vec4<f32>, sky_ambient: vec4<f32>,
    clear_air: ClearAir,
};
@group(0) @binding(0) var<uniform> frame: DiffuseSkyFrame;
fn enhanced_eep() -> bool { return true; }

@group(0) @binding(104) var<storage, read> sky_directions: array<vec4<f32>>;
@group(0) @binding(105) var<storage, read_write> sky_samples: array<vec4<f32>>;

@compute @workgroup_size(64)
fn cs_sample_probe_sky(@builtin(global_invocation_id) id: vec3<u32>) {
    var sum = vec3<f32>(0.0);
    for (var j = 0u; j < 4u; j++) {
        let c = atmosphere_radiance(sky_directions[id.x * 4u + j].xyz, frame.sky_misc.z);
        sum += select(min(c, vec3<f32>(1.0)), c, frame.sky_misc.w > 0.5);
    }
    // LDR capture targets clamp incident light before filtering.
    sky_samples[id.x] = vec4<f32>(sum * 0.25, frame.sky_misc.w);
}

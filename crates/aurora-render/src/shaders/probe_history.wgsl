// All probe walks use the same transition for radiance and irradiance.
// No extra texture fetch for a stable cube or in Legacy mode.
fn filtered_probe(tex: texture_cube_array<f32>, dir: vec3<f32>, slots: vec4<u32>, lod: f32) -> vec3<f32> {
    let current = textureSampleLevel(tex, probe_sampler, dir, i32(slots.x), lod).rgb;
    if (slots.z == 0u) {
        return current;
    }
    let previous = textureSampleLevel(tex, probe_sampler, dir, i32(slots.y), lod).rgb;
    return mix(current, previous, bitcast<f32>(slots.z));
}

// Each output level reads the captured image directly. Separate workgroups
// can produce all four mip levels in one dispatch, including on odd extents.
@group(0) @binding(0) var capture: texture_2d<f32>;
@group(0) @binding(1) var linear_clamp: sampler;
@group(0) @binding(2) var mip1: texture_storage_2d<rgba16float, write>;
@group(0) @binding(3) var mip2: texture_storage_2d<rgba16float, write>;
@group(0) @binding(4) var mip3: texture_storage_2d<rgba16float, write>;
@group(0) @binding(5) var mip4: texture_storage_2d<rgba16float, write>;

@compute @workgroup_size(8, 8)
fn downsample(@builtin(global_invocation_id) id: vec3<u32>) {
    let level = id.z + 1u;
    let extent = max(textureDimensions(capture) >> vec2<u32>(level), vec2<u32>(1u));
    if (any(id.xy >= extent)) { return; }
    // A linear tap averages a 2x2 source footprint at even sizes. Stratify
    // the same footprint in normalized coordinates for a non-power-of-two
    // capture, so the final row/column and each output texel's centre agree.
    let side = 1u << id.z;
    let step = 1.0 / (vec2<f32>(extent) * f32(side));
    let origin = vec2<f32>(id.xy) / vec2<f32>(extent);
    var color = vec4<f32>(0.0);
    for (var y = 0u; y < side; y++) {
        for (var x = 0u; x < side; x++) {
            let uv = origin + (vec2<f32>(f32(x), f32(y)) + 0.5) * step;
            color += textureSampleLevel(capture, linear_clamp, uv, 0.0);
        }
    }
    color /= f32(side * side);
    switch id.z {
        case 0u: { textureStore(mip1, id.xy, color); }
        case 1u: { textureStore(mip2, id.xy, color); }
        case 2u: { textureStore(mip3, id.xy, color); }
        default: { textureStore(mip4, id.xy, color); }
    }
}

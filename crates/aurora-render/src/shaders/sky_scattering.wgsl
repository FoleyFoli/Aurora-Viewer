// The atmospheric sky functions are ports of the Second Life viewer shaders
// skyV.glsl and cloudsV/F.glsl, Copyright (C) Linden Research, Inc., LGPL 2.1.
// Both the scene and the live diffuse probe sampler supply frame and enhanced_eep.
struct Atmos {
    color: vec3<f32>,          // haze color (sky)
    sunlight: vec3<f32>,       // attenuated sunlight
    tmp_ambient: vec3<f32>,
    haze_glow: f32,
    combined_haze: vec3<f32>,
    below: vec3<f32>,          // haze color below the clouds
    light_atten: vec3<f32>,
    rel_z: f32,                // dome point height relative to the camera (+50)
    light_dot: f32,            // cosine to the light (skyV's vary_LightNormPosDot)
};

/// Point of the sky dome seen in direction `d` (camera-relative), as in
/// LLVOWLSky: a sphere cap of `dome_radius` lowered by `dome_offset`.
fn dome_point(d: vec3<f32>) -> vec3<f32> {
    let r = max(frame.sky_misc.y, 100.0);
    let h = frame.sky_misc.x * r;
    let b = h * d.z;
    let t = -b + sqrt(max(b * b - (h * h - r * r), 0.0));
    return d * t;
}

// Upper air and cloud tops still see the Sun when its disk leaves the
// ground. Keep a finite grazing path, while the real direction drives glow.
fn sky_illumination_height(z: f32) -> f32 {
    return select(z, max(z, 0.05), enhanced_eep());
}

fn atmos_eval(dir: vec3<f32>, for_clouds: bool) -> Atmos {
    let d = normalize(dir);
    var rel = dome_point(d) + vec3<f32>(0.0, 0.0, 50.0);
    var a: Atmos;
    a.rel_z = rel.z;
    let max_y = frame.sky_glow.w;
    if (rel.z > 0.0) {
        rel *= max_y / rel.z;
    }
    if (rel.z < 0.0) {
        rel *= -32000.0 / rel.z;
    }
    let rel_norm = normalize(rel);
    let rel_len = length(rel);
    let lightnorm = frame.sky_light.xyz;
    let blue_density = frame.sky_blue_density.rgb;
    let haze_density = frame.sky_blue_density.w;
    let blue_horizon = frame.sky_blue_horizon.rgb;
    let haze_horizon = frame.sky_blue_horizon.w;
    let density_multiplier = frame.sky_ambient.w;
    let cloud_shadow = frame.sky_sunlight.w;
    let ambient_color = frame.sky_ambient.rgb;
    let glow = frame.sky_glow.xyz;
    let glow_factor = frame.sky_light.w;

    var sunlight = frame.sky_sunlight.rgb;
    let light_atten = (blue_density + vec3<f32>(haze_density * 0.25)) * (density_multiplier * max_y);
    a.light_atten = light_atten;
    var combined_haze = max(abs(blue_density) + vec3<f32>(abs(haze_density)), vec3<f32>(1e-6));
    let blue_weight = blue_density / combined_haze;
    let haze_weight = haze_density / combined_haze;
    let off_axis = 1.0 / max(1e-6, max(0.0, rel_norm.z) + sky_illumination_height(lightnorm.z));
    sunlight *= exp(-light_atten * off_axis);
    let density_dist = rel_len * density_multiplier;
    combined_haze = exp(-combined_haze * density_dist);

    a.light_dot = dot(rel_norm, lightnorm);
    // The glow's angle is taken from the view direction, not from rel_norm:
    // skyF.glsl / cloudsF.glsl measure it from the dome point raised by 50 m,
    // which on the low dome (about 600-850 m away overhead) puts the hotspot
    // some 3 degrees under the sun or moon. The Legacy Viewer as it renders
    // shows the glow centred on the body (compared on Agni, #2782): a
    // deliberate difference from its source, kept to the glow alone (the
    // haze colour, rainbow and halo still use rel_norm).
    var haze_glow = max(1.0 - dot(d, lightnorm), 0.001);
    haze_glow *= glow.x;
    if (enhanced_eep()) { haze_glow = max(haze_glow, 0.001); }
    haze_glow = pow(haze_glow, glow.z);
    if (enhanced_eep()) {
        haze_glow = (haze_glow + 0.25) * glow_factor;
    } else if (for_clouds) {
        haze_glow *= glow_factor;
        haze_glow = select(haze_glow + 0.25, 0.0, glow_factor < 1.0);
    } else {
        haze_glow = select(glow_factor * (haze_glow + 0.25), 0.0, glow_factor < 1.0);
    }
    a.haze_glow = haze_glow;

    var color = blue_horizon * blue_weight * (sunlight + ambient_color)
              + (haze_horizon * haze_weight) * (sunlight * haze_glow + ambient_color);
    color *= (vec3<f32>(1.0) - combined_haze);

    let ambient = ambient_color + max(vec3<f32>(0.0), vec3<f32>(1.0) - ambient_color) * cloud_shadow * 0.5;
    a.tmp_ambient = ambient;
    sunlight *= max(0.0, 1.0 - cloud_shadow);
    a.sunlight = sunlight;
    let add_below_cloud = blue_horizon * blue_weight * (sunlight + ambient)
                        + (haze_horizon * haze_weight) * (sunlight * haze_glow + ambient);
    a.below = add_below_cloud;
    combined_haze = sqrt(combined_haze);
    a.combined_haze = combined_haze;
    color += (add_below_cloud - color) * (vec3<f32>(1.0) - sqrt(combined_haze));
    a.color = color;
    return a;
}

/// Common linear HDR conversion for the broad EEP sky. Textured bodies and
/// atmospheric optics are composited separately in env.wgsl's visible sky.
fn atmosphere_radiance(dir: vec3<f32>, scale: f32) -> vec3<f32> {
    let a = atmos_eval(dir, false);
    let c = clamp(a.color * 2.0, vec3<f32>(0.0), vec3<f32>(5.0));
    let lo = c / 12.92;
    let hi = pow((c + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return select(hi, lo, c <= vec3<f32>(0.04045)) * scale;
}

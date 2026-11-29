// Sky, terrain and water. Concatenated after common.wgsl and object.wgsl.
//
// Water wave layering and fresnel follow the Second Life viewer's water
// shaders (class3/environment/waterF.glsl, class1/environment/waterV.glsl),
// Copyright (C) Linden Research, Inc., LGPL 2.1.

// ------------------------------------------------------------------- sky

struct SkyOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) ndc: vec2<f32>,
};

@vertex
fn vs_sky(@builtin(vertex_index) vi: u32) -> SkyOut {
    let x = f32((vi << 1u) & 2u);
    let y = f32(vi & 2u);
    var out: SkyOut;
    let p = vec2<f32>(x * 2.0 - 1.0, y * 2.0 - 1.0);
    // reverse-Z: far plane is 0
    out.clip = vec4<f32>(p, 0.0, 1.0);
    out.ndc = p;
    return out;
}

// ------------------------------------------------------------- night sky
//
// The stars of stars.rs: a catalogue sorted into the cells of a cube map,
// each star listed in every cell its point reaches, so that a pixel reads
// its own cell only. `frame.sky_stars` turns the region's directions into
// the catalogue's frame.

const STAR_FACE_CELLS: u32 = 24u;   // stars.rs FACE_CELLS
const STAR_CELL_TABLE: u32 = 3460u; // stars.rs CELL_TABLE
const STAR_MARGIN: f32 = 0.025;     // stars.rs MARGIN (radians)
// a cell holds about 6 stars, up to a few dozen in the Milky Way
const STAR_MAX_PER_CELL: u32 = 96u;
// the Milky Way's light at its brightest, and the size of its points
// (sigma, pixels)
const MW_GLOW: f32 = 0.12;
const MW_GRAIN_SIGMA: f32 = 0.6;
// the band's light left as a haze, the rest in points; points per lattice
// cell at the band's brightest; the floor of the points' mean (see milky_way)
const MW_HAZE: f32 = 0.45;
const MW_POINTS: f32 = 2.0;
const MW_POINT_MEAN_MIN: f32 = 0.6;

struct GpuStar {
    pos: vec4<f32>,   // unit direction, peak intensity
    color: vec4<f32>, // linear colour, point size (pixels)
};

// The Milky Way map (stars.rs MILKY_WAY_*): galactic longitude -180° to
// 180° across, latitude -MW_REACH to +MW_REACH down.
const MW_WIDTH: u32 = 2048u;
const MW_HEIGHT: u32 = 512u;
const MW_REACH: f32 = 0.785398163; // 45°

struct StarSky {
    cells: array<u32, 6920>, // 2 * STAR_CELL_TABLE: real sky, then the Legacy Viewer's
    stars: array<GpuStar>,
};

@group(0) @binding(24) var<storage, read> star_sky: StarSky;
// The Milky Way map (stars.rs milky_way_texels), MW_WIDTH x MW_HEIGHT, one
// packed texel per element (mw_texel)
@group(0) @binding(25) var milky_way_map: texture_2d<u32>;

// stars.rs cell_of
fn star_cell(q: vec3<f32>) -> u32 {
    let a = abs(q);
    var face: u32;
    var uv: vec2<f32>;
    var m: f32;
    if (a.x >= a.y && a.x >= a.z) {
        face = select(1u, 0u, q.x >= 0.0);
        uv = q.yz;
        m = a.x;
    } else if (a.y >= a.z) {
        face = select(3u, 2u, q.y >= 0.0);
        uv = q.xz;
        m = a.y;
    } else {
        face = select(5u, 4u, q.z >= 0.0);
        uv = q.xy;
        m = a.z;
    }
    let n = f32(STAR_FACE_CELLS);
    let c = vec2<u32>(clamp(floor((uv / max(m, 1e-20) * 0.5 + 0.5) * n), vec2<f32>(0.0), vec2<f32>(n - 1.0)));
    return face * STAR_FACE_CELLS * STAR_FACE_CELLS + c.y * STAR_FACE_CELLS + c.x;
}

// Pixel size of this pass: `frame.sky_star_pass` when set (the water and
// mirror reflections draw into smaller targets than `frame.screen`), else
// `frame.screen`.
fn sky_pass_pixel() -> vec2<f32> {
    if (frame.sky_star_pass.x > 0.0) {
        return frame.sky_star_pass.zw;
    }
    return frame.screen.zw;
}

fn sky_ray(ndc: vec2<f32>) -> vec3<f32> {
    let w = frame.inv_view_proj_rot * vec4<f32>(ndc, 0.5, 1.0);
    return normalize(w.xyz / w.w);
}

// How the region direction changes over one pixel of this pass, across and
// down, at `ndc`: the pixel's own footprint, so stars keep a round shape of
// the same size in pixels anywhere in the view and in off-centre photo
// tiles.
struct SkyFootprint {
    across: vec3<f32>,
    down: vec3<f32>,
};

fn sky_footprint(ndc: vec2<f32>, dir: vec3<f32>) -> SkyFootprint {
    let step = 2.0 * sky_pass_pixel();
    var f: SkyFootprint;
    f.across = sky_ray(ndc + vec2<f32>(step.x, 0.0)) - dir;
    f.down = sky_ray(ndc + vec2<f32>(0.0, step.y)) - dir;
    return f;
}

fn hash3(p: vec3<f32>) -> f32 {
    return fract(sin(dot(p, vec3<f32>(12.9898, 78.233, 37.719))) * 43758.5453);
}

// PCG hash of a lattice point (Jarzynski and Olano 2020, pcg3d): integer
// only, so it stays random far from the origin, unlike a sine hash.
fn pcg3(v0: vec3<u32>) -> vec3<u32> {
    var v = v0 * 1664525u + 1013904223u;
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    v ^= v >> vec3<u32>(16u);
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    return v;
}

// One texel of the Milky Way map: glow (square root of the light), grain
// (stars of V 6.5 to 9.5 per texel, x 16) and B-V colour (x 100), 0..255.
fn mw_texel(x: i32, y: i32) -> vec3<f32> {
    let xi = (x + i32(MW_WIDTH)) % i32(MW_WIDTH);
    let yi = clamp(y, 0, i32(MW_HEIGHT) - 1);
    let t = textureLoad(milky_way_map, vec2<i32>(xi, yi), 0).x;
    return vec3<f32>(f32(t & 255u), f32((t >> 8u) & 255u), f32((t >> 16u) & 255u));
}

// The map between texel centres (`uv` in texels, centres on the integers).
fn mw_bilinear(uv: vec2<f32>) -> vec3<f32> {
    let i = vec2<i32>(floor(uv));
    let f = uv - floor(uv);
    return mix(mix(mw_texel(i.x, i.y), mw_texel(i.x + 1, i.y), f.x), mix(mw_texel(i.x, i.y + 1), mw_texel(i.x + 1, i.y + 1), f.x), f.y);
}

// The chance that a lattice cell holds a point, from the map's light and its
// counted stars there.
fn mw_occupancy(t: vec3<f32>) -> f32 {
    let glow = (t.x / 255.0) * (t.x / 255.0);
    return 1.0 - exp(-(glow * MW_POINTS + t.y / 16.0 / 4.0));
}

// The Milky Way at catalogue direction `q` (J2000 equatorial), linear,
// from the map of the real stars too faint for the naked eye (stars.rs,
// Tycho-2): their glow, with its clouds and dark lanes, and their grain,
// faint points scattered as densely as the counted stars, fixed in the
// sky. `ax`, `ay`: the pixel's footprint across and down (catalogue
// frame), `pixel` its angle (radians).
fn milky_way(q: vec3<f32>, ax: vec3<f32>, ay: vec3<f32>, pixel: f32) -> vec3<f32> {
    // J2000 equatorial to galactic (IAU 1958, Hipparcos values; the same
    // rows as scripts/generate-star-catalog.py)
    let m0 = vec3<f32>(-0.0548756, -0.8734371, -0.4838350);
    let m1 = vec3<f32>(0.4941094, -0.4448296, 0.7469822);
    let m2 = vec3<f32>(-0.8676661, -0.1980764, 0.4559838);
    let g = vec3<f32>(dot(m0, q), dot(m1, q), dot(m2, q));
    let b = asin(clamp(g.z, -1.0, 1.0));
    if (abs(b) >= MW_REACH) {
        return vec3<f32>(0.0);
    }
    let l = atan2(g.y, g.x);
    // texel coordinates, centres on the integers
    let uv = vec2<f32>((l / 6.28318531 + 0.5) * f32(MW_WIDTH), (b / MW_REACH * 0.5 + 0.5) * f32(MW_HEIGHT)) - 0.5;
    let t = mw_bilinear(uv);
    if (t.x + t.y < 0.5) {
        return vec3<f32>(0.0);
    }
    let glow = (t.x / 255.0) * (t.x / 255.0);
    // dust reddens the light towards the centre; the eye sees little colour
    let warm = clamp((t.z / 100.0 - 0.45) / 0.9, 0.0, 1.0);
    let tint = mix(vec3<f32>(0.82, 0.88, 1.0), vec3<f32>(1.0, 0.87, 0.70), warm);
    let light = tint * glow * MW_GLOW;

    // The band is made of stars: part of its light stays a haze (the stars
    // too faint to tell apart), the rest is gathered into faint points on a
    // lattice fixed in the sky, two cells per texel each way, each holding a
    // star or none, as many as the map's light and its counted stars say at
    // the cell's centre (so every pixel that sees a point agrees whether it
    // is there). The points keep the band's mean light; where a pixel covers
    // more than a cell (wide views, reflection probes) they would shimmer,
    // and give way to that mean.
    let cell = MW_REACH * 2.0 / f32(MW_HEIGHT * 2u);
    let sparkle = 1.0 - smoothstep(0.8 * cell, 1.6 * cell, pixel);
    if (sparkle <= 0.0) {
        return light;
    }
    // the chance here, for the field's expected mean below
    let p = mw_occupancy(t);
    // the pixel's footprint along longitude (east) and latitude (north),
    // and back: a point's offset in pixels
    let east = vec3<f32>(-sin(l), cos(l), 0.0);
    let north = vec3<f32>(-sin(b) * cos(l), -sin(b) * sin(l), cos(b));
    let gx = vec3<f32>(dot(m0, ax), dot(m1, ax), dot(m2, ax));
    let gy = vec3<f32>(dot(m0, ay), dot(m1, ay), dot(m2, ay));
    let j = mat2x2<f32>(vec2<f32>(dot(east, gx), dot(north, gx)), vec2<f32>(dot(east, gy), dot(north, gy)));
    let det = j[0].x * j[1].y - j[1].x * j[0].y;
    if (abs(det) < 1e-20) {
        return light;
    }
    let inv = mat2x2<f32>(vec2<f32>(j[1].y, -j[0].y), vec2<f32>(-j[1].x, j[0].x)) * (1.0 / det);
    let c = uv * 2.0 + 0.5; // cell coordinates
    // the pixel's cell and its eight neighbours: a point of any other cell
    // is at least a cell away, where each point has faded to nothing
    // (`reach`), so none is cut off as the sky turns
    let base = vec2<i32>(floor(c)) - 1;
    let reach = cell * max(cos(b), 0.1) / max(pixel, 1e-9);
    var field = vec3<f32>(0.0);
    for (var k = 0; k < 9; k++) {
        let ci = base + vec2<i32>(k % 3, k / 3);
        let h = pcg3(vec3<u32>(u32((ci.x + i32(MW_WIDTH * 2u)) % i32(MW_WIDTH * 2u)), u32(ci.y + 4), 0x5717u));
        let r = vec3<f32>(h & vec3<u32>(0xffffu)) / 65535.0;
        // the cell's centre is at c = ci + 0.5, so uv = ci / 2
        if (r.z >= mw_occupancy(mw_bilinear(vec2<f32>(ci) * 0.5))) {
            continue;
        }
        let d = (vec2<f32>(ci) + r.xy - c) * vec2<f32>(cell * cos(b), cell);
        let px = inv * d;
        let r2 = dot(px, px) / (MW_GRAIN_SIGMA * MW_GRAIN_SIGMA);
        let fade = 1.0 - smoothstep(0.5 * reach, reach, sqrt(dot(px, px)));
        if (r2 < 9.0 && fade > 0.0) {
            // brightness: the faint ones the more numerous (star counts
            // grow about 2.5 times a magnitude over three magnitudes), mean 1
            let u = mix(0.0316, 1.0, f32(h.z >> 16u) / 65535.0);
            let w = 0.518 * pow(u, -0.6);
            // a little colour of its own, bluer or redder than the band
            let hue = f32((h.x >> 16u) & 255u) / 255.0 - 0.5;
            field += w * fade * exp(-0.5 * r2) * (vec3<f32>(1.0) + vec3<f32>(0.12, 0.0, -0.12) * hue);
        }
    }
    // the field's mean over a pixel: occupied cells per pixel times a
    // point's area (within its fade, about). The points are scaled by it, but
    // never by less than a floor, so that zooming in shows separate points
    // rather than ever brighter ones; the light the floor holds back stays as
    // haze, so the band keeps its mean light at every zoom.
    let cells = pixel * pixel / (cell * cell * max(cos(b), 0.1));
    let kept = 0.75 * reach / MW_GRAIN_SIGMA;
    let area = 6.2831853 * MW_GRAIN_SIGMA * MW_GRAIN_SIGMA * (1.0 - exp(-0.5 * kept * kept));
    let expected = p * area * cells;
    let mean = max(expected, MW_POINT_MEAN_MIN);
    let points = mix(vec3<f32>(1.0), field / mean + vec3<f32>(1.0 - expected / mean), sparkle);
    return light * (MW_HAZE + (1.0 - MW_HAZE) * points);
}

// Stars and Milky Way in region direction `d` (unit), linear, before the
// clouds' cover. `background` is the sky's own linear colour there: in the
// real sky a bright sky drowns them (twilight shows the brightest first,
// daylight none), where the Legacy Viewer adds its stars whatever the sky.
// LLDrawPoolWLSky::renderStarsDeferred passes the sky's star_brightness / 500, which starsF.glsl turns into
// smoothstep(0, 0.9, ...) * 32 on the star texture's alpha: full brightness
// from about 100, dimmer only below. The same curve, without the 32 times
// overdrive.
fn sky_stars(d: vec3<f32>, background: vec3<f32>, foot: SkyFootprint) -> vec3<f32> {
    let catalogue = frame.sky_stars[0].w;
    let gain = min(smoothstep(0.0, 0.9, frame.sky_misc.w / 500.0) * 8.0, 1.0);
    if (catalogue < 0.0 || gain <= 0.0 || d.z <= 0.0) {
        return vec3<f32>(0.0);
    }
    let q = vec3<f32>(dot(frame.sky_stars[0].xyz, d), dot(frame.sky_stars[1].xyz, d), dot(frame.sky_stars[2].xyz, d));
    let legacy = catalogue > 0.5;
    // atmospheric extinction: stars dim and vanish towards the horizon
    let airmass = 1.0 / (d.z + 0.025);
    let extinction = select(exp(-0.3 * (airmass - 1.0)), 1.0, legacy);
    let glow = dot(background, vec3<f32>(0.2126, 0.7152, 0.0722)) / 0.045;
    let glow2 = glow * glow;
    let glare = select(1.0 / (1.0 + glow2 * glow2), 1.0, legacy);
    // daylight, or right on the horizon: nothing would show
    if (gain * extinction * glare < 0.003) {
        return vec3<f32>(0.0);
    }
    // the pixel's footprint in the catalogue's frame
    let ax = vec3<f32>(dot(frame.sky_stars[0].xyz, foot.across), dot(frame.sky_stars[1].xyz, foot.across), dot(frame.sky_stars[2].xyz, foot.across));
    let ay = vec3<f32>(dot(frame.sky_stars[0].xyz, foot.down), dot(frame.sky_stars[1].xyz, foot.down), dot(frame.sky_stars[2].xyz, foot.down));
    let ax2 = max(dot(ax, ax), 1e-14);
    let ay2 = max(dot(ay, ay), 1e-14);
    let pixel = sqrt(max(ax2, ay2));
    let t = frame.camera_pos.w;
    let cell = select(0u, STAR_CELL_TABLE, legacy) + star_cell(q);
    let first = star_sky.cells[cell];
    let last = min(star_sky.cells[cell + 1u], first + STAR_MAX_PER_CELL);
    var sum = vec3<f32>(0.0);
    for (var i = first; i < last; i++) {
        let s = star_sky.stars[i];
        // the star's offset from this pixel, in this pass's pixels
        let off = s.pos.xyz - q;
        let px = dot(off, ax) / ax2;
        let py = dot(off, ay) / ay2;
        // the real stars' size is in pixels; the Legacy Viewer's is an
        // angle in the sky (stars.rs legacy_sigma), at least 0.75 px wide
        let sigma = select(s.color.w, max(s.color.w / pixel, 0.75), legacy);
        let r2 = (px * px + py * py) / (sigma * sigma);
        // stars are listed in the cells within STAR_MARGIN only: on coarse
        // targets (reflection probes) the widest points are cut there
        let reach = STAR_MARGIN / (pixel * sigma);
        let reach2 = reach * reach;
        // the bright stars' soft glow, four times wider (the eye's
        // scattering, as on a photograph of the sky)
        if (s.pos.w > 0.3 && r2 < min(144.0, reach2)) {
            sum += s.color.rgb * (s.pos.w - 0.3) * 0.05 * exp(-0.5 * r2 / 16.0);
        }
        if (r2 < min(9.0, reach2)) {
            // scintillation: slow and slight overhead, stronger low down
            // (the Legacy Viewer's stars flicker, starsF.glsl twinkle)
            let seed = hash3(floor(s.pos.xyz * 4096.0));
            let depth = select(mix(0.35, 0.05, clamp(d.z * 2.0, 0.0, 1.0)), 0.4, legacy);
            let wave = sin(t * (2.3 + 3.1 * seed) + seed * 40.0) * sin(t * (0.9 + 1.3 * seed) + seed * 17.0);
            sum += s.color.rgb * s.pos.w * exp(-0.5 * r2) * (1.0 + depth * wave);
        }
    }
    // Preferences › "Star brightness" (1 for the Legacy Viewer's stars)
    var col = sum * max(frame.sky_stars[2].w, 0.0);
    if (frame.sky_stars[1].w > 0.0) {
        col += milky_way(q, ax, ay, pixel) * frame.sky_stars[1].w;
    }
    return col * gain * extinction * glare;
}

// Textured (or analytic) disc of a heavenly body; rgb premultiplied, a coverage.
fn body_disc(dir: vec3<f32>, body: vec3<f32>, half_size: f32, slot: u32) -> vec4<f32> {
    let b = normalize(body);
    let mu = dot(dir, b);
    if (mu < 0.0) {
        return vec4<f32>(0.0);
    }
    var right = cross(b, vec3<f32>(0.0, 0.0, 1.0));
    if (dot(right, right) < 1e-6) {
        right = vec3<f32>(1.0, 0.0, 0.0);
    }
    right = normalize(right);
    let up = cross(right, b);
    let p = dir / mu - b;
    let uv = vec2<f32>(dot(p, right), -dot(p, up)) / half_size * 0.5 + vec2<f32>(0.5);
    if (any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0))) {
        return vec4<f32>(0.0);
    }
    let t = sample_tex_level(slot, uv, 0.0);
    return vec4<f32>(srgb_to_linear(t.rgb) * t.a, t.a);
}

// Rainbow and 22° halo, port of skyF.glsl's rainbow() and halo22() (Second
// Life viewer, Copyright (C) Linden Research, Inc., LGPL 2.1). `d` is the
// cosine between the view and the light. The textures hold Second Life's
// coordinates, whose v runs up the image: sampled at 1 - v, with the repeat
// wrap the GL texture had.
fn sky_rainbow(d: f32) -> vec3<f32> {
    let moisture = frame.sky_optics.x;
    let slot = frame.sky_optics_tex.x;
    if (slot == 0u || moisture <= 0.0) {
        return vec3<f32>(0.0);
    }
    // the colors sit at v 0.175..0.25 (view nearly opposite the light);
    // above 0.25 the interior is stretched over the rest of the texture
    var v = clamp(-0.575 - d, 0.0, 1.0);
    v = clamp(v, 0.0, 0.25) + max(0.0, v - 0.25) * 4.2857;
    let rad = (frame.sky_optics.y - 5.0) / 1024.0;
    let t = sample_tex_level(slot, vec2<f32>(rad + 0.5, 1.0 - v), 0.0).rgb;
    return pow(t, vec3<f32>(1.8)) * moisture;
}

fn sky_halo(d: f32) -> vec3<f32> {
    let ice = frame.sky_optics.z;
    let slot = frame.sky_optics_tex.y;
    if (slot == 0u || ice <= 0.0) {
        return vec3<f32>(0.0);
    }
    let c = clamp(d, 0.1, 1.0);
    let v = sqrt(clamp(1.0 - c * c, 0.0, 1.0));
    return sample_tex_level(slot, vec2<f32>(0.0, 1.0 - v), 0.0).rgb * ice;
}

// The sky seen along a ray whose own footprint is not known (bent by the
// water, reflected): the size of the view's middle pixel, laid at right
// angles to the ray. The middle pixel's own axes would lie along a ray far
// from the view and draw its stars as dashes.
fn sky_full(dir: vec3<f32>) -> vec3<f32> {
    let centre = sky_ray(vec2<f32>(0.0));
    let middle = sky_footprint(vec2<f32>(0.0), centre);
    let d = normalize(dir);
    let side = select(vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(1.0, 0.0, 0.0), abs(d.z) > 0.9);
    let u = normalize(cross(side, d));
    var foot: SkyFootprint;
    foot.across = u * length(middle.across);
    foot.down = cross(d, u) * length(middle.down);
    return sky_full_at(dir, foot);
}

fn ocean_sun_radius() -> f32 {
    return select(0.0274, 0.025 * max(frame.sky_sun.w, 0.0), frame.tex_slots.y != 0u);
}

fn ocean_uses_filtered_sun() -> bool {
    let mode = water_fx.ocean_compare.x;
    let radius = ocean_sun_radius();
    // The planar and FFT passes transfer ownership only once the reflected
    // solar disk's visible area reaches zero.
    let above = frame.sky_sun.z >= 0.0 || (frame.sky_sun.w > 0.0 && frame.sky_sun.z > -radius);
    return water_fx_on(2048u) && water_fx_on(1u) && above && mode != 3.0 && mode != 5.0;
}

fn sky_full_at(dir: vec3<f32>, foot: SkyFootprint) -> vec3<f32> {
    let d = normalize(dir);
    let a = atmos_eval(d, false);
    let clouds = sky_cloud_layer_at(frame.camera_pos.xyz, d, foot.across, foot.down);
    let haze = clamp(a.color * 2.0, vec3<f32>(0.0), vec3<f32>(5.0));
    // skyF.glsl adds these features before its x 2. Only the unobstructed
    // part of the background contributes a halo or a rainbow through a cloud.
    let optics = sky_rainbow(a.light_dot) + sky_halo(a.light_dot);
    let clear = clamp((a.color + optics) * 2.0, vec3<f32>(0.0), vec3<f32>(5.0));
    let transmission = clouds.transmission;
    let c = mix(haze, clouds.color, clouds.opacity) + (clear - haze) * transmission;
    let foreground_sky = srgb_to_linear(c) * frame.sky_cloud_pd2.w;
    let stars = sky_stars(d, foreground_sky, foot) * transmission;
    var col = foreground_sky + stars;
    // moon
    if (frame.tex_slots.z != 0u && frame.sky_moon.w > 0.0) {
        let m = body_disc(d, frame.sky_moon.xyz, 0.035 * frame.sky_moon.w, frame.tex_slots.z);
        if (m.a > 0.0) {
            let limb = smoothstep(-0.001, 0.001, d.z);
            let low = horizon_body_weight(frame.sky_moon.z);
            let light = mix(vec3<f32>(1.0), horizon_disc_source(frame.sky_moon.z), low);
            // The moon eclipses stars and clear night sky. The closer
            // cloud and its airlight survive even over unlit lunar texels.
            let front = srgb_to_linear(max(c - clear * transmission, vec3<f32>(0.0))) * frame.sky_cloud_pd2.w;
            let lunar_mask = m.a * 0.9 * limb;
            col = mix(foreground_sky, front, lunar_mask * (1.0 - low))
                + stars * (1.0 - lunar_mask)
                + m.rgb * light * frame.sky_misc.z * 2.0 * transmission * limb;
        }
    }
    // The dedicated water planar capture supplies the environment. Its FFT
    // material supplies the sun at full shading resolution with wave filtering.
    if (frame.misc.w == 3.0 && ocean_uses_filtered_sun()) { return col; }
    // sun
    let sd = normalize(frame.sky_sun.xyz);
    let limb = smoothstep(-0.001, 0.001, d.z);
    if (frame.sky_sun.w > 0.0 && limb > 0.0) {
        if (frame.tex_slots.y != 0u) {
            let s = body_disc(d, sd, 0.025 * frame.sky_sun.w, frame.tex_slots.y);
            if (s.a > 0.0) {
                col += s.rgb * horizon_sun_source(vec3<f32>(1.0)) * (6.0 * transmission * limb);
            }
        } else {
            let mu = dot(d, sd);
            let disk = smoothstep(0.99955, 0.9997, mu);
            if (disk > 0.0) {
                col += horizon_sun_source(frame.sun_color.rgb) * (disk * 6.0 * transmission * limb);
            }
        }
    }
    return col;
}

fn sky_pixel(in: SkyOut) -> vec4<f32> {
    // from the camera, not region positions minus the camera: those rounded
    // differently each frame and the sky shook as it moved (#1059)
    let dir = sky_ray(in.ndc);
    // Under the rim of the dome a probe's capture has no sky: LLVOWLSky::calcPhi
    // ends the dome at pi/8 from its apex, and LLDrawPoolWLSky::renderDome
    // lowers it by the dome offset (about 5.4 degrees under the horizon by
    // default). The Legacy Viewer's captures draw the water there; Aurora's have
    // no water pass, so this stands in for the open sea around the terrain: the
    // sky in the mirror, by a Fresnel term. Haze here lit the sides of everything
    // outdoors; black left a band the Legacy Viewer does not have.
    if ((frame.light_mode.z & PROBE_CAPTURE_DOME) != 0u) {
        let rim_up = 0.92387953 - frame.sky_misc.x;
        let d = normalize(dir);
        if (d.z < rim_up / sqrt(0.14644661 + rim_up * rim_up)) {
            let fresnel = 0.02 + 0.98 * pow(1.0 - min(abs(d.z), 1.0), 5.0);
            return vec4<f32>(sky_color(vec3<f32>(d.x, d.y, abs(d.z))) * fresnel, 1.0);
        }
    }
    var col = sky_full_at(dir, sky_footprint(in.ndc, dir));
    if (camera_underwater()) {
        let wf = water_fog_view(dir * 512.0, frame.water_normal.w);
        col = col * wf.transmission + wf.color;
    }
    return vec4<f32>(col, 1.0);
}

@fragment
fn fs_sky(in: SkyOut) -> @location(0) vec4<f32> {
    return sky_pixel(in);
}

@fragment
fn fs_sky_g(in: SkyOut) -> GOut {
    var o: GOut;
    o.color = sky_pixel(in);
    o.gbuf = vec4<f32>(0.5, 0.5, 1.0, 0.0);
    return o;
}

// --------------------------------------------------------------- terrain

// Classic terrain (four detail textures). The PBR terrain has its own
// stage (TerrainPbrOut, vs_terrain_pbr, fs_terrain_pbr): one shader each, so
// that textured regions keep the cost of the classic one (its varyings,
// implicit-gradient samples and registers).
struct TerrainOut {
    @invariant @builtin(position) clip: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) comp: f32,
    @location(4) @interpolate(flat) record: u32,
};

struct TerrainPbrOut {
    @invariant @builtin(position) clip: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) comp: f32,
    @location(4) @interpolate(flat) record: u32,
    @location(5) region_pos: vec3<f32>,
    @location(6) tangent0: vec4<f32>,
    @location(7) tangent1: vec4<f32>,
    @location(8) tangent2: vec4<f32>,
    @location(9) tangent3: vec4<f32>,
    @location(10) blend_noise: f32,
};

// textureUtilV.glsl terrain_tangent_space_transform, applied per vertex
// before interpolation, as pbrterrainV.glsl does for each of the four layers.
fn terrain_transform_tangent(rec: DrawRecord, n: vec3<f32>, raw: vec4<f32>) -> vec4<f32> {
    let scale_sign = sign(rec.uv_st.xy);
    var weights = vec2<f32>(cos(rec.params.x), sin(rec.params.x)) * scale_sign;
    weights.x += 1.0 - abs(sign(sign(weights.x) + 0.5 * sign(weights.y)));
    weights.y = -weights.y;
    let t = weights.x * raw.xyz + weights.y * raw.w * cross(n, raw.xyz);
    return vec4<f32>(normalize(t), raw.w * scale_sign.x * scale_sign.y);
}

@vertex
fn vs_terrain(in: VsIn) -> TerrainOut {
    let rec = records[in.instance];
    // The position of vs_depth, operation for operation: the depth prepass
    // draws the terrain with it, and without multisampling the scene pass
    // tests the terrain against that very depth. Computed in region
    // coordinates here, the depth differed by a rounding and patches of
    // terrain were rejected, showing the sky.
    let model = eye_model(rec, in);
    let ep = model * vec4<f32>(vertex_position(rec, in), 1.0);
    var out: TerrainOut;
    out.clip = eye_clip(rec, ep);
    // (lighting, shadows and fog keep region coordinates)
    out.world_pos = ep.xyz + frame.eye.xyz;
    out.normal = vertex_normal(rec, in);
    // region metres; the composition in uv.x (world/terrain.rs build_chunk)
    out.uv = in.pos.xy;
    out.comp = in.uv.x;
    out.record = in.instance;
    return out;
}

@vertex
fn vs_terrain_pbr(in: VsIn) -> TerrainPbrOut {
    let rec = records[in.instance];
    // the position of vs_terrain, operation for operation (same prepass)
    let model = eye_model(rec, in);
    let ep = model * vec4<f32>(vertex_position(rec, in), 1.0);
    var out: TerrainPbrOut;
    out.clip = eye_clip(rec, ep);
    out.world_pos = ep.xyz + frame.eye.xyz;
    out.normal = vertex_normal(rec, in);
    let raw = vec4<f32>(terrain_tangent(in.weights), in.normal.w);
    out.tangent0 = terrain_transform_tangent(records[rec.tex.x], out.normal, raw);
    out.tangent1 = terrain_transform_tangent(records[rec.tex.y], out.normal, raw);
    out.tangent2 = terrain_transform_tangent(records[rec.tex.z], out.normal, raw);
    out.tangent3 = terrain_transform_tangent(records[rec.tex.w], out.normal, raw);
    out.uv = in.pos.xy;
    out.region_pos = in.pos;
    out.comp = in.uv.x;
    out.blend_noise = in.uv.y;
    out.record = in.instance;
    return out;
}

// IMG_ALPHA_GRAD (skins/default/textures/alpha_gradient.tga, Second Life
// viewer, Copyright (C) Linden Research, Inc., LGPL 2.1): 256 x 1 alpha
// ramp from 255 down to 0, slightly eased at both ends. Four 8-bit texels
// per word, first texel in the low byte.
const TERRAIN_ALPHA_RAMP: array<u32, 64> = array<u32, 64>(
    0xfdfdfeffu, 0xfbfbfbfcu, 0xf9f9fafau, 0xf6f6f7f7u, 0xf3f4f4f5u, 0xf0f1f1f2u, 0xedeeeeefu, 0xeaeaebecu,
    0xe6e7e7e8u, 0xe3e3e4e5u, 0xdfe0e1e2u, 0xdbdcdddfu, 0xd7d9d9dau, 0xd3d5d5d7u, 0xcfd0d2d3u, 0xcbcccdcfu,
    0xc7c8c9cau, 0xc2c3c5c6u, 0xbebfc0c1u, 0xb9babbbdu, 0xb5b6b7b9u, 0xb0b1b2b4u, 0xabacaeafu, 0xa7a8a9abu,
    0xa2a4a4a6u, 0x9d9ea0a1u, 0x989a9b9cu, 0x94959697u, 0x8f8f9193u, 0x8a8a8c8du, 0x84868788u, 0x80818283u,
    0x7b7b7d7eu, 0x7676787au, 0x70727374u, 0x6c6c6f6fu, 0x6768696au, 0x62636466u, 0x5d5e5f61u, 0x585a5b5cu,
    0x53545657u, 0x4f505152u, 0x4a4c4d4eu, 0x45474849u, 0x41424344u, 0x3d3d3f3fu, 0x38393a3bu, 0x34353537u,
    0x2f303232u, 0x2c2c2e2fu, 0x2728292bu, 0x23242527u, 0x20212223u, 0x1d1e1e1fu, 0x19191b1cu, 0x15161718u,
    0x12131415u, 0x0f101111u, 0x0c0d0d0fu, 0x090a0a0bu, 0x06070909u, 0x04050506u, 0x02020303u, 0x00010101u,
);

fn terrain_ramp_texel(i: u32) -> f32 {
    return f32((TERRAIN_ALPHA_RAMP[i >> 2u] >> ((i & 3u) * 8u)) & 0xffu) / 255.0;
}

// texture(alpha_ramp, vec2(u, ..)).a with the ramp's GL_LINEAR filtering
// and TAM_CLAMP addressing (texel centers at (i + 0.5) / 256).
fn terrain_ramp(u: f32) -> f32 {
    let x = clamp(u * 256.0 - 0.5, 0.0, 255.0);
    let i = u32(x);
    return mix(terrain_ramp_texel(i), terrain_ramp_texel(min(i + 1u, 255u)), x - f32(i));
}

// terrainF.glsl / terrainV.glsl layer weights for the composition value c
// in [0, 3]: mix(mix(d3, d2, R(c - 2)), mix(d1, d0, R(c)), R(c - 1)) with R
// the alpha ramp, written as one weight per detail texture.
fn terrain_weights(c: f32) -> vec4<f32> {
    let a1 = terrain_ramp(c);
    let a2 = terrain_ramp(c - 2.0);
    let af = terrain_ramp(c - 1.0);
    return vec4<f32>(af * a1, af * (1.0 - a1), (1.0 - af) * a2, (1.0 - af) * (1.0 - a2));
}

// LLDrawPoolTerrain binds IMG_ALPHA_GRAD_2D, not the one-dimensional ramp
// used by the old approximation above. Slot 6 is reserved by TextureTable.
// Its decoded image is top-down; LLSurfacePatch::eval supplies GL coordinates.
fn terrain_noise_weights(c: f32, noise: f32, dx: vec2<f32>, dy: vec2<f32>, clamp_sampler: sampler) -> vec4<f32> {
    let ramp_loc = tex_loc[6u];
    let uv = vec2<f32>(c, 1.0 - noise);
    let gx = dx * vec2<f32>(1.0, -1.0);
    let gy = dy * vec2<f32>(1.0, -1.0);
    let a = textureSampleGrad(tex_pages[ramp_loc >> 16u], clamp_sampler, uv, ramp_loc & 0xffffu, gx, gy).r;
    let b = textureSampleGrad(tex_pages[ramp_loc >> 16u], clamp_sampler, uv - vec2<f32>(2.0, 0.0), ramp_loc & 0xffffu, gx, gy).r;
    let f = textureSampleGrad(tex_pages[ramp_loc >> 16u], clamp_sampler, uv - vec2<f32>(1.0, 0.0), ramp_loc & 0xffffu, gx, gy).r;
    return vec4<f32>(f * a, f * (1.0 - a), (1.0 - f) * b, (1.0 - f) * (1.0 - b));
}

fn terrain_mix_weights(in: TerrainPbrOut, dx: vec3<f32>, dy: vec3<f32>, blend_dx: vec2<f32>, blend_dy: vec2<f32>, clamp_sampler: sampler) -> vec4<f32> {
    let rec = records[in.record];
    if (rec.flags.z != 0u) {
        // LLTerrainPaintMap stores slots 2..4 in linear RGB; slot 1 is the
        // remainder. No height/noise threshold is applied to a paintmap.
        let slot = rec.flags.z;
        let loc = tex_loc[slot];
        // Real terrain keeps clamped paint edges. Synthetic coast mirrors only
        // outside axes: repeat would join unrelated opposite edges at the seam.
        var uv = in.region_pos.xy / rec.mat_uv.xy;
        var gx = dx.xy / rec.mat_uv.xy;
        var gy = dy.xy / rec.mat_uv.xy;
        if ((rec.flags.x & FLAG_RENDER_ONLY_TERRAIN) != 0u) {
            let outside = vec2<bool>(uv.x < 0.0 || uv.x > 1.0, uv.y < 0.0 || uv.y > 1.0);
            let period = uv - 2.0 * floor(uv * 0.5);
            let reflected = 1.0 - abs(1.0 - period);
            let direction = select(vec2<f32>(1.0), select(vec2<f32>(1.0), vec2<f32>(-1.0), period > vec2<f32>(1.0)), outside);
            uv = select(uv, reflected, outside);
            // Analytic gradients, not derivatives across the periodic fold.
            gx *= direction;
            gy *= direction;
        }
        var other = max(textureSampleGrad(tex_pages[loc >> 16u], clamp_sampler, uv, loc & 0xffffu, gx, gy).rgb, vec3<f32>(0.0));
        other /= max(1.0, dot(other, vec3<f32>(1.0)));
        return vec4<f32>(max(0.0, 1.0 - dot(other, vec3<f32>(1.0))), other);
    }
    let weights = max(terrain_noise_weights(clamp(in.comp, 0.0, 3.0), in.blend_noise, blend_dx, blend_dy, clamp_sampler) - vec4<f32>(0.1), vec4<f32>(0.0));
    return weights / dot(weights, vec4<f32>(1.0));
}

// LLDrawPoolTerrain::renderFullShaderPBR and pbrterrainUtilF.glsl:
// 8 m repeats, triplanar sharpness 8, material cutoff .1, plane cutoff .01.
// Shared material records keep the ordinary bindless texture table and make
// terrain edits independent of the chunk geometry. Explicit gradients let
// zero-weight layers/planes leave without sampling any maps.
struct TerrainMaterial {
    color: vec4<f32>,
    orm: vec3<f32>,
    normal: vec3<f32>,
    emissive: vec3<f32>,
    cutoff: f32,
};

fn terrain_uv(p: vec2<f32>, rec: DrawRecord) -> vec2<f32> {
    let v = p * rec.uv_st.xy;
    let c = cos(rec.params.x);
    let s = sin(rec.params.x);
    // terrain_texture_transform flips V before and after KHR's rotation.
    return vec2<f32>(c*v.x-s*v.y, s*v.x+c*v.y);
}

fn terrain_sample(slot: u32, uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> vec4<f32> {
    let loc = tex_loc[slot];
    return textureSampleGrad(tex_pages[loc >> 16u], tex_sampler, uv, loc & 0xffffu, dx, dy);
}

fn terrain_layer(rec: DrawRecord, p: vec3<f32>, dx: vec3<f32>, dy: vec3<f32>, n: vec3<f32>, tangent: vec4<f32>, planes: vec3<f32>, alpha_only: bool) -> TerrainMaterial {
    var result = TerrainMaterial(vec4<f32>(0.0), vec3<f32>(0.0), vec3<f32>(0.0), vec3<f32>(0.0), rec.params.w);
    let tangent_sign = tangent.w;
    for (var axis = 0u; axis < 3u; axis++) {
        if (planes[axis] <= 0.0) { continue; }
        var uv = p.xy;
        var ux = dx.xy;
        var uy = dy.xy;
        if (axis == 0u) {
            let sign = select(-1.0, 1.0, n.x >= 0.0);
            uv = p.yz * vec2<f32>(sign, 1.0);
            ux = dx.yz * vec2<f32>(sign, 1.0);
            uy = dy.yz * vec2<f32>(sign, 1.0);
        } else if (axis == 1u) {
            let sign = select(1.0, -1.0, n.y >= 0.0);
            uv = p.xz * vec2<f32>(sign, 1.0);
            ux = dx.xz * vec2<f32>(sign, 1.0);
            uy = dy.xz * vec2<f32>(sign, 1.0);
        }
        let gl_tc = terrain_uv(uv, rec) + vec2<f32>(rec.uv_st.z, -rec.uv_st.w);
        let gl_tx = terrain_uv(ux, rec);
        let gl_ty = terrain_uv(uy, rec);
        // LLImageRaw is bottom-up; our decoded JPEG2000 rows are top-down.
        // Convert the completed GL transform, including offset and gradients.
        let tc = vec2<f32>(gl_tc.x, 1.0 - gl_tc.y);
        let tx = gl_tx * vec2<f32>(1.0, -1.0);
        let ty = gl_ty * vec2<f32>(1.0, -1.0);
        let color = terrain_sample(rec.tex.x, tc, tx, ty);
        result.color += vec4<f32>(srgb_to_linear(color.rgb), color.a) * rec.base_color * planes[axis];
        if (alpha_only) { continue; }
        let orm = terrain_sample(rec.tex.z, tc, tx, ty).rgb * vec3<f32>(1.0, rec.params.z, rec.params.y);
        let emission = srgb_to_linear(terrain_sample(rec.tex.w, tc, tx, ty).rgb) * rec.emissive.rgb;
        var mapped = vec3<f32>(0.0, 0.0, 1.0);
        if (rec.tex.y != 1u) {
            mapped = terrain_sample(rec.tex.y, tc, tx, ty).rgb * 2.0 - vec3<f32>(1.0);
        }
        // pbrterrainUtilF.glsl's axial normal orientation. Blend tangent-space
        // samples first, then apply the material's transformed Mikk basis once.
        mapped = vec3<f32>(mapped.xy * select(1.0, -1.0, n[axis] < 0.0), mapped.z);
        if (axis == 0u) { mapped = vec3<f32>(vec2<f32>(-mapped.y, mapped.x) * tangent_sign, mapped.z); }
        if (axis == 1u) { mapped = vec3<f32>(-mapped.xy, mapped.z); }
        result.orm += orm * planes[axis];
        result.normal += mapped * planes[axis];
        result.emissive += emission * planes[axis];
    }
    if (!alpha_only) {
        // MikkTSpace leaves T interpolated here; renormalizing it or deriving
        // it from N changes relief on curved terrain (pbrterrainF.glsl).
        let t = tangent.xyz;
        let b = tangent_sign * cross(n, t);
        result.normal = normalize(t * result.normal.x + b * result.normal.y + n * result.normal.z);
    }
    return result;
}

fn terrain_material(in: TerrainPbrOut, dx: vec3<f32>, dy: vec3<f32>, blend_dx: vec2<f32>, blend_dy: vec2<f32>, alpha_only: bool, clamp_sampler: sampler) -> TerrainMaterial {
    let rec = records[in.record];
    let n = normalize(in.normal);
    let tangents = array<vec4<f32>, 4>(in.tangent0, in.tangent1, in.tangent2, in.tangent3);
    var result = TerrainMaterial(vec4<f32>(0.0), vec3<f32>(0.0), vec3<f32>(0.0), vec3<f32>(0.0), 0.0);
    let weights = terrain_mix_weights(in, dx, dy, blend_dx, blend_dy, clamp_sampler);
    var planes = pow(abs(n), vec3<f32>(8.0));
    planes /= dot(planes, vec3<f32>(1.0));
    planes = max(planes - vec3<f32>(0.01), vec3<f32>(0.0));
    planes /= dot(planes, vec3<f32>(1.0));
    for (var layer = 0u; layer < 4u; layer++) {
        if (weights[layer] <= 0.0) { continue; }
        let layer_record = records[rec.tex[layer]];
        let tangent = tangents[layer];
        let sample = terrain_layer(layer_record, in.region_pos, dx, dy, n, tangent, planes, alpha_only);
        result.color += sample.color * weights[layer];
        result.orm += sample.orm * weights[layer];
        result.normal += sample.normal * weights[layer];
        result.emissive += sample.emissive * weights[layer];
        result.cutoff += sample.cutoff * weights[layer];
    }
    result.normal = normalize(result.normal + n * 0.000001);
    return result;
}

fn terrain_color(in: TerrainOut) -> vec3<f32> {
    let rec = records[in.record];
    // uv is region-space meters; detail textures repeat every uv_st.x meters
    let tc = in.uv / max(rec.uv_st.x, 0.1);
    let t0 = sample_tex(rec.tex.x, tc).rgb;
    let t1 = sample_tex(rec.tex.y, tc).rgb;
    let t2 = sample_tex(rec.tex.z, tc).rgb;
    let t3 = sample_tex(rec.tex.w, tc).rgb;
    let w = terrain_weights(clamp(in.comp, 0.0, 3.0));
    let w0 = w.x;
    let w1 = w.y;
    let w2 = w.z;
    let w3 = w.w;
    var albedo = srgb_to_linear(t0 * w0 + t1 * w1 + t2 * w2 + t3 * w3);
    if (rec.tex.x == 0u && rec.tex.y == 0u) {
        // no detail textures: flat palette (sand, grass, earth, rock)
        let p0 = vec3<f32>(0.62, 0.55, 0.40);
        let p1 = vec3<f32>(0.20, 0.32, 0.14);
        let p2 = vec3<f32>(0.30, 0.25, 0.18);
        let p3 = vec3<f32>(0.42, 0.42, 0.44);
        albedo = srgb_to_linear(p0 * w0 + p1 * w1 + p2 * w2 + p3 * w3) * 1.6;
    }
    let n = normalize(in.normal);
    let dx=dpdx(in.world_pos);let dy=dpdy(in.world_pos);
    var receiving:f32;
    let wash=shore_surface_sample(in.world_pos,shore_face_normal(dx,dy,n),&receiving);
    let footprint=max(length(dx.xy),length(dy.xy));
    var wet=0.0;
    if(water_fx_on(1024u) && receiving<1.0) {
        // Preserve the original wet material underwater and outside a surveyed
        // swash zone. On a live beach recent high water controls drying.
        let level=water_fx_bed(in.world_pos.xy).y;
        wet=(1.0-receiving)*(1.0-smoothstep(0.05,0.45,in.world_pos.z-level))*smoothstep(-2.0,-0.1,in.world_pos.z-level);
        albedo*=1.0-wet*0.32;
    }
    let v = normalize(frame.camera_pos.xyz - in.world_pos);
    let dist = distance(in.world_pos, frame.camera_pos.xyz);
    let sh = sun_shadow(in.world_pos, n, dist, in.clip.xy);
    let cloud = cloud_direct_visibility(in.world_pos, frame.sun_dir.xyz);
    var wet_light=vec3<f32>(0.0);
    if(wet>0.0) {
        let l=normalize(frame.sun_dir.xyz);let half_vec=normalize(l+v);
        let nv=max(dot(n,v),0.001);let nl=max(dot(n,l),0.0);
        let fresnel=0.02037+0.97963*pow(1.0-nv,5.0);
        let glint=d_ggx(max(dot(n,half_vec),0.0),0.08)*v_smith(nv,nl,0.08)*nl*0.02;
        wet_light=(sky_color(reflect(-v,n))*fresnel*0.25+frame.sun_color.rgb*min(glint,2.0)*sh*cloud)*wet;
    }
    if (is_classic_sky()) {
        let a = ll_surface_atmos(in.world_pos - frame.camera_pos.xyz);
        let ground=ll_classic_diffuse(albedo, n, in.world_pos, sh, cloud, in.clip.xy, a) + wet_light + albedo*cloud*water_caustics(in.world_pos,n);
        let hazed=ll_haze(shore_surface_color(ground,in.world_pos,n,v,sh*cloud,wash,footprint),a);
        var color=hazed*water_scene_light(in.world_pos);
        if(camera_underwater() || (water_fx_on(256u) && in.world_pos.z<camera_water_level())){color=apply_fog(color,in.world_pos);}
        return light_tiles_checked(debug_view(color, in.world_pos, n, dist, in.clip.xy), in.world_pos, in.clip.xy);
    }
    let col = shade_pbr(albedo, 0.0, mix(0.92,0.4,wet), 1.0, n, v, in.world_pos, sh, cloud, in.clip.xy, true) + wet_light + albedo*cloud*water_caustics(in.world_pos,n);
    let washed=shore_surface_color(col,in.world_pos,n,v,sh*cloud,wash,footprint);
    return light_tiles_checked(debug_view(apply_fog(washed*water_scene_light(in.world_pos), in.world_pos), in.world_pos, n, dist, in.clip.xy), in.world_pos, in.clip.xy);
}

fn terrain_pbr_shaded(in: TerrainPbrOut) -> Shaded {
    let dx = dpdx(in.region_pos);
    let dy = dpdy(in.region_pos);
    let blend_dx = dpdx(vec2<f32>(in.comp, in.blend_noise));
    let blend_dy = dpdy(vec2<f32>(in.comp, in.blend_noise));
    let geo = normalize(in.normal);
    let surface_dx=dpdx(in.world_pos);let surface_dy=dpdy(in.world_pos);
    let wash=shore_surface_wash(in.world_pos,shore_face_normal(surface_dx,surface_dy,geo));
    let footprint=max(length(surface_dx.xy),length(surface_dy.xy));
    let material = terrain_material(in, dx, dy, blend_dx, blend_dy, false, lin_clamp);
    surface_occlusion = normal_map_occlusion(geo, material.normal, in.world_pos, 1.0 / in.clip.w);
    screen_surface = true;
    contact_surface = true;
    if (material.color.a < material.cutoff) { discard; }
    let n = material.normal;
    let v = normalize(frame.camera_pos.xyz - in.world_pos);
    let dist = distance(in.world_pos, frame.camera_pos.xyz);
    let sh = sun_shadow(in.world_pos, geo, dist, in.clip.xy);
    let cloud = cloud_direct_visibility(in.world_pos, frame.sun_dir.xyz);
    let metal = clamp(material.orm.b, 0.0, 1.0);
    // pbrterrainF.glsl writes the material's ORM unchanged. Broadening its
    // roughness from normal derivatives washes out terrain relief.
    let rough = clamp(material.orm.g, 0.03, 1.0);
    let ao = select(1.0, material.orm.r, frame.sky_ll.z > 0.5);
    // pbrterrainF.glsl writes its emissive only with HAS_EMISSIVE
    let emissive = select(material.emissive, vec3<f32>(0.0), deferred_emissive_off());
    var color: vec3<f32>;
    if (is_classic_sky()) {
        let a = ll_surface_atmos(in.world_pos - frame.camera_pos.xyz);
        color = (ll_classic_pbr(material.color.rgb, metal, rough, ao, n, v, in.world_pos, sh, cloud, in.clip.xy, a)
            + emissive) * ll_final_scale()
            + ll_classic_pbr_local(material.color.rgb, metal, rough, n, v, in.world_pos, in.clip.xy);
        color += material.color.rgb * cloud * water_caustics(in.world_pos, n);
        color = ll_haze(shore_surface_color(color,in.world_pos,geo,v,sh*cloud,wash,footprint),a);
        if (camera_underwater() || (water_fx_on(256u) && in.world_pos.z < camera_water_level())) {
            color = apply_fog(color * water_scene_light(in.world_pos), in.world_pos);
        }
    } else {
        color = shade_pbr(material.color.rgb, metal, rough, ao, n, v, in.world_pos, sh, cloud, in.clip.xy, false) + emissive;
        color += material.color.rgb * cloud * water_caustics(in.world_pos, n);
        color = shore_surface_color(color,in.world_pos,geo,v,sh*cloud,wash,footprint);
        color = apply_fog(color * water_scene_light(in.world_pos), in.world_pos);
    }
    color = debug_view(color, in.world_pos, n, dist, in.clip.xy);
    return Shaded(vec4<f32>(light_tiles_checked(color, in.world_pos, in.clip.xy), 1.0),n,rough,metal);
}

// Orient the derivative normal to the rendered face. Smooth lighting normals
// cannot turn a vertical wall into a beach, even along its bevel.
fn shore_face_normal(dx:vec3<f32>,dy:vec3<f32>,reference:vec3<f32>)->vec3<f32> {
    let face=cross(dx,dy);
    let n=face*inverseSqrt(max(dot(face,face),1e-20));
    return select(-n,n,dot(n,reference)>=0.0);
}

struct ShoreResidue {foam:f32,wetness:f32}

fn shore_surface_wash(pos:vec3<f32>,geo:vec3<f32>)->ShoreResidue {
    var receiving:f32;
    return shore_surface_sample(pos,geo,&receiving);
}

fn shore_surface_sample(pos:vec3<f32>,geo:vec3<f32>,receiving:ptr<function,f32>)->ShoreResidue {
    var dry:ShoreResidue;
    *receiving=0.0;
    if(!water_fx_on(16384u) || geo.z<0.80){return dry;}
    // The probe and planar captures keep a stable ground material. They
    // must not bake the transient foam or consult the main-view cutout.
    if(in_reflection_pass()){return dry;}
    let area=textureLoad(water_ground,vec2<i32>(0,64),0);
    let local=pos.xy-area.xy;
    if(area.w<=0.0 || area.z<=0.0 || any(local<vec2<f32>(0.0)) || any(local>=vec2<f32>(area.z))){return dry;}
    // Use the plane key of this region, including beyond the smaller contact
    // bed. Never interpolate the water heights of neighbouring simulators.
    let cell=vec2<i32>(floor(local*(f32(textureDimensions(water_ground).x)/area.z)));
    let local_cell=textureLoad(water_ground,cell+vec2<i32>(0,65),0);
    let level=local_cell.y;
    let height_above=pos.z-level;
    let family=water_fx.wave_frame.macro_wave;
    if(height_above<=-0.22 || height_above>max(0.45,0.72*family.state.y) || family.state.y<=0.0){return dry;}
    if(water_excluded(pos)){return dry;}
    let packed=u32(local_cell.w)&~SHORE_NATIVE_DRY;
    let slope=length(geo.xy)/geo.z;
    let land=smoothstep(-0.22,-0.025,height_above);
    if((u32(local_cell.w)&SHORE_NATIVE_DRY)!=0u){
        let side=i32(textureDimensions(water_ground).x);
        let edge=f32(min(min(cell.x,cell.y),side-1-max(cell.x,cell.y)));
        *receiving=land*area.w*smoothstep(0.0,3.0,edge)*(1.0-smoothstep(0.34,0.75,slope));
    }
    // A surveyed dry terrace can own the legacy wet band far beyond the
    // 3x3 wave filter. It receives a water film only if a crest reaches it.
    let nearest=64.0-f32(packed>>8u)/128.0;
    if(packed==0u || ((packed&255u)>0u && (nearest>12.0 || nearest< -16.0))){return dry;}
    let coast=shoreward_directed_chart(water_ground,area,pos.xy,level,family.state.xy,water_fx.caustic_center.z,shore_approach(family.rotations,family.state));
    *receiving=max(*receiving,land*shore_wash_domain(coast,slope));
    if(!water_fx_on(2u) && !water_fx_on(1024u)){return dry;}
    let wash=shore_runup(coast,height_above,slope);
    // The ocean has sole ownership of live water color, depth, normals and
    // reflections. Opaque terrain and meshes contribute stranded residue only.
    return ShoreResidue(land*wash.foam,land*wash.wetness);
}

// Drained sand retains its own lighting and material. Darken wet grains;
// a spent strand stays on the ground after moving surface foam has left.
fn shore_surface_color(base:vec3<f32>,pos:vec3<f32>,geo:vec3<f32>,view:vec3<f32>,shadow:f32,wash:ShoreResidue,footprint:f32)->vec3<f32> {
    let moisture=select(0.0,wash.wetness,water_fx_on(1024u));
    let foam=select(0.0,wash.foam,water_fx_on(2u));
    let damp=base*(1.0-0.24*moisture);
    if(foam<=0.001){return damp;}
    let lace=shore_wash_foam_pattern(pos.xy,foam,footprint);
    return mix(damp,ocean_film_light(geo,0.0,view,shadow),0.65*lace);
}

@fragment
fn fs_terrain(in: TerrainOut) -> @location(0) vec4<f32> {
    let col = terrain_color(in);
    if (reflection_clip(in.world_pos)) {
        discard;
    }
    return vec4<f32>(col, 1.0);
}

@fragment
fn fs_terrain_g(in: TerrainOut) -> GOut {
    var o: GOut;
    o.color = vec4<f32>(terrain_color(in), 1.0);
    let n=normalize(in.normal);
    o.gbuf=vec4<f32>(oct_encode(n),1.0,0.0);
    return o;
}

@fragment
fn fs_terrain_pbr(in: TerrainPbrOut) -> @location(0) vec4<f32> {
    let shaded = terrain_pbr_shaded(in);
    if (reflection_clip(in.world_pos)) {
        discard;
    }
    return shaded.color;
}

@fragment
fn fs_terrain_pbr_g(in: TerrainPbrOut) -> GOut {
    var o: GOut;
    let shaded = terrain_pbr_shaded(in);
    o.color = shaded.color;
    o.gbuf = gbuffer(shaded);
    return o;
}

// Match the main terrain mask before writing either single-sample depth or
// MSAA depth. Alpha-only sampling skips ORM, normal and emissive maps.
fn terrain_depth_mask(in: TerrainPbrOut) {
    let dx = dpdx(in.region_pos);
    let dy = dpdy(in.region_pos);
    let blend_dx = dpdx(vec2<f32>(in.comp, in.blend_noise));
    let blend_dy = dpdy(vec2<f32>(in.comp, in.blend_noise));
    if ((records[in.record].flags.x & FLAG_ALPHA_MASK) != 0u) {
        let material = terrain_material(in, dx, dy, blend_dx, blend_dy, true, lin_clamp);
        if (material.color.a < material.cutoff) { discard; }
    }
}

// Terrain shadow casters (the renderer's `shadow_terrain` pipeline, when not
// drawn depth only): vs_shadow's placement plus the terrain's inputs, so
// that the other casters keep vs_shadow / fs_shadow without them.
struct TerrainShadowOut {
    @builtin(position) clip: vec4<f32>,
    @location(1) @interpolate(flat) record: u32,
    @location(2) world_pos: vec3<f32>,
    @location(3) normal: vec3<f32>,
    @location(4) region_pos: vec3<f32>,
    @location(5) comp: f32,
    @location(6) blend_noise: f32,
};

@vertex
fn vs_shadow_terrain(in: VsIn) -> TerrainShadowOut {
    let rec = records[in.instance];
    let wp = skinned_model(rec, in) * vec4<f32>(vertex_position(rec, in), 1.0);
    var out: TerrainShadowOut;
    out.clip = shadow_params.vp * wp;
    out.record = in.instance;
    out.world_pos = wp.xyz;
    out.normal = vertex_normal(rec, in);
    out.region_pos = in.pos;
    out.comp = in.uv.x;
    out.blend_noise = in.uv.y;
    return out;
}

// Sun cascades and projector shadows use the same region coordinates,
// composition and triplanar alpha as colour, depth and picking. Derivatives
// precede the material branch so neighbouring fragments can use other modes.
fn terrain_shadow_mask(in: TerrainShadowOut) {
    let dx = dpdx(in.region_pos);
    let dy = dpdy(in.region_pos);
    let blend_dx = dpdx(vec2<f32>(in.comp, in.blend_noise));
    let blend_dy = dpdy(vec2<f32>(in.comp, in.blend_noise));
    if ((records[in.record].flags.x & (FLAG_TERRAIN | FLAG_PBR | FLAG_ALPHA_MASK)) == (FLAG_TERRAIN | FLAG_PBR | FLAG_ALPHA_MASK)) {
        var surface: TerrainPbrOut;
        surface.normal = in.normal;
        surface.region_pos = in.region_pos;
        surface.comp = in.comp;
        surface.blend_noise = in.blend_noise;
        surface.record = in.record;
        let material = terrain_material(surface, dx, dy, blend_dx, blend_dy, true, shadow_clamp);
        if (material.color.a < material.cutoff) { discard; }
    }
}

@fragment
fn fs_shadow_terrain(in: TerrainShadowOut) {
    terrain_shadow_mask(in);
    portal_clip(records[in.record], in.world_pos);
}

// Masked PBR terrain only: the other terrain is drawn by vs_depth.
@fragment
fn fs_terrain_depth(in: TerrainPbrOut) {
    terrain_depth_mask(in);
}

@fragment
fn fs_terrain_depth_normal(in: TerrainPbrOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    terrain_depth_mask(in);
    // the terrain stays put: the camera's motion alone
    let ep = vec4<f32>(in.world_pos - frame.eye.xyz, 1.0);
    return depth_normal(in.normal, front, frame.motion_vp * ep, frame.motion_prev_vp * ep, 0.0);
}

// Picking gives the region metres as the surface coordinates of a hit (the
// vertex uv holds the composition): classic and opaque PBR terrain.
@fragment
fn fs_terrain_pick(in: TerrainOut) -> @location(0) vec4<u32> {
    if ((records[in.record].flags.x & FLAG_RENDER_ONLY_TERRAIN) != 0u) { discard; }
    return vec4<u32>(in.record + 1u, bitcast<u32>(in.clip.z), bitcast<u32>(in.uv.x), bitcast<u32>(in.uv.y));
}

// Masked PBR terrain: its holes are no targets.
@fragment
fn fs_terrain_pick_mask(in: TerrainPbrOut) -> @location(0) vec4<u32> {
    if ((records[in.record].flags.x & FLAG_RENDER_ONLY_TERRAIN) != 0u) { discard; }
    terrain_depth_mask(in);
    return vec4<u32>(in.record + 1u, bitcast<u32>(in.clip.z), bitcast<u32>(in.uv.x), bitcast<u32>(in.uv.y));
}

// ----------------------------------------------------------------- water

// Enabled only by the matching hardware/sample1 water pipeline. Portable,
// classic and multisampled rendering retain the established derivative guard.
override MATCHED_WATER_INTERFACE: bool = false;

struct WaterOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    // All vertices share one draw-plane height. Preserve its exact identity
    // for conservative FFT influence selection; perspective interpolation can round.
    @location(1) @interpolate(flat) level: f32,
    @location(2) ocean_source_xy: vec3<f32>,
};

// The FFT planner supplies complete 8 m tiles around the eye. Their edge
// vertices already coincide with the ordinary tessellation. At the edge of
// residency the whole tile collapses to its ordinary triangles, diagonals
// included. Interpolate source XY before sampling the wave at that point.
fn ocean_refined_vertex(local:vec2<f32>,parent:vec2<f32>,tile:vec3<f32>,eye:vec3<f32>)->vec2<f32> {
    let d=abs(tile+vec3<f32>(4.0,4.0,0.0)-eye);
    let detail=1.0-smoothstep(4.0,12.0,max(d.x,max(d.y,d.z)));
    return mix(parent,local,detail);
}

fn water_vertex(in: VsIn) -> WaterOut {
    let rec = records[in.instance];
    let emergency_flat = (rec.flags.w & 262144u)!=0u;
    var wp = rec.model * vec4<f32>(in.pos, 1.0);
    var source_xy = (rec.model * vec4<f32>(in.pos,1.0)).xy;
    if(water_fx_on(2048u) && (rec.flags.w & 524288u)!=0u){
        // Only an interior refined FFT tile carries this tag. Its model is
        // translation-only and there is no exterior seam to remap.
        let tile=rec.model[3].xyz;
        source_xy=tile.xy+ocean_refined_vertex(in.pos.xy,in.uv,tile,frame.camera_pos.xyz);
        wp=vec4<f32>(source_xy,wp.zw);
    } else if(!emergency_flat && water_fx_on(2048u) && rec.flags.w!=0u){
        if((rec.flags.w & 131072u)!=0u){
            source_xy=reusable_outer_source(in.pos.xy,rec.mat_uv,rec.legacy.x);
        } else if((rec.flags.w & 65536u)!=0u){
            source_xy=reusable_near_source(source_xy,in.uv,rec.flags.w & 15u,rec.mat_uv,rec.legacy.x);
        } else {
            source_xy=ocean_seam_source(source_xy,in.uv,rec.flags.w & 15u);
        }
        wp=vec4<f32>(source_xy,wp.zw);
    }
    var wave = vec3<f32>(0.0);
    if(!water_fx_on(2048u) && (water_fx_on(1u) || water_fx_on(16u))){wave=water_fx_wave(wp.xy,wp.z);}
    // Huge void tiles cannot resolve waves. Fade their geometry to avoid aliasing.
    let tile = max(length(rec.model[0].xyz),length(rec.model[1].xyz));
    let geometry = 1.0-smoothstep(70.0,140.0,tile);
    let near = select(1.0-smoothstep(80.0,160.0,distance(wp.xyz,frame.camera_pos.xyz)),1.0,water_fx_on(2048u));
    if(emergency_flat){
        // Diagnostic current-source coverage only: no FFT OR traditional geometry waves.
    } else if(water_fx_on(2048u)){
        let native_level=wp.z;
        wp = vec4<f32>(wp.xyz+ocean_visible_displacement(wp.xy,native_level),1.0);
        wp.z+=vessel_wave(wp.xy,native_level).z;
    } else {
        wp = vec4<f32>(wp.xyz+wave*geometry*near,1.0);
    }
    var out: WaterOut;
    out.clip = frame.view_proj * wp;
    out.world_pos = wp.xyz;
    out.level = (rec.model * vec4<f32>(in.pos,1.0)).z;
    out.ocean_source_xy=vec3<f32>(source_xy,geometry);
    return out;
}

@vertex
fn vs_water(in:VsIn)->WaterOut { return water_vertex(in); }

@vertex
fn vs_water_unclipped(in:VsIn)->WaterOut {
    var out=water_vertex(in);
    // Preserve XY/W and perspective interpolation of the actual surface.
    // Only raster depth changes; the fragment restores its physical depth.
    out.clip.z=out.clip.w*0.5;
    return out;
}

fn analytic_wave(p: vec2<f32>, t: f32) -> vec3<f32> {
    var g = vec2<f32>(0.0);
    let dirs = array<vec2<f32>, 4>(
        vec2<f32>(0.8, 0.6), vec2<f32>(-0.6, 0.8), vec2<f32>(0.3, -0.95), vec2<f32>(-0.9, -0.35));
    let freqs = array<f32, 4>(0.35, 0.6, 1.3, 2.1);
    let amps = array<f32, 4>(0.12, 0.07, 0.035, 0.02);
    let speeds = array<f32, 4>(0.9, 1.3, 1.9, 2.6);
    for (var i = 0; i < 4; i++) {
        let ph = dot(dirs[i], p) * freqs[i] + t * speeds[i];
        g += dirs[i] * cos(ph) * freqs[i] * amps[i];
    }
    return normalize(vec3<f32>(-g.x, -g.y, 1.0));
}

// Atmospheric perspective over the FFT ocean. Each channel approaches one
// EEP air-light radiance along a sightline as its transmittance falls.
// Blending two different fog sources as a function of extinction created a
// dark band at intermediate densities. The world-space transmission is
// already computed for the surface lighting and is independent of camera roll/pitch.
fn ocean_air_haze(surface: vec3<f32>, view_dir: vec3<f32>, transmission: vec3<f32>) -> vec3<f32> {
    if (all(transmission == vec3<f32>(1.0))) { return surface; }
    return mix(sky_color(view_dir), surface, transmission);
}

// Reuse opaque depth/color: no second scene render or GPU/CPU synchronization.
fn water_source_fog(source:vec3<f32>)->WaterFog {
    if(!water_fx_on(256u) && !camera_underwater()){return WaterFog(vec3<f32>(0.0),vec3<f32>(1.0));}
    return water_fog_view(source-frame.camera_pos.xyz,frame.water_normal.w);
}

// Rays cover the same 200 m at every quality, with finer steps at high quality.
// Missing/offscreen geometry falls back to the environment, as with water SSR.
fn water_scene_ray(origin:vec3<f32>,direction:vec3<f32>,level:f32,above:bool)->vec4<f32> {
    let steps=12u+water_fx.counts.w*6u;
    let growth=pow(2000.0,1.0/f32(steps));
    var t=0.1*growth;var previous=0.0;
    for(var i=0u;i<steps;i++) {
        let p=origin+direction*t;
        let clip=frame.view_proj*vec4<f32>(p,1.0);
        if(clip.w<=0.01){break;}
        let ndc=clip.xyz/clip.w;
        let uv=vec2<f32>(ndc.x*0.5+0.5,0.5-ndc.y*0.5);
        if(any(uv<vec2<f32>(0.001)) || any(uv>vec2<f32>(0.999))){break;}
        let depth=scene_depth_at(uv);
        if(depth>0.0 && depth>ndc.z) {
            let hit=world_from_depth(uv,depth);
            let gap=distance(hit,frame.camera_pos.xyz)-distance(p,frame.camera_pos.xyz);
            if(abs(gap)<max(t-previous,0.15)*1.5) {
                var lo=previous;var hi=t;var hit_uv=uv;
                for(var k=0u;k<4u;k++) {
                    let mid=(lo+hi)*0.5;
                    let c=frame.view_proj*vec4<f32>(origin+direction*mid,1.0);
                    let q=c.xyz/c.w;
                    let u=vec2<f32>(q.x*0.5+0.5,0.5-q.y*0.5);
                    if(scene_depth_at(u)>q.z){hi=mid;hit_uv=u;}else{lo=mid;}
                }
                let source=world_from_depth(hit_uv,scene_depth_at(hit_uv));
                if(select(source.z>level+0.04,source.z<level-0.04,above)){return vec4<f32>(0.0);}
                // Terrain has a continuous bathymetric fallback below. Sparse
                // screen-space hits must not paint alternating bright/dark bands.
                if(!above && source.z<water_fx_bed(source.xy).x+0.35){return vec4<f32>(0.0);}
                let source_fog=water_source_fog(source);
                let sampled=textureSampleLevel(scene_tex,lin_clamp,hit_uv,0.0).rgb;
                // The source was already fogged in the opaque pass. Recover its
                // incident radiance before applying the actual surface path once.
                var color=max(sampled-source_fog.color,vec3<f32>(0.0))/max(source_fog.transmission,vec3<f32>(0.05));
                if(!above) {
                    let reflected_fog=water_fog_segment(source-origin,frame.water_normal.w,max(level-origin.z,0.0),max(level-source.z,0.0));
                    color=color*reflected_fog.transmission+reflected_fog.color;
                }
                let edge=min(min(hit_uv.x,1.0-hit_uv.x),min(hit_uv.y,1.0-hit_uv.y));
                let confidence=smoothstep(0.0,0.035,edge)*smoothstep(0.03,0.12,max(max(source_fog.transmission.r,source_fog.transmission.g),source_fog.transmission.b));
                return vec4<f32>(color,confidence);
            }
        }
        previous=t;t*=growth;
    }
    return vec4<f32>(0.0);
}

fn water_bottom_reflection(surface:vec3<f32>,direction:vec3<f32>,level:f32)->vec3<f32> {
    // Approximate the rough, multiple-bounce floor lobe continuously when a
    // micro-normal sends the single reflected ray back toward the underside.
    let floor_ray=normalize(vec3<f32>(direction.xy,-sqrt(direction.z*direction.z+0.0144)));
    var t=clamp((water_fx_bed(surface.xy).x-surface.z)/floor_ray.z,0.05,200.0);
    for(var i=0u;i<2u;i++) {
        let p=surface+floor_ray*t;
        t=clamp((water_fx_bed(p.xy).x-surface.z)/floor_ray.z,0.05,200.0);
    }
    let bottom=surface+floor_ray*t;
    let c=frame.view_proj*vec4<f32>(bottom,1.0);
    if(c.w<=0.01){return frame.water_fog.rgb;}
    // Outside the image, extend blurred bottom radiance rather than inventing
    // sharp offscreen geometry or falling through to black gaps between SSR hits.
    let uv=clamp(vec2<f32>(c.x/c.w*0.5+0.5,0.5-c.y/c.w*0.5),vec2<f32>(0.015),vec2<f32>(0.985));
    let depth=scene_depth_at(uv);
    if(depth<=0.0){return frame.water_fog.rgb;}
    let source=world_from_depth(uv,depth);
    if(source.z>level-0.03){return frame.water_fog.rgb;}
    let sampled=(textureSampleLevel(scene_tex,lin_clamp,uv,0.0).rgb
        +textureSampleLevel(scene_tex,lin_clamp,uv+vec2<f32>(0.006,0.0),0.0).rgb
        +textureSampleLevel(scene_tex,lin_clamp,uv-vec2<f32>(0.006,0.0),0.0).rgb
        +textureSampleLevel(scene_tex,lin_clamp,uv+vec2<f32>(0.0,0.006),0.0).rgb
        +textureSampleLevel(scene_tex,lin_clamp,uv-vec2<f32>(0.0,0.006),0.0).rgb)*0.2;
    let source_fog=water_source_fog(source);
    let incoming=max(sampled-source_fog.color,vec3<f32>(0.0))/max(source_fog.transmission,vec3<f32>(0.05));
    let fog=water_fog_segment(floor_ray*t,frame.water_normal.w,0.0,max(level-bottom.z,0.0));
    return incoming*fog.transmission+fog.color;
}

// Exterior geometry has its own wider view: refracted rays commonly reach
// objects outside the main image. Two depth-guided steps correct near parallax.
fn water_exterior(surface:vec3<f32>,direction:vec3<f32>)->vec4<f32> {
    var point=surface+direction*200.0;
    var uv=vec2<f32>(0.5);
    for(var i=0u;i<3u;i++) {
        let clip=frame.water_air_vp*vec4<f32>(point,1.0);
        if(clip.w<=0.0001){return vec4<f32>(0.0);}
        uv=clip.xy/clip.w*vec2<f32>(0.5,-0.5)+0.5;
        if(any(uv<vec2<f32>(0.001)) || any(uv>vec2<f32>(0.999))){return vec4<f32>(0.0);}
        let size=vec2<i32>(textureDimensions(water_air_depth));
        let depth=textureLoad(water_air_depth,vec2<i32>(uv*vec2<f32>(size)),0);
        if(depth<=0.0){break;}
        let world=frame.water_air_inv_vp*vec4<f32>(uv*vec2<f32>(2.0,-2.0)+vec2<f32>(-1.0,1.0),depth,1.0);
        let source=world.xyz/world.w;
        let along=dot(source-surface,direction);
        if(along<=0.0){return vec4<f32>(0.0);}
        point=surface+direction*along;
    }
    let edge=min(min(uv.x,1.0-uv.x),min(uv.y,1.0-uv.y));
    return vec4<f32>(textureSampleLevel(water_air_color,lin_clamp,uv,0.0).rgb,smoothstep(0.0,0.025,edge));
}

// Air entrained below a breaker scatters incident light back through water.
// Tint it with the region water and light it from the local sky and sun.
fn ocean_plume_light(shadow:f32)->vec3<f32>{
    let fog_color=max(frame.water_fog.rgb,vec3<f32>(0.0));
    let peak=max(0.1,max(fog_color.r,max(fog_color.g,fog_color.b)));
    let tint=mix(vec3<f32>(0.74,0.92,0.94),fog_color/peak,0.32);
    return tint*(frame.sky_horizon.rgb*0.52+frame.sun_color.rgb*max(frame.sun_dir.z,0.0)*shadow*0.24);
}

fn ocean_film_light(normal:vec3<f32>,relief:f32,view:vec3<f32>,shadow:f32)->vec3<f32>{
    let light=frame.sun_dir.xyz;
    // The finite difference of the authored film adds relief along the
    // incident light. A broad lobe replaces the narrow clear-water highlight.
    let diffuse=clamp(dot(normal,light)+relief,0.0,1.0);
    let halfway=view+light;
    let nh=clamp(dot(normal,halfway)*inverseSqrt(max(dot(halfway,halfway),0.0001)),0.0,1.0);
    let sheen=pow(nh,12.0)*0.14*max(light.z,0.0);
    if(is_classic_sky()){
        let lit=(frame.sky_horizon.rgb*0.42+frame.sun_color.rgb*(0.65*diffuse+sheen)*shadow)*0.90;
        let peak=max(lit.r,max(lit.g,lit.b));
        return lit/max(1.0,peak/1.15);
    }
    return (frame.sky_horizon.rgb*0.40+frame.sun_color.rgb*(diffuse/PI+sheen)*shadow)*0.90;
}

// Fresh vessel foam scatters light from the sky dome as well as from the
// shadowed directional source. The wet bubble caps have a broad, weak sheen.
fn vessel_film_light(normal:vec3<f32>,relief:f32,view:vec3<f32>,shadow:f32)->vec3<f32>{
    let light=frame.sun_dir.xyz;
    let dome=mix(frame.sky_horizon.rgb,frame.sky_zenith.rgb,0.68*clamp(normal.z,0.0,1.0));
    let incidence=clamp(dot(normal,light)+relief,0.0,1.0);
    let halfway=view+light;
    let nh=clamp(dot(normal,halfway)*inverseSqrt(max(dot(halfway,halfway),0.0001)),0.0,1.0);
    let sheen=0.035*pow(nh,10.0)*max(light.z,0.0);
    let direct=incidence*select(1.0/PI,0.65,is_classic_sky())+sheen;
    let lit=0.75*(dome+frame.sun_color.rgb*(direct*shadow));
    if(is_classic_sky()){return lit/max(1.0,max(lit.r,max(lit.g,lit.b))/1.15);}
    return lit;
}

fn water_dielectric(cos_i:f32)->f32 {
    let eta=1.333;
    let sin_t2=eta*eta*(1.0-cos_i*cos_i);
    if(sin_t2>=1.0){return 1.0;}
    let cos_t=sqrt(max(1.0-sin_t2,0.0));
    let rs=(eta*cos_i-cos_t)/max(eta*cos_i+cos_t,0.001);
    let rp=(cos_i-eta*cos_t)/max(cos_i+eta*cos_t,0.001);
    return (rs*rs+rp*rp)*0.5;
}

fn water_underside(surface:vec3<f32>,level:f32,incident:vec3<f32>,normal:vec3<f32>,breaker:vec3<f32>,cloud:f32)->vec3<f32> {
    let fog=water_fog_segment(surface-frame.camera_pos.xyz,frame.water_normal.w,max(camera_water_level()-frame.camera_pos.z,0.0),0.0);
    // From below, both film and entrained air lie between the eye and the
    // sky window. Composite at the interface, then apply the eye-to-water fog.
    let obscured=1.0-(1.0-0.70*breaker.x)*(1.0-breaker.y);
    let whitewater=ocean_plume_light(0.65*cloud);
    var reflected=frame.water_fog.rgb;
    var reflectance=0.0;
    var sky_ray_dir=incident;
    var air_hit=vec4<f32>(0.0);
    if(!water_fx_on(512u)) {
        // The disabled/master-off path keeps inexpensive baseline transparency.
        let clip=frame.view_proj*vec4<f32>(surface,1.0);
        let ndc=clip.xy/clip.w;
        let uv=vec2<f32>(ndc.x*0.5+0.5,0.5-ndc.y*0.5);
        var distorted=clamp(uv+normal.xy*0.008,vec2<f32>(0.001),vec2<f32>(0.999));
        var depth=scene_depth_at(distorted);
        if(depth>0.0 && world_from_depth(distorted,depth).z<level-0.04){distorted=uv;depth=scene_depth_at(uv);}
        if(depth>0.0) {
            let source=world_from_depth(distorted,depth);
            let source_fog=water_source_fog(source);
            let sampled=textureSampleLevel(scene_tex,lin_clamp,distorted,0.0).rgb;
            air_hit=vec4<f32>(max(sampled-source_fog.color,vec3<f32>(0.0))/max(source_fog.transmission,vec3<f32>(0.05)),1.0);
        }
    } else {
        reflectance=water_dielectric(clamp(dot(-normal,-incident),0.0,1.0));
        if(reflectance<1.0) {
            sky_ray_dir=refract(incident,-normal,1.333);
            if(frame.water_air.x>0.5){air_hit=water_exterior(surface,sky_ray_dir);}
            else {air_hit=water_scene_ray(surface+sky_ray_dir*0.025,sky_ray_dir,level,true);}
        }
        if(reflectance>0.04) {
            let direction=reflect(incident,normal);
            reflected=water_bottom_reflection(surface,direction,level);
            let hit=water_scene_ray(surface+direction*0.025,direction,level,false);
            reflected=mix(reflected,hit.rgb,hit.a);
        }
    }
    // Both optical paths see the same sky through the interface. Evaluate the
    // cloud layer once, only for the portion outside the above-water capture.
    var transmitted=air_hit.rgb;
    if(reflectance<1.0 && air_hit.a<1.0) { transmitted=mix(sky_full(sky_ray_dir),air_hit.rgb,air_hit.a); }
    return mix(mix(transmitted,reflected,reflectance),whitewater,obscured)*fog.transmission+fog.color;
}

// A unit vector, or straight up when `v` has no length: a normal scale of
// 0 (a valid EEP value) leaves the waves flat, and normalize(0) gives NaN,
// which turned the whole surface white or black.
fn water_unit(v: vec3<f32>) -> vec3<f32> {
    let l = length(v);
    if (!(l > 1e-6)) { return vec3<f32>(0.0, 0.0, 1.0); }
    return v / l;
}

// Reproject a short reflected ray into the planar capture to resolve nearby
// opaque geometry. A miss leaves the original filtered reflection intact.
fn ocean_planar_project(clip: vec4<f32>) -> vec3<f32> {
    if (!(clip.w > 0.001)) {
        return vec3<f32>(0.0, 0.0, -1.0);
    }
    return vec3<f32>(clip.xy / clip.w * vec2<f32>(0.5, -0.5) + 0.5, clip.z / clip.w);
}

fn ocean_planar_inside(point: vec3<f32>) -> bool {
    return all(point >= vec3<f32>(0.0)) && all(point <= vec3<f32>(1.0));
}

fn ocean_planar_unproject(inverse_vp: mat4x4<f32>, uv: vec2<f32>, depth: f32) -> vec3<f32> {
    let ndc = uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    let point = inverse_vp * vec4<f32>(ndc, depth, 1.0);
    return point.xyz / max(point.w, 1e-8);
}

fn ocean_planar_depth_at(depth: texture_depth_2d, uv: vec2<f32>) -> f32 {
    let size = vec2<i32>(textureDimensions(depth));
    let pixel = clamp(vec2<i32>(uv * vec2<f32>(size)), vec2<i32>(0), size - 1);
    return textureLoad(depth, pixel, 0);
}

// A depth discontinuity is evidence of a blocker only if the light ray from
// this water point reaches the measured surface. Solve for travel at a real
// depth, then verify that surface at the reprojected intersection. This works
// for either camera and rejects reeds between the camera and the receiver.
fn ocean_light_blocker(depth: texture_depth_2d, linear: sampler, start: vec4<f32>,
                       delta: vec4<f32>, seed: f32) -> f32 {
    let sample_clip = start + seed * delta;
    let sample_point = ocean_planar_project(sample_clip);
    if (!ocean_planar_inside(sample_point)) { return 0.0; }
    let seeds = textureGather(depth, linear, sample_point.xy);
    if (all(seeds == vec4<f32>(0.0))) { return 0.0; }
    let rate = delta.z - seeds * delta.w;
    let t = (seeds * start.w - start.z) / select(vec4<f32>(1.0), rate, abs(rate) > vec4<f32>(1e-11));
    let valid = (seeds > vec4<f32>(0.0)) & (abs(rate) > vec4<f32>(1e-11)) & (t > vec4<f32>(0.03));
    if (!any(valid)) { return 0.0; }
    let candidates = select(vec4<f32>(1e20), t, valid);
    let travel = min(min(candidates.x, candidates.y), min(candidates.z, candidates.w));
    let hit_clip = start + travel * delta;
    let hit = ocean_planar_project(hit_clip);
    if (!ocean_planar_inside(hit)) { return 0.0; }
    let depths = textureGather(depth, linear, hit.xy).wzxy;
    let same_face = select(vec4<f32>(0.0), vec4<f32>(1.0),
                           (depths > vec4<f32>(0.0)) & (abs(depths - hit.z) <= vec4<f32>(max(1e-9, 0.001 * hit.z))));
    let frac = fract(hit.xy * vec2<f32>(textureDimensions(depth)) - 0.5);
    let coverage = mix(mix(same_face.x, same_face.y, frac.x), mix(same_face.z, same_face.w, frac.x), frac.y);
    if (coverage > 0.0) { return coverage; }

    // A sloping roof has different measured depths at the seed and candidate.
    // Fit their projected plane along this ray and verify the actual face;
    // disjoint silhouettes or an empty texel do not support an intersection.
    let second = ocean_planar_depth_at(depth, hit.xy);
    if (second <= 0.0) { return 0.0; }
    let stored = hit_clip.z / hit_clip.w;
    let residual0 = stored * sample_clip.w - sample_clip.z;
    let residual1 = second * hit_clip.w - hit_clip.z;
    if (abs(residual1 - residual0) < 1e-8) { return 0.0; }
    let crossing = seed - (travel - seed) * residual0 / (residual1 - residual0);
    if (crossing <= 0.03) { return 0.0; }
    let point = ocean_planar_project(start + crossing * delta);
    if (!ocean_planar_inside(point)) { return 0.0; }
    let plane_hit = ocean_planar_surface_hit(depth, start, delta, point.xy, ocean_planar_depth_at(depth, point.xy));
    return select(0.0, 1.0, plane_hit.w > 0.0);
}

// Open sky takes four depth gathers. A confirmed opaque hit terminates early.
// A shadow map supplies visibility beyond the capture and between samples.
fn ocean_light_visibility(depth: texture_depth_2d, linear: sampler, vp: mat4x4<f32>,
                          origin: vec3<f32>, direction: vec3<f32>) -> f32 {
    let start = vp * vec4<f32>(origin, 1.0);
    let delta = vp * vec4<f32>(direction, 0.0);
    let span = max(32.0, abs(start.w));
    let taps = array<f32, 4>(0.25, 8.0, span, max(4096.0, 16.0 * span));
    var blocked = 0.0;
    for (var i = 0u; i < 4u; i++) {
        blocked = max(blocked, ocean_light_blocker(depth, linear, start, delta, taps[i]));
        if (blocked >= 1.0) { break; }
    }
    return 1.0 - blocked;
}

// Weight the four real surfaces at the footprint. Interpolating the depths
// themselves would invent a surface across a silhouette. The two candidate
// footprints limit the search to water with a plausible nearby reflector.
fn ocean_planar_candidate(depth: texture_depth_2d, linear: sampler, inverse_vp: mat4x4<f32>,
                          uv: vec2<f32>, origin: vec3<f32>) -> f32 {
    if (any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0))) {
        return 0.0;
    }
    // Swizzle gather order to row-major: top left, top right, bottom left, bottom right.
    let depths = textureGather(depth, linear, uv).wzxy;
    if (all(depths == vec4<f32>(0.0))) {
        return 0.0;
    }
    let size = vec2<i32>(textureDimensions(depth));
    let texel = uv * vec2<f32>(size) - 0.5;
    let base = vec2<i32>(floor(texel));
    let fraction = fract(texel);
    var coverage = 0.0;
    for (var y = 0; y < 2; y++) {
        for (var x = 0; x < 2; x++) {
            let pixel = base + vec2<i32>(x, y);
            let stored = depths[2 * y + x];
            if (stored <= 0.0 || any(pixel < vec2<i32>(0)) || any(pixel >= size)) {
                continue;
            }
            let center = (vec2<f32>(pixel) + 0.5) / vec2<f32>(size);
            let hit = ocean_planar_unproject(inverse_vp, center, stored);
            let weights = select(1.0 - fraction, fraction, vec2<bool>(x == 1, y == 1));
            coverage += weights.x * weights.y * (1.0 - smoothstep(24.0, 32.0, distance(hit, origin)));
        }
    }
    return coverage;
}

// At grazing incidence the constant depth of one texel can move a crossing
// to the texel edge. A triangle's projected depth is affine in screen XY.
// Fit that plane only if both sides of both axes support the same gradient.
// This runs only on ambiguous crossings, after point depth fails its residual.
fn ocean_planar_surface_hit(depth: texture_depth_2d, start: vec4<f32>, delta: vec4<f32>,
                            uv: vec2<f32>, center_depth: f32) -> vec4<f32> {
    let size = vec2<i32>(textureDimensions(depth));
    let pixel = vec2<i32>(uv * vec2<f32>(size));
    if (any(pixel <= vec2<i32>(0)) || any(pixel >= size - 1) || center_depth <= 0.0) {
        return vec4<f32>(0.0);
    }
    let x = vec2<i32>(1, 0);
    let y = vec2<i32>(0, 1);
    let negative = vec2<f32>(textureLoad(depth, pixel - x, 0), textureLoad(depth, pixel - y, 0));
    let positive = vec2<f32>(textureLoad(depth, pixel + x, 0), textureLoad(depth, pixel + y, 0));
    let left_slope = center_depth - negative;
    let right_slope = positive - center_depth;
    let epsilon = max(1e-10, center_depth * 8e-6);
    let max_error = epsilon + 0.02 * max(abs(left_slope), abs(right_slope));
    if (any(min(negative, positive) <= vec2<f32>(0.0)) || any(abs(left_slope - right_slope) > max_error)) {
        return vec4<f32>(0.0);
    }

    let slope = 0.5 * (positive - negative);
    let slope_uv = slope * vec2<f32>(size);
    let center = (vec2<f32>(pixel) + 0.5) / vec2<f32>(size);
    let intercept = center_depth + dot(slope_uv, 0.5 - center);
    // depth = clip.z / clip.w. Multiplying the affine raster equation by w
    // gives a plane in homogeneous coordinates; its front has positive sign.
    let plane = vec4<f32>(-0.5 * slope_uv.x, 0.5 * slope_uv.y, 1.0, -intercept);
    let rate = dot(plane, delta);
    if (rate >= -1e-10) {
        return vec4<f32>(0.0);
    }
    let travel = -dot(plane, start) / rate;
    if (travel < 0.03 || travel >= 32.0) {
        return vec4<f32>(0.0);
    }

    let projected = ocean_planar_project(start + delta * travel);
    let offset = (projected.xy - center) * vec2<f32>(size);
    if (!ocean_planar_inside(projected) || any(abs(offset) > vec2<f32>(1.5))) {
        return vec4<f32>(0.0);
    }
    // The intersection can move into an adjacent or diagonal texel. Verify
    // that this texel's measured center also belongs to the fitted surface.
    let hit_texel = clamp(vec2<i32>(projected.xy * vec2<f32>(size)), vec2<i32>(0), size - 1);
    let stored = textureLoad(depth, hit_texel, 0);
    let expected = center_depth + dot(slope, vec2<f32>(hit_texel - pixel));
    if (stored <= 0.0 || abs(stored - expected) > epsilon + 0.02 * abs(expected - center_depth)) {
        return vec4<f32>(0.0);
    }
    let target_center = (vec2<f32>(hit_texel) + 0.5) / vec2<f32>(size);
    let surface_depth = stored + dot(slope_uv, projected.xy - target_center);
    return vec4<f32>(projected.xy, surface_depth, travel);
}

// Return the hit UV, its confidence, and the finite-distance angular footprint scale.
fn ocean_planar_local_hit(depth: texture_depth_2d, linear: sampler, vp: mat4x4<f32>, inverse_vp: mat4x4<f32>,
                          origin: vec3<f32>, direction: vec3<f32>, bent_uv: vec2<f32>) -> vec4<f32> {
    let size = vec2<f32>(textureDimensions(depth));
    let start = vp * vec4<f32>(origin, 1.0);
    let delta = vp * vec4<f32>(direction, 0.0);
    let flat = ocean_planar_project(start);
    if (any(size <= vec2<f32>(1.0)) || !ocean_planar_inside(flat)) {
        return vec4<f32>(0.0);
    }
    var admission = ocean_planar_candidate(depth, linear, inverse_vp, flat.xy, origin);
    if (admission < 1.0 && any(bent_uv != flat.xy)) {
        admission = max(admission, ocean_planar_candidate(depth, linear, inverse_vp, bent_uv, origin));
    }
    if (admission <= 0.0) {
        return vec4<f32>(0.0);
    }

    var previous = 0.03;
    let first = ocean_planar_project(start + delta * previous);
    if (!ocean_planar_inside(first)) {
        return vec4<f32>(0.0);
    }
    var was_in_front = ocean_planar_depth_at(depth, first.xy) <= first.z;
    // Quadratic spacing devotes most samples to nearby rock faces and hulls.
    for (var step = 1u; step <= 14u; step++) {
        let fraction = f32(step) / 14.0;
        let travel = 0.03 + 31.97 * fraction * fraction;
        let projected = ocean_planar_project(start + delta * travel);
        if (!ocean_planar_inside(projected)) {
            break;
        }
        let crossed = ocean_planar_depth_at(depth, projected.xy) > projected.z;
        if (crossed && was_in_front) {
            var near_t = previous;
            var far_t = travel;
            for (var refine = 0u; refine < 6u; refine++) {
                let mid = 0.5 * (near_t + far_t);
                let point = ocean_planar_project(start + delta * mid);
                if (ocean_planar_depth_at(depth, point.xy) > point.z) {
                    far_t = mid;
                } else {
                    near_t = mid;
                }
            }
            var point = ocean_planar_project(start + delta * far_t);
            let far_depth = ocean_planar_depth_at(depth, point.xy);
            // Intersect the last texel's projected depth within the bracket.
            // A fixed step alone can miss a real surface at high resolution.
            let denominator = far_depth * delta.w - delta.z;
            if (abs(denominator) > 1e-10) {
                far_t = clamp((start.z - far_depth * start.w) / denominator, near_t, far_t);
                point = ocean_planar_project(start + delta * far_t);
            }
            let hit_depth = ocean_planar_depth_at(depth, point.xy);
            if (hit_depth > 0.0) {
                var hit = ocean_planar_unproject(inverse_vp, point.xy, hit_depth);
                let pixel_x = ocean_planar_unproject(inverse_vp, point.xy + vec2<f32>(1.0 / size.x, 0.0), hit_depth);
                let pixel_y = ocean_planar_unproject(inverse_vp, point.xy + vec2<f32>(0.0, 1.0 / size.y), hit_depth);
                // An abrupt jump at a silhouette is not a ray/face intersection.
                // Accept a residual of up to two capture pixels, bounded in metres.
                let tolerance = clamp(2.0 * max(distance(hit, pixel_x), distance(hit, pixel_y)), 0.015, 0.18);
                var residual = distance(hit, origin + direction * far_t);
                if (residual > 0.5 * tolerance) {
                    let refined = ocean_planar_surface_hit(depth, start, delta, point.xy, hit_depth);
                    if (refined.w > 0.0) {
                        point = refined.xyz;
                        far_t = refined.w;
                        hit = ocean_planar_unproject(inverse_vp, point.xy, point.z);
                        residual = distance(hit, origin + direction * far_t);
                    }
                }
                let edge = min(point.xy, 1.0 - point.xy) * size;
                let confidence = admission * (1.0 - smoothstep(24.0, 32.0, far_t))
                    * (1.0 - smoothstep(0.5 * tolerance, tolerance, residual))
                    * smoothstep(0.0, 2.0, min(edge.x, edge.y));
                if (confidence > 0.0) {
                    // The cone starts at the reflecting wave, so a nearby wall
                    // spreads across fewer capture pixels than distant sky.
                    let cone_scale = clamp(abs(far_t * delta.w) / (start.w + far_t * delta.w), 0.0, 1.0);
                    return vec4<f32>(point.xy, confidence, cone_scale);
                }
            }
        }
        previous = travel;
        was_in_front = !crossed;
    }
    return vec4<f32>(0.0);
}

fn ocean_planar_resolve(surface: vec3<f32>, level: f32, ray: vec3<f32>, bent_uv: vec2<f32>) -> vec4<f32> {
    // The capture belongs to one nominal plane. A neighbouring region may
    // have chosen a different water level.
    if (abs(level - frame.params.y) > 0.001) {
        return vec4<f32>(0.0);
    }
    return ocean_planar_local_hit(water_refl_depth, lin_clamp, frame.water_refl_vp, frame.water_refl_inv_vp, surface, ray, bent_uv);
}

// pbrPunctual (deferredUtil.glsl) for the water: metallic 1, so no diffuse;
// returns clamp(nl x specContrib, 0, 10), before the light, shadow and haze.
fn legacy_water_punctual(n: vec3<f32>, v: vec3<f32>, l: vec3<f32>, roughness: f32, specular: vec3<f32>) -> vec3<f32> {
    let perceptual = max(roughness, 8.0 / 255.0);
    let a = perceptual * perceptual;
    let reflectance90 = clamp(max(max(specular.r, specular.g), specular.b) * 25.0, 0.0, 1.0);
    let h = normalize(l + v);
    let nl = clamp(dot(n, l), 0.001, 1.0);
    let nv = clamp(abs(dot(n, v)), 0.001, 1.0);
    let nh = clamp(dot(n, h), 0.0, 1.0);
    let vh = clamp(dot(v, h), 0.0, 1.0);
    let f = specular + (vec3<f32>(reflectance90) - specular) * pow(1.0 - vh, 5.0);
    let a2 = a * a;
    let g = 2.0 * nl / (nl + sqrt(a2 + (1.0 - a2) * nl * nl)) * (2.0 * nv / (nv + sqrt(a2 + (1.0 - a2) * nv * nv)));
    let dd = (nh * a2 - nh) * nh + 1.0;
    let d = a2 / (PI * dd * dd);
    return clamp(nl * (f * g * d / (4.0 * nl * nv)), vec3<f32>(0.0), vec3<f32>(10.0));
}

// Refraction distance at the sampled screen ray. A dry face may be farther
// from the camera than the original water pixel and still be in front of the
// interface on its own ray. Account for the local wave height at the receiver.
fn ocean_refraction_path(surface:vec3<f32>, source:vec3<f32>, eye:vec3<f32>, interface_key:f32, clip_w:f32)->f32 {
    let delta=source-eye;
    let length_ray=length(delta);
    if(interface_key>0.0 && clip_w>0.001){
        // The interface stores 1/(1+clip.w), independently of reverse-Z.
        return (clip_w-(1.0/interface_key-1.0))*(length_ray/clip_w);
    }
    let descent=-delta.z/max(length_ray,1e-6);
    if(descent>0.02){return (surface.z-source.z)/descent;}
    // Near the horizon, intersecting a horizontal plane is ill-conditioned.
    // Keep the original range guard for rays through steep visible wave faces.
    return length_ray-distance(surface,eye);
}
fn ocean_refraction_receiver_path(uv:vec2<f32>,surface:vec3<f32>,source:vec3<f32>)->f32 {
    // Only the single-sample matched prepass uses the same displaced
    // geometry as this water draw. MSAA, exclusions and missing interfaces
    // use the local receiver height. No geometry is rendered again.
    if(MATCHED_WATER_INTERFACE){
        let size=vec2<i32>(textureDimensions(water_interface));
        let pixel=clamp(vec2<i32>(uv*vec2<f32>(size)),vec2<i32>(0),size-1);
        let interface_key=textureLoad(water_interface,pixel,0);
        if(interface_key>0.0 && textureLoad(water_exclusion_mask,pixel,0).r>=0.5){
            let clip_w=(frame.view_proj*vec4<f32>(source,1.0)).w;
            return ocean_refraction_path(surface,source,frame.camera_pos.xyz,interface_key,clip_w);
        }
    }
    return ocean_refraction_path(surface,source,frame.camera_pos.xyz,0.0,0.0);
}
fn ocean_refraction_warp(path:f32)->f32 {
    let wet=max(path,0.0);
    return min(wet*0.018,0.16)*min(wet,1.0);
}

// Match the color footprint to the point depth used to reconstruct the
// refracted receiver. A hardware bilinear lookup alone includes the dry hull
// or distant bed across a silhouette and applies the centre depth's fog to it.
fn ocean_refraction_color(uv:vec2<f32>,depth:f32)->vec3<f32> {
    let depths=textureGather(depth_tex,lin_clamp,uv).wzxy;
    let tol=max(1e-7,0.025*depth);
    let same=abs(depths-vec4<f32>(depth))<=vec4<f32>(tol);
    if(all(same)){return textureSampleLevel(scene_tex,lin_clamp,uv,0.0).rgb;}
    let size=vec2<i32>(textureDimensions(scene_tex));
    let pixel=uv*vec2<f32>(size)-0.5;
    let cell=vec2<i32>(floor(pixel));
    let f=fract(pixel);
    let w=vec4<f32>((1.0-f.x)*(1.0-f.y),f.x*(1.0-f.y),(1.0-f.x)*f.y,f.x*f.y);
    let valid=select(vec4<f32>(0.0),w,same);
    let hi=size-1;
    let offsets=array<vec2<i32>,4>(vec2<i32>(0,0),vec2<i32>(1,0),vec2<i32>(0,1),vec2<i32>(1,1));
    var sum=vec3<f32>(0.0);
    for(var i=0u;i<4u;i++){
        if(valid[i]>0.0){sum+=textureLoad(scene_tex,clamp(cell+offsets[i],vec2<i32>(0),hi),0).rgb*valid[i];}
    }
    return sum/max(dot(valid,vec4<f32>(1.0)),1e-6);
}

// Vertical metres to the undistorted depth sample, not coarse bathymetry or
// distorted depth across a foreground silhouette. Legacy water is unchanged.
fn water_planar_shore_weight(depth:f32,enhanced:bool)->f32 {
    return select(1.0,smoothstep(0.02,0.60,depth),enhanced);
}
// Limited offline glint experiment, not a complete ocean variance BRDF.
// Cubic-reconstructed short/long micro traces, amplitude1, settled endpoints.
// The correlated full/subset fields are counted once. Isotropic trace omits chop
// coupling and anisotropy; k=.004 is a bounded numerical fit, not energy conservation.
fn ocean_compare_glint_params(mode:f32,source_fp:f32,amplitude:f32,blend:f32,eep_blur:f32)->vec2<f32> {
    if((mode!=3.0 && mode!=5.0) || !(source_fp>=0.0) || !(amplitude>0.0 && amplitude<=2.0)
        || (blend!=0.0 && blend!=1.0) || !(eep_blur>=0.0 && eep_blur<=1.0)){return vec2<f32>(0.0);}
    let a=1.0-smoothstep(0.225,0.45,source_fp);
    let b=a+(1.0-a)*(1.0-smoothstep(0.5,1.0,source_fp));
    let missing=ocean_missing_micro_trace(amplitude, a, b);
    // Continuous identity at zero amplitude/omitted variance, including k=0 control.
    let weight=clamp(missing/(MICRO_SLOPE_TRACE.x+MICRO_SLOPE_TRACE.y),0.0,1.0);
    let r0=clamp(clamp(eep_blur,0.02,1.0)*0.65,0.035,0.25);
    let k=select(0.004,0.0,mode==5.0);
    return vec2<f32>(clamp(sqrt(sqrt(r0*r0*r0*r0+k*missing)),0.035,0.25),weight);
}
// Ensemble estimate for the cubic-reconstructed short and long micro bands
// at unit amplitude. The long wave subset is present in both sampled fields.
const MICRO_SLOPE_TRACE = vec2<f32>(1.1619777086e-5, 2.4108897131e-5);
fn ocean_missing_micro_trace(amplitude: f32, short_weight: f32, long_weight: f32) -> f32 {
    let retained = vec2<f32>(short_weight, long_weight);
    return max(amplitude * amplitude * dot(1.0 - retained * retained, MICRO_SLOPE_TRACE), 0.0);
}
// These diagnostic helpers do not alter beauty-mode arithmetic or geometry.
fn ocean_compare_triangle_normal(dx:vec3<f32>,dy:vec3<f32>)->vec3<f32> {
    let c=cross(dx,dy);
    // Degenerate derivatives must not introduce NaNs, even in an unused mode.
    let q=dot(c,c);
    if(q<=1e-20){return vec3<f32>(0.0,0.0,1.0);}
    return c*inverseSqrt(q)*select(-1.0,1.0,c.z>=0.0);
}
fn ocean_compare_material(color:vec3<f32>,mode:f32,weight:f32,geometry:vec3<f32>,optical:vec3<f32>)->vec3<f32> {
    if((mode!=1.0 && mode!=2.0) || weight<=0.0){return color;}
    let value=select(geometry,optical,mode==2.0);
    return mix(color,vec3<f32>(0.5)+0.5*value,clamp(weight,0.0,1.0));
}
// The lighting trials use the same 128--256 m transfer as the optical
// field. No pixel-footprint or LOD threshold changes a material at an edge.
fn ocean_swell_light_weights(comparison:vec4<f32>, camera_delta:vec2<f32>)->vec3<f32> {
    if(comparison.x!=7.0 || comparison.y!=1.0 || all(comparison.zw==vec2<f32>(0.0))){
        return vec3<f32>(0.0);
    }
    let sky=select(0.0,1.0,comparison.w==1.0 || comparison.w==3.0);
    let contrast=select(0.0,1.0,comparison.w==2.0 || comparison.w==3.0);
    return vec3<f32>(comparison.z,sky,contrast)*smoothstep(128.0,256.0,length(camera_delta));
}

// Apply the same angular response to unresolved slopes as to the centre ray.
const OCEAN_REFLECTION_TILT: f32 = 0.6;
// EEP's blur control selects one intrinsic material for every reflection
// source. This bounded artistic calibration keeps a clear calm-water image
// at the low end and a water-like lobe at the high end. It is not a measured
// sea-state fit: at the default b=0.04, r=0.08 and the slope trace is 4.096e-5.
// Wave energy filtered out below is additional to this material baseline.
fn ocean_material_variance(blur: f32) -> f32 {
    let roughness = 0.04 + 0.20 * sqrt(clamp(blur, 0.0, 1.0));
    let alpha = roughness * roughness;
    return alpha * alpha;
}

// A unit normal's box-filtered mean loses length as unresolved directions
// cancel (Toksvig, "Mipmapping Normal Maps"). The atlas preserves that length
// in its ordinary channel-averaged mips. This conservative estimate uses the
// existing three samples, not another texture or pass. A 1.5% length margin
// rejects 8-bit quantization; admission over 1--4 source texels prevents a
// non-unit authored normal at native resolution from becoming roughness.
// With unknown directional covariance, split the lost energy equally across
// x/y before applying the actual restrained overlay gains. Its upper bound
// is the overlay's own possible slope energy; it cannot add broad swell.
fn ocean_overlay_variance(a: vec3<f32>, b: vec3<f32>, c: vec3<f32>,
                          texels: vec3<f32>, gain: vec2<f32>) -> f32 {
    let lost = clamp(vec3<f32>(0.985 * 0.985) - vec3<f32>(dot(a,a), dot(b,b), dot(c,c)),
                     vec3<f32>(0.0), vec3<f32>(1.0));
    let admission = smoothstep(vec3<f32>(1.0), vec3<f32>(4.0), texels);
    // wavef = .5*a + .2*b + .3*c; independent variances use squared weights.
    return dot(lost * admission, vec3<f32>(0.25, 0.04, 0.09)) * 0.5 * dot(gain,gain);
}

fn ocean_overlay_footprint(dx: vec2<f32>, dy: vec2<f32>, lod_bias: f32) -> f32 {
    // Major singular value of the source-texel Jacobian. The larger screen
    // derivative alone changes with camera roll even for the same footprint.
    let xx=dx.x*dx.x+dy.x*dy.x;
    let yy=dx.y*dx.y+dy.y*dy.y;
    let xy=dx.x*dx.y+dy.x*dy.y;
    let major=sqrt(0.5*(xx+yy+length(vec2<f32>(xx-yy,2.0*xy))));
    return major * exp2(clamp(lod_bias, -4.0, 4.0));
}

fn ocean_reflection_variance(surface_variance: f32, restoration: f32) -> f32 {
    let gain = mix(OCEAN_REFLECTION_TILT, 1.0, restoration);
    return surface_variance * gain * gain;
}
// Restore the filtered ocean's omitted slope to environment reflections. The
// normal-map overlay retains its old contribution. SSR keeps its own ray.
fn ocean_swell_sky_ray(view:vec3<f32>, surface:vec3<f32>, ocean:vec3<f32>, weight:f32)->vec3<f32> {
    let up=vec3<f32>(0.0,0.0,1.0);
    let normal=mix(up,surface,OCEAN_REFLECTION_TILT)+((1.0-OCEAN_REFLECTION_TILT)*weight)*(ocean-up);
    let ray=reflect(view,water_unit(normal));
    return vec3<f32>(ray.xy,abs(ray.z));
}

// Differentiate the perspective projection of the nominal water plane at the
// world-space wave sample. Adjacent meshes can meet while having very
// different triangle normals; their face gradients must not select different
// reflection filters along the shared edge. Close to the waterline the mean
// plane projects nearly edge-on, so retain the real visible facet footprint.
fn ocean_optical_footprint(source:vec3<f32>,clip_w:f32,ray_dx:vec3<f32>,ray_dy:vec3<f32>,mesh:mat2x2<f32>)->mat2x2<f32>{
    let weight=smoothstep(0.15,1.0,abs(source.z));
    if(weight<=0.0 || clip_w<=0.0){return mesh;}
    let slope=source.xy/source.z;
    let dx=clip_w*(ray_dx.xy-slope*ray_dx.z);
    let dy=clip_w*(ray_dy.xy-slope*ray_dy.z);
    return mat2x2<f32>(mix(mesh[0],dx,weight),mix(mesh[1],dy,weight));
}

// Mirror the sky ray through the water plane into the unjittered main
// projection. A pair of directions has no floating-origin translation.
// Subtracting the flat endpoint makes a level surface exactly stationary.
fn ocean_planar_bend(projection:mat4x4<f32>,view:vec3<f32>,sky:vec3<f32>,depth:f32,shore:f32)->vec2<f32>{
    let flat=projection*vec4<f32>(view,0.0);
    let bent=projection*vec4<f32>(sky.xy,-sky.z,0.0);
    if(view.z>=0.0 || flat.w<=0.001 || bent.w<=0.001){return vec2<f32>(0.0);}
    let offset=vec2<f32>(0.5,-0.5)*(bent.xy/bent.w-flat.xy/flat.w);
    let aperture=shore;
    // A single color sample cannot reconstruct parallax at a silhouette.
    // Limit the displacement smoothly, most tightly at the shoreline.
    let bound=mix(0.008,0.070,smoothstep(0.0,5.0,depth));
    return offset*(aperture*bound*inverseSqrt(dot(offset,offset)+bound*bound));
}

// UV Jacobian of a direction through the unjittered reflected camera.
// At grazing incidence, an elevation slope still spreads the reflected ray
// by twice its tilt. An azimuth slope contributes in proportion to N·V.
fn ocean_ray_uv_derivative(projection:mat4x4<f32>, ray:vec4<f32>, tangent:vec3<f32>)->vec2<f32> {
    let d=projection*vec4<f32>(tangent,0.0);
    return vec2<f32>(0.5,-0.5)*(d.xy-ray.xy*(d.w/ray.w))/ray.w;
}

// lin_clamp uses nearest-mip filtering elsewhere. Blend the two chosen
// levels explicitly so a moving camera crosses integer LODs continuously.
fn ocean_planar_mip(capture:texture_2d<f32>,linear:sampler,uv:vec2<f32>,lod:f32)->vec3<f32>{
    let low=floor(lod);
    let a=textureSampleLevel(capture,linear,uv,low).rgb;
    if(lod==low){return a;}
    return mix(a,textureSampleLevel(capture,linear,uv,low+1.0).rgb,lod-low);
}

fn ocean_planar_radiance(capture:texture_2d<f32>,linear:sampler,uv:vec2<f32>,projection:mat4x4<f32>,view:vec3<f32>,variance:f32,aperture:f32)->vec3<f32>{
    let ray=projection*vec4<f32>(view,0.0);
    if(variance<=0.0 || aperture<=0.0 || ray.w<=0.001 || textureNumLevels(capture)<=1u){
        return textureSampleLevel(capture,linear,uv,0.0).rgb;
    }
    var azimuth=vec3<f32>(1.0,0.0,0.0);
    if(dot(view.xy,view.xy)>1e-8){azimuth=normalize(vec3<f32>(-view.y,view.x,0.0));}
    let elevation=cross(azimuth,view);
    let size=vec2<f32>(textureDimensions(capture));
    let sigma=sqrt(2.0*variance)*aperture;
    let a=ocean_ray_uv_derivative(projection,ray,elevation)*size*sigma;
    let b=ocean_ray_uv_derivative(projection,ray,azimuth)*size*(sigma*abs(view.z));
    // Diagonalize the projected covariance: camera roll and perspective
    // can turn the principal axes away from screen rows and columns.
    let xx=a.x*a.x+b.x*b.x;let yy=a.y*a.y+b.y*b.y;let xy=a.x*a.y+b.x*b.y;
    let gap=sqrt(max((xx-yy)*(xx-yy)+4.0*xy*xy,0.0));
    let major=max(0.5*(xx+yy+gap),0.0);
    let minor=max(0.5*(xx+yy-gap),0.0);
    // The capture pixel already integrates 1/12 texel². A box mip of
    // width 2^lod and four evenly spaced taps match the desired variance.
    let max_lod=f32(textureNumLevels(capture)-1u);
    let lod=min(0.5*log2(1.0+12.0*max(minor,major/16.0)),max_lod);
    let residual=max(major-(exp2(2.0*lod)-1.0)/12.0,0.0);
    if(residual<0.01){return ocean_planar_mip(capture,linear,uv,lod);}
    let axis=select(vec2<f32>(xy,0.5*(yy-xx+gap)),vec2<f32>(0.5*(xx-yy+gap),xy),xx>=yy);
    let step=axis*inverseSqrt(max(dot(axis,axis),1e-20))*sqrt(0.8*residual)/size;
    return 0.25*(ocean_planar_mip(capture,linear,uv-1.5*step,lod)+ocean_planar_mip(capture,linear,uv-0.5*step,lod)
                +ocean_planar_mip(capture,linear,uv+0.5*step,lod)+ocean_planar_mip(capture,linear,uv+1.5*step,lod));
}

// The analytic sky has no mip pyramid. Two symmetric reflected directions
// integrate its smooth elevation gradient and fold the lower ray over the
// horizon with the same convention as the resolved surface normal.
fn ocean_sky_cone_ray(ray:vec3<f32>,spread:f32)->vec3<f32>{
    let up=vec3<f32>(0.0,0.0,1.0);
    let shifted=normalize(ray+spread*(up-ray*ray.z));
    return vec3<f32>(shifted.xy,abs(shifted.z));
}

// Projected area favours wave facets tilted toward the eye. For Gaussian
// slopes at grazing, the mean visible cosine is sigma * sqrt(pi/2).
// Match that endpoint and the resolved normal smoothly before Schlick.
fn ocean_filtered_fresnel(cosine:f32,variance:f32,aperture:f32)->f32{
    let c=clamp(cosine,0.0,1.0);
    let central=0.02037+0.97963*pow(1.0-c,5.0);
    if(variance<=0.0 || aperture<=0.0){return central;}
    let projected=0.5*variance*(1.0-c*c);
    let visible=clamp(sqrt(c*c+1.5707963*projected),0.0,1.0);
    return mix(central,0.02037+0.97963*pow(1.0-visible,5.0),aperture);
}

fn ocean_swell_lit_crest(near_height:f32, raster_height:f32, weight:f32)->f32 {
    if(weight<=0.0){return max(near_height,0.0);}
    if(weight>=1.0){return max(raster_height,0.0);}
    return max(mix(near_height,raster_height,weight),0.0);
}

// At grazing incidence a little height contrast helps distant crests stay visible.
// A high camera also sees the horizon at grazing incidence. Fade the height
// cue with altitude in swell-scale metres so it cannot reappear farther out.
// From above the horizontal light direction picks out opposing wave faces.
fn ocean_swell_indirect_scale(ocean:vec4<f32>, view_z:f32, scaled_altitude:f32, light_xy:vec2<f32>, weight:f32)->f32 {
    let height=ocean.w*inverseSqrt(ocean.w*ocean.w+0.08*0.08);
    let exposure=dot(ocean.xy,light_xy);
    let face=exposure*inverseSqrt(exposure*exposure+0.020*0.020);
    let grazing=(1.0-smoothstep(0.05,0.22,view_z))*(1.0-smoothstep(8.0,48.0,scaled_altitude));
    return 1.0+weight*mix(0.105*face,0.16*height,grazing);
}

// Bruneton et al. (2010, section 5.1) transfer unresolved wave slopes to the
// sun BRDF. Here a Gaussian solar image has the same angular integral and
// peak radiance as the uniform disc. Filtering it in the reflected ray's
// tangent plane preserves that integral even as the pixel footprint grows.
fn ocean_sun_response(n: vec3<f32>, v: vec3<f32>, l: vec3<f32>, ray: vec3<f32>,
                      ray_dx: vec3<f32>, ray_dy: vec3<f32>, radius: f32, slope_variance: f32) -> f32 {
    let nv = dot(n, v);
    if (nv <= 0.0 || dot(ray, l) <= 0.0 || radius <= 0.0) { return 0.0; }
    // Reflection maps a small normal tilt to 2x that angle in the plane
    // of incidence and 2*cos(theta) in the transverse direction.
    var lateral = cross(n, v);
    if (dot(lateral, lateral) < 1e-8) {
        let axis = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), abs(ray.x) > 0.8);
        lateral = cross(axis, ray);
    }
    lateral = normalize(lateral);
    let longitudinal = cross(ray, lateral);
    let offset = vec2<f32>(dot(l, lateral), dot(l, longitudinal));
    let dx = vec2<f32>(dot(ray_dx, lateral), dot(ray_dx, longitudinal));
    let dy = vec2<f32>(dot(ray_dy, lateral), dot(ray_dy, longitudinal));
    let sun_variance = max(0.5 * radius * radius, 1e-8);
    let base = vec2<f32>(sun_variance) + 4.0 * slope_variance * vec2<f32>(nv * nv, 1.0);
    // Covariance of a uniform pixel projected through the reflection ray.
    let pixel_variance = (dx * dx + dy * dy) / 12.0;
    let pixel_area = (dx.x * dy.y - dx.y * dy.x) / 12.0;
    let determinant = base.x * base.y + dot(base.yx, pixel_variance) + pixel_area * pixel_area;
    let perp = vec2<f32>(offset.y, -offset.x);
    let projected = vec2<f32>(dot(dx, perp), dot(dy, perp));
    let exponent = dot(perp * perp, base) + dot(projected, projected) / 12.0;
    let coverage = sun_variance * inverseSqrt(determinant) * exp(-0.5 * exponent / determinant);
    let fresnel = 0.02037 + 0.97963 * pow(1.0 - clamp(nv, 0.0, 1.0), 5.0);
    return fresnel * coverage;
}

// Require a visible opaque surface within the foam band of the displaced
// waterline. A flat bottom just beneath the surface has no intersection.
fn ocean_object_contact(delta:vec3<f32>,face_normal:vec3<f32>,candidate:f32)->f32 {
    let horizontal=length(face_normal.xy);
    let tilt=horizontal*inverseSqrt(max(dot(face_normal,face_normal),1e-24));
    let shore_distance=abs(delta.z)*abs(face_normal.z)/max(horizontal,1e-12);
    return clamp(candidate,0.0,1.0)*smoothstep(0.04,0.18,tilt)
        *(1.0-smoothstep(0.05,0.30,shore_distance))
        *(1.0-smoothstep(0.08,0.48,length(delta)))*smoothstep(-0.05,0.0,delta.z);
}
// Jacobian from the FFT material chart to the ripples carried by the hull
// wave. Screen derivatives only recover local stretching; no view-space
// coordinates enter the pattern. Keep the identity at a projected singularity.
fn vessel_ripple_jacobian(mesh_dx:vec2<f32>,mesh_dy:vec2<f32>,shift_dx:vec2<f32>,shift_dy:vec2<f32>)->mat2x2<f32> {
    let identity=mat2x2<f32>(vec2<f32>(1.0,0.0),vec2<f32>(0.0,1.0));
    let det=mesh_dx.x*mesh_dy.y-mesh_dx.y*mesh_dy.x;
    if(det*det<=max(1e-8*dot(mesh_dx,mesh_dx)*dot(mesh_dy,mesh_dy),1e-24)){return identity;}
    let dx=(shift_dx*mesh_dy.y-shift_dy*mesh_dx.y)/det;
    let dy=(shift_dy*mesh_dx.x-shift_dx*mesh_dy.x)/det;
    // A silhouette quad can straddle unrelated facets. Bound only extreme
    // strain so an ill-conditioned footprint cannot fold or amplify the grain.
    let scale=inverseSqrt(max(1.0,(dot(dx,dx)+dot(dy,dy))/0.81));
    return identity+mat2x2<f32>(dx,dy)*scale;
}
fn water_pixel(in: WaterOut) -> vec4<f32> {
    // Actual raster triangle normal, evaluated before divergent discard paths.
    let compare_normal=ocean_compare_triangle_normal(dpdx(in.world_pos),dpdy(in.world_pos));
    if(water_excluded(in.world_pos)){discard;}
    if(water_fx_on(1u) || water_fx_on(16u)) {
        let depth=water_interface_depth(in.world_pos);
        // Single-sample interface coverage must also retain MSAA edge samples.
        let tolerance=0.6*(abs(dpdx(depth))+abs(dpdy(depth)))+0.000001;
        let first=textureLoad(water_interface,vec2<i32>(in.clip.xy),0);
        if(depth+tolerance<first){discard;}
        // The original guard above remains verbatim, including MSAA edges.
        // Tight admission is earned only with a matched vertex/clip prepass.
        if(MATCHED_WATER_INTERFACE && water_fx_on(2048u) && depth+max(depth,first)*0.0000005<first){discard;}
    }
    let uv = screen_uv(in.clip.xy);
    let t = frame.camera_pos.w * 0.5;
    let rel = in.world_pos - frame.camera_pos.xyz;
    let dist = length(rel);
    let view_vec = rel / max(dist, 1e-4);
    let horizon_aperture=smoothstep(0.0,max(1.5*fwidth(view_vec.z),1e-6),-view_vec.z);

    // SL wave layers (big wave + two little waves) from the normal map
    var v = in.world_pos.xy;
    v.x += (cos(v.x * 0.08) + sin(v.y * 0.02)) * 6.0;
    let w1d = frame.water_waves.xy;
    let w2d = frame.water_waves.zw;
    let big = v * 0.04 + w1d * 0.055;
    let little1 = v * vec2<f32>(0.45, 0.9) + w2d * 0.13;
    let little2 = v * vec2<f32>(0.1, 0.2) + w1d * 0.1;
    let slot = frame.tex_slots.w;
    var wave1 = sample_tex(slot, big).xyz * 2.0 - vec3<f32>(1.0);
    var wave2 = sample_tex(slot, little1).xyz * 2.0 - vec3<f32>(1.0);
    var wave3 = sample_tex(slot, little2).xyz * 2.0 - vec3<f32>(1.0);
    if (slot == 0u) {
        wave1 = analytic_wave(in.world_pos.xy, t * 2.0);
        wave2 = wave1;
        wave3 = wave1;
    }
    let wavef = (wave1 + wave2 * 0.4 + wave3 * 0.6) * 0.5;
    var n = wavef * frame.water_normal.xyz;
    n.z *= 2.0;
    let world_dx=dpdx(in.world_pos.xy);
    let world_dy=dpdy(in.world_pos.xy);
    let footprint=max(length(world_dx),length(world_dy));
    let mesh_dx=dpdx(in.ocean_source_xy.xy);let mesh_dy=dpdy(in.ocean_source_xy.xy);
    let ocean_footprint=ocean_film_footprint(mesh_dx,mesh_dy);
    var optics=mat2x2<f32>(mesh_dx,mesh_dy);
    if(water_fx_on(2048u) && water_fx_on(1u)){
        let source=vec3<f32>(in.ocean_source_xy.xy,in.level)-frame.camera_pos.xyz;
        let clip_w=(frame.motion_vp*vec4<f32>(source,0.0)).w;
        let ray_dx=frame.inv_view_proj_rot[0].xyz*(2.0*frame.screen.z);
        let ray_dy=frame.inv_view_proj_rot[1].xyz*(-2.0*frame.screen.w);
        optics=ocean_optical_footprint(source,clip_w,ray_dx,ray_dy,optics);
    }
    let ocean_dx=optics[0];let ocean_dy=optics[1];
    let ocean_wave_footprint=max(length(ocean_dx+ocean_dy),length(ocean_dx-ocean_dy));
    let wake=water_surface_sample(in.world_pos.xy,in.level);
    let furrow=1.0-smoothstep(0.003,0.035,-wake.z)*0.7;
    var vessel=vec4<f32>(0.0);
    if(water_fx_on(2048u) && water_fx_on(65536u)){
        vessel=vessel_sample(in.world_pos.xy,in.level,in.ocean_source_xy.xy-in.world_pos.xy);
    }
    let vessel_slope=vessel.xy;
    let vessel_height=vessel.z;
    let vessel_mass=vessel.w;
    // Inverse of the horizontal orbital displacement: for a cosine height
    // crest, minus its gradient compresses the sampled detail at the crest.
    // A 0.48 m inverse wavenumber represents the short hull shoulders. Bound
    // excursion to 24 cm when multiple steep hull packets overlap.
    let orbital_shift=-0.48*vessel_slope*inverseSqrt(1.0+4.0*dot(vessel_slope,vessel_slope));
    let film_chart=in.ocean_source_xy.xy+orbital_shift;
    let shift_dx=dpdx(orbital_shift);let shift_dy=dpdy(orbital_shift);
    let chart_dx=mesh_dx+shift_dx;let chart_dy=mesh_dy+shift_dy;
    var optical_bed=vec2<f32>(1.0,12.0);
    var wind:OceanWind;
    if(water_fx_on(2048u) && water_fx_on(1u)){
        optical_bed=ocean_optical_bed(in.ocean_source_xy.xy,in.level);
        wind=ocean_wind_pixel(in.ocean_source_xy.xy,ocean_dx,ocean_dy,optical_bed.x);
        var jac=mat2x2<f32>(vec2<f32>(1.0,0.0),vec2<f32>(0.0,1.0));
        if(water_fx_on(65536u) && (any(shift_dx!=vec2<f32>(0.0)) || any(shift_dy!=vec2<f32>(0.0)))){
            jac=vessel_ripple_jacobian(mesh_dx,mesh_dy,shift_dx,shift_dy);
        }
        // Use the existing fine spectrum, in the same deformed chart as the
        // foam. Forward-transform the pixel footprint for its filter, then
        // pull the slope back to the FFT material chart by the chain rule.
        let fine=ocean_fine_pixel(film_chart,jac*ocean_dx,jac*ocean_dy,optical_bed.x);
        let slope=vec2<f32>(fine.tangents[0].z,fine.tangents[1].z);
        wind.tangents=mat2x3<f32>(wind.tangents[0]+vec3<f32>(0.0,0.0,dot(jac[0],slope)),
                                  wind.tangents[1]+vec3<f32>(0.0,0.0,dot(jac[1],slope)));
        // Only the trace is available for unresolved ripple slopes. Assuming
        // isotropic subpixel covariance, its pullback scales by ||J||²/2.
        wind.variance+=fine.variance*0.5*(dot(jac[0],jac[0])+dot(jac[1],jac[1]));
    }
    var broad_slope_variance=0.0;
    var overlay_variance=0.0;
    var filtered_ocean=vec4<f32>(0.0,0.0,1.0,0.0);
    if(water_fx_on(2048u)) {
        filtered_ocean=ocean_spectral_surface(in.ocean_source_xy.xy,in.level,ocean_wave_footprint,ocean_dx,ocean_dy,wind.tangents,&broad_slope_variance);
        n=filtered_ocean.xyz;
        if(water_fx_on(65536u)){
            // Add the Eulerian height gradient to the FFT surface normal.
            n=normalize(vec3<f32>(n.xy-n.z*vessel_slope,n.z));
        }
        // Only actual EEP normal assets overlay restrained optical grain.
        if(slot!=0u && water_fx_on(1u)){
            let gain=frame.water_normal.xy*0.025;
            n=normalize(n+vec3<f32>(wavef.xy*gain,0.0));
            let loc=tex_loc[slot];
            let size=vec2<f32>(textureDimensions(tex_pages[loc >> 16u]));
            let texels=vec3<f32>(ocean_overlay_footprint(dpdx(big)*size,dpdy(big)*size,frame.tex_lod.x),
                                ocean_overlay_footprint(dpdx(little1)*size,dpdy(little1)*size,frame.tex_lod.x),
                                ocean_overlay_footprint(dpdx(little2)*size,dpdy(little2)*size,frame.tex_lod.x));
            overlay_variance=ocean_overlay_variance(wave1,wave2,wave3,texels,gain);
        }
    } else if(water_fx_on(1u)) {
        let micro=water_micro_controlled(in.world_pos.xy,water_fx.counts.w,footprint,water_fx.wave_frame.micro_wave);
        let detail=clamp(length(frame.water_normal.xy)*0.35,0.5,1.5);
        n=normalize(vec3<f32>((n.xy*0.18-micro.xy*detail)*furrow,1.0)+water_fx_normal(in.world_pos.xy,in.level,wake.xy));
    } else { n=water_unit(n+water_fx_normal(in.world_pos.xy,in.level,wake.xy)); }
    // waterF.glsl: the reflection follows the waves scaled by the EEP normal
    // scale (wave_ibl), the sun glint the unscaled waves flattened with
    // distance (enhanced water off). With a normal scale of 0, wave_ibl is
    // normalize(0), NaN on the GPU, and what follows depends on the driver:
    // NaN through mix/max, or a probe lookup giving 0. We take the latter:
    // the water keeps its refraction and fog and loses its reflection,
    // which is what the reported region shows in the Legacy Viewer (a flat,
    // dark sea) and what its creator chose. That rule holds with enhanced
    // water on too: its own normals would otherwise mirror the sky.
    // legacy_water: no enhanced effect at all (the master switch off gives
    // no flag; bit 1 alone is only its Waves option)
    let legacy_water = water_fx.counts.z == 0u;
    var wave_ibl = wavef * frame.water_normal.xyz;
    wave_ibl.z *= 2.0;
    let legacy_reflects = length(wave_ibl) > 1e-6;
    var legacy_glint_n = n;
    if (legacy_water) {
        let vdu = clamp(-view_vec.z * 2.0, 0.0, 1.0);
        let up_bias = max(dist, 32.0) / 32.0 * (1.0 - vdu);
        legacy_glint_n = water_unit(water_unit(wavef) + vec3<f32>(0.0, 0.0, up_bias));
    }

    // Derivatives of the resolved wave and camera ray for direct-sun filtering.
    // Evaluate before individual lanes return the underwater material.
    let sun_ray = reflect(view_vec, n);
    let sun_ray_dx = dpdx(sun_ray);
    let sun_ray_dy = dpdy(sun_ray);
    // The ray Jacobian below already integrates the locally resolved tilt
    // across a pixel. Only add spectral energy beyond that linear slope.
    let slope_dx=dpdx(filtered_ocean.xy);
    let slope_dy=dpdy(filtered_ocean.xy);
    let resolved_slope_variance=(dot(slope_dx,slope_dx)+dot(slope_dy,slope_dy))/12.0;

    // Below water, transmit the world through the moving Snell window and
    // reflect the submerged scene at grazing angles. The sky itself is unchanged.
    let geometric=cross(dpdx(in.world_pos),dpdy(in.world_pos));
    let up=geometric*select(-1.0,1.0,geometric.z>=0.0);
    let below=dot(frame.camera_pos.xyz-in.world_pos,up)<0.0;
    let water_ray=select(refract(view_vec,n,1.0/1.333),-view_vec,below);
    var breaker=ocean_crest_material(in.ocean_source_xy.xy,in.level,ocean_footprint,water_ray,in.world_pos.z-in.level-vessel_height);
    var vessel_film=0.0;
    var vessel_variance=0.0;
    let ambient_film=breaker.x;
    if (vessel_mass>0.003 && water_fx_on(131072u)) {
        // The film rides the same material coordinates as the displaced sea.
        // Conserve projected coverage as a passing swell compresses or
        // stretches that patch. Keep degenerate silhouettes bounded.
        let source_area=abs(chart_dx.x*chart_dy.y-chart_dx.y*chart_dy.x);
        let drawn_area=abs(world_dx.x*world_dy.y-world_dx.y*world_dy.x);
        let compression=clamp((source_area+0.000001)/(drawn_area+0.000001),0.70,1.35);
        let density=1.0-exp(-vessel_mass*compression);
        let aeration=vessel_foam_material(film_chart,chart_dx,chart_dy,density);
        vessel_film=aeration.film;
        vessel_variance=aeration.slope_variance;
        breaker.x=max(breaker.x,vessel_film);
        breaker.y=max(breaker.y,aeration.plume);
    }
    // Recover the directional derivative of the filtered film in metres.
    // Evaluate screen derivatives before the underwater control-flow split.
    let film_dx=dpdx(vessel_film);let film_dy=dpdy(vessel_film);
    let det=world_dx.x*world_dy.y-world_dx.y*world_dy.x;
    var vessel_relief=0.0;
    if(vessel_film>0.0 && abs(det)>0.000001) {
        let grad=vec2<f32>(film_dx*world_dy.y-film_dy*world_dx.y,
                            film_dy*world_dx.x-film_dx*world_dy.x)/det;
        vessel_relief=clamp(-0.012*dot(grad,frame.sun_dir.xy),-0.18,0.18)*(1.0-smoothstep(0.09,0.38,footprint));
    }
    // Water's legacy atmosphere follows the body whose centre is up. During
    // the last solar limb it can already describe an independently aimed moon.
    let legacy_solar = frame.sky_sun.z >= 0.0;
    let legacy_dir = normalize(frame.sky_light.xyz);
    let legacy_lit = legacy_solar || (frame.sky_moon.z >= 0.0 && frame.sky_misc.z > 0.0);
    let legacy_owns_map = frame.sun_color.w == select(0.0, 1.0, legacy_solar);
    // The lunar glint already exists while the solar atlas is in use. Its
    // shadow acquires the new atlas over the surface light's lunar handoff.
    let legacy_map_weight = select(0.0, frame.sky_optics.w, legacy_owns_map);
    // In the short overlap an independently placed moon illuminates its own
    // part of the water while the primary atlas still belongs to the sun.
    let filtered_sun = ocean_uses_filtered_sun();
    let radius = ocean_sun_radius();
    let solar_owns_map = frame.sun_color.w == 1.0;
    let secondary_legacy = legacy_lit && !legacy_owns_map;
    let secondary_solar = filtered_sun && !solar_owns_map && frame.sky_sun.z > -radius;
    var body_cloud = vec2<f32>(1.0);
    if (!below || max(breaker.x, breaker.y) > 0.0) {
        body_cloud = water_cloud_visibilities(in.world_pos, !below && (secondary_legacy || secondary_solar), !secondary_legacy || legacy_solar);
    }
    let cloud = body_cloud.x;
    if(below) {
        return vec4<f32>(water_underside(in.world_pos,in.level,view_vec,n,breaker,cloud),1.0);
    }

    // fresnel (calculateFresnelFactors)
    let fs = frame.water_params.y;
    let fo = frame.water_params.z;
    var df3 = max(vec3<f32>(0.0), vec3<f32>(
        dot(view_vec, wave1), dot(view_vec, (wave2 + wave3) * 0.5), dot(view_vec, wave3)) * fs + vec3<f32>(fo));
    df3 *= df3;
    let df2 = max(vec2<f32>(0.0), vec2<f32>(df3.x + df3.y + df3.z, dot(view_vec, water_unit(wavef)) * fs + fo));

    // refraction of the scene behind the surface
    let dmod = sqrt(dist);
    let waver = wavef * 3.0;
    let ref_scale = 0.018;
    var distortion=waver.xy*ref_scale/max(dmod,1.0)*2.0;
    if(water_fx_on(1u) || water_fx_on(16u) || water_fx_on(65536u)){distortion=n.xy*0.08/max(dmod,1.0);}
    var distort2=clamp(uv+distortion,vec2<f32>(0.0),vec2<f32>(0.999));
    let d0 = scene_depth_at(uv);
    let surf_dist = dist;
    // Empty depth represents the open sea. The old surrogate lies in front
    // of FFT water past 100 km, falsely selecting the shoreline fade there.
    let no_hit_dist = select(1e5, max(1e5, 2.0 * surf_dist), water_fx_on(2048u));
    var refr_dist = no_hit_dist;
    var opaque_hit = frame.camera_pos.xyz + view_vec*no_hit_dist;
    if (d0 > 0.0) {
        opaque_hit = world_from_depth(uv, d0);
        refr_dist = distance(opaque_hit, frame.camera_pos.xyz);
    }
    var contact_normal=vec3<f32>(0.0);
    if(water_fx_on(2048u) && water_fx_on(4u)){
        contact_normal=cross(dpdx(opaque_hit),dpdy(opaque_hit));
    }
    // shoreline: no distortion where the water is shallow
    let fade = clamp((refr_dist - surf_dist) / 10.0, 0.0, 1.0);
    if(water_fx_on(1u) || water_fx_on(16u)) {
        let water_path=clamp(refr_dist-surf_dist,0.0,30.0);
        distort2=clamp(uv+n.xy*min(water_path*0.018,0.16)/max(dmod*0.5,1.0),vec2<f32>(0.0),vec2<f32>(0.999));
    }
    distort2 = mix(uv, distort2, min(1.0, fade * 10.0));
    var d1 = scene_depth_at(distort2);
    var ref_pos = frame.camera_pos.xyz + view_vec * no_hit_dist;
    if (d1 > 0.0) {
        ref_pos = world_from_depth(distort2, d1);
    }
    let fft_refraction=water_fx_on(2048u) && (water_fx_on(1u) || water_fx_on(16u));
    if(fft_refraction && d1>d0+max(1e-7,0.025*d1)) {
        // The deep bed supplies a first estimate of the distorted UV. If it
        // lands on a much nearer submerged object, bend only over the actual
        // short water path. A dry hit returns to the undistorted receiver.
        let path=ocean_refraction_receiver_path(distort2,in.world_pos,ref_pos);
        let ratio=clamp(ocean_refraction_warp(path)/max(ocean_refraction_warp(refr_dist-surf_dist),1e-6),0.0,1.0);
        let redo=(1.0-ratio)*(distort2-uv)*frame.screen.xy;
        if(path<0.0 || dot(redo,redo)>0.25){
            distort2=mix(uv,distort2,ratio);
            d1=scene_depth_at(distort2);
            ref_pos=frame.camera_pos.xyz+view_vec*no_hit_dist;
            if(d1>0.0){ref_pos=world_from_depth(distort2,d1);}
        }
    }
    var in_front=distance(ref_pos,frame.camera_pos.xyz)<surf_dist-0.05;
    if(fft_refraction && d1>0.0 && (in_front || ref_pos.z>max(in.level,in.world_pos.z)+0.05)){
        in_front=ocean_refraction_receiver_path(distort2,in.world_pos,ref_pos) < -0.05;
    }
    if(in_front){
        distort2 = uv;
        ref_pos = opaque_hit;
        d1 = d0;
    }
    var fb:vec3<f32>;
    if(fft_refraction && (d0>0.0 || d1>0.0)){
        fb=ocean_refraction_color(distort2,d1);
    }else{
        fb=textureSampleLevel(scene_tex,lin_clamp,distort2,0.0).rgb;
    }
    // Fog of the water volume between the surface and the refracted point.
    let wf = water_fog_view(ref_pos - frame.camera_pos.xyz, frame.water_fog.w);
    if (water_fx_on(256u)) {
        let source_fog=water_source_fog(ref_pos);
        fb=max(fb-source_fog.color,vec3<f32>(0.0))/max(source_fog.transmission,vec3<f32>(0.05));
        let volume=water_fog_segment(ref_pos-in.world_pos,frame.water_normal.w,0.0,max(in.level-ref_pos.z,0.0));
        fb=fb*volume.transmission+volume.color;
    } else { fb = fb * wf.transmission + wf.color; }

    // reflection: planar texture, screen-space rays, or the sky
    var r = reflect(view_vec, normalize(mix(vec3<f32>(0.0, 0.0, 1.0), n, OCEAN_REFLECTION_TILT)));
    // the direction the sky and the probes are read along: kept above the
    // horizon for Aurora's softened normal; along wave_ibl's ray as it is,
    // as doProbeSample reads it. A steep facet then reflects the probe's
    // lower half, not the sky flipped up, which put a second sun on the
    // water beside the glint (the Legacy Viewer shows one)
    let swell_light=ocean_swell_light_weights(water_fx.ocean_compare,in.ocean_source_xy.xy-frame.camera_pos.xy);
    var sky_dir = vec3<f32>(r.x, r.y, abs(r.z));
    if(swell_light.y>0.0) {
        sky_dir=ocean_swell_sky_ray(view_vec,n,filtered_ocean.xyz,swell_light.y);
    }
    if (legacy_water && legacy_reflects) {
        r = reflect(view_vec, normalize(wave_ibl));
        sky_dir = r;
    }

    // The sky, planar capture and probes share sky_dir. SSR always follows
    // the softened ray r. Direct sun and interface Fresnel use the full normal.
    let wave_variance=broad_slope_variance+wind.variance;
    var material_variance=0.0;
    if(water_fx_on(2048u)){material_variance=ocean_material_variance(frame.water_params.w)+vessel_variance;}
    let surface_variance=material_variance+wave_variance+overlay_variance;
    // The intrinsic lobe is shared unchanged. Only resolved/filtered wave
    // slopes inherit the artistic centre-ray tilt; the EEP overlay is never
    // part of the optional distant-swell normal restoration.
    let environment_variance=material_variance+ocean_reflection_variance(wave_variance,swell_light.y)
                             +ocean_reflection_variance(overlay_variance,0.0);
    let sky_mean=vec3<f32>(sky_dir.xy,abs(sky_dir.z));
    let cloud_dx = dpdx(sky_mean);
    let cloud_dy = dpdy(sky_mean);
    var radiance:vec3<f32>;
    var solar_sky_share = 1.0;
    if(environment_variance>0.0 && horizon_aperture>0.0){
        let spread=sqrt(2.0*environment_variance)*horizon_aperture;
        radiance=0.5*(sky_color(ocean_sky_cone_ray(sky_mean,spread))+sky_color(ocean_sky_cone_ray(sky_mean,-spread)));
    }else{radiance=sky_color(sky_mean);}
    let clear_sky = radiance;
    var sky_fallback_weight = 1.0;
    if (probes_on()) {
        // without a planar reflection the water reflects its probes
        // as blurred as the EEP asks (doProbeSample: lod = (1 - gloss) x
        // max lod, gloss = 1 - blur_multiplier): a sharp sun disc and haze
        // at lod 0 whitened the surface
        let blur = clamp(frame.water_params.w, 0.0, 1.0);
        var lod = blur * probe_max_lod();
        if(water_fx_on(2048u)){
            // The FFT budget already contains the EEP material. Adding the
            // old blur^4 again would make probes rougher than planar/SSR.
            lod=min(sqrt(sqrt(environment_variance)),1.0)*probe_max_lod();
        } else if (environment_variance > 0.0) {
            // Prefiltered probe roughness is perceptual; slope variance
            // combines in its fourth power, then returns to the probe's LOD.
            let blur2=blur*blur;
            lod=min(sqrt(sqrt(blur2*blur2+environment_variance)),1.0)*probe_max_lod();
        }
        let s = sample_probes_water(in.world_pos, in.clip.xy, sky_dir, lod);
        if (s.w > 0.0) {
            radiance = s.rgb;
            solar_sky_share = 0.0;
            sky_fallback_weight = 0.0;
        }
    }
    if (frame.misc.z > 0.5) {
        // A clipped planar capture has a coarse terrain silhouette at the
        // shoreline, even with bilinear sampling. Near contact, transition
        // to the existing sky/probe fallback instead of reflecting that
        // staircase into the shallows. This is optical confidence only:
        // geometry/normal derivatives and offshore reflection stay unchanged.
        let planar_depth=select(12.0,(refr_dist-surf_dist)*abs(view_vec.z),d0>0.0);
        let planar_weight=water_planar_shore_weight(planar_depth,!legacy_water);
        var ruv = uv + n.xy * (0.035*planar_weight) / max(dmod * 0.25, 1.0);
        var confidence=planar_weight;
        var aperture=planar_weight*horizon_aperture;
        if (water_fx_on(2048u) && water_fx_on(1u)) {
            // The bed affects contact distortion. A submerged object's screen
            // silhouette cannot invalidate a perfectly usable reflected tree.
            let bend=water_planar_shore_weight(optical_bed.y,true)*horizon_aperture;
            ruv=uv+ocean_planar_bend(frame.motion_vp,view_vec,sky_dir,optical_bed.y,bend);
            let edge=min(ruv,1.0-ruv)*vec2<f32>(textureDimensions(water_refl_tex));
            confidence=smoothstep(0.0,0.12,optical_bed.y)*smoothstep(0.0,2.0,min(edge.x,edge.y));
            // Wetness already limits the unresolved slope in environment_variance.
            aperture=horizon_aperture;
        }
        var local = vec4<f32>(0.0);
        if (water_fx_on(2048u) && water_fx_on(1u) && horizon_aperture > 0.0) {
            local = ocean_planar_resolve(in.world_pos, in.level, sky_dir, ruv);
            local.z *= horizon_aperture;
        }
        // The dedicated capture omits the solar disk. Restore its analytic
        // contribution for exactly the share of probe radiance it replaces.
        solar_sky_share = 1.0 - (1.0 - solar_sky_share) * (1.0 - confidence) * (1.0 - local.z);
        sky_fallback_weight *= (1.0 - confidence) * (1.0 - local.z);
        // Only the transition between the finite hit and the color-only
        // fallback needs to evaluate both filtered captures.
        if (local.z < 1.0) {
            let capture_uv = clamp(ruv, vec2<f32>(0.001), vec2<f32>(0.999));
            let planar = ocean_planar_radiance(water_refl_tex, lin_clamp, capture_uv, frame.motion_vp,
                                               view_vec, environment_variance, aperture);
            radiance = mix(radiance, planar, confidence);
        }
        if (local.z > 0.0) {
            let corrected = ocean_planar_radiance(water_refl_tex, lin_clamp, local.xy, frame.motion_vp,
                                                  view_vec, environment_variance, horizon_aperture * local.w);
            radiance = mix(radiance, corrected, local.z);
        }
    } else if (frame.misc.y > 0.5 && !(water_fx_on(2048u) && water_fx_on(8192u))) {
        let hit = ssr_trace_filtered(in.world_pos + vec3<f32>(0.0, 0.0, 0.02), r,
                            select(40,16 + i32(water_fx.counts.w) * 12,water_fx.counts.z!=0u),
                            material_variance+ocean_reflection_variance(wave_variance+overlay_variance,0.0));
        radiance = mix(radiance, hit.rgb, hit.a);
        sky_fallback_weight *= 1.0 - hit.a;
        // SSR supplies scene radiance along the reflected normal. A separate
        // water-to-light query determines whether this wave is in shadow.
        solar_sky_share = mix(solar_sky_share, 1.0, hit.a);
    }
    if (legacy_reflects && sky_fallback_weight > 0.0 && frame.tex_slots.x != 0u && frame.sky_cloud_color.w >= 0.001) {
        // Captures already contain their reflected cloud. Fill just the sky
        // share from the water point, retaining the cone-filtered clear sky.
        let cloudy_sky = cloud_sky_reflection(in.world_pos, sky_mean, clear_sky, cloud_dx, cloud_dy);
        radiance += (cloudy_sky - clear_sky) * sky_fallback_weight;
    }
    if (!water_fx_on(512u)) { radiance *= df2.y; }
    if (!legacy_reflects) { radiance = vec3<f32>(0.0); }

    let l = normalize(frame.sun_dir.xyz);
    let vv = -view_vec;
    let shadow = shadow_factor(in.world_pos, vec3<f32>(0.0, 0.0, 1.0), dist);
    let legacy_cloud = select(cloud, body_cloud.y, secondary_legacy);
    let legacy_visibility = select(0.0, mix(1.0, shadow, legacy_map_weight) * legacy_cloud, legacy_lit);
    let atm = ll_atmos(in.world_pos - frame.camera_pos.xyz);
    let sunlit_linear = select(srgb_to_linear(atm.sunlit), atm.sunlit, frame.sky_ll.x > 0.5) * 1.5;
    var reflectance = min(1.0,df2.x);
    var glint = vec3<f32>(0.0);
    let glint_trial = water_fx.ocean_compare.x == 3.0 || water_fx.ocean_compare.x == 5.0;
    if (filtered_sun) {
        // The ray Jacobian already integrates resolved FFT tilt. Never
        // subtract it from the intrinsic material or lost texture detail.
        let subpixel=max(wave_variance-resolved_slope_variance,0.0);
        let slope_variance = 0.5 * (material_variance + overlay_variance + subpixel);
        let sun = frame.sky_sun.xyz;
        let response = ocean_sun_response(n, vv, sun, sun_ray, sun_ray_dx, sun_ray_dy, radius, slope_variance);
        let primary = select(1.0, shadow, solar_owns_map);
        let solar_cloud = select(cloud, body_cloud.y, secondary_solar);
        if (response > 0.0 && primary > 0.0 && solar_cloud > 0.0) {
            let source = ocean_horizon_sun(sunlit_linear, radius, solar_sky_share, 6.0 * response);
            if (any(source > vec3<f32>(0.0))) {
                let solar_shadow = ocean_glint_shadow(in.world_pos, in.level, sun, radius, primary);
                glint = 6.0 * response * source * solar_shadow * solar_cloud * atm.atten;
            }
        }
    }
    if ((!filtered_sun || !legacy_solar) && legacy_lit) {
        // Legacy Viewer waterF.glsl: metallic punctual lighting with the
        // normalized, amplified light hue. Also retained for moonlight and
        // the offline comparison, whose baseline uses this exact response.
        var rough = clamp(frame.water_params.w, 0.02, 1.0);
        if (water_fx_on(1u)) { rough = clamp(rough * 0.65 + footprint * 0.06, 0.035, 0.25); }
        rough = mix(rough, 0.055, smoothstep(0.004, 0.045, -wake.z) * 0.65);
        // Moonlight and a paused FFT surface use the same material budget.
        // Preserve the legacy path and the explicit offline glint comparison.
        if(water_fx_on(2048u) && !glint_trial){rough=min(sqrt(sqrt(surface_variance)),1.0);}
        let gn = select(n, legacy_glint_n, legacy_water);
        let light_rgb = frame.sky_obj_light.rgb;
        let light_hue = select(vec3<f32>(0.0), light_rgb / max(length(light_rgb), 1e-6), dot(light_rgb, light_rgb) > 0.0);
        let spec_color = srgb_to_linear(light_hue * (1.5 + 6.0 * dot(legacy_dir.xy, legacy_dir.xy)));
        let perceptual = select(rough, frame.water_params.w, legacy_water);
        var punctual = legacy_water_punctual(gn, vv, legacy_dir, perceptual, spec_color) * sunlit_linear * legacy_visibility * atm.atten;
        if (water_fx_on(2048u) && water_fx_on(1u) && !glint_trial && frame.sky_sun.z < 0.0 &&
            frame.sky_moon.z >= 0.0 && horizon_body_weight(frame.sky_moon.z) > 0.0 && max(punctual.r, max(punctual.g, punctual.b)) > 1e-6) {
            let moon = frame.sky_moon.xyz;
            let lunar_radius = 0.035 * frame.sky_moon.w;
            let lunar_shadow = ocean_glint_shadow(in.world_pos, in.level, moon, lunar_radius, 1.0);
            punctual *= lunar_shadow;
        }
        // Introduce the selected moon's punctual glint continuously as the
        // solar limb leaves the sea. Its independently oriented source may
        // be high overhead at the moment the sun's centre crosses zero.
        let primary_weight = select(1.0, smoothstep(0.0, max(radius, 1e-5), -frame.sky_sun.z), filtered_sun);
        glint += punctual * primary_weight;
        // Offline comparison of a modified punctual response.
        if(!legacy_water && !camera_underwater() && water_fx_on(2048u) && water_fx_on(1u)
            && glint_trial && wake.z==0.0) {
            let p=in.ocean_source_xy.xy;
            if(distance(p,frame.camera_pos.xy)>128.0 && ocean_support_load(1u).y==640.0) {
                let family=water_fx.wave_frame.micro_wave;
                let trial=ocean_compare_glint_params(water_fx.ocean_compare.x,ocean_wave_footprint,family.state.y,family.state.z,frame.water_params.w);
                let transfer=ocean_distant_envelope(p,448.0,640.0).x-ocean_distant_envelope(p,128.0,256.0).x;
                let weight=ocean_far_eligibility(p,in.level).x*max(0.0,transfer)*ocean_shore_sample(p,in.level).x*trial.y;
                if(weight>0.0) {
                    let candidate=legacy_water_punctual(gn,vv,legacy_dir,trial.x,spec_color)*sunlit_linear*legacy_visibility*atm.atten;
                    glint=mix(punctual,candidate,clamp(weight,0.0,1.0));
                }
            }
        }
    }
    if(water_fx_on(2048u) && water_fx_on(4096u)){glint=vec3<f32>(0.0);}
    if (water_fx_on(512u)) {
        // (the glint has its own fresnel, F of pbrPunctual)
        let cos_i = clamp(dot(n,vv),0.0,1.0);
        reflectance = ocean_filtered_fresnel(cos_i,surface_variance,horizon_aperture);
    }
    // Side lighting reveals opposing wave faces in the water leaving the
    // volume. Preserve pure sky reflections and the undisturbed shallow bed.
    var body=fb;
    if(water_fx_on(2048u) && water_fx_on(1u) && water_fx_on(256u) &&
       water_fx.ocean_compare.x==7.0 && water_fx.ocean_compare.w>=2.0){
        let incidence=dot(filtered_ocean.xy,l.xy);
        let face=incidence*inverseSqrt(incidence*incidence+0.040*0.040);
        let depth=select(12.0,(refr_dist-surf_dist)*abs(view_vec.z),d0>0.0);
        let light=smoothstep(0.0,0.20,l.z)*frame.sun_dir.w*shadow*cloud;
        let resolved=smoothstep(0.035,0.18,-view_vec.z)*smoothstep(0.5,5.0,depth);
        body*=1.0+0.25*face*light*resolved;
    }
    // Entrained air contributes only to water leaving the volume. The
    // reflected sky, scene captures and direct sun remain above this layer.
    if(breaker.y>0.0){
        let wet_path=smoothstep(0.03,0.60,max(refr_dist-surf_dist,0.0));
        body=mix(body,ocean_plume_light(shadow*cloud),breaker.y*wet_path);
    }
    var indirect=mix(body, radiance, reflectance);
    if(swell_light.z>0.0) {
        let scaled_altitude=(frame.camera_pos.z-in.level)/max(water_fx.caustic_center.z,0.5);
        indirect*=ocean_swell_indirect_scale(filtered_ocean,vv.z,scaled_altitude,l.xy,swell_light.z);
    }
    var color = indirect + glint;
    if(water_fx_on(2048u) && water_fx_on(1u)){
        let source=in.ocean_source_xy.xy;
        // A supported far triangle may still have height after the near-only
        // displacement reaches zero. Use the height of the actual drawn face.
        var near_height=0.0;
        if(swell_light.x<1.0){near_height=ocean_render_displacement(source,in.level).z;}
        let crest=ocean_swell_lit_crest(near_height,in.world_pos.z-in.level,swell_light.x);
        let forward=pow(max(dot(-legacy_dir,vv),0.0),3.0);
        let transmission=clamp(crest*water_fx.caustic_center.w*0.25,0.0,0.28)*(0.2+0.8*forward)*(1.0-reflectance);
        // A backlit crest receives the same directional shadow as the glint.
        // The reflected sky and water body already have their own lighting.
        color+=sqrt(max(frame.water_fog.rgb,vec3<f32>(0.0)))*sunlit_linear*transmission*legacy_visibility;
    }
    color = mix(fb, color, min(1.0, fade * 60.0));
    var spectral_foam=ambient_film;
    let other_foam=(water_fx.counts.z & 14u)!=0u;
    if(other_foam || max(spectral_foam,vessel_film)>0.0) {
        let p=in.world_pos.xy;
        var foam=0.0;
        var depth=0.0;
        if(other_foam) {
            let bed=water_fx_bed(p);
            depth=max(in.level-bed.x,0.0);
            let field=water_fx_sample(p);
            // Shore depth always comes from terrain, never an avatar or submerged
            // mesh in the opaque depth. Contact refinement is masked below.
            let mass=water_fx_foam(p);
            foam=smoothstep(0.3,0.95,mass)*0.55;
            let strength=water_fx.wave_frame.macro_wave.state.y;
            if((water_fx.counts.z & 18435u)==18435u && bed.y==in.level && depth<3.0*strength){
                let coast=ocean_shoreward_wave(in.ocean_source_xy.xy,in.level);
                let weight=clamp(coast.weight.x/0.82,0.0,1.0);
                if(weight>0.0){
                    // Birth is tied to the ACTUAL rendered crest and surface
                    // depth. The wet side's transported history follows the same
                    // material coordinates through the transient dry-side wash.
                    let crest=in.world_pos.z-in.level;
                    let activity=shore_breaking_foam(coast,crest,depth);
                    let density=weight*max(activity,0.34*mass);
                    let actual_path=select(max(crest+depth,0.0),max(refr_dist-surf_dist,0.0),d0>0.0);
                    let coverage=smoothstep(0.002,0.028,actual_path);
                    if(density>0.001 && coverage>0.0){
                        let material_xy=shore_foam_coordinates(p,coast);
                        spectral_foam=max(spectral_foam,coverage*shore_wash_foam_pattern(material_xy,density,ocean_footprint));
                    }
                    foam*=1.0-weight;
                }
            }
            // Only the matching water plane can receive the FFT shore history.
            if (water_fx_on(2048u) && water_fx_on(2u) && abs(bed.y - in.level) > 0.001) { foam = 0.0; }
            if(!water_fx_on(2048u) && water_fx_on(2u) && depth<2.0) {
                // Traditional water uses the same procedural swash as its local solver.
                let phase=dot(p,vec2<f32>(0.47,0.29))-frame.camera_pos.w*0.82;
                let irregular=0.78+0.22*sin(dot(p,vec2<f32>(-0.19,0.31))-frame.camera_pos.w*0.37);
                let breaker=pow(max(sin(phase),0.0),4.0);
                let runup=0.25+0.12*sin(phase-0.65);
                let front=exp(-pow((depth-runup)*3.6,2.0));
                let activity=max(select(0.0,0.3,water_fx_on(1u)),smoothstep(0.015,0.25,length(field.xy)));
                foam=max(foam,front*breaker*irregular*activity*0.65);
            }
            if(water_fx_on(4u) && d0>0.0 && water_fx_on(2048u)) {
                let candidate=field.w*(1.0-water_contact_near(p))+wake.w;
                let contact=ocean_object_contact(in.world_pos-opaque_hit,contact_normal,candidate);
                // A stationary waterline is not a foam source. Only the existing
                // incident-wave history and whitecap film can provide whitewater.
                // The visual bed may itself contain this hull. Its conservative
                // height must not erase existing film at a proven wet contact.
                depth=max(depth,0.06*contact);
            } else if(water_fx_on(4u) && d0>0.0) {
                let hit=opaque_hit;
                let ground=water_fx_bed(hit.xy).x;
                let clearance=in.level-hit.z;
                // The visible intersection refines the proxy to the actual mesh silhouette.
                let obstacle=smoothstep(0.18,0.55,hit.z-ground);
                foam+=obstacle*(1.0-smoothstep(0.03,0.42,clearance))*smoothstep(-0.08,0.03,clearance)*0.45*max(field.w*(1.0-water_contact_near(p)),wake.w);
            }
            if(water_fx_on(8u) && !water_fx_on(2048u)) {
                let wave=water_swell_controlled(p,water_fx.counts.w,water_fx.wave_frame.macro_wave);
                let windpatch=water_fx_noise(p*0.22-frame.camera_pos.w*0.04);
                foam+=smoothstep(0.08,0.2,wave.compression)*smoothstep(0.45,0.8,windpatch)*0.6;
            }
        }
        foam=water_foam_coverage(p,foam,footprint);
        // Fine breaking filaments already have a narrow, resolved footprint.
        // Applying the coarse accumulation threshold twice erased slow swimmers.
        if(water_fx_on(4u) && !water_fx_on(2048u)){foam+=(1.0-exp(-wake.w*3.0))*water_foam_coverage(p,1.0,footprint)*0.55;}
        foam=clamp(foam,0.0,1.0)*smoothstep(0.0,0.06,depth);
        let traditional_foam=foam;
        foam=max(foam,spectral_foam);
        let nl=max(frame.sun_dir.z,0.0);
        var foam_light=(frame.sky_horizon.rgb*0.3+frame.sun_color.rgb*nl*shadow*cloud/PI)*0.75;
        if(is_classic_sky()) {
            // Classic water uses the sky's radiance units. Limit highlights
            // without shifting their hue or inheriting the seabed's GTAO.
            let lit=(frame.sky_horizon.rgb*0.38+frame.sun_color.rgb*nl*shadow*cloud*0.7)*0.85;
            let peak=max(lit.r,max(lit.g,lit.b));
            foam_light=lit/max(1.0,peak/1.15);
        }
        // Partition the existing max-union instead of layering two opacities.
        // Traditional/contact coverage keeps priority. Only spectral excess uses the new material.
        if(spectral_foam>traditional_foam) {
            let foam_normal=normalize(vec3<f32>(filtered_ocean.xy*0.65,filtered_ocean.z));
            let spectral_light=ocean_film_light(foam_normal,breaker.z,vv,shadow*cloud);
            foam_light=mix(max(foam_light,vec3<f32>(0.0)),max(spectral_light,vec3<f32>(0.0)),
                (spectral_foam-traditional_foam)/foam);
        }
        let water=color;
        color=mix(color,max(foam_light,vec3<f32>(0.0)),foam*0.9);
        // Only the remaining vessel-covered area replaces reflected radiance.
        // Opaque foam, wet pores and open water thus partition a single pixel.
        let vessel_area=max(vessel_film-foam,0.0);
        if(vessel_area>0.0){
            let dense=max(vessel_film_light(n,vessel_relief,vv,shadow*cloud),vec3<f32>(0.0));
            color+=(dense-water)*(0.98*vessel_area);
        }
    }
    // waterF.glsl: frag_color = min(vec4(1), max(color, vec4(0))). The
    // surface never goes past white before the exposure, and a value that is
    // not a number does not spread through the bloom.
    color = clamp(select(color, vec3<f32>(0.0), color != color), vec3<f32>(0.0), vec3<f32>(1.0));
    // The upper face is viewed through air. Opaque source water fog was
    // removed above; do not add another fictitious submerged interval here.
    if(camera_underwater()) {
        let fog=water_fog_view(rel,frame.water_normal.w);
        color=color*fog.transmission+fog.color;
    } else {
        // Legacy hazeF runs over water depth after the surface pass.
        if (water_fx_on(2048u)) {
            color = ocean_air_haze(color, view_vec, atm.atten);
        } else {
            color = ll_haze(color, ll_atmos_eye(rel));
        }
    }
    // Diagnostic material only; all original depth/discard/underwater paths stay.
    if(!camera_underwater() && (water_fx.ocean_compare.x==1.0 || water_fx.ocean_compare.x==2.0) && water_fx_on(2048u) && water_fx_on(1u)) {
        let p=in.ocean_source_xy.xy;
        if(distance(p,frame.camera_pos.xy)>128.0 && ocean_support_load(1u).y==640.0) {
            let c=ocean_far_eligibility(p,in.level).x;
            let transfer=ocean_distant_envelope(p,448.0,640.0).x-ocean_distant_envelope(p,128.0,256.0).x;
            let weight=c*max(0.0,transfer);
            if(weight>0.0) {
                color=ocean_compare_material(color,water_fx.ocean_compare.x,weight,compare_normal,n);
            }
        }
    }
    return vec4<f32>(color, 1.0);
}

// Use the visible part of a setting disk for the water's geometric shadow.
// The cloud sample uses the primary emitter centroid from the frame.
fn ocean_visible_body_ray(body: vec3<f32>, radius: f32) -> vec3<f32> {
    return normalize(vec3<f32>(body.xy, max(body.z, 0.5 * (radius + body.z))));
}

// A ray lacking capture data (including an off-screen light) falls back to
// the directional shadow map. A verified blocker affects only this receiver.
fn ocean_glint_shadow(surface: vec3<f32>, level: f32, body: vec3<f32>, radius: f32, primary: f32) -> f32 {
    let weight = horizon_body_weight(body.z);
    if (weight <= 0.0) { return primary; }
    let ray = ocean_visible_body_ray(body, radius);
    let origin = vec3<f32>(surface.xy, max(level, surface.z) + 0.04);
    var visible: f32;
    if (frame.misc.z > 0.5 && abs(level - frame.params.y) <= 0.001) {
        visible = ocean_light_visibility(water_refl_depth, lin_clamp, frame.water_refl_vp, origin, ray);
    } else {
        visible = ocean_light_visibility(depth_tex, lin_clamp, frame.view_proj, origin, ray);
    }
    return mix(primary, min(primary, visible), weight);
}

fn ocean_horizon_sun(legacy: vec3<f32>, radius: f32, sky_share: f32, glint_weight: f32) -> vec3<f32> {
    let sun = frame.sky_sun.xyz;
    let weight = horizon_body_weight(sun.z);
    if (weight <= 0.0) { return legacy; }
    let source = horizon_sun_source(legacy);
    // A far tail of the Gaussian can be nonzero over half the sea. Bound
    // its final HDR contribution before fetching disk or depth maps.
    if (glint_weight * max(source.r, max(source.g, source.b)) < 1e-6) { return vec3<f32>(0.0); }
    var visible = sky_share;
    // A disk centred on the sea horizon has only its upper half in view.
    let r = max(radius, 1e-5);
    visible *= select(0.0, smoothstep(-r, r, sun.z), frame.sky_sun.w > 0.0);
    var image = vec3<f32>(1.0);
    if (visible > 0.0) {
        if (frame.tex_slots.y != 0u) {
            // A filtered disk responds to the integrated tint and alpha of
            // a custom EEP sun. Its BRDF already integrates the angular area.
            let texel = sample_tex_level(frame.tex_slots.y, vec2<f32>(0.5), 16.0);
            image = srgb_to_linear(texel.rgb) * texel.a;
        }
    }
    return source * mix(vec3<f32>(1.0), image * visible, weight);
}

@fragment
fn fs_water(in: WaterOut) -> @location(0) vec4<f32> {
    return water_pixel(in);
}

struct WaterDepthOut {
    @location(0) color:vec4<f32>,
    @builtin(frag_depth) depth:f32,
};

fn water_physical_depth(world:vec3<f32>)->f32 {
    let clip=frame.view_proj*vec4<f32>(world,1.0);
    return clamp(clip.z/max(clip.w,0.000001),0.0,1.0);
}

@fragment
fn fs_water_unclipped(in:WaterOut)->WaterDepthOut {
    return WaterDepthOut(water_pixel(in),water_physical_depth(in.world_pos));
}

fn water_interface_depth(world:vec3<f32>)->f32 {
    // Standard near-clamped depth merges all interfaces before near. This
    // ordering retains their true distance, including millimetre crossings.
    let clip=frame.view_proj*vec4<f32>(world,1.0);
    return 1.0/(1.0+max(clip.w,0.0));
}

struct WaterMaskOut {
    @location(0) color:vec4<f32>,
    @builtin(frag_depth) depth:f32,
};

@fragment
fn fs_water_mask(in:WaterOut)->WaterMaskOut {
    return WaterMaskOut(vec4<f32>(1.0),water_interface_depth(in.world_pos));
}

@fragment
fn fs_water_exclusion(in:VsOut)->WaterMaskOut {
    return WaterMaskOut(vec4<f32>(0.0,0.0,0.0,1.0),water_interface_depth(in.world_pos));
}

// Same exclusion vertex/clip path and scalar as the original mask producer.
// Only its scalar output is needed during the gate-specific depth replay.
@fragment
fn fs_water_exclusion_interface(in:VsOut)->@builtin(frag_depth) f32 {
    return water_interface_depth(in.world_pos);
}

@fragment
fn fs_water_interface(in:WaterOut)->@builtin(frag_depth) f32 {
    return water_interface_depth(in.world_pos);
}

// Event history is small; all droplet/bubble trajectories are evaluated on GPU.
struct WaterParticleOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) life: f32,
    @location(3) @interpolate(flat) kind: u32,
    @location(4) @interpolate(flat) level: f32,
    @location(5) normal: vec3<f32>,
};
fn particle_water_level(p:vec2<f32>,level:f32)->f32 {
    if(!water_fx_on(1u)){return level;}
    return water_swell_height_controlled(p,level,smoothstep(0.08,2.4,level-water_fx_bed(p).x),water_fx.counts.w,water_fx.wave_frame.macro_wave);
}
@vertex
fn vs_water_particle(@builtin(vertex_index) vertex: u32,@builtin(instance_index) instance: u32) -> WaterParticleOut {
    let counts=array<u32,4>(4u,6u,8u,12u); let count=counts[min(water_fx.counts.w,3u)]; let event=water_events[instance/count]; let index=instance%count;
    let age=water_fx.clock.x-event.position.w; let bubble=event.params.y==1.0;
    let entry=event.params.y==5.0;let fan=event.params.y==7.0;
    let footfall=fan && event.params.w>0.5;
    let h=water_fx_hash(vec2<f32>(f32(index)+event.motion.x*8.0,event.position.w*19.0+event.motion.y*8.0));
    let angle=h.x*6.283185; let direction=vec2<f32>(cos(angle),sin(angle));
    var pos=event.position.xyz; var size=0.004+h.y*0.006; var life=0.0;
    var velocity=vec3<f32>(0.0);var elongation=0.0;
    if(bubble && water_fx_on(128u)) {
        let rise=0.22+h.y*0.14;
        pos+=vec3<f32>(direction*0.035*sin(age*2.2+h.x)+event.motion.xy*age*0.025,rise*age);
        size*=1.0+age*0.1;
        life=smoothstep(0.0,0.15,age)*(1.0-smoothstep(2.5,3.0,age));
        life*=smoothstep(0.0,0.04,particle_water_level(pos.xy,event.params.z)-pos.z);
        let bubbles=2u+min(water_fx.counts.w,2u);
        if(index>=bubbles){life=0.0;}
    } else if ((event.params.y==0.0 || entry || fan) && water_fx_on(64u)) {
        var launch=0.85+h.y*0.65+event.motion.w*0.9;
        var horizontal=direction*(0.25+event.motion.w*0.5)+event.motion.xy*0.15;
        var origin=direction*event.params.x*0.5;
        var flight=age;
        if(entry) {
            // Each sector throws droplets through its own rim. Delayed release
            // breaks up the sheet instead of making a simultaneous particle ring.
            let theta=atan2(event.motion.y,event.motion.x)+(h.x-0.5)*event.params.w;
            let radial=vec2<f32>(cos(theta),sin(theta));
            launch=2.0+h.y*1.7+event.motion.w*1.1;
            horizontal=radial*(0.8+h.y*0.7+event.motion.w*0.65);
            origin=radial*event.params.x;
            flight=age-h.x*0.09;
            size=0.009+h.y*0.020;
        } else if(fan) {
            // Walking/strokes push water aside in low fans, rather than throwing
            // an isotropic fountain from the avatar's center.
            let forward=normalize(event.motion.xy+vec2<f32>(0.0001,0.0));
            let side=vec2<f32>(-forward.y,forward.x)*select(-1.0,1.0,index%2u==0u);
            let radial=normalize(forward*(0.15+h.x*0.45)+side);
            launch=0.6+h.y*0.5+event.motion.w*1.4;
            horizontal=radial*(0.45+event.motion.w*1.1)+event.motion.xy*0.06;
            origin=side*event.params.x*0.55+forward*0.12;
            size=0.007+h.y*0.008;
            if(footfall) {
                // A foot slap expels a small, uneven rim; most of the water
                // stays close to the shoe. Faster landings lift it farther.
                let power=sqrt(max(event.motion.w,0.0));
                let theta=6.283185*(f32(index)/f32(count)+h.x*0.12);
                let rim=vec2<f32>(cos(theta),sin(theta));
                launch=0.35+power*1.45+h.y*0.25;
                horizontal=rim*(0.25+power*0.85)+event.motion.xy*0.04;
                origin=rim*event.params.x*0.65;
                flight=age-h.x*0.035;
                size=0.004+h.y*0.006;
            }
        }
        let travel=(1.0-exp(-max(flight,0.0)*1.1))/1.1;
        pos+=vec3<f32>(origin+horizontal*travel,0.018+launch*flight-4.905*flight*flight);
        velocity=vec3<f32>(horizontal*exp(-max(flight,0.0)*1.1),launch-9.81*flight);
        elongation=min(length(velocity)*select(0.010,0.016,entry),select(0.035,0.09,entry));
        life=smoothstep(0.0,0.025,flight)*(1.0-smoothstep(select(0.28,0.7,entry),select(0.65,1.5,entry),flight));
        life*=smoothstep(-0.01,0.025,pos.z-particle_water_level(pos.xy,event.params.z));
        var droplets=select(min(count,max(3u,u32(ceil(event.motion.w*10.0)))),count,entry || fan);
        if(footfall){droplets=min(count,max(4u,2u+u32(ceil(event.motion.w*10.0))));}
        if(index>=droplets){life=0.0;}
    }
    if(age<0.0 || age>3.0){life=0.0;}
    let corners=array<vec2<f32>,6>(vec2<f32>(-1.0,-1.0),vec2<f32>(1.0,-1.0),vec2<f32>(1.0,1.0),vec2<f32>(-1.0,-1.0),vec2<f32>(1.0,1.0),vec2<f32>(-1.0,1.0));
    let corner=corners[vertex%6u];
    let segment=f32(vertex/6u);
    if(entry && index<2u) {
        // Two connected patches per sector leave droplets even at Low quality.
        // Both dives and cannonballs use the same geometry, scaled by impact.
        let radial=normalize(event.motion.xy+vec2<f32>(0.00001,0.0));
        let u=(f32(index)*3.0+segment+corner.x*0.5+0.5)/6.0;
        let top=corner.y*0.5+0.5;
        let theta=atan2(radial.y,radial.x)+(u-0.5)*event.params.w;
        let direction=vec2<f32>(cos(theta),sin(theta));
        let tip=0.9+0.075*sin(theta*7.0+event.position.w*3.0)+0.045*sin(theta*13.0-event.position.w);
        let height=max(0.0,(1.8+event.motion.w*1.05)*age-4.905*age*age)*tip;
        let radius=event.params.x+age*(0.85+event.motion.w*0.3)+top*top*height*0.5;
        pos=vec3<f32>(event.position.xy+direction*radius,event.params.z+0.012+top*height);
        life=smoothstep(0.0,0.035,age)*(1.0-smoothstep(0.65,1.2,age))*smoothstep(0.0,0.05,height);
        if(age<0.0 || !water_fx_on(64u)){life=0.0;}
        var crown:WaterParticleOut;
        crown.clip=frame.view_proj*vec4<f32>(pos,1.0);crown.world=pos;crown.uv=vec2<f32>(u*2.0-1.0,top*2.0-1.0);
        crown.life=life;crown.kind=2u;crown.level=event.params.z;
        crown.normal=normalize(vec3<f32>(direction,-top));
        return crown;
    }
    if(fan && index<2u) {
        let forward=normalize(event.motion.xy+vec2<f32>(0.0001,0.0));
        let side=vec2<f32>(-forward.y,forward.x)*select(-1.0,1.0,index==0u);
        var center=event.position.xy+forward*0.12+side*event.params.x*0.45;
        let top=corner.y*0.5+0.5;
        let across=(segment+corner.x*0.5+0.5)/3.0*2.0-1.0;
        let theta=atan2(side.y,side.x)+across*select(0.65,0.95,footfall);
        let radial=vec2<f32>(cos(theta),sin(theta));
        var height=max(0.0,(1.05+event.motion.w*1.5)*age-4.905*age*age);
        var radius=0.04+age*(0.5+event.motion.w)+top*height*0.65;
        if(footfall) {
            center=event.position.xy+forward*event.params.x*0.2+side*event.params.x*0.25;
            height=max(0.0,(0.35+sqrt(max(event.motion.w,0.0))*1.5)*age-4.905*age*age);
            radius=event.params.x*0.45+age*(0.25+event.motion.w*0.75)+top*height*0.4;
        }
        pos=vec3<f32>(center+radial*radius+event.motion.xy*min(age,0.3)*0.05,event.position.z+0.008+top*height);
        life=smoothstep(0.0,0.025,age)*smoothstep(0.0,select(0.035,0.012,footfall),height);
        if(age<0.0 || !water_fx_on(64u)){life=0.0;}
        var sheet:WaterParticleOut;
        sheet.clip=frame.view_proj*vec4<f32>(pos,1.0);sheet.world=pos;sheet.uv=vec2<f32>(across,corner.y);
        sheet.life=life;sheet.kind=4u;sheet.level=event.params.z;
        sheet.normal=normalize(vec3<f32>(radial,-top*1.3));
        return sheet;
    }
    if(vertex>=6u){size=0.0;elongation=0.0;}
    let projected=vec2<f32>(dot(velocity,frame.cam_right.xyz),dot(velocity,frame.cam_up.xyz));
    let along=normalize(projected+vec2<f32>(0.00001,0.001));
    let across=vec2<f32>(along.y,-along.x);
    let offset=across*corner.x*size+along*corner.y*(size+elongation);
    pos+=frame.cam_right.xyz*offset.x+frame.cam_up.xyz*offset.y;
    var out: WaterParticleOut; out.clip=frame.view_proj*vec4<f32>(pos,1.0);out.world=pos;out.uv=corner;
    out.life=life;out.kind=select(select(0u,3u,entry),1u,bubble);out.level=event.params.z;out.normal=vec3<f32>(0.0,0.0,1.0);
    return out;
}
fn water_particle_color(in: WaterParticleOut) -> vec4<f32> {
    if(in.kind==2u || in.kind==4u) {
        let top=in.uv.y*0.5+0.5;
        let ragged=water_fx_noise(in.world.xy*7.0+vec2<f32>(in.level,top*3.0));
        let fine=water_fx_noise(in.world.xy*19.0+top*2.0);
        let holes=smoothstep(0.14+top*0.43,0.30+top*0.43,ragged*0.7+fine*0.3);
        let edge=smoothstep(0.72,0.98,top)*(0.55+fine*0.45);
        let view=normalize(frame.camera_pos.xyz-in.world);
        let normal=normalize(in.normal+vec3<f32>((ragged-0.5)*0.12,(fine-0.5)*0.12,0.0));
        let fresnel=0.02037+0.97963*pow(1.0-abs(dot(normal,view)),5.0);
        var alpha=(0.22+fresnel*0.28+edge*0.32)*holes*in.life;
        if(in.life<=0.001 || alpha<0.005){discard;}
        let uv=clamp(screen_uv(in.clip.xy)+vec2<f32>(dot(normal,frame.cam_right.xyz),-dot(normal,frame.cam_up.xyz))*0.006*in.life,vec2<f32>(0.001),vec2<f32>(0.999));
        let transmitted=textureSampleLevel(scene_tex,lin_clamp,uv,0.0).rgb;
        let reflection=reflect(-view,normal);
        let reflected=sky_color(vec3<f32>(reflection.xy,abs(reflection.z)));
        let light=frame.sky_horizon.rgb*0.4+frame.sun_color.rgb*max(frame.sun_dir.z,0.0)*0.4*cloud_direct_visibility(in.world,frame.sun_dir.xyz);
        let color=mix(transmitted*0.94,reflected,fresnel*0.7)+light*(0.04+edge*select(0.42,0.65,in.kind==4u));
        let depth=scene_depth_at(screen_uv(in.clip.xy));
        if(depth>0.0) {
            let behind=world_from_depth(screen_uv(in.clip.xy),depth);
            alpha*=clamp((distance(behind,frame.camera_pos.xyz)-distance(in.world,frame.camera_pos.xyz))/0.12,0.0,1.0);
        }
        return vec4<f32>(apply_fog(color,in.world)*alpha,alpha);
    }
    let radius=length(in.uv); if(radius>1.0 || in.life<=0.001){discard;}
    var alpha=(1.0-smoothstep(0.2,1.0,radius))*0.4;
    if(in.kind==1u){alpha=exp(-pow((radius-0.8)*14.0,2.0))*0.3+exp(-length(in.uv-vec2<f32>(-0.25,0.3))*18.0)*0.1;}
    let depth=scene_depth_at(screen_uv(in.clip.xy));
    if(depth>0.0){let behind=world_from_depth(screen_uv(in.clip.xy),depth);alpha*=clamp((distance(behind,frame.camera_pos.xyz)-distance(in.world,frame.camera_pos.xyz))/0.15,0.0,1.0);}
    let sphere=normalize(vec3<f32>(in.uv,sqrt(max(1.0-radius*radius,0.001))));
    let normal=frame.cam_right.xyz*sphere.x+frame.cam_up.xyz*sphere.y+normalize(frame.camera_pos.xyz-in.world)*sphere.z;
    let reflected=sky_color(reflect(normalize(in.world-frame.camera_pos.xyz),normal));
    let sun=pow(max(dot(reflect(-normalize(frame.sun_dir.xyz),normal),normalize(frame.camera_pos.xyz-in.world)),0.0),64.0);
    let direct=frame.sun_color.rgb*cloud_direct_visibility(in.world,frame.sun_dir.xyz);
    var lighting=reflected*0.35+direct*sun*0.5+frame.sky_horizon.rgb*0.15;
    if(in.kind==3u){lighting+=frame.sky_horizon.rgb*0.32+direct*0.12;alpha*=1.3;}
    alpha*=in.life;
    return vec4<f32>(apply_fog(lighting,in.world)*alpha,alpha);
}
@fragment
fn fs_water_particle(in: WaterParticleOut) -> @location(0) vec4<f32> {
    if(!camera_underwater() && in.world.z<in.level){discard;}
    return water_particle_color(in);
}
@fragment
fn fs_water_particle_under(in: WaterParticleOut) -> @location(0) vec4<f32> {
    if(camera_underwater() || in.world.z>=in.level){discard;}
    return water_particle_color(in);
}

// The atlas normally follows the only illuminating body. During twilight a
// separately aimed moon can have a glint before it acquires the shadow map.
// Keep a single copy of the disk integrator in the compiled water material.
fn water_cloud_visibilities(origin: vec3<f32>, secondary: bool, secondary_solar: bool) -> vec2<f32> {
    var visible = vec2<f32>(1.0);
    if (!cloud_layer_enabled()) { return visible; }
    let count = select(1u, 2u, secondary);
    for (var i = 0u; i < count; i++) {
        if (i > 0u || frame.sun_color.w >= 0.0) {
            let solar = select(frame.sun_color.w == 1.0, secondary_solar, i > 0u);
            visible[i] = cloud_body_visibility(origin, solar);
        }
    }
    return visible;
}

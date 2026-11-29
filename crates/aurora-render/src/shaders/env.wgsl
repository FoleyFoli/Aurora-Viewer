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

// Texel of a heavenly body's texture in direction `dir`, as stored: rgb in the
// texture's sRGB, not premultiplied, a its alpha (0 outside the quad).
// `radius` is LLHeavenBody's disc radius (SUN_DISK_RADIUS 0.5, the moon 0.9
// of it). LLVOSky::updateHeavenlyBodyGeometry lays the quad at
// HEAVENLY_BODY_DIST with half sides HEAVENLY_BODY_DIST x 0.1 x radius x
// scale, wider and taller towards the horizon: as tangents, 0.1 x radius x
// scale x (1 + 0.3 (1 - z)) across and (1 + 0.2 (1 - z)) up.
fn body_disc(dir: vec3<f32>, body: vec3<f32>, radius: f32, scale: f32, slot: u32) -> vec4<f32> {
    let b = normalize(body);
    let low = 1.0 - b.z;
    let half_size = vec2<f32>(1.0 + low * 0.3, 1.0 + low * 0.2) * (0.1 * radius * scale);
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
    return sample_tex_level(slot, uv, 0.0);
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
    if (frame.studio_aurora[0].w > 0.0) {
        let c = studio_sky_color(d);
        return c + sky_stars(d, c, foot) * smoothstep(0.01, 0.08, d.z);
    }
    let a = atmos_eval(d, false);
    let haze = clamp(a.color*2.0, vec3f(0.0), vec3f(5.0));
    let clear = clamp((a.color + sky_rainbow(a.light_dot) + sky_halo(a.light_dot))*2.0, vec3f(0.0), vec3f(5.0));
    var background = clear;
    var low_light = vec3f(0.0);
    var hidden = 0.0;
    let sun=normalize(frame.sky_sun.xyz);
    let limb=smoothstep(-0.001,0.001,d.z);
    let include_sun=!(frame.misc.w==3.0 && ocean_uses_filtered_sun());
    if (include_sun && frame.tex_slots.y!=0u && frame.sky_sun.w>0.0) {
        let s=body_disc(d,sun,0.5,frame.sky_sun.w,frame.tex_slots.y);
        let low=horizon_body_weight(sun.z);
        background=mix(background,s.rgb,s.a*(1.0-low));
        low_light+=s.rgb*horizon_sun_source(vec3f(1.0))*(6.0*s.a*limb*low);
        hidden=s.a;
    }
    if(frame.tex_slots.z!=0u && frame.sky_moon.w>0.0){
        let moon=normalize(frame.sky_moon.xyz);
        let m=body_disc(d,moon,0.45,frame.sky_moon.w,frame.tex_slots.z);
        if (m.a>2.0/255.0) {
            let low=horizon_body_weight(moon.z);
            let fade=select(1.0,clamp(moon.z*moon.z*4.0,0.0,1.0),moon.z>0.0);
            background=mix(background,m.rgb*frame.sky_misc.z,m.a*fade*(1.0-low));
            low_light+=m.rgb*horizon_disc_source(moon.z)*(frame.sky_misc.z*2.0*limb*low);
            hidden=1.0;
        }
    }
    // A cloud at the horizon may approach the colour of the haze while it
    // still hides the disk completely. Keep the foreground colour independent
    // of the fraction of celestial light transmitted. Volumetric clouds are
    // composited in their own pass.
    var layer: SkyCloudLayer;
    layer.transmission=1.0;
    if(frame.features.w==0u){layer=sky_cloud_layer_at(frame.camera_pos.xyz,d,foot.across,foot.down);}
    let c=mix(haze,layer.color,layer.opacity)+(background-haze)*layer.transmission;
    var col=srgb_to_linear(max(c,vec3f(0.0)))*frame.sky_cloud_pd2.w;
    col+=(sky_stars(d,col,foot)*(1.0-hidden)+aurora_sky(d)+low_light)*layer.transmission;
    if(include_sun && frame.tex_slots.y==0u && frame.sky_sun.w>0.0) {
        let disk=smoothstep(0.99955,0.9997,dot(d,sun));
        col+=horizon_sun_source(frame.sun_color.rgb)*(disk*6.0*limb*layer.transmission);
    }
    return col;
}

// The volumetric clouds' weather map (clouds.rs), drawn when the sky's cloud
// parameters or the cloud texture change, never per frame. One tile of the
// map is one repeat of the cloud texture, as the Legacy layer's `alpha1`
// (sky_clouds) cuts its coverage from it: the same two taps (the texture,
// and the texture 16 times smaller as detail), the same cover shift from
// `cloud_shadow`. The scroll and the placement are applied by the trace.
// R: coverage, G: the share of the continuous sheet (0 for heaps, 1 for an
// overcast sky; the trace closes the sheet's gaps with it), B: the detail
// tap, which varies the cloud tops, A: unused.
const CLOUD_WEATHER_SIZE: f32 = 512.0;
const HEAP_KNEE: f32 = 0.4;
const HEAP_SLOPE: f32 = 0.2;

@fragment
fn fs_cloud_weather(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    if (frame.tex_slots.x == 0u) {
        return vec4<f32>(0.0);
    }
    let uv = pos.xy / CLOUD_WEATHER_SIZE;
    let pd2 = frame.sky_cloud_pd2.xyz;
    let density = 2.0 * (frame.sky_sunlight.w - 0.25);
    let n1 = cloud_noise(uv,0.0) - 0.5;
    let detail = cloud_noise(uv * 8.0,0.0);
    let fine = n1 + (detail - 0.5) * pd2.z * 0.35;
    let wc0 = smoothstep(-0.05, 0.45, fine + density);
    // Two coverage channels (Haggstrom 2018): separate heaps from `wc0`, and
    // as the sky's cover passes one half a continuous sheet `wc1` whose own
    // light and dark patches (thin and thick places) give it structure.
    let gc = smoothstep(0.0, 1.0, saturate((frame.sky_sunlight.w - 0.1) / 0.56));
    let wc1 = 0.55 + 0.45 * smoothstep(-0.25, 0.25, fine);
    let sheet = saturate((gc - 0.5) * 2.0);
    // Until the sheet takes over the heaps never close up: above HEAP_KNEE
    // their cover rises at a fifth of the pace and tops out at 0.52 (a full
    // cover makes a slab of them), the gaps stay and fair heaps are untouched.
    let heaps = mix(min(wc0, HEAP_KNEE) + max(wc0 - HEAP_KNEE, 0.0) * HEAP_SLOPE, wc0, sheet);
    return vec4<f32>(mix(heaps, wc1, sheet), sheet, detail, 0.0);
}

fn lattice_gradient(i: vec3<f32>) -> vec3<f32> {
    let h = pcg3(vec3<u32>(vec3<i32>(i) + vec3<i32>(4096)));
    return normalize(vec3<f32>(h & vec3<u32>(0xffffu)) / 32767.5 - 1.0 + vec3<f32>(1e-4));
}

fn corner(i: vec3<f32>, f: vec3<f32>, o: vec3<f32>) -> f32 {
    return dot(lattice_gradient(i + o), f - o);
}

// Gradient noise in 0..1, quintic fade: no facets along the lattice. The
// northern lights' folds and rays (the Milky Way, which it was written for,
// is a texture now).
fn gradient_noise(p: vec3<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let x00 = mix(corner(i, f, vec3<f32>(0.0, 0.0, 0.0)), corner(i, f, vec3<f32>(1.0, 0.0, 0.0)), u.x);
    let x10 = mix(corner(i, f, vec3<f32>(0.0, 1.0, 0.0)), corner(i, f, vec3<f32>(1.0, 1.0, 0.0)), u.x);
    let x01 = mix(corner(i, f, vec3<f32>(0.0, 0.0, 1.0)), corner(i, f, vec3<f32>(1.0, 0.0, 1.0)), u.x);
    let x11 = mix(corner(i, f, vec3<f32>(0.0, 1.0, 1.0)), corner(i, f, vec3<f32>(1.0, 1.0, 1.0)), u.x);
    let n = mix(mix(x00, x10, u.y), mix(x01, x11, u.y), u.z);
    return clamp(0.5 + 0.75 * n, 0.0, 1.0);
}

// Aurora Weather: the aurora (northern lights), at night. Curtains of light
// stand in a layer high over a flat sky, from their foot (height 1) to their
// top (3.5), along a line that folds and drifts, `dist` away toward their
// heading so that their foot is seen at the height chosen (5° to 80° up).
// The view is marched through the stretch of the layer where it can meet
// the curtain (16 steps at High, fewer at a lower Weather quality,
// jittered): each step adds the sheet it passes, thin, streaked with rays
// that flicker; green at the foot, violet or red toward the top
// (frame.aurora.w). Seen through more of the layer near the horizon, it
// brightens there, as a real one does.
fn aurora_sky(d: vec3<f32>) -> vec3<f32> {
    let a = frame.aurora;
    if (a.x <= 0.001 || d.z <= 0.005) { return vec3<f32>(0.0); }
    // night only: from the sun a little under the horizon
    let night = 1.0 - smoothstep(-0.2, 0.0, normalize(frame.sky_sun.xyz).z);
    if (night <= 0.0) { return vec3<f32>(0.0); }
    let t = frame.camera_pos.w;
    let toward = vec2<f32>(sin(a.y), cos(a.y));
    let side = vec2<f32>(toward.y, -toward.x);
    let elev = mix(0.09, 1.4, clamp(a.z, 0.0, 1.0));
    let dist = 1.0 / tan(elev);
    let green = vec3<f32>(0.12, 1.0, 0.38);
    var top = green * vec3<f32>(0.7, 0.8, 1.2);
    if (a.w > 1.5) {
        top = vec3<f32>(1.0, 0.12, 0.22);
    } else if (a.w > 0.5) {
        top = vec3<f32>(0.55, 0.2, 1.0);
    }
    // the view meets the curtain's line where it is `dist` (give or take
    // its folds) toward the heading: the march spans only that stretch
    let k = dot(d.xy, toward) / d.z;
    if (k <= 0.02) { return vec3<f32>(0.0); }
    let swing = 0.4 + 0.15 * dist;
    let reach = 1.6 * swing + 0.3;
    let h0 = max(1.0, (dist - reach) / k);
    let h1 = min(3.5, (dist + reach) / k);
    if (h1 <= h0) { return vec3<f32>(0.0); }
    // 16 steps at High, 10 at Medium, 6 at Low (the Weather quality)
    let steps = select(select(16, 10, rain_quality() == 1), 6, rain_quality() <= 0);
    let dh = (h1 - h0) / f32(steps);
    let jitter = fract(sin(dot(d.xy * 400.0, vec2<f32>(12.9898, 78.233))) * 43758.5453);
    var col = vec3<f32>(0.0);
    for (var i = 0; i < steps; i++) {
        let h = h0 + (f32(i) + jitter) * dh;
        let p = d.xy * (h / d.z);
        let u = dot(p, side);
        let v = dot(p, toward);
        // the curtain's line: broad folds and smaller kinks, drifting
        let fold = (gradient_noise(vec3<f32>(u * 0.3, 0.0, t * 0.015)) - 0.5) * 2.4
            + (gradient_noise(vec3<f32>(u * 1.2, 4.0, t * 0.04)) - 0.5) * 0.7;
        let across = v - dist - fold * swing;
        let width = 0.06 + 0.03 * h;
        if (abs(across) > width * 3.5) { continue; }
        let sheet = exp(-across * across / (width * width));
        // its rays: streaks up the curtain, flickering
        let rays = 0.3 + 0.7 * gradient_noise(vec3<f32>(u * 7.0, 9.0, t * 0.3));
        // a sharp foot, fading toward the top
        let rise = smoothstep(1.0, 1.12, h) * exp(-(h - 1.0) * 0.8);
        // so far along it, around its heading
        let span = exp(-u * u / (dist * dist * 6.0 + 16.0));
        col += sheet * rays * rise * span * dh * mix(green, top, smoothstep(1.4, 3.0, h));
    }
    // seen through more of the layer the lower the view (to a limit)
    let path = min(1.0 / d.z, 8.0);
    let horizon = smoothstep(0.005, 0.06, d.z);
    return col * path * a.x * night * horizon * 1.5;
}

// The lightning lights the clouds where it struck: brightest toward it, at
// the height of the cloud base seen from here (low for a far strike, high
// for a near one), spreading over the sky, a faint flash all round.
fn lightning_glow(dir: vec3<f32>) -> vec3<f32> {
    let l = frame.lightning;
    if (l.w <= 0.001) { return vec3<f32>(0.0); }
    let flat_len = length(dir.xy);
    let toward = select(0.0, max(dot(dir.xy / max(flat_len, 1e-4), l.xy), 0.0), flat_len > 1e-4);
    let around = pow(toward, 3.0);
    // (squared by hand: pow of a negative base is undefined in SPIR-V and MSL)
    let dz = (dir.z - l.z) / 0.3;
    let height = exp(-dz * dz);
    let above = smoothstep(-0.05, 0.08, dir.z);
    return vec3<f32>(0.78, 0.82, 1.0) * l.w * above * (around * height * 1.6 + 0.15);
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
    col += lightning_glow(dir);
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
    let ramp_loc = tex_loc.values[6u];
    let uv = vec2<f32>(c, 1.0 - noise);
    let gx = dx * vec2<f32>(1.0, -1.0);
    let gy = dy * vec2<f32>(1.0, -1.0);
    let a = textureSampleGrad(tex_pages[texture_page_index(ramp_loc)], clamp_sampler, uv, ramp_loc & 0xffffu, gx, gy).r;
    let b = textureSampleGrad(tex_pages[texture_page_index(ramp_loc)], clamp_sampler, uv - vec2<f32>(2.0, 0.0), ramp_loc & 0xffffu, gx, gy).r;
    let f = textureSampleGrad(tex_pages[texture_page_index(ramp_loc)], clamp_sampler, uv - vec2<f32>(1.0, 0.0), ramp_loc & 0xffffu, gx, gy).r;
    return vec4<f32>(f * a, f * (1.0 - a), (1.0 - f) * b, (1.0 - f) * (1.0 - b));
}

fn terrain_mix_weights(in: TerrainPbrOut, dx: vec3<f32>, dy: vec3<f32>, blend_dx: vec2<f32>, blend_dy: vec2<f32>, clamp_sampler: sampler) -> vec4<f32> {
    let rec = records[in.record];
    if (rec.flags.z != 0u) {
        // LLTerrainPaintMap stores slots 2..4 in linear RGB; slot 1 is the
        // remainder. No height/noise threshold is applied to a paintmap.
        let slot = rec.flags.z;
        let loc = tex_loc.values[slot];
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
        var other = max(textureSampleGrad(tex_pages[texture_page_index(loc)], clamp_sampler, uv, loc & 0xffffu, gx, gy).rgb, vec3<f32>(0.0));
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
    let loc = tex_loc.values[slot];
    return textureSampleGrad(tex_pages[texture_page_index(loc)], tex_sampler, uv, loc & 0xffffu, dx, dy);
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
    // Terrain vertices already carry the continuous heightfield normal. Using
    // a triangle derivative here makes the wet footprint jump at its diagonal.
    let wash=shore_surface_sample(in.world_pos,n,&receiving);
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
        wet_light=(sky_color(reflect(-v,n))*fresnel*0.25+frame.sun_color.rgb*sun_glass*cloud*min(glint,2.0)*select(sh, shadow_lift(sh), is_classic_sky()))*wet;
    }
    if (is_classic_sky()) {
        let a = ll_surface_atmos(in.world_pos - frame.camera_pos.xyz);
        // (ll_classic_diffuse, its local lights kept aside for water_scene_lit;
        // a classic sky's `sh` is not lifted: `sun_shadow` leaves that to
        // `classic_shadowed`, so the caustics lift it here)
        let local = ll_local_diffuse(albedo, n, in.world_pos, in.clip.xy);
        let lit = ll_classic_sun_ambient(albedo, n, sh, cloud, in.clip.xy, a) * ll_final_scale() + local + wet_light + albedo*water_caustic_light(in.world_pos,n)*shadow_lift(sh)*cloud;
        let hazed=ll_haze(shore_surface_color(lit,in.world_pos,n,v,sh*cloud,wash,dx,dy),a);
        var color=water_scene_lit(hazed,local*a.atten,in.world_pos);
        color=apply_receiver_fog(color,in.world_pos,true);
        return light_tiles_checked(debug_view(color, in.world_pos, n, dist, in.clip.xy), in.world_pos, in.clip.xy);
    }
    let col = shade_pbr(albedo, 0.0, mix(0.92,0.4,wet), 1.0, n, v, in.world_pos, sh, cloud, in.clip.xy, true) + wet_light + albedo*water_caustic_light(in.world_pos,n)*sh*cloud;
    let washed=shore_surface_color(col,in.world_pos,n,v,sh*cloud,wash,dx,dy);
    return light_tiles_checked(debug_view(apply_fog(water_scene_lit(washed, shade_pbr_local, in.world_pos), in.world_pos), in.world_pos, n, dist, in.clip.xy), in.world_pos, in.clip.xy);
}

fn terrain_pbr_shaded(in: TerrainPbrOut) -> Shaded {
    let dx = dpdx(in.region_pos);
    let dy = dpdy(in.region_pos);
    let blend_dx = dpdx(vec2<f32>(in.comp, in.blend_noise));
    let blend_dy = dpdy(vec2<f32>(in.comp, in.blend_noise));
    let geo = normalize(in.normal);
    let surface_dx=dpdx(in.world_pos);let surface_dy=dpdy(in.world_pos);
    let wash=shore_surface_wash(in.world_pos,geo);
    let material = terrain_material(in, dx, dy, blend_dx, blend_dy, false, lin_clamp);
    surface_occlusion = normal_map_occlusion(geo, material.normal, in.world_pos, 1.0 / in.clip.w);
    screen_share = 1.0;
    contact_share = 1.0;
    // The shading only on the branch that keeps the fragment, the discard on
    // the other (see fs_terrain). `!(a < cutoff)` keeps a NaN alpha, as before.
    var out: Shaded;
    if (!(material.color.a < material.cutoff)) {
        let n = material.normal;
        let v = normalize(frame.camera_pos.xyz - in.world_pos);
        let dist = distance(in.world_pos, frame.camera_pos.xyz);
        let sh = sun_shadow(in.world_pos, geo, dist, in.clip.xy);
        let cloud=cloud_direct_visibility(in.world_pos,frame.sun_dir.xyz);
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
            let local = ll_classic_pbr_local(material.color.rgb, metal, rough, n, v, in.world_pos, in.clip.xy);
            color = (ll_classic_pbr(material.color.rgb, metal, rough, ao, n, v, in.world_pos, sh, cloud, in.clip.xy, a)
                + emissive) * ll_final_scale() + local;
            // (the caustics lift the classic sky's shadow themselves, as above)
            color += material.color.rgb * water_caustic_light(in.world_pos,n)*shadow_lift(sh)*cloud;
            color = ll_haze(shore_surface_color(color,in.world_pos,geo,v,sh*cloud,wash,surface_dx,surface_dy),a);
            color = apply_receiver_fog(water_scene_lit(color,(local+emissive*ll_final_scale())*a.atten,in.world_pos),in.world_pos,true);
        } else {
            color = shade_pbr(material.color.rgb, metal, rough, ao, n, v, in.world_pos, sh, cloud, in.clip.xy, false) + emissive;
            let own = shade_pbr_local + emissive;
            color += material.color.rgb * water_caustic_light(in.world_pos, n) * sh*cloud;
            color=shore_surface_color(color,in.world_pos,geo,v,sh*cloud,wash,surface_dx,surface_dy);
            color = apply_fog(water_scene_lit(color, own, in.world_pos), in.world_pos);
        }
        color = debug_view(color, in.world_pos, n, dist, in.clip.xy);
        out = Shaded(vec4<f32>(light_tiles_checked(color, in.world_pos, in.clip.xy), 1.0), n, rough, metal);
    } else {
        discard;
    }
    return out;
}

fn shore_face_normal(dx:vec3<f32>,dy:vec3<f32>,reference:vec3<f32>)->vec3<f32> {
    let face=cross(dx,dy);
    let n=face*inverseSqrt(max(dot(face,face),1e-20));
    return select(-n,n,dot(n,reference)>=0.0);
}

struct ShoreResidue {
    rock_foam:f32,
    foam:f32, wetness:f32, sheen:f32, high_distance:f32, high_age:f32, art_width:f32, drainage_length:f32, offshore:vec2f,
    art_beat:vec2f,
}

fn shore_surface_wash(pos:vec3<f32>,geo:vec3<f32>)->ShoreResidue {
    var receiving:f32;
    return shore_surface_sample(pos,geo,&receiving);
}

// Land-material ownership is stored per survey post. Interpolate the flag
// on this plane so a partially surveyed terrace cannot expose a square
// boundary in the underlying wet-ground darkening.
fn shore_terrace_cover(q:vec2f,level:f32,side:i32)->f32 {
    let pos=clamp(q-0.5,vec2f(0.0),vec2f(f32(side-1)));
    let first=vec2i(floor(pos));let f=fract(pos);
    var cover=0.0;var eligible=0.0;
    for(var y=0i;y<2;y++){for(var x=0i;x<2;x++){
        let c=min(first+vec2i(x,y),vec2i(side-1));
        let post=textureLoad(water_ground,c+vec2i(0,65),0);
        let w=select(1.0-f.x,f.x,x==1)*select(1.0-f.y,f.y,y==1);
        // A higher inland post has no legacy wet material above 45 cm.
        // It cannot make the last part of a surveyed dry terrace wet again.
        if(post.y==level && post.x-level>0.45){continue;}
        eligible+=w;
        if(post.y==level && (u32(post.w)&SHORE_NATIVE_DRY)!=0u){
            let edge=f32(min(min(c.x,c.y),side-1-max(c.x,c.y)));
            cover+=w*smoothstep(0.0,3.0,edge);
        }
    }}
    return clamp(cover/max(eligible,1e-8),0.0,1.0);
}

// A rigid shore receiver can have a vertical side even when its top and
// adjacent triangles seeded the chart. Reuse the incoming height history,
// then require a newly exposed point on a face looking into the water.
fn shore_rock_retention(coast:ShorewardWave,height:f32,slope:f32,face:vec3f)->vec3f {
    let steep=smoothstep(0.34,0.75,slope);
    let gradient=coast.distance_gradient;
    let toward_sea=gradient/max(length(gradient),0.001);
    // Connected waterline geometry provides the outward direction on a side
    // face even where the broad bank normal is ninety degrees away.
    let normal=mix(toward_sea,coast.corner.yz,coast.corner.x);
    let facing=dot(face.xy,normal)/max(length(face.xy)*length(normal),0.0001);
    let measured=smoothstep(0.30,0.86,coast.corner.x);
    let terrain_range=1.0-smoothstep(0.8,3.0,abs(coast.distance));
    let wall_range=1.0-smoothstep(6.0,8.0,abs(coast.distance));
    let support=steep*max(smoothstep(0.12,0.55,length(gradient)),coast.corner.x)
        *smoothstep(0.22,0.74,facing)*mix(terrain_range,wall_range,measured);
    if(support<=0.0 || coast.weight.x<=0.0){return vec3f(0.0);}
    // A measured wall intercepts the local wave at the rock itself. Move
    // only the beach-domain test to the actual contact; phase, amplitude and
    // attenuated water height still come from this point on the drawn wave.
    var contact=coast;
    contact.distance=mix(coast.distance,0.0,measured);
    let history=shore_runup(contact,height,0.34);
    let rms=0.0615*coast.strength*coast.weight.x*coast.transmission.x;
    let reached=smoothstep(-0.001,0.005,history.high_mark-height);
    let alive=(1.0-smoothstep(0.5,5.5,history.high_age))*smoothstep(0.0005,0.004,rms);
    let recent=support*reached*alive*history.wetness*(1.0-history.coverage);
    let above_sheet=height-coast.surface.x*coast.weight.x;
    let rim=smoothstep(-0.002,0.012,above_sheet)*(1.0-smoothstep(0.020,0.095,above_sheet));
    let bubbles=recent*rim*smoothstep(0.012,0.080,history.high_mark)*smoothstep(0.003,0.018,rms);
    return vec3f(0.80*recent,recent,bubbles);
}

fn shore_surface_sample(pos:vec3<f32>,geo:vec3<f32>,receiving:ptr<function,f32>)->ShoreResidue {
    var dry:ShoreResidue;
    *receiving=0.0;
    if(!water_fx_on(16384u) || dot(geo,geo)<0.50 || geo.z< -0.20){return dry;}
    // The probe and planar captures keep a stable ground material. They
    // must not bake the transient foam or consult the main-view cutout.
    if(in_reflection_pass()){return dry;}
    let area=textureLoad(water_ground,vec2<i32>(0,64),0);
    let local=pos.xy-area.xy;
    if(area.w<=0.0 || area.z<=0.0 || any(local<vec2<f32>(0.0)) || any(local>=vec2<f32>(area.z))){return dry;}
    // Use the plane key of this region, including beyond the smaller contact
    // bed. Never interpolate the water heights of neighbouring simulators.
    let side=i32(textureDimensions(water_ground).x);
    let q=local*(f32(side)/area.z);
    let cell=vec2i(floor(q));
    let local_cell=textureLoad(water_ground,cell+vec2<i32>(0,65),0);
    let level=local_cell.y;
    let height_above=pos.z-level;
    let family=water_fx.wave_frame.macro_wave;
    if(height_above<=-0.22 || height_above>max(0.45,0.72*family.state.y) || family.state.y<=0.0){return dry;}
    if(water_excluded(pos)){return dry;}
    let packed=u32(local_cell.w)&~SHORE_NATIVE_DRY;
    let slope=length(geo.xy)/max(geo.z,0.005);
    let land=smoothstep(-0.22,-0.025,height_above);
    if(water_fx_on(1024u)){
        *receiving=land*area.w*shore_terrace_cover(q,level,side)*(1.0-smoothstep(0.34,0.75,slope));
    }
    // A surveyed dry terrace can own the legacy wet band far beyond the
    // 3x3 wave filter. It receives a water film only if a crest reaches it.
    let nearest=64.0-f32(packed>>8u)/128.0;
    // A missing nearest post can still have supported neighbors in the
    // quadratic shore chart; let its continuous confidence determine residue.
    if((packed&255u)>0u && (nearest>12.0 || nearest< -16.0)){return dry;}
    let coast=shoreward_directed_chart(water_ground,area,pos.xy,level,family.state.xy,water_fx.caustic_center.z,shore_approach(family.rotations,family.state));
    *receiving=max(*receiving,land*shore_wash_domain(coast,slope));
    if(!water_fx_on(2u) && !water_fx_on(1024u)){return dry;}
    let wash=shore_runup(coast,height_above,slope);
    let rms=0.0615*coast.strength*coast.weight.x*coast.transmission.x;
    let exposed=land*(1.0-wash.coverage);
    let reached=smoothstep(-0.002,0.004,wash.high_mark-height_above);
    let recent=reached*(1.0-smoothstep(1.0,6.0,wash.high_age))*wash.wetness;
    var result:ShoreResidue;
    result.wetness=land*wash.wetness;
    if(family.state.x<0.0 && family.state.w>=1.0){return result;}
    result.sheen=exposed*recent*smoothstep(0.00035,0.0026,rms);
    result.foam=max(land*wash.foam,0.30*result.sheen);
    result.high_distance=(wash.high_mark-height_above)/max(slope,0.022);
    result.art_width=clamp(0.095+0.12*smoothstep(0.0015,0.019,rms)+0.42*rms/max(slope,0.032),0.095,0.52);
    result.high_age=wash.high_age;
    result.art_beat=shore_art_phase(coast.phase,wash.high_age);
    // A broad, gentle beach holds ribbons along the last swash excursion.
    // Its length comes from the previous measured crest above still water.
    result.drainage_length=(1.0-smoothstep(0.035,0.105,slope))*
        min(max(wash.high_mark,0.0)/max(slope,0.022),3.5);
    result.offshore=coast.distance_gradient/max(length(coast.distance_gradient),0.001);
    // The ocean has sole ownership of live water color, depth, normals and
    // reflections. Opaque terrain and meshes contribute stranded residue only.
    if(slope>0.34){
        let rock=land*shore_rock_retention(coast,height_above,slope,geo);
        if(water_fx_on(1024u)){
            result.wetness=max(result.wetness,rock.x);
            result.sheen=max(result.sheen,rock.y);
        }
        if(water_fx_on(2u)){result.rock_foam=rock.z;}
    }
    return result;
}

// Project small surviving pieces of the gathered lip at the previous turn.
// The UV chart is glued to the bank while the water-side return pulls away.
fn shore_deposit_coverage(pos:vec3f,wash:ShoreResidue,dx:vec2f,dy:vec2f)->f32 {
    if(wash.foam<=0.001){return 0.0;}
    // Fresh fragments keep their cores after run-up. The stored lifetime
    // breaks them apart while the bank drains through the existing run-up history.
    let age=0.32+0.45*smoothstep(0.0,5.5,wash.high_age);
    let pieces=shore_stamped_film(pos.xy,wash.offshore,wash.high_distance,wash.art_width,age,false,dx,dy,wash.art_beat);
    var cover=0.82*pieces;
    if(wash.drainage_length>0.30){
        // Only ground that was recently inundated can own these remnants.
        // Keep their UVs on the bank while the active return moves downhill.
        let drain_age=0.15+0.34*smoothstep(0.0,5.5,wash.high_age);
        let ribbons=shore_stamped_film(pos.xy,wash.offshore,wash.high_distance-0.10*wash.art_width,
            wash.art_width+wash.drainage_length,drain_age,true,dx,dy,wash.art_beat);
        cover=max(cover,ribbons*smoothstep(0.30,1.0,wash.drainage_length));
    }
    return cover*sqrt(clamp(wash.foam,0.0,1.0));
}

// Drained sand retains its own lighting and material. Darken wet grains;
// a spent strand stays on the ground after moving surface foam has left.
fn shore_surface_color(base:vec3<f32>,pos:vec3<f32>,geo:vec3<f32>,view:vec3<f32>,shadow:f32,wash:ShoreResidue,dx:vec3<f32>,dy:vec3<f32>)->vec3<f32> {
    let moisture=select(0.0,wash.wetness,water_fx_on(1024u));
    var retained=moisture;
    var sheen=wash.sheen;
    var detail=vec4f(0.0);
    if((moisture>0.001 && sheen>0.001) || wash.rock_foam>0.001){
        let rock=1.0-smoothstep(0.80,0.95,geo.z);
        if(rock<1.0){detail=(1.0-rock)*shore_film_detail(pos.xy,wash.offshore,dx.xy,dy.xy);}
        if(rock>0.0){
            // On a cliff the cross-shore texture coordinate follows gravity.
            // Two fixed vertical charts avoid a seam at corners and keep
            // islands of wet grains attached to the same point on the rock.
            let across=smoothstep(-0.17,0.17,abs(geo.x)-abs(geo.y));
            if(across<1.0){detail+=rock*(1.0-across)*shore_film_axis(pos.xz,dx.xz,dy.xz);}
            if(across>0.0){detail+=rock*across*shore_film_axis(pos.yz,dx.yz,dy.yz);}
        }
        // The broad wet footprint comes from the past crest. Narrow drainage
        // channels retain a little more liquid as the exposed rock or sand dries.
        let drain=smoothstep(0.05,0.65,detail.g);
        retained*=mix(1.0,0.63+0.59*detail.r+0.27*drain,sheen);
        // Residual drops catch the sky along their menisci on draining ground.
        let beads=smoothstep(0.04,0.65,detail.b);
        sheen*=0.48+0.89*detail.r+0.72*drain+0.46*beads;
    }
    var damp=base*(1.0-0.24*retained);
    if(water_fx_on(1024u) && sheen>0.001){
        let nv=clamp(dot(geo,view),0.0,1.0);
        let fresnel=0.0204+0.9796*pow(1.0-nv,5.0);
        let sky=sky_color(reflect(-view,geo));
        damp=mix(damp,sky,0.38*fresnel*sheen);
    }
    if(!water_fx_on(2u)){return damp;}
    // Foam clings briefly in grain and rivulets on the vertical face.
    // Its sampled detail stays on the rock while the actual crest withdraws.
    let pockets=smoothstep(0.10,0.62,max(detail.g,0.80*detail.b))*mix(0.55,1.0,detail.r);
    let lace=max(shore_deposit_coverage(pos,wash,dx.xy,dy.xy),0.78*wash.rock_foam*pockets);
    if(lace<=0.0){return damp;}
    return mix(damp,ocean_film_light(geo,0.0,view,shadow),lace);
}

@fragment
fn fs_terrain(in: TerrainOut) -> @location(0) vec4<f32> {
    // The shading only on the branch that keeps the fragment, the discard
    // on the other: with the discard after it, Apple's shader compiler on
    // M3 and later (AGX G15/G16) aborts while emitting this pipeline.
    var out = vec4<f32>(0.0);
    if (!reflection_clip(in.world_pos)) {
        out = vec4<f32>(terrain_color(in), 1.0);
    } else {
        discard;
    }
    return out;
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
    let ep = curve_eye(vec4<f32>(in.world_pos - frame.eye.xyz, 1.0));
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

// Refined neighbors evaluate a shared edge at the lesser of their two tile
// detail levels. Using the physical edge midpoint and its half-tile extent
// gives both owners the same arithmetic as the camera crosses a cell face.
// Edges against the ordinary grid always use the original coarse chord.
fn ocean_refined_vertex(local:vec2f,parent:vec2f,tile:vec3f,eye:vec3f,edges:u32)->vec2f {
    var d=abs(tile+vec3f(4.0,4.0,0.0)-eye);
    if(local.x==0.0 || local.x==8.0){
        if((edges & select(1u,2u,local.x==8.0))==0u){return parent;}
        d.x=abs((tile.x+local.x)-eye.x)+4.0;
    }
    if(local.y==0.0 || local.y==8.0){
        if((edges & select(4u,8u,local.y==8.0))==0u){return parent;}
        d.y=abs((tile.y+local.y)-eye.y)+4.0;
    }
    return mix(parent,local,1.0-smoothstep(4.0,12.0,max(d.x,max(d.y,d.z))));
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
        source_xy=tile.xy+ocean_refined_vertex(in.pos.xy,in.uv,tile,frame.camera_pos.xyz,rec.flags.w>>20u);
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
        if((water_fx.counts.z & 3145728u)!=0u){
            wp.z+=fft_local_wave(wp.xy,native_level,water_wake_sample(wp.xy,native_level),false).z;
        }
    } else {
        wp = vec4<f32>(wp.xyz+wave*geometry*near,1.0);
    }
    var out: WaterOut;
    out.clip = world_clip(wp.xyz);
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
// The water fog a point of the scene copy already holds (apply_fog).
fn water_source_fog(source:vec3<f32>)->WaterFog {
    if(!water_fogs_source(source) && (!water_fx_on(2048u) || frame.curvature.w>0.5)){return WaterFog(vec3<f32>(0.0),vec3<f32>(1.0));}
    let column=water_receiver_column(source);
    var previous=WaterFog(vec3f(0.0),vec3f(1.0));
    if(column.y<1.0){previous=water_fog_view(source-frame.camera_pos.xyz,water_source_density());}
    return water_receiver_fog(source,frame.water_normal.w,column,previous,is_classic_sky());
}

// Rays cover the same 200 m at every quality, with finer steps at high quality.
// Missing/offscreen geometry falls back to the environment, as with water SSR.
fn water_scene_ray(origin:vec3<f32>,direction:vec3<f32>,level:f32,above:bool)->vec4<f32> {
    let steps=12u+water_fx.counts.w*6u;
    let growth=pow(2000.0,1.0/f32(steps));
    var t=0.1*growth;var previous=0.0;
    for(var i=0u;i<steps;i++) {
        let p=origin+direction*t;
        let clip=world_clip(p);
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
                    let c=world_clip(origin+direction*mid);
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
    let c=world_clip(bottom);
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
        // the capture is drawn on the curved planet: bend the point to find
        // it, and take the bend back from what its depth gives
        let clip=frame.water_air_vp*vec4<f32>(apply_curvature(point,frame.curvature),1.0);
        if(clip.w<=0.0001){return vec4<f32>(0.0);}
        uv=clip.xy/clip.w*vec2<f32>(0.5,-0.5)+0.5;
        if(any(uv<vec2<f32>(0.001)) || any(uv>vec2<f32>(0.999))){return vec4<f32>(0.0);}
        let size=vec2<i32>(textureDimensions(water_air_depth));
        let depth=textureLoad(water_air_depth,vec2<i32>(uv*vec2<f32>(size)),0);
        if(depth<=0.0){break;}
        let world=frame.water_air_inv_vp*vec4<f32>(uv*vec2<f32>(2.0,-2.0)+vec2<f32>(-1.0,1.0),depth,1.0);
        let source=remove_curvature(world.xyz/world.w,frame.curvature);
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
        let clip=world_clip(surface);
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

fn ocean_overlay_sample(slot:u32,uv:vec2f,scale:vec2f,dx:vec2f,dy:vec2f)->vec3f {
    let loc=tex_loc.values[slot];
    let sample=textureSampleGrad(tex_pages[texture_page_index(loc)],tex_sampler,uv,loc & 0xffffu,dx*scale,dy*scale);
    return sample.xyz*2.0-1.0;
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

// Fraction of this bilinear footprint actually covered by reflected geometry.
// Cleared reverse depth is sky. Never interpolate the depths themselves.
fn ocean_reflector_coverage(uv:vec2<f32>,level:f32)->f32 {
    let size=vec2<f32>(textureDimensions(water_refl_depth));
    if(any(size<=vec2<f32>(1.0)) || abs(level-frame.params.y)>0.001){return 0.0;}
    let depths=textureGather(water_refl_depth,lin_clamp,uv).wzxy;
    let mask=select(vec4<f32>(0.0),vec4<f32>(1.0),depths>vec4<f32>(0.0));
    let f=fract(uv*size-0.5);
    return mix(mix(mask.x,mask.y,f.x),mix(mask.z,mask.w,f.x),f.y);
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
            let clip_w=world_clip(source).w;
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

// EEP scroll offsets are constant across a pixel. Apply the derivative of
// the authored XY warp to the FFT mean-sheet footprint before scaling each
// layer. Only the sample coordinates follow the displaced mesh.
fn ocean_overlay_warp_axis(p:vec2f)->vec2f {
    return vec2f(1.0-0.48*sin(p.x*0.08),0.12*cos(p.y*0.02));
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

// Perspective footprint of a source-space pixel on the mean sheet. At
// water level the exact plane is singular. Regularize grazing incidence
// on near-level views so neighboring water triangles still sample the
// same ripple/roughness spectrum. The mesh is only an off-camera fallback.
fn ocean_optical_footprint(source:vec3<f32>,clip_w:f32,ray_dx:vec3<f32>,ray_dy:vec3<f32>,mesh:mat2x2<f32>)->mat2x2<f32>{
    if(clip_w<=0.0){return mesh;}
    let horizontal=length(source.xy);
    // A 0.7 degree floor near the eye; the 60 cm cap preserves the exact
    // ordinary projection at every distance once the eye is a metre up.
    let floor_z=clamp(0.012*horizontal,0.015,0.6);
    // A smooth maximum agrees exactly with the ordinary plane projection
    // outside this narrow band and has zero derivative at the lower bound.
    let blend=clamp((abs(source.z)-floor_z)/(0.5*floor_z),0.0,1.0);
    let magnitude=mix(floor_z,abs(source.z),blend*blend*(3.0-2.0*blend));
    let height=select(-magnitude,magnitude,source.z>0.0);
    let slope=source.xy/height;
    return mat2x2<f32>(clip_w*(ray_dx.xy-slope*ray_dx.z),
                       clip_w*(ray_dy.xy-slope*ray_dy.z));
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
// The last sheet of swash covers progressively less of the rough bank. Measure
// water-to-receiver separation perpendicular to the actual opaque bank face:
// eye-ray distance alone makes the band collapse at grazing view angles. Return
// the resulting water cover and the confidence that replaces the old ray fade.
fn ocean_bank_contact_coverage(to_water:vec3<f32>,receiver_cross:vec3<f32>,bed_depth:f32,
                               water_dx:vec3<f32>,water_dy:vec3<f32>)->vec2<f32> {
    let n2=dot(receiver_cross,receiver_cross);
    if(n2<=1e-16 || bed_depth>=0.75){return vec2<f32>(1.0,0.0);}
    let raw=receiver_cross*inverseSqrt(n2);
    let n=select(-raw,raw,raw.z>=0.0);
    let separation=dot(n,to_water);
    // Do not turn vertical walls, distant silhouettes or deep decks transparent.
    let bank=smoothstep(0.45,0.76,n.z)*(1.0-smoothstep(0.40,0.75,bed_depth));
    let near=1.0-smoothstep(2.0,4.0,length(to_water));
    // A derivative quad can tilt the reconstructed plane away from the water
    // at a silhouette. Fade its reliability across the signed error interval.
    let confidence=bank*near*smoothstep(-0.030,-0.004,separation);
    if(confidence<=0.0){return vec2<f32>(1.0,0.0);}
    let footprint=abs(dot(n,water_dx))+abs(dot(n,water_dy));
    let width=clamp(0.085+0.5*footprint,0.085,0.16);
    return vec2<f32>(1.0-confidence*(1.0-smoothstep(0.0,width,separation)),confidence);
}

// Refine the depth only when a nearby opaque slope faces the same wet side
// as the surveyed coastline. Extrapolate its tangent plane to the water XY:
// eye-ray length would make this depth depend on how low the camera is.
fn ocean_bank_depth_candidate(to_water:vec3f,receiver_cross:vec3f)->bool {
    let n2=dot(receiver_cross,receiver_cross);
    return dot(to_water,to_water)<12.25 && n2>1e-16 &&
        receiver_cross.z*receiver_cross.z>0.26*0.26*n2 && dot(receiver_cross.xy,receiver_cross.xy)>0.09*0.09*n2;
}

fn ocean_receiver_bank_depth(depth:f32,crest:f32,to_water:vec3f,receiver_cross:vec3f,
                             offshore:vec2f,distance_m:f32,trust:f32)->f32 {
    let n2=dot(receiver_cross,receiver_cross);
    if(n2<=1e-16){return depth;}
    let n=receiver_cross*select(-1.0,1.0,receiver_cross.z>=0.0)*inverseSqrt(n2);
    let h=length(n.xy);
    let g=length(offshore);
    let alignment=dot(n.xy,offshore)/max(h*g,1e-6);
    let face=smoothstep(0.26,0.55,n.z)*smoothstep(0.09,0.25,h);
    let contour=smoothstep(0.30,0.76,alignment)*smoothstep(0.12,0.55,g)
               *(1.0-smoothstep(2.0,7.0,abs(distance_m)));
    let gap=dot(n,to_water)/max(n.z,0.1);
    let close=smoothstep(-0.025,0.0,gap)*(1.0-smoothstep(0.24,0.55,gap))
             *(1.0-smoothstep(1.5,3.5,length(to_water)));
    let measured=max(gap-crest,0.0);
    return mix(depth,min(depth,measured),trust*face*contour*close);
}

// Geometric evidence for the terminal water sheet, independent of swash
// activity, chart coverage or foam. The same-position scene depth is a
// refraction receiver: thin layers can terminate against a cliff as well as
// a beach. In uncharted water a horizontal deck does not establish a bank.
fn shore_visible_contact(to_water:vec3f,receiver_cross:vec3f,receiver_span:f32,
                         ray_gap:f32,bed_depth:f32,water_dx:vec3f,water_dy:vec3f)->vec3f {
    let ray=length(to_water);
    let n2=dot(receiver_cross,receiver_cross);
    if(ray>=1.6 || ray_gap< -0.005 || n2<=1e-16){return vec3f(1.0,0.0,0.0);}
    let n=receiver_cross*inverseSqrt(n2);
    let slope=length(n.xy);
    let grade=smoothstep(0.012,0.07,slope);
    let known=1.0-smoothstep(0.40,0.75,bed_depth);
    let steep=smoothstep(0.48,0.96,slope);
    // A derivative quad straddling disconnected silhouettes can manufacture
    // any tangent plane. Limit confidence to a locally coherent footprint.
    let footprint=max(length(water_dx),length(water_dy));
    let reliability=1.0-smoothstep(0.12+2.0*footprint,0.44+3.0*footprint,receiver_span);
    let weight=max(grade,known)*reliability*(1.0-smoothstep(0.55,1.6,ray));
    let separation=abs(dot(to_water,n));
    let projected=abs(dot(n,water_dx))+abs(dot(n,water_dy));
    let width=mix(0.105,0.035,steep)+clamp(0.45*projected,0.0,0.035);
    return vec3f(separation/width,weight,steep);
}

// The nearest intersection of a continuous water height field is entered
// from the medium at the eye. A coarse face can turn away at a grazing
// crest; its winding cannot change which medium the viewer occupies.
// Independent water levels retain their local two-sided classification.
fn ocean_interface_below(eye_delta:vec3f,dx:vec3f,dy:vec3f,shared_plane:bool,eye_submerged:bool)->bool {
    if(shared_plane){return eye_submerged;}
    let face=cross(dx,dy);
    let up=select(-face,face,face.z>=0.0);
    return dot(eye_delta,up)<0.0;
}

fn water_pixel(in: WaterOut) -> vec4<f32> {
    // Actual raster triangle normal, evaluated before divergent discard paths.
    let water_dx=dpdx(in.world_pos);let water_dy=dpdy(in.world_pos);
    let compare_normal=ocean_compare_triangle_normal(water_dx,water_dy);
    if(water_excluded(in.world_pos)){discard;}
    if(water_fx_on(1u) || water_fx_on(16u)) {
        let depth=water_interface_depth(in.clip.w);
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

    // SL wave layers (big wave + two little waves) from the normal map
    var v = in.world_pos.xy;
    v.x += (cos(v.x * 0.08) + sin(v.y * 0.02)) * 6.0;
    let w1d = frame.water_waves.xy;
    let w2d = frame.water_waves.zw;
    let broad=vec2f(0.04);
    let first=vec2f(0.45,0.9);
    let second=vec2f(0.1,0.2);
    let big = v * broad + w1d * 0.055;
    let little1 = v * first + w2d * 0.13;
    let little2 = v * second + w1d * 0.1;
    let slot = frame.tex_slots.w;
    var wave1:vec3f;
    var wave2:vec3f;
    var wave3:vec3f;
    var overlay_texels=vec3f(0.0);
    if (slot == 0u) {
        wave1 = analytic_wave(in.world_pos.xy, t * 2.0);
        wave2 = wave1;
        wave3 = wave1;
    } else if (water_fx_on(2048u) && water_fx_on(1u)) {
        let warp=ocean_overlay_warp_axis(in.world_pos.xy);
        let bias=exp2(frame.tex_lod.x);
        let dx=vec2f(dot(warp,ocean_dx),ocean_dx.y)*bias;
        let dy=vec2f(dot(warp,ocean_dy),ocean_dy.y)*bias;
        wave1=ocean_overlay_sample(slot,big,broad,dx,dy);
        wave2=ocean_overlay_sample(slot,little1,first,dx,dy);
        wave3=ocean_overlay_sample(slot,little2,second,dx,dy);
        let loc=tex_loc.values[slot];
        let size=vec2f(textureDimensions(tex_pages[texture_page_index(loc)]));
        let tx=dx*size;
        let ty=dy*size;
        overlay_texels=vec3f(ocean_overlay_footprint(tx*broad,ty*broad,0.0),
                             ocean_overlay_footprint(tx*first,ty*first,0.0),
                             ocean_overlay_footprint(tx*second,ty*second,0.0));
    } else {
        wave1=sample_tex(slot,big).xyz*2.0-1.0;
        wave2=sample_tex(slot,little1).xyz*2.0-1.0;
        wave3=sample_tex(slot,little2).xyz*2.0-1.0;
    }
    var wavef = (wave1 + wave2 * 0.4 + wave3 * 0.6) * 0.5;
    let rain=rain_on_water(in.world_pos,footprint,view_vec.z);
    wavef=vec3f(wavef.xy+rain.xy,wavef.z);
    var n = wavef * frame.water_normal.xyz;
    n.z *= 2.0;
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
    if(water_fx_on(2048u) && water_fx_on(1u)){
        optical_bed=ocean_optical_bed(in.ocean_source_xy.xy,in.level);
    }
    let eye_submerged=camera_underwater();
    let fft_sheet=(water_fx.counts.z&2049u)==2049u;
    let eye_datum=frame.params.y+frame.water_air.w;
    let same_sheet=fft_sheet && abs(in.level-eye_datum)<0.001;
    let below=ocean_interface_below(-rel,water_dx,water_dy,same_sheet,eye_submerged);
    let bank_view=fft_sheet && !eye_submerged;
    var d0=0.0;
    if(!below || bank_view){d0=scene_depth_at(uv);}
    let surf_dist=dist;
    let no_hit_dist=select(1e5,max(1e5,2.0*surf_dist),water_fx_on(2048u));
    var refr_dist=no_hit_dist;
    var opaque_hit=frame.camera_pos.xyz+view_vec*no_hit_dist;
    if(d0>0.0){
        opaque_hit=world_from_depth(uv,d0);
        refr_dist=distance(opaque_hit,frame.camera_pos.xyz);
    }
    var contact_normal=vec3<f32>(0.0);
    var receiver_span=0.0;
    if(water_fx_on(2048u) && (water_fx_on(1u) || water_fx_on(4u))){
        let hit_dx=dpdx(opaque_hit);
        let hit_dy=dpdy(opaque_hit);
        contact_normal=cross(hit_dx,hit_dy);
        receiver_span=max(length(hit_dx),length(hit_dy));
    }
    var tip_cover=1.0;
    var film_relief=0.0;
    if(bank_view && d0>0.0){
        let tip=shore_visible_contact(in.world_pos-opaque_hit,contact_normal,receiver_span,
            refr_dist-surf_dist,optical_bed.y,water_dx,water_dy);
        if(tip.y>0.0 && tip.x<1.6){
            let material=shore_film_detail(in.world_pos.xy,contact_normal.xy,world_dx,world_dy);
            // Texture changes the local thickness over which clear sheet
            // breaks into capillary fingers. The exact meeting point stays
            // pinned to the receiver even in the deepest drainage channel.
            let reach=0.75+0.55*material.r+0.26*material.g;
            let sheet=smoothstep(0.0,reach,tip.x);
            tip_cover=mix(1.0,sheet,tip.y);
            film_relief=(material.a-0.5)*2.0*tip.y*4.0*sheet*(1.0-sheet);
        }
    }
    var bank_contact=vec2<f32>(1.0,0.0);
    if(!below && !camera_underwater() && water_fx_on(2048u) && water_fx_on(1u) && d0>0.0){
        bank_contact=ocean_bank_contact_coverage(in.world_pos-opaque_hit,contact_normal,optical_bed.y,water_dx,water_dy);
    }

    // Resolve the patch once. Pore coverage, the underlying reflection and
    // subsurface light all use the same advancing front on the surveyed bed.
    let other_foam=(water_fx.counts.z & 14u)!=0u;
    var foam_bed=vec2f(0.0);
    var foam_mass=0.0;
    var shore_weight=0.0;
    var shore_density=0.0;
    var shore_coverage=0.0;
    var shore_disturbance=0.0;
    var shore_lap=0.0;
    var shore_sheet=0.0;
    var shore_art=vec2f(0.0);
    var front_band=0.0;
    var shore_offset=vec2f(0.0);
    if(other_foam && !below){
        foam_bed=water_fx_bed(in.world_pos.xy);
        foam_mass=water_fx_foam(in.world_pos.xy);
        // Every consumer of local shore history, including unsteered water,
        // must reach zero before its texture abruptly ends.
        if(water_fx_on(2048u) && water_fx_on(2u)){foam_mass*=ocean_bed_coverage(in.world_pos.xy).x;}
    }
    var shore_depth=optical_bed.y;
    let state=water_fx.wave_frame.macro_wave.state;
    let to_water=in.world_pos-opaque_hit;
    if(!below && (water_fx.counts.z & 18433u)==18433u && state.y>0.0 &&
       (shore_depth<3.0*state.y || (d0>0.0 && !camera_underwater() && ocean_bank_depth_candidate(to_water,contact_normal)))){
        let coast=ocean_shoreward_wave(in.ocean_source_xy.xy,in.level);
        shore_weight=clamp(coast.weight.x/0.82,0.0,1.0);
        if(shore_weight>0.0){
            let crest=in.world_pos.z-in.level;
            if(d0>0.0 && !camera_underwater()){
                let refined=ocean_receiver_bank_depth(shore_depth,crest,to_water,
                    contact_normal,coast.distance_gradient,coast.distance,shore_weight);
                if(refined<shore_depth){
                    shore_depth=refined;
                    bank_contact=ocean_bank_contact_coverage(to_water,contact_normal,
                        shore_depth,water_dx,water_dy);
                }
            }
            let shallow=1.0-smoothstep(2.5*state.y,3.0*state.y,shore_depth);
            shore_weight*=shallow;
            let actual_path=select(max(crest+shore_depth,0.0),max(refr_dist-surf_dist,0.0),d0>0.0);
            shore_coverage=smoothstep(0.002,0.028,actual_path);
            if(!camera_underwater()){shore_lap=shallow*shore_lap_activity(coast,crest,shore_depth,state);}
            let normal_length=length(coast.distance_gradient);
            let offshore=coast.distance_gradient/max(normal_length,0.001);
            let rms=0.0615*coast.strength*coast.weight.x*coast.transmission.x;
            if(!camera_underwater() && !(state.x<0.0 && state.w>=1.0) && normal_length>0.08 && rms>0.00035){
                // Vertical clearance from the opaque tangent plane follows
                // the actual drawn bank, including dry ground above datum.
                // Unrelated depth hits fall back to the surveyed shoreline.
                var slope=clamp(shore_depth/max(coast.distance,0.5),0.025,0.75);
                var cross_m=coast.distance+crest/slope;
                if(d0>0.0 && dot(contact_normal,contact_normal)>1e-16 && dot(to_water,to_water)<12.25){
                    let face=normalize(contact_normal)*select(-1.0,1.0,contact_normal.z>=0.0);
                    let h=length(face.xy);
                    let alignment=dot(face.xy,offshore)/max(h,0.001);
                    let face_trust=smoothstep(0.35,0.57,face.z)*smoothstep(0.003,0.024,h)
                        *smoothstep(0.32,0.78,alignment)*(1.0-smoothstep(2.0,3.5,length(to_water)));
                    slope=mix(slope,clamp(h/max(face.z,0.1),0.022,1.8),face_trust);
                    cross_m=mix(cross_m,dot(face,to_water)/max(h,0.022),face_trust);
                }
                let coast_gate=smoothstep(0.08,0.50,normal_length)*shore_weight
                    *(1.0-smoothstep(2.0,7.0,abs(coast.distance)))*smoothstep(0.00035,0.0026,rms);
                let transport=shore_transport(coast);
                let head=coast.surface.x*coast.weight.x/max(rms,0.002);
                let lap_supply=coast_gate*smoothstep(-1.45,-0.15,head+0.45*abs(transport));
                let advancing=smoothstep(-0.35,0.42,transport);
                let drain=smoothstep(0.04,0.71,-transport);
                let width=clamp(0.095+0.12*smoothstep(0.0015,0.019,rms)+0.42*rms/max(slope,0.032),0.095,0.52);
                // Return rafts lag a receding front and stretch seaward.
                // Direction and stretch come from the signed wave velocity.
                let return_width=width*(1.20+1.15*drain);
                front_band=coast_gate*(1.0-smoothstep(0.48,1.35,cross_m));
                shore_sheet=lap_supply*(1.0-smoothstep(0.20,0.72,cross_m));
                if(water_fx_on(2u) && lap_supply>0.001 && cross_m < 1.5*return_width){
                    let beat=shore_art_phase(coast.phase,0.0);
                    var lip=0.0;var ebb=0.0;
                    if(advancing>0.0){
                        lip=shore_stamped_film(in.world_pos.xy,offshore,cross_m,width,
                            0.08+0.22*(1.0-smoothstep(0.001,0.015,rms))+0.38*drain,false,world_dx,world_dy,beat);
                    }
                    if(advancing<1.0){
                        ebb=shore_stamped_film(in.world_pos.xy,offshore,cross_m-0.10*drain,return_width,
                            0.10+0.40*(1.0-smoothstep(-1.30,0.10,head)),true,world_dx,world_dy,beat);
                    }
                    // On the turn a disappearing broken skirt overlaps
                    // returning strands. Larger laps can carry denser lips.
                    let supply=0.58+0.40*smoothstep(0.005,0.065,rms);
                    shore_art=lap_supply*supply*shore_coverage*vec2f(
                        lip*advancing,ebb*(1.0-advancing));
                }
            }
            if(water_fx_on(2u)){
                // The local history belongs to its own plane and window.
                // Incident swash still reaches surveyed water beyond that map.
                let mass=select(0.0,foam_mass,abs(foam_bed.y-in.level)<=0.001);
                let activity=shore_breaking_foam(coast,crest,shore_depth);
                let uprush=shore_uprush_film(coast,crest,shore_depth,mass,bank_contact,state);
                shore_density=shore_weight*max(uprush,max(activity,0.34*mass));
                let toe=1.0-smoothstep(0.035,0.15,shore_depth);
                shore_density=max(shore_density,0.16*shore_lap*toe);
                shore_offset=shore_foam_coordinates(in.world_pos.xy,coast)-in.world_pos.xy;
                if(!camera_underwater() && shore_depth>0.0){
                    shore_disturbance=shallow*shore_break_disturbance(coast,crest,shore_depth,state)*shore_coverage;
                }
            } else {
                shore_weight=0.0;
            }
        }
    }
    // Differentiate the advected chart before branching on its coverage.
    let shore_dx=world_dx+dpdx(shore_offset);let shore_dy=world_dy+dpdy(shore_offset);
    var shore_film=0.0;
    if(shore_density>0.001 && shore_coverage>0.0){
        shore_film=shore_coverage*shore_wash_foam_pattern(in.world_pos.xy+shore_offset,shore_density,shore_dx,shore_dy);
    }
    // Keep the spectral foam in the deeper breaker zone. In the swash,
    // allocate most white coverage to the lip and return silhouettes.
    // Foam can be opaque over a millimetre-thin layer. Weight its actual
    // wet contact once; a second multiplication by the soft transparent
    // bank edge would erase the bright cores precisely where they collect.
    let sheet_cover=min(bank_contact.x,tip_cover);
    let foam_contact=mix(1.0,smoothstep(0.0,0.045,sheet_cover),max(bank_contact.y,1.0-tip_cover));
    shore_art*=foam_contact;
    let patch_cover=max(shore_art.x,shore_art.y);
    let bank_cover=sheet_cover+(1.0-sheet_cover)*patch_cover;
    shore_film=max(shore_film*(1.0-0.84*front_band),patch_cover/max(bank_cover,0.0001));
    let exposed_break=max(shore_disturbance,0.46*shore_lap*shore_coverage)*(1.0-shore_film);
    var wind:OceanWind;
    if(water_fx_on(2048u) && water_fx_on(1u)){
        wind=ocean_wind_pixel(in.ocean_source_xy.xy,ocean_dx,ocean_dy,optical_bed.x);
        var jac=mat2x2<f32>(vec2<f32>(1.0,0.0),vec2<f32>(0.0,1.0));
        if(water_fx_on(65536u) && (any(shift_dx!=vec2<f32>(0.0)) || any(shift_dy!=vec2<f32>(0.0)))){
            jac=vessel_ripple_jacobian(mesh_dx,mesh_dy,shift_dx,shift_dy);
        }
        // Use the existing fine spectrum, in the same deformed chart as the
        // foam. Forward-transform the pixel footprint for its filter, then
        // pull the slope back to the FFT material chart by the chain rule.
        // Only the fine band recovers on the open parts of a breaking patch.
        // Its filtered slope moments use precisely the same gain as its normal.
        let fine_wet=mix(optical_bed.x,1.0,0.78*exposed_break);
        let fine=ocean_fine_pixel(film_chart,jac*ocean_dx,jac*ocean_dy,fine_wet);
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
        n=normalize(filtered_ocean.xyz+vec3f(rain.xy*0.3,0.0));
        if(water_fx_on(65536u) || (water_fx.counts.z & 3145728u)!=0u){
            let local=fft_local_wave(in.world_pos.xy,in.level,wake,true);
            n=normalize(vec3<f32>(n.xy-n.z*(vessel_slope+local.xy),n.z));
        }
        // Only actual EEP normal assets overlay restrained optical grain.
        if(slot!=0u && water_fx_on(1u)){
            let gain=frame.water_normal.xy*0.025;
            n=normalize(n+vec3<f32>(wavef.xy*gain,0.0));
            overlay_variance=ocean_overlay_variance(wave1,wave2,wave3,overlay_texels,gain);
        }
    } else if(water_fx_on(1u)) {
        let micro=water_micro_controlled(in.world_pos.xy,water_fx.counts.w,footprint,water_fx.wave_frame.micro_wave);
        let detail=clamp(length(frame.water_normal.xy)*0.35,0.5,1.5);
        let swell=water_swell_controlled(in.world_pos.xy,water_fx.counts.w,water_fx.wave_frame.macro_wave);
        n=normalize(vec3<f32>((n.xy*0.18-micro.xy*detail)*furrow+rain.xy*0.3,1.0)+water_fx_normal(in.world_pos.xy,in.level,wake.xy,swell.gradient,water_fx_bed(in.world_pos.xy).x));
    } else { n=water_unit(n+water_fx_normal(in.world_pos.xy,in.level,wake.xy,vec2f(0.0),0.0)); }
    if(film_relief!=0.0){
        let lateral=contact_normal.xy*select(-1.0,1.0,contact_normal.z>=0.0);
        let bank_dir=lateral/max(length(lateral),0.00001);
        n=water_unit(n+vec3f(0.055*film_relief*bank_dir,0.0));
    }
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
    let film_dx=dpdx(vec2f(vessel_film,shore_film));let film_dy=dpdy(vec2f(vessel_film,shore_film));
    let det=world_dx.x*world_dy.y-world_dx.y*world_dy.x;
    var vessel_relief=0.0;
    var shore_relief=0.0;
    if(max(vessel_film,shore_film)>0.0 && abs(det)>0.000001) {
        let gradient_x=(film_dx*world_dy.y-film_dy*world_dx.y)/det;
        let gradient_y=(film_dy*world_dx.x-film_dx*world_dy.x)/det;
        let along_light=gradient_x*frame.sun_dir.x+gradient_y*frame.sun_dir.y;
        let resolved=1.0-smoothstep(0.09,0.38,footprint);
        vessel_relief=clamp(-0.012*along_light.x,-0.18,0.18)*resolved;
        shore_relief=clamp(-0.007*along_light.y,-0.12,0.12)*resolved;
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
        if(tip_cover<1.0){
            let receiver=textureLoad(scene_tex,vec2i(in.clip.xy),0).rgb;
            let underside=water_underside(in.world_pos,in.level,view_vec,n,breaker,cloud);
            return vec4f(mix(receiver,underside,tip_cover),1.0);
        }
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
    if (water_fx_on(256u)) {
        let source_fog=water_source_fog(ref_pos);
        fb=max(fb-source_fog.color,vec3<f32>(0.0))/max(source_fog.transmission,vec3<f32>(0.05));
        let volume=water_fog_segment(ref_pos-in.world_pos,frame.water_normal.w,0.0,max(in.level-ref_pos.z,0.0));
        fb=fb*volume.transmission+volume.color;
    } else if(d1<=0.0) {
        // Opaque and blended receivers already carry legacy fog at their individual depths.
        let wf=water_fog_view(ref_pos-frame.camera_pos.xyz,frame.water_fog.w);
        fb=fb*wf.transmission+wf.color;
    }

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
            let depth_bend=water_planar_shore_weight(optical_bed.y,true);
            let bend=mix(depth_bend,1.0,0.30*exposed_break)*horizon_aperture;
            ruv=uv+ocean_planar_bend(frame.motion_vp,view_vec,sky_dir,optical_bed.y,bend);
            let edge=min(ruv,1.0-ruv)*vec2<f32>(textureDimensions(water_refl_tex));
            var support=smoothstep(0.0,0.12,optical_bed.y);
            if(support<1.0){
                // A surveyed shallow cell can lie directly in front of a cliff.
                // A real planar silhouette still supplies usable radiance here.
                support=mix(support,1.0,ocean_reflector_coverage(ruv,in.level));
            }
            confidence=support*smoothstep(0.0,2.0,min(edge.x,edge.y));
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
    radiance=rain_dull(radiance,rain.z*0.3);
    if (!water_fx_on(512u)) { radiance *= df2.y; }
    if (!legacy_reflects) { radiance = vec3<f32>(0.0); }

    let l = normalize(frame.sun_dir.xyz);
    let vv = -view_vec;
    let shadow = shadow_lift(shadow_factor(in.world_pos, vec3<f32>(0.0, 0.0, 1.0), dist));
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
    let aerated=max(breaker.y,0.20*shore_disturbance);
    if(aerated>0.0){
        let wet_path=smoothstep(0.03,0.60,max(refr_dist-surf_dist,0.0));
        body=mix(body,ocean_plume_light(shadow*cloud),aerated*wet_path);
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
    let path_coverage=mix(min(1.0,fade*60.0),1.0,bank_contact.y);
    color=mix(fb,color,path_coverage);
    let spectral_foam=max(ambient_film,shore_film);
    if(other_foam || max(spectral_foam,vessel_film)>0.0) {
        let p=in.world_pos.xy;
        var foam=0.0;
        var depth=0.0;
        if(other_foam) {
            let bed=foam_bed;
            depth=max(in.level-bed.x,0.0);
            let field=water_fx_sample(p);
            // Shore depth always comes from terrain, never an avatar or submerged
            // mesh in the opaque depth. Contact refinement is masked below.
            foam=smoothstep(0.3,0.95,foam_mass)*0.55*(1.0-shore_weight);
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
                let candidate=field.w;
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
        let pattern=water_foam_pattern(p,footprint);
        foam=water_foam_coverage(foam,pattern);
        // Fine breaking filaments already have a narrow, resolved footprint.
        // Applying the coarse accumulation threshold twice erased slow swimmers.
        if(water_fx_on(4u)){foam+=(1.0-exp(-wake.w*3.0))*water_foam_coverage(1.0,pattern)*0.55;}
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
            let shore_share=max(shore_film-ambient_film,0.0)/max(shore_film,0.0001);
            let spectral_light=ocean_film_light(foam_normal,mix(breaker.z,shore_relief,shore_share),vv,shadow*cloud);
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
    color=rain_dull(color,rain.w);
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
        color=weather_fog(color,in.world_pos);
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
    if(bank_cover<1.0){
        // scene_tex already contains the lit and hazed opaque pixel. At zero
        // film thickness the water must reproduce that exact receiver, including
        // its texture, without a second haze pass or foam on the dry edge.
        let bank=textureLoad(scene_tex,vec2<i32>(in.clip.xy),0).rgb;
        color=mix(bank,color,bank_cover);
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

// The fragment's own 1/w (`@builtin(position).w`) divides, not the w of the
// interpolated world position: on a sheet that crosses the camera's near
// plane, a few millimetres away, the interpolated position is a few
// centimetres off on some drivers (AMD Vulkan), enough to read the water as
// lying behind what it covers. The raster's 1/w is exact, and the reversed
// infinite projection's clip z does not depend on the position at all.
fn water_physical_depth(world:vec3<f32>,inv_w:f32)->f32 {
    let clip=world_clip(world);
    return clamp(clip.z*inv_w,0.0,1.0);
}

@fragment
fn fs_water_unclipped(in:WaterOut)->WaterDepthOut {
    return WaterDepthOut(water_pixel(in),water_physical_depth(in.world_pos,in.clip.w));
}

fn water_interface_depth(inv_w:f32)->f32 {
    // Standard near-clamped depth merges all interfaces before near. This
    // ordering retains their true distance, including millimetre crossings.
    // 1/(1+w) from the fragment's exact 1/w (see water_physical_depth).
    let w=max(inv_w,0.0);
    return w/(w+1.0);
}

struct WaterMaskOut {
    @location(0) color:vec4<f32>,
    @builtin(frag_depth) depth:f32,
};

@fragment
fn fs_water_mask(in:WaterOut)->WaterMaskOut {
    return WaterMaskOut(vec4<f32>(1.0),water_interface_depth(in.clip.w));
}

@fragment
fn fs_water_exclusion(in:VsOut)->WaterMaskOut {
    return WaterMaskOut(vec4<f32>(0.0,0.0,0.0,1.0),water_interface_depth(in.clip.w));
}

// Same exclusion vertex/clip path and scalar as the original mask producer.
// Only its scalar output is needed during the gate-specific depth replay.
@fragment
fn fs_water_exclusion_interface(in:VsOut)->@builtin(frag_depth) f32 {
    return water_interface_depth(in.clip.w);
}

@fragment
fn fs_water_interface(in:WaterOut)->@builtin(frag_depth) f32 {
    return water_interface_depth(in.clip.w);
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
    // Launch-rim XY and aeration of a broad impact. Other particles default to zero.
    @location(6) impact_rim: vec3<f32>,
};
fn particle_water_level(p:vec2<f32>,level:f32)->f32 {
    if(water_fx_on(2048u)){return vessel_contact_world_height(p,level);}
    if(!water_fx_on(1u)){return level;}
    return water_swell_height_controlled(p,level,smoothstep(0.08,2.4,level-water_fx_bed(p).x),water_fx.counts.w,water_fx.wave_frame.macro_wave);
}
// BEGIN HULL CONTACT GEOMETRY
// A live contact is one side of the hull. Its root is sampled on the current
// waterline by the viewer. The outer edge advances outboard and aft, landing
// in the same footprint used by the regional foam stamp.
struct VesselContactVertex {
    point: vec3<f32>, life: f32, uv: vec2<f32>, kind: u32, normal: vec3<f32>,
};
// Kind 10 stores its aft and forward root offsets as two signed 12-bit
// values in four-millimetre units. The bias reserves zero for box fallback.
struct VesselSheetShape {
    offsets: vec2<f32>,
    wet: vec2<bool>,
};
fn vessel_sheet_shape(encoded: f32) -> VesselSheetShape {
    let bits = u32(max(encoded - 1.0, 0.0));
    let halves = vec2<u32>(bits & 4095u, bits >> 12u);
    let steps = vec2<i32>(halves ^ vec2<u32>(2048u)) - vec2<i32>(2048);
    // A confirmed dry endpoint uses the reserved -2048 code. An unknown
    // section uses the complete box fallback (encoded zero, both ends wet).
    let wet = steps != vec2<i32>(-2048);
    return VesselSheetShape(select(vec2<f32>(0.0), vec2<f32>(steps) * 0.004, wet), wet);
}
fn vessel_root_shift(ends: vec2<f32>, u: f32) -> f32 {
    return select(ends.x, ends.y, u >= 0.0) * min(abs(u), 1.0);
}
fn vessel_contact_point(event:WaterFxEvent, u:f32, v:f32, time:f32)->vec4<f32> {
    let forward=event.motion.xy/max(length(event.motion.xy),0.001);
    let outboard=vec2<f32>(-forward.y,forward.x)*event.motion.z;
    let strength=clamp(event.motion.w,0.0,1.0);
    let span=clamp(0.28*event.params.w,0.24,1.6);
    let reach=clamp(0.48*event.params.x,0.16,0.80)*(0.45+0.55*strength);
    let shape=vessel_sheet_shape(event.position.z);
    // Keep vertices on the original longitudinal grid. A half-sheet tapers
    // at its two known wet stations, reaching zero on the unmeasured half.
    let envelope_u=select(2.0*u+select(-1.0,1.0,shape.wet.x),u,all(shape.wet));
    let taper=select(0.0,max(0.0,1.0-envelope_u*envelope_u),any(shape.wet));
    // Coherent travelling undulations. Time and contact position are never
    // re-seeded at packet boundaries; an undulation travels towards the stern.
    let phase=u*5.8+time*6.2+event.motion.z*1.73;
    let edge=0.78+0.14*sin(phase)+0.08*sin(phase*1.64+1.32);
    let spread=reach*(0.42+0.58*taper)*edge;
    // The lip reaches slightly beyond the landing, then folds inward.
    let across=(v+0.60*v*sin(3.141593*v))*spread;
    let root=event.position.xy+forward*(u*span)
        +outboard*vessel_root_shift(shape.offsets,u);
    let xy=root+outboard*across-forward*(0.50+0.60*v*(1.0-v))*across;
    // Three cross-sheet quads sample the sloping face, crest and plunging
    // outer lip. The root and impact point meet the displaced water surface.
    let arc=4.0*v*(1.0-v)*(1.0+0.65*v);
    let peak=0.58+0.42*smoothstep(-0.65,0.76,sin(phase)+0.33*sin(phase*1.73));
    let lift=arc*taper*reach*(0.13+0.30*strength)*edge*peak;
    return vec4<f32>(xy,lift,smoothstep(0.0,0.32,taper)*smoothstep(0.04,0.48,strength));
}
fn vessel_spray_hash(x:f32)->f32{
    return fract(sin(x*19.117+4.73)*1031.73);
}
// Only committed landing intervals have reached the first emission age.
fn vessel_contact_drop(event:WaterFxEvent, index:u32, time:f32)->vec4<f32>{
    let velocity=event.motion.xy;
    let forward=velocity/max(length(velocity),0.001);
    let outboard=vec2<f32>(-forward.y,forward.x)*event.motion.z;
    let strength=clamp(event.motion.w,0.0,1.0);
    let seed=event.position.w*47.1+event.motion.z*8.43+f32(index)*3.19;
    let age=time-event.position.w;
    let flight=age-(0.064+0.045*vessel_spray_hash(seed));
    let reach=clamp(0.48*event.params.x,0.16,0.80)*(0.45+0.55*strength);
    let p=event.position.xy+forward*((vessel_spray_hash(seed+2.6)-0.5)*min(event.params.w,1.1))
                          -outboard*(0.20*reach);
    let launch_z=reach*(0.08+0.26*strength);
    let horizontal=velocity*(0.18+0.15*vessel_spray_hash(seed-1.2))+outboard*(0.35+0.85*strength);
    let rise=launch_z+(0.54+0.82*strength)*flight-4.905*flight*flight;
    let alive=smoothstep(0.0,0.025,flight)*smoothstep(0.0,0.055,rise)
             *smoothstep(0.33,0.84,strength)*(1.0-smoothstep(0.51,0.57,age));
    return vec4<f32>(p+horizontal*flight,rise,alive);
}
fn vessel_contact_vertex(event:WaterFxEvent,index:u32,count:u32,vertex:u32,time:f32,
                         cam_right:vec3<f32>,cam_up:vec3<f32>,droplets:bool)->VesselContactVertex{
    let corners=array<vec2<f32>,6>(vec2<f32>(0.,0.),vec2<f32>(1.,0.),vec2<f32>(1.,1.),
                                    vec2<f32>(0.,0.),vec2<f32>(1.,1.),vec2<f32>(0.,1.));
    let corner=corners[vertex%6u];
    if(event.params.y==10.0){
        let u=2.0*(f32(index)+corner.x)/f32(count)-1.0;
        let bands=array<f32,4>(0.,0.42,0.74,1.0);
        let v=bands[vertex/6u+u32(corner.y)];
        let p=vessel_contact_point(event,u,v,time);
        let tangent=vessel_contact_point(event,u+0.001,v,time).xyz-p.xyz;
        let face=vessel_contact_point(event,u,v+0.001,time).xyz-p.xyz;
        let n=cross(tangent,face)*event.motion.z;
        return VesselContactVertex(p.xyz,p.w,vec2<f32>(u,v),5u,n*inverseSqrt(max(dot(n,n),1e-20)));
    }
    if(!droplets || index>=select(1u,2u,count>=12u) || vertex>=6u){
        return VesselContactVertex(vec3<f32>(0.),0.,vec2<f32>(0.),6u,vec3<f32>(0.,0.,1.));
    }
    let drop=vessel_contact_drop(event,index,time);
    let uv=2.0*corner-1.0;
    let radius=(0.011+0.012*vessel_spray_hash(f32(index)))*clamp(event.params.x,0.65,1.65);
    let size=select(0.0,radius,vertex<6u && droplets);
    let offset=(cam_right*uv.x+cam_up*uv.y*1.45)*size;
    return VesselContactVertex(drop.xyz+offset,select(0.0,drop.w,vertex<6u && droplets),uv,6u,vec3<f32>(0.,0.,1.));
}
// Output is premultiplied. Transmission is the existing composited scene
// under the sheet. Fine holes and tear fragments expose the same sea under it.
fn vessel_sheet_noise(p:vec2<f32>)->f32{
    let cell=floor(p);let f=fract(p);let a=f*f*(3.0-2.0*f);
    let seed=dot(cell,vec2<f32>(1.0,37.0));
    return mix(mix(vessel_spray_hash(seed),vessel_spray_hash(seed+1.0),a.x),
               mix(vessel_spray_hash(seed+37.0),vessel_spray_hash(seed+38.0),a.x),a.y);
}
fn vessel_contact_radiance(kind:u32,uv:vec2<f32>,life:f32,normal:vec3<f32>,
                           world:vec3<f32>,view:vec3<f32>,horizon:vec3<f32>,sky_reflected:vec3<f32>,
                           sun:vec3<f32>,light_dir:vec3<f32>,time:f32)->vec4<f32>{
    let n=normal*select(-1.0,1.0,dot(normal,view)>=0.0);
    if(kind==6u){
        let disc=1.0-smoothstep(0.22,1.0,dot(uv,uv));
        let alpha=0.64*disc*life;
        return vec4<f32>((0.70*horizon+0.18*sun+0.32*sky_reflected)*alpha,alpha);
    }
    let v=uv.y;
    let grazing=0.0204+0.9796*pow(1.0-clamp(abs(dot(n,view)),0.0,1.0),5.0);
    // Two scales of advected, sheared noise tear small oblique patches out
    // of the lip. The film disappears into clear water at both waterlines.
    let warped=vec2<f32>(uv.x*3.1+v*2.25+time*0.78,v*2.4-uv.x*1.40-time*0.32);
    let low=vessel_sheet_noise(warped);
    let fine=vessel_sheet_noise(warped*2.95+vec2<f32>(low*1.4,time*0.47));
    let pattern=0.70*low+0.30*fine;
    let lip=smoothstep(0.20,0.66,v)*(1.0-smoothstep(0.73,1.0,v));
    let frost=lip*smoothstep(0.44,0.69,pattern)*(0.20+0.50*fine);
    let scatter=frost*(0.68*horizon+sun*(0.10+0.22*max(n.z,0.0)));
    let reflectance=(0.012+0.26*grazing)*(1.0-frost);
    let veil=smoothstep(0.0,0.19,v)*(1.0-smoothstep(0.82,1.0,v))*(0.24+0.76*smoothstep(0.20,0.72,low))*life;
    return vec4<f32>((reflectance*sky_reflected+scatter)*veil,(reflectance+frost)*veil);
}
// END HULL CONTACT GEOMETRY

fn vessel_contact_world_height(p:vec2<f32>,level:f32)->f32 {
    // Reconstruct the world-space chart just as the displaced ocean mesh does.
    // The geometric hull displacement adds no XY shift.
    let source=p-ocean_render_displacement(p,level).xy;
    return level+ocean_render_displacement(source,level).z+vessel_wave(p,level).z
        +fft_local_wave(p,level,water_wake_sample(p,level),false).z;
}
@vertex
fn vs_water_particle(@builtin(vertex_index) vertex: u32,@builtin(instance_index) instance: u32) -> WaterParticleOut {
    let counts=array<u32,4>(4u,6u,8u,12u); let count=counts[min(water_fx.counts.w,3u)]; let event=water_events[instance/count]; let index=instance%count;
    if(event.params.y==10.0 || event.params.y==11.0){
        let distance_fade=1.0-smoothstep(38.0,62.0,distance(event.position.xy,frame.camera_pos.xy));
        var out:WaterParticleOut;
        out.clip=vec4<f32>(2.,2.,2.,1.);
        if(distance_fade<=0.0 || !water_fx_on(262144u)){return out;}
        let vc=vessel_contact_vertex(event,index,count,vertex,water_fx.clock.x,
            frame.cam_right.xyz,frame.cam_up.xyz,water_fx_on(524288u));
        out.kind=vc.kind;out.uv=vc.uv;out.normal=vc.normal;out.life=vc.life*distance_fade;
        if(vc.kind==6u && vc.life<=0.0){return out;}
        let level=vessel_contact_world_height(vc.point.xy,event.params.z);
        // Launch Z is the collector's frozen macro surface. The current ocean
        // still occludes a droplet when a crest passes through its flight.
        let base=select(level,event.position.z,vc.kind==6u);
        out.world=vec3<f32>(vc.point.xy,base+vc.point.z);out.level=level;
        out.clip=world_clip(out.world);
        return out;
    }
    let age=water_fx.clock.x-event.position.w; let bubble=event.params.y==1.0;
    let entry=event.params.y==5.0;let fan=event.params.y==7.0;
    let footfall=fan && event.params.w>0.5;
    let h=water_fx_hash(vec2<f32>(f32(index)+event.motion.x*8.0,event.position.w*19.0+event.motion.y*8.0));
    let angle=h.x*6.283185; let direction=vec2<f32>(cos(angle),sin(angle));
    var pos=event.position.xyz; var particle_level=event.params.z; var size=0.004+h.y*0.006; var life=0.0;
    var velocity=vec3<f32>(0.0);var elongation=0.0;
    if(bubble && water_fx_on(128u)) {
        let rise=0.22+h.y*0.14;
        pos+=vec3<f32>(direction*0.035*sin(age*2.2+h.x)+event.motion.xy*age*0.025,rise*age);
        size*=1.0+age*0.1;
        life=smoothstep(0.0,0.15,age)*(1.0-smoothstep(2.5,3.0,age));
        particle_level=particle_water_level(pos.xy,event.params.z);
        life*=smoothstep(0.0,0.04,particle_level-pos.z);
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
        particle_level=particle_water_level(pos.xy,event.params.z);
        life*=smoothstep(-0.01,0.025,pos.z-particle_level);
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
        pos=vec3<f32>(event.position.xy+direction*radius,event.position.z+0.012+top*height);
        life=smoothstep(0.0,0.035,age)*(1.0-smoothstep(0.65,1.2,age))*smoothstep(0.0,0.05,height);
        if(age<0.0 || !water_fx_on(64u)){life=0.0;}
        var crown:WaterParticleOut;
        crown.clip=world_clip(pos);crown.world=pos;crown.uv=vec2<f32>(u*2.0-1.0,top*2.0-1.0);
        crown.life=life;crown.kind=2u;crown.level=event.params.z;
        if(water_fx_on(2048u)){crown.level=particle_water_level(pos.xy,event.params.z);}
        crown.normal=normalize(vec3<f32>(direction,-top));
        let aeration=smoothstep(0.47,0.58,event.params.x)*smoothstep(0.85,1.5,event.motion.w);
        crown.impact_rim=vec3<f32>(event.position.xy+direction*event.params.x,aeration);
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
        sheet.clip=world_clip(pos);sheet.world=pos;sheet.uv=vec2<f32>(across,corner.y);
        sheet.life=life;sheet.kind=4u;sheet.level=event.params.z;
        if(water_fx_on(2048u)){sheet.level=particle_water_level(pos.xy,event.params.z);}
        sheet.normal=normalize(vec3<f32>(radial,-top*1.3));
        return sheet;
    }
    if(vertex>=6u){size=0.0;elongation=0.0;}
    let projected=vec2<f32>(dot(velocity,frame.cam_right.xyz),dot(velocity,frame.cam_up.xyz));
    let along=normalize(projected+vec2<f32>(0.00001,0.001));
    let across=vec2<f32>(along.y,-along.x);
    let offset=across*corner.x*size+along*corner.y*(size+elongation);
    pos+=frame.cam_right.xyz*offset.x+frame.cam_up.xyz*offset.y;
    var out: WaterParticleOut; out.clip=world_clip(pos);out.world=pos;out.uv=corner;
    out.life=life;out.kind=select(select(0u,3u,entry),1u,bubble);out.level=select(event.params.z,particle_level,water_fx_on(2048u));out.normal=vec3<f32>(0.0,0.0,1.0);
    return out;
}
fn water_particle_color(in: WaterParticleOut) -> vec4<f32> {
    if(in.kind==5u || in.kind==6u){
        let face=cross(dpdx(in.world),dpdy(in.world));
        if(in.life<=0.001){discard;}
        let view=normalize(frame.camera_pos.xyz-in.world);
        let geometric=face*inverseSqrt(max(dot(face,face),1e-24));
        let n=select(geometric,in.normal,in.kind==5u && dot(in.normal,in.normal)>0.2);
        let direction=reflect(-view,n);
        let reflected=sky_color(vec3<f32>(direction.xy,abs(direction.z)));
        let direct=frame.sun_color.rgb*cloud_direct_visibility(in.world,frame.sun_dir.xyz);
        let glass=vessel_contact_radiance(in.kind,in.uv,in.life,n,in.world,view,
            frame.sky_horizon.rgb,reflected,direct,frame.sun_dir.xyz,water_fx.clock.x);
        if(glass.a<0.002){discard;}
        return vec4<f32>(apply_fog(glass.rgb/glass.a,in.world)*glass.a,glass.a);
    }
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
        var aeration=0.0;
        if(in.impact_rim.z>0.0) {
            // These patches travel with the sheet, including across sector boundaries.
            // Air collects on parts of the rolling lip and in occasional draining fingers.
            let rim=in.impact_rim.xy;
            let fold=water_fx_noise(rim*3.8);
            let grain=water_fx_noise(rim*7.9+vec2<f32>(18.1,-5.7));
            let connected=smoothstep(0.29,0.54,0.72*fold+0.28*grain);
            let lip=smoothstep(0.68+grain*0.15,0.88+grain*0.08,top);
            let streak=smoothstep(0.56,0.78,fold*0.55+grain*0.45)*smoothstep(0.30,0.76,top);
            aeration=in.impact_rim.z*connected*max(lip,streak*0.82);
            alpha+=(1.0-alpha)*aeration*in.life*0.82;
        }
        if(in.life<=0.001 || alpha<0.005){discard;}
        let uv=clamp(screen_uv(in.clip.xy)+vec2<f32>(dot(normal,frame.cam_right.xyz),-dot(normal,frame.cam_up.xyz))*0.006*in.life,vec2<f32>(0.001),vec2<f32>(0.999));
        let transmitted=textureSampleLevel(scene_tex,lin_clamp,uv,0.0).rgb;
        let reflection=reflect(-view,normal);
        let reflected=sky_color(vec3<f32>(reflection.xy,abs(reflection.z)));
        let light=frame.sky_horizon.rgb*0.4+frame.sun_color.rgb*max(frame.sun_dir.z,0.0)*0.4*cloud_direct_visibility(in.world,frame.sun_dir.xyz);
        var color=mix(transmitted*0.94,reflected,fresnel*0.7)+light*(0.04+edge*select(0.42,0.65,in.kind==4u));
        color=mix(color,(light*1.9+reflected*0.14)*vec3<f32>(0.91,0.97,1.0),aeration);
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
    if(in.kind==5u || in.kind==6u) {
        if(camera_underwater() || in.world.z+0.002<in.level){discard;}
        return water_particle_color(in);
    }
    if(!camera_underwater() && in.world.z<in.level){discard;}
    return water_particle_color(in);
}
@fragment
fn fs_water_particle_under(in: WaterParticleOut) -> @location(0) vec4<f32> {
    if(camera_underwater() || in.world.z>=in.level){discard;}
    return water_particle_color(in);
}

// ------------------------------------------------------------ rain (prototype)
// Drops are not simulated: each instance has a fixed random place in a box
// around the camera, falls at its own steady speed and wraps around the box,
// so rain reaches as far as the box everywhere the camera looks. Streaks bend
// the scene behind them (scene_tex), reflect the sky at grazing angles and
// glint against the sun; they fade into geometry, near the lens and toward
// the box's edges, so the wrap never shows.

const RAIN_BOX: vec3<f32> = vec3<f32>(44.0, 44.0, 30.0);
// How long the eye smears a drop into a streak (s).
const RAIN_EXPOSURE: f32 = 0.05;
// Drops are never drawn thinner than this many pixels (they fade instead).
const RAIN_MIN_PX: f32 = 1.3;

// AURORA_RAIN_DEBUG=1: the wet pass shows the wetness memory instead
override rain_debug: f32 = 0.0;

// What falls is snow (`RainLook::snow`): the drops pass draws flakes, and
// nothing wets.
fn snowing() -> bool {
    return frame.rain_look.w > 0.25;
}

// While rain melts the lying snow (frame.snow_cover.z bit 1).
fn snow_melting() -> bool {
    return (u32(frame.snow_cover.z + 0.5) & 1u) != 0u;
}

// The puddles are ice: they may freeze (the Ice setting, bit 2) and it
// snows or snow lies.
fn puddles_frozen() -> bool {
    return (u32(frame.snow_cover.z + 0.5) & 2u) != 0u && !snow_melting() && (snowing() || frame.snow_cover.y > 0.05);
}

// How hard it rains, for what water does (the wet ground, puddles, rings,
// splashes): none in snow.
fn rain_liquid() -> f32 {
    return select(frame.rain.x, 0.0, snowing());
}

struct RainOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) side: vec3<f32>,
    @location(3) life: f32,
}

fn rain_hash(n: u32) -> u32 {
    var x = n * 747796405u + 2891336453u;
    x = ((x >> ((x >> 28u) + 4u)) ^ x) * 277803737u;
    return (x >> 22u) ^ x;
}

fn rain_rand(n: u32) -> f32 {
    return f32(rain_hash(n) & 0x00ffffffu) / 16777216.0;
}

@vertex
fn vs_rain(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> RainOut {
    let seed = instance * 4u;
    let base = vec3<f32>(rain_rand(seed), rain_rand(seed + 1u), rain_rand(seed + 2u)) * RAIN_BOX;
    // a drop's size (mm): mostly 1-3 mm, a few big ones; its speed is the
    // terminal velocity for that size (Atlas et al. 1973), about 4.6 m/s
    // for the smallest drawn here up to 9 m/s for the biggest
    // heavier rain has bigger drops (Marshall-Palmer: the mean size grows
    // with the rate)
    let heavy = frame.rain.x;
    let snow = snowing();
    var diameter = min(0.9 + heavy * 0.6 - log(1.0 - rain_rand(seed + 3u) * 0.999) * (0.5 + heavy), 6.0);
    var speed = (9.65 - 10.3 * exp(-0.6 * diameter));
    // the wind carries the drops (small ones a little more): the slant from
    // the wind now, the place from all it blew so far (a gust bends the
    // rain, no drop jumps)
    var carried = 0.8 + speed * 0.04;
    if (snow) {
        // flakes of 2 to 12 mm (most about 4), bigger in heavier snow,
        // falling 0.5 to 1.5 m/s (aggregates fall a little faster, Locatelli
        // and Hobbs 1974); light, they go with the air
        let k = rain_rand(seed + 3u);
        diameter = (2.0 + (8.0 + heavy * 2.0) * k * k) * frame.rain_look.w;
        speed = (0.5 + 0.08 * min(diameter, 12.0) + rain_rand(seed + 5u) * 0.3);
        carried = 1.0;
    }
    let time = frame.camera_pos.w;
    var velocity = vec3<f32>(frame.rain_wind.zw * carried, -speed);
    // the box is centered on the camera, a little above it; drops keep their
    // world place (parallax) and wrap through its faces
    let cam = frame.camera_pos.xyz;
    let corner = cam - RAIN_BOX * vec3<f32>(0.5, 0.5, 0.35);
    let moved = base + vec3<f32>(frame.rain_wind.xy * carried, -speed * time);
    var pos = corner + (moved - corner - floor((moved - corner) / RAIN_BOX) * RAIN_BOX);
    if (snow) {
        // a flake flutters: it swings round a small circle as it falls (a
        // few to 30 cm, once every 1 to 3 s), wider in the wind's eddies
        let gusty = 1.0 + 0.04 * length(frame.rain_wind.zw);
        let radius = (0.04 + 0.26 * rain_rand(seed + 6u)) * gusty;
        let turn = 6.2831853 / (1.0 + 2.0 * rain_rand(seed + 7u)) * select(1.0, -1.0, rain_rand(seed + 8u) < 0.5);
        let a = time * turn + rain_rand(seed + 9u) * 6.2831853;
        pos += vec3<f32>(cos(a), sin(a), 0.0) * radius;
        velocity += vec3<f32>(-sin(a), cos(a), 0.0) * radius * turn;
    }

    // a streak: the distance fallen in about 1/16 s, a few millimeters wide,
    // turned around its own axis toward the camera
    let axis = normalize(velocity);
    let to_cam = cam - pos;
    let dist = length(to_cam);
    let side = normalize(cross(axis, to_cam / max(dist, 0.001)) + vec3<f32>(1e-5, 0.0, 0.0));
    // a flake is about as long as it is wide, a little smeared by its motion
    let length_m = select(speed * RAIN_EXPOSURE, diameter * 0.001 + length(velocity) * 0.012, snow);
    // a drop's real width; where that is under RAIN_MIN_PX pixels it is
    // drawn that wide but fainter by as much (its coverage), so far rain
    // turns into a faint haze instead of thick lines
    let clip0 = world_clip(pos);
    let clip1 = world_clip(pos + side);
    let px_per_m = length((clip1.xy / max(clip1.w, 1e-3) - clip0.xy / max(clip0.w, 1e-3)) * frame.screen.xy * 0.5);
    let real = diameter * 0.001;
    let width = max(real, RAIN_MIN_PX / max(px_per_m, 1e-3)) * 0.5;
    let coverage = clamp(real / (width * 2.0), 0.0, 1.0);
    let corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0));
    let c = corners[vertex % 6u];
    let world = pos + side * c.x * width + axis * c.y * length_m * 0.5;

    // fades: right in front of the lens, and toward the box's faces
    let local = abs(pos - (cam + RAIN_BOX * vec3<f32>(0.0, 0.0, 0.15))) / (RAIN_BOX * 0.5);
    let edge = max(max(local.x, local.y), local.z);
    var life = smoothstep(0.35, 1.6, dist) * (1.0 - smoothstep(0.62, 0.95, edge)) * pow(coverage, 0.6);

    var out: RainOut;
    out.clip = world_clip(world);
    out.world = world;
    out.uv = c;
    out.side = side;
    out.life = life;
    return out;
}

// The shelter map is drawn this frame, in the projector map past the
// projectors' (renderer.rs `rain_shelter_map`, features.y its slot + 1).
fn rain_shelter_on() -> bool {
    return frame.features.y != 0u;
}

// Its slot among the projector maps.
fn rain_shelter_slot() -> u32 {
    return frame.features.y - 1u;
}

// Its view-projection.
fn rain_shelter_vp() -> mat4x4<f32> {
    return frame.spot_vp[min(rain_shelter_slot(), 15u)];
}

// Its square in the shadow atlas (texels): xy its corner, z its side, as
// projector_shadows.rs `map_origin` packs it (the first four maps in the
// fourth cascade tile, then rows of four below the atlas's cascades).
fn rain_shelter_tile() -> vec3<f32> {
    let size = f32(textureDimensions(shadow_map).x) * 0.5;
    let half = size * 0.5;
    let slot = rain_shelter_slot();
    if (slot < 4u) {
        return vec3<f32>(size + f32(slot % 2u) * half, size + f32(slot / 2u) * half, half);
    }
    let k = slot - 4u;
    return vec3<f32>(f32(k % 4u) * half, size * 2.0 + f32(k / 4u) * half, half);
}

// How much a point is under cover: 1 under a roof, a tree or the ground, 0
// in the open. The shelter map is drawn while it rains (renderer.rs,
// `rain_shelter_map`), seen straight down; outside it, or
// when it is not drawn, nothing shelters.
fn rain_sheltered(world: vec3<f32>) -> f32 {
    if (!rain_shelter_on()) { return 0.0; }
    let lp = rain_shelter_vp() * vec4<f32>(world, 1.0);
    if (lp.w < 0.5) { return 0.0; }
    let ndc = lp.xyz / lp.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || ndc.z < 0.0 || ndc.z > 1.0) { return 0.0; }
    let tile = rain_shelter_tile();
    let dims = vec2<f32>(textureDimensions(shadow_map));
    let texel = 1.0 / tile.z;
    var open = 0.0;
    let taps = array<vec2<f32>, 4>(vec2<f32>(-0.5, -0.5), vec2<f32>(0.5, -0.5), vec2<f32>(-0.5, 0.5), vec2<f32>(0.5, 0.5));
    for (var i = 0; i < 4; i++) {
        let at = clamp(uv + taps[i] * texel, vec2<f32>(0.5 * texel), vec2<f32>(1.0 - 0.5 * texel));
        open += textureSampleCompareLevel(shadow_map, shadow_sampler, (tile.xy + at * tile.z) / dims, ndc.z - 0.0005);
    }
    return 1.0 - open * 0.25;
}

// A drop blown by the wind comes in slanted, so its cover is what its path
// meets, traced back up against the wind, not only what is straight above
// it: a building leaves a dry zone on its lee side (no drop comes out of a
// wall), and the rain reaches a little way in under an overhang on the
// windward side.
// How far a drop drifts sideways for each metre it falls, in the wind now
// (no more than about 70° from the vertical).
fn rain_slant() -> vec2<f32> {
    // a middling drop falls about 6.5 m/s, a flake about 1 m/s, so the wind
    // lays the snow down far more (up to about 80° from the vertical)
    let fall = select(6.5, 1.0, snowing());
    let cap = select(2.75, 5.5, snowing());
    let slope = frame.rain_wind.zw / fall;
    let flat = dot(slope, slope);
    if (flat < 1e-8) { return vec2<f32>(0.0); }
    return slope * min(1.0, cap / sqrt(flat));
}

// How far sideways a drop's path is tested against the cover, point by
// point (m): evenly enough that a wall or a roof's edge cannot fall between
// two (snow, laid down far more by the wind, goes further).
const RAIN_PATH_OUT = array<f32, 6>(0.6, 1.5, 3.0, 5.0, 8.0, 12.0);

// The points of the path: five for rain, six for snow.
fn rain_path_points() -> i32 {
    return select(5, 6, snowing());
}

// How high up the path point `i` is, for a slant of `slope` (m sideways
// per metre fallen); no higher than 12 m.
fn rain_path_up(i: i32, slope: f32) -> f32 {
    return min(RAIN_PATH_OUT[i] / max(slope, 0.05), 12.0);
}

// The height above which the slanted rain reaches at `xy`: the topmost
// surface there, or higher where cover upwind keeps it off (a surface `top`
// high, `dz` up the path, shelters everything below `top - dz` here).
fn rain_reached_height(xy: vec2<f32>, near_z: f32) -> f32 {
    let here = rain_surface_height(xy, near_z);
    var top = here;
    let s = rain_slant();
    if (top < -1e8 || dot(s, s) < 0.0025) { return top; }
    let slope = length(s);
    for (var i = 0; i < rain_path_points(); i++) {
        let dz = rain_path_up(i, slope);
        let up = rain_surface_height(xy - s * dz, near_z);
        // cover is what stands up out of the ground along the path (a wall,
        // a building, a tree), rising faster than 35° from here: ground that
        // only climbs toward the wind (a hillside, a ramp, a kerb) takes the
        // snow, as snow drifts into a lee. Counted as cover, the slow snow's
        // shallow path left every slope facing away from the wind bare, in
        // stripes along it (the map's texels a stair on it), and the square
        // the map covers bare while all beyond it lay white
        if (up > -1e8 && up - here > 0.7 * RAIN_PATH_OUT[i] + 0.1) { top = max(top, up - dz); }
    }
    return top;
}

fn rain_sheltered_slanted(world: vec3<f32>) -> f32 {
    let straight = rain_sheltered(world);
    let s = rain_slant();
    if (dot(s, s) < 0.0025) { return straight; }
    let slope = length(s);
    // walk up the path against the shelter map's topmost surface. It is
    // blocked where it goes in under cover from the open (a wall's side, an
    // overhang's underside), where it rises up through a surface (the next
    // point is above it, but it was higher than the path's last point: the
    // roof is in between), or where it is still under cover at the top.
    // Starting under cover, it blows in only within the first point (0.6 m
    // sideways): seen from above a wall and an open overhang are the same
    // (the topmost surface over both), so deeper in, under a roof, behind a
    // wall or a door, it stays dry; the rain still blows in a little at a
    // doorway or under an awning.
    var under = straight > 0.5;
    var last_z = world.z;
    for (var i = 0; i < rain_path_points(); i++) {
        let dz = rain_path_up(i, slope);
        let p = world + vec3<f32>(-s * dz, dz);
        let top = rain_surface_height(p.xy, p.z);
        let now = top > p.z + 0.05;
        if (now && !under) { return 1.0; }
        if (!now && under && top > last_z) { return 1.0; }
        if (i == 0 && now && under) { return 1.0; }
        under = now;
        last_z = p.z;
    }
    return select(0.0, 1.0, under);
}

// The light local lights give a drop: some all around it, much more when the
// lamp is behind it seen from the camera (the halo of rain around a street
// light). Point lights only; projectors are left out of the prototype.
fn rain_lamps(world: vec3<f32>, frag: vec2<f32>, view: vec3<f32>) -> vec3<f32> {
    var lights = light_walk(world, frag);
    var sum = vec3<f32>(0.0);
    for (var i = next_light(&lights); i >= 0; i = next_light(&lights)) {
        let lt = frame.lights[i];
        let to_l = lt.pos_radius.xyz - world;
        let dist = length(to_l);
        let radius = lt.pos_radius.w;
        if (dist >= radius) { continue; }
        let atten = ll_light_atten(dist / radius, lt.color_falloff.w);
        let behind = max(dot(-view, to_l / max(dist, 1e-4)), 0.0);
        sum += lt.color_falloff.rgb * atten * (0.06 + pow(behind, 8.0) * 1.1);
    }
    return sum;
}

@fragment
fn fs_rain(in: RainOut) -> @location(0) vec4<f32> {
    return rain_streak(in, 0.25);
}

// A drop seen as a streak of water: bends the scene behind, reflects the
// sky, catches the sun and the lamps. `soft`: how far (m) it fades into what
// is behind it.
// A snowflake: a soft white disc lit by the sky, the sun and the lamps
// around (no glass: it scatters the light instead of bending it).
fn snow_flake(in: RainOut, soft: f32) -> vec4<f32> {
    if (in.life <= 0.001) { discard; }
    if (in.world.z < frame.params.y || camera_underwater()) { discard; }
    let d = length(in.uv);
    var alpha = (1.0 - smoothstep(0.35, 1.0, d)) * in.life * 0.85;
    if (alpha <= 0.002) { discard; }
    let view = normalize(frame.camera_pos.xyz - in.world);
    let ambient = frame.sky_zenith.rgb * 0.55 + frame.sky_horizon.rgb * 0.45;
    // lit from all sides; a little brighter seen against the sun (forward
    // scattering through the ice)
    let toward_sun = max(dot(-view, frame.sun_dir.xyz), 0.0);
    let sun = frame.sun_color.rgb * frame.sun_dir.w * (0.3 * max(frame.sun_dir.z, 0.0) + 0.4 * pow(toward_sun, 6.0));
    let lamps = rain_lamps(in.world, in.clip.xy, view);
    let color = ambient * 0.95 + sun + lamps * 0.7;
    alpha *= 1.0 - rain_sheltered_slanted(in.world);
    let suv = screen_uv(in.clip.xy);
    let depth = scene_depth_at(suv);
    if (depth > 0.0) {
        let behind = world_from_depth(suv, depth);
        let cam = frame.camera_pos.xyz;
        alpha *= clamp((distance(behind, cam) - distance(in.world, cam)) / soft, 0.0, 1.0);
    }
    if (alpha < 0.003) { discard; }
    return vec4<f32>(apply_fog(color, in.world) * alpha, alpha);
}

fn rain_streak(in: RainOut, soft: f32) -> vec4<f32> {
    if (snowing()) { return snow_flake(in, soft); }
    if (in.life <= 0.001) { discard; }
    // no rain under the water, nor seen from under it
    if (in.world.z < frame.params.y || camera_underwater()) { discard; }
    // a thin cylinder of water seen from the side: its normal sweeps from
    // the side to the camera across the streak; its ends taper
    let across = in.uv.x;
    let r = 1.0 - across * across;
    if (r <= 0.0) { discard; }
    let view = normalize(frame.camera_pos.xyz - in.world);
    let normal = normalize(in.side * across + view * sqrt(r));
    let taper = 1.0 - smoothstep(0.55, 1.0, abs(in.uv.y));
    let fresnel = 0.02037 + 0.97963 * pow(1.0 - max(dot(normal, view), 0.0), 5.0);

    // what is behind, bent through the drop
    let suv = screen_uv(in.clip.xy);
    let bend = vec2<f32>(dot(normal, frame.cam_right.xyz), -dot(normal, frame.cam_up.xyz)) * 0.012;
    let transmitted = textureSampleLevel(scene_tex, lin_clamp, clamp(suv + bend, vec2<f32>(0.001), vec2<f32>(0.999)), 0.0).rgb;
    // the sky it reflects, and the sun shining through it from behind
    let reflection = reflect(-view, normal);
    let reflected = sky_color(vec3<f32>(reflection.xy, abs(reflection.z)));
    let toward_sun = max(dot(-view, frame.sun_dir.xyz), 0.0);
    let glint = frame.sun_color.rgb * frame.sun_dir.w * (pow(toward_sun, 12.0) * 1.5 + pow(toward_sun, 3.0) * 0.15);
    let ambient = frame.sky_horizon.rgb * 0.12;
    let lamps = rain_lamps(in.world, in.clip.xy, view);
    let color = mix(transmitted * 1.04, reflected, fresnel) + (glint + ambient) * (0.35 + fresnel) + lamps * (0.3 + fresnel * 0.5);

    // drops a lamp lights stand out of the dark
    let lit = min(dot(lamps, vec3<f32>(0.2126, 0.7152, 0.0722)) * 0.12, 0.15);
    var alpha = taper * sqrt(r) * (0.22 + fresnel * 0.55 + lit) * in.life;
    alpha *= 1.0 - rain_sheltered_slanted(in.world);
    // soft where a drop meets the ground or a wall behind it
    let depth = scene_depth_at(suv);
    var over_water = false;
    if (depth > 0.0) {
        let behind = world_from_depth(suv, depth);
        let cam = frame.camera_pos.xyz;
        alpha *= clamp((distance(behind, cam) - distance(in.world, cam)) / soft, 0.0, 1.0);
        over_water = behind.z < frame.params.y - 0.02;
    }
    if (alpha < 0.003) { discard; }
    if (over_water) {
        // the scene copy holds what is under the water there (the water is
        // drawn after it): no bending, only the light the drop adds
        let lit_only = mix(vec3<f32>(0.0), reflected, fresnel) + (glint + ambient) * (0.35 + fresnel) + lamps * (0.3 + fresnel * 0.5);
        return vec4<f32>(apply_fog(lit_only, in.world) * alpha, 0.0);
    }
    return vec4<f32>(apply_fog(color, in.world) * alpha, alpha);
}

// --------------------------------------------------- wet ground (prototype)
// A screen pass over what scene pass A drew: each pixel's place and facing
// come from the depth prepass; where it faces up and the shelter map sees it
// open to the sky, it is drawn wet: darker, with the sky in it. Flat spots of
// a noise pattern collect puddles: mirrors for the sky and the lamps, broken
// by ripple rings.

struct RainWetOut {
    @builtin(position) clip: vec4<f32>,
}

@vertex
fn vs_rain_wet(@builtin(vertex_index) vertex: u32) -> RainWetOut {
    let p = vec2<f32>(f32((vertex << 1u) & 2u), f32(vertex & 2u));
    var out: RainWetOut;
    out.clip = vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
    return out;
}

// The Weather quality setting: 0 low, 1 medium, 2 high.
fn rain_quality() -> i32 {
    return i32(frame.rain_look.z + 0.5);
}

// How much of the rings a pixel can show: their crests are about 10 cm
// apart, so a pixel covering more than a few cm of the surface (far, or at a
// grazing angle) would turn them into sparkle; they fade out instead.
fn rain_ring_detail(footprint: f32) -> f32 {
    return 1.0 - smoothstep(0.015, 0.045, footprint);
}

// Ripple rings: one drop per 0.6 m cell, every 0.9 s at a random time and
// place; the normal tilts across each ring's expanding crest. The cells'
// lattice is turned to an angle of its own for each layer (`salt`: about
// 25, 65 and 12 degrees off the world's axes, a square lattice repeating
// every 90; a salt near an axis brings its rows back) and bent
// by slow noise (up to half a cell each way): square cells along the world's
// axes set the drops out at an even spacing, which showed as a grid along a
// lamp's reflection.
// The bend of the rings' lattice at `xy` (-0.5..0.5 each way), worked
// out once for all the layers.
fn rain_ripple_bend(xy: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(water_fx_noise(xy * 0.35 + vec2<f32>(3.7, 9.1)), water_fx_noise(xy * 0.35 + vec2<f32>(11.3, 1.9))) - 0.5;
}

fn rain_ripples_layer(world_xy: vec2<f32>, time: f32, cell: f32, period: f32, salt: u32, bend: vec2<f32>) -> vec2<f32> {
    let angle = 0.43 + f32(salt % 1009u) * 0.0061;
    let ca = cos(angle);
    let sa = sin(angle);
    let xy = vec2<f32>(ca * world_xy.x + sa * world_xy.y, ca * world_xy.y - sa * world_xy.x) + bend * cell;
    let base = floor(xy / cell);
    var slope = vec2<f32>(0.0);
    for (var j = -1; j <= 1; j++) {
        for (var i = -1; i <= 1; i++) {
            let c = base + vec2<f32>(f32(i), f32(j));
            let cell_seed = u32(i32(c.x) * 73856093) ^ u32(i32(c.y) * 19349663) ^ salt;
            // each cell's drops come at their own pace, and each lands
            // somewhere new, bigger or smaller, or not at all (a third of
            // the time): no grid shows
            let own = period * (0.7 + 0.6 * rain_rand(cell_seed + 7u));
            let phase = time / own + rain_rand(cell_seed + 2u);
            let age = fract(phase);
            let seed = cell_seed ^ (u32(i32(floor(phase))) * 2654435761u);
            if (rain_rand(seed + 5u) < 0.33) { continue; }
            let offset = vec2<f32>(rain_rand(seed), rain_rand(seed + 1u));
            let size = 0.5 + rain_rand(seed + 3u);
            let centre = (c + offset) * cell;
            let d = xy - centre;
            let dist = length(d);
            let radius = age * cell * 0.58 * size;
            let edge = (dist - radius) * 28.0;
            let ring = exp(-edge * edge) * (1.0 - age) * min(size, 1.0);
            slope += d / max(dist, 1e-4) * ring * sin((dist - radius) * 60.0);
        }
    }
    // back from the lattice's turn to the world's axes
    return vec2<f32>(ca * slope.x - sa * slope.y, sa * slope.x + ca * slope.y);
}

// The chop of a downpour, as the slope of two layers of smooth noise (about
// 17 and 10 cm across) drifting different ways, each turned off the world's
// axes: no crest runs on, so nothing lines up (regular waves, even four at
// odd angles, still drew bands across a lamp's reflection).
fn rain_chop_layer(xy: vec2<f32>, angle: f32, scale: f32, drift: vec2<f32>) -> vec2<f32> {
    let ca = cos(angle);
    let sa = sin(angle);
    let p = vec2<f32>(ca * xy.x + sa * xy.y, ca * xy.y - sa * xy.x) * scale + drift;
    // the slope of water_fx_noise worked out with it, from its four corners
    let i = floor(p);
    let f = p - i;
    let w = f * f * (3.0 - 2.0 * f);
    let dw = 6.0 * f * (1.0 - f);
    let a = water_fx_hash(i).x;
    let b = water_fx_hash(i + vec2<f32>(1.0, 0.0)).x;
    let c = water_fx_hash(i + vec2<f32>(0.0, 1.0)).x;
    let d = water_fx_hash(i + vec2<f32>(1.0, 1.0)).x;
    let k = a - b - c + d;
    let g = vec2<f32>(dw.x * (b - a + k * w.y), dw.y * (c - a + k * w.x));
    return vec2<f32>(ca * g.x - sa * g.y, sa * g.x + ca * g.y);
}

fn rain_chop(xy: vec2<f32>, time: f32) -> vec2<f32> {
    return (rain_chop_layer(xy, 0.61, 6.0, vec2<f32>(time * 1.7, -time * 1.1))
        + rain_chop_layer(xy, 2.13, 10.0, vec2<f32>(-time * 2.3, time * 1.9) + 17.0) * 0.7) * 1.1;
}

// A surface of standing water in rain of strength `heavy`: the rings get
// denser as it rains harder (two more layers of them, smaller and quicker,
// come in), and a downpour churns it (a fine, fast chop), so that its
// reflections break up instead of staying a mirror. In a downpour the
// rings give way to the chop: so many drops land that no single ring
// stands out. `detail`: what the pixels can show of it (`rain_ring_detail`).
fn rain_water_churn(xy: vec2<f32>, time: f32, heavy: f32, detail: f32) -> vec2<f32> {
    // the layers the Weather quality draws: one at Low, two at Medium
    let quality = rain_quality();
    let bend = rain_ripple_bend(xy);
    var slope = rain_ripples_layer(xy, time, 0.6, 0.9, 0u, bend);
    if (quality >= 1 && heavy > 0.25) {
        slope += rain_ripples_layer(xy + vec2<f32>(0.21, 0.37), time, 0.37, 0.7, 0x165667b1u, bend) * smoothstep(0.25, 0.65, heavy);
    }
    if (quality >= 2 && heavy > 0.55) {
        slope += rain_ripples_layer(xy + vec2<f32>(0.53, 0.11), time, 0.23, 0.55, 0x85ebca6bu, bend) * smoothstep(0.55, 0.95, heavy);
    }
    slope *= 1.0 - 0.5 * smoothstep(0.6, 1.0, heavy);
    slope += rain_chop(xy, time) * 0.2 * heavy * heavy;
    return slope * detail;
}

// The mist of a downpour over standing water: the splashes of the drops
// whiten a thin layer above it, seen the more the flatter it is looked
// across (the longer the path through it). 0 in light rain.
fn rain_splash_mist(heavy: f32, view_up: f32) -> f32 {
    let h = smoothstep(0.35, 1.0, heavy);
    let path = 0.1 / max(abs(view_up), 0.05);
    return (1.0 - exp(-path * 2.0 * h)) * 0.25;
}

// The splash mist dulls what it covers rather than lighting it: by
// `amount`, its colours go grey at the brightness they had (a mix to the
// sky's grey lifted the dark water by a fifth), which with the rough
// surface takes the contrast out of the reflections. A touch of the sky's
// hue, held near grey: a night or sunset sky would tint the water blue or
// orange. Dry water (amount 0) is returned as it is.
fn rain_dull(c: vec3<f32>, amount: f32) -> vec3<f32> {
    if (amount <= 0.0) { return c; }
    let lum = vec3<f32>(0.2126, 0.7152, 0.0722);
    let sky = frame.sky_horizon.rgb * 0.75 + frame.sky_zenith.rgb * 0.25;
    let hue = select(vec3<f32>(1.0), clamp(sky / max(dot(sky, lum), 1e-4), vec3<f32>(0.8), vec3<f32>(1.25)), dot(sky, lum) > 1e-4);
    return mix(c, dot(c, lum) * mix(vec3<f32>(1.0), hue, 0.3), amount);
}

// The screen position of `p` and how far behind what the depth prepass
// saw there it is (m, along the view; > 0: behind it). w < 0: off screen.
fn rain_reflect_probe(p: vec3<f32>) -> vec4<f32> {
    let clip = world_clip(p);
    if (clip.w <= 0.0) { return vec4<f32>(0.0, 0.0, 0.0, -1.0); }
    let ndc = clip.xy / clip.w;
    let suv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if (suv.x < 0.0 || suv.x > 1.0 || suv.y < 0.0 || suv.y > 1.0) { return vec4<f32>(0.0, 0.0, 0.0, -1.0); }
    let d = scene_depth_at(suv);
    if (d <= 0.0) { return vec4<f32>(suv, -1e9, 1.0); }
    let cam = frame.camera_pos.xyz;
    return vec4<f32>(suv, distance(p, cam) - distance(world_from_depth(suv, d), cam), 1.0);
}

// What a puddle mirrors along `r`: a march through the depth prepass. A
// hit is where the ray passes from in front of a surface to behind it,
// refined to where it crosses, and only if that surface is thin there;
// a ray that slips behind an object's edge is not the object (each
// object's reflection would grow a fringe, speckled by the ripples).
fn rain_puddle_reflection(world: vec3<f32>, r: vec3<f32>) -> vec3<f32> {
    let cam = frame.camera_pos.xyz;
    let start = distance(world, cam);
    // the Weather quality: no march at Low (the sky only), a shorter one
    // at Medium (12 steps reach about 30 m, 20 about 280 m)
    let quality = rain_quality();
    let steps = select(select(20, 12, quality == 1), 0, quality <= 0);
    var t = 0.2;
    var prev_t = 0.0;
    var prev_gap = -1.0;
    for (var k = 0; k < steps; k++) {
        let probe = rain_reflect_probe(world + r * t);
        if (probe.w < 0.0) { break; }
        let gap = probe.z;
        if (gap > 0.0 && prev_gap <= 0.0) {
            // crossed between prev_t and t: halve down to it
            var lo = prev_t;
            var hi = t;
            var at = probe;
            for (var b = 0; b < 5; b++) {
                let mid = (lo + hi) * 0.5;
                let m = rain_reflect_probe(world + r * mid);
                if (m.w < 0.0) { break; }
                if (m.z > 0.0) { hi = mid; at = m; } else { lo = mid; }
            }
            // and only something no nearer the camera than the puddle: the
            // ray goes away from it, it never meets what stands in front
            // (a leg just before a puddle is on screen where the ray is,
            // only just in front of it)
            let surface = distance(world + r * hi, cam) - at.z;
            if (at.z < 0.08 + hi * 0.02 && surface > start - 0.05) {
                return textureSampleLevel(scene_tex, lin_clamp, at.xy, 0.0).rgb;
            }
        }
        prev_gap = gap;
        prev_t = t;
        t *= 1.25;
    }
    return sky_color(vec3<f32>(r.xy, abs(r.z)));
}

// Lamps in wet ground: a highlight per point light, stretched toward the
// viewer into a streak, as on a wet road at night: the film and the
// ripples tilt it every way, but only tilts along the line of sight move
// the reflection much (`across`, `along`: how far it spreads each way, a
// slope's tangent). Sharp in puddles, softer on damp ground.
fn rain_wet_lamps(world: vec3<f32>, frag: vec2<f32>, n: vec3<f32>, view: vec3<f32>, across: f32, along: f32) -> vec3<f32> {
    var t = view - n * dot(view, n);
    t = select(normalize(t), vec3<f32>(1.0, 0.0, 0.0), dot(t, t) < 1e-6);
    let b = cross(n, t);
    let peak = 0.35 / sqrt(across * along);
    var lights = light_walk(world, frag);
    var sum = vec3<f32>(0.0);
    for (var i = next_light(&lights); i >= 0; i = next_light(&lights)) {
        let lt = frame.lights[i];
        let to_l = lt.pos_radius.xyz - world;
        let dist = length(to_l);
        if (dist >= lt.pos_radius.w) { continue; }
        let l = to_l / max(dist, 1e-4);
        if (dot(l, n) <= 0.0) { continue; }
        let atten = ll_light_atten(dist / lt.pos_radius.w, lt.color_falloff.w);
        let h = normalize(l + view);
        let hn = max(dot(h, n), 1e-3);
        let sx = dot(h, b) / (across * hn);
        let sy = dot(h, t) / (along * hn);
        sum += lt.color_falloff.rgb * atten * exp(-(sx * sx + sy * sy)) * peak;
    }
    return sum;
}

// The facing from the depth: the nearer neighbour on each axis (no seams
// at edges). Flat on each triangle.
fn rain_depth_normal(uv: vec2<f32>, world: vec3<f32>) -> vec3<f32> {
    let px = frame.screen.zw;
    let r0 = world_from_depth(uv + vec2<f32>(px.x, 0.0), scene_depth_at(uv + vec2<f32>(px.x, 0.0))) - world;
    let l0 = world - world_from_depth(uv - vec2<f32>(px.x, 0.0), scene_depth_at(uv - vec2<f32>(px.x, 0.0)));
    let d0 = world_from_depth(uv + vec2<f32>(0.0, px.y), scene_depth_at(uv + vec2<f32>(0.0, px.y))) - world;
    let u0 = world - world_from_depth(uv - vec2<f32>(0.0, px.y), scene_depth_at(uv - vec2<f32>(0.0, px.y)));
    let dx = select(l0, r0, dot(r0, r0) < dot(l0, l0));
    let dy = select(u0, d0, dot(d0, d0) < dot(u0, u0));
    var n = normalize(cross(dx, dy));
    if (dot(n, frame.camera_pos.xyz - world) < 0.0) { n = -n; }
    return n;
}

// The wetness memory (renderer.rs `RainWet`): for each cell of a square
// around the camera (`frame.rain_wet`), the height above which surfaces are
// wet (x: the topmost surface the rain reaches, which cover that stays
// raises only slowly, so that an umbrella passing leaves the ground wet) and
// how wet they are (y: rising while it rains, drying for minutes after).
@group(0) @binding(27) var rain_wetness: texture_2d<f32>;

// One frame of the memory: the last one, moved with its square, and the
// shelter map's topmost surface now.
@fragment
fn fs_rain_wet_update(in: RainWetOut) -> @location(0) vec4<f32> {
    let size = f32(textureDimensions(rain_wetness).x);
    let extent = frame.rain_wet.z;
    let xy = frame.rain_wet.xy + in.clip.xy / size * extent;
    let step = frame.rain_wet_step;
    let dt = max(step.z, 0.0);
    var wet_h = 1e9;
    var amount = 0.0;
    var snow_depth = 0.0;
    var known = false;
    if (step.z >= 0.0) {
        let uv = (xy - step.xy) / extent;
        if (all(uv >= vec2<f32>(0.0)) && all(uv < vec2<f32>(1.0))) {
            let s = textureLoad(rain_wetness, vec2<i32>(uv * size), 0);
            wet_h = s.x;
            amount = s.y;
            snow_depth = s.z;
            known = true;
        }
    }
    // what falls (rain or snow) moves the height it reaches; only rain wets
    let falling = frame.rain.x;
    let heavy = rain_liquid();
    // slanted in the wind: ground in the lee of cover stays dry
    let top = rain_reached_height(xy, frame.camera_pos.z);
    // the snow lies on the topmost surface, and only where the slanted snow
    // reaches it (not in the lee of cover)
    let surface = rain_surface_height(xy, frame.camera_pos.z);
    let seen = top > -1e8 && surface > -1e8;
    // its share of the snow: all of it in the open, less in the lee of
    // cover upwind, the less the deeper the lee (how far above the surface
    // the slanted snow passes there): the slow snow's path is shallow in
    // the wind, so even a low kerb puts metres behind it in the lee, and a
    // town is lee almost everywhere; it fills in toward the open over a
    // metre and a half of lee (behind a wall, little; past a kerb, most).
    // Were the lee kept bare as long as it snows, the shelter map's square
    // stayed bare around me while all beyond it took the region's snow.
    let share = select(1.0, 1.0 - smoothstep(0.05, 1.5, top - surface), seen);
    if (!known) {
        // new here (the camera came this way): as wet, and as snowed on, as
        // everywhere else in the open, as if it had been seen all along
        wet_h = select(-1e9, top, top > -1e8);
        amount = step.w;
        // beyond the shelter map's reach (not seen yet): as everywhere in
        // the open, until a real look
        snow_depth = frame.snow_cover.y * share;
    } else if (wet_h < -1e8 && top > -1e8) {
        // only assumed open so far (it came in beyond the shelter map's
        // reach): its first real look decides, at once
        wet_h = top;
        snow_depth *= share;
    } else if (falling > 0.0 && top > -1e8) {
        if (top < wet_h) {
            // something lower opened to the sky: reached from now
            wet_h = top;
        } else {
            // cover that stays: what is under it dries, slowly
            wet_h += (top - wet_h) * (1.0 - exp(-dt / 30.0));
        }
    }
    if (heavy > 0.0) {
        amount += (1.0 - amount) * (1.0 - exp(-dt * (0.5 + heavy) / 8.0));
    } else if (!puddles_frozen()) {
        // dries after; frozen, the water stays as ice
        amount *= exp(-dt / 120.0);
    }
    // the snow: it builds where it falls (the place's reached surface is
    // its topmost, so cover keeps it off), melts after it stops, the faster
    // in rain, which wets what it leaves
    // it builds slowly (about ten minutes to a full cover at full snow), in
    // the lee up to its share; while it snows it does not melt
    if (snowing() && falling > 0.0) {
        snow_depth += max(share - snow_depth, 0.0) * (1.0 - exp(-dt * falling / 600.0));
        // never less than its share of what lies everywhere in the open
        // (the snow so far: a region's weather gives its whole history, so
        // who comes in late sees what has built up)
        snow_depth = max(snow_depth, frame.snow_cover.y * share);
    } else {
        snow_depth *= exp(-dt / select(900.0, 120.0, snow_melting()));
    }
    return vec4<f32>(wet_h, amount, snow_depth, 1.0);
}

// How wet the surface at `world` is from the memory (0..1, blended between
// cells); -1 outside it.
// The memory's cell at `world`, for AURORA_RAIN_DEBUG: yellow, outside the
// memory; red, only assumed open (seen beyond the shelter map); green, wet
// by the memory, blue, dry (under cover); brighter, the wetter.
fn rain_debug_color(world: vec3<f32>) -> vec4<f32> {
    let extent = frame.rain_wet.z;
    let size = textureDimensions(rain_wetness).x;
    let pos = (world.xy - frame.rain_wet.xy) / extent * f32(size);
    if (extent <= 0.0 || any(pos < vec2<f32>(0.0)) || any(pos >= vec2<f32>(f32(size)))) {
        return vec4<f32>(0.6, 0.6, 0.0, 0.6);
    }
    let s = textureLoad(rain_wetness, vec2<i32>(pos), 0);
    if (s.x < -1e8) { return vec4<f32>(0.7, 0.0, 0.0, 0.6) * (0.4 + 0.6 * s.y); }
    let open = smoothstep(-0.3, -0.05, world.z - s.x);
    return vec4<f32>(vec3<f32>(0.0, open, 1.0 - open) * (0.3 + 0.7 * s.y) * 0.6, 0.6);
}

// Why the snow lies or not at `world` (facing `n`), for AURORA_RAIN_DEBUG=snow:
// white, deep snow's own surface; red, none in the memory there (beyond it,
// or none has built up); yellow, too steep by the surface's facing; blue,
// off the surface the shelter map has there (under cover, or above it: what
// stands there is not in the map), purple the same beyond the near map, by
// the height the memory keeps; green, lying (brighter, deeper; darker
// beyond the near map).
fn snow_debug_color(world: vec3<f32>, n: vec3<f32>) -> vec4<f32> {
    if (on_deep_snow(world)) { return vec4<f32>(0.6, 0.6, 0.6, 0.6); }
    let raw = snow_memory_depth(world.xy);
    if (raw <= 0.002) { return vec4<f32>(0.6, 0.0, 0.0, 0.6); }
    if (smoothstep(0.55, 0.85, n.z) < 0.5) { return vec4<f32>(0.6, 0.5, 0.0, 0.6); }
    let near = rain_shelter_texel(world.xy, world.z).z > 0.5;
    let lying = snow_lying(world + n * 0.05);
    if (lying < 0.5 * raw) {
        return select(vec4<f32>(0.35, 0.0, 0.5, 0.6), vec4<f32>(0.0, 0.15, 0.6, 0.6), near);
    }
    return vec4<f32>(0.0, (0.25 + 0.35 * raw) * select(0.6, 1.0, near), 0.0, 0.6);
}

fn rain_wet_memory(world: vec3<f32>) -> f32 {
    let extent = frame.rain_wet.z;
    if (extent <= 0.0) { return -1.0; }
    let size = textureDimensions(rain_wetness).x;
    let pos = (world.xy - frame.rain_wet.xy) / extent * f32(size) - 0.5;
    if (any(pos < vec2<f32>(0.0)) || any(pos > vec2<f32>(f32(size - 1u)))) { return -1.0; }
    let i = vec2<i32>(floor(pos));
    let f = fract(pos);
    var w = vec4<f32>(0.0);
    let offs = array<vec2<i32>, 4>(vec2<i32>(0, 0), vec2<i32>(1, 0), vec2<i32>(0, 1), vec2<i32>(1, 1));
    // (the last row and column: their neighbour clamped, weighted zero)
    let last = vec2<i32>(i32(size) - 1);
    for (var k = 0; k < 4; k++) {
        let s = textureLoad(rain_wetness, min(i + offs[k], last), 0);
        w[k] = smoothstep(-0.3, -0.05, world.z - s.x) * s.y;
    }
    return mix(mix(w.x, w.y, f.x), mix(w.z, w.w, f.x), f.y);
}

// The terrain's heights around the camera (viewer scene/rain_ground.rs):
// `frame.rain` yz its corner, w its size (0: none).
@group(0) @binding(26) var rain_ground: texture_2d<f32>;

// The terrain's height at `xy` (bilinear between half-metre cells); -1e9
// outside the square or the regions.
fn rain_terrain(xy: vec2<f32>) -> f32 {
    let extent = frame.rain.w;
    if (extent <= 0.0) { return -1e9; }
    let uv = (xy - frame.rain.yz) / extent;
    if (any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0))) { return -1e9; }
    let size = i32(textureDimensions(rain_ground).x);
    let pos = clamp(uv * f32(size) - 0.5, vec2<f32>(0.0), vec2<f32>(f32(size - 1)));
    let i = vec2<i32>(floor(pos));
    let j = min(i + vec2<i32>(1), vec2<i32>(size - 1));
    let f = fract(pos);
    let a = textureLoad(rain_ground, i, 0).x;
    let b = textureLoad(rain_ground, vec2<i32>(j.x, i.y), 0).x;
    let c = textureLoad(rain_ground, vec2<i32>(i.x, j.y), 0).x;
    let d = textureLoad(rain_ground, j, 0).x;
    if (min(min(a, b), min(c, d)) < -1e3) { return -1e9; }
    return mix(mix(a, b, f.x), mix(c, d, f.x), f.y);
}

// How deep the terrain's dip at `xy` is: how much lower than the ground
// 1.5 m around it (> 0 in a hollow, < 0 on a hump), and how steep it is
// there (w of the result: rise over run).
fn rain_terrain_shape(xy: vec2<f32>, h: f32) -> vec2<f32> {
    var around = 0.0;
    for (var k = 0; k < 8; k++) {
        let a = f32(k) * 0.7853982;
        around += rain_terrain(xy + vec2<f32>(cos(a), sin(a)) * 1.5);
    }
    let gx = rain_terrain(xy + vec2<f32>(0.5, 0.0)) - rain_terrain(xy - vec2<f32>(0.5, 0.0));
    let gy = rain_terrain(xy + vec2<f32>(0.0, 0.5)) - rain_terrain(xy - vec2<f32>(0.0, 0.5));
    return vec2<f32>(around / 8.0 - h, length(vec2<f32>(gx, gy)));
}

// The ground's shape over about 30 cm around a point, from the depth: its
// facing across several triangles (xyz), how much higher the point is than
// around it (w: > 0 on a bump, < 0 in a dip); none (w 1e3) where both
// points of a side are off the ground (holes in foliage, a narrow gap).
// A point around that is on something standing on the ground (a box's side,
// a stem: much steeper than ground can be) is left out, its opposite stands
// for it mirrored, so that objects keep no dry ring around them.
fn rain_area_shape(uv: vec2<f32>, world: vec3<f32>) -> vec4<f32> {
    let cam = frame.camera_pos.xyz;
    let dist = max(distance(world, cam), 0.5);
    let r = clamp(0.3 * frame.screen.y / (1.15 * dist), 2.0, 40.0);
    let o = r * frame.screen.zw;
    var pr = world_from_depth(uv + vec2<f32>(o.x, 0.0), scene_depth_at(uv + vec2<f32>(o.x, 0.0)));
    var pl = world_from_depth(uv - vec2<f32>(o.x, 0.0), scene_depth_at(uv - vec2<f32>(o.x, 0.0)));
    var pd = world_from_depth(uv + vec2<f32>(0.0, o.y), scene_depth_at(uv + vec2<f32>(0.0, o.y)));
    var pu = world_from_depth(uv - vec2<f32>(0.0, o.y), scene_depth_at(uv - vec2<f32>(0.0, o.y)));
    let n0 = rain_depth_normal(uv, world);
    var br = rain_off_ground(world, pr) || rain_off_plane(world, n0, pr);
    var bl = rain_off_ground(world, pl) || rain_off_plane(world, n0, pl);
    var bd = rain_off_ground(world, pd) || rain_off_plane(world, n0, pd);
    var bu = rain_off_ground(world, pu) || rain_off_plane(world, n0, pu);
    // a lopsided pair: the side much higher or lower than the other is on
    // something else (a plank's or a stone's edge, a low box)
    let zr = abs(pr.z - world.z);
    let zl = abs(pl.z - world.z);
    let zd = abs(pd.z - world.z);
    let zu = abs(pu.z - world.z);
    if (!br && !bl) {
        br = zr > zl * 2.0 + 0.02;
        bl = zl > zr * 2.0 + 0.02;
    }
    if (!bd && !bu) {
        bd = zd > zu * 2.0 + 0.02;
        bu = zu > zd * 2.0 + 0.02;
    }
    if ((br && bl) || (bd && bu)) { return vec4<f32>(0.0, 0.0, 1.0, 1e3); }
    if (br) { pr = world * 2.0 - pl; }
    if (bl) { pl = world * 2.0 - pr; }
    if (bd) { pd = world * 2.0 - pu; }
    if (bu) { pu = world * 2.0 - pd; }
    var n = normalize(cross(pr - pl, pd - pu));
    if (dot(n, cam - world) < 0.0) { n = -n; }
    return vec4<f32>(n, world.z - (pr.z + pl.z + pd.z + pu.z) * 0.25);
}

// A point around is not on the same ground: rising or dropping more than
// about 14 degrees (and 2 cm) from the point; ground that water pools on is
// flatter, so a point on something standing on it (in front of it too: a
// mushroom's cap a metre nearer the camera) is left out.
// `p` is off the plane of the surface at `world` (facing `n`): something in
// front of it or behind (a leg, a step), even where it is not much higher
// for how far away it is
fn rain_off_plane(world: vec3<f32>, n: vec3<f32>, p: vec3<f32>) -> bool {
    let d = p - world;
    return abs(dot(d, n)) > 0.03 + 0.08 * length(d);
}

fn rain_off_ground(world: vec3<f32>, p: vec3<f32>) -> bool {
    return abs(p.z - world.z) > 0.25 * length(p.xy - world.xy) + 0.02;
}

// A surface in the rain. `n`: its smooth facing; `porosity` 0 (glass,
// metal, polished stone: water stays on top, a mirror-like film) to 1
// (grass, soil, cloth: water soaks in, darker and barely shinier), after
// Lagarde's wet surfaces; `level_only`: the facing is only known per
// triangle, so only near-level ground is drawn wet (no facets on avatars).
fn rain_wet_surface(clip: vec2<f32>, uv: vec2<f32>, world: vec3<f32>, n: vec3<f32>, porosity: f32, level_only: bool, build_level: f32) -> vec4<f32> {
    let cam = frame.camera_pos.xyz;
    let dist = distance(world, cam);
    // the cheap reasons to leave a pixel first (no water standing, too far,
    // dry here): the area's shape below reads eight depths
    // the standing water: how long and hard it has rained, not the rain now
    let heavy = frame.rain_wet.w;
    let far = frame.rain_look.y;
    if (heavy <= 0.0 || dist > far || (!level_only && build_level < 0.5)) { return vec4<f32>(0.0); }
    // how wet: the memory (wet for a while after the rain, and under cover
    // that only passed), else the shelter now
    var open = rain_wet_memory(world + n * 0.05);
    if (open < 0.0) { open = (1.0 - rain_sheltered_slanted(world + n * 0.08)) * step(1e-4, rain_liquid()); }
    if (open < 0.01) { return vec4<f32>(0.0); }
    let raining = rain_liquid();
    let area = rain_area_shape(uv, world);
    let smooth_area = area.w < 100.0;
    // per triangle facings (no G-buffer): only smooth, near-level ground,
    // judged over the area, not the triangle
    let up = select(smoothstep(0.5, 0.85, build_level), smoothstep(0.95, 0.985, area.z) * select(0.0, 1.0, smooth_area), level_only);
    let reach = up * open * (1.0 - smoothstep(far * 0.75, far, dist));
    if (reach < 0.01) { return vec4<f32>(0.0); }

    let view = normalize(cam - world);
    let base = textureSampleLevel(scene_tex, lin_clamp, uv, 0.0).rgb;
    let lum = vec3<f32>(0.2126, 0.7152, 0.0722);

    // puddles: the low spots of a noise pattern, tiny in a drizzle and
    // spreading as the rain gets heavier; water only pools within about 8
    // degrees of level, its surface level whatever the ground below is
    // shaped like, broken only by the ripples
    let shape = water_fx_noise(world.xy * 0.16) * 0.7 + water_fx_noise(world.xy * 0.55) * 0.3;
    // judged over the area: the blobs' shapes, not the triangles', make the
    // edges; water runs off bumps (a rock's top) and gathers in dips
    var puddle = 0.0;
    // how far inside the puddle's edge a point is, in the pattern's units
    // (0 at the edge, about 0.1 a hand's width in): the ice's rim
    var inside = 0.0;
    let terrain = rain_terrain(world.xy);
    // in snow the switch is the lying snow's: the puddles left are ice,
    // with the Ice setting
    let puddles_on = select(frame.rain_look.x > 0.5, puddles_frozen(), snowing());
    if (!puddles_on) {
        // puddles off (the weather settings)
    } else if (terrain > -1e8 && abs(world.z - terrain) < 0.12) {
        // on the terrain: the blobs of the builds' puddles, moved by the
        // heightmap: a dip fills sooner (2 cm deeper counts as much as a
        // tenth of the pattern), a hump later, steep ground never
        let ts = rain_terrain_shape(world.xy, terrain);
        let pool_level = mix(0.78, 0.53, sqrt(heavy));
        let flat_ground = 1.0 - smoothstep(0.12, 0.25, ts.y);
        inside = shape + clamp(ts.x * 5.0, -0.3, 0.3) - pool_level;
        puddle = smoothstep(0.0, 0.05, inside) * flat_ground;
        puddle *= smoothstep(0.15, 0.4, open);
    } else {
        // on a build (a floor, a road, a roof): the screen's rules
        let pool_level = mix(0.78, 0.53, sqrt(heavy));
        let dip = clamp(-area.w * 4.0, 0.0, 0.15);
        let flat_area = smoothstep(0.95, 0.98, area.z) * select(0.0, 1.0, smooth_area) * (1.0 - smoothstep(0.0, 0.02, area.w))
            * smoothstep(0.985, 0.996, build_level);
        inside = shape + dip - pool_level;
        puddle = smoothstep(0.0, 0.05, inside) * flat_area;
        puddle *= smoothstep(0.15, 0.4, open);
    }

    // damp: how wet each spot is. The cracks hold water first (pixels
    // darker than their surroundings: the gaps between cobbles, the grain
    // of wood), then patches, then all of it as the rain gets heavier.
    let px = frame.screen.zw * 3.0;
    var around = 0.0;
    around += dot(textureSampleLevel(scene_tex, lin_clamp, uv + vec2<f32>(px.x, px.y), 0.0).rgb, lum);
    around += dot(textureSampleLevel(scene_tex, lin_clamp, uv + vec2<f32>(-px.x, px.y), 0.0).rgb, lum);
    around += dot(textureSampleLevel(scene_tex, lin_clamp, uv + vec2<f32>(px.x, -px.y), 0.0).rgb, lum);
    around += dot(textureSampleLevel(scene_tex, lin_clamp, uv + vec2<f32>(-px.x, -px.y), 0.0).rgb, lum);
    around *= 0.25;
    let luma = dot(base, lum);
    let crack = smoothstep(0.05, 0.3, (around - luma) / max(around, 1e-3));
    let patches = water_fx_noise(world.xy * 0.35 + vec2<f32>(17.0, 3.0));
    let soaked = clamp(heavy * 2.2 + crack * 0.6 + (patches - 0.5) * 0.5 - 0.15, 0.0, 1.0);

    // wet things are darker and their colours deeper (the water film stops
    // the light scattering off the surface's roughness), porous ones most
    let darker = base * mix(1.0, mix(0.82, 0.5, porosity), soaked);
    let deeper = max(mix(vec3<f32>(dot(darker, lum)), darker, 1.0 + 0.3 * soaked), vec3<f32>(0.0));
    // a film of water: a sheen of the sky and the lamps, faint on porous
    // ground; nothing is added where the sky would only lighten it into a
    // haze. The film evens out the surface's small bumps: its facing is
    // halfway to level, so the bevels of normal maps do not each catch a
    // highlight (bright outlines around every stone and leaf).
    let film = soaked * mix(0.35, 0.1, porosity);
    let nf = normalize(mix(n, vec3<f32>(0.0, 0.0, 1.0), 0.5));
    let rd = reflect(-view, nf);
    let fresnel_d = 0.02037 + 0.97963 * pow(1.0 - max(dot(nf, view), 0.0), 5.0);
    let sky = sky_color(vec3<f32>(rd.xy, abs(rd.z)));
    let sheen = max(sky * fresnel_d - deeper * 0.5, vec3<f32>(0.0)) * film;
    let glint_across = mix(0.05, 0.12, porosity);
    let glints = rain_wet_lamps(world, clip, nf, view, glint_across, glint_across * 4.0) * film * 0.15;
    var color = deeper + sheen + glints;

    if (puddle > 0.01 && puddles_frozen()) {
        // ice: a milky, frosted sheet rather than a mirror. Frost grows
        // from the rim, where the ice is thin and froze first, and thins
        // toward the middle; over all of it fine feathery crystals, streaks
        // at two angles (never blots of a coarse noise). The light it
        // scatters clouds what lies under it; its reflections are faint
        // but for the grazing ones, the lamps in it soft.
        let along = max(abs(view.z), 0.05);
        let footprint = dist * 1.15 * frame.screen.w / along;
        // the streaks are 46 cycles a metre across, the frost's bumps 31:
        // gone before a pixel spans half a cycle, else they shimmer
        let fine = 1.0 - smoothstep(0.004, 0.011, footprint);
        let fine_n = 1.0 - smoothstep(0.006, 0.016, footprint);
        let q = world.xy;
        let qa = vec2<f32>(dot(q, vec2<f32>(0.809, 0.588)), dot(q, vec2<f32>(-0.588, 0.809)));
        let qb = vec2<f32>(dot(q, vec2<f32>(-0.276, 0.961)), dot(q, vec2<f32>(-0.961, -0.276)));
        let streak = max(snow_noise(qa * vec2<f32>(7.0, 46.0)), snow_noise(qb * vec2<f32>(7.0, 46.0) + 13.0));
        // the crystals gather in drifts (a soft noise a metre or two
        // across), thickest near the rim
        let drifts = smoothstep(0.35, 0.85, snow_noise(qa * 0.6 + 4.0));
        let feather = mix(0.3, smoothstep(0.62, 0.97, streak), fine) * (0.25 + 0.75 * drifts);
        let rim = 1.0 - smoothstep(0.0, 0.14, inside);
        let frost = clamp(0.12 + rim * 0.75 + feather * (0.25 + 0.4 * rim), 0.0, 1.0);
        let frost_n = vec2<f32>(snow_noise(q * 31.0) - 0.5, snow_noise(q * 29.0 + 7.0) - 0.5) * fine_n;
        let ni = normalize(vec3<f32>(frost_n * 0.08 * (0.3 + frost), 1.0));
        let r = reflect(-view, ni);
        let fresnel = 0.02037 + 0.97963 * pow(1.0 - max(dot(ni, view), 0.0), 5.0);
        let mirrored = rain_puddle_reflection(world + vec3<f32>(0.0, 0.0, 0.02), r);
        let ice_tint = vec3<f32>(0.9, 0.95, 1.0);
        let sky_light = frame.sky_zenith.rgb * 0.6 + frame.sky_horizon.rgb * 0.4;
        // the clouded ice: what is under it, lightened by the light the ice
        // scatters back
        let milky = mix(base * 0.55, sky_light * 0.7, 0.35) * ice_tint;
        let glass = mix(milky, mirrored * ice_tint, 0.08 + fresnel * 0.55) + rain_wet_lamps(world, clip, ni, view, 0.04, 0.08) * 0.6;
        let rime = sky_light * 0.85 + base * 0.15;
        let ice = mix(glass, rime, frost * 0.8);
        color = mix(color, ice, puddle);
    } else if (puddle > 0.01) {
        let along = max(abs(dot(view, vec3<f32>(0.0, 0.0, 1.0))), 0.05);
        let footprint = dist * 1.15 * frame.screen.w / along;
        let ripple = rain_water_churn(world.xy, frame.camera_pos.w, raining, rain_ring_detail(footprint)) * puddle * sqrt(raining);
        let np = normalize(vec3<f32>(ripple * 0.06, 1.0));
        let r = reflect(-view, np);
        let fresnel = 0.02037 + 0.97963 * pow(1.0 - max(dot(np, view), 0.0), 5.0);
        let mirrored = rain_puddle_reflection(world + vec3<f32>(0.0, 0.0, 0.02), r);
        let pool = mix(base * 0.3, mirrored, 0.35 + fresnel * 0.6) + rain_wet_lamps(world, clip, np, view, 0.025, 0.06 + 0.14 * raining);
        color = mix(color, rain_dull(pool, rain_splash_mist(raining, view.z)), puddle);
    }
    let a = reach * max(smoothstep(0.0, 0.15, heavy), puddle);
    return vec4<f32>(color * a, a);
}

// The snow lying at `world` from the memory (0..1, blended between cells);
// none outside it.
fn snow_lying(world: vec3<f32>) -> f32 {
    let extent = frame.rain_wet.z;
    if (extent <= 0.0) { return 0.0; }
    let size = textureDimensions(rain_wetness).x;
    let pos = (world.xy - frame.rain_wet.xy) / extent * f32(size) - 0.5;
    if (any(pos < vec2<f32>(0.0)) || any(pos > vec2<f32>(f32(size - 1u)))) { return 0.0; }
    let i = vec2<i32>(floor(pos));
    let f = fract(pos);
    var w = vec4<f32>(0.0);
    let offs = array<vec2<i32>, 4>(vec2<i32>(0, 0), vec2<i32>(1, 0), vec2<i32>(0, 1), vec2<i32>(1, 1));
    for (var k = 0; k < 4; k++) {
        w[k] = textureLoad(rain_wetness, i + offs[k], 0).z;
    }
    let depth = mix(mix(w.x, w.y, f.x), mix(w.z, w.w, f.x), f.y);
    if (depth <= 0.002) { return 0.0; }
    // on the topmost surface the snow landed on (the shelter map's), not
    // above it nor below it: what stands there and is not in the map
    // (avatars, what moves) stays clear, what is under cover too; and the
    // wind turning does not move it (the height the rain reaches does).
    // Beyond the map's reach, the height the memory keeps there. Within
    // it, the texels around the point are weighed smoothly (below), so that
    // the snow lies up to walls, plants and the edges of cover with a soft
    // edge, never in the map's squares
    let st = rain_shelter_texel(world.xy, world.z);
    if (st.z < 0.5) {
        let surface = snow_known_surface(world.xy, i);
        if (surface < -1e8) { return depth; }
        return depth * snow_gate(world.z - surface);
    }
    // The 4 x 4 texels around the point, by a tent two texels wide (31 cm):
    // smooth as the point moves, a texel leaving the window at a weight of
    // nothing
    let sp = st.xy - vec2<f32>(0.5);
    let s0 = vec2<i32>(floor(sp));
    let sf = fract(sp);
    var hs: array<f32, 16>;
    for (var k = 0; k < 16; k++) {
        var h = rain_shelter_height_at(s0 + vec2<i32>(k % 4 - 1, k / 4 - 1));
        if (h < -1e8) {
            // beyond the map's reach, or nothing drawn there (bare land):
            // the height the memory keeps there, else the terrain's
            h = snow_known_surface(world.xy, i);
            if (h < -1e8) { return depth; }
        }
        hs[k] = h;
    }
    // Cover well above the point (a roof, a tree's leaves) takes its share
    // of the sky over the window: under a solid roof none comes through,
    // under leaves the snow is thinner where they are thicker, and a roof's
    // edge fades over the window. Judged texel by texel, each leaf in the
    // map left a bare square of 15.6 cm under a tree (a grid of them)
    var total = 0.0;
    var covered = 0.0;
    var taken = 0.0;
    var counted = 0.0;
    for (var k = 0; k < 16; k++) {
        let d = vec2<f32>(f32(k % 4 - 1), f32(k / 4 - 1)) - sf;
        let w = max(2.0 - abs(d.x), 0.0) * max(2.0 - abs(d.y), 0.0);
        let above = hs[k] - world.z;
        total += w;
        covered += w * smoothstep(0.3, 0.6, above);
        // the surface it lies on, at this point's height: grass and leaves
        // a little above it are left out exactly as the gate fades on that
        // side (as much counted as taken, no hole); one below this point (it
        // stands on a ledge, a plant's top) counts whole against it
        taken += w * snow_gate(-above);
        counted += w * smoothstep(-0.3, -0.05, -above);
    }
    let open = 1.0 - covered / max(total, 1e-6);
    // on smooth ground (level, a slope, a hump), the surface between the
    // four nearest texels' centres, blended: a slope is followed exactly
    // (each texel's own height is flat over its square, a stair on a slope:
    // scales in rows across every slope). The window's weighing is for the
    // jumps (a wall, a ledge, a plant, cover overhead)
    let h00 = hs[5];
    let h10 = hs[6];
    let h01 = hs[9];
    let h11 = hs[10];
    let lo = min(min(h00, h10), min(h01, h11));
    let hi = max(max(h00, h10), max(h01, h11));
    // (20 cm across a texel of 15.6 cm: about 52°, past which the snow
    // slides off anyway)
    // (and the point on it: under a canopy of leaves as level as that, the
    // ground below is found in the window)
    let surface = mix(mix(h00, h10, sf.x), mix(h01, h11, sf.x), sf.y);
    if (hi - lo < 0.2 && surface - world.z < 0.3) {
        return depth * snow_gate(world.z - surface) * open;
    }
    if (counted < 1e-3) { return 0.0; }
    return depth * clamp(taken / counted, 0.0, 1.0) * open;
}

// The surface the snow lies on at `xy` where the shelter map has none: the
// height the memory keeps in its cell `i`, else the terrain's (-1e9: none
// known). Without the terrain, a cell the memory had not seen yet (all of
// them, just after the snow-fill button) laid the ground's snow on whatever
// stood there, avatars too.
fn snow_known_surface(xy: vec2<f32>, i: vec2<i32>) -> f32 {
    let kept = textureLoad(rain_wetness, i, 0).x;
    if (kept > -1e8) { return kept; }
    return rain_terrain(xy);
}

// How much snow a point `at` metres above the topmost surface the snow
// lands on takes: all of it on that surface, none well below it (under
// cover) nor well above it (what stands there and is not in the map).
fn snow_gate(at: f32) -> f32 {
    // (above it, within a few centimetres: the map's surfaces lie on it, a
    // foot standing there does not: it is not in the map, nor any avatar)
    return smoothstep(-0.3, -0.05, at) * (1.0 - smoothstep(0.06, 0.16, at));
}

// Smooth value noise (0..1) for the snow's patches.
fn snow_noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = rain_rand(rain_hash(bitcast<u32>(i32(i.x)) * 73856093u ^ bitcast<u32>(i32(i.y)) * 19349663u));
    let b = rain_rand(rain_hash(bitcast<u32>(i32(i.x + 1.0)) * 73856093u ^ bitcast<u32>(i32(i.y)) * 19349663u));
    let c = rain_rand(rain_hash(bitcast<u32>(i32(i.x)) * 73856093u ^ bitcast<u32>(i32(i.y + 1.0)) * 19349663u));
    let d = rain_rand(rain_hash(bitcast<u32>(i32(i.x + 1.0)) * 73856093u ^ bitcast<u32>(i32(i.y + 1.0)) * 19349663u));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

// Deep snow (experimental, frame.snow_cover.z bit 4).
fn snow_deep() -> bool {
    return (u32(frame.snow_cover.z + 0.5) & 4u) != 0u;
}

// "Snow settles" off (frame.snow_cover.z bit 8): no lying snow drawn,
// whatever falls (the memory keeps it).
fn snow_hidden() -> bool {
    return (u32(frame.snow_cover.z + 0.5) & 8u) != 0u;
}

// Deep snow's layer under a full cover (m).
const SNOW_DEEP_TOP: f32 = 0.25;

// How high the snow's surface stands at `xy` over what it lies on (m): up
// to SNOW_DEEP_TOP under a full cover, its lumps (Snow 004's height), pressed down
// in the footprints.
fn snow_surface(xy: vec2<f32>, lying: f32, slot: u32, lod: f32) -> f32 {
    var lumps = 0.5;
    if (slot > 0u) { lumps = sample_tex_level(slot, xy / 1.6, lod).w; }
    var pressed = 0.0;
    let extent = frame.snow_trail.z;
    if (extent > 0.0) {
        let uv = (xy - frame.snow_trail.xy) / extent;
        if (all(uv >= vec2<f32>(0.0)) && all(uv <= vec2<f32>(1.0))) {
            pressed = textureSampleLevel(snow_trail, lin_clamp, uv, 0.0).r;
        }
    }
    return lying * SNOW_DEEP_TOP * (0.55 + 0.45 * lumps) * (1.0 - 0.9 * pressed);
}

// Snow cover, premultiplied: it lies on what faces up, thinning on slopes
// and gone past about 55° (it slides off: walls and steep roofs stay bare),
// first as a patchy dusting (the noise: grass tips, the high spots), then
// a white blanket; lit by the sky, the sun (with its shadows) and the
// lamps, a few glints toward the sun. `n`: the smooth facing.
fn snow_cover(clip: vec2<f32>, world: vec3<f32>, n: vec3<f32>) -> vec4<f32> {
    return snow_cover_lit(clip, world, world, n, n);
}

// `snow_cover` judging where snow lies at `lies_at` by the facing `n` (what
// it lies on) and lighting it at `world` by `lit` (deep snow: its top stands
// some centimetres over the surface the snow lies on, and a footprint's
// walls are steep, but the snow there lies on level ground)
fn snow_cover_lit(clip: vec2<f32>, world: vec3<f32>, lies_at: vec3<f32>, n: vec3<f32>, lit: vec3<f32>) -> vec4<f32> {
    // the screen-space terms (ambient occlusion, contact shadows) were
    // made from the depth under the snow: what it buries would darken it
    screen_share = 0.0;
    contact_share = 0.0;
    // "Snow settles" off: none drawn, whatever falls (it was read from the
    // puddles' switch, rain_look.x, which is the snow's only while it
    // snows: in rain or clear weather the snow melting away showed)
    if (snow_hidden()) { return vec4<f32>(0.0); }
    let depth = snow_lying(lies_at + n * 0.05);
    if (depth <= 0.002) { return vec4<f32>(0.0); }
    let cam = frame.camera_pos.xyz;
    let dist = distance(world, cam);
    // the snow's own distance, while it snows and while it melts after (it
    // was twice the puddles' then: past the memory, the snow stopped in a
    // line; and it jumped when the snow turned to rain)
    let far = frame.snow_far.x;
    let slope = smoothstep(0.55, 0.85, n.z);
    let lying = depth * slope;
    if (lying <= 0.002) { return vec4<f32>(0.0); }
    // the snow's own surface (Snow 004: its normal and height, a tile of
    // 1.6 m), read at the mip the pixel covers: soft lumps and grain
    // the textures' slots: normal and height, colour and roughness
    // (scene/snow_detail.rs packs the second times 4096)
    let packed = u32(frame.snow_cover.w + 0.5);
    let slot = packed % 4096u;
    let color_slot = packed / 4096u;
    var sn = lit;
    var height = 0.5;
    let along = max(abs(dot(normalize(cam - world), n)), 0.08);
    let footprint = dist * 1.15 * frame.screen.w / along;
    let lod = max(log2(footprint / (1.6 / 512.0)), 0.0);
    // Deep snow (experimental): where the view meets the snow's own surface,
    // a few centimetres above what it lies on, its lumps and footprints
    // standing up from it (parallax), not the surface below
    var xy = world.xy;
    // how high the view meets it (1 the top: a hollow or a print is lower)
    var risen = 1.0;
    // (deep snow is a surface of its own now, `vs_snow_mesh`: drawn before
    // this pass, it is what the depth shows here)
    if (slot > 0u) {
        let t = sample_tex_level(slot, xy / 1.6, lod);
        let tn = t.xyz * 2.0 - vec3<f32>(1.0);
        height = t.w;
        // its bumps over the surface's own facing (the snow lies level-ish)
        sn = normalize(n + vec3<f32>(tn.xy * 0.7, 0.0));
    }
    // footprints: the snow pressed down, its walls tilting the facing (a
    // dent about as deep as the snow lies, a few centimetres), the thin
    // snow pressed through to what is under it
    let print = snow_pressed(xy);
    let pressed = print.x * slope;
    if (pressed > 0.001) {
        sn = normalize(sn + vec3<f32>(print.yz * 10.0 * lying, 0.0));
        height = mix(height, 0.0, pressed * 0.6);
    }
    // a dusting fills the hollows first, then covers the bumps
    let patches = snow_noise(xy * 2.3) * 0.65 + snow_noise(xy * 9.1) * 0.35;
    // (the lumps that decide where a dusting lies at a fixed mip: at the
    // view's, the edge would move as the camera turns)
    var lumps_fixed = 0.5;
    if (slot > 0u) { lumps_fixed = sample_tex_level(slot, xy / 1.6, 4.0).w; }
    let gathered = (lying * 1.3 + (0.5 - lumps_fixed) * 0.45 * (1.0 - lying)) * (1.0 - pressed * (1.0 - lying) * 0.85);
    // a dusting (frost, the first snow) is patchy and lets what is under
    // it show; settled snow, from about half its depth, covers it whole
    var cover = max(smoothstep(patches * 0.9, patches * 0.9 + 0.25, gathered), smoothstep(0.4, 0.65, lying));
    cover *= 1.0 - smoothstep(far * 0.8, far, dist);
    if (cover <= 0.002) { return vec4<f32>(0.0); }
    let view = normalize(cam - world);
    let shade = shadow_factor(world, n, dist);
    // with the shadow intensity, for what is lit outside the classic sky's
    // sun (`ll_classic_diffuse` lifts its own, in `classic_shadowed`)
    let lifted = shadow_lift(shade);
    // the sun as it lights objects (its colour, at most 1), for the glints
    // and the sheen: the sky's own sun colour is far brighter
    let sunlit = frame.sky_obj_light.rgb * frame.sun_dir.w;
    // glints: a few tiny facets of ice turned toward the sun, each a point
    // somewhere in its cell of 1.7 cm (the whole cell lit drew bright
    // squares up close), no smaller than a pixel and as much light whatever
    // its size (far off: a faint shimmer, not a flicker)
    let cells = xy * 60.0;
    let cell = floor(cells);
    let hash = rain_hash(bitcast<u32>(i32(cell.x)) * 2654435761u ^ bitcast<u32>(i32(cell.y)));
    let g = rain_rand(hash);
    let spot = vec2<f32>(rain_rand(rain_hash(hash ^ 0x9e3779b9u)), rain_rand(rain_hash(hash ^ 0x7f4a7c15u))) * 0.6 + 0.2;
    let pixel = footprint * 60.0;
    let radius = max(0.12, pixel * 0.7);
    let point = (1.0 - smoothstep(radius * 0.5, radius, length(fract(cells) - spot))) * min(0.0144 / (radius * radius), 1.0);
    let half = normalize(frame.sun_dir.xyz + view);
    let glint = step(0.985, g) * point * pow(max(dot(sn, half), 0.0), 40.0) * sunlit * lifted * 1.5;
    // the hollows a little shaded, the packed snow of a print greyer
    // (deep snow: the lower the view meets it, the more its walls shade it)
    let cavity = (0.86 + 0.14 * height) * (1.0 - 0.4 * pressed) * mix(0.62, 1.0, risen);
    // Snow 004's colour (nearly white, a little blue in the hollows) and
    // roughness: the colour against its mean (about 0.93), so the snow
    // keeps its brightness and only varies; the smoother patches a soft
    // sheen toward the sun
    var albedo = vec3<f32>(1.0);
    var sheen = vec3<f32>(0.0);
    if (color_slot > 0u) {
        let cr = sample_tex_level(color_slot, xy / 1.6, lod);
        albedo = clamp(cr.rgb / 0.93, vec3<f32>(0.6), vec3<f32>(1.15));
        let smooth_ = 1.0 - cr.a;
        sheen = sunlit * lifted * pow(max(dot(sn, half), 0.0), mix(12.0, 60.0, smooth_)) * smooth_ * 0.25;
    }
    // lit as the terrain beside it is (the classic sky's atmospherics and
    // haze, or the PBR shading, the lamps with them), its albedo about
    // 0.85: lit by its own light, brighter than all else, it clipped to a
    // flat white and its lumps and colour were lost
    let base = vec3<f32>(0.85) * albedo * cavity;
    var color: vec3<f32>;
    if (is_classic_sky()) {
        let a = ll_atmos(world - cam);
        color = ll_haze(ll_classic_diffuse(base, sn, world, shade, cloud_direct_visibility(world,frame.sun_dir.xyz), clip, a) + sheen + glint, a);
        color = weather_fog(color, world);
    } else {
        color = apply_fog(shade_pbr(base, 0.0, 0.85, 1.0, sn, view, world, lifted, cloud_direct_visibility(world,frame.sun_dir.xyz), clip, false) + sheen + glint, world);
    }
    return vec4<f32>(color * cover, cover);
}

// ------------------------------------------------- snow footprints
// Where feet were set down in the lying snow: how deep it is pressed (0..1)
// in a map that follows the camera (frame.snow_trail, 3 cm a texel). Each
// frame the last one is read at the same places, filled in by the snow
// still falling (fresh snow covers the prints in some minutes), and the
// feet set down this frame (frame.snow_stamps) press theirs: a rounded
// sole, heel to toe along the foot's heading.
@group(0) @binding(28) var snow_trail: texture_2d<f32>;

// `oval`: a body part's print, its width over its length (0: a foot's sole).
fn snow_trail_stamp(xy: vec2<f32>, stamp: vec4<f32>, oval: f32) -> f32 {
    let along = vec2<f32>(cos(stamp.z), sin(stamp.z));
    let d = xy - stamp.xy;
    let a = dot(d, along) / max(stamp.w, 0.04);
    let b = dot(d, vec2<f32>(-along.y, along.x)) / max(stamp.w * select(0.42, oval, oval > 0.0), 0.03);
    // a sole: wider at the ball than the heel; a body part: an oval
    let width = select(1.0 + 0.18 * a, 1.0, oval > 0.0);
    let r = sqrt(a * a + (b / width) * (b / width));
    // (a body part's edge softer: a rounded dent, not a cut sole)
    return 1.0 - smoothstep(select(0.75, 0.55, oval > 0.0), 1.0, r);
}

// The region's footprints drawn into the map around my avatar, each its
// quad (instanced, `MAX_SNOW_PRINTS`), the deepest kept where they meet:
// a rounded sole along the foot's heading, as deep as the snow fallen
// since it was pressed has not filled it in (frame.snow_trail.w: the snow
// fallen so far), only where the foot stood on the snow (its sole at most
// a little above what the snow lies on: not a foot in the air).
// A body part's print (b.w its width over its length, b.z how far above the
// surface its underside may be: scene/snow_trail.rs `body_print`): an oval.
struct PrintOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec2<f32>,
    @location(1) @interpolate(flat) stamp: vec4<f32>,
    @location(2) @interpolate(flat) depth: f32,
    @location(3) @interpolate(flat) oval: f32,
};

@vertex
fn vs_snow_print(@builtin(vertex_index) vertex: u32, @location(0) a: vec4<f32>, @location(1) b: vec4<f32>) -> PrintOut {
    var out: PrintOut;
    out.stamp = a;
    out.oval = b.w;
    out.depth = exp(-max(frame.snow_trail.w - b.y, 0.0) / 240.0);
    let surface = rain_surface_height(a.xy, b.x + 1.0);
    let above = select(0.45, b.z, b.z > 0.0);
    if (surface > -1e8 && (b.x - surface > above || b.x - surface < -0.5)) { out.depth = 0.0; }
    let corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0));
    let c = corners[vertex % 6u];
    let along = vec2<f32>(cos(a.z), sin(a.z));
    let side = vec2<f32>(-along.y, along.x);
    let half_len = max(a.w, 0.04);
    let half_wide = half_len * max(0.75, b.w * 1.25);
    let xy = a.xy + along * c.x * half_len * 1.25 + side * c.y * half_wide;
    out.world = xy;
    let uv = (xy - frame.snow_trail.xy) / frame.snow_trail.z;
    out.clip = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, select(1.0, 0.0, out.depth < 0.02));
    return out;
}

@fragment
fn fs_snow_print(in: PrintOut) -> @location(0) vec4<f32> {
    let d = snow_trail_stamp(in.world, in.stamp, in.oval) * in.depth;
    return vec4<f32>(d, 0.0, 0.0, 1.0);
}

// How deep the snow is pressed at `xy` (0..1), and its slope there (the
// dent's walls), from the footprints' map; none outside it.
fn snow_pressed(xy: vec2<f32>) -> vec3<f32> {
    let extent = frame.snow_trail.z;
    if (extent <= 0.0) { return vec3<f32>(0.0); }
    let uv = (xy - frame.snow_trail.xy) / extent;
    if (any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0))) { return vec3<f32>(0.0); }
    let texel = 1.0 / f32(textureDimensions(snow_trail).x);
    let c = textureSampleLevel(snow_trail, lin_clamp, uv, 0.0).r;
    let px = textureSampleLevel(snow_trail, lin_clamp, uv + vec2<f32>(texel, 0.0), 0.0).r;
    let mx = textureSampleLevel(snow_trail, lin_clamp, uv - vec2<f32>(texel, 0.0), 0.0).r;
    let py = textureSampleLevel(snow_trail, lin_clamp, uv + vec2<f32>(0.0, texel), 0.0).r;
    let my = textureSampleLevel(snow_trail, lin_clamp, uv - vec2<f32>(0.0, texel), 0.0).r;
    return vec3<f32>(c, (px - mx) * 0.5, (py - my) * 0.5);
}

// Snow over what the wet pass drew there (premultiplied, over).
fn with_snow(wet: vec4<f32>, snow: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(snow.rgb + wet.rgb * (1.0 - snow.a), snow.a + wet.a * (1.0 - snow.a));
}

// Without the G-buffer (screen-space reflections off): the depth's facing,
// near-level ground only, a middling porosity.
@fragment
fn fs_rain_wet(in: RainWetOut) -> @location(0) vec4<f32> {
    let uv = screen_uv(in.clip.xy);
    let depth = scene_depth_at(uv);
    if (depth <= 0.0) { discard; }
    let world = world_from_depth(uv, depth);
    if (world.z < frame.params.y) { discard; }
    if (rain_debug > 1.5) { return snow_debug_color(world, rain_depth_normal(uv, world)); }
    if (rain_debug > 0.5) { return rain_debug_color(world); }
    if (on_deep_snow(world)) { discard; }
    let n = rain_depth_normal(uv, world);
    // (the wet ground through the weather's fog; the snow lying fogs itself)
    let out = with_snow(weather_fog_layer(rain_wet_surface(in.clip.xy, uv, world, n, 0.6, true, 1.0), world), snow_cover(in.clip.xy, world, n));
    if (out.a < 0.01) { discard; }
    return out;
}

// With the G-buffer the screen-space reflections read (object.wgsl
// `gbuffer`: the smooth, normal-mapped facing, roughness, metallic): the
// real shape and material of every surface. Where nothing wrote it (its
// clear value: up, rough, not metallic), the depth's facing as above.
@group(3) @binding(0) var rain_gbuf: texture_2d<f32>;

fn rain_oct_decode(e_in: vec2<f32>) -> vec3<f32> {
    let e = e_in * 2.0 - vec2<f32>(1.0);
    var n = vec3<f32>(e, 1.0 - abs(e.x) - abs(e.y));
    if (n.z < 0.0) {
        let s = select(vec2<f32>(-1.0), vec2<f32>(1.0), n.xy >= vec2<f32>(0.0));
        n = vec3<f32>((vec2<f32>(1.0) - abs(n.yx)) * s, n.z);
    }
    return normalize(n);
}

// How level a build is all around a point: the least upward of the smooth
// facings (G-buffer) at the point and at eight points about 15 and 30 cm
// around it. A floor faces up everywhere; a log, a rock's top or a mound
// curves away within a few centimetres. Points on something standing on
// the floor (much higher or lower) are left out, as in `rain_area_shape`.
fn rain_build_level(uv: vec2<f32>, world: vec3<f32>, n: vec3<f32>) -> f32 {
    let dist = max(distance(world, frame.camera_pos.xyz), 0.5);
    let r = clamp(0.3 * frame.screen.y / (1.15 * dist), 2.0, 40.0);
    // the median of the facings around (how level), not the least level
    // nor the mean: a normal map's bevels (the edges of every tile, glyph
    // and plank) catch a sample or two here and there, and either would
    // stamp copies of the pattern, offset by the samples' reach, into the
    // puddles; a curved build (a log) tilts most of them. Water lies flat
    // on the surface, whatever its texture shows.
    var zs: array<f32, 9>;
    zs[0] = n.z;
    var count = 1;
    for (var k = 0; k < 8; k++) {
        let a = f32(k) * 0.7853982;
        let reach = select(r, r * 0.5, (k & 1) == 1);
        let at = uv + vec2<f32>(cos(a), sin(a)) * reach * frame.screen.zw;
        let d = scene_depth_at(at);
        if (d <= 0.0) { continue; }
        let p = world_from_depth(at, d);
        if (rain_off_ground(world, p)) { continue; }
        let g = textureLoad(rain_gbuf, vec2<i32>(at * frame.screen.xy), 0);
        if (abs(g.x - 0.5) < 0.004 && abs(g.y - 0.5) < 0.004 && g.z > 0.996 && g.w < 0.004) { continue; }
        var gn = rain_oct_decode(g.xy);
        if (dot(gn, frame.camera_pos.xyz - p) < 0.0) { gn = -gn; }
        // insert, keeping them sorted
        var j = count;
        while (j > 0 && zs[j - 1] > gn.z) {
            zs[j] = zs[j - 1];
            j--;
        }
        zs[j] = gn.z;
        count++;
    }
    return zs[count / 2];
}

@fragment
fn fs_rain_wet_g(in: RainWetOut) -> @location(0) vec4<f32> {
    let uv = screen_uv(in.clip.xy);
    let depth = scene_depth_at(uv);
    if (depth <= 0.0) { discard; }
    let world = world_from_depth(uv, depth);
    if (world.z < frame.params.y) { discard; }
    let g = textureLoad(rain_gbuf, vec2<i32>(in.clip.xy), 0);
    let cleared = abs(g.x - 0.5) < 0.004 && abs(g.y - 0.5) < 0.004 && g.z > 0.996 && g.w < 0.004;
    if (rain_debug > 1.5) {
        // the facing the snow is judged by below, the G-buffer's where it has one
        var dn = rain_depth_normal(uv, world);
        if (!cleared) {
            dn = rain_oct_decode(g.xy);
            if (dot(dn, frame.camera_pos.xyz - world) < 0.0) { dn = -dn; }
        }
        return snow_debug_color(world, dn);
    }
    if (rain_debug > 0.5) { return rain_debug_color(world); }
    if (on_deep_snow(world)) { discard; }
    var out: vec4<f32>;
    if (cleared) {
        let flat_n = rain_depth_normal(uv, world);
        out = with_snow(weather_fog_layer(rain_wet_surface(in.clip.xy, uv, world, flat_n, 0.6, true, 1.0), world), snow_cover(in.clip.xy, world, flat_n));
    } else {
        var n = rain_oct_decode(g.xy);
        if (dot(n, frame.camera_pos.xyz - world) < 0.0) { n = -n; }
        // rough reads as porous; metal never soaks anything up
        let porosity = clamp((g.z - 0.15) / 0.7, 0.0, 1.0) * (1.0 - g.w);
        // the median around says whether a surface is level, but only one
        // that is itself near level: a leg in front of the ground is mostly
        // ground around it. Its own facing is the G-buffer's, smooth across
        // the triangles (the depth's normal is flat on each, and drew the
        // triangles of avatars and round meshes); with some room, so that a
        // normal map's bevels on level ground do not punch holes
        // (only where water may stand: some standing, a facing near level;
        // a wall needs no eight samples to be told it holds none)
        var level = 0.0;
        if (frame.rain_wet.w > 0.0 && n.z + 0.1 >= 0.5) {
            level = min(rain_build_level(uv, world, n), n.z + 0.1);
        }
        out = with_snow(weather_fog_layer(rain_wet_surface(in.clip.xy, uv, world, n, porosity, false, level), world), snow_cover(in.clip.xy, world, n));
    }
    if (out.a < 0.01) { discard; }
    return out;
}

// ------------------------------------------------- rain on water (prototype)
// The rain on the water (`water_pixel`), open to the sky: xy the puddles'
// rings and chop (`rain_water_churn`) as a slope added to its waves, within
// 45 m (past it the pixels are too coarse to show them); z how much a
// downpour dulls its reflection (0..1), out to 200 m, standing for the
// roughness too fine to draw there; w its splash mist (`rain_splash_mist`). Light rain draws rings on a clear surface; a
// downpour roughens and greys it, as rain on a lake does.
fn rain_on_water(world: vec3<f32>, footprint: f32, view_up: f32) -> vec4<f32> {
    let heavy = rain_liquid();
    if (heavy <= 0.0) { return vec4<f32>(0.0); }
    let dist = distance(world, frame.camera_pos.xyz);
    let far = 1.0 - smoothstep(120.0, 200.0, dist);
    if (far <= 0.0) { return vec4<f32>(0.0); }
    // the shelter map is read near only (its lookup over all the water out
    // to 200 m cost a fifth of a millisecond): farther, water under a roof
    // is too small to tell from the open
    var open = far;
    if (dist < 60.0) {
        open *= mix(1.0 - rain_sheltered_slanted(world + vec3<f32>(0.0, 0.0, 0.1)), 1.0, smoothstep(45.0, 60.0, dist));
    }
    let reach = 1.0 - smoothstep(30.0, 45.0, dist);
    var slope = vec2<f32>(0.0);
    if (reach > 0.0) {
        slope = rain_water_churn(world.xy, frame.camera_pos.w, heavy, rain_ring_detail(footprint)) * (0.35 * sqrt(heavy) * reach * open);
    }
    return vec4<f32>(slope, smoothstep(0.35, 1.0, heavy) * open, rain_splash_mist(heavy, view_up) * open);
}


// ------------------------------------------------------ splashes (prototype)
// Each instance is a place where drops keep landing, one at a time: every
// period it lands at a new random spot of a square around the camera
// (fixed in the world, like the drops' box) and throws a few droplets up and
// out, which fall back under gravity within a quarter of a second. Where it
// lands is the top of whatever is there, read from the shelter map (a roof,
// an awning, a table, the ground), or the water if that is higher.

const SPLASH_AREA: f32 = 36.0;
const SPLASH_DROPLETS: u32 = 6u;
const SPLASH_LIFE: f32 = 0.28;

fn rain_splash_none() -> RainOut {
    var out: RainOut;
    out.clip = vec4<f32>(2.0, 2.0, 0.5, 1.0);
    out.world = vec3<f32>(0.0);
    out.uv = vec2<f32>(0.0);
    out.side = vec3<f32>(1.0, 0.0, 0.0);
    out.life = 0.0;
    return out;
}

// Height (m) of the topmost surface at `xy` in the shelter map; none when
// the map is not there or sees nothing below.
// The shelter map's texel under `xy`, as a texel position (xy, the texel
// containing it at its floor) in the shadow atlas; z 1 when it is in the
// map, 0 when not.
fn rain_shelter_texel(xy: vec2<f32>, near_z: f32) -> vec3<f32> {
    if (!rain_shelter_on()) { return vec3<f32>(0.0); }
    let m = rain_shelter_vp();
    let lp = m * vec4<f32>(xy, near_z, 1.0);
    if (lp.w < 0.5) { return vec3<f32>(0.0); }
    let ndc = lp.xyz / lp.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) { return vec3<f32>(0.0); }
    let tile = rain_shelter_tile();
    return vec3<f32>(tile.xy + uv * tile.z, 1.0);
}

// The height of the topmost surface in the shelter map's texel `at` (kept
// within the map's square of the atlas), -1e9 where nothing was drawn.
fn rain_shelter_height_at(at: vec2<i32>) -> f32 {
    let m = rain_shelter_vp();
    let tile = rain_shelter_tile();
    let lo = vec2<i32>(tile.xy);
    let hi = vec2<i32>(tile.xy + vec2<f32>(tile.z)) - vec2<i32>(1);
    let d = textureLoad(shadow_map, clamp(at, lo, hi), 0);
    if (d >= 0.999) { return -1e9; }
    return (d - m[3].z) / m[2].z;
}

fn rain_surface_height(xy: vec2<f32>, near_z: f32) -> f32 {
    if (!rain_shelter_on()) { return -1e9; }
    let m = rain_shelter_vp();
    let lp = m * vec4<f32>(xy, near_z, 1.0);
    if (lp.w < 0.5) { return -1e9; }
    let ndc = lp.xyz / lp.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) { return -1e9; }
    let tile = rain_shelter_tile();
    // within the shelter map's own square, not the whole atlas (a texel past
    // its edge is another map's)
    let lo = vec2<i32>(tile.xy);
    let hi = vec2<i32>(tile.xy + vec2<f32>(tile.z)) - vec2<i32>(1);
    let at = clamp(vec2<i32>(tile.xy + uv * tile.z), lo, hi);
    let d = textureLoad(shadow_map, at, 0);
    if (d >= 0.999) { return -1e9; }
    // the map's depth is m[2].z * z + m[3].z (seen straight down)
    return (d - m[3].z) / m[2].z;
}

// Snow: a flake that lands lies on the surface and melts away in one to
// two and a half seconds, as rain splashes: as many as the snow brings
// down (renderer.rs: about two a square metre in heavy snow). None in the
// lee of cover, nor on the water (it melts at once).
fn snow_landed(vertex: u32, instance: u32) -> RainOut {
    let j = vertex / 6u;
    if (j > 0u) { return rain_splash_none(); }
    let seed0 = rain_hash(instance * 7u + 2000003u);
    let life_s = 1.0 + rain_rand(seed0) * 1.5;
    let phase = frame.camera_pos.w / life_s + rain_rand(seed0 + 1u);
    let age = fract(phase) * life_s;
    let seed = rain_hash(seed0 ^ (u32(floor(phase)) * 2654435761u));
    let cam = frame.camera_pos.xyz;
    let area = 24.0;
    let base = vec2<f32>(rain_rand(seed), rain_rand(seed + 1u)) * area;
    let corner = cam.xy - vec2<f32>(area * 0.5);
    let xy = corner + (base - corner - floor((base - corner) / area) * area);
    let surface = rain_surface_height(xy, cam.z);
    if (surface < -1e8 || surface < frame.params.y || abs(surface - cam.z) > 40.0) { return rain_splash_none(); }
    if (rain_reached_height(xy, cam.z) > surface + 0.05) { return rain_splash_none(); }
    // indoors, none on the roofs above (a roof drawn blended does not hide
    // what lies on it). The cover over the camera from the map's heights:
    // the vertex stage has no comparison sampler (rain_sheltered), and the
    // splash pipeline, rain's too, fails without one
    let over_camera = rain_surface_height(cam.xy, cam.z);
    if (surface > cam.z && over_camera > cam.z + 0.3) { return rain_splash_none(); }
    let k = rain_rand(seed + 3u);
    let real = (2.0 + 8.0 * k * k) * frame.rain_look.w * 0.001;
    let pos = vec3<f32>(xy, surface + 0.02);
    let to_cam = cam - pos;
    let dist = length(to_cam);
    if (dist > 16.0) { return rain_splash_none(); }
    let a = rain_rand(seed + 4u) * 6.2831853;
    let side = vec3<f32>(cos(a), sin(a), 0.0);
    let ahead = vec3<f32>(-sin(a), cos(a), 0.0);
    let clip0 = world_clip(pos);
    let clip1 = world_clip(pos + side);
    let px_per_m = length((clip1.xy / max(clip1.w, 1e-3) - clip0.xy / max(clip0.w, 1e-3)) * frame.screen.xy * 0.5);
    let width = max(real * 0.5, RAIN_MIN_PX / max(px_per_m, 1e-3) * 0.5);
    let coverage = clamp(real / (width * 2.0), 0.0, 1.0);
    let corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0));
    let c = corners[vertex % 6u];
    let world = pos + side * c.x * width + ahead * c.y * width;
    var out: RainOut;
    out.clip = world_clip(world);
    out.world = world;
    out.uv = c;
    out.side = side;
    // it lands at once, then melts: smaller and fainter
    out.life = smoothstep(0.0, 0.06, age) * (1.0 - smoothstep(0.25 * life_s, life_s, age))
        * (1.0 - smoothstep(10.0, 16.0, dist)) * smoothstep(0.3, 1.0, dist) * pow(coverage, 0.6);
    return out;
}

@vertex
fn vs_rain_splash(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> RainOut {
    if (snowing()) { return snow_landed(vertex, instance); }
    let heavy = frame.rain.x;
    let seed0 = rain_hash(instance * 7u + 1000003u);
    let period = 0.6 + rain_rand(seed0) * 0.6;
    let phase = frame.camera_pos.w / period + rain_rand(seed0 + 1u);
    let age = fract(phase) * period;
    if (age > SPLASH_LIFE) { return rain_splash_none(); }
    let seed = rain_hash(seed0 ^ (u32(floor(phase)) * 2654435761u));

    // where it lands this time: fixed in the world, wrapped around the camera
    let cam = frame.camera_pos.xyz;
    let base = vec2<f32>(rain_rand(seed), rain_rand(seed + 1u)) * SPLASH_AREA;
    let corner = cam.xy - vec2<f32>(SPLASH_AREA * 0.5);
    let xy = corner + (base - corner - floor((base - corner) / SPLASH_AREA) * SPLASH_AREA);
    let surface = rain_surface_height(xy, cam.z);
    let ground = max(surface, frame.params.y);
    if (ground < -1e8 || abs(ground - cam.z) > 40.0) { return rain_splash_none(); }
    // none in the lee of cover, where the slanted rain does not reach
    if (surface > -1e8 && rain_reached_height(xy, cam.z) > surface + 0.05) { return rain_splash_none(); }

    // one droplet: thrown up and out (harder in heavier rain, its drops are
    // bigger), then falling back
    let j = vertex / 6u;
    let ds = seed + 10u + j * 5u;
    let angle = rain_rand(ds) * 6.2831853;
    let force = 0.6 + 0.6 * heavy;
    let outward = (0.35 + rain_rand(ds + 1u) * 0.75) * force;
    let upward = (0.7 + rain_rand(ds + 2u) * 1.1) * force;
    let v0 = vec3<f32>(cos(angle) * outward, sin(angle) * outward, upward);
    let pos = vec3<f32>(xy, ground + 0.01) + v0 * age + vec3<f32>(0.0, 0.0, -4.9 * age * age);
    if (pos.z < ground) { return rain_splash_none(); }
    let velocity = v0 + vec3<f32>(0.0, 0.0, -9.8 * age);
    let to_cam = cam - pos;
    let dist = length(to_cam);
    if (dist > 20.0) { return rain_splash_none(); }

    // a streak, like a drop's, a little shorter
    let speed = max(length(velocity), 0.05);
    let axis = velocity / speed;
    let side = normalize(cross(axis, to_cam / max(dist, 0.001)) + vec3<f32>(1e-5, 0.0, 0.0));
    let clip0 = world_clip(pos);
    let clip1 = world_clip(pos + side);
    let px_per_m = length((clip1.xy / max(clip1.w, 1e-3) - clip0.xy / max(clip0.w, 1e-3)) * frame.screen.xy * 0.5);
    let real = (0.6 + rain_rand(ds + 3u) * 0.6) * 0.001;
    let width = max(real, RAIN_MIN_PX / max(px_per_m, 1e-3)) * 0.5;
    let coverage = clamp(real / (width * 2.0), 0.0, 1.0);
    let length_m = max(speed * RAIN_EXPOSURE * 0.6, 0.004);
    let corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0));
    let c = corners[vertex % 6u];
    let world = pos + side * c.x * width + axis * c.y * length_m * 0.5;

    var out: RainOut;
    out.clip = world_clip(world);
    out.world = world;
    out.uv = c;
    out.side = side;
    out.life = (1.0 - age / SPLASH_LIFE) * (1.0 - smoothstep(10.0, 20.0, dist)) * smoothstep(0.3, 1.0, dist)
        * pow(coverage, 0.6) * 1.6;
    return out;
}

@fragment
fn fs_rain_splash(in: RainOut) -> @location(0) vec4<f32> {
    return rain_streak(in, 0.03);
}

// ------------------------------------------------- distant rain (prototype)
// Beyond the drops' box, rain as layers instead of more drops (after ATI's
// ToyShop, Tatarchuk 2006): four cylinders, 22 to 140 m in radius, each with
// thin faint streaks falling straight. The cylinders stand still in the
// world, around an anchor near the camera, so that camming around moves the
// view through the rain, not the rain with the view; two anchors on grids
// 12 m apart, staggered by half, take over from each other as the camera
// goes (crossfaded), so the rain follows without a jump. Toward the horizon
// only: looking down or up, the cylinders' vertical lines would converge on
// screen, and the drops nearby do the work there. A streak is the scene
// behind it a little lighter (the scene copy), as distant rain is. A layer
// is hidden where the scene is nearer than it, fades into the fog, and the
// nearest keeps out of the shelter; a veil growing with the distance stands
// for the drops too fine to see, so that a downpour greys the distance.

const RAIN_FAR_CELL: f32 = 12.0;

// The streaks the four layers around `anchor` add along the view `d`.
fn rain_far_streaks(anchor: vec2<f32>, d: vec3<f32>, scene: f32, pixel: f32, heavy: f32) -> f32 {
    let cam = frame.camera_pos.xyz;
    let time = frame.camera_pos.w;
    // snow: flakes falling about 1 m/s, seen as short dots, laid down far
    // more by the wind, and brighter (white, where rain is clear)
    let snow = snowing();
    let speed = select(7.0, 1.0, snow);
    let lean = select(1.7, 1.6, snow);
    let o = cam.xy - anchor;
    let a = dot(d.xy, d.xy);
    let b = dot(o, d.xy);
    var far = array<f32, 4>(22.0, 40.0, 75.0, 140.0);
    // snow: dots about as big as the flakes seen near (Flake size)
    let flake = select(1.0, frame.rain_look.w, snow);
    var lift = 0.0;
    // the layers the Weather quality draws: the two nearest at Low, three at
    // Medium
    let layers = rain_quality() + 2;
    for (var k = 0; k < layers; k++) {
        let radius = far[k];
        // where the view leaves the cylinder (the camera is inside it)
        let c = dot(o, o) - radius * radius;
        let t = (-b + sqrt(max(b * b - a * c, 0.0))) / max(a, 1e-6);
        var seen = clamp((scene - t * 0.7) / (t * 0.3), 0.0, 1.0);
        if (seen <= 0.0) { continue; }
        let p = cam + d * t;
        if (p.z < frame.params.y) { continue; }
        if (k == 0) { seen *= 1.0 - rain_sheltered(p); }
        // two offset patterns of columns about 7 pixels apart; in some, now
        // and then, a streak about a pixel wide (soft edged), a few metres
        // long (seen through more air), each as faint as its own drop
        let theta = atan2(p.y - anchor.y, p.x - anchor.x);
        let w = pixel * radius * select(1.0, 0.9 + 0.7 * flake, snow);
        let column = w * select(7.0, 5.0, snow);
        let streak_len = select(0.9 * pow(radius / 22.0, 0.7), max(w * 2.2, 0.02 * flake), snow);
        // snow comes in drifts: denser and thinner patches, slowly passing
        var drifts = 1.0;
        if (snow) {
            let q = theta * radius / 9.0 + dot(frame.rain_wind.xy, vec2<f32>(0.11, 0.07));
            drifts = 0.25 + 0.75 * clamp(0.5 + 0.6 * sin(q + 1.7 * f32(k)) * sin(p.z / 5.0 + q * 0.37 + time * 0.05), 0.0, 1.0);
        }
        for (var s = 0; s < 2; s++) {
            // the wind slants each column by its own place: the wind across
            // the cylinder there, kept the same all along the column (a
            // slant read at each pixel bends a streak into an arc, one for
            // the whole frame turns them all as the camera turns). A first
            // look finds the column, the second uses its slant; snow also
            // drifts with the wind, as the near flakes do (a drop falling
            // `speed` blown sideways at `blown` keeps x + z * blown / speed)
            let base_u = theta * radius + f32(s) * column * 0.37;
            let first = floor(base_u / column);
            let at_col = (first + 0.5) * column / radius;
            let tangent = vec2<f32>(-sin(at_col), cos(at_col));
            // flakes far off are seen through a lot of air and sway as they
            // go: their lean is gentler than one flake's
            let slant = clamp(dot(frame.rain_wind.zw, tangent) / speed * select(1.0, 0.45, snow), -lean, lean);
            let drift = select(0.0, dot(frame.rain_wind.xy, tangent), snow);
            let u = base_u + p.z * slant - drift;
            let col = floor(u / column);
            let seed = bitcast<u32>(i32(col)) * 747796405u + u32(k * 2 + s) * 2891336453u + 17u;
            if (rain_rand(seed + 3u) > select(heavy * 0.8 + 0.1, heavy * 0.45 + 0.05, snow)) { continue; }
            var centre = (col + 0.15 + rain_rand(seed) * 0.7) * column;
            if (snow) {
                // each flake sways a little as it falls
                centre += sin(time * (1.5 + 2.0 * rain_rand(seed + 6u)) + rain_rand(seed + 7u) * 6.2831853) * column * 0.12;
            }
            let across = 1.0 - smoothstep(w * 0.2, w * 0.9, abs(u - centre));
            if (across <= 0.0) { continue; }
            let length_here = streak_len * (0.6 + rain_rand(seed + 4u) * 0.8);
            let period = length_here * (2.5 + rain_rand(seed + 1u) * select(4.0, 9.0, snow));
            let at = fract((p.z + time * speed * (1.0 - 0.1 * f32(k))) / period + rain_rand(seed + 2u)) * period;
            let along = smoothstep(0.0, length_here * 0.3, at) * (1.0 - smoothstep(length_here * 0.5, length_here, at));
            let faint = 0.3 + rain_rand(seed + 5u) * 0.7;
            lift += across * along * faint * seen * drifts * (0.06 - 0.01 * f32(k)) * select(1.0, 1.4, snow);
        }
    }
    return lift;
}

@fragment
fn fs_rain_far(in: RainWetOut) -> @location(0) vec4<f32> {
    let heavy = frame.rain.x;
    if (heavy <= 0.0 || camera_underwater()) { discard; }
    let uv = screen_uv(in.clip.xy);
    let cam = frame.camera_pos.xyz;
    let d = normalize(world_from_depth(uv, 0.5) - cam);
    let horizon = 1.0 - smoothstep(0.2, 0.4, abs(d.z));
    if (horizon <= 0.0) { discard; }
    let flat_len = length(d.xy);
    // a pixel's angle at the middle of the screen, the same for every pixel:
    // a layer's columns must keep one width all down the screen, or they
    // drift sideways and the streaks bend into arcs
    let mid = normalize(world_from_depth(vec2<f32>(0.5, 0.5), 0.5) - cam);
    let mid_up = normalize(world_from_depth(vec2<f32>(0.5, 0.5 + frame.screen.w), 0.5) - cam);
    let pixel = max(length(mid_up - mid), 1e-5);
    let depth = scene_depth_at(uv);
    var scene = 1e9;
    if (depth > 0.0) { scene = distance(world_from_depth(uv, depth), cam); }
    let behind = textureSampleLevel(scene_tex, lin_clamp, uv, 0.0).rgb;
    // only where the air along the view is open to the sky: under a roof
    // (a big hall, a glass roof) there is none, through its windows there is.
    // Open as soon as one point along it is (the most open of them): from
    // under a porch or an awning the nearer points are covered while the
    // view goes on out into the rain, and a mean of them dimmed the rain in
    // the shape of the roof, like a shadow cast on it
    var open = 0.0;
    let reach = array<f32, 4>(12.0, 18.0, 26.0, 36.0);
    for (var k = 0; k < 4; k++) {
        if (reach[k] > scene) { break; }
        open = max(open, 1.0 - rain_sheltered(cam + d * reach[k]));
    }
    if (open <= 0.01) { discard; }

    // the two anchors: cell centres of a grid, and of the same grid moved
    // by half a cell; each weighs the more the nearer the camera is to it
    // (by the distances, which change smoothly everywhere: no jump)
    let cell = cam.xy / RAIN_FAR_CELL;
    let anchor_a = (floor(cell) + 0.5) * RAIN_FAR_CELL;
    let anchor_b = floor(cell + 0.5) * RAIN_FAR_CELL;
    let to_a = dot(fract(cell) - 0.5, fract(cell) - 0.5);
    let to_b = dot(fract(cell + 0.5) - 0.5, fract(cell + 0.5) - 0.5);
    let weight_a = to_b / max(to_a + to_b, 1e-6);
    var lift = 0.0;
    if (weight_a > 0.001) { lift += rain_far_streaks(anchor_a, d, scene, pixel, heavy) * weight_a; }
    if (weight_a < 0.999) { lift += rain_far_streaks(anchor_b, d, scene, pixel, heavy) * (1.0 - weight_a); }
    lift *= horizon * open;

    // the veil: drops too fine to see, more the farther the surface behind
    // (smoothly: a step per layer drew an edge where one met the ground)
    let veil_from = 22.0 / max(flat_len, 0.05);
    // snow hides the distance sooner, and whiter
    let snow = snowing();
    let veil_reach = select(90.0, 55.0, snow);
    let veil = (1.0 - exp(-max(scene - veil_from, 0.0) / veil_reach)) * 0.2 * horizon * open * select(1.0, 1.6, snow);
    let a = clamp(lift * pow(heavy, 1.2), 0.0, 0.5) + clamp(veil * heavy * heavy * 1.25, 0.0, select(0.25, 0.4, snow));
    if (a < 0.002) { discard; }
    // the rain's own colour: what is behind it lightened toward the sky,
    // through the fog of where it is
    let fog_at = cam + d * min(scene, 80.0);
    let toward = select(0.25, 0.7, snow);
    let light = select(1.12, 1.25, snow);
    let rain = apply_fog(mix(behind, frame.sky_horizon.rgb, toward) * light, fog_at);
    return vec4<f32>(rain * a, a);
}

// ------------------------------------------------- deep snow's surface
// Deep snow (experimental): the snow as a surface of its own, a grid of
// cells around the camera raised to the topmost surface the shelter map
// sees, plus the snow lying there (`snow_surface`: its lumps, pressed down
// in the footprints). Real geometry: its outline, boots sinking into it,
// avatars behind a drift hidden. Where the surface under it jumps (a
// wall's foot, a kerb), it is too steep, beyond the map or on the water,
// or no snow lies, the grid's triangles are dropped (the flat cover of the
// wet pass is under them).

struct SnowMeshOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) n: vec3<f32>,
    // whether its triangle is drawn: one value a triangle, its first
    // vertex's (the only one that judges it: `vs_snow_mesh`)
    @location(2) @interpolate(flat) valid: f32,
    // the height of the surface under the snow (a triangle across a jump
    // of it is dropped; one down a footprint's or an edge's slope is not)
    @location(3) base: f32,
    // the facing of the ground under it (at each vertex, the same for every
    // triangle that shares it): the snow lies by it as the flat snow does
    @location(4) ground: vec3<f32>,
};

// The grid of this frame (renderer.rs `DeepSnowMesh`, the draw's own, in
// frame.snow_trail_step.zw): x cells a side of each of its levels, y how far
// it reaches from my avatar (m), z how many levels. Its levels are nested
// squares (`vs_snow_mesh`): the finest SNOW_MESH_FIRST m across, a few
// centimetres a cell (footprints), each next one twice as coarse.
fn snow_mesh_grid() -> vec3<f32> {
    let packed = u32(frame.snow_trail_step.w + 0.5);
    return vec3<f32>(f32(max(packed / 16u, 2u)), frame.snow_trail_step.z, f32(max(packed % 16u, 1u)));
}

// The finest level's side (m): 4 cm cells at High (renderer.rs
// `SNOW_MESH_FIRST`, the same).
const SNOW_MESH_FIRST: f32 = 5.12;

// Deep snow thins to nothing toward its reach, from this share of it to
// SNOW_MESH_EDGE_END (renderer.rs, the same: no level reaches past it).
const SNOW_MESH_EDGE_FROM: f32 = 0.85;
const SNOW_MESH_EDGE_END: f32 = 0.98;

// How much of deep snow's reach still shows at `xy`: none past
// SNOW_MESH_EDGE_END of it, no step at its edge.
fn snow_mesh_edge(xy: vec2<f32>, me: vec2<f32>, reach: f32) -> f32 {
    return 1.0 - smoothstep(SNOW_MESH_EDGE_FROM, SNOW_MESH_EDGE_END, max(abs(xy.x - me.x), abs(xy.y - me.y)) / reach);
}

// How much of a level, from my avatar out, keeps its own vertices: past it
// they slide onto the next level's (every other one), whole by its outer
// part (`snow_mesh_morph`).
const SNOW_MESH_MORPH_FROM: f32 = 0.7;
const SNOW_MESH_MORPH_TO: f32 = 0.9;

// A vertex of a level (`g`: on the world's grid of its cells `s` m wide),
// as drawn: its odd lines slid toward the even ones (the next level's),
// the farther from `me` the more, wholly on them by its outer part. The
// last level slides onto nothing.
fn snow_mesh_morph(g: vec2<f32>, s: f32, half: f32, me: vec2<f32>, last: bool) -> vec2<f32> {
    if (last) { return g * s; }
    let d = abs(g * s - me);
    let k = smoothstep(SNOW_MESH_MORPH_FROM, SNOW_MESH_MORPH_TO, max(d.x, d.y) / half);
    let odd = g - 2.0 * floor(g * 0.5);
    return (g - odd * k) * s;
}

// The surface deep snow stands on at `xy` (-1e9: none): on smooth ground
// blended between the four nearest texels' centres of the shelter map, so
// a slope is followed, not a stair of flat treads a texel wide (31 cm on a
// 256 px map), the ground showing through the snow in rows along their
// edges; at a jump (a ledge, a kerb, 20 cm and more) the texel's own, the
// step kept sharp (as `snow_lying` does for the snow drawn flat).
fn snow_mesh_surface(xy: vec2<f32>, near_z: f32) -> f32 {
    let st = rain_shelter_texel(xy, near_z);
    if (st.z < 0.5) { return -1e9; }
    let sp = st.xy - vec2<f32>(0.5);
    let s0 = vec2<i32>(floor(sp));
    let f = fract(sp);
    let a = rain_shelter_height_at(s0);
    let b = rain_shelter_height_at(s0 + vec2<i32>(1, 0));
    let c = rain_shelter_height_at(s0 + vec2<i32>(0, 1));
    let d = rain_shelter_height_at(s0 + vec2<i32>(1, 1));
    let lo = min(min(a, b), min(c, d));
    let hi = max(max(a, b), max(c, d));
    if (lo < -1e8 || hi - lo > 0.2) { return rain_surface_height(xy, near_z); }
    return mix(mix(a, b, f.x), mix(c, d, f.x), f.y);
}

// The facing of the ground deep snow stands on at `xy` (level where it is
// not known): from the surface 30 cm to either side, a jump (a kerb, a
// ledge) left out, as the flat snow sees the ground's own facing there.
fn snow_mesh_ground(xy: vec2<f32>) -> vec3<f32> {
    let z = frame.camera_pos.z;
    let c = snow_mesh_surface(xy, z);
    let e = snow_mesh_surface(xy + vec2<f32>(0.3, 0.0), z);
    let w = snow_mesh_surface(xy - vec2<f32>(0.3, 0.0), z);
    let n = snow_mesh_surface(xy + vec2<f32>(0.0, 0.3), z);
    let s = snow_mesh_surface(xy - vec2<f32>(0.0, 0.3), z);
    if (c < -1e8) { return vec3<f32>(0.0, 0.0, 1.0); }
    // each side's slope, the one nearer to level where the other jumps
    let sx = snow_mesh_side(c - w, e - c, w < -1e8, e < -1e8);
    let sy = snow_mesh_side(c - s, n - c, s < -1e8, n < -1e8);
    return normalize(vec3<f32>(-sx, -sy, 0.3));
}

// The rise over 30 cm along one axis from its two sides' rises: their mean
// on a smooth slope, the gentler where one side is a jump or unknown.
fn snow_mesh_side(back: f32, ahead: f32, back_none: bool, ahead_none: bool) -> f32 {
    if (back_none && ahead_none) { return 0.0; }
    if (back_none) { return ahead; }
    if (ahead_none) { return back; }
    if (abs(back - ahead) > 0.1) { return select(ahead, back, abs(back) < abs(ahead)); }
    return 0.5 * (back + ahead);
}

// How deep the snow lies at `xy` in the memory (0..1, no gating: the grid
// stands on the topmost surface, which is where the snow lies).
fn snow_memory_depth(xy: vec2<f32>) -> f32 {
    let extent = frame.rain_wet.z;
    if (extent <= 0.0) { return 0.0; }
    let size = textureDimensions(rain_wetness).x;
    let pos = (xy - frame.rain_wet.xy) / extent * f32(size) - 0.5;
    if (any(pos < vec2<f32>(0.0)) || any(pos > vec2<f32>(f32(size - 1u)))) { return 0.0; }
    let i = vec2<i32>(floor(pos));
    let f = fract(pos);
    let a = textureLoad(rain_wetness, i, 0).z;
    let b = textureLoad(rain_wetness, i + vec2<i32>(1, 0), 0).z;
    let c = textureLoad(rain_wetness, i + vec2<i32>(0, 1), 0).z;
    let d = textureLoad(rain_wetness, i + vec2<i32>(1, 1), 0).z;
    return mix(mix(a, b, f.x), mix(c, d, f.x), f.y);
}

// The snow's top at `xy`: z the surface under it (-1e9: none to stand on),
// w how high the snow stands on it (m), y how deep it lies (0..1).
fn snow_mesh_top(xy: vec2<f32>, fade: f32) -> vec3<f32> {
    return snow_mesh_top_soft(xy, fade, 0.0);
}

// The same with the footprints read as a cell of `blur` m sees them (five
// taps): a coarse cell takes their mean, not one sharp sample (spikes).
fn snow_mesh_top_soft(xy: vec2<f32>, fade: f32, blur: f32) -> vec3<f32> {
    let surface = snow_mesh_surface(xy, frame.camera_pos.z);
    if (surface < -1e8 || surface < frame.params.y) { return vec3<f32>(-1e9, 0.0, 0.0); }
    let lying = snow_memory_depth(xy) * fade;
    // as `snow_surface`, without its lumps: the vertex stage cannot read
    // the texture array (they shade the surface in the fragment stage)
    var pressed = 0.0;
    let extent = frame.snow_trail.z;
    if (extent > 0.0) {
        let taps = array<vec2<f32>, 5>(vec2<f32>(0.0), vec2<f32>(0.5, 0.0), vec2<f32>(-0.5, 0.0), vec2<f32>(0.0, 0.5), vec2<f32>(0.0, -0.5));
        for (var k = 0; k < 5; k++) {
            let uv = (xy + taps[k] * blur - frame.snow_trail.xy) / extent;
            if (all(uv >= vec2<f32>(0.0)) && all(uv <= vec2<f32>(1.0))) {
                pressed += textureSampleLevel(snow_trail, lin_clamp, uv, 0.0).r * 0.2;
            }
        }
    }
    // standing up only where it lies deep: as it thins (melting in rain),
    // the surface sinks into what it lies on, its footprints with it, and
    // the flat dusting is left (a thin layer kept its trenches, and the
    // puddles filled them). It stands from where the cover is whole
    // (SNOW_MESH_SOLID), so it is never seen through.
    let thick = smoothstep(SNOW_MESH_SOLID, 0.9, lying);
    return vec3<f32>(surface, lying * thick * SNOW_DEEP_TOP * 0.8 * (1.0 - 0.9 * pressed), lying);
}

@vertex
fn vs_snow_mesh(@builtin(vertex_index) vertex: u32) -> SnowMeshOut {
    let g = snow_mesh_grid();
    let n = u32(g.x);
    let reach = g.y;
    let levels = u32(g.z);
    let corners = array<vec2<u32>, 6>(
        vec2<u32>(0u, 0u), vec2<u32>(1u, 0u), vec2<u32>(1u, 1u),
        vec2<u32>(0u, 0u), vec2<u32>(1u, 1u), vec2<u32>(0u, 1u));
    let quad = vertex / 6u;
    let level = min(quad / (n * n), levels - 1u);
    let local = quad % (n * n);
    let cell_ij = vec2<u32>(local % n, local / n);
    // Nested squares around my avatar (not the camera: orbiting leaves
    // them still), each `n` cells a side, each level's cells twice its
    // finer one's. Each is centred on me snapped to twice its own cell, so
    // its vertices lie on the world's grid of its cells and the finer
    // square inside it covers whole cells of it: as I walk, a vertex never
    // slides over the ground (one warped grid moved its coarse cells a fine
    // cell at a time, and they changed shape: the snow's outline popped)
    let cam = frame.camera_pos.xyz;
    var me = frame.snow_trail_step.xy;
    if (all(me == vec2<f32>(0.0))) { me = cam.xy; }
    let s = SNOW_MESH_FIRST / f32(n) * f32(1u << level);
    let half = f32(n / 2u) * s;
    let origin = floor(me / (2.0 * s)) * 2.0 - vec2<f32>(f32(n / 2u));
    let last = level + 1u == levels;
    var out: SnowMeshOut;
    out.valid = 0.0;
    out.n = vec3<f32>(0.0, 0.0, 1.0);
    out.ground = vec3<f32>(0.0, 0.0, 1.0);
    out.base = -1e9;
    // the finer square's cells (drawn by it), and the cells past the
    // reach: nothing (a triangle of one point)
    let lo = (origin + vec2<f32>(cell_ij)) * s;
    var skip = max(abs(lo.x + 0.5 * s - me.x), abs(lo.y + 0.5 * s - me.y)) - 0.5 * s > reach;
    if (level > 0u) {
        let fine = 0.5 * s;
        let hole = floor(me / (2.0 * fine)) * 2.0 * fine - vec2<f32>(f32(n / 2u)) * fine;
        let inside = lo - hole;
        let span = f32(n) * fine;
        skip = skip || (all(inside >= vec2<f32>(-0.001)) && all(inside + vec2<f32>(s) <= vec2<f32>(span + 0.001)));
    }
    if (skip) {
        out.world = cam;
        out.clip = vec4<f32>(0.0, 0.0, 0.0, 1.0);
        return out;
    }
    let gv = origin + vec2<f32>(cell_ij + corners[vertex % 6u]);
    let xy = snow_mesh_morph(gv, s, half, me, last);
    // thinning to nothing toward the reach: no step at its edge
    let edge = snow_mesh_edge(xy, me, reach);
    // and as the flat snow, thinning on a slope, gone past about 55°: it
    // sinks into the ground there, its height with it, rather than end in
    // a slab cut along its triangles (teeth, and slivers along their edges)
    let ground = snow_mesh_ground(xy);
    let fade = edge * smoothstep(0.55, 0.85, ground.z);
    let cell = s;
    let c = snow_mesh_top_soft(xy, fade, cell);
    out.base = c.x;
    // judged on level ground, the deep snow stood whole on a slope the
    // flat snow only dusted (two layouts of the same snow)
    out.ground = ground;
    // whether the triangle is drawn, judged once, by its first vertex (the
    // value the fragments take, `valid` being flat): one value for the
    // whole triangle (where its vertices differed, a sliver of it was drawn
    // along its other edge, spikes), and the other two vertices spared the
    // work (it read about two thirds of each vertex's shelter map taps)
    let first = (vertex % 6u) / 3u * 3u;
    var whole = false;
    if (vertex % 6u == first) {
        whole = snow_mesh_triangle_whole(origin, cell_ij, first, s, half, me, last, reach, ground);
    }
    if (c.x < -1e8) {
        out.world = vec3<f32>(xy, cam.z);
        out.clip = world_clip(out.world);
        return out;
    }
    // a puff, not a slab: toward a jump of the surface under it (a roof's
    // or a ledge's edge, a kerb) within 30 cm, the snow rounds down to
    // nothing at the edge itself (looked for 6, 15 and 30 cm away)
    let dirs = array<vec2<f32>, 4>(vec2<f32>(1.0, 0.0), vec2<f32>(-1.0, 0.0), vec2<f32>(0.0, 1.0), vec2<f32>(0.0, -1.0));
    // (and one cell away: the grid's own neighbour, its cells up to 30 cm
    // wide out from the camera, must not be across a jump either)
    let away = array<f32, 4>(0.06, 0.15, 0.3, cell);
    let keep_at = array<f32, 4>(0.0, 0.5, 0.85, 0.0);
    // a step, not a slope: the two sides of a slope rise and fall alike
    // (their sum is twice the middle), a kerb's or a ledge's does not
    // (10 cm whatever the distance flattened the snow on every hill out
    // from its coarse cells)
    var keep = 1.0;
    for (var axis = 0; axis < 2; axis++) {
        for (var r = 0; r < 4; r++) {
            let a = snow_mesh_top(xy + dirs[axis * 2] * away[r], fade);
            let b = snow_mesh_top(xy + dirs[axis * 2 + 1] * away[r], fade);
            let bent = abs(a.x + b.x - 2.0 * c.x);
            let rise = max(abs(a.x - c.x), abs(b.x - c.x));
            if (a.x < -1e8 || b.x < -1e8 || bent > 0.1 || rise > 0.1 + 0.7 * away[r]) {
                keep = min(keep, keep_at[r]);
            }
        }
    }
    // the facing, from the neighbours one cell away
    var h: array<f32, 4>;
    for (var k = 0; k < 4; k++) {
        let t = snow_mesh_top(xy + dirs[k] * cell, fade);
        h[k] = select(t.x + t.y, c.x + c.y, t.x < -1e8 || abs(t.x - c.x) > 0.12 + 0.7 * cell);
    }
    let top = c.x + c.y * keep;
    let nrm = normalize(vec3<f32>(h[1] - h[0], h[3] - h[2], 2.0 * cell));
    // 8 mm above the surface where only a dusting lies: no fighting with it
    out.world = vec3<f32>(xy, top + 0.008);
    out.clip = world_clip(out.world);
    out.n = nrm;
    out.valid = select(0.0, 1.0, whole);
    return out;
}

// Whether a triangle of deep snow's grid is drawn: its corners `first` to
// `first + 2` of `vs_snow_mesh`'s cell `cell_ij` (the first one's ground
// facing given). Dropped where the surface under it jumps more than 10 cm
// across it (a ledge, a roof's edge), not drawn up as a wall; drawn where
// the snow lies whole at all three corners.
fn snow_mesh_triangle_whole(origin: vec2<f32>, cell_ij: vec2<u32>, first: u32, s: f32, half: f32, me: vec2<f32>, last: bool, reach: f32, first_ground: vec3<f32>) -> bool {
    let corners = array<vec2<u32>, 6>(
        vec2<u32>(0u, 0u), vec2<u32>(1u, 0u), vec2<u32>(1u, 1u),
        vec2<u32>(0u, 0u), vec2<u32>(1u, 1u), vec2<u32>(0u, 1u));
    let z = frame.camera_pos.z;
    var lowest = 1e9;
    var highest = -1e9;
    var at: array<vec2<f32>, 3>;
    var hb: array<f32, 3>;
    for (var k = 0u; k < 3u; k++) {
        at[k] = snow_mesh_morph(origin + vec2<f32>(cell_ij + corners[first + k]), s, half, me, last);
        hb[k] = snow_mesh_surface(at[k], z);
        lowest = min(lowest, hb[k]);
        highest = max(highest, hb[k]);
    }
    // not too steep for snow to stay (35°, or 10 cm across a cell of a few
    // centimetres), and no step inside it: each edge's middle on the line
    // between its ends. A fixed 10 cm across it dropped the outer, coarse
    // cells on any hill (they came back as I came nearer, finer)
    // (and none of them under the water, where `snow_mesh_top_soft` puts
    // no snow: that vertex would stand at the camera's height)
    if (lowest < -1e8 || lowest < frame.params.y || highest - lowest > max(0.1, 0.7 * s * 1.4142)) { return false; }
    for (var k = 0u; k < 3u; k++) {
        let j = (k + 1u) % 3u;
        let mid = snow_mesh_surface((at[k] + at[j]) * 0.5, z);
        if (mid < -1e8 || abs(mid - 0.5 * (hb[k] + hb[j])) > 0.1) { return false; }
    }
    // the snow whole at each corner, as the flat snow lies there (by the
    // facing of the ground; the first corner's is the vertex's own)
    for (var k = 0u; k < 3u; k++) {
        var facing = first_ground;
        if (k > 0u) { facing = snow_mesh_ground(at[k]); }
        let lies = snow_memory_depth(at[k]) * snow_mesh_edge(at[k], me, reach) * smoothstep(0.55, 0.85, facing.z);
        if (lies <= SNOW_MESH_SOLID) { return false; }
    }
    return true;
}

// How deep the snow lies (0..1) before deep snow's surface stands: where
// the cover is whole (`snow_cover_lit`: settled snow covers all from 0.65).
// Thinner, it is the flat dusting on the ground itself. The surface writes
// the depth, which the wet pass after it reads: a surface partly seen
// through showed the ground half through it, and took the wet pass's wet
// sheen and puddles as if it were the ground (a square of them around me,
// as a dusting lay or as the snow melted in rain).
const SNOW_MESH_SOLID: f32 = 0.65;

// A pixel of deep snow's own surface (`vs_snow_mesh`, drawn opaque before
// the wet pass, which reads its depth as the ground's): within the grid,
// standing over the topmost surface where the snow lies whole. The wet pass
// leaves it alone: it laid its wet sheen and its puddles (ice, in snow) on
// the snow, read as level ground.
fn on_deep_snow(world: vec3<f32>) -> bool {
    if (!snow_deep()) { return false; }
    // the grid's square around my avatar, short of its fading rim
    var me = frame.snow_trail_step.xy;
    if (all(me == vec2<f32>(0.0))) { me = frame.camera_pos.xy; }
    let d = abs(world.xy - me);
    if (max(d.x, d.y) > snow_mesh_grid().y * SNOW_MESH_EDGE_FROM) { return false; }
    let surface = snow_mesh_surface(world.xy, frame.camera_pos.z);
    if (surface < -1e8) { return false; }
    // 8 mm at least: the surface's lift over what it lies on
    let up = world.z - surface;
    return up > 0.005 && up < SNOW_DEEP_TOP + 0.02 && snow_memory_depth(world.xy) * smoothstep(0.55, 0.85, snow_mesh_ground(world.xy).z) > SNOW_MESH_SOLID;
}

@fragment
fn fs_snow_mesh(in: SnowMeshOut) -> @location(0) vec4<f32> {
    // (a triangle across a jump of the surface under it: its corners said so)
    if (in.valid < 0.999) { discard; }
    // where it lies by the level ground under it, lit by its own surface
    let c = snow_cover_lit(in.clip.xy, in.world, vec3<f32>(in.world.xy, in.base), normalize(in.ground), normalize(in.n));
    // opaque or not drawn at all (what it writes in the depth hides the
    // ground): where it is not whole (far, at the distance's fade), the
    // ground's own snow shows instead
    if (c.a < 0.5) { discard; }
    return vec4<f32>(c.rgb / c.a, 1.0);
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

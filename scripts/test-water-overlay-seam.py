#!/usr/bin/env python3
"""Rasterize two water faces that share one world-space line.

Run with numpy and wgpu-py 0.31. Supply the extracted v44 shader directory
with --baseline for a paired regression. The output is linear, before display
tone mapping. It includes an artificial striped reflector.
"""
import argparse
import hashlib
import json
import re
from pathlib import Path

import numpy as np
import wgpu


WIDTH, HEIGHT = 320, 192
SHARED_ROW = 110
EYE_HEIGHT = 1.4
EDGE_DISTANCE = 8.0
EDGE_SLOPES = (0.10, -0.115)
SOURCES = Path(__file__).resolve().parents[1] / "crates/aurora-render/src/shaders"


def function(shader, name):
    start = shader.index("fn " + name + "(")
    return shader[start:shader.index("\n}", start) + 2]


def normal_atlas(device):
    size = 256
    y, x = np.mgrid[:size, :size] * (2 * np.pi / size)
    slope_x = .64*np.cos(10*x+24*y) + .33*np.cos(23*x-51*y) + .14*np.cos(43*x+75*y)
    slope_y = .50*np.sin(8*x+29*y) + .21*np.sin(52*x-32*y)
    unit = np.stack((slope_x, slope_y, np.ones_like(slope_x)), axis=2)
    unit /= np.linalg.norm(unit, axis=2, keepdims=True)
    pixels = np.concatenate((unit*.5+.5, np.ones((size, size, 1))), axis=2)
    texture = device.create_texture(size=(size, size, 1), mip_level_count=9, format="rgba8unorm",
                                    usage=wgpu.TextureUsage.TEXTURE_BINDING | wgpu.TextureUsage.COPY_DST)
    for mip in range(9):
        width = len(pixels)
        data = np.rint(pixels*255).astype("u1")
        device.queue.write_texture({"texture": texture, "mip_level": mip}, data,
                                   {"bytes_per_row": width*4}, (width, width, 1))
        if width > 1:
            pixels = pixels.reshape(width//2, 2, width//2, 2, 4).mean((1, 3))
    return texture


def shader_source(folder, slope, fft, bias):
    env = (folder / "env.wgsl").read_text()
    common = (folder / "common.wgsl").read_text()
    sample_layers = env[env.index("    // SL wave layers"):env.index("    var n = wavef")]
    # Compare the normal atlas on dry frames; both versions share the same rain-free input.
    sample_layers = sample_layers.split("    let rain=rain_on_water", 1)[0]
    helpers = [function(common, "sample_tex"), function(env, "ocean_optical_footprint"),
               function(env, "ocean_overlay_footprint"), function(env, "water_unit"),
               function(env, "ocean_swell_sky_ray"), re.search(r"const OCEAN_REFLECTION_TILT:.*?;", env)[0]]
    if "fn ocean_overlay_sample(" in env:
        helpers.extend([function(env, "ocean_overlay_sample"), function(env, "ocean_overlay_warp_axis")])
    # The vertical projection is offset so the center of a raster row lies on
    # both faces' common line at y = 8 m. Their projected gradients differ.
    y_offset = 1 - (2*SHARED_ROW+1)/HEIGHT + EYE_HEIGHT/EDGE_DISTANCE
    setup = f"""
struct Frame {{water_waves:vec4f,tex_lod:vec4f,tex_slots:vec4u}}
const frame=Frame(vec4f(0.21,0.14,0.08,-0.27),vec4f({bias},0.,0.,0.),vec4u(0,0,0,1));
const tex_loc=array<u32,2>(0,0);
fn water_fx_on(bit:u32)->bool {{return {str(fft).lower()};}}
@group(0) @binding(0) var tex_pages:texture_2d_array<f32>;
@group(0) @binding(1) var tex_sampler:sampler;
struct Attr{{@builtin(position) clip:vec4f,@location(0) world_pos:vec3f}}
@vertex fn vs(@builtin(vertex_index) i:u32)->Attr{{
 let vertex=array<vec2f,6>(vec2f(-32.,0.8),vec2f(32.,0.8),vec2f(32.,64.),
                             vec2f(-32.,0.8),vec2f(32.,64.),vec2f(-32.,64.))[i];
 let z={slope}*(vertex.y-{EDGE_DISTANCE});
 return Attr(vec4f(vertex.x*{HEIGHT/WIDTH},(z-{EYE_HEIGHT})+{y_offset}*vertex.y,
                    0.5*vertex.y,vertex.y),vec3f(vertex,z));
}}
fn analytic_wave(p:vec2f,t:f32)->vec3f{{return vec3f(0.,0.,1.);}}
"""
    fragment = f"""
@fragment fn fs(in:Attr)->@location(0) vec4f{{
 let t=0.;let source=vec3f(in.world_pos.xy,-{EYE_HEIGHT});
 let optics=ocean_optical_footprint(source,source.y,vec3f({2/HEIGHT},0.,0.),vec3f(0.,0.,{-2/HEIGHT}),
                                     mat2x2f(dpdx(source.xy),dpdy(source.xy)));
 let ocean_dx=optics[0];let ocean_dy=optics[1];
{sample_layers}
 let incident=normalize(in.world_pos-vec3f(0.,0.,{EYE_HEIGHT}));
 let normal=normalize(vec3f(wavef.xy*0.05,1.));
 let ray=ocean_swell_sky_ray(incident,normal,vec3f(0.,0.,1.),0.);
 let brightness=.5+.45*sin(32.*ray.x+4.*ray.z);
 return vec4f(wavef.xy,brightness,1.);
}}
"""
    source = setup + "\n".join(helpers) + fragment
    return (source.replace("tex_pages[texture_page_index(loc)]", "tex_pages")
                  .replace("tex_pages[loc >> 16u]", "tex_pages")
                  .replace("tex_loc.values[", "tex_loc["))


def draw(device, target, normal_view, sampler, code):
    module = device.create_shader_module(code=code)
    pipeline = device.create_render_pipeline(
        layout="auto", vertex={"module": module, "entry_point": "vs"}, primitive={"topology": "triangle-list"},
        fragment={"module": module, "entry_point": "fs", "targets": [{"format": "rgba32float"}]})
    bindings = device.create_bind_group(layout=pipeline.get_bind_group_layout(0),
                                        entries=[{"binding": 0, "resource": normal_view}, {"binding": 1, "resource": sampler}])
    encoder = device.create_command_encoder()
    render = encoder.begin_render_pass(color_attachments=[{"view": target.create_view(), "load_op": "clear",
                                                       "store_op": "store", "clear_value": (0, 0, 0, 0)}])
    render.set_pipeline(pipeline)
    render.set_bind_group(0, bindings)
    render.draw(6)
    render.end()
    device.queue.submit([encoder.finish()])
    data = device.queue.read_texture({"texture": target}, {"bytes_per_row": WIDTH*16}, (WIDTH, HEIGHT, 1))
    image = np.frombuffer(data, dtype="<f4").reshape(HEIGHT, WIDTH, 4)
    edge = image[SHARED_ROW, 24:-24].copy()
    assert np.all(edge[:, 3] == 1) and np.isfinite(edge).all()
    return edge


def rms(data):
    return float(np.sqrt(np.mean(data.astype("f8")**2)))


def main():
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("--baseline", type=Path)
    args.add_argument("--output", type=Path)
    options = args.parse_args()
    adapter = wgpu.gpu.request_adapter_sync()
    device = adapter.request_device_sync(required_features=["texture-adapter-specific-format-features"])
    atlas = normal_atlas(device)
    normal_view = atlas.create_view(dimension="2d-array")
    sampler = device.create_sampler(address_mode_u="repeat", address_mode_v="repeat", mag_filter="linear",
                                    min_filter="linear", mipmap_filter="linear")
    target = device.create_texture(size=(WIDTH, HEIGHT, 1), format="rgba32float",
                                   usage=wgpu.TextureUsage.RENDER_ATTACHMENT | wgpu.TextureUsage.COPY_SRC)
    results = {"scope": "Isolated production EEP overlay and reflected sky ray. Two planes share 272 pixel centers in world coordinates, with identical normal-map phase. Brightness samples a diagnostic striped reflector. Linear, before display mapping.",
               "eye_height_m": EYE_HEIGHT, "edge_distance_m": EDGE_DISTANCE, "plane_slopes": EDGE_SLOPES,
               "adapter": adapter.info["device"], "runs": {}}
    for bias in (0., -1., .75):
        legacy = {}
        for name, folder in [("current", SOURCES), ("baseline", options.baseline)]:
            if folder is None:
                continue
            version = results["runs"].setdefault(name, {"env_sha256": hashlib.sha256((folder/"env.wgsl").read_bytes()).hexdigest()})
            for fft in (True, False):
                pair = [draw(device, target, normal_view, sampler, shader_source(folder, s, fft, bias)) for s in EDGE_SLOPES]
                delta = pair[0] - pair[1]
                key = ("FFT" if fft else "legacy") + f"_bias_{bias:+g}"
                version[key] = {"overlay_xy_rms": rms(delta[:, :2]), "reflected_stripe_rms": rms(delta[:, 2])}
                if fft and name == "current":
                    assert version[key]["overlay_xy_rms"] < .001
                if not fft:
                    legacy[name] = np.stack(pair)
        if options.baseline:
            error = float(np.max(np.abs(legacy["current"]-legacy["baseline"])))
            assert error < .0001
            results.setdefault("legacy_max_difference", {})[str(bias)] = error
    encoded = json.dumps(results, indent=2) + "\n"
    if options.output:
        options.output.write_text(encoded)
    print(encoded)


if __name__ == "__main__":
    main()

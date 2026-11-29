#!/usr/bin/env python3
"""Probe the shipped cliff wash and authored deposit over time on a measured wall.

Run python scripts/test-cliff-contact.py [report.json] from any directory
with wgpu-py 0.31.1 and NumPy. --baseline-shaders compares an older shader tree.
This measures material output before lighting or tonemapping. The native viewer
and water_bed tests exercise mesh admission separately.
"""
import argparse
import hashlib
import json
from pathlib import Path

import numpy as np
import wgpu

root = Path(__file__).resolve().parents[1]
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("output", type=Path, nargs="?")
parser.add_argument("--baseline-shaders", type=Path)
args = parser.parse_args()
shaders = root / "crates/aurora-render/src/shaders"
art = (root / "assets/ocean-foam/shore-film.rgba8").read_bytes()
adapter = wgpu.gpu.request_adapter_sync()
device = adapter.request_device_sync()
texture_use = wgpu.TextureUsage

# The 1:16 native bank reaches sea level at x=0. The cliff's measured front
# lies five metres out, faces -X, and is grounded beneath this native bank.
size = 128
data_row = 65 + 2 * size
posts = np.zeros((data_row + 1, size, 4), np.float32)
posts[64, 0] = [-256, -256, 512, 1]
for col in range(size):
    x = (col + 0.5) * 4 - 256
    packed = (round(max(0, min(127.99, 64 + x)) * 128) << 8) | 255
    posts[65:65 + size, col] = [x/16, 0, 0, packed]
posts[65+size+62:65+size+66, 62] = [1, 0, 0, 0]
posts[data_row, :100] = [0, 0, -1, 0]
chart = device.create_texture(size=(size, posts.shape[0], 1), format="rgba32float",
                              usage=texture_use.COPY_DST | texture_use.TEXTURE_BINDING)
device.queue.write_texture({"texture": chart}, posts.tobytes(), {"bytes_per_row": size * 16},
                           (size, posts.shape[0], 1))
film = device.create_texture(size=(512, 512, 7), mip_level_count=10, format="rgba8unorm",
                             usage=texture_use.COPY_DST | texture_use.TEXTURE_BINDING)
offset = 0
for mip in range(10):
    n = 512 >> mip
    span = n*n*4
    device.queue.write_texture({"texture": film, "mip_level": mip, "origin": (0, 0, 6)},
                               art[offset:offset+span], {"bytes_per_row": n*4}, (n, n, 1))
    offset += span
assert offset == len(art)
sampler = device.create_sampler(address_mode_u="repeat", address_mode_v="repeat",
                                mag_filter="linear", min_filter="linear", mipmap_filter="linear")
bindings = [chart.create_view(), film.create_view(dimension="2d-array"), sampler]
scenarios = ["exposed_wall", "low_amplitude_0p35", "opposite_face", "no_measured_front",
             "shared_family_held", "wave_energy_zero", "foam_disabled", "wet_ground_disabled",
             "above_reach", "downfacing", "excluded", "reflection_pass", "survey_absent",
             "terrain_facet_gentle", "terrain_facet_steep", "terrain_shared_normal_a", "terrain_shared_normal_b", "upright_wall_at_5m"]
points = 16
frames = 512
count = len(scenarios) * points * frames
prefix = """
struct Family {rotations:vec4f,state:vec4f}
struct Waves {macro_wave:Family}
struct Fx {counts:vec4u,wave_frame:Waves,caustic_center:vec4f}
var<private> water_fx:Fx;
var<private> reflected:bool;
var<private> excluded:bool;
fn in_reflection_pass()->bool{return reflected;}
fn water_fx_on(bit:u32)->bool{return (water_fx.counts.z&bit)!=0u;}
fn water_excluded(pos:vec3f)->bool{return excluded;}
@group(0) @binding(0) var<storage,read_write> out:array<vec4f>;
@group(0) @binding(1) var water_ground:texture_2d<f32>;
@group(0) @binding(2) var ocean_foam_pattern:texture_2d_array<f32>;
@group(0) @binding(3) var vessel_foam_sampler:sampler;
// Separate the production material's foam opacity from source color. Black
// dry ground/sky and unit white foam return its actual final linear mix.
fn sky_color(p:vec3f)->vec3f{return vec3f(0.);}
fn ocean_film_light(n:vec3f,a:f32,v:vec3f,sh:f32)->vec3f{return vec3f(1.);}
"""
main = """
@compute @workgroup_size(64) fn probe(@builtin(global_invocation_id) id:vec3u) {
    let m=id.x/8192u;let i=id.x%8192u;
    let t=f32(i/16u)*0.125;
    let y=(f32(i%16u)+0.5)*0.44-3.52;
    water_fx.counts.z=16384u|1024u|2u;
    water_fx.caustic_center.z=1.;
    water_fx.wave_frame.macro_wave.rotations=vec4f(1.,0.,1.,0.);
    water_fx.wave_frame.macro_wave.state=vec4f(-1.-t,1.,0.,0.);
    var p=vec3f(-5.,y,.023);var n=normalize(vec3f(-1.,0.,-.045));
    switch(m) {
        case 1u:{water_fx.wave_frame.macro_wave.state.y=.35;p.z=.009;}
        case 2u:{n.x=-n.x;}
        case 3u:{p.y+=24.;}
        case 4u:{water_fx.wave_frame.macro_wave.state.w=1.;}
        case 5u:{water_fx.wave_frame.macro_wave.state.y=0.;}
        case 6u:{water_fx.counts.z&=~2u;}
        case 7u:{water_fx.counts.z&=~1024u;}
        case 8u:{p.z=.45;} case 9u:{n=vec3f(0.,0.,-1.);}
        case 10u:{excluded=true;} case 11u:{reflected=true;} case 12u:{p.x=300.;}
        case 13u,14u,15u,16u:{
            p=vec3f(.10,y,.023);
            var s=.42;if(m==13u){s=.18;}if(m==14u){s=.70;}
            n=normalize(vec3f(-s,0.,1.));
        }
        case 17u:{n=vec3f(-1.,0.,0.);}
        default:{}
    }
    var receive:f32;
    let wash=shore_surface_sample(p,n,&receive);
    let color=shore_surface_color(vec3f(0.),p,n,normalize(vec3f(-1.,1.,.5)),1.,wash,
                                  vec3f(0.,.003,0.),vec3f(0.,0.,.003));
    out[id.x]=vec4f(wash.sheen,wash.wetness,color.x,receive);
}
"""

def section(source, key):
    start = source.index(key)
    return source[start:source.index("\n}", start)+2] + "\n"

def run(path):
    env = (path/"env.wgsl").read_text()
    common = (path/"common.wgsl").read_text()
    source = (path/"shoreward_wave.wgsl").read_text() + prefix
    for name in ["shore_art_phase", "shore_film_axis", "shore_film_detail"]:
        source += section(common, "fn "+name+"(")
    source += section(env, "struct ShoreResidue")
    for name in ["shore_terrace_cover", "shore_rock_retention", "shore_surface_sample"]:
        source += section(env, "fn "+name+"(")
    # Gentle terrain is probed only for its classification, not its deposit.
    # The beach strand channel is zero on a vertical cliff.
    source += "fn shore_deposit_coverage(p:vec3f,w:ShoreResidue,dx:vec2f,dy:vec2f)->f32{return 0.;}\n"
    source += section(env, "fn shore_surface_color(") + main
    module = device.create_shader_module(code=source)
    pipeline = device.create_compute_pipeline(layout="auto", compute={"module": module, "entry_point": "probe"})
    buffer = device.create_buffer(size=count*16, usage=wgpu.BufferUsage.STORAGE | wgpu.BufferUsage.COPY_SRC)
    group = device.create_bind_group(layout=pipeline.get_bind_group_layout(0), entries=[
        {"binding":0, "resource":{"buffer":buffer}}, *[
            {"binding":i+1, "resource":resource} for i, resource in enumerate(bindings)]])
    encoder = device.create_command_encoder()
    job = encoder.begin_compute_pass()
    job.set_pipeline(pipeline)
    job.set_bind_group(0,group)
    job.dispatch_workgroups(count//64)
    job.end()
    device.queue.submit([encoder.finish()])
    return np.frombuffer(device.queue.read_buffer(buffer), np.float32).copy().reshape(len(scenarios),frames,points,4)

def report(a):
    return {name: {"peak_sheen": float(v[:,:,0].max()), "peak_wetness":float(v[:,:,1].max()),
                   "peak_authored_foam_opacity":float(v[:,:,2].max()),
                   "samples_with_foam_opacity_above_1pct":int((v[:,:,2]>.01).sum()),
                   "frames_with_any_foam_above_1pct":int((v[:,:,2].max(axis=1)>.01).sum()),
                   "samples_with_sheen_above_5pct":int((v[:,:,0]>.05).sum())}
            for k, (name, v) in enumerate(zip(scenarios, a)) if k<13 or k==17}

def close(a,b):
    return np.allclose(a,b,atol=1e-6)

a = run(shaders)
rows = report(a)
assert np.allclose(a[17,:,:,2],a[0,:,:,2],atol=1e-6)
assert a[0,:,:,0].max()>.08 and a[0,:,:,2].max()>.04
assert 0 < rows[scenarios[0]]["samples_with_foam_opacity_above_1pct"] < points*frames
assert a[1,:,:,0].max()>.02 and a[1,:,:,2].max()>.01
assert close(a[[2,3,4,5,8,9,10,11,12],:,:,:3],0.)
assert close(a[6,:,:,0:2],a[0,:,:,0:2]) and close(a[6,:,:,2],0.)
assert np.max(abs(a[7,:,:,2]-a[0,:,:,2])) <= .0008  # 0.78 maximum opacity × 0.001 material-fetch gate
assert close(a[7,:,:,0:2],0.), (a[7,:,:,0].max(),a[7,:,:,1].max())
# The two native terrain triangles share an interpolated normal at their edge.
# Re-evaluate both exactly at the edge, where continuous classification must
# match at every time. Deliberately provide separate geometric facet normals
# as a control to establish that this crease is capable of exposing the issue.
old_gap = abs(a[13,:,:,3]-a[14,:,:,3]).max()
new_gap = abs(a[15,:,:,3]-a[16,:,:,3]).max()
assert old_gap>.10 and new_gap==0.
result = {"scope":"64 s at 8 Hz, 16 spatial samples across a 7.04 m stretch of a vertical cliff 5 m seaward of native terrain. Measured 0.5 m frontage supplies a normal and zero shadow/travel. Production WGSL including the shipped material projection evaluates wetness and foam opacity before scene lighting. The normal comparison holds world position fixed; it is a synthetic shared-edge control, not a measurement of a particular live region.",
          "samples_per_scenario":points*frames,"adapter":adapter.info["device"],"shore_film_sha256":hashlib.sha256(art).hexdigest(),
          "current":rows,"terrain_shared_edge":{"facet_normal_max_receiver_jump":float(old_gap),
                                                  "continuous_normal_max_receiver_jump":float(new_gap)}}
if args.baseline_shaders:
    before=run(args.baseline_shaders)
    result["v43"]=report(before)
    assert close(before[[0,17],:,:,:3],0.)
out=json.dumps(result,indent=2)+"\n"
if args.output:
    args.output.write_text(out)
else:
    print(out,end="")

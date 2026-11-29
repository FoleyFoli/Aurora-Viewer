#!/usr/bin/env python3
"""Check rock retention and shallow source fog using the packaged WGSL.

Requires Python 3, numpy and wgpu-py 0.31.1 with a working native WebGPU
adapter. The reference result used Mesa llvmpipe over Vulkan on Linux.
An adapter must support rendering to and sampling a depth32float texture.
Run from any directory with

    python path/to/source/scripts/test-shore-contact.py [result.json]

Without an output path, the JSON goes to stdout. Every assertion runs before
the report is written. The synthetic fixtures bypass object classification,
the application's clock and full scene lighting. The rock fixture uses a
real synthetic survey texture and calls the production terrain/rock material
classifier. Its shared-family zero-speed control injects the shader state
produced for zero authored macro velocity and sweeps possible clock phases.
"""

import argparse
from pathlib import Path
import hashlib
import json

import numpy as np
import wgpu

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("output", type=Path, nargs="?", help="optional output JSON path")
args = parser.parse_args()
base = Path(__file__).resolve().parents[1] / "crates" / "aurora-render" / "src" / "shaders"
common=(base/"common.wgsl").read_text()
env=(base/"env.wgsl").read_text()
wave=(base/"shoreward_wave.wgsl").read_text()
def section(src,key):
    start=src.index(key)
    return src[start:src.index("\n}",start)+2]+"\n"
def fn(src,name): return section(src, "fn "+name+"(")
ad=wgpu.gpu.request_adapter_sync()
dev=ad.request_device_sync()
b=wgpu.BufferUsage
t=wgpu.TextureUsage
def run(source, entry, n, resources):
    module=dev.create_shader_module(code=source)
    pipeline=dev.create_compute_pipeline(layout='auto',compute={'module':module,'entry_point':entry})
    output=dev.create_buffer(size=n*16,usage=b.STORAGE|b.COPY_SRC)
    bind=[{'binding':0,'resource':{'buffer':output}}]+[{'binding':i+1,'resource':r} for i,r in enumerate(resources)]
    group=dev.create_bind_group(layout=pipeline.get_bind_group_layout(0),entries=bind)
    encoder=dev.create_command_encoder()
    job=encoder.begin_compute_pass()
    job.set_pipeline(pipeline);job.set_bind_group(0,group);job.dispatch_workgroups((n+63)//64);job.end()
    dev.queue.submit([encoder.finish()])
    return np.frombuffer(dev.queue.read_buffer(output),np.float32).copy().reshape(n,4)
harness_prefix="""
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
"""
rock_source=wave+harness_prefix+"""
@group(0) @binding(1) var water_ground:texture_2d<f32>;
"""+section(env,"struct ShoreResidue")+fn(common,"shore_art_phase")+fn(env,"shore_terrace_cover")+fn(env,"shore_rock_retention")+fn(env,"shore_surface_sample")+"""
@compute @workgroup_size(64) fn test_rock(@builtin(global_invocation_id) g:vec3u) {
 let m=g.x/1024u;let sample=g.x%1024u; let seconds=f32(sample)*0.0625;
 water_fx.counts.z=16384u|1024u|2u;
 water_fx.caustic_center.z=1.;
 water_fx.wave_frame.macro_wave.rotations=vec4f(1.,0.,1.,0.);
 water_fx.wave_frame.macro_wave.state=vec4f(-1.-seconds,1.,0.,0.);
 var p=vec3f(0.,0.,0.027); var normal=vec3f(1.,0.,0.);
 switch(m){
   case 1u:{normal=-normal;} case 2u:{p.z=.31;} case 3u:{water_fx.counts.z&=~1024u;}
   case 4u:{water_fx.wave_frame.macro_wave.state.w=1.;} case 5u:{p.x=80.;}
   case 6u:{normal=vec3f(0.,0.,-1.);} case 7u:{normal=vec3f(0.);}
   case 8u:{reflected=true;} case 9u:{excluded=true;} case 10u:{p.x=4.;}
   case 11u:{water_fx.counts.z&=~2u;} case 12u:{water_fx.wave_frame.macro_wave.state.y=0.;}
   case 13u:{p.z=.08;} default:{}
 }
 var receiving:f32;
 let x=shore_surface_sample(p,normal,&receiving);
 out[g.x]=vec4f(x.sheen,x.wetness,x.foam,receiving);
}
"""
chart=np.zeros((129,64,4),np.float32)
chart[64,0]=[-64,-64,128,1]
for i in range(64):
    x=(i+.5)*2.-64.
    chart[65:,i,0]=-x*.18
    chart[65:,i,3]=(int((64.-x)*128)<<8)|255
terrain=dev.create_texture(size=(64,129,1),format='rgba32float',usage=t.COPY_DST|t.TEXTURE_BINDING)
dev.queue.write_texture({'texture':terrain},chart.tobytes(),{'bytes_per_row':64*16,'rows_per_image':129},(64,129,1))
scenarios=['water_facing_z_2p7cm','land_facing','above_max_31cm','wet_ground_disabled','shared_macro_zero_authored_speed','chart_absent','downfacing','no_normal','reflection_pass','excluded','offset_4m','foam_disabled','zero_energy','water_facing_z_8cm']
rr=run(rock_source,'test_rock',1024*len(scenarios),[terrain.create_view()]).reshape(len(scenarios),1024,4)
report={}
report['rock']={'scope':'Production shore_surface_sample, shore_rock_retention and full shoreward_wave evaluated from a synthetic metric 64x64 coast chart. Input macro clock advanced through a 64-second interval at 16 Hz with unit family amplitude. Measures material coefficients, before BRDF or post-processing. Object receiver eligibility is the upstream renderer contract. The zero-authored-speed case injects the shared-family state on the GPU and varies phase to verify the gate; it does not pause a running viewer.','scenario':{k:{'max_sheen':float(x[:,0].max()),'max_wetness':float(x[:,1].max()),'max_foam':float(x[:,2].max()),'sheen_gt_0p01_frames':int((x[:,0]>.01).sum()),'all_frames':len(x)} for k,x in zip(scenarios,rr)}}
# Exposure and inundation are complementary. A lower point can show less
# exposed sheen because it remains underwater for longer. Directly sample the
# same height history to test the monotonic reach of the water and wet mark.
reach_source = rock_source[:rock_source.index("@compute @workgroup_size(64) fn test_rock")] + """
@compute @workgroup_size(64) fn test_reach(@builtin(global_invocation_id) g:vec3u) {
    let clock=-1.-f32(g.x)*0.0625;
    let family=vec4f(clock,1.,0.,0.);
    let coast=shoreward_directed_sample(water_ground,vec2f(0.),0.,family.xy,1.,
        shore_approach(vec4f(1.,0.,1.,0.),family));
    let lower=shore_runup(coast,0.027,0.34);
    let upper=shore_runup(coast,0.08,0.34);
    out[g.x]=vec4f(lower.coverage,upper.coverage,lower.high_mark,upper.high_mark);
}
"""
reach=run(reach_source,"test_reach",1024,[terrain.create_view()])
for label, index, elevation in [(scenarios[0],0,.027),(scenarios[13],1,.08)]:
    record=report['rock']['scenario'][label]
    record['inundated_frames']=int((reach[:,index]>.5).sum())
    record['recent_high_above_receiver_frames']=int((reach[:,index+2]>=elevation).sum())
    assert 0 < record['sheen_gt_0p01_frames'] < 1024
assert rr[0,:,0].max()>.10 and rr[13,:,0].max()>.06
assert 0 < (reach[:,1]>.5).sum() < (reach[:,0]>.5).sum()
assert 0 < (reach[:,3]>=.08).sum() < (reach[:,2]>=.027).sum()
assert np.array_equal(rr[0],rr[11]) and rr[0,:,2].max()==0.
assert max(rr[i,:,0].max() for i in [1,2,3,4,5,6,7,8,9,10,12])==0
# Real depth render attachment holds the same 1/(1+W) key as fs_water_mask.
# Position projection in the test has clip.w = forward y. Each scenario uses
# a vertically offset interface with a known crossing (or no interface).
depth_source="""
@vertex fn vertex(@builtin(vertex_index) i:u32)->@builtin(position) vec4f {
 let p=array<vec2f,3>(vec2f(-1.,-1.),vec2f(3.,-1.),vec2f(-1.,3.));
 return vec4f(p[i],0.,1.);
}
@fragment fn hit(@builtin(position) p:vec4f)->@builtin(frag_depth) f32 {
 let i=u32(p.x); let levels=array<f32,8>(-.07,-.04,-.0375,.005,9.,-.07,-.07,-.07);
 let level=levels[i]; if(i==4u){return 0.;}
 let ratio=(.30-level)/(.30+.04);
 return 1./(1.+8.*ratio);
}
"""
hdepth=dev.create_texture(size=(8,1,1),format='depth32float',usage=t.RENDER_ATTACHMENT|t.TEXTURE_BINDING)
dmod=dev.create_shader_module(code=depth_source)
pipe=dev.create_render_pipeline(layout='auto',vertex={'module':dmod,'entry_point':'vertex','buffers':[]},fragment={'module':dmod,'entry_point':'hit','targets':[]},primitive={'topology':'triangle-list'},depth_stencil={'format':'depth32float','depth_write_enabled':True,'depth_compare':'always'})
encoder=dev.create_command_encoder()
draw=encoder.begin_render_pass(color_attachments=[],depth_stencil_attachment={'view':hdepth.create_view(),'depth_load_op':'clear','depth_store_op':'store','depth_clear_value':0.0})
draw.set_pipeline(pipe);draw.draw(3);draw.end();dev.queue.submit([encoder.finish()])
white=dev.create_texture(size=(8,1,1),format='rgba8unorm',usage=t.TEXTURE_BINDING|t.COPY_DST)
data=np.full((8,4),255,np.uint8);data[5]=0
dev.queue.write_texture({'texture':white},data.tobytes(),{'bytes_per_row':32},(8,1,1))
fog_source=harness_prefix+"""
struct FakeFrame { view_proj:mat4x4f, camera_pos:vec4f, params:vec4f, screen:vec4f, water_air:vec4f, sky_zenith:vec4f, sun_color:vec4f, sun_dir:vec4f, water_fog:vec4f, water_params:vec4f, water_normal:vec4f, sky_glow:vec4f,sky_light:vec4f,sky_ll:vec4f,sky_ambient:vec4f,sky_blue_density:vec4f,
sky_blue_horizon:vec4f,sky_sunlight:vec4f,sky_obj_light:vec4f,sky_cloud_pd2:vec4f,fog:vec4f }
var<private> frame:FakeFrame;
fn camera_underwater()->bool{return false;}
fn camera_water_level()->f32{return 0.;}
@group(0) @binding(1) var water_interface:texture_depth_2d;
@group(0) @binding(2) var water_exclusion_mask:texture_2d<f32>;
"""+section(common,"struct WaterFog")+section(common,"struct LLAtmos")+''.join(fn(common,key) for key in [
    'colored_sky_ambient','ll_atmos_core','ll_atmos','ll_haze','srgb_to_linear','is_classic_sky',
    'legacy_water_fog_segment','legacy_water_fog_view','water_fog_segment','water_fog_view',
    'water_receiver_column','receiver_air_fog','water_receiver_fog','apply_air_fog','apply_receiver_fog'
])+fn(env,'water_source_fog')+"""
@compute @workgroup_size(64) fn test_fog(@builtin(global_invocation_id) g:vec3u) {
 if(g.x>=16u){return;} let index=g.x%8u;
 // Matrix maps x to normalized screen x and forward y to clip.w.
 frame.view_proj=mat4x4f(vec4f(1.,0.,0.,0.),vec4f(0.,0.,0.,1.),vec4f(0.),vec4f(0.));
 frame.camera_pos=vec4f(0.,0.,.30,1.);
 frame.water_air=vec4f(0.,-6.,6.,0.);
 frame.screen=vec4f(8.,1.,0.,0.);
 frame.water_fog=vec4f(.014,.066,.12,0.);
 frame.sky_zenith=vec4f(.4,.5,.7,1.);
 frame.sun_color=vec4f(1.);frame.sun_dir.z=.5;
 water_fx.wave_frame.macro_wave.state.y=1.;
 water_fx.counts.z=2305u;
 if(index==6u){water_fx.counts.z&=~2048u;}
 if(index==7u){frame.screen.x=7.;}
 let x=8.*(2.*(f32(index)+.5)/8.-1.);
 let p=vec3f(x,8.,-.04);
 let before=water_fog_view(p-frame.camera_pos.xyz,4.);
 let column=water_receiver_column(p);
 let after=water_receiver_fog(p,4.,column,before,true);
 if(g.x<8u){out[g.x]=vec4f(before.transmission,column.x);}
 else{out[g.x]=vec4f(after.transmission,column.y);}
}
"""
a=run(fog_source,"test_fog",16,[hdepth.create_view(),white.create_view()]).reshape(2,8,4)
cases=['retreated_below_receiver','zero_thickness','2p5mm_remaining','4p5cm_remaining','no_intersection','excluded','fft_off','wrong_viewport']
report['fog']={'scope':'Production water_receiver_column and water_receiver_fog including their actual segment and reference equations, reading a depth32float raster key and exclusion mask. An air-side eye at +0.30m and a receiver at -0.04m are 8m apart along the camera forward axis. Oblique ray distances vary by pixel. k_d=4 in the curve with test EEP water tint. Results are per-channel linear transmission; a value of 1 means zero source attenuation.','scenario':{k:{'previous_reference_rgb':a[0,i,:3].tolist(),'v42_rgb':a[1,i,:3].tolist(),'submerged_ray_fraction':float(a[0,i,3]),'confidence':float(a[1,i,3])} for i,k in enumerate(cases)}}
assert np.all(a[1,:2,:3]>.9999) and np.all(a[1,4,:3]==1)
assert a[1,2,0]>a[1,3,0] and a[1,2,0]<1. and a[0,0,0]<.8
assert np.allclose(a[1,5:,:3],a[0,5:,:3]) and np.all(a[1,5:,3]==0)
# Exercise both complete source-fog and refraction-undo entry points. The PBR
# sky uses actual LLAtmos from common.wgsl, including its nonlinear airlight.
haze_source = fog_source[:fog_source.index("@compute @workgroup_size(64) fn test_fog")] + """
@compute @workgroup_size(64) fn test_haze(@builtin(global_invocation_id) g:vec3u) {
 if(g.x>=32u){return;} let m=g.x%8u;let plane=g.x/8u;
 var index=0u;if(m==4u || m==5u){index=2u;}
 if(m==6u || m==7u){index=3u;}
 frame.view_proj=mat4x4f(vec4f(1.,0.,0.,0.),vec4f(0.,0.,0.,1.),vec4f(0.),vec4f(0.));
 frame.camera_pos=vec4f(0.,0.,.30,1.);frame.water_air=vec4f(0.,-6.,6.,0.);frame.screen=vec4f(8.,1.,0.,0.);
 water_fx.counts.z=2305u;water_fx.wave_frame.macro_wave.state.y=1.;
 frame.water_fog=vec4f(.014,.066,.12,4.);frame.water_normal.w=4.;
 frame.sky_zenith=vec4f(.4,.5,.7,1.);frame.sun_color=vec4f(1.);frame.sun_dir.z=.5;
 frame.sky_glow=vec4f(1.,0.,1.,160.);
 frame.sky_light=vec4f(.1,.2,.97,1.);
 frame.sky_ll=vec4f(0.,1.,1.,0.);frame.sky_ambient=vec4f(.31,.36,.39,.22);
 frame.sky_blue_density=vec4f(.12,.21,.35,.25);frame.sky_blue_horizon=vec4f(.5,.6,.8,.55);
 frame.sky_sunlight.w=.4;frame.sky_obj_light=vec4f(1.);frame.sky_cloud_pd2.w=1.;
 frame.fog=vec4f(.16,.3,.51,.07);
 let classic=m==2u || m==3u || m==5u || m==7u;
 if(classic){frame.sky_ll.x=1.;}
 var p=vec3f(8.*(2.*(f32(index)+.5)/8.-1.),8.,-.04);
 if(m==0u || m==1u){p.z=select(-.00001,.00001,m==1u);}
 let base=vec3f(.56,.20,.053);var input=base;
 if(classic && m!=3u){input=ll_haze(base,ll_atmos(p-frame.camera_pos.xyz));}
 let rendered=apply_receiver_fog(input,p,classic);
 let undo=water_source_fog(p);
 let recovered=max(rendered-undo.color,vec3f(0.))/max(undo.transmission,vec3f(.05));
 let column=water_receiver_column(p);
 let wet=(p-frame.camera_pos.xyz)*column.x;
 let volume=water_fog_segment(wet,4.,0.,max(-wet.z,0.));
 let expected_water=input*volume.transmission+volume.color;
 var expected=expected_water;
 if(!classic){expected=ll_haze(expected_water,ll_atmos(p-wet-frame.camera_pos.xyz));}
 if(plane==0u){out[g.x]=vec4f(rendered,undo.transmission.x);}
 if(plane==1u){out[g.x]=vec4f(expected,column.x);}
 if(plane==2u){out[g.x]=vec4f(recovered,column.y);}
 if(plane==3u){out[g.x]=vec4f(input,1.);}
}
"""
haze_samples = run(haze_source,"test_haze",32,[hdepth.create_view(),white.create_view()]).reshape(4,8,4)
rendered,expected,recovered,inputs = haze_samples
labels = [
    "pbr_exposed_10um_below_datum", "pbr_exposed_10um_above_datum",
    "classic_prehazed_terrain", "classic_fullbright",
    "pbr_thin_water", "classic_prehazed_thin_water",
    "pbr_thicker_water", "classic_prehazed_thicker_water"
]
rows = {}
for i,label in enumerate(labels):
    rows[label] = {
        "composited_rgb": rendered[i,:3].tolist(),
        "independent_once_through_air_and_water_rgb": expected[i,:3].tolist(),
        "max_error_from_once_through_air_and_water": float(abs(rendered[i,:3]-expected[i,:3]).max()),
        "max_refraction_input_recovery_error": float(abs(recovered[i,:3]-inputs[i,:3]).max()),
    }
assert np.max(abs(rendered[:,:3]-expected[:,:3])) < 2e-5
assert np.max(abs(recovered[:,:3]-inputs[:,:3])) < 2e-5
assert np.max(abs(rendered[0,:3]-rendered[1,:3])) < 3e-6
assert np.max(abs(inputs[0,:3]-rendered[0,:3])) > .1
report["strong_haze"] = {
    "scope":"Production EEP atmospheric functions and receiver/refraction transport. A common source color crosses the zero-height datum under a receded interface in strong haze. Classic pre-hazed shaded color and classic fullbright enter with their authored haze policy. The last four samples also contain a measured submerged interval.",
    "exposed_max_rgb_step_across_20_micrometres": float(np.max(abs(rendered[0,:3]-rendered[1,:3]))),
    "scenario":rows
}
# Isolate the depth-derived gate from foam, chart construction and render
# target shading. Inputs are metric derivatives of a coherent or broken
# 1 cm raster footprint. A depth of 12m is the caller's unknown-bed fallback.
eligibility_source = fn(env, "shore_visible_contact") + """
@group(0) @binding(0) var<storage, read_write> results:array<vec4f>;
@compute @workgroup_size(64) fn test_eligibility(@builtin(global_invocation_id) g:vec3u) {
    if(g.x>=12u){return;}
    let dx=vec3f(.01,0.,0.);
    let dy=vec3f(0.,.01,0.);
    var cross_normal=vec3f(.0001,0.,0.);
    var delta=vec3f(.001,.025,.004);
    var span=.01;
    var gap=length(delta);
    var bed=12.;
    switch(g.x){
        case 0u:{cross_normal=vec3f(0.,0.,.0001);}
        case 1u:{}
        case 2u:{span=.9;}
        case 3u:{delta=normalize(delta)*1.8;gap=length(delta);}
        case 4u:{gap=-.008;}
        case 5u:{cross_normal=vec3f(0.);}
        case 6u:{span=.31;}
        case 7u:{delta=normalize(delta)*1.07;gap=length(delta);}
        case 8u:{cross_normal=vec3f(0.,0.,.0001);bed=.25;}
        case 9u:{delta=vec3f(0.);gap=0.;}
        case 10u:{delta=vec3f(.08,.025,.004);gap=length(delta);}
        case 11u:{cross_normal=normalize(vec3f(.25,0.,1.))*.0001;}
        default:{}
    }
    let tip=shore_visible_contact(delta,cross_normal,span,gap,bed,dx,dy);
    results[g.x]=vec4f(tip,length(delta));
}
"""
labels = [
    "uncharted_horizontal_deck", "uncharted_vertical_wall_1mm", "disconnected_depth_quad",
    "distant_receiver_1p8m", "receiver_in_front_8mm", "missing_normal",
    "partial_depth_discontinuity", "partial_distance_1p07m", "charted_shallow_flat_bed",
    "uncharted_vertical_wall_zero_gap", "uncharted_wall_beyond_film_width",
    "uncharted_sloping_bank"
]
eligibility = run(eligibility_source, "test_eligibility", len(labels), [])
for i in (0,2,3,4,5):
    assert eligibility[i,1] == 0., labels[i]
for i in (1,8,9,10,11):
    assert abs(eligibility[i,1]-1.) < 1e-6, labels[i]
for i in (6,7):
    assert 0. < eligibility[i,1] < 1., labels[i]
assert eligibility[9,0] == 0. and 0. < eligibility[1,0] < .05
assert eligibility[10,0] > 1.6
report["contact_eligibility"] = {
    "scope": "Direct native invocation of the shipped shore_visible_contact function. A 1 cm screen-space geometric footprint is held constant. This measures the geometric gate before sampling the film material; it does not measure overall final RGB or application-side transparent receiver classification.",
    "scenario": {
        label: {
            "normalized_perpendicular_separation": float(values[0]),
            "geometric_weight": float(values[1]),
            "steepness": float(values[2]),
            "same_ray_gap_length_m": float(values[3]),
        } for label, values in zip(labels, eligibility)
    }
}
report['sha256']={name:hashlib.sha256((base/name).read_bytes()).hexdigest() for name in ('common.wgsl','env.wgsl','shoreward_wave.wgsl')}
report['device']=ad.info
payload = json.dumps(report, indent=2) + "\n"
if args.output is None:
    print(payload, end="")
else:
    args.output.write_text(payload, encoding="utf-8")

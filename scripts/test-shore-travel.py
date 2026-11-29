#!/usr/bin/env python3
"""Probe native shoreline WGSL using the rock replay's production survey.

From the source directory:
  python scripts/test-shore-travel.py --output shore-travel.json

To include the independent CPU camera and avatar checks:
  cargo run --locked -p aurora-render --example shore_lap_probe -- ./lap-proof
  python scripts/test-shore-travel.py --cpu ./lap-proof/cpu-heights.csv

A frozen compressed native rock replay survey is included beside this script.
An optional positional path uses a fresh replay's chart.rgba32f or gzip file.
Pass --baseline path/to/older/crates/aurora-render/src/shaders for the A/B.
Requires numpy, wgpu-py 0.31 and a native WebGPU adapter. No viewer login.
"""
import argparse
import gzip
import hashlib
import json
from pathlib import Path

import numpy as np
import wgpu


def extract(source, declaration):
    start = source.index(declaration)
    return source[start : source.index("\n}", start) + 2] + "\n"


def kernel(shaders):
    wave = (shaders / "shoreward_wave.wgsl").read_text()
    env = (shaders / "env.wgsl").read_text()
    common = (shaders / "common.wgsl").read_text()
    source = wave + """
struct Family {rotations:vec4f,state:vec4f}
struct Waves {macro_wave:Family}
struct Fx {counts:vec4u,wave_frame:Waves,caustic_center:vec4f}
var<private> water_fx:Fx;
fn in_reflection_pass()->bool{return false;}
fn water_fx_on(bit:u32)->bool{return (water_fx.counts.z&bit)!=0u;}
fn water_excluded(pos:vec3f)->bool{return false;}
struct Probe { world:vec4f, control:vec4f, face_move:vec4f }
struct Measurement { head:vec4f, wash:vec4f, material:vec4f, corner:vec4f }
@group(0) @binding(0) var<storage,read> probes:array<Probe>;
@group(0) @binding(1) var water_ground:texture_2d<f32>;
@group(0) @binding(2) var<storage,read_write> out:array<Measurement>;
"""
    for src, declaration in [
        (env, "struct ShoreResidue"),
        (common, "fn shore_art_phase("),
        (env, "fn shore_terrace_cover("),
        (env, "fn shore_rock_retention("),
        (env, "fn shore_surface_sample("),
    ]:
        source += extract(src, declaration)
    corner = "vec4f(0)"
    if "fn shore_corner_sample(" in wave:
        corner = "vec4f(shore_corner_sample(water_ground,area,p,20.)[0].x,coast.corner.w,coast.corner.x,0.)"
    return source + """
@compute @workgroup_size(64) fn measure(@builtin(global_invocation_id) g:vec3u) {
    if(g.x>=arrayLength(&probes)){return;}
    let input=probes[g.x];
    var area=textureLoad(water_ground,vec2i(0,64),0);
    let delta=input.face_move.zw;
    area.x+=delta.x; area.y+=delta.y;
    let p=input.world.xy+delta;
    let state=input.world.zw;
    let h=input.control.w;
    let coast=shoreward_directed_chart(water_ground,area,p,20.,state,input.control.z,input.control.xy);
    let height=coast.surface.x*coast.weight.x;
    let grad=coast.surface.yz*coast.weight.x+coast.surface.x*coast.weight.yz;
    let history=shore_history_height(cos(coast.phase),sin(coast.phase),coast);
    let wash=shore_runup(coast,h,0.34);
    var material:vec4f;
    if(dot(input.face_move.xy,input.face_move.xy)>0.){
        water_fx.counts.z=16384u|1024u;
        water_fx.caustic_center.z=input.control.z;
        water_fx.wave_frame.macro_wave=Family(vec4f(1.,0.,1.,0.),vec4f(state,0.,0.));
        var receiving:f32;
        let surface=shore_surface_sample(vec3f(p,20.+h),vec3f(input.face_move.xy,0.),&receiving);
        material=vec4f(surface.sheen,surface.wetness,surface.foam,receiving);
    }
    out[g.x]=Measurement(vec4f(height,grad,history),vec4f(shore_transport(coast),wash.high_mark,wash.coverage,wash.wetness),
                         material,CORNER);
}
""".replace("CORNER",corner)


def bind_kernel(device, shaders, source=None):
    module = device.create_shader_module(code=kernel(shaders) if source is None else source)
    pipeline = device.create_compute_pipeline(layout="auto", compute={"module":module,"entry_point":"measure"})
    def run(chart, rows):
        samples = np.asarray(rows, dtype=np.float32).reshape(-1,12)
        count = samples.shape[0]
        height, width, _ = chart.shape
        atlas = device.create_texture(size=(width,height,1), format="rgba32float",
                                      usage=wgpu.TextureUsage.COPY_DST | wgpu.TextureUsage.TEXTURE_BINDING)
        device.queue.write_texture({"texture":atlas},chart.tobytes(),{"bytes_per_row":16*width},(width,height,1))
        src = device.create_buffer_with_data(data=samples.tobytes(),usage=wgpu.BufferUsage.STORAGE)
        dst = device.create_buffer(size=count*64, usage=wgpu.BufferUsage.STORAGE | wgpu.BufferUsage.COPY_SRC)
        group = device.create_bind_group(layout=pipeline.get_bind_group_layout(0), entries=[
            {"binding":0, "resource":{"buffer":src}}, {"binding":1,"resource":atlas.create_view()},
            {"binding":2,"resource":{"buffer":dst}},
        ])
        encoder=device.create_command_encoder()
        compute=encoder.begin_compute_pass()
        compute.set_pipeline(pipeline); compute.set_bind_group(0,group); compute.dispatch_workgroups((count+63)//64)
        compute.end(); device.queue.submit([encoder.finish()])
        result=np.frombuffer(device.queue.read_buffer(dst),dtype=np.float32).copy().reshape(count,4,4)
        src.destroy(); dst.destroy(); atlas.destroy()
        return result
    return run


incident = -np.array([.94,.342]) / np.hypot(.94,.342)
center = np.array([128.,180.])
vertices = np.array([[-2.75,-.75],[-2.,-1.65],[.9,-1.45],[1.1,1.],[-1.45,1.62],[-2.55,.65]])
replay_times = np.arange(120)/12


def sample(p,t,amp=1.,heading=incident,elevation=.06,normal=(0.,0.),rebase=(0.,0.)):
    return [*p,t,amp,*heading,1.,elevation,*normal,*rebase]


def faces(run, chart):
    rows=[]
    for i, a in enumerate(vertices):
        b=vertices[(i+1)%len(vertices)]
        point=center+(a+b)/2
        normal=(b-a)[[1,0]]*np.array([1,-1])/np.linalg.norm(b-a)
        rows.extend(sample(point,t,normal=normal) for t in replay_times)
    values=run(chart,rows).reshape(len(vertices),len(replay_times),4,4)
    result={}
    for i,row in enumerate(values):
        height,history=row[:,0,0],row[:,0,3]
        assert np.max(abs(height-history))<2e-7
        result[str(i)]={
            "xy_m":(center+(vertices[i]+vertices[(i+1)%len(vertices)])/2).tolist(),
            "extra_route_m":float(row[0,3,0]), "local_loss":float(row[0,3,1]),
            "normal_support":float(row[0,3,2]), "head_range_m":[float(height.min()),float(height.max())],
            "rising_frames_fraction":float((np.diff(height)>0).mean()),
            "rise_speed_p95_m_per_s":float(np.quantile(np.diff(height)*12,.95)),
            "fall_speed_p95_m_per_s":float(-np.quantile(np.diff(height)*12,.05)),
            "frames_inundated_above_6cm":int((height>=.06).sum()),
            "frames_with_recent_high_mark_above_6cm":int((row[:,1,1]>=.06).sum()),
            "frames_with_exposed_receiver_sheen_gt_0p01":int((row[:,2,0]>.01).sum()),
            "max_sheen":float(row[:,2,0].max())}
    return result, values[:,:,0,0]


def bank(normal):
    # Legacy-size chart without a corner tail. Relative rebasing is supplied
    # to the actual shader; only the x/y header is translated, not the posts.
    chart=np.zeros((193,128,4),np.float32)
    chart[64,0]=[0.,0.,512.,1.]
    y,x=np.mgrid[:128,:128]
    d=(-normal[0]*((x+.5)*4-256)-normal[1]*((y+.5)*4-256))
    posts=chart[65:]
    posts[:,:,0]=20-d/16;posts[:,:,1]=20.
    pixels=np.rint((64.-d).clip(0.,127.99)*128).astype(np.uint32)
    posts[:,:,3]=((pixels<<8) | 255).astype(np.float32)
    return chart


def checks(run):
    base=np.array([256.,256.])
    times=np.arange(0.,50.,.125)
    rows=[]
    direction={}
    gradients=[]
    wraps=[]
    rebases=[]
    for name,n in {"east":[1.,0.],"west":[-1.,0.],"north":[0.,1.],"slant":[.6,.8]}.items():
        n=np.array(n); tangent=np.array([-n[1],n[0]])
        chart=bank(n)
        motion=[]
        for sign in [-1.,1.]:
            heading=(-n+.90*sign*tangent)/np.hypot(1.,.90)
            p=base+3.3*tangent
            rows=[sample(p,-1.-t,heading=heading) for t in times]
            a=run(chart,rows)
            z=a[:,0,0]
            velocity=np.gradient(z,times)
            spatial=a[:,0,1:3]@tangent
            lag=float(-np.dot(spatial,velocity)/np.dot(velocity,velocity))
            inward=float(-np.dot(a[:,0,1:3]@n,velocity)/np.dot(velocity,velocity))
            assert inward>abs(lag),(name,sign,inward,lag)
            motion.append({"inward_s_per_m":inward,"along_s_per_m":lag})
            assert np.max(abs(z-a[:,0,3]))<2e-7
            grad_points=[p+np.array([dx,dy]) for dx,dy in [(0,0),(.015,0),(-.015,0),(0,.015),(0,-.015)]]
            sample_times=[2.,3.5,11.]
            g=run(chart,[sample(pt,-1.-t,heading=heading) for t in sample_times for pt in grad_points]).reshape(-1,5,4,4)
            numerical=(g[:,[1,3],0,0]-g[:,[2,4],0,0])/.03
            gradients.append(float(np.max(abs(numerical-g[:,0,0,1:3]))))
            delta=[(0,0),(256,0),(0,256),(-256,256)]
            r=run(chart,[sample(p,-1.-t,heading=heading,rebase=v) for t in sample_times for v in delta]).reshape(-1,4,4,4)
            rebases.append(float(abs(r[:,1:,0,0]-r[:,:1,0,0]).max()))
            w=run(chart,[sample(p,-1.-t,heading=heading) for t in [0.,4096.,4096.-.001,.001]])
            wraps.append(float(abs(w[0,0,0]-w[1,0,0])))
            assert abs(w[0,0,0]-w[2,0,0])<.001 and abs(w[0,0,0]-w[3,0,0])<.001
            assert np.max(np.abs(a[2:-2,1,0]*velocity[2:-2])*(a[2:-2,1,0]*velocity[2:-2]<0))<.001
        direction[name]=motion
        assert abs(motion[0]['along_s_per_m']-motion[1]['along_s_per_m'])>.002,(name,motion)
    assert max(gradients)<.0007 and max(rebases)<.00003 and max(wraps)<.00001
    empty=bank(np.array([1.,0.]))
    dry=run(empty,[sample(base,t,amp=0.) for t in times[::10]]+[sample([-4.,-4.],3.)])
    assert np.max(abs(dry[:,0]))==0.
    # An aligned set reaches just above the former 0.24-times-amplitude
    # material shortcut. The measured geometric crest must still wet its tip.
    elevation=.24
    peak=run(empty,[sample(base+[0.,12.],-1.-33.625,elevation=elevation)])[0]
    assert peak[0,0]>elevation and peak[1,2]>.5 and peak[1,1]>=peak[0,0]-1e-6
    return {
        "above_old_material_cutoff":{
            "receiver_elevation_m":elevation,"coastal_height_m":float(peak[0,0]),
            "covered_fraction":float(peak[1,2]),"recent_high_mark_m":float(peak[1,1]),
        },
        "directional_arrival_lag_s_per_m":direction,
        "lag_method":"Negative least-squares slope of the normal and tangent height gradients versus time derivative, 50 s at 8 Hz. Incoming heading mirrored across local bank normal. Columns = negative and positive alongshore source direction.",
        "max_spatial_gradient_error_m_per_m":max(gradients),
        "max_height_step_at_exact_4096s_wrap_m":max(wraps),
        "max_height_change_for_256m_rebase_m":max(rebases),
        "outside_chart_and_zero_amplitude_head_m":float(abs(dry[:,0]).max()),
    }



def shelf_checks(run):
    """Track inward transport where the swash blends back into the shelf wave."""
    base=np.array([256.,256.])
    times=np.arange(320)*.25
    distances=np.arange(7.25,22.01,.25)
    opposed={}
    max_error=0.
    for name,normal in {"east":[1.,0.],"west":[-1.,0.],"north":[0.,1.],"slant":[.6,.8]}.items():
        inward=np.array(normal)
        chart=bank(inward)
        lags=[]
        for heading in (incident,-incident):
            points=base-distances[:,None]*inward[None,:]
            rows=[sample(p,-1.-t,heading=heading) for p in points for t in times]
            a=run(chart,rows).reshape(len(points),len(times),4,4)
            velocity=np.gradient(a[:,:,0,0],times,axis=1)
            slope=a[:,:,0,1:3]@inward
            lag=-np.sum(velocity*slope,axis=1)/np.sum(velocity*velocity,axis=1)
            assert (lag>0).all(),(name,heading,distances[lag<=0])
            lags.append([float(lag.min()),float(lag.max())])
            positions=[base-d*inward for d in [7.,7.5,10.,13.,16.,18.,21.75,22.]]
            offsets=np.array([[0.,0.],[.02,0.],[-.02,0.],[0.,.02],[0.,-.02]])
            rows=[sample(p+v,-1.-t,heading=heading) for p in positions for t in [1.,3.,6.] for v in offsets]
            a=run(chart,rows).reshape(-1,len(offsets),4,4)
            numeric=(a[:,[1,3],0,0]-a[:,[2,4],0,0])/.04
            max_error=max(max_error,float(abs(numeric-a[:,0,0,1:3]).max()))
        opposed[name]=lags
    assert max_error<.0007,max_error
    return {
        "scope":"7.25 to 22 m offshore in quarter-metre increments, 80 s at 4 Hz, four banks and two opposed headings; positive travel time per metre signifies shoreward motion. Run-up at 0 m is measured separately by the directional arrival controls.",
        "profiles":len(distances)*len(opposed)*2,
        "minimum_maximum_inward_lag_s_per_m":opposed,
        "max_analytic_vs_finite_difference_slope":max_error,
    }


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("chart",type=Path,nargs="?",default=Path(__file__).with_name("shore-travel-corner.rgba32f.gz"))
    parser.add_argument("--cpu",type=Path,help="CSV from cargo run -p aurora-render --example shore_lap_probe -- <output_dir>")
    parser.add_argument("--baseline",type=Path,help="optional earlier shader directory")
    parser.add_argument("--output",type=Path,help="optional JSON output; otherwise stdout")
    args=parser.parse_args()
    shaders=Path(__file__).resolve().parents[1]/"crates/aurora-render/src/shaders"
    adapter=wgpu.gpu.request_adapter_sync();device=adapter.request_device_sync()
    run=bind_kernel(device,shaders)
    data=args.chart.read_bytes()
    if args.chart.suffix==".gz":
        data=gzip.decompress(data)
    chart=np.frombuffer(data,dtype="<f4").reshape(-1,128,4)
    face_report, gpu_heights=faces(run,chart)
    report={
        "scope":"Native WGSL coastal component, derivative, high-water reconstruction, and opaque material receiver at six face midpoints on the actual corner replay survey. Whole-mesh FFT contribution and final RGB are measured separately by the replay. Face 0 is exposed, face 2 is behind the rock.",
        "replay":"120 frames at 12 Hz; positive fixture clock, amplitude 1, EEP heading -normalize(.94,.342); fixed 6 cm above nominal water on each steep face; foam OFF.",
        "shader_sha256":hashlib.sha256((shaders/"shoreward_wave.wgsl").read_bytes()).hexdigest(),
        "atlas_sha256":hashlib.sha256(data).hexdigest(),
        "adapter":dict(adapter.info),"faces":face_report,"controls":checks(run),"wet_shelf":shelf_checks(run),
    }
    if args.baseline:
        old=bind_kernel(device,args.baseline)
        has_corner="fn shore_corner_sample(" in (args.baseline/"shoreward_wave.wgsl").read_text()
        report["baseline_faces"],_=faces(old,chart if has_corner else chart[:193])
    if args.cpu:
        cpu=np.loadtxt(args.cpu,delimiter=",",skiprows=1).reshape(6,120,5)
        assert np.array_equal(cpu[:,:,0],np.broadcast_to(np.arange(6)[:,None],(6,120)))
        assert np.array_equal(cpu[:,:,1],np.broadcast_to(np.arange(120),(6,120)))
        delta=abs(cpu[:,:,2:5]-gpu_heights[:,:,None])
        report["cpu_gpu_contact"]={
            "scope":"Production WaterGround::visual_surface_level and visual_surface_level_from_eye on the same 1:16 beach, contour cuts, regional plane, macro 1 and micro 0.65. The sloping bed leaves a small residual offshore FFT contribution, which the GPU coastal-only scalar omits. The separate level inner-bed control suppresses that contribution while preserving the same survey, connected outline, shoreline sample and shared phase.",
            "max_isolated_front_difference_m":float(delta[:,:,2].max()),
            "samples_per_query":int(gpu_heights.size),
            "max_camera_difference_m":float(delta[:,:,0].max()),
            "max_avatar_contact_difference_m":float(delta[:,:,1].max()),
        }
        assert delta[:,:,:2].max()<.0005 and delta[:,:,2].max()<.00001,report["cpu_gpu_contact"]
    exposed,lee=report["faces"]["0"],report["faces"]["2"]
    assert exposed["frames_with_recent_high_mark_above_6cm"]>lee["frames_with_recent_high_mark_above_6cm"]
    assert exposed["frames_with_exposed_receiver_sheen_gt_0p01"]>lee["frames_with_exposed_receiver_sheen_gt_0p01"]
    out=json.dumps(report,indent=2)+"\n"
    if args.output:args.output.write_text(out)
    else:print(out,end="")


if __name__=="__main__":
    main()

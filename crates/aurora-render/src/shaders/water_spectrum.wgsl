// Shared by the visible surface and the refracted-light projection.
// Metre/second units; micro-wave vectors are independently detuned in radians/metre.
struct WaveFamily { rotations:vec4<f32>, state:vec4<f32> };
struct WaveFrame { macro_wave:WaveFamily, micro_wave:WaveFamily };
fn water_family_at(time:f32)->WaveFamily {
    return WaveFamily(vec4<f32>(1.0,0.0,1.0,0.0),vec4<f32>(time,1.0,0.0,0.0));
}
fn water_rotate(v:vec2<f32>,r:vec2<f32>)->vec2<f32> {
    return vec2<f32>(r.x*v.x-r.y*v.y,r.y*v.x+r.x*v.y);
}
struct WaterSwellRaw { offset:vec3<f32>, gradient:vec2<f32>, jacobian:vec3<f32> };
struct WaterSwell { offset: vec3<f32>, gradient: vec2<f32>, compression: f32 };
fn water_swell_raw(p:vec2<f32>,time:f32,quality:u32,rotation:vec2<f32>,strength:f32)->WaterSwellRaw {
    let directions = array<vec2<f32>,4>(vec2<f32>(0.88,0.475),vec2<f32>(0.62,0.785),vec2<f32>(-0.22,0.975),vec2<f32>(0.97,-0.243));
    let frequencies = array<f32,4>(0.19,0.32,0.48,0.71);
    let amplitudes = array<f32,4>(0.24,0.115,0.055,0.025);
    var offset=vec3<f32>(0.0);var gradient=vec2<f32>(0.0);
    var jacobian=vec3<f32>(1.0,0.0,1.0);
    for(var i=0u;i<min(quality+2u,4u);i++) {
        let d=water_rotate(directions[i],rotation);let k=frequencies[i];let a=amplitudes[i]*strength;
        let phase=dot(p,d)*k-time*sqrt(9.81*k)+f32(i)*1.73;
        let s=sin(phase);let c=cos(phase);
        offset+=vec3<f32>(d*c*a*0.85,s*a);
        gradient+=d*c*a*k;
        jacobian-=a*k*0.85*s*vec3<f32>(d.x*d.x,d.x*d.y,d.y*d.y);
    }
    return WaterSwellRaw(offset,gradient,jacobian);
}
fn water_swell_controlled(p:vec2<f32>,quality:u32,family:WaveFamily)->WaterSwell {
    // Strength is uniform for the whole frame, including transition endpoints.
    if(family.state.y==0.0){return WaterSwell(vec3<f32>(0.0),vec2<f32>(0.0),0.0);}
    let blend=clamp(family.state.z,0.0,1.0);
    var rotation=family.rotations.xy;
    if(blend==1.0){rotation=family.rotations.zw;}
    var raw=water_swell_raw(p,family.state.x,quality,rotation,family.state.y);
    if(blend>0.0 && blend<1.0 && any(family.rotations.xy!=family.rotations.zw)) {
        let next=water_swell_raw(p,family.state.x,quality,family.rotations.zw,family.state.y);
        raw.offset=mix(raw.offset,next.offset,blend);
        raw.gradient=mix(raw.gradient,next.gradient,blend);
        raw.jacobian=mix(raw.jacobian,next.jacobian,blend);
    }
    let j=raw.jacobian;
    let determinant=max(j.x*j.z-j.y*j.y,0.25);
    return WaterSwell(raw.offset,vec2<f32>(j.z*raw.gradient.x-j.y*raw.gradient.y,j.x*raw.gradient.y-j.y*raw.gradient.x)/determinant,1.0-determinant);
}
// World-XY macro height, matching the CPU's bounded inverse query. Fine
// feedback ripples intentionally do not feed their own particle/contact source.
fn water_swell_height_controlled(xy:vec2<f32>,level:f32,shore:f32,quality:u32,family:WaveFamily)->f32 {
    var source=xy;
    for(var i=0u;i<3u;i++){source=xy-water_swell_controlled(source,quality,family).offset.xy*shore;}
    return level+water_swell_controlled(source,quality,family).offset.z*shore;
}
fn water_swell(p:vec2<f32>,time:f32,quality:u32)->WaterSwell {
    return water_swell_controlled(p,quality,water_family_at(time));
}
// Compact, world-anchored wavelets: randomized carriers die off locally instead
// of forming two globally coherent crossing ridge families. Metres/radians.
const WATER_MICRO_WIDTHS=array<f32,3>(3.0,1.65,1.05);
const WATER_MICRO_CARRIERS=array<f32,3>(5.0,9.0,13.0);
const WATER_MICRO_AMPLITUDES=array<f32,3>(0.025,0.014,0.006);
const WATER_MICRO_JITTER=array<f32,2>(0.3,0.4);
const WATER_MICRO_DETUNE=array<f32,2>(0.85,0.30);
const WATER_MICRO_DIRECTION=array<f32,2>(0.30,0.70);
const WATER_MICRO_FILTER_MARGIN=array<f32,1>(4.0);
const WATER_MICRO_FILTER_RANGE=array<f32,2>(0.6,3.14159265);
struct WaterMicroSample { wave: vec3<f32>, curvature: vec3<f32> };
fn water_micro_outer(v:vec2<f32>)->vec3<f32> {
    return vec3<f32>(v.x*v.x,v.x*v.y,v.y*v.y);
}
// Stationary compact envelopes; phase uses integrated family time.
// Hashes are integer-only, including negative cell coordinates (bitcast).
fn water_compact_hash(v:u32)->u32 {
    var h=v;h=(h^(h>>16u))*0x7feb352du;
    h=(h^(h>>15u))*0x846ca68bu;return h^(h>>16u);
}
fn water_compact_random(cell:vec2<i32>,band:u32,lane:u32)->f32 {
    let h=water_compact_hash(bitcast<u32>(cell.x)^water_compact_hash(bitcast<u32>(cell.y))^(band*0x9e3779b9u)^(lane*0x85ebca6bu));
    return f32(h>>8u)*(1.0/16777216.0);
}
// Full analytic h, gradient and Hessian of A W sin(k.d - omega t + phase).
fn water_micro_raw(p:vec2<f32>,time:f32,quality:u32,footprint:f32,rotation:vec2<f32>,strength:f32)->WaterMicroSample {
    var out=WaterMicroSample(vec3<f32>(0.0),vec3<f32>(0.0));
    // Global amplitudes, no local weight normalization. E[sum W^2]=pi/9.
    // World-cell layout is fixed; rotating wind rotates carriers only. Thus no
    // coordinate-frame gradient/Hessian transform is needed or omitted.
    var bands=2u;if(quality>=2u){bands=3u;}
    for(var b=0u;b<bands;b++) {
        let width=WATER_MICRO_WIDTHS[b];let inv_l2=1.0/(width*width);
        // The envelope RMS bandwidth is sqrt(72/7)/L; retain a 4/L margin
        // and fade to zero by pi radians/sample. The old 8/L, 2.5 cutoff
        // extinguished every band on the lowest caustic grid. This is
        // practical filtering, not a strict band-limit theorem.
        let attenuation=1.0-smoothstep(WATER_MICRO_FILTER_RANGE[0],WATER_MICRO_FILTER_RANGE[1],(WATER_MICRO_CARRIERS[b]*(WATER_MICRO_DETUNE[0]+WATER_MICRO_DETUNE[1])+WATER_MICRO_FILTER_MARGIN[0]/width)*footprint);
        if(attenuation<=0.0){continue;}
        let amplitude=WATER_MICRO_AMPLITUDES[b]*attenuation*strength;
        let base=vec2<i32>(floor(p/width));
        for(var y=-1;y<=1;y++) {for(var x=-1;x<=1;x++) {
            let cell=base+vec2<i32>(x,y);
            let jitter=vec2<f32>(water_compact_random(cell,b,1u),water_compact_random(cell,b,2u));
            let center=(vec2<f32>(cell)+vec2<f32>(WATER_MICRO_JITTER[0])+WATER_MICRO_JITTER[1]*jitter)*width;
            let delta=p-center;let q=1.0-dot(delta,delta)*inv_l2;
            if(q<=0.0){continue;}
            let angle=(2.0*water_compact_random(cell,b,3u)-1.0)*WATER_MICRO_DIRECTION[1]+WATER_MICRO_DIRECTION[0];
            let direction=water_rotate(vec2<f32>(cos(angle),sin(angle)),rotation);
            let frequency=WATER_MICRO_CARRIERS[b]*(WATER_MICRO_DETUNE[0]+WATER_MICRO_DETUNE[1]*water_compact_random(cell,b,4u));
            let k=direction*frequency;
            let phase=dot(k,delta)-time*sqrt(9.81*frequency)+6.28318530718*water_compact_random(cell,b,5u);
            let q2=q*q;let q3=q2*q;let w=q2*q2;
            let wg=-8.0*q3*inv_l2*delta;
            let wh=48.0*q2*inv_l2*inv_l2*water_micro_outer(delta)-8.0*q3*inv_l2*vec3<f32>(1.0,0.0,1.0);
            let sn=sin(phase);let cs=cos(phase);
            out.wave+=amplitude*vec3<f32>(wg*sn+w*cs*k,w*sn);
            let cross=vec3<f32>(2.0*wg.x*k.x,wg.x*k.y+wg.y*k.x,2.0*wg.y*k.y);
            out.curvature+=amplitude*(wh*sn+cross*cs-w*sn*water_micro_outer(k));
        }}
    }
    return out;
}
fn water_micro_sample_controlled(p:vec2<f32>,quality:u32,footprint:f32,family:WaveFamily)->WaterMicroSample {
    if(family.state.y==0.0){return WaterMicroSample(vec3<f32>(0.0),vec3<f32>(0.0));}
    let blend=clamp(family.state.z,0.0,1.0);
    var rotation=family.rotations.xy;
    if(blend==1.0){rotation=family.rotations.zw;}
    var out=water_micro_raw(p,family.state.x,quality,footprint,rotation,family.state.y);
    if(blend>0.0 && blend<1.0 && any(family.rotations.xy!=family.rotations.zw)) {
        let next=water_micro_raw(p,family.state.x,quality,footprint,family.rotations.zw,family.state.y);
        out.wave=mix(out.wave,next.wave,blend);
        out.curvature=mix(out.curvature,next.curvature,blend);
    }
    return out;
}
fn water_micro_controlled(p:vec2<f32>,quality:u32,footprint:f32,family:WaveFamily)->vec3<f32> {
    return water_micro_sample_controlled(p,quality,footprint,family).wave;
}
fn water_micro_curvature_controlled(p:vec2<f32>,quality:u32,footprint:f32,family:WaveFamily)->vec3<f32> {
    return water_micro_sample_controlled(p,quality,footprint,family).curvature;
}
fn water_micro_sample(p:vec2<f32>,time:f32,quality:u32,footprint:f32)->WaterMicroSample {
    return water_micro_sample_controlled(p,quality,footprint,water_family_at(time));
}
// xy slope, z height. The same normals bend the rays in the caustics map.
fn water_micro(p:vec2<f32>,time:f32,quality:u32,footprint:f32)->vec3<f32> {
    return water_micro_sample(p,time,quality,footprint).wave;
}
// xx, xy, yy second derivatives of the same surface, for its optical Jacobian.
fn water_micro_curvature(p:vec2<f32>,time:f32,quality:u32,footprint:f32)->vec3<f32> {
    return water_micro_sample(p,time,quality,footprint).curvature;
}

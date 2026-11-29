// Macro-only spectral compression; no aliasing detail-band samples or Gerstner source.
struct Family { rotations:vec4<f32>, state:vec4<f32> };
struct Params { area:vec4<f32>, previous:vec4<f32>, controls:vec4<f32>, family:Family };
@group(0) @binding(0) var<uniform> foam:Params;
@group(0) @binding(1) var<storage,read> ocean:array<vec4<f32>>;
@group(0) @binding(2) var old:texture_2d<f32>;
@group(0) @binding(3) var next:texture_storage_2d<rgba16float,write>;
// Reconstruction assembled from common.wgsl: no drifting duplicate kernel.
fn foam_surface(p:vec2<f32>)->OceanSample{
    let family=foam.family;
    let blend=family.state.z;
    if(blend<=0.0){return ocean_endpoint_sample(p,0u,family.rotations.xy);}
    if(blend>=1.0){return ocean_endpoint_sample(p,0u,family.rotations.zw);}
    let a=ocean_endpoint_sample(p,0u,family.rotations.xy);
    let b=ocean_endpoint_sample(p,0u,family.rotations.zw);
    return OceanSample(mix(a.d,b.d,blend),mix(a.dx,b.dx,blend),mix(a.dy,b.dy,blend));
}
fn surface_strain(surface:OceanSample)->mat2x2<f32>{
    return mat2x2<f32>(surface.dx.xy,surface.dy.xy);
}
fn compression(gradient:mat2x2<f32>)->f32{
    let jacobian=determinant(mat2x2<f32>(vec2<f32>(1.0,0.0),vec2<f32>(0.0,1.0))+gradient);
    return max(1.0-jacobian,0.0);
}
fn previous(p:vec2<i32>)->vec4<f32>{
    if(foam.previous.z>0.5 || any(p<vec2<i32>(0)) || any(p>=vec2<i32>(256))){return vec4<f32>(0.0);}
    return textureLoad(old,p,0);
}
@compute @workgroup_size(8,8)
fn main(@builtin(global_invocation_id) id:vec3<u32>){
    if(any(id.xy>=vec2<u32>(256))){return;}
    let cell=vec2<i32>(id.xy);
    let shift=vec2<i32>(round((foam.area.xy-foam.previous.xy)*0.5));
    let p=cell+shift;let dt=foam.previous.w;
    let center=previous(p);
    var value=center;
    // Exact identity during freeze, including remapping while the camera moves.
    if(dt>0.0){
        let world=foam.area.xy+(vec2<f32>(id.xy)+0.5)*2.0;
        let surface=foam_surface(world);
        let strain=surface_strain(surface);
        let pinch=compression(strain);
        // The principal axes distinguish a long breaking front from a round
        // convergence where two waves meet. The same FFT derivatives provide
        // the direction for spreading old film along an active crest.
        let anisotropy=vec2<f32>(strain[0].x-strain[1].y,strain[0].y+strain[1].x);
        let difference=length(anisotropy);
        let ridge=smoothstep(0.22,0.80,difference/max(pinch,0.0001));
        let gain=sqrt(max(1.0,foam.family.state.y*foam.controls.z));
        // The medium waves add compression even in the ordinary sea state.
        // Reserve whitewater for its upper tail so tilted water stays visible.
        // Compression can also come from short waves crossing a deep trough.
        // The elevation comes from the same cubic taps used for the strain.
        let raised=smoothstep(0.0,0.045,surface.d.z/max(foam.family.state.y,0.001));
        let activity=smoothstep(0.020,0.049,pinch/gain)*ridge*raised;
        value.w=activity;
        let along_x=0.5+0.38*activity*anisotropy.x/max(difference,0.0001);
        let pair_x=previous(p+vec2<i32>(1,0)).rba+previous(p-vec2<i32>(1,0)).rba;
        let pair_y=previous(p+vec2<i32>(0,1)).rba+previous(p-vec2<i32>(0,1)).rba;
        // The shortest 4.5 m wave is barely two history cells wide. Filter
        // breaking *area* before deposit using the already fetched raw crest
        // samples on this world lattice. Preserve resolved, longer swells.
        // Only adjacent frames estimate the footprint of the current front.
        let short_wave=1.0-smoothstep(0.5,1.0,foam.controls.x);
        let contiguous=(1.0-smoothstep(0.07,0.2,dt));
        let emission=mix(activity,0.25*(pair_x.z+pair_y.z),0.42*short_wave*contiguous);
        let observed=min(dt,0.125);
        let neighbors=0.5*mix(pair_y.x,pair_x.x,along_x);
        let dispersed=mix(center.x,neighbors,1.0-exp(-dt*1.4));
        let decayed=dispersed*exp(-dt*0.55);
        value.x=1.0-(1.0-decayed)*exp(-observed*emission*2.2);
        // Strong breakers entrain air. B spreads isotropically below the film
        // and clears more slowly, using the same four history reads as R.
        let pooled=mix(center.z,0.25*(pair_x.y+pair_y.y),1.0-exp(-dt*2.4));
        let submerged=pooled*exp(-dt*0.75);
        let injection=smoothstep(0.25,0.90,emission);
        value.z=1.0-(1.0-submerged)*exp(-observed*injection*1.05);
        // Fresh activity has no spatial diffusion; source-off half-life 0.217 s.
        value.y=1.0-(1.0-center.y*exp(-dt*3.2))*exp(-observed*emission*8.0);
    }
    // Reject NaN/Inf as well as bounding coverage (no upstream-data poisoning).
    value=select(vec4<f32>(0.0),clamp(value,vec4<f32>(0.0),vec4<f32>(1.0)),(value>=vec4<f32>(0.0)) & (value<=vec4<f32>(1.0)));
    textureStore(next,cell,value);
}

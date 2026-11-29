// Water-owned reusable geometry mapping; main and prepass call one path.
// local is measured from the immutable template's zero, not the clipped rect.
fn reusable_outer_source(local: vec2<f32>, bounds: vec4<f32>, step: f32) -> vec2<f32> {
    return clamp(floor(bounds.xy / step) * step + local, bounds.xy, bounds.zw);
}
// Bounds are the TRUE owning tile, not an artificial near subdivision.
// Artificial endpoints collapse too; true ownership endpoints remain exact.
fn reusable_near_source(p: vec2<f32>, uv: vec2<f32>, edges: u32, owner: vec4<f32>, step: f32) -> vec2<f32> {
    var q = p;
    if (((edges & 1u) != 0u && uv.x == 0.0) || ((edges & 2u) != 0u && uv.x == 1.0)) {
        if (p.y != owner.y && p.y != owner.w) {
            q.y = clamp(floor(p.y / step) * step, owner.y, owner.w);
        }
    }
    if (((edges & 4u) != 0u && uv.y == 0.0) || ((edges & 8u) != 0u && uv.y == 1.0)) {
        if (p.x != owner.x && p.x != owner.z) {
            q.x = clamp(floor(p.x / step) * step, owner.x, owner.z);
        }
    }
    return q;
}

// Geometry-owned edge flags only; no depth eligibility is invented here.
// Shared main/prepass vertex correction avoids duplicate near-seam GPU meshes.
fn ocean_seam_source(p:vec2<f32>, uv:vec2<f32>, edges:u32)->vec2<f32>{
    var q=p;
    if((((edges&1u)!=0u && uv.x==0.0) || ((edges&2u)!=0u && uv.x==1.0)) && uv.y>0.0 && uv.y<1.0){q.y=round(p.y*1024.0)/1024.0;}
    if((((edges&4u)!=0u && uv.y==0.0) || ((edges&8u)!=0u && uv.y==1.0)) && uv.x>0.0 && uv.x<1.0){q.x=round(p.x*1024.0)/1024.0;}
    return q;
}
// Main and matched prepass share this distant geometry path. The frame token
// requires complete conforming topology and depth support publication.
fn ocean_long_texel(cell:vec2<i32>)->vec3<f32>{
    let c=(cell%128+vec2<i32>(128))%128;let i=u32(c.y*128+c.x);
    return vec3<f32>(ocean_field[i+16384u].z,ocean_field[i+32768u].z,ocean_field[i].z);
}
fn ocean_long_endpoint_sample(p:vec2<f32>,r:vec2<f32>)->OceanSample{
    let scale=128.0/(256.0*water_fx.caustic_center.z);
    let uv=ocean_rotate(p,vec2<f32>(r.x,-r.y))*scale;
    let cell=vec2<i32>(floor(uv));let f=fract(uv);
    let wx=ocean_weights(f.x);let wy=ocean_weights(f.y);
    let gx=ocean_weight_derivatives(f.x);let gy=ocean_weight_derivatives(f.y);
    var d=vec3<f32>(0.0);var dx=d;var dy=d;
    for(var y=0u;y<4u;y++){for(var x=0u;x<4u;x++){
        let v=ocean_long_texel(cell+vec2<i32>(i32(x)-1,i32(y)-1));
        d+=v*wx[x]*wy[y];dx+=v*gx[x]*wy[y]*scale;dy+=v*wx[x]*gy[y]*scale;
    }}
    let world_x=dx*r.x-dy*r.y;let world_y=dx*r.y+dy*r.x;
    return OceanSample(vec3<f32>(ocean_rotate(d.xy,r),d.z),vec3<f32>(ocean_rotate(world_x.xy,r),world_x.z),vec3<f32>(ocean_rotate(world_y.xy,r),world_y.z));
}
fn ocean_long_sample(p:vec2<f32>)->OceanSample{
    let family=water_fx.wave_frame.macro_wave;
    var s=OceanSample(vec3<f32>(0.0),vec3<f32>(0.0),vec3<f32>(0.0));
    if(!water_fx_on(1u) || family.state.y<=0.0){return s;}
    let blend=family.state.z;
    if(blend<1.0){let a=ocean_long_endpoint_sample(p,family.rotations.xy);s=OceanSample(a.d*(1.0-blend),a.dx*(1.0-blend),a.dy*(1.0-blend));}
    if(blend>0.0){let b=ocean_long_endpoint_sample(p,family.rotations.zw);s=OceanSample(s.d+b.d*blend,s.dx+b.dx*blend,s.dy+b.dy*blend);}
    return s;
}
fn ocean_far_eligibility(p:vec2<f32>,level:f32)->vec3<f32>{
    if(ocean_support_load(1u).y!=640.0){return vec3<f32>(0.0);}
    let pos=p/8.0-0.5;let f=fract(pos);
    let cell=vec2<i32>(floor(pos)-ocean_support_load(147458u)/8.0);
    let wx=ocean_weights(f.x);let wy=ocean_weights(f.y);
    let gx=ocean_weight_derivatives(f.x);let gy=ocean_weight_derivatives(f.y);
    var q=vec3<f32>(0.0);
    for(var y=0u;y<4u;y++){for(var x=0u;x<4u;x++){
        let c=cell+vec2<i32>(i32(x)-1,i32(y)-1);
        if(all(c>=vec2<i32>(0)) && all(c<vec2<i32>(192))){
            let v=ocean_support_load(147460u+u32(c.y*192+c.x));
            let a=select(0.0,v.y,v.x==level);
            q+=a*vec3<f32>(wx[x]*wy[y],gx[x]*wy[y]/8.0,wx[x]*gy[y]/8.0);
        }
    }}
    return q;
}
fn ocean_distant_envelope(p:vec2<f32>,a:f32,b:f32)->vec3<f32>{
    let delta=p-frame.camera_pos.xy;let radius=length(delta);
    let t=clamp((radius-a)/(b-a),0.0,1.0);
    return vec3<f32>(1.0-t*t*(3.0-2.0*t),-6.0*t*(1.0-t)/(b-a)*delta/max(radius,0.001));
}
fn ocean_sample_scale(s:OceanSample,q:vec3<f32>)->OceanSample{
    return OceanSample(s.d*q.x,s.dx*q.x+s.d*q.y,s.dy*q.x+s.d*q.z);
}
// The far mesh uses the low-frequency subset of the same incident FFT.
fn ocean_incident_long_sample(p:vec2<f32>,level:f32)->OceanSample{
    let raw=ocean_long_sample(p);
    if(!water_fx_on(16384u)){return raw;}
    let g=ocean_shoreward_wave(p,level).transmission;
    return ocean_sample_scale(raw,g);
}
fn ocean_far_authorized(p:vec2<f32>,level:f32,s:OceanSample)->OceanSample{
    let q=ocean_far_eligibility(p,level);
    let h=q.x*(1.0+2.0*q.x);let hg=q.yz*(1.0+4.0*q.x);
    let d=vec3<f32>(s.d.xy*q.x,s.d.z*h);
    return OceanSample(d,vec3<f32>(s.dx.xy*q.x+s.d.xy*q.y,s.dx.z*h+s.d.z*hg.x),vec3<f32>(s.dy.xy*q.x+s.d.xy*q.z,s.dy.z*h+s.d.z*hg.y));
}
// Z-only product-rule delta shared by geometry and optical tangents.
// Exact bypass preserves baseline/near arithmetic and never touches chop.
fn ocean_gain_delta(p:vec2<f32>,level:f32)->OceanSample{
    let zero=OceanSample(vec3<f32>(0.0),vec3<f32>(0.0),vec3<f32>(0.0));
    let gain=water_fx.ocean_compare.y;
    if(water_fx.ocean_compare.x!=4.0 || !(gain>1.0 && gain<=1.5) || distance(p,frame.camera_pos.xy)<=128.0 || ocean_support_load(1u).y!=640.0){return zero;}
    let old=ocean_distant_envelope(p,128.0,256.0);
    let transfer=ocean_distant_envelope(p,448.0,640.0)-old;
    if(all(transfer==vec3<f32>(0.0))){return zero;}
    let q=ocean_far_eligibility(p,level);
    if(q.x<=0.0){return zero;}
    let h=q.x*(1.0+2.0*q.x);
    let hg=(1.0+4.0*q.x)*q.yz;
    let gm=(gain-1.0)*(1.0-old.x);
    let gg=-(gain-1.0)*old.yz;
    let weight=transfer.x*gm*h;
    let gradient=gm*h*transfer.yz+transfer.x*h*gg+transfer.x*gm*hg;
    let s=ocean_incident_long_sample(p,level);
    return OceanSample(vec3<f32>(0.0,0.0,weight*s.d.z),vec3<f32>(0.0,0.0,weight*s.dx.z+s.d.z*gradient.x),vec3<f32>(0.0,0.0,weight*s.dy.z+s.d.z*gradient.y));
}
fn ocean_distant_geometry(p:vec2<f32>,level:f32,fine:OceanSample)->OceanSample{
    // Fine is the CURRENT supported/shallow full displacement and derivatives.
    // Near identity is an early return, not an algebraically equivalent remix.
    if(distance(p,frame.camera_pos.xy)<=128.0){return fine;}
    let old=ocean_distant_envelope(p,128.0,256.0);
    let a=ocean_sample_scale(fine,old);
    if(ocean_support_load(1u).y!=640.0){return a;}
    let far=ocean_distant_envelope(p,448.0,640.0);
    let transfer=far-old;
    if(all(transfer==vec3<f32>(0.0))){return a;}
    let b=ocean_sample_scale(ocean_far_authorized(p,level,ocean_incident_long_sample(p,level)),transfer);
    var result=OceanSample(a.d+b.d,a.dx+b.dx,a.dy+b.dy);
    if(water_fx.ocean_compare.x==4.0 && water_fx.ocean_compare.y>1.0){
        let delta=ocean_gain_delta(p,level);
        result.d.z+=delta.d.z;result.dx.z+=delta.dx.z;result.dy.z+=delta.dy.z;
    }
    return result;
}
// Add only newly authorized extra-long vertical calibration to the EXISTING
// optical full broad+micro surface. Do not add a second full broad normal.
fn ocean_distant_optical_extra(p:vec2<f32>,level:f32)->OceanSample{
    var zero=OceanSample(vec3<f32>(0.0),vec3<f32>(0.0),vec3<f32>(0.0));
    if(distance(p,frame.camera_pos.xy)<=128.0 || ocean_support_load(1u).y!=640.0){return zero;}
    let weight=ocean_distant_envelope(p,448.0,640.0)-ocean_distant_envelope(p,128.0,256.0);
    if(all(weight==vec3<f32>(0.0))){return zero;}
    let q=ocean_far_eligibility(p,level);let s=ocean_incident_long_sample(p,level);
    let extra=OceanSample(vec3<f32>(0.0,0.0,s.d.z*2.0*q.x*q.x),vec3<f32>(0.0,0.0,s.dx.z*2.0*q.x*q.x+s.d.z*4.0*q.x*q.y),vec3<f32>(0.0,0.0,s.dy.z*2.0*q.x*q.x+s.d.z*4.0*q.x*q.z));
    var result=ocean_sample_scale(extra,weight);
    if(water_fx.ocean_compare.x==4.0 && water_fx.ocean_compare.y>1.0){
        let delta=ocean_gain_delta(p,level);
        result.d.z+=delta.d.z;result.dx.z+=delta.dx.z;result.dy.z+=delta.dy.z;
    }
    return result;
}

fn ocean_visible_fine(p:vec2<f32>,level:f32)->OceanSample{
    let a=ocean_height_sample(p,level,0u);let shore=ocean_shore_sample(p,level);
    let lift=ocean_shoal_lift(p,level,shore);
    return OceanSample(a.d*shore.x+vec3<f32>(0.,0.,lift.x),
        a.dx*shore.x+a.d*shore.y+vec3<f32>(0.,0.,lift.y),a.dy*shore.x+a.d*shore.z+vec3<f32>(0.,0.,lift.z));
}
fn ocean_visible_displacement(p:vec2<f32>,level:f32)->vec3<f32>{
    if(distance(p,frame.camera_pos.xy)<=128.0 || ocean_support_load(1u).y!=640.0){return ocean_render_displacement(p,level);}
    return ocean_distant_geometry(p,level,ocean_visible_fine(p,level)).d;
}
// Offline two-band diagnostic, not a complete horizon spectrum/variance model.
// The pack's PHYSICAL lower support is 24m at every swell length, not 40m.
// Add only omitted baseline long slopes; never extend certified height gain.
fn ocean_horizon_delta(p:vec2<f32>,level:f32,footprint:f32)->OceanSample{
    let zero=OceanSample(vec3<f32>(0.0),vec3<f32>(0.0),vec3<f32>(0.0));
    let length_scale=water_fx.caustic_center.z;
    if(water_fx.ocean_compare.x!=6.0 || !water_fx_on(2048u) || !water_fx_on(1u)
        || ocean_support_load(1u).y!=640.0 || !(footprint>=0.0 && footprint<=12.0)
        || !(length_scale>=0.5 && length_scale<=2.0) || distance(p,frame.camera_pos.xy)<=128.0){return zero;}
    let missing=max((1.0-smoothstep(6.0,12.0,footprint))-ocean_optical_weight(0u,footprint),0.0);
    if(missing<=0.0){return zero;}
    let old=ocean_distant_envelope(p,128.0,256.0);
    let ramp=vec3<f32>(1.0-old.x,-old.yz);
    let shore=ocean_shore_sample(p,level);
    let weight=vec3<f32>(ramp.x*shore.x,ramp.yz*shore.x+shore.yz*ramp.x)*missing;
    return ocean_sample_scale(ocean_incident_long_sample(p,level),weight);
}
// Combine optical slopes before normalization so near, coarse and distant
// meshes bend the same ray. Wind tangents include local wetness already.
fn ocean_wind_surface_normal(p:vec2<f32>,level:f32,footprint:f32,shore:vec3<f32>,
                             wind:mat2x3<f32>,delta:OceanSample,lift:vec3<f32>)->vec3<f32>{
    let w=ocean_optical_weight(0u,footprint);
    var dx=vec3<f32>(1.0,0.0,0.0);
    var dy=vec3<f32>(0.0,1.0,0.0);
    if(w>0.0){
        let broad=ocean_optical_height_sample(p,level,0u);
        dx+=broad.dx*(shore.x*w)+broad.d*(shore.y*w);
        dy+=broad.dy*(shore.x*w)+broad.d*(shore.z*w);
    }
    dx+=wind[0];dy+=wind[1];
    dx.z+=lift.y*w;dy.z+=lift.z*w;
    let extra=ocean_distant_optical_extra(p,level);
    dx+=extra.dx;dy+=extra.dy;
    if(water_fx.ocean_compare.x==6.0){
        let continuation=ocean_horizon_delta(p,level,footprint);
        dx+=continuation.dx;dy+=continuation.dy;
    }
    return normalize(cross(dx+delta.dx,dy+delta.dy));
}
// The single-footprint reference is retained for the historical offline
// geometry and horizon comparisons. The live fragment supplies both axes.
fn ocean_visible_optical_normal(p:vec2<f32>,level:f32,footprint:f32)->vec3<f32>{
    if(distance(p,frame.camera_pos.xy)<=128.0 || ocean_support_load(1u).y!=640.0){return ocean_optical_normal(p,level,footprint);}
    let shore=ocean_shore_sample(p,level);
    var wind:mat2x3<f32>;
    for(var band=1u;band<3u;band++){
        let weight=ocean_optical_weight(band,footprint);
        if(weight>0.0){
            let sample=ocean_optical_height_sample(p,level,band);
            let strength=weight*ocean_ripple_wetness(p,level);
            wind[0]+=sample.dx*strength;wind[1]+=sample.dy*strength;
        }
    }
    return ocean_wind_surface_normal(p,level,footprint,shore,wind,OceanSample(),ocean_shoal_lift(p,level,shore));
}

// Endpoint-local raw means; all endpoints share the same world tap positions.
@group(0) @binding(30) var ocean_spectral:texture_2d_array<f32>;
@group(0) @binding(31) var ocean_spectral_sampler:sampler;
// Some native half-texture samplers round filtered LOD0 results back to half.
// Keep fine interpolation in f32; blend continuously into hardware mip1.
fn ocean_spectral_lookup(uv:vec2<f32>,layer:i32,lod:f32)->vec4<f32>{
 if(lod>=1.0){
  // Native fractional sampling can jump at an integer mip even at fixed UV.
  // Both sides use the same spatially filtered endpoint; blend levels in f32.
  let lower=floor(lod);let f=lod-lower;
  let low=textureSampleLevel(ocean_spectral,ocean_spectral_sampler,uv,layer,lower);
  if(f==0.0){return low;}
  let high=textureSampleLevel(ocean_spectral,ocean_spectral_sampler,uv,layer,min(lower+1.0,7.0));
  return mix(low,high,f);
 }
 // Wrap before integer conversion so large periodic coordinates stay bounded.
 let pos=fract(uv)*128.0-vec2<f32>(0.5);let cell=vec2<i32>(floor(pos));let f=fract(pos);
 let a=(cell+vec2<i32>(128))%128;let b=(a+vec2<i32>(1))%128;
 let low0=mix(textureLoad(ocean_spectral,a,layer,0),textureLoad(ocean_spectral,vec2<i32>(b.x,a.y),layer,0),f.x);
 let low1=mix(textureLoad(ocean_spectral,vec2<i32>(a.x,b.y),layer,0),textureLoad(ocean_spectral,b,layer,0),f.x);
 let low=mix(low0,low1,f.y);
 if(lod<=0.0){return low;}
 let high=textureSampleLevel(ocean_spectral,ocean_spectral_sampler,uv,layer,1.0);
 return mix(low,high,lod);
}
struct OceanSpectralTap { field:OceanSample, unresolved:f32 }
fn ocean_spectral_endpoint(p:vec2<f32>,r:vec2<f32>,lod:f32)->OceanSpectralTap{
 let period=256.0*water_fx.caustic_center.z;
 // Base texel i represents native lattice i, not i+.5.
 let uv=ocean_rotate(p,vec2<f32>(r.x,-r.y))/period+vec2<f32>(0.5/128.0);
 let d=ocean_spectral_lookup(uv,0,lod);
 let dx=ocean_spectral_lookup(uv,1,lod).xyz;
 let dy=ocean_spectral_lookup(uv,2,lod).xyz;
 let wx=dx*r.x-dy*r.y;let wy=dx*r.y+dy*r.x;
 let field=OceanSample(vec3<f32>(ocean_rotate(d.xy,r),d.z),vec3<f32>(ocean_rotate(wx.xy,r),wx.z),vec3<f32>(ocean_rotate(wy.xy,r),wy.z));
 // Rotating the field preserves the trace of its slope covariance.
 return OceanSpectralTap(field,max(d.w - (dx.z*dx.z + dy.z*dy.z),0.0));
}
fn ocean_spectral_band(p:vec2<f32>,lod:f32)->OceanSpectralTap{
 let f=water_fx.wave_frame.macro_wave;let b=f.state.z;
 let zero=OceanSample(vec3<f32>(0.0),vec3<f32>(0.0),vec3<f32>(0.0));
 if(!water_fx_on(1u) || f.state.y<=0.0){return OceanSpectralTap(zero,0.0);}
 if(b<=0.0){return ocean_spectral_endpoint(p,f.rotations.xy,lod);}
 if(b>=1.0){return ocean_spectral_endpoint(p,f.rotations.zw,lod);}
 let a=ocean_spectral_endpoint(p,f.rotations.xy,lod);let c=ocean_spectral_endpoint(p,f.rotations.zw,lod);
 let field=OceanSample(mix(a.field.d,c.field.d,b),mix(a.field.dx,c.field.dx,b),mix(a.field.dy,c.field.dy,b));
 // Cross-endpoint subpixel covariance is unknown. Interpolated variances
 // give a conservative bound even when two close wind headings correlate.
 return OceanSpectralTap(field,mix(a.unresolved,c.unresolved,b));
}
// xyz is the visible optical normal, w the footprint-filtered broad elevation
// in metres. The color cue follows the same phase and filter as the swell.
fn ocean_spectral_correction(p:vec2<f32>,level:f32,footprint:f32,jx:vec2<f32>,jy:vec2<f32>,
                             shore:vec3<f32>,lift_height:f32,unresolved:ptr<function,f32>,height:ptr<function,f32>)->OceanSample{
 *unresolved=0.0;
 // Exact inactive/near arithmetic; no texture reads on these paths.
 if(water_fx.ocean_compare.x!=7.0 || water_fx.ocean_compare.y!=1.0 || !water_fx_on(2048u) || !water_fx_on(1u)
 || distance(p,frame.camera_pos.xy)<=128.0 || !(water_fx.caustic_center.z>=0.5 && water_fx.caustic_center.z<=2.0)
 || !all(abs(p)<vec2<f32>(1e10)) || !(footprint>=0.0 && footprint<1e8)
 || !all(abs(jx)<vec2<f32>(1e8)) || !all(abs(jy)<vec2<f32>(1e8))){return OceanSample();}
 let xx=jx.x*jx.x+jy.x*jy.x;let yy=jx.y*jx.y+jy.y*jy.y;let xy=jx.x*jx.y+jy.x*jy.y;
 let disc=sqrt(max((xx-yy)*(xx-yy)+4.0*xy*xy,0.0));
 let major=sqrt(max(0.5*(xx+yy+disc),0.0));let minor=sqrt(max(0.5*(xx+yy-disc),0.0));
 // Use the larger diagonal to avoid cancellation of the dominant vector component.
 // Either eigenvector sign yields the same symmetric quadrature.
 let v=select(vec2<f32>(xy,0.5*(yy-xx+disc)),vec2<f32>(0.5*(xx-yy+disc),xy),xx>=yy);
 var axis=vec2<f32>(1.0,0.0);if(dot(v,v)>0.0){axis=normalize(v);}
 let spacing=2.0*water_fx.caustic_center.z;
 let ratio=clamp(major/max(minor,spacing),1.0,16.0);
 let lower=u32(floor(ratio));let taps=u32(ceil(ratio));
 // Finish splitting in the first eighth of each ratio interval; retain ordinary
 // midpoint accuracy elsewhere instead of stretching the transitional grid.
 let f=smoothstep(0.0,0.125,fract(ratio));
 // Until the cap the minor axis or native spacing controls LOD, not tap parity.
 let lod=clamp(log2(max(max(minor,major/16.0)/spacing,1.0)),0.0,7.0);
 var filtered=OceanSample(vec3<f32>(0.0),vec3<f32>(0.0),vec3<f32>(0.0));
 var slope_second=0.0;
 for(var i=0u;i<taps;i++){
  var off=(f32(i)+0.5)/f32(taps)-0.5;
  var weight=1.0/f32(taps);
  if(lower!=taps && f<1.0){
   // Even -> odd grows an empty centre. Odd -> even splits the centre in two.
   // Both halves move symmetrically from the lower to the upper midpoint grid.
   let middle=lower/2u;
   let j=i-select(0u,1u,i>middle);
   let centre=i==middle || ((lower&1u)!=0u && i==middle+1u);
   let odd=(lower&1u)!=0u;
   let start=select((f32(j)+0.5)/f32(lower)-0.5,0.0,centre);
   let mass=select(1.0,select(0.0,0.5,odd),centre)/f32(lower);
   off=mix(start,off,f);weight=mix(mass,weight,f);
  }
  let q=p+axis*major*off;
  let shore=ocean_shore_sample(q,level);
  let tap=ocean_spectral_band(q,lod);let a=ocean_sample_scale(tap.field,shore);
  slope_second+=(tap.unresolved*shore.x*shore.x + a.dx.z*a.dx.z + a.dy.z*a.dy.z)*weight;
  filtered.d+=a.d*weight;filtered.dx+=a.dx*weight;filtered.dy+=a.dy*weight;
 }
 let base=ocean_sample_scale(ocean_band_sample(p,0u),shore);
 let w=ocean_optical_weight(0u,footprint);let old=ocean_distant_envelope(p,128.0,256.0);
 let ramp=vec3<f32>(1.0-old.x,-old.yz);
 // Trace of the variance inside this pixel, after both the per-tap mip and
 // anisotropic tap integration. Below one texel, interpolation is reconstruction.
 let mean_slope=vec2<f32>(filtered.dx.z,filtered.dy.z);
 *unresolved=max(slope_second-dot(mean_slope,mean_slope),0.0)*ramp.x*ramp.x*smoothstep(spacing*0.5,spacing,major);
 var spectral_weight=ramp;
 var visible_height=filtered.d.z*shore.x;
 if(water_fx_on(16384u)){
  let coastal=ocean_shoreward_wave(p,level);
  let coast=coastal.weight;
  let g=coastal.transmission;
  let incident=(1.0-coast.x)*g.x;
  spectral_weight=vec3<f32>(ramp.x*incident,ramp.yz*incident+ramp.x*((1.0-coast.x)*g.yz-g.x*coast.yz));
  visible_height=mix(visible_height*g.x,coastal.surface.x*shore.x*w,coast.x);
  *unresolved*=incident*incident;
 }
 *height=visible_height+lift_height*w;
 return ocean_sample_scale(OceanSample(filtered.d-base.d*w,filtered.dx-base.dx*w,filtered.dy-base.dy*w),spectral_weight);
}

// FFT height gradients in layers 3 (short) and 4 (fine) use a scale of 16
// to retain their second moments in half floats. The mean is a signed slope.
struct OceanWind {
    tangents: mat2x3<f32>,
    variance: f32,
}

fn ocean_ripple_endpoint(p: vec2<f32>, rotation: vec2<f32>, lod: f32, patch_size: f32, layer: i32) -> vec3<f32> {
    let local = ocean_rotate(p, vec2<f32>(rotation.x, -rotation.y));
    let uv = fract(local / patch_size + vec2<f32>(0.5 / 128.0));
    let lower = floor(lod);
    var moments = textureSampleLevel(ocean_spectral, ocean_spectral_sampler, uv, layer, lower).xyz;
    if (lod > lower) {
        let next = textureSampleLevel(ocean_spectral, ocean_spectral_sampler, uv, layer, lower + 1.0).xyz;
        moments = mix(moments, next, lod - lower);
    }
    let mean = ocean_rotate(moments.xy, rotation);
    return vec3<f32>(mean, max(moments.z - dot(mean, mean), 0.0));
}

fn ocean_ripple_moments(p: vec2<f32>, lod: f32, patch_size: f32, layer: i32) -> vec3<f32> {
    let family = water_fx.wave_frame.micro_wave;
    let blend = family.state.z;
    var tap: vec3<f32>;
    if (blend <= 0.0) {
        tap = ocean_ripple_endpoint(p, family.rotations.xy, lod, patch_size, layer);
    } else if (blend >= 1.0) {
        tap = ocean_ripple_endpoint(p, family.rotations.zw, lod, patch_size, layer);
    } else {
        let a = ocean_ripple_endpoint(p, family.rotations.xy, lod, patch_size, layer);
        let b = ocean_ripple_endpoint(p, family.rotations.zw, lod, patch_size, layer);
        let mean = mix(a.xy, b.xy, blend);
        // Sub-texel covariance between the two rotating charts is unknown.
        // This upper bound is exact for coincident headings. The covariance
        // between the four resolved taps is measured after blending headings.
        let sigma = mix(sqrt(a.z), sqrt(b.z), blend);
        tap = vec3<f32>(mean, sigma * sigma);
    }
    return vec3<f32>(tap.xy, tap.z + dot(tap.xy, tap.xy));
}

fn ocean_wind_moments(p: vec2<f32>, lod: f32) -> vec3<f32> {
    return ocean_ripple_moments(p, lod, 32.0, 3);
}

fn ocean_wind_pixel(p: vec2<f32>, jx: vec2<f32>, jy: vec2<f32>, wet: f32) -> OceanWind {
    var wind: OceanWind;
    if (!water_fx_on(1u) || water_fx.wave_frame.micro_wave.state.y <= 0.0 || wet <= 0.0
        || !all(abs(p) < vec2<f32>(1e10)) || !all(abs(jx) < vec2<f32>(1e8)) || !all(abs(jy) < vec2<f32>(1e8))) {
        return wind;
    }
    let xx = jx.x * jx.x + jy.x * jy.x;
    let yy = jx.y * jx.y + jy.y * jy.y;
    let xy = jx.x * jx.y + jy.x * jy.y;
    let gap = length(vec2<f32>(xx - yy, 2.0 * xy));
    let major = sqrt(0.5 * (xx + yy + gap));
    let minor = abs(jx.x * jy.y - jx.y * jy.x) / max(major, 1e-8);
    // Sub-texel footprints reproduce the cubic FFT and its horizontal chop.
    let transfer = smoothstep(0.125, 0.5, major);
    if (transfer < 1.0) {
        let exact = ocean_band_sample(p, 1u);
        let gain = vec3<f32>(1.0, 1.0, OCEAN_RIPPLE_GAIN) * wet;
        wind.tangents = mat2x3<f32>(exact.dx * gain, exact.dy * gain);
        if (transfer == 0.0) { return wind; }
    }

    // Isotropic mip filtering covers the short pixel axis. Four midpoint
    // samples integrate the remaining length; both their spacing and LOD
    // vary continuously, including through a camera rotation.
    let width = max(minor, major * 0.25);
    let lod = clamp(log2(max(width * 4.0, 1.0)), 0.0, 7.0);
    let span = sqrt(max((major * major - width * width) * (16.0 / 15.0), 0.0));
    var moments: vec3<f32>;
    if (span < 1e-5 || lod >= 7.0) {
        moments = ocean_wind_moments(p, lod);
    } else {
        let v = select(vec2<f32>(xy, 0.5 * (yy - xx + gap)),
                       vec2<f32>(0.5 * (xx - yy + gap), xy), xx >= yy);
        let axis = v * inverseSqrt(max(dot(v, v), 1e-24));
        for (var i = 0u; i < 4u; i++) {
            let offset = ((f32(i) + 0.5) * 0.25 - 0.5) * span;
            moments += 0.25 * ocean_wind_moments(p + axis * offset, lod);
        }
    }
    let gain = wet * OCEAN_RIPPLE_GAIN / 16.0;
    let mean = moments.xy * gain;
    let unresolved = max(moments.z - dot(moments.xy, moments.xy), 0.0) * gain * gain;
    let difference = vec2<f32>(wind.tangents[0].z, wind.tangents[1].z) - mean;
    wind.variance = transfer * (unresolved + (1.0 - transfer) * dot(difference, difference));
    wind.tangents = mat2x3<f32>(
        mix(wind.tangents[0], vec3<f32>(0.0, 0.0, mean.x), transfer),
        mix(wind.tangents[1], vec3<f32>(0.0, 0.0, mean.y), transfer));
    return wind;
}

// The 2 m fine field supplies optical slopes only. Its metric chart is
// independent of mesh LOD and swell length; existing micro controls steer it.
// Unresolved variance follows the same filter as the mean, so receding detail
// broadens reflected light instead of vanishing at a camera-distance cutoff.
fn ocean_fine_pixel(p: vec2<f32>, jx: vec2<f32>, jy: vec2<f32>, wet: f32) -> OceanWind {
    var fine: OceanWind;
    if (!water_fx_on(1u) || water_fx.wave_frame.micro_wave.state.y <= 0.0 || wet <= 0.0
        || !all(abs(p) < vec2<f32>(1e10)) || !all(abs(jx) < vec2<f32>(1e8)) || !all(abs(jy) < vec2<f32>(1e8))) {
        return fine;
    }
    let xx = jx.x * jx.x + jy.x * jy.x;
    let yy = jx.y * jx.y + jy.y * jy.y;
    let xy = jx.x * jx.y + jy.x * jy.y;
    let gap = length(vec2<f32>(xx - yy, 2.0 * xy));
    let major = sqrt(0.5 * (xx + yy + gap));
    let minor = abs(jx.x * jy.y - jx.y * jy.x) / max(major, 1e-8);
    let width = max(minor, major * 0.25);
    let lod = clamp(log2(max(width * 64.0, 1.0)), 0.0, 7.0);
    let span = sqrt(max((major * major - width * width) * (16.0 / 15.0), 0.0));
    var moments: vec3<f32>;
    if (span < 1e-5 || lod >= 7.0) {
        moments = ocean_ripple_moments(p, lod, 2.0, 4);
    } else {
        let v = select(vec2<f32>(xy, 0.5 * (yy - xx + gap)),
                       vec2<f32>(0.5 * (xx - yy + gap), xy), xx >= yy);
        let axis = v * inverseSqrt(max(dot(v, v), 1e-24));
        for (var i = 0u; i < 4u; i++) {
            let offset = ((f32(i) + 0.5) * 0.25 - 0.5) * span;
            moments += 0.25 * ocean_ripple_moments(p + axis * offset, lod, 2.0, 4);
        }
    }
    // The spectrum is calibrated in slope units; it does not inherit the
    // sixfold optical amplification of the metre-scale short-wave field.
    let gain = wet / 16.0;
    let mean = moments.xy * gain;
    // At sub-texel footprints bilinear moment variance is reconstruction
    // uncertainty, not missing wave energy. Admit it over 0.5--2 texels.
    let transfer = smoothstep(0.5 / 64.0, 2.0 / 64.0, major);
    fine.variance = transfer * max(moments.z - dot(moments.xy, moments.xy), 0.0) * gain * gain;
    fine.tangents = mat2x3<f32>(vec3<f32>(0.0, 0.0, mean.x), vec3<f32>(0.0, 0.0, mean.y));
    return fine;
}

fn ocean_spectral_surface(p:vec2<f32>,level:f32,footprint:f32,jx:vec2<f32>,jy:vec2<f32>,
                          wind:mat2x3<f32>,unresolved:ptr<function,f32>)->vec4<f32>{
    let shore=ocean_shore_sample(p,level);
    let lift=ocean_shoal_lift(p,level,shore);
    var height=0.0;
    let delta=ocean_spectral_correction(p,level,footprint,jx,jy,shore,lift.x,unresolved,&height);
    return vec4<f32>(ocean_wind_surface_normal(p,level,footprint,shore,wind,delta,lift),height);
}

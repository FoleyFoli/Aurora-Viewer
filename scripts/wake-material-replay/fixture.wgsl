const OCEAN_REFLECTION_TILT=0.6;
// Fixture-only camera, infinite deep water and controlled illumination.
const PI=3.141592653589793;
const OCEAN_RIPPLE_GAIN=6.0;
struct Family {rotations:vec4<f32>,state:vec4<f32>}
struct Families {macro_wave:Family,micro_wave:Family}
struct Controls {area:vec4<f32>,caustic_center:vec4<f32>, wave_frame:Families,counts:vec4<u32>}
struct Frame {camera_pos:vec4<f32>, right:vec4<f32>, up:vec4<f32>, forward:vec4<f32>,sky_horizon:vec4<f32>, sky_zenith:vec4<f32>,sun_color:vec4<f32>,sun_dir:vec4<f32>,water_fog:vec4<f32>,boat:vec4<f32>,extra:vec4<f32>}
@group(0) @binding(0) var<uniform> frame:Frame;
@group(0) @binding(1) var<uniform> water_fx:Controls;
@group(0) @binding(2) var<storage,read> ocean_field:array<vec4<f32>>;
@group(0) @binding(3) var ocean_spectral:texture_2d_array<f32>;
@group(0) @binding(4) var ocean_spectral_sampler:sampler;
@group(0) @binding(5) var ocean_foam_pattern:texture_2d_array<f32>;
@group(0) @binding(6) var vessel_foam_sampler:sampler;
@group(0) @binding(7) var water_field:texture_2d<f32>;
@group(0) @binding(8) var lin_clamp:sampler;

fn water_fx_on(bit:u32)->bool {return (water_fx.counts.z&bit)!=0u;}
fn water_fx_bed(p:vec2<f32>)->vec2<f32>{return vec2<f32>(0.0,20.0);}
fn ocean_optical_bed(p:vec2<f32>,level:f32)->vec2<f32>{return vec2<f32>(1.0,20.0);}
fn is_classic_sky()->bool{return true;}

SOURCE_FUNCS
fn deep_broad(p:vec2<f32>)->OceanSample{
 let b=ocean_band_sample(p,0u);let gain=vec3<f32>(1.0,1.0,3.0);
 return OceanSample(b.d*gain,b.dx*gain,b.dy*gain);
}
fn ocean_spectral_surface(p:vec2<f32>,level:f32,fp:f32,jx:vec2<f32>,jy:vec2<f32>,wind:mat2x3<f32>,unresolved:ptr<function,f32>)->vec4<f32>{
 let b=deep_broad(p);
 let n=normalize(cross(vec3<f32>(1.0,0.0,0.0)+b.dx+wind[0],vec3<f32>(0.0,1.0,0.0)+b.dy+wind[1]));
 *unresolved=0.0;
 return vec4<f32>(n,b.d.z);
}
fn sky_color(ray:vec3<f32>)->vec3<f32>{
 let tilt=abs(ray.z);
 let base=mix(frame.sky_horizon.rgb,frame.sky_zenith.rgb,smoothstep(0.0,0.58,tilt));
 let sky_ray=normalize(vec3<f32>(ray.xy,tilt));
 let sunset=vec3<f32>(0.99,0.46,0.26)*pow(max(dot(sky_ray,frame.sun_dir.xyz),0.0),25.0)*frame.extra.x;
 // Broad cloud bands provide a common, spatially varying reflection target.
 let cloud=0.5+0.5*sin(sky_ray.x*7.0+5.0*sky_ray.z+0.8*sin(sky_ray.y*14.0));
 return base*mix(0.82,1.08,cloud)+sunset;
}
struct WaterOut {@builtin(position) clip:vec4<f32>,@location(0) world_pos:vec3<f32>,@location(1) ocean_source_xy:vec2<f32>,@location(2) level:f32}
fn project(w:vec3<f32>)->vec4<f32>{
 let p=w-frame.camera_pos.xyz;let z=dot(frame.forward.xyz,p);
 return vec4<f32>(dot(frame.right.xyz,p)/frame.right.w,dot(frame.up.xyz,p)/frame.up.w,z-0.1,z);
}
@vertex fn vs(@location(0) ndc:vec2<f32>)->WaterOut{
 let ray=frame.forward.xyz+frame.right.xyz*(ndc.x*frame.right.w)+frame.up.xyz*(ndc.y*frame.up.w);
 let src=frame.camera_pos.xy+(20.0-frame.camera_pos.z)*ray.xy/min(-0.012,ray.z);
 let broad=deep_broad(src).d;
 var w=vec3<f32>(src,20.0)+broad;
 w.z+=vessel_sample(w.xy,20.0,vec2<f32>(0.0)).z;
 return WaterOut(project(w),w,src,20.0);
}
@fragment fn fs(in:WaterOut)->@location(0) vec4<f32> {
 let rel=in.world_pos-frame.camera_pos.xyz;let view_vec=normalize(rel);let vv=-view_vec;
 let world_dx=dpdx(in.world_pos.xy);let world_dy=dpdy(in.world_pos.xy);
 let footprint=max(length(world_dx),length(world_dy));
 let mesh_dx=dpdx(in.ocean_source_xy);let mesh_dy=dpdy(in.ocean_source_xy);
 let base=vec3<f32>(in.ocean_source_xy,in.level)-frame.camera_pos.xyz;
 let optics=ocean_optical_footprint(base,dot(frame.forward.xyz,base),frame.right.xyz*frame.right.w*(2.0/frame.extra.y),
        -frame.up.xyz*frame.up.w*(2.0/frame.extra.w),mat2x2<f32>(mesh_dx,mesh_dy));
 let ocean_dx=optics[0];let ocean_dy=optics[1];let ocean_wave_footprint=max(length(ocean_dx+ocean_dy),length(ocean_dx-ocean_dy));
 var n=vec3<f32>(0.0,0.0,1.0);
NORMAL_CODE
 let sun_ray=reflect(view_vec,n);let sun_ray_dx=dpdx(sun_ray);let sun_ray_dy=dpdy(sun_ray);
 let slope_dx=dpdx(filtered_ocean.xy);let slope_dy=dpdy(filtered_ocean.xy);
 let resolved_slope_variance=(dot(slope_dx,slope_dx)+dot(slope_dy,slope_dy))/12.0;
 var breaker=vec3<f32>(0.0);
MATERIAL_CODE
 let shadow=1.0;let cloud=1.0;let l=frame.sun_dir.xyz;
 let wave_variance=broad_slope_variance+wind.variance;
 var material_variance=ocean_material_variance(0.12);
ROUGHNESS_CODE
 let surface_variance=material_variance+wave_variance+overlay_variance;
 let environment_variance=material_variance+ocean_reflection_variance(wave_variance,0.0)+ocean_reflection_variance(overlay_variance,0.0);
 let sky_dir=ocean_swell_sky_ray(view_vec,n,filtered_ocean.xyz,0.0);
 let sky_mean=vec3<f32>(sky_dir.xy,abs(sky_dir.z));
 let spread=sqrt(2.0*environment_variance);
 let radiance=0.5*(sky_color(ocean_sky_cone_ray(sky_mean,spread))+sky_color(ocean_sky_cone_ray(sky_mean,-spread)));
 let subpixel=max(wave_variance-resolved_slope_variance,0.0);
 let slope_variance=0.5*(material_variance+overlay_variance+subpixel);
 let response=ocean_sun_response(n,vv,l,sun_ray,sun_ray_dx,sun_ray_dy,0.021,slope_variance);
 let glint=select(6.0*response*frame.sun_color.rgb,vec3<f32>(0.0),frame.extra.z==2.0);
 let reflectance=ocean_filtered_fresnel(dot(n,vv),surface_variance,1.0);
 var body=frame.water_fog.rgb;
 if(breaker.y>0.0){body=mix(body,ocean_plume_light(shadow*cloud),breaker.y);}
 var color=mix(body,radiance,reflectance)+glint;
 let spectral_foam=breaker.x;
 if(spectral_foam>0.0){
  let traditional_foam=0.0;let foam=spectral_foam;var foam_light=vec3<f32>(0.0);
FILM_LIGHT
 }
 if(frame.extra.z==1.0){
  let disturbed=vessel_mass!=0.0 || vessel_height!=0.0 || any(vessel_slope!=vec2<f32>(0.0));
  return vec4<f32>(vec3<f32>(select(0.0,1.0,disturbed)),1.0);
 }
 if(frame.extra.z==3.0){return vec4<f32>(vec3<f32>(vessel_film),1.0);}
 return vec4<f32>(clamp(color,vec3<f32>(0.0),vec3<f32>(1.0)),1.0);
}

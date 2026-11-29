struct Params {view:vec4f, strip:vec4f, chart:vec4f, camera:vec4f,}
@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var ocean_foam_pattern:texture_2d_array<f32>;
@group(0) @binding(2) var vessel_foam_sampler:sampler;
@group(0) @binding(3) var ground:texture_2d<f32>;
/* OCEAN */
/* HASH */
/* ART */
/* LAND */

fn survey(p:vec2f)->ShorewardWave {
    let origin=params.chart.xy;
    return shoreward_directed_chart(ground,vec4f(origin-vec2f(64.0),128.0,1.0),p,0.0,vec2f(params.view.w,params.chart.w),1.0,vec2f(0.0));
}

fn wave_art(p:vec2f,coast:ShorewardWave,slope:f32,cross_m:f32,world_dx:vec2f,world_dy:vec2f,shore_coverage:f32)->vec3f{
    let offshore=normalize(coast.distance_gradient+vec2f(0.000001,0.0));
    let rms=0.0615*coast.strength*coast.weight.x*coast.transmission.x;
    let normal_length=length(coast.distance_gradient);
    let shore_weight=clamp(coast.weight.x/0.82,0.0,1.0);
    var front_band=0.0;var shore_sheet=0.0;var shore_art=vec2f(0.0);
    /* WATER */
    return vec3f(shore_art,shore_sheet);
}
struct Out { @location(0) rgb:vec4f, @location(1) raw:vec4f }
@vertex fn vs(@builtin(vertex_index) id:u32)->@builtin(position) vec4f {
    let p=vec2f(f32((id<<1u)&2u),f32(id&2u))*2.0-1.0;return vec4f(p,0.,1.);
}

@fragment fn fs(@builtin(position) pixel:vec4f)->Out {
    let uv=pixel.xy/params.view.xy;
    let width=0.46;let slope=0.125;
    let dx=vec2f(0.0,params.strip.x/params.view.x);
    let dy=vec2f(params.strip.z/params.view.y,0.0);
    let across=(uv.y-0.12)*params.strip.z;
    let along=params.strip.y+uv.x*params.strip.x;
    let raw_p=vec2f(across,along);
    let rot=vec2f(cos(params.chart.z),sin(params.chart.z));
    let turn=mat2x2f(rot,vec2f(-rot.y,rot.x));
    let strip_p=params.chart.xy+turn*raw_p;
    var out:Out;
    if(params.view.z<0.5){
        let coast=survey(strip_p);
        let lip=shore_stamped_film(strip_p,rot,across,width,params.strip.w,false,turn*dx,turn*dy/* BEAT */);
        let ebb=shore_stamped_film(strip_p,rot,across,width,params.strip.w,true,turn*dx,turn*dy/* BEAT */);
        out.raw=vec4f(lip,ebb,shore_transport(coast),coast.surface.x*coast.weight.x);
        out.rgb=vec4f(mix(vec3f(.025,.069,.080),vec3f(.86,.91,.88),lip),1.0);
        return out;
    }

    if(params.view.z>1.5) {
        // Orthographic camera above a surveyed planar bank. Every metre of
        // coast and all levels of the actual swash receive equal screen area.
        let site=vec2f((uv.y-.4)*4.0,along);
        let coast=survey(site);
        let depth=coast.surface.x*coast.weight.x+slope*site.x;
        let ground_height=-slope*site.x;
        let physical_cross=depth/slope;
        let site_dx=vec2f(0.0,params.strip.x/params.view.x);
        let site_dy=vec2f(4.0/params.view.y,0.0);
        let reached=ground_wash(coast,ground_height,slope,smoothstep(-.22,-.025,ground_height));
        let residue=shore_deposit_coverage(vec3f(site,ground_height),reached,site_dx,site_dy);
        let is_water=depth>=0.0;
        var art=vec3f(0.0);
        if(is_water && coast.weight.x>0.0 && abs(physical_cross)<2.0){
            art=wave_art(site,coast,slope,physical_cross,site_dx,site_dy,smoothstep(.002,.028,depth));
        }
        out.raw=vec4f(art.xy,select(residue,0.0,is_water),f32(is_water));
        out.rgb=vec4f(art.xy,residue,1.0);
        return out;
    }
    let eye=vec3f(-.9,-3.2+params.camera.y,.83);
    let ahead=normalize(vec3f(.39,1.0,-.53));
    let right=normalize(cross(ahead,vec3f(0.0,0.0,1.)));
    let up=cross(right,ahead);
    let ray=normalize(ahead+tan(0.48869219)*((2.0*uv.x-1.0)*params.camera.x*right+(1.0-2.0*uv.y)*up));
    let t_water=-eye.z/min(ray.z,-.00001);
    let water_p0=eye.xy+ray.xy*t_water;
    let initial=survey(water_p0);
    let t_surface=(initial.surface.x*initial.weight.x-eye.z)/min(-.00001,ray.z);
    let p=eye.xy+ray.xy*t_surface;
    let ground_normal=normalize(vec3f(slope,0.0,1.0));
    let t_ground=-(eye.z+eye.x*slope)/min(dot(ray,ground_normal)/ground_normal.z,-.00001);
    let bank_p=eye.xy+ray.xy*t_ground;
    let wdx=dpdx(p);let wdy=dpdy(p);
    let gdx=dpdx(bank_p);let gdy=dpdy(bank_p);
    let is_water=t_surface<=t_ground;
    let p_world=select(bank_p,p,is_water);
    let coast=survey(p_world);
    let height=coast.surface.x*coast.weight.x;
    let cross_m=p_world.x+height/slope;
    let select_w=select(0.0,1.0,is_water);
    let reached=ground_wash(coast,-bank_p.x*slope,slope,smoothstep(-0.22,-0.025,-bank_p.x*slope));
    let residue=shore_deposit_coverage(vec3f(bank_p,-slope*bank_p.x),reached,gdx,gdy);
    let cov=smoothstep(0.002,0.028,max(t_ground-t_surface,0.0));
    var art=vec3f(0.0);
    if(abs(cross_m)<2.0 && is_water && coast.weight.x>0.0){
        art=wave_art(p,coast,slope,cross_m,wdx,wdy,cov);
    }
    // Neutral colored bank and water are fixed stage materials for this experiment.
    let land_color=vec3f(0.32,0.222,0.131)*(1.0-0.27*reached.wetness);
    let open_color=vec3f(.025,.092,.114);
    let depth=max(0.0,height+slope*p.x);
    let surface_base=mix(vec3f(.205,.177,.123),open_color,1.0-exp(-3.8*depth));
    let ripple=sin(p.x*7.0+p.y*3.5-params.view.w)*0.4+sin(p.y*8.0-p.x*1.8-params.view.w*1.25)*0.26;
    let surf=mix(surface_base,vec3f(.49,.59,.64),.035+.84*pow(1.0-clamp(-ray.z+0.012*ripple,0.0,1.0),5.0))*(1.0+.035*ripple/(1.0+.14*t_surface));
    let bank=land_color*(0.95+.04*sin(bank_p.x*3.0+1.5*sin(bank_p.y*1.2)));
    let visible=select(residue,max(art.x,art.y),is_water);
    out.rgb=vec4f(mix(mix(bank,surf,select_w),vec3f(.80,.84,.79),clamp(visible,0.0,1.0)),1.0);
    out.raw=vec4f(art.xy,residue*(1.0-select_w),select_w);
    return out;
}

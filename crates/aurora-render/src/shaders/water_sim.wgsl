// Bounded damped wave equation. Persistent foam is advected on the same grid.
struct Controls {
    area: vec4<f32>, previous: vec4<f32>, clock: vec4<f32>, counts: vec4<u32>,
    caustic_area: vec4<f32>, caustic_center: vec4<f32>,
    // Prefix through WaveFrame::macro_wave of the shared water uniform.
    macro_rotations: vec4<f32>, macro_state: vec4<f32>,
};
struct Event { position: vec4<f32>, motion: vec4<f32>, params: vec4<f32> };
@group(0) @binding(0) var<uniform> fx: Controls;
@group(0) @binding(1) var<storage, read> events: array<Event>;
@group(0) @binding(2) var old: texture_2d<f32>;
@group(0) @binding(3) var next: texture_storage_2d<rgba16float, write>;
@group(0) @binding(4) var ground: texture_2d<f32>;
@group(0) @binding(5) var solids: texture_2d<f32>;
@group(0) @binding(6) var<storage, read> ocean_field: array<vec4<f32>>;

fn previous(p: vec2<i32>, size: i32) -> vec4<f32> {
    if (fx.previous.z == 1.0 || any(p < vec2<i32>(0)) || any(p >= vec2<i32>(size))) { return vec4<f32>(0.0); }
    let state=textureLoad(old,p,0);
    if((u32(fx.previous.z)&4u)!=0u){return vec4f(0.0,0.0,state.zw);}
    return state;
}
const LEVEL_EPSILON: f32 = 0.001;
fn bed_sample(uv: vec2<f32>) -> vec4<f32> {
    // Smooth submerged slopes, but never interpolate across dry/region edges.
    let nearest=textureLoad(ground,vec2<i32>(clamp(floor(uv*64.0),vec2<f32>(0.0),vec2<f32>(63.0))),0).xy;
    let p=clamp(uv*64.0-0.5,vec2<f32>(0.0),vec2<f32>(63.0));
    let i=vec2<i32>(floor(p));let j=min(i+vec2<i32>(1),vec2<i32>(63));let f=fract(p);
    let a=textureLoad(ground,i,0).xy;let b=textureLoad(ground,vec2<i32>(j.x,i.y),0).xy;
    let c=textureLoad(ground,vec2<i32>(i.x,j.y),0).xy;let d=textureLoad(ground,j,0).xy;
    if(any(abs(vec4<f32>(a.y,b.y,c.y,d.y)-vec4<f32>(nearest.y))>vec4<f32>(LEVEL_EPSILON))){
        return vec4<f32>(nearest,0.0,0.0);
    }
    // The wet mask remains conservative at a dry corner. Its terrain slope
    // is still useful in the wet cell for transporting shore foam uphill.
    let gradient=vec2<f32>(mix(b.x-a.x,d.x-c.x,f.y),mix(c.x-a.x,d.x-b.x,f.x))*64.0/fx.area.z;
    if(any(vec4<f32>(a.y-a.x,b.y-b.x,c.y-c.x,d.y-d.x)<=vec4<f32>(0.0))){
        return vec4<f32>(nearest,gradient);
    }
    return vec4<f32>(mix(mix(a.x,b.x,f.x),mix(c.x,d.x,f.x),f.y),nearest.y,gradient);
}
fn bed(uv: vec2<f32>) -> vec2<f32> {return bed_sample(uv).xy;}
override CHARTED_FOAM_TRANSPORT:bool=true;
fn foam_velocity(slope:vec2<f32>,depth:f32,surf:f32,upslope_speed:f32,shore_inland:vec2<f32>,shore_weight:f32)->vec2<f32>{
    let current=vec2<f32>(0.16,0.07);
    let steepness=length(slope);
    let shallow=surf*(1.0-smoothstep(0.30,1.20,depth));
    let ordinary=mix(current,upslope_speed*slope/max(steepness,0.001),shallow*smoothstep(0.01,0.08,steepness));
    if(!CHARTED_FOAM_TRANSPORT || shore_weight<=0.0){return ordinary;}

    // A surveyed beach supplies a shore normal even on an almost level bed.
    // Preserve the part of the current parallel to the coast through both phases.
    // Where opposite coasts meet, a vanishing distance gradient has no heading.
    let gradient_length=length(shore_inland);
    let inland=shore_inland/max(gradient_length,0.001);
    let charted=current+(upslope_speed-dot(current,inland))*inland;
    let heading_trust=smoothstep(0.0,0.35,gradient_length);
    return mix(ordinary,charted,shallow*shore_weight*heading_trust*(1.0-smoothstep(0.34,0.75,steepness)));
}
fn face_coefficient(a: vec2<f32>, b: vec2<f32>, cap: f32) -> f32 {
    if (a.y <= a.x || b.y <= b.x || abs(a.y-b.y)>LEVEL_EPSILON) { return 0.0; }
    let ca=min(cap,9.81*(a.y-a.x)); let cb=min(cap,9.81*(b.y-b.x));
    return 2.0*ca*cb/max(ca+cb,0.000001);
}
fn face_flux(cell: vec2<i32>, p: vec2<i32>, offset: vec2<i32>, size: i32,
    center: vec2<f32>, height: f32, cap: f32) -> f32 {
    let neighbor=cell+offset;
    if(any(neighbor<vec2<i32>(0)) || any(neighbor>=vec2<i32>(size))) { return 0.0; }
    if(textureLoad(solids,neighbor,0).x>0.5){return 0.0;}
    let b=bed((vec2<f32>(neighbor)+0.5)/f32(size));
    return face_coefficient(center,b,cap)*(previous(p+offset,size).x-height);
}
// Directional world fronts with global temporal frequencies, not contour bands.
fn shore_front(world: vec2<f32>, time: f32, depth: f32) -> f32 {
    let phase=dot(world,vec2<f32>(0.47,0.29))-time*0.82;
    let irregular=0.78+0.22*sin(dot(world,vec2<f32>(-0.19,0.31))-time*0.37);
    let front=pow(max(sin(phase),0.0),4.0);
    let runup=0.25+0.12*sin(phase-0.65);
    return exp(-pow((depth-runup)*3.6,2.0))*front*irregular;
}
// The real component of the macro-height IFFT is the first 128 x 128 plane.
// A 4-tap bilinear sample suffices for the foam source on this coarser grid.
// Coordinates match the optical field, including period and endpoint rotations.
// Sample the incident field before shore attenuation suppresses the surface.
fn macro_texel(cell: vec2<i32>) -> f32 {
    let wrapped = vec2<u32>(cell) & vec2<u32>(127u);
    return ocean_field[wrapped.y * 128u + wrapped.x].x;
}
fn incident_endpoint(world: vec2<f32>, rotation: vec2<f32>) -> f32 {
    let source = vec2<f32>(dot(world, rotation), dot(world, vec2<f32>(-rotation.y, rotation.x)));
    let pos = source * (0.5 / fx.caustic_center.z);
    let cell = vec2<i32>(floor(pos));
    let f = fract(pos);
    return mix(mix(macro_texel(cell), macro_texel(cell + vec2<i32>(1,0)), f.x),
               mix(macro_texel(cell + vec2<i32>(0,1)), macro_texel(cell + vec2<i32>(1,1)), f.x), f.y);
}
fn incident_crest(world: vec2<f32>) -> f32 {
    let blend = fx.macro_state.z;
    if (blend >= 1.0) { return incident_endpoint(world, fx.macro_rotations.zw); }
    let first = incident_endpoint(world, fx.macro_rotations.xy);
    if (blend <= 0.0 || all(fx.macro_rotations.xy == fx.macro_rotations.zw)) { return first; }
    return mix(first, incident_endpoint(world, fx.macro_rotations.zw), blend);
}
// A positive surface excursion estimates half the local wave height. Use a
// smooth depth-limited breaking index around 0.78 with a centimetre noise floor.
// This is a foam source, not a free-surface or inundation boundary condition.
fn breaker_activity(crest: f32, depth: f32) -> f32 {
    return shore_breaker_activity(crest, depth);
}
// Cell-average divergence of a radially expanding pressure impulse. Both
// neighbors evaluate the same flux on their shared face with opposite sign.
// This avoids a one-cell rigid-body entry changing polarity as it crosses a
// texel corner. Broaden the Gaussian by the unresolved footprint, conserving
// its area-weighted strength as a small impact moves between lattice points.
fn fft_entry_velocity(offset:vec2f,radius:f32,cell:f32)->f32 {
    let width2=radius*radius+3.0*cell*cell;
    let k=3.0/width2;
    if(max(abs(offset.x),abs(offset.y))>2.5*sqrt(width2)+cell){return 0.0;}
    let lo=offset-0.5*cell;let hi=offset+0.5*cell;
    let edges=hi*exp(-k*hi*hi)-lo*exp(-k*lo*lo);
    let transverse=exp(-k*offset.yx*offset.yx);
    return dot(edges,transverse)*(radius*radius/width2)/(2.0*cell);
}
@compute @workgroup_size(8, 8)
fn simulate(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = i32(textureDimensions(old).x);
    if (any(id.xy >= vec2<u32>(u32(size)))) { return; }
    let uv = (vec2<f32>(id.xy) + 0.5) / f32(size);
    let world = fx.area.xy + uv * fx.area.z;
    let shift = vec2<i32>(round((fx.area.xy - fx.previous.xy) * fx.area.w));
    let p = vec2<i32>(id.xy) + shift;
    let a = previous(p, size);
    let bottom = bed_sample(uv);
    let b = bottom.xy;
    let depth = b.y - b.x;
    if (depth <= 0.0 || textureLoad(solids,vec2<i32>(id.xy),0).x>0.5) { textureStore(next, vec2<i32>(id.xy), vec4<f32>(0.0)); return; }
    let dt = fx.previous.w;
    // Harmonic shared faces conserve flux and preserve a constant field.
    let speed = min(3.0, 0.4 / max(dt * fx.area.w, 0.001));
    let cell=vec2<i32>(id.xy);
    let flux=face_flux(cell,p,vec2<i32>(1,0),size,b,a.x,speed*speed)
        +face_flux(cell,p,vec2<i32>(-1,0),size,b,a.x,speed*speed)
        +face_flux(cell,p,vec2<i32>(0,1),size,b,a.x,speed*speed)
        +face_flux(cell,p,vec2<i32>(0,-1),size,b,a.x,speed*speed);
    let border = min(min(uv.x,uv.y),min(1.0-uv.x,1.0-uv.y));
    let edge_damping = 8.0 * (1.0 - smoothstep(0.0, 0.04, border));
    let sigma=0.35+2.8*(1.0-smoothstep(0.0,0.6,depth))+edge_damping;
    let attenuation=exp(-sigma*dt);
    var velocity = (a.y + flux * fx.area.w * fx.area.w * dt) * attenuation;
    // Sample the local train once. The same crest sets the breaking source
    // and the subsequent reversal of film transport on the shallow bank.
    var breaking=0.0;
    var upslope_speed=0.42;
    var shore_inland=vec2<f32>(0.0);
    var shore_weight=0.0;
    let spectral_surf=(fx.counts.z & 2051u)==2051u && fx.macro_state.y>0.0;
    let surf=select(0.0,smoothstep(0.0,0.5,fx.macro_state.y),spectral_surf);
    let shared_pause=spectral_surf && fx.macro_state.x<0.0 && fx.macro_state.w>=1.0;
    if(spectral_surf && dt>0.0 && !shared_pause){
        // Macro height has an L1 bound of 0.9 m per unit strength.
        let can_break=depth<3.0*fx.macro_state.y;
        var incident=0.0;
        var emission=1.0;
        if(can_break){incident=incident_crest(world);}
        let transport_sample=depth<1.2 && (CHARTED_FOAM_TRANSPORT || dot(bottom.zw,bottom.zw)>0.0001);
        if((fx.counts.z & 16384u)!=0u && (can_break || transport_sample)){
            let coast=shoreward_directed_sample(ground,world,b.y,fx.macro_state.xy,fx.caustic_center.z,shore_approach(fx.macro_rotations,fx.macro_state));
            incident=mix(incident*coast.transmission.x,coast.surface.x,coast.weight.x);
            let coastal_weight=clamp(coast.weight.x/0.82,0.0,1.0);
            // Chart arrival, nearshore confidence and shelter attenuate the
            // reversal. An unobserved bank retains the ordinary surf drift.
            upslope_speed=mix(upslope_speed,0.72*coast.transmission.x*shore_transport(coast),coastal_weight);
            shore_inland=-coast.distance_gradient;
            shore_weight=coastal_weight*smoothstep(0.015,0.11,coast.strength*coast.transmission.x);
            // Barely perceptible lapping in a sheltered zone cannot seed a
            // bright belt in the transported history.
            emission=mix(1.0,mix(0.30,0.90,coast.spill)*smoothstep(0.025,0.10,incident),coastal_weight);
        }
        if(can_break){breaking=emission*breaker_activity(incident,depth);}
    }
    let foam_drift=foam_velocity(bottom.zw,depth,surf,upslope_speed,shore_inland,shore_weight);
    let drift=select(foam_drift,vec2<f32>(0.0),shared_pause)*dt*fx.area.w;
    let fractional=fract(-drift); let offset=vec2<i32>(floor(-drift));
    let q=p+offset;
    var foam=mix(mix(previous(q,size).z,previous(q+vec2<i32>(1,0),size).z,fractional.x),
        mix(previous(q+vec2<i32>(0,1),size).z,previous(q+vec2<i32>(1,1),size).z,fractional.x),fractional.y)*exp(-dt*0.65);
    if((u32(fx.previous.z)&2u)!=0u){foam=0.0;}
    var contact_mask=0.0;
    if ((fx.counts.z & 16u) != 0u && ((fx.counts.z & 2048u)==0u || (fx.counts.z & 2097152u)!=0u)) {
        for (var i = 0u; i < fx.counts.x; i++) {
            let e = events[i];
            if (abs(e.params.z - b.y) > 0.2) { continue; }
            if(e.params.y==6.0 && (fx.counts.z &4u)!=0u) {
                // The entry's frothy rim expands as the crown collapses. Its
                // wave impulse below is still injected only once, not per frame.
                let age=fx.clock.x-e.position.w;
                if(age>0.0 && age<1.6) {
                    let radius=e.params.x+age*(1.2+e.motion.w*0.3);
                    let width=0.14+age*0.22;
                    let ring=exp(-pow((length(world-e.position.xy)-radius)/max(width,0.55/fx.area.w),2.0));
                    foam+=ring*e.motion.w*exp(-age*2.4)*dt*3.0;
                }
            }
            if (e.position.w <= fx.clock.y || e.position.w > fx.clock.x) { continue; }
            // Spray and air are presentation only. Their independent switches
            // must never add or remove energy from the displacement field.
            if(e.params.y!=3.0 && e.params.y!=6.0){continue;}
            let fft=(fx.counts.z & 2048u)!=0u;
            // FFT entry records are born on the displaced surface. A wave
            // trough must not attenuate an impact as though it occurred below water.
            let depth=select(max(b.y-e.position.z,0.0),0.0,fft);
            if(depth>4.0){continue;}
            let radius = max(e.params.x, max(0.35,0.8/fx.area.w))+depth*0.2;
            let delta=world-e.position.xy;
            let q=length(delta/radius);
            let falloff=exp(-q*q*3.0)*e.motion.w*exp(-depth*1.5);
            if(fft){
                let r=max(e.params.x,0.15)+depth*0.2;
                velocity+=fft_entry_velocity(delta,r,1.0/fx.area.w)*e.motion.w*exp(-depth*1.5)*0.9;
            }
            if(q<2.0) {
                if(!fft){velocity+=(1.0-3.0*q*q)*falloff*0.9;}
                if((fx.counts.z &4u)!=0u){foam+=falloff*0.35;}
                if(e.params.y==6.0 && (fx.counts.z &4u)!=0u){foam+=exp(-pow((q-0.9)*5.0,2.0))*e.motion.w*1.2;}
            }
            let moving=length(e.motion.xy);
            if(e.params.w>0.0 && moving>0.5) {
                let direction=e.motion.xy/moving;
                let along=dot(delta,direction);let across=dot(delta,vec2<f32>(-direction.y,direction.x));
                let tail=-along-e.params.w*0.35;
                let reach=clamp(moving*1.6+e.params.w,3.0,18.0);
                if(tail>0.0 && tail<reach) {
                    // Diverging wake arms, near the deep-water Kelvin angle; foam follows the stern.
                    let width=radius*0.55+tail*0.354;
                    let arm=exp(-pow((abs(across)-width)/max(0.35,0.65/fx.area.w+tail*0.035),2.0));
                    let fade=(1.0-tail/reach)*smoothstep(0.0,0.8,tail);
                    velocity+=arm*sin(tail*2.4)*fade*e.motion.w*0.28;
                    if((fx.counts.z &4u)!=0u) {
                        let churn=exp(-pow(across/max(radius,0.5),2.0))*exp(-tail*0.35);
                        foam+=(arm*0.55+churn*0.7)*fade*e.motion.w;
                    }
                }
            }
        }
    }
    if ((fx.counts.z & 4u) != 0u) {
        for (var i = fx.counts.x; i < fx.counts.x + fx.counts.y; i++) {
            let e = events[i];
            if(abs(e.params.z-b.y)>0.2){continue;}
            let d = world - e.position.xy;
            let axis = normalize(e.motion.xy + vec2<f32>(0.00001,0.0));
            let q = abs(vec2<f32>(dot(d,axis), dot(d,vec2<f32>(-axis.y,axis.x)))) - e.params.xw;
            let edge = length(max(q,vec2<f32>(0.0))) + min(max(q.x,q.y),0.0);
            let near_edge = exp(-edge * edge * 5.0);
            if((fx.counts.z & 2048u)!=0u){
                // For FFT water this is only a broad-phase area. A cropped
                // mesh or tilted hull can have nothing at its box edges.
                contact_mask=max(contact_mask,1.0-smoothstep(0.0,0.6,edge));
                continue;
            }
            contact_mask=max(contact_mask,exp(-edge*edge*2.0));
            // Fine coverage replaces object-edge accumulation near the camera;
            // the complementary border fade keeps the far solver presentation.
            let fine_uv=(world-fx.clock.zw)/32.0;
            let border=min(min(fine_uv.x,fine_uv.y),min(1.0-fine_uv.x,1.0-fine_uv.y));
            let far_contact=1.0-smoothstep(0.0,0.08,border);
            foam += far_contact * near_edge * (0.16 + 0.08 * sin(fx.clock.x * 1.6 + dot(world,vec2<f32>(1.4,1.7)))) * dt;
            if (edge < -0.2) { foam *= exp(-20.8*dt); }
        }
    }
    if ((fx.counts.z & 2u) != 0u) {
        if ((fx.counts.z & 2048u) == 0u) {
            let activity=smoothstep(0.015,0.25,abs(velocity)+abs(flux)*fx.area.w*dt);
            foam+=shore_front(world,fx.clock.x,depth)*activity*dt*1.4;
        } else if(breaking>0.0){
            foam+=(1.0-clamp(foam,0.0,1.0))*(1.0-exp(-8.0*dt*breaking));
        }
    }
    // Broken-wave foam outlives the shallow-water motion that produced it.
    // Its existing 0.65/s decay, background damping and atlas edge absorption
    // remain active. Other paths retain their established shallow decay.
    var foam_attenuation = attenuation;
    if ((fx.counts.z & 2050u) == 2050u && depth < 0.6) {
        foam_attenuation = exp(-(0.35 + edge_damping) * dt);
    }
    textureStore(next, vec2<i32>(id.xy), vec4<f32>(clamp(a.x + velocity * dt,-0.3,0.3)*attenuation,
        clamp(velocity,-2.0,2.0), clamp(foam,0.0,1.0)*foam_attenuation, contact_mask));
}

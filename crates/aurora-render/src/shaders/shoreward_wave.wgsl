// Local shore wave. Weight and elevation carry their exact world XY gradients.
// This block is shared by the draw and shoreline-foam compute pipelines.
// Fixed at the receiver during the analytic reconstruction of recent wave heights.
struct ShorePacket {
    window_cos:vec4f, window_sin:vec4f, heights:vec4f, amount:f32,
}
struct ShorewardWave {
    weight:vec3<f32>, surface:vec3<f32>, transmission:vec3<f32>,
    distance:f32, distance_gradient:vec2<f32>, phase:vec4<f32>, strength:f32,
    profile:vec2<f32>, spill:f32,
    packet:ShorePacket, corner:vec4f, // support, outward normal XY, local shelter
}
const SHORE_NATIVE_DRY:u32=8388608u;
// Radial frequencies and seed phases of four populated broad FFT bins on
// its 256 m tile: (6,3), (3,-8), (6,-11), (16,8). The shore path turns
// them landward. Allocate a 6.15 cm RMS budget across the four arrivals.
// The ocean spectrum test checks these values against its coefficient buffer.
const SHORE_K = vec4f(0.16464409,0.2097014,0.3075316,0.43905094);
const SHORE_SEED = vec4f(5.0394063,5.7128162,2.8564446,1.55969);
const SHORE_MODE_HEIGHTS = vec4f(0.047,0.048,0.044,0.033);
// Signed transverse phase rates from the 256 m lattice preserve phase when
// the viewer rebases. Distinct angles let crests peel along a straight bank.
const SHORE_LATERAL_X = 0.02454369261*vec4f(1.,0.,-1.,0.);
const SHORE_LATERAL_Y = 0.02454369261*vec4f(0.,1.,0.,-1.);
const SHORE_BEND_A = vec4f(0.35,-0.16,0.22,-0.30);
const SHORE_BEND_B = vec4f(-0.20,0.32,-0.12,0.24);

struct ShoreWash { coverage:f32, foam:f32, wetness:f32, depth:f32, high_mark:f32, high_age:f32 }

// Negative, bounded family clocks use the live shared 4096 s harmonic period.
fn shore_time_phase(omega:f32,clock:f32)->f32{
    if(clock>=0.0){return omega*clock;}
    let t=-clock-1.0;
    let centered=select(t,t-4096.0,t>2048.0);
    let harmonic=floor(omega*(4096.0/6.283185307179586)+0.5);
    return fract((centered/4096.0)*harmonic)*6.283185307179586;
}
// A positive crest estimates half the local wave height. The depth-limited
// breaking interval is shared with the shallow-water foam solver.
fn shore_breaker_activity(crest:f32,depth:f32)->f32 {
    return smoothstep(0.60,0.96,2.0*max(crest,0.0)/max(depth,0.06))*smoothstep(0.01,0.04,crest);
}

// The envelope changes the strength of each incoming FFT component. A beat
// between neighbouring frequencies changes which stretch of coast receives
// the next crest. Only the carrier phase can place a crest or a trough.
const SHORE_PACKET_X = 0.02454369261*vec4f(17.,-12.,11.,-19.);
const SHORE_PACKET_Y = 0.02454369261*vec4f(8.,17.,-18.,-5.);
const SHORE_WINDOW_GAIN = 1.70;
const SHORE_WINDOW_FLOOR = 0.28;
struct ShorePacketSample {
    height:f32, phase_gradient:vec4f, window_gradient:vec4f,
    shape_gradient:vec2f, amount_gradient:f32,
}
fn shore_packet_sample(c:vec4f,s:vec4f,profile:vec2f,packet:ShorePacket)->ShorePacketSample {
    let harmonic=c*c-0.5;
    let skew=2.0*c*s;
    let form=c+profile.x*harmonic+profile.y*skew;
    let form_rate=-s*(1.0+2.0*profile.x*c)+4.0*profile.y*harmonic;
    let beat_cos=c*c.yxwz+s*s.yxwz;
    let beat_sin=s*c.yxwz-c*s.yxwz;
    let lobe=0.5+0.5*(packet.window_cos*beat_cos-packet.window_sin*beat_sin);
    let window=SHORE_WINDOW_FLOOR+SHORE_WINDOW_GAIN*lobe*lobe;
    let width_rate=-SHORE_WINDOW_GAIN*lobe*(packet.window_sin*beat_cos+packet.window_cos*beat_sin);
    let heights=packet.heights*mix(vec4f(1.0),window,packet.amount);
    let gradient=packet.heights*form*width_rate*packet.amount;
    // The paired phase contributes with opposite sign to the beat; the
    // two partial derivatives also matter when integrating swash velocity.
    return ShorePacketSample(dot(heights,form),heights*form_rate+gradient-gradient.yxwz,
        gradient,vec2f(dot(heights,harmonic),dot(heights,skew)),dot(packet.heights*form,window-1.0));
}
fn shore_transport(coast:ShorewardWave)->f32 {
    if(coast.weight.x<=0.0){return 0.0;}
    let packet=shore_packet_sample(cos(coast.phase),sin(coast.phase),coast.profile,coast.packet);
    let rates=sqrt(SHORE_K);
    return clamp(dot(packet.phase_gradient,rates)/dot(coast.packet.heights,rates),-1.0,1.0);
}
// Phase-independent domain for the existing ground wetness and the moving
// boundary. This avoids drawing the fixed wet band underneath spent swash.
fn shore_wash_domain(coast:ShorewardWave,slope:f32)->f32 {
    let beach=(1.0-smoothstep(0.34,0.75,slope))*(1.0-smoothstep(6.0,8.0,-coast.distance));
    let near=1.0-smoothstep(2.5,4.0,coast.distance);
    let energy=coast.strength*coast.transmission.x;
    return clamp(coast.weight.x/0.82,0.0,1.0)*beach*near*smoothstep(0.015,0.11,energy);
}

// The ocean mesh traverses the wet/dry boundary itself. Only the opaque
// beach needs a history of inundation. Reconstruct the same coastal train,
// at this point, with the same amplitude, asymmetric shape and phase.
fn shore_history_height(c:vec4f,s:vec4f,coast:ShorewardWave)->f32 {
    return shore_packet_sample(c,s,coast.profile,coast.packet).height*coast.strength*coast.weight.x*coast.transmission.x;
}
fn shore_breaking_foam(coast:ShorewardWave,crest:f32,depth:f32)->f32 {
    // An exposed spilling wave can leave whitewater. Small sheltered
    // oscillations mostly change the waterline, even in ankle-deep water.
    let whitewater=mix(0.30,0.90,coast.spill);
    return whitewater*shore_breaker_activity(crest,depth)*smoothstep(0.025,0.10,crest);
}

// A low wave can run up a bank without spilling. Normalize its head by
// the local (shelter-attenuated) RMS elevation so a centimetre-scale lap
// still has an advancing face. The absolute floor lets still water settle.
// The caller also checks that a sheet of water actually covers this point.
fn shore_lap_activity(coast:ShorewardWave,crest:f32,depth:f32,macro_state:vec4f)->f32 {
    if((macro_state.x<0.0 && macro_state.w>=1.0) || depth<0.0 || depth>=0.42){return 0.0;}
    let rms=0.0615*coast.weight.x*coast.strength*coast.transmission.x;
    let head=min(crest,coast.weight.x*coast.surface.x);
    let arriving=smoothstep(-0.12,0.45,shore_transport(coast))*smoothstep(-0.12,0.68,head/max(rms,0.003));
    let reach=min(0.42,0.16+1.3*rms);
    let shallow=1.0-smoothstep(0.025,reach,depth);
    let on_coast=(1.0-smoothstep(2.5,7.0,abs(coast.distance)))*clamp(coast.weight.x/0.82,0.0,1.0);
    return arriving*shallow*on_coast*smoothstep(0.0015,0.009,rms);
}

// An advancing shallow sheet compresses entrained foam on its moving front.
// bank.x is the fractional cover of the actual drawn water over the bank,
// bank.y its geometric confidence; uncharted receivers default to (1,0).
fn shore_uprush_film(coast:ShorewardWave,crest:f32,depth:f32,mass:f32,bank:vec2f,macro_state:vec4f)->f32 {
    if(bank.y<=0.5 || bank.x<=0.0 || bank.x>=1.0 || (macro_state.x<0.0 && macro_state.w>=1.0)){return 0.0;}
    let advance=smoothstep(0.04,0.50,shore_transport(coast));
    let contact=smoothstep(0.03,0.28,bank.x)*(1.0-smoothstep(0.72,1.0,bank.x));
    let shallow=(1.0-smoothstep(0.18,0.50,depth))*(1.0-smoothstep(4.0,8.0,abs(coast.distance)));
    let supply=max(shore_breaker_activity(crest,depth),smoothstep(0.035,0.32,mass)*smoothstep(0.0,0.065,crest));
    let surveyed=smoothstep(0.50,0.88,bank.y)*smoothstep(0.03,0.16,coast.strength*coast.transmission.x);
    return 0.82*advance*contact*shallow*supply*surveyed;
}

// The leading face of a depth-limited coastal breaker stirs the water inside
// the swash. History can outlast the crest as stranded foam, but cannot keep
// churning the water. Use the shared incident wave as well as its drawn face
// so a hull, an exposed seabed or a stationary wet edge cannot emit a plume.
fn shore_break_disturbance(coast:ShorewardWave,crest:f32,depth:f32,macro_state:vec4f)->f32 {
    if((macro_state.x<0.0 && macro_state.w>=1.0) || depth<=0.0 || depth>=0.85){return 0.0;}
    let head=min(crest,coast.weight.x*coast.surface.x);
    let breaking=shore_breaker_activity(head,depth);
    let shallows=(1.0-smoothstep(0.45,0.85,depth))*smoothstep(0.0,0.045,depth);
    let coast_band=(1.0-smoothstep(4.0,11.0,abs(coast.distance)))*clamp(coast.weight.x/0.82,0.0,1.0);
    let advance=smoothstep(-0.18,0.38,shore_transport(coast));
    return breaking*shallows*coast_band*advance;
}

// Horizontal water-particle excursion, integrated from the travelling wave.
// Subtract motion from texture coordinates so individual foam pores travel
// shoreward with the crest and seaward on the return. Stranded foam is fixed.
fn shore_foam_coordinates(p:vec2<f32>,coast:ShorewardWave)->vec2<f32> {
    return p+coast.distance_gradient*(4.0*coast.surface.x*coast.weight.x);
}

fn shore_runup(coast:ShorewardWave,height_above:f32,slope:f32)->ShoreWash {
    var wash:ShoreWash;
    let trust=shore_wash_domain(coast,slope);
    let amplitude=coast.strength*coast.weight.x*coast.transmission.x;
    let max_window=mix(1.0,SHORE_WINDOW_FLOOR+SHORE_WINDOW_GAIN,coast.packet.amount);
    let high_limit=dot(coast.packet.heights,vec4f(1.0))*max_window*(1.0+0.5*abs(coast.profile.x)+abs(coast.profile.y));
    if(trust<=0.0 || height_above>high_limit*amplitude || height_above< -0.3){return wash;}
    let c=cos(coast.phase);
    let s=sin(coast.phase);
    let height=shore_history_height(c,s,coast);
    let feather=0.003;
    wash.coverage=smoothstep(-feather,feather,height-height_above);
    wash.depth=max(height-height_above,0.0);
    let step_phase=0.84*sqrt(SHORE_K);
    let step_cos=cos(step_phase);
    let step_sin=sin(step_phase);
    // Keep every recent sample for the stranded foam. Older water contact
    // still darkens the ground several waves later. Double the phase step
    // twice so the same 14 samples can cover its slower drying envelope.
    let double_cos=2.0*step_cos*step_cos-1.0;
    let double_sin=2.0*step_sin*step_cos;
    let old_cos=2.0*double_cos*double_cos-1.0;
    let old_sin=2.0*double_sin*double_cos;
    var previous_cos=c;
    var previous_sin=s;
    var wetness=wash.coverage;
    var residue=0.0;
    var newer_height=height;
    var recent_height=height;
    wash.high_mark=height;
    for(var i=0u;i<14u;i++){
        let dc=select(step_cos,old_cos,i>=6u);
        let ds=select(step_sin,old_sin,i>=6u);
        let older_cos=previous_cos*dc+previous_sin*ds;
        previous_sin=previous_sin*dc-previous_cos*ds;
        previous_cos=older_cos;
        let high=shore_history_height(older_cos,previous_sin,coast);
        let reached=smoothstep(-feather,feather,high-height_above);
        let age=f32(i+1u)+3.0*max(f32(i)-5.0,0.0);
        // Refine the turning height from three uniformly spaced samples.
        // This strands flecks in bank coordinates as the incoming wave falls.
        if(i>0u && i<=5u && recent_height>=high && recent_height>=newer_height){
            let slope_t=0.5*(high-newer_height);
            let curvature=max(2.0*recent_height-high-newer_height,1e-8);
            let offset=clamp(slope_t/curvature,-0.5,0.5);
            let peak=recent_height+offset*(slope_t-0.5*curvature*offset);
            if(peak>wash.high_mark){
                wash.high_mark=peak;
                wash.high_age=f32(i)+offset;
            }
        }
        if(i<6u && high>wash.high_mark){
            wash.high_mark=high;
            wash.high_age=age;
        }
        newer_height=recent_height;
        recent_height=high;
        wetness=max(wetness,reached*(1.0-smoothstep(0.0,38.0,age)));
        residue=max(residue,reached*shore_breaking_foam(coast,high,max(0.0,-height_above))*(1.0-smoothstep(0.0,6.0,age)));
    }
    wash.wetness=trust*wetness;
    wash.foam=trust*residue*(1.0-wash.coverage);
    return wash;
}
// Phase offsets repeat exactly at simulator-origin shifts (multiples of 256 m).
fn shore_phase_warp(p:vec2<f32>,lateral:vec2<f32>)->vec3<f32>{
    let a=dot(p,lateral);
    return vec3<f32>(sin(a),cos(a)*lateral);
}
fn shore_product(a:vec3<f32>,b:vec3<f32>)->vec3<f32>{
    return vec3<f32>(a.x*b.x,a.yz*b.x+b.yz*a.x);
}
// First angular moment of blocking is projected toward the direction from
// which swell arrives. A mixed open sea samples all eight source sectors.
fn shore_approach(rotations:vec4<f32>,state:vec4<f32>)->vec2<f32>{
    let r=mix(rotations.xy,rotations.zw,state.z);
    let v=normalize(vec2<f32>(0.94,0.342));
    return -vec2<f32>(r.x*v.x-r.y*v.y,r.y*v.x+r.x*v.y)*(1.0-clamp(state.w,0.0,1.0));
}
fn shore_transmission(packed:u32,heading:vec2<f32>)->f32{
    let signs=vec2<i32>(i32(((packed>>8u)&255u)^128u)-128,i32(((packed>>16u)&255u)^128u)-128);
    let loss=f32(packed&255u)/255.0+dot(heading,vec2<f32>(signs)/127.0);
    return 0.08+0.92*smoothstep(0.0,1.0,2.0*(1.0-loss));
}
fn shoreward_directed_sample(terrain:texture_2d<f32>,p:vec2<f32>,level:f32,state:vec2<f32>,length_scale:f32,heading:vec2<f32>)->ShorewardWave{
    return shoreward_directed_chart(terrain,textureLoad(terrain,vec2<i32>(0,64),0),p,level,state,length_scale,heading);
}
// Columns hold weights and the first and second derivatives in texel units.
fn shore_distance_basis(t:f32)->mat3x4f{
    let u=1.0-t;
    return mat3x4f(
        vec4f(u*u*u,3.0*t*t*t-6.0*t*t+4.0,-3.0*t*t*t+3.0*t*t+3.0*t+1.0,t*t*t)/6.0,
        vec4f(-0.5*u*u,1.5*t*t-2.0*t,-1.5*t*t+t+0.5,0.5*t*t),
        vec4f(u,3.0*t-2.0,1.0-3.0*t,t));
}
fn shoreward_directed_chart(terrain:texture_2d<f32>,area:vec4<f32>,p:vec2<f32>,level:f32,state:vec2<f32>,length_scale:f32,heading:vec2<f32>)->ShorewardWave{
    let local=p-area.xy;
    if(area.z<=0.0 || area.w<=0.0 || state.y<=0.0 || any(local<=vec2<f32>(0.0)) || any(local>=vec2<f32>(area.z))){
        return ShorewardWave(vec3<f32>(0.0),vec3<f32>(0.0),vec3<f32>(1.0,0.0,0.0),64.0,vec2<f32>(0.0),vec4f(0.0),0.0,vec2<f32>(0.0),0.0,ShorePacket(),vec4f(0.0));
    }
    let side=i32(textureDimensions(terrain).x);
    let scale=f32(side)/area.z;
    // Coastal packets use the Hessian of shoreline distance. A cardinal
    // cubic keeps that Hessian continuous across the four-metre survey grid.
    // The stored distance is at the centre of each cell.
    let q=local*scale-0.5;
    let cell=vec2i(floor(q));let f=fract(q);
    let bx=shore_distance_basis(f.x);let by=shore_distance_basis(f.y);
    let wx=bx[0];let wy=by[0];
    let gx=bx[1]*scale;let gy=by[1]*scale;
    let hx=bx[2]*scale*scale;let hy=by[2]*scale*scale;
    var proximity=vec3<f32>(0.0);var confidence=vec3<f32>(0.0);
    var energy=vec3<f32>(1.0,0.0,0.0);
    var conf_h=vec3<f32>(0.0);var prox_h=vec3<f32>(0.0);
    for(var y=0u;y<4u;y++){for(var x=0u;x<4u;x++){
        let c=clamp(cell+vec2<i32>(i32(x)-1,i32(y)-1),vec2<i32>(0),vec2<i32>(side-1));
        let sample=textureLoad(terrain,c+vec2<i32>(0,65),0);
        let packed=select(0u,u32(sample.w)&~SHORE_NATIVE_DRY,sample.y==level);
        let basis=vec3<f32>(wx[x]*wy[y],gx[x]*wy[y],wx[x]*gy[y]);
        if(sample.y==level && sample.z>0.0){
            let edge=f32(min(min(c.x,c.y),side-1-max(c.x,c.y)));
            energy+=basis*area.w*smoothstep(1.0,4.0,edge)*(shore_transmission(u32(sample.z),heading)-1.0);
        }
        let trust=f32(packed&255u)/255.0;
        let metres=f32(packed>>8u)/128.0;
        let second=vec3<f32>(hx[x]*wy[y],gx[x]*gy[y],wx[x]*hy[y]);
        conf_h+=trust*second;
        prox_h+=metres*trust*second;
        proximity+=metres*trust*basis;
        confidence+=trust*basis;
    }}
    if(confidence.x<=0.05 || proximity.x<=0.0){return ShorewardWave(vec3<f32>(0.0),vec3<f32>(0.0),energy,64.0,vec2<f32>(0.0),vec4f(0.0),0.0,vec2<f32>(0.0),0.0,ShorePacket(),vec4f(0.0));}
    // A missing/stale texel has no distance measurement. Normalize the
    // supported samples before evaluating phase; otherwise a coverage edge
    // invents a steep wave face as the camera moves the chart.
    let mean=proximity.x/confidence.x;
    let grad=(proximity.yz-mean*confidence.yz)/confidence.x;
    let distance_field=vec3<f32>(64.0-mean,-grad);
    let t=clamp(mean/64.0,0.0,1.0);
    let blend=t*t*t*(t*(6.0*t-15.0)+10.0);
    let d_blend=30.0*t*t*(1.0-t)*(1.0-t)/64.0;
    let c=clamp((confidence.x-0.05)/0.95,0.0,1.0);
    let trust=c*c*(3.0-2.0*c);
    let d_trust=6.0*c*(1.0-c)/0.95;
    let weight=area.w*0.82*vec3<f32>(blend*trust,trust*d_blend*grad+blend*d_trust*confidence.yz);
    let d=distance_field.x;
    let g=distance_field.yz;
    // A travelling short wave can fall below a shallow bank behind its own
    // leading edge, creating two waterlines. Inside the run-up corridor the
    // bank instead responds to the common head of the arriving swell. Sample
    // along the shore normal toward the waterline. Alongshore timing continues
    // through the wash and the full, travelling train persists offshore.
    let u=clamp((d-7.0)/15.0,0.0,1.0);
    let scale_d=u*u*(3.0-2.0*u);
    let sampled_d=d*scale_d;
    let rate=scale_d+d*6.0*u*(1.0-u)/15.0;
    // Round the max only around ambiguous, weak distance gradients.
    let grad_length=length(g);
    let unit_mix=clamp((grad_length-0.30)/0.10,0.0,1.0);
    let n_length=max(0.35+0.05*unit_mix*unit_mix,grad_length);
    let n=g/n_length;
    var mapped=mat2x2<f32>(vec2<f32>(1.0,0.0),vec2<f32>(0.0,1.0));
    // Anchor the packet to its approaching waterline within the swash. Farther
    // out, two banks can compete for the nearest point. Projecting a packet
    // all the way to that point squeezes many metres of its pattern into a
    // narrow, stationary stripe, however smooth the distance spline is.
    // This C2 offset equals d on the dry bank and has zero value, slope and
    // curvature at two survey cells offshore. Carrier phase still uses d.
    let reach=clamp(d/8.0,0.0,1.0);
    let reach2=reach*reach;
    let keep=1.0-reach2;
    let foot_offset=d*keep*keep*keep;
    let foot_rate=keep*keep*(1.0-7.0*reach2);
    var foot_jacobian=mat2x2f(vec2f(1.,0.),vec2f(0.,1.));
    if(d<22.0){
        // The derivative of the projected point includes the curvature of
        // the chart. Its cubic kernel provides a continuous Hessian.
        let quotient=vec3<f32>(2.0*grad.x*confidence.y,
            grad.x*confidence.z+grad.y*confidence.y,2.0*grad.y*confidence.z);
        let hess=-(prox_h-mean*conf_h-quotient)/confidence.x;
        var nx=hess.xy;var ny=hess.yz;
        let norm_factor=unit_mix*n_length/max(grad_length,0.00001);
        nx-=norm_factor*n*dot(n,nx);
        ny-=norm_factor*n*dot(n,ny);
        foot_jacobian[0]-=foot_rate*g.x*n+foot_offset*nx/n_length;
        foot_jacobian[1]-=foot_rate*g.y*n+foot_offset*ny/n_length;
        mapped[0]+=(rate-1.0)*g.x*n+(sampled_d-d)*nx/n_length;
        mapped[1]+=(rate-1.0)*g.y*n+(sampled_d-d)*ny/n_length;
    }
    let sample_xy=p+(sampled_d-d)*n;
    let warp_a=shore_phase_warp(sample_xy,vec2<f32>(0.049087385,0.024543693));
    let warp_b=shore_phase_warp(sample_xy,vec2<f32>(-0.024543693,0.049087385));
    let zone=shore_zone_sample(terrain,sample_xy,level,vec3<f32>(sampled_d,rate*g),mapped);
    // One continuous cross-shore phase through shoaling and swash. The
    // rate tends to full propagation offshore and reaches 32% at run-up.
    // Submerged crests still travel normally a few metres before contact.
    // Strongly amplified authored surf also needs a common head. At ordinary
    // live amplitude and native coastal gain this term and its gradient are zero.
    let period_head=1.0-smoothstep(0.5,1.0,length_scale);
    let high=clamp((state.y*zone.gain.x-2.0)/4.0,0.0,1.0);
    let runup=period_head+(1.0-period_head)*high*high*(3.0-2.0*high);
    let runup_gradient=(1.0-period_head)*1.5*high*(1.0-high)*state.y*zone.gain.yz;
    let inner=4.0/(4.0+max(d,0.0));
    // Short-period trains spend their final metres as a common run-up
    // head. Otherwise a steep trough can open a dry trench behind its own
    // tip on flat sand. All clients apply the same local phase change.
    let radial=d+0.68*(4.0*inner-min(d,0.0));
    let path=mix(radial,sampled_d,runup)+zone.shift.x;
    let path_gradient=mix(1.0-0.68*inner*inner,rate,runup)*g+(sampled_d-radial)*runup_gradient+zone.shift.yz;
    let t_near=1.0-clamp(sampled_d/14.0,0.0,1.0);
    let near_weight=vec3<f32>(t_near*t_near*(3.0-2.0*t_near),-6.0*t_near*(1.0-t_near)*rate*g/14.0);
    // A spilling front develops over the approach, steepens on its
    // shoreward face, and loses its asymmetric shape as it runs up the sand.
    let break_t=clamp(sampled_d/5.0,0.0,1.0);
    let break_stage=vec3<f32>(break_t*break_t*(3.0-2.0*break_t),1.2*break_t*(1.0-break_t)*rate*g);
    let shaped=shore_product(near_weight,shore_product(zone.spill,break_stage));
    let shape=0.32*near_weight+0.38*shaped;
    let skew=-0.27*near_weight+0.18*shaped;
    // Positive time and increasing offshore distance produce landward travel.
    // Match the Fourier convention cos(k·p - omega*t + seed) after turning
    // the propagation direction. Nearby frequencies beat into moving sets.
    let wave_numbers=SHORE_K/length_scale;
    let omega=sqrt(9.81*wave_numbers);
    let clock_phase=vec4f(shore_time_phase(omega.x,state.x),shore_time_phase(omega.y,state.x),
        shore_time_phase(omega.z,state.x),shore_time_phase(omega.w,state.x));
    let one=vec3f(1.,0.,0.);
    var exposure=energy+0.8*shore_product(one-energy,zone.spill);
    var shore_face=vec4f(0.);
    var travel=vec3f(0.);
    if(near_weight.x>0.0){
        let corner=shore_corner_sample(terrain,area,p,level);
        travel=shore_product(corner[0],near_weight);
        let loss=shore_product(corner[1],near_weight);
        shore_face=vec4f(corner[2],loss.x);
        exposure=shore_product(exposure,one-loss);
    }
    let lateral=sample_xy.x*SHORE_LATERAL_X+sample_xy.y*SHORE_LATERAL_Y;
    let lateral_x=SHORE_LATERAL_X+warp_a.y*SHORE_BEND_A+warp_b.y*SHORE_BEND_B;
    let lateral_y=SHORE_LATERAL_Y+warp_a.z*SHORE_BEND_A+warp_b.z*SHORE_BEND_B;
    let delay=0.34*omega;
    let phase=path*wave_numbers+clock_phase-SHORE_SEED+lateral+warp_a.x*SHORE_BEND_A+warp_b.x*SHORE_BEND_B-delay*travel.x;
    let phase_dx=path_gradient.x*wave_numbers+mapped[0].x*lateral_x+mapped[0].y*lateral_y-delay*travel.y;
    let phase_dy=path_gradient.y*wave_numbers+mapped[1].x*lateral_x+mapped[1].y*lateral_y-delay*travel.z;
    // A directional sea favours the corresponding incident FFT components.
    // The same four carrier phases continue through the entire water column.
    let directional=SHORE_MODE_HEIGHTS*(1.0+0.48*vec4f(heading.x,heading.y,-heading.x,-heading.y));
    let heights=directional*(dot(SHORE_MODE_HEIGHTS,vec4f(1.0))/dot(directional,vec4f(1.0)));
    let wide_t=clamp((52.0-d)/32.0,0.0,1.0);
    let amount=vec3f(wide_t*wide_t*(3.0-2.0*wide_t),-6.0*wide_t*(1.0-wide_t)*g/32.0);
    let bend=vec4f(1.2,-1.5,1.7,-0.9);
    let foot=p-mix(foot_offset,d-sampled_d,runup)*n;
    let foot_delta=(sampled_d-d+foot_offset)*n;
    foot_jacobian[0]=mix(foot_jacobian[0],mapped[0],runup)+runup_gradient.x*foot_delta;
    foot_jacobian[1]=mix(foot_jacobian[1],mapped[1],runup)+runup_gradient.y*foot_delta;
    let window_bend=shore_phase_warp(foot,vec2f(0.049087385,0.024543693));
    let windows=foot.x*SHORE_PACKET_X+foot.y*SHORE_PACKET_Y+bend*window_bend.x+vec4f(0.4,2.1,-1.0,0.8);
    let window_x=SHORE_PACKET_X+bend*window_bend.y;
    let window_y=SHORE_PACKET_Y+bend*window_bend.z;
    let packet=ShorePacket(cos(windows),sin(windows),heights,amount.x);
    let pulse=shore_packet_sample(cos(phase),sin(phase),vec2f(shape.x,skew.x),packet);
    let raw=vec3f(pulse.height,
        dot(pulse.phase_gradient,phase_dx)+dot(pulse.window_gradient,foot_jacobian[0].x*window_x+foot_jacobian[0].y*window_y),
        dot(pulse.phase_gradient,phase_dy)+dot(pulse.window_gradient,foot_jacobian[1].x*window_x+foot_jacobian[1].y*window_y))
        +vec3f(0.,pulse.shape_gradient.x*shape.yz+pulse.shape_gradient.y*skew.yz+pulse.amount_gradient*amount.yz);
    let transmission=shore_product(exposure,select(zone.gain,one,zone.gain.x>=1.0));
    let dry_t=clamp((d+7.0)/6.0,0.0,1.0);
    let taper=vec3<f32>(dry_t*dry_t*(3.0-2.0*dry_t),dry_t*(1.0-dry_t)*distance_field.yz);
    let amplitude=state.y*shore_product(taper,select(one,zone.gain,zone.gain.x>=1.0));
    let surface=shore_product(raw,shore_product(transmission,amplitude));
    return ShorewardWave(weight,surface,transmission,d,distance_field.yz,phase,amplitude.x,
        vec2<f32>(shape.x,skew.x),zone.spill.x,packet,shore_face);
}

// Personal surf zones change the incoming wave; world data never carries
// markers. Components carry the value and both analytical spatial derivatives.
struct ShoreZone { gain:vec3<f32>, shift:vec3<f32>, spill:vec3<f32> }
fn shore_zone_axis(s:f32,half_size:f32,axis:vec2<f32>)->vec3<f32>{
    let feather=max(0.5,0.30*half_size);
    let t=clamp((half_size-abs(s))/feather,0.0,1.0);
    return vec3<f32>(t*t*(3.0-2.0*t),-6.0*t*(1.0-t)*sign(s)*axis/feather);
}
fn shore_zone_blend(old:vec3<f32>,next:vec3<f32>,w:vec3<f32>)->vec3<f32>{
    return mix(old,next,w.x)+vec3<f32>(0.0,(next.x-old.x)*w.yz);
}
fn shore_zone_sample(terrain:texture_2d<f32>,p:vec2<f32>,level:f32,distance_field:vec3<f32>,mapped:mat2x2<f32>)->ShoreZone{
    var out=ShoreZone(vec3<f32>(1.0,0.0,0.0),vec3<f32>(0.0),vec3<f32>(0.0));
    let count=min(8u,u32(textureLoad(terrain,vec2<i32>(3,64),0).x));
    for(var i=0u;i<count;i++){
        let x=4+i32(i)*3;
        let box_data=textureLoad(terrain,vec2<i32>(x,64),0);
        let controls=textureLoad(terrain,vec2<i32>(x+1,64),0);
        let rel=p-box_data.xy;
        let travel=controls.xy;
        let across=vec2<f32>(-travel.y,travel.x);
        let way=dot(rel,travel);
        let span=dot(rel,across);
        if(abs(way)>=box_data.w || abs(span)>=box_data.z || textureLoad(terrain,vec2<i32>(x+2,64),0).x!=level){continue;}
        let axis=transpose(mapped)*travel;
        let a=shore_zone_axis(way,box_data.w,axis);
        let b=shore_zone_axis(span,box_data.z,transpose(mapped)*across);
        let w=vec3<f32>(a.x*b.x,a.x*b.yz+b.x*a.yz);
        let off=-way-distance_field.x;
        let denom=1.0+abs(off)/6.0;
        let shift=vec3<f32>(off/denom,(-axis-distance_field.yz)/(denom*denom));
        out.gain=shore_zone_blend(out.gain,vec3<f32>(controls.z,0.0,0.0),w);
        out.spill=shore_zone_blend(out.spill,vec3<f32>(controls.w,0.0,0.0),w);
        out.shift=shore_zone_blend(out.shift,shift,w);
    }
    return out;
}

// Sparse 0.5 m chart of the route around grounded rock faces. Each 4 m tile
// contains a one-sample apron for continuous quadratic interpolation. Only a
// chart rebuild writes this texture tail. v42 fixtures end before its first row.
fn shore_corner_sample(terrain:texture_2d<f32>, area:vec4f, p:vec2f, level:f32)->mat3x3f {
    var result:mat3x3f;
    let size=textureDimensions(terrain);
    let data_row=65u+2u*size.x;
    if(size.y<=data_row || area.z<=0.0 || area.w<=0.0){return result;}
    let q=(p-area.xy)*(f32(size.x)/area.z);
    if(any(q<vec2f(0.0)) || any(q>=vec2f(f32(size.x)))){return result;}
    let cell=vec2i(floor(q));
    let tile=textureLoad(terrain,cell+vec2i(0,65+i32(size.x)),0);
    if(tile.x<1.0 || tile.y!=level){return result;}
    let fine=fract(q)*8.0;
    let i=vec2u(floor(fine));let f=fract(fine)-0.5;
    let wx=vec3f(0.5*(0.5-f.x)*(0.5-f.x),0.75-f.x*f.x,0.5*(0.5+f.x)*(0.5+f.x));
    let wy=vec3f(0.5*(0.5-f.y)*(0.5-f.y),0.75-f.y*f.y,0.5*(0.5+f.y)*(0.5+f.y));
    let scale=8.0*f32(size.x)/area.z;
    let gx=vec3f(f.x-0.5,-2.0*f.x,f.x+0.5)*scale;
    let gy=vec3f(f.y-0.5,-2.0*f.y,f.y+0.5)*scale;
    var normal=vec2f(0.);
    let first=u32(tile.x)-1u+i.y*10u+i.x;
    for(var y=0u;y<3u;y++){for(var x=0u;x<3u;x++){
        let k=first+y*10u+x;
        let v=textureLoad(terrain,vec2i(i32(k%size.x),i32(data_row+k/size.x)),0);
        let basis=area.w*vec3f(wx[x]*wy[y],gx[x]*wy[y],wx[x]*gy[y]);
        result[0]+=basis*v.x;result[1]+=basis*v.y;
        normal+=basis.x*v.zw;
    }}
    let length_n=length(normal);
    result[2]=vec3f(length_n,normal/max(length_n,0.00001));
    return result;
}

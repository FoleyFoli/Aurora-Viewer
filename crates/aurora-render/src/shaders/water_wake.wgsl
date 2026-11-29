// Swept body segments are rasterized into their avatar or vessel atlas strip.
// Cost follows the area touched by a wake, with no per-surface-pixel event loop.
struct Controls { area: vec4<f32>, previous: vec4<f32>, clock: vec4<f32>, counts: vec4<u32> };
struct Event { position: vec4<f32>, motion: vec4<f32>, params: vec4<f32> };
@group(0) @binding(0) var<uniform> fx: Controls;
@group(0) @binding(1) var<storage, read> events: array<Event>;
@group(0) @binding(2) var ground: texture_2d<f32>;
struct WakeOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec2<f32>,
    @location(1) @interpolate(flat) event: u32,
};
// Kind 10 stores its aft and forward root offsets as two signed 12-bit
// values in four-millimetre units. The bias reserves zero for box fallback.
struct VesselSheetShape {
    offsets: vec2<f32>,
    wet: vec2<bool>,
};
fn vessel_sheet_shape(encoded: f32) -> VesselSheetShape {
    let bits = u32(max(encoded - 1.0, 0.0));
    let halves = vec2<u32>(bits & 4095u, bits >> 12u);
    let steps = vec2<i32>(halves ^ vec2<u32>(2048u)) - vec2<i32>(2048);
    // A confirmed dry endpoint uses the reserved -2048 code. An unknown
    // section uses the complete box fallback (encoded zero, both ends wet).
    let wet = steps != vec2<i32>(-2048);
    return VesselSheetShape(select(vec2<f32>(0.0), vec2<f32>(steps) * 0.004, wet), wet);
}
fn vessel_root_shift(ends: vec2<f32>, u: f32) -> f32 {
    return select(ends.x, ends.y, u >= 0.0) * min(abs(u), 1.0);
}
@vertex
fn vs_wake(@builtin(vertex_index) vertex:u32, @builtin(instance_index) instance:u32)->WakeOut {
    let e=events[instance];
    let corners=array<vec2<f32>,6>(vec2<f32>(-1.0,-1.0),vec2<f32>(1.0,-1.0),vec2<f32>(-1.0,1.0),
        vec2<f32>(-1.0,1.0),vec2<f32>(1.0,-1.0),vec2<f32>(1.0,1.0));
    if(e.params.y==2.0 && (fx.counts.z & 2048u)!=0u){
        // FFT proximity is already in the coarse strip. Do not shade large
        // stationary bounding boxes into the separate motion-film strip.
        var clipped:WakeOut;clipped.clip=vec4f(2.,2.,0.,1.);return clipped;
    }
    let speed=max(length(e.motion.xy),0.01);
    let direction=e.motion.xy/speed;
    let age=max(fx.clock.x-e.position.w,0.0);
    if(e.params.y==12.0) {
        // Finite post scattering occupies only the fine atlas. Its upper
        // travel bound includes the anti-aliased trailing trough.
        let texel=32.0/(fx.area.w*fx.area.z);
        let padding=min(e.motion.z*age,2.0)+0.50+texel;
        let offset=corners[vertex]*(e.params.xw+vec2f(padding));
        let p=e.position.xy+direction*offset.x+vec2f(-direction.y,direction.x)*offset.y;
        var out:WakeOut;out.world=p;out.event=instance;
        out.clip=vec4f((p-fx.clock.zw)/32.0*vec2f(2.,-2.)+vec2f(-1.,1.),0.,1.);
        if(age>=2.0){out.clip=vec4f(2.,2.,0.,1.);}
        return out;
    }
    if(e.params.y==10.0 || e.params.y==11.0) {
        let texel=1.0/fx.area.w;
        let live=e.params.y==10.0;
        let half_span=select(0.5*e.params.w,clamp(0.28*e.params.w,0.24,1.6),live);
        let radius=clamp(0.48*e.params.x,0.16,0.80);
        var lateral_pad=0.0;
        if(live) {
            let ends=abs(vessel_sheet_shape(e.position.z).offsets);
            lateral_pad=max(ends.x,ends.y);
        }
        let bounds=vec2<f32>(half_span+2.4*(radius+texel),2.8*(radius+texel)+lateral_pad);
        let offset=corners[vertex]*bounds;
        let p=e.position.xy+direction*offset.x+vec2<f32>(-direction.y,direction.x)*offset.y;
        var out:WakeOut;out.world=p;out.event=instance;
        out.clip=vec4<f32>(((p-fx.area.xy)/fx.area.z)*vec2<f32>(2.0,-2.0)+vec2<f32>(-1.,1.),0.,1.);
        if((fx.counts.z&196608u)!=196608u || age>=0.85){out.clip=vec4<f32>(2.,2.,0.,1.);}
        return out;
    }
    if(e.params.y==9.0) {
        let beam=clamp(e.params.x,0.35,7.0);
        let half_length=clamp(e.motion.z,0.6,18.0);
        let spread=min(0.35*speed,0.65*sqrt(9.81*beam));
        let sigma=max(0.7*e.params.w,0.65*beam);
        // Bound both the bow and stern kernels and the oldest contributing
        // part of this segment. An interval stays in world space after birth.
        let oldest=min(age+(3.0*sigma+0.5*e.params.w)/speed,7.0);
        let local=corners[vertex]*vec2<f32>(half_length+3.0*sigma,
            beam+oldest*spread+3.0*(0.6*beam+oldest*0.19)+2.0/fx.area.w);
        let p=e.position.xy+direction*(local.x-e.params.w*0.5)+vec2<f32>(-direction.y,direction.x)*local.y;
        let uv=(p-fx.area.xy)/fx.area.z;
        var vessel:WakeOut;vessel.world=p;vessel.event=instance;
        vessel.clip=vec4<f32>(uv*vec2<f32>(2.0,-2.0)+vec2<f32>(-1.0,1.0),0.0,1.0);
        if(age>=7.0 || speed<=0.01 || e.params.w<=0.0){vessel.clip=vec4<f32>(2.0,2.0,0.0,1.0);}
        return vessel;
    }
    let width=clamp(e.params.x,0.035,0.45);
    let sigma=max(e.params.w*0.7,0.25);
    // The back of the longitudinal reconstruction kernel is older than its
    // endpoint. Bound those spreading shoulders too, avoiding cut-off crests.
    let oldest=min(age+(sigma*3.0+e.params.w*0.5)/speed,2.0);
    let side=32.0/(fx.area.w*fx.area.z)+width+oldest*(0.4+sqrt(width*9.81)*0.15)+3.0*(width*0.55+oldest*0.09);
    let local=corners[vertex]*vec2<f32>(sigma*3.0,side);
    var p=e.position.xy-direction*e.params.w*0.5+direction*local.x+vec2<f32>(-direction.y,direction.x)*local.y;
    if(e.params.y==8.0) {
        let ring=width+age*(0.55+e.motion.w*0.5);
        p=e.position.xy+corners[vertex]*(ring+3.0*(width*0.55+age*0.09)+32.0/(fx.area.w*fx.area.z));
    }
    if(e.params.y==2.0) {
        let axis=normalize(e.motion.xy+vec2<f32>(0.00001,0.0));
        let local=corners[vertex]*(e.params.xw+vec2<f32>(0.65));
        p=e.position.xy+axis*local.x+vec2<f32>(-axis.y,axis.x)*local.y;
    }
    let origin=fx.clock.zw;
    let uv=(p-origin)/32.0;
    var out:WakeOut;out.world=p;out.event=instance;
    out.clip=vec4<f32>(uv*vec2<f32>(2.0,-2.0)+vec2<f32>(-1.0,1.0),0.0,1.0);
    if(select((e.params.y!=4.0 && e.params.y!=8.0) || (e.params.y==4.0 && e.params.w<=0.0) || age>=2.0 || (fx.counts.z & 16u)==0u, (fx.counts.z & 4u)==0u, e.params.y==2.0)){out.clip=vec4<f32>(2.0,2.0,0.0,1.0);}
    return out;
}
fn wake_bed(p:vec2<f32>)->vec2<f32> {
    let cell=clamp((p-fx.area.xy)/fx.area.z*64.0-0.5,vec2<f32>(0.0),vec2<f32>(63.0));
    let i=vec2<i32>(floor(cell));let j=min(i+vec2<i32>(1),vec2<i32>(63));let f=fract(cell);
    return mix(mix(textureLoad(ground,i,0).xy,textureLoad(ground,vec2<i32>(j.x,i.y),0).xy,f.x),
        mix(textureLoad(ground,vec2<i32>(i.x,j.y),0).xy,textureLoad(ground,j,0).xy,f.x),f.y);
}
// A narrow band of the deep-water wake generated by a translating hull.
// In the hull frame omega = U*kx. Combining this with omega^2 = g*|k|
// fixes kx for each lateral wavenumber ky. Packets travel on the relative
// group-velocity ray; crests travel through those packets at phase speed.
// Returns height, lateral derivative and time-since-passage derivative.
fn vessel_divergent_band(across:f32,age:f32,speed:f32,ky:f32,launch:f32,
                         width:f32,width_rate:f32,texel:f32,source_phase:f32)->vec3<f32> {
    let g_over_u2=9.81/(speed*speed);
    let kx=sqrt(0.5*g_over_u2*(g_over_u2+sqrt(g_over_u2*g_over_u2+4.0*ky*ky)));
    let spread=speed*kx*ky/(kx*kx+2.0*ky*ky);
    let sides=vec2<f32>(1.0,-1.0);
    let lateral=sides*across-vec2<f32>(launch);
    let q=(lateral-vec2<f32>(spread*age))/width;
    let phase=vec2<f32>(kx*speed*age+source_phase)-ky*lateral;
    let crest=cos(phase);
    let phase_grad=sin(phase);
    // Gaussian approximation to the chart's box footprint. Fade the
    // unresolved carrier before Nyquist, especially for small slow hulls.
    let k_texel=length(vec2<f32>(kx,ky))*texel;
    let band_gain=exp(-k_texel*k_texel/24.0)*(1.0-smoothstep(1.8,3.141593,k_texel));
    let envelope=exp(-q*q)*band_gain;
    let h=envelope*crest;
    let grad=-2.0*q*h/width;
    let lateral_grad=sides*(grad+ky*envelope*phase_grad);
    let age_grad=-grad*(vec2<f32>(spread)+q*width_rate)-kx*speed*envelope*phase_grad;
    return vec3<f32>(h.x+h.y,lateral_grad.x+lateral_grad.y,age_grad.x+age_grad.y);
}

// A swept interval injects a pair of dispersing shoulders at the bow and a
// smaller trough/transverse train at the stern. This finite-length, deep-water
// approximation uses speed/beam to set the divergence, not an attached V decal.
// Each packet returns height and its two partial derivatives in the course
// frame, plus deposited foam thickness. Analytic slopes avoid raster-quad steps.
fn vessel_packet(along:f32, across:f32, edge_age:f32, e:Event, stern:bool)->vec4<f32> {
    let beam=clamp(e.params.x,0.35,7.0);
    let speed=max(length(e.motion.xy),0.01);
    let texel=1.0/fx.area.w;
    let sigma2=pow(max(0.70*e.params.w,0.65*beam),2.0)+texel*texel/6.0;
    let weight=exp(-along*along/sigma2)*e.params.w/sqrt(3.141593*sigma2);
    let elapsed=edge_age+(0.5*e.params.w-along)/speed;
    let age=max(0.0,elapsed);
    let spread=min(speed*0.35,0.65*sqrt(9.81*beam));
    let center=select(0.28,0.74,stern)*beam+spread*age;
    let raw_width=0.44*beam+0.14*age;
    // The narrow signed wavelet has two inflections on each side. Band-limit
    // this carrier to the chart lattice before deriving its optical gradients.
    let width=sqrt(raw_width*raw_width+texel*texel);
    let width_rate=0.14*raw_width/width;
    // Signed shoulders make the wave and its slope continuous at the keel.
    let q=(across+vec2<f32>(-center,center))/width;
    let q2=q*q;
    let gaussian=exp(-q2);
    let shoulders=(vec2<f32>(1.0)-2.0*q2)*gaussian;
    let derivative=(4.0*q2-6.0)*q*gaussian;
    // For a steady course, distance astern is speed*age. Deep-water
    // transverse waves have k=g/speed². Limit the carrier frequency for
    // short hulls and slow boats on the finite-resolution stamp lattice.
    let frequency=min(9.81/speed,sqrt(9.81/max(1.1*beam,0.8)));
    let develop_t=clamp((age-0.20)/1.4,0.0,1.0);
    let develop=develop_t*develop_t*(3.0-2.0*develop_t);
    let sides=vec2<f32>(1.0,-1.0);
    let dq_dt=(-spread*sides-q*width_rate)/width;
    let attached=vec3<f32>(shoulders.x+shoulders.y,(derivative.x+derivative.y)/width,dot(derivative,dq_dt));
    // Immediately next to the hull keep its pressure shoulder. After that
    // the two beam-scale bands have different rays and crest speeds. Their
    // signed crests overlap or cancel instead of leaving an elevated rail.
    let launch=select(0.28,0.74,stern)*beam;
    let interval=clamp(0.32+0.9*beam/speed,0.45,1.4);
    let t=clamp((age-0.12)/interval,0.0,1.0);
    let free=t*t*(3.0-2.0*t);
    var wave=attached;
    if(t>0.0){
        let packet_width_raw=0.58*beam+0.17*age;
        let packet_width=sqrt(packet_width_raw*packet_width_raw+texel*texel);
        let width_growth=0.17*packet_width_raw/packet_width;
        // Put the short response in quadrature with the long pressure wave.
        // It launches on a rising zero crossing; coincident negative lobes
        // would carve a continuous trough just inside the outer shoulders.
        let long_wave=vessel_divergent_band(across,age,speed,0.95/beam,launch,packet_width,width_growth,texel,0.0);
        let short_wave=vessel_divergent_band(across,age,speed,2.05/beam,launch,packet_width,width_growth,texel,-1.5707963);
        let grouped=0.67*long_wave+0.42*short_wave;
        wave=mix(attached,grouped,free);
        wave.z+=(grouped.x-attached.x)*(6.0*t*(1.0-t)/interval);
    }
    var shape=wave.x;
    var cross_slope=wave.y;
    var age_slope=wave.z;
    var transverse=0.0;
    if(stern) {
        // Curved transverse crests grow across the inside of the V. Their
        // shoulders meet the divergent waves instead of ending at the keel.
        let core_spread=0.16+0.64*spread;
        let core_width=0.85*beam+core_spread*age;
        let c=across/core_width;
        let c2=c*c;
        // The transom excites shorter waves on the scale of the immersed
        // beam as well as the gravity waves on the two outer shoulders.
        let transom_frequency=sqrt(9.81/max(0.80*beam,0.6));
        let theta=age*transom_frequency-0.85*c2;
        let envelope=exp(-0.36*age-c2);
        transverse=-cos(theta)*envelope;
        let sin_part=sin(theta)*envelope;
        let core_rate=sin_part*(transom_frequency+1.70*c2*core_spread/core_width)
            +transverse*(-0.36+2.0*c2*core_spread/core_width);
        shape=0.42*shape+0.57*transverse;
        age_slope=0.42*age_slope+0.57*core_rate;
        cross_slope=0.42*cross_slope-0.57*c*(1.70*sin_part+2.0*transverse)/core_width;
    }
    let tail=clamp((age-4.5)/2.5,0.0,1.0);
    let decay=exp(-0.22*age);
    let life=decay*(1.0-tail*tail*(3.0-2.0*tail));
    let life_rate=-0.22*life-decay*6.0*tail*(1.0-tail)/2.5;
    let height=weight*life*shape;
    let ds=-2.0*along*height/sigma2
           +weight*(life_rate*shape+life*age_slope)*select(0.0,-1.0/speed,elapsed>0.0);
    // Deposit optical thickness where this particular hull interval passed.
    // Unit-integral longitudinal weights make consecutive short intervals join
    // without brighter seams when movement updates arrive more frequently.
    var foam=0.0;
    if ((fx.counts.z & 196608u)==196608u) { // active hull field + boat wake foam
        let froude=speed/sqrt(9.81*2.0*clamp(e.motion.z,0.6,18.0));
        let drive=smoothstep(0.50,3.5,speed)*smoothstep(0.065,0.38,froude);
        if (stern) {
            // Old wash broadens and thins. Use the time this water was disturbed
            // for the eddy phase so each patch stays on the boat's original course.
            let release=fx.clock.x-age;
            let eddy=sin(release*2.7+0.95*sin(release*1.15));
            let breakup=smoothstep(0.35,2.55,age);
            let pulse=smoothstep(-0.65,0.80,eddy);
            // The turbulent core starts continuous. Older eddies leave thinner
            // necks and gaps, while denser remnants keep spreading outwards.
            let spread_width=0.60*beam+age*(0.16+0.08*beam);
            let raw=spread_width*mix(1.0,0.52+0.54*pulse,breakup);
            let width=sqrt(raw*raw+texel*texel/6.0);
            let offset=eddy*min(0.36*beam,0.44)*smoothstep(0.0,1.6,age);
            let x=(across-offset)/width;
            let footprint=(0.60*beam/spread_width)*(raw/width);
            let patches=mix(0.90+0.12*eddy,0.12+1.02*pulse,breakup);
            // The receding prop wash opens behind each breaker. Leave clear
            // gaps between curled crests so the underlying swell can reflect.
            let core=2.65*exp(-x*x-0.36*age)*footprint*patches;
            let breaking=smoothstep(0.065,0.43,transverse);
            foam=drive*weight*(core*(1.0-0.35*breakup)+0.42*breaking*develop*exp(-0.4*age));
        } else {
            // Fast, steep shoulders occasionally break close to the hull. Their
            // short film lifetime leaves the long divergent wave reflective.
            let steep=smoothstep(0.25,0.67,froude);
            // Foam deposition uses the existing short-lived bow breaking source.
            let phase=vec2<f32>(2.35*frequency*age)+0.95*sides*q;
            let carrier=vec2<f32>(1.0)-develop*(vec2<f32>(0.46)-0.42*cos(phase));
            let ridge=dot(exp(-2.0*q2),carrier*carrier);
            foam=0.85*drive*steep*weight*ridge*exp(-1.05*age)*(1.0-smoothstep(0.8,2.0,age));
        }
        foam*=1.0-smoothstep(4.5,7.0,age);
    }
    return vec4<f32>(height,ds,weight*life*cross_slope,foam);
}

fn vessel_wave_stamp(p:vec2<f32>,e:Event)->vec4<f32> {
    let course=normalize(e.motion.xy);
    let lateral=vec2<f32>(-course.y,course.x);
    let texel=1.0/fx.area.w;
    let delta=p-e.position.xy+course*(0.5*e.params.w);
    let along=dot(delta,course);
    let across=dot(delta,lateral);
    let half=clamp(e.motion.z,0.6,18.0);
    let age=max(fx.clock.x-e.position.w,0.0);
    let packet=vessel_packet(along-0.88*half,across,age,e,false)
              +vessel_packet(along+0.82*half,across,age,e,true);
    let bed=wake_bed(p);
    let clearance=e.params.z-bed.x;
    let wet=smoothstep(0.0,0.60,clearance)*(1.0-smoothstep(0.05,0.2,abs(bed.y-e.params.z)));
    let edge=min(p-fx.area.xy,fx.area.xy+vec2<f32>(fx.area.z)-p);
    let taper=smoothstep(texel,1.0+2.0*texel,min(edge.x,edge.y));
    let amplitude=clamp(e.motion.w,0.0,min(0.40,max(clearance*0.2,0.0)))*wet*taper;
    let gradient=(course*packet.y+lateral*packet.z)*amplitude
                 +packet.x*vec2<f32>(dpdx(amplitude),dpdy(amplitude))*fx.area.w;
    return vec4<f32>(gradient,packet.x*amplitude,packet.w*wet*taper);
}

// Optical depth of the breaking face and the water under its landing spot.
// A Gaussian chart footprint conserves the mass of a narrow strip on Low.
// Displacement and its gradients continue to come from the v33 hull solution.
fn breaker_air(p:vec2<f32>,e:Event)->f32 {
    let texel=1.0/fx.area.w;
    let direction=normalize(e.motion.xy);
    let d=p-e.position.xy;
    let along=dot(d,direction);
    let across=dot(d,vec2<f32>(-direction.y,direction.x))*e.motion.z;
    let strength=clamp(e.motion.w,0.0,1.0);
    let reach=clamp(0.48*e.params.x,0.16,0.80)*(0.45+0.55*strength);
    // Reconstruct narrow deposits across at least one lattice interval.
    // Mass remains normalized as a landing crosses texel centers on Low.
    let min_width2=0.49*texel*texel;
    var foam=0.0;
    if(e.params.y==10.0) {
        // The face stretches from the wet chine towards the outboard landing.
        // An offset down the outer face interrupts its reflection while
        // individual holes in the surface film still expose clear water.
        let span=clamp(0.28*e.params.w,0.24,1.6);
        let w=0.12+0.36*reach;
        let wl2=max(w*w+texel*texel/6.0,min_width2);
        let shape=vessel_sheet_shape(e.position.z);
        let wet=select(vec2<f32>(0.0),vec2<f32>(1.0),shape.wet);
        let fraction=0.5*(wet.x+wet.y);
        // A partial sheet deposits along its measured half. If only the
        // center is wet, admit a compact center stamp without a raised sheet.
        let wet_span=select(min(w,span),span*fraction,any(shape.wet));
        let sl2=max(wet_span*wet_span+texel*texel/6.0,min_width2);
        let along_face=along+0.25*reach;
        let u=along_face-0.5*(wet.y-wet.x)*span;
        let v=across-vessel_root_shift(shape.offsets,along_face/span)-0.48*reach;
        foam=4.2*strength*wet_span*w*inverseSqrt(wl2*sl2)*exp(-u*u/sl2-v*v/wl2);
    } else {
        // Reconstruct the continuous water-space trail left by landing sheets,
        // including the short unfinished interval captured between updates.
        let age=max(fx.clock.x-e.position.w,0.);
        let elapsed=age/0.85;
        let width=0.14+0.40*reach+0.20*age;
        let w2=max(width*width+texel*texel/6.0,min_width2);
        let s2=max(pow(max(0.15,0.65*e.params.w),2.)+texel*texel/6.0,min_width2);
        let offset=across-0.22*age*strength;
        let fade=1.0-smoothstep(0.0,1.0,elapsed);
        foam=3.3*strength*fade*(0.14+0.40*reach)*e.params.w*inverseSqrt(3.141593*s2*w2)
             *exp(-along*along/s2-offset*offset/w2);
    }
    let bed=wake_bed(p);
    let wet=smoothstep(0.0,0.60,e.params.z-bed.x)*(1.0-smoothstep(0.05,0.20,abs(e.params.z-bed.y)));
    let edge=min(p-fx.area.xy,fx.area.xy+vec2<f32>(fx.area.z)-p);
    return foam*wet*smoothstep(texel,1.0+2.0*texel,min(edge.x,edge.y));
}

@fragment
fn fs_wake(in:WakeOut)->@location(0) vec4<f32> {
    let e=events[in.event];
    if(e.params.y==10.0 || e.params.y==11.0){return vec4<f32>(0.,0.,0.,breaker_air(in.world,e));}
    if(e.params.y==9.0) {
        return vessel_wave_stamp(in.world,e);
    }
    if(e.params.y==12.0) {
        let axis=normalize(e.motion.xy);
        let side=vec2f(-axis.y,axis.x);
        let delta=in.world-e.position.xy;
        let ab=max(e.params.xw,vec2f(0.025));
        let p=vec2f(dot(delta,axis),dot(delta,side));
        let polar=p/ab;
        let unit=polar/max(length(polar),0.0001);
        let theta=acos(clamp(-unit.x,-1.,1.));
        // Distance from the upstream tip round either flank, then out
        // across open water. Integrate elliptical arc length by Simpson's
        // rule; a round piling reduces to the exact radius times angle.
        let mid=0.5*theta;
        let arc=theta/6.0*(ab.y+4.*length(ab*vec2f(sin(mid),cos(mid)))+length(ab*vec2f(sin(theta),cos(theta))));
        let texel=32.0/(fx.area.w*fx.area.z);
        let radial=dot(p-unit*ab,normalize(unit/ab+vec2f(0.000001,0.0)));
        let outside=max(radial,0.);
        let age=max(0.,fx.clock.x-e.position.w);
        let width=0.058+0.083*sqrt(ab.x*ab.y)+0.05*age;
        let filtered=sqrt(width*width+texel*texel/6.0);
        let t=(arc+outside-age*e.motion.z)/filtered;
        let pulse=(1.-2.*t*t)*exp(-t*t)*pow(width/filtered,3.);
        let start=smoothstep(0.,0.11,age);
        let life=(1.-smoothstep(1.30,2.,age))*exp(-0.62*age);
        // Very little energy returns directly against the incoming crest.
        // The two oblique shoulders open and fade before filling the lee.
        let oblique=0.13+0.87*abs(unit.y);
        let lateral=exp(-outside/(0.18+0.76*oblique));
        let cover=smoothstep(-max(0.025,texel),0.025,radial);
        let bed=wake_bed(in.world);
        let wet=smoothstep(0.0,0.16,e.params.z-bed.x)*(1.-smoothstep(0.02,0.10,abs(bed.y-e.params.z)));
        let h=e.motion.w*pulse*start*life*oblique*lateral*cover*wet;
        return vec4f(vec2f(dpdx(h),dpdy(h))/texel,h,0.);
    }
    var contact_coverage=0.0;
    if(e.params.y==2.0) {
        let bed=wake_bed(in.world);
        let wet=smoothstep(0.0,0.12,e.params.z-bed.x)*(1.0-smoothstep(0.05,0.2,abs(bed.y-e.params.z)));
        let axis=normalize(e.motion.xy+vec2<f32>(0.00001,0.0));
        let d=in.world-e.position.xy;
        let q=abs(vec2<f32>(dot(d,axis),dot(d,vec2<f32>(-axis.y,axis.x))))-e.params.xw;
        let edge=length(max(q,vec2<f32>(0.0)))+min(max(q.x,q.y),0.0);
        // Filtered coverage, not solver occupancy. Phantom proxies may foam
        // but never contribute height or a solid boundary.
        let texel=32.0/(fx.area.w*fx.area.z);
        let width=sqrt(0.12*0.12+texel*texel/6.0);
        let fft=(fx.counts.z & 2048u)!=0u;
        let coverage=exp(-pow(edge/width,2.0))*0.12/width;
        contact_coverage=coverage*wet*0.65;
        // The FFT coarse strip owns the proximity mask. On this fine strip
        // alpha is exclusively moving contact film, never static occupancy.
        if(fft){contact_coverage=0.0;}
    }
    let speed=max(length(e.motion.xy),0.01);
    let direction=e.motion.xy/speed;
    let delta=in.world-e.position.xy+direction*e.params.w*0.5;
    let along=dot(delta,direction);let across=dot(delta,vec2<f32>(-direction.y,direction.x));
    let age=max(fx.clock.x-e.position.w+(e.params.w*0.5-along)/speed,0.0);
    let width=clamp(e.params.x,0.035,0.45);
    let sigma=max(e.params.w*0.7,0.25);
    // Unit integral along the path: changing frame rate/emission spacing cannot
    // pile up a taller wall of water. Neighbouring intervals reconstruct a ribbon.
    let weight=exp(-pow(along/sigma,2.0))*e.params.w/(sigma*1.772454);
    let bed=wake_bed(in.world);
    let wet=smoothstep(-0.02,0.25,e.params.z-bed.x)*(1.0-smoothstep(0.05,0.2,abs(bed.y-e.params.z)));
    let strength=e.motion.w*exp(-max(e.params.z-e.position.z,0.0)*1.8);
    // Smooth per-event displacement response in metres, bounded by footprint
    // and local depth. Overlapping events still add; this is not a global cap.
    // Strikes override height below; foam retains the original strength law.
    let cap=min(0.04,min(width*0.30,max(e.params.z-bed.x,0.0)*0.15));
    let response=cap*(1.0-exp(-strength*4.0/max(cap,0.000001)));
    let amplitude=response*smoothstep(0.12,0.6,speed)*wet;
    let spread=0.4+sqrt(width*9.81)*0.15;
    let shoulder=width+age*spread;
    let texel_width=32.0/(fx.area.w*fx.area.z);
    let raw_ridge=width*0.55+age*0.09;
    // Gaussian convolution with a pixel box variance. Preserve transverse
    // integrals as thin limbs move between texels instead of inflating radii.
    let ridge_width=sqrt(raw_ridge*raw_ridge+texel_width*texel_width/6.0);
    let ridge_energy=raw_ridge/ridge_width;
    let raw_core=width+age*0.18;
    let core_width=sqrt(raw_core*raw_core+texel_width*texel_width/6.0);
    let x=(abs(across)-shoulder)/ridge_width;
    let core=exp(-pow(across/core_width,2.0))*exp(-age*1.5)*raw_core/core_width;
    let ridge=exp(-x*x)*(1.0-0.275*(1.0-ridge_energy*ridge_energy)-0.55*ridge_energy*ridge_energy*x*x)*exp(-age*0.85)*ridge_energy;
    let train_width=sqrt(pow(raw_ridge*0.75,2.0)+texel_width*texel_width/6.0);
    let train_energy=raw_ridge*0.75/train_width;
    let trailing=(abs(across)-shoulder*0.58)/train_width;
    let train=exp(-trailing*trailing)*(1.0-2.0*trailing*trailing)*pow(train_energy,3.0)*0.18*smoothstep(0.15,0.65,age);
    let fade=1.0-smoothstep(1.3,2.0,age);
    var height=(ridge*0.85-core+train)*weight*amplitude*fade;
    let foam_width=sqrt(raw_ridge*raw_ridge*0.5+texel_width*texel_width/6.0);
    var foam=exp(-pow((abs(across)-shoulder)/foam_width,2.0))*raw_ridge/(1.414214*foam_width)*weight*strength*smoothstep(0.15,0.7,speed)*exp(-age*1.7)*fade*wet;
    if(e.params.y==8.0) {
        let age=max(fx.clock.x-e.position.w,0.0);
        let radius=width+age*(0.55+e.motion.w*0.5);
        let raw=width*0.55+age*0.09;
        let filtered=sqrt(raw*raw+texel_width*texel_width/6.0);
        let energy=raw/filtered;
        let q=(length(in.world-e.position.xy)-radius)/filtered;
        let pulse=(1.0-2.0*q*q)*exp(-q*q)*pow(energy,3.0);
        let fade=(1.0-smoothstep(1.1,1.8,age))*exp(-age*1.7);
        let footfall=e.params.w>0.5;
        height=pulse*strength*select(0.14,0.065,footfall)*fade*wet;
        // Foam's unfiltered Gaussian is narrower than the height pulse. Add
        // the full pixel variance to that Gaussian, not to the height width.
        let ring_foam_width=sqrt(raw*raw*0.5+texel_width*texel_width/6.0);
        let foam_q=(length(in.world-e.position.xy)-radius)/ring_foam_width;
        foam=exp(-foam_q*foam_q)*raw/(1.414214*ring_foam_width)*strength*select(1.0,0.65,footfall)*exp(-age*2.5)*fade*wet;
    }
    // The atlas viewport maps increasing world X/Y to increasing pixel X/Y.
    let texel=32.0/(fx.area.w*fx.area.z);
    let gradient=vec2<f32>(dpdx(height),dpdy(height))/max(texel,0.001);
    foam*=select(0.0,1.0,(fx.counts.z & 4u)!=0u);
    return select(vec4<f32>(gradient,height,foam),vec4<f32>(0.0,0.0,0.0,contact_coverage),e.params.y==2.0);
}

// Read the just-rasterized vessel height once for all real-eye fog and
// air/water classifications. The camera is always inside its regional chart.
struct QueryControls {
    area:vec4<f32>, previous:vec4<f32>, clock:vec4<f32>, counts:vec4<u32>,
    caustic_area:vec4<f32>, caustic_center:vec4<f32>,
    wave_frame:array<vec4f,4>, ocean_compare:vec4f, camera_wake:vec4f,
};
@group(0) @binding(3) var<uniform> query:QueryControls;
@group(0) @binding(4) var query_field:texture_2d<f32>;
@group(0) @binding(5) var<storage,read_write> camera_height:f32;
fn camera_atlas_value(uv:vec2f,row:i32)->vec4f {
    let side=i32(textureDimensions(query_field).x);
    let point=clamp(uv*f32(side)-0.5,vec2f(0.0),vec2f(f32(side-1)));
    let i=vec2i(floor(point));let j=min(i+1,vec2i(side-1));let f=fract(point);
    let base=vec2i(0,row*side);
    return mix(mix(textureLoad(query_field,base+i,0),textureLoad(query_field,base+vec2i(j.x,i.y),0),f.x),
               mix(textureLoad(query_field,base+vec2i(i.x,j.y),0),textureLoad(query_field,base+j,0),f.x),f.y);
}
@compute @workgroup_size(1)
fn query_vessel_height() {
    let eye=query.caustic_center.xy;
    let uv=(eye-query.area.xy)/query.area.z;
    var hull=0.0;
    if((query.counts.z&65536u)!=0u){hull=camera_atlas_value(uv,2).z;}
    var local=0.0;
    if((query.counts.z&1048576u)!=0u){local=camera_atlas_value((eye-query.clock.zw)/32.0,1).z;}
    if((query.counts.z&2097152u)!=0u){local+=camera_atlas_value(uv,0).x*query.camera_wake.y;}
    camera_height=hull/(1.0+abs(hull)/0.45)+local/(1.0+abs(local)/0.16);
}

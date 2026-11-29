struct Family { rotations:vec4<f32>, state:vec4<f32> };
struct Params { macro_wave:Family, micro_wave:Family, controls:vec4<f32> };
@group(0) @binding(0) var<uniform> params:Params;
@group(0) @binding(1) var<storage,read> source:array<vec4<f32>>;
@group(0) @binding(2) var<storage,read_write> destination:array<vec4<f32>>;
const N=128u;
const SIZE=16384u;
fn multiply(a:vec2<f32>,b:vec2<f32>)->vec2<f32>{return vec2<f32>(a.x*b.x-a.y*b.y,a.x*b.y+a.y*b.x);}
// The sign of the coefficient selects its conjugate on this half of the FFT.
fn travelling(c:vec2<f32>,omega_time:f32,strength:f32)->vec2<f32>{
    let phase=c.y-omega_time;
    let rotation=normalize(vec2<f32>(cos(phase),sin(phase)));
    return vec2<f32>(rotation.x,rotation.y*sign(c.x))*abs(c.x)*0.5*16384.0*strength;
}
// Negative, bounded family clocks use the live shared 4096 s harmonic period.
fn spectral_time_phase(omega:f32,clock:f32)->f32{
    if(clock>=0.0){return omega*clock;}
    let t=-clock-1.0;
    let centered=select(t,t-4096.0,t>2048.0);
    let harmonic=floor(omega*(4096.0/6.283185307179586)+0.5);
    return fract((centered/4096.0)*harmonic)*6.283185307179586;
}
@compute @workgroup_size(8,8)
fn evolve(@builtin(global_invocation_id) id:vec3<u32>) {
    if(id.x>=N || id.y>=N){return;}
    let index=id.y*N+id.x;
    let base=(id.z*SIZE+index)*2u;
    let mode=source[base];
    let coefficients=source[base+1u];
    var family=params.macro_wave;
    if(id.z>0u){family=params.micro_wave;}
    let scale=select(params.controls.x,1.0,id.z>0u);
    let k=mode.xy/scale;
    let omega_time=spectral_time_phase(sqrt(9.81*length(k)),family.state.x);
    let weight=smoothstep(0.0,0.2,family.state.w-mode.z);
    var h=vec2<f32>(0.0);
    if(weight<1.0 && coefficients.x!=0.0){h=travelling(coefficients.xy,omega_time,family.state.y)*(1.0-weight);}
    if(weight>0.0 && coefficients.z!=0.0){h+=travelling(coefficients.zw,omega_time,family.state.y)*weight;}
    // Fine ripples have one appended height field. Their derivatives are
    // optical only; no extra horizontal chop or displaced waterline.
    if(id.z==2u){destination[6u*SIZE+index]=vec4<f32>(h,0.0,0.0);return;}
    var direction=vec2<f32>(0.0);
    if(length(k)>0.0){direction=normalize(k);}
    let dx=multiply(h,vec2<f32>(0.0,direction.x))*params.controls.y*0.65;
    let dy=multiply(h,vec2<f32>(0.0,direction.y))*params.controls.y*0.65;
    // Unrenormalized 2–6m subset in unused complex lanes.
    let long_detail=id.z==1u && length(k)<=3.14159265359;
    destination[(id.z*3u)*SIZE+index]=vec4<f32>(h,select(vec2<f32>(0.0),h,long_detail));
    destination[(id.z*3u+1u)*SIZE+index]=vec4<f32>(dx,select(vec2<f32>(0.0),dx,long_detail));
    destination[(id.z*3u+2u)*SIZE+index]=vec4<f32>(dy,select(vec2<f32>(0.0),dy,long_detail));
}
// Half-circle roots of unity. Build them once per row/column group, with
// exact quadrant symmetry. Backend-native sin/cos approximations can violate
// the conjugacy of otherwise real fields at oblique angles.
var<workgroup> roots:array<vec2<f32>,64>;
fn unit_root(index:u32)->vec2<f32>{
    let quarter=min(index,64u-index);
    let octant=min(quarter,32u-quarter);
    let x=f32(octant)*0.04908738521234052;
    let x2=x*x;
    let s=x*(1.0+x2*(-0.1666666666667+x2*(0.00833333333333+x2*(-0.000198412698413+x2*0.0000027557319224))));
    let c=1.0+x2*(-0.5+x2*(0.0416666666667+x2*(-0.00138888888889+x2*(0.0000248015873016-x2*0.00000027557319224))));
    let pair=select(vec2<f32>(c,s),vec2<f32>(s,c),quarter>16u);
    return vec2<f32>(select(pair.x,-pair.x,index>32u),pair.y);
}
var<workgroup> scratch:array<vec4<f32>,128>;
fn transform(lane:u32,line:u32,field:u32,column:bool) {
    if(lane<64u){roots[lane]=unit_root(lane);}
    let reverse=reverseBits(lane)>>25u;
    var index=line*N+reverse;
    if(column){index=reverse*N+line;}
    scratch[lane]=source[field*SIZE+index];
    workgroupBarrier();
    for(var size=2u;size<=N;size*=2u){
        let half=size/2u;
        let base=(lane/size)*size;
        let j=lane%half;
        let a=scratch[base+j];
        let v=scratch[base+j+half];
        let twiddle=roots[j*(N/size)];
        let b=vec4<f32>(multiply(v.xy,twiddle),multiply(v.zw,twiddle));
        workgroupBarrier();
        scratch[lane]=select(a+b,a-b,(lane%size)>=half);
        workgroupBarrier();
    }
    var index_out=line*N+lane;
    if(column){index_out=lane*N+line;}
    destination[field*SIZE+index_out]=scratch[lane]/128.0;
}
@compute @workgroup_size(128)
fn rows(@builtin(local_invocation_index) lane:u32,@builtin(workgroup_id) group:vec3<u32>){transform(lane,group.x,group.y,false);}
@compute @workgroup_size(128)
fn columns(@builtin(local_invocation_index) lane:u32,@builtin(workgroup_id) group:vec3<u32>){transform(lane,group.x,group.y,true);}

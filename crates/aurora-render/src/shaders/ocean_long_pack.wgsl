// Separate pointwise pack AFTER unchanged historical evolve, BEFORE existing
// rows/columns FFT. Keeps all old XY and micro bits; no additional FFT/buffer.
struct Family { rotations:vec4<f32>,state:vec4<f32> }
struct Params { macro_wave:Family,micro_wave:Family,controls:vec4<f32> }
@group(0) @binding(0) var<uniform> params:Params;
@group(0) @binding(1) var<storage,read_write> field:array<vec4<f32>>;
@compute @workgroup_size(8,8) fn main(@builtin(global_invocation_id) id:vec3<u32>){
 if(id.x>=128u || id.y>=128u){return;}
 let n=vec2<f32>(select(f32(id.x)-128.0,f32(id.x),id.x<64u),select(f32(id.y)-128.0,f32(id.y),id.y<64u));
 let k=n*(6.28318530718/256.0)/params.controls.x;
 let wavelength=6.28318530718/max(length(k),0.000001);
 let weight=smoothstep(24.0,40.0,wavelength);
 let i=id.y*128u+id.x;
 for(var component=0u;component<3u;component++){
  let j=i+component*16384u;let v=field[j];field[j]=vec4<f32>(v.xy,v.xy*weight);
 }
}

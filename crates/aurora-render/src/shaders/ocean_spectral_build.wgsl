// Optical mip fields reconstructed from the periodic FFT lattice.
struct Params { wave:array<vec4<f32>,4>, controls:vec4<f32> };
@group(0) @binding(0) var<storage,read> field:array<vec4<f32>>;
@group(0) @binding(1) var<uniform> params:Params;
@group(0) @binding(2) var output:texture_storage_2d_array<rgba16float,write>;
@group(0) @binding(3) var input:texture_2d_array<f32>;
fn texel(c:vec2<i32>)->vec3<f32>{let p=(c%128+128)%128;let i=u32(p.y*128+p.x);return vec3<f32>(field[i+16384u].x,field[i+32768u].x,field[i].x);}
@compute @workgroup_size(8,8,1)
fn base(@builtin(global_invocation_id) id:vec3<u32>){
 if(any(id.xy>=vec2<u32>(128u))){return;}
 // Native integer lattice: spline weights at t=0; texture centres at i+.5.
 let w=vec3<f32>(1.0,4.0,1.0)/6.0;let g=vec3<f32>(-0.5,0.0,0.5);
 let layers=textureNumLayers(output);
 if(layers==5u){
  var d=vec3<f32>(0.0);var dx=d;var dy=d;
  let scale=0.5/params.controls.x;
  for(var y=0u;y<3u;y++){for(var x=0u;x<3u;x++){
   let v=texel(vec2<i32>(id.xy)+vec2<i32>(i32(x)-1,i32(y)-1));
   d+=v*w[x]*w[y];dx+=v*g[x]*w[y]*scale;dy+=v*w[x]*g[y]*scale;
  }}
  // Mip generation preserves this raw second moment along with the mean slope.
  textureStore(output,vec2<i32>(id.xy),0,vec4<f32>(d,dx.z*dx.z+dy.z*dy.z));
  textureStore(output,vec2<i32>(id.xy),1,vec4<f32>(dx,0.0));
  textureStore(output,vec2<i32>(id.xy),2,vec4<f32>(dy,0.0));
 }
 // The micro FFT tile spans 32 metres (four texels/m). Scale the slopes
 // before squaring so small second moments survive half-float mip storage.
 var slope=vec2<f32>(0.0);
 for(var y=0u;y<3u;y++){for(var x=0u;x<3u;x++){
  let cell=(vec2<i32>(id.xy)+vec2<i32>(i32(x)-1,i32(y)-1)+128)%128;
  let height=field[49152u+u32(cell.y*128+cell.x)].x;
  slope+=height*vec2<f32>(g[x]*w[y],w[x]*g[y]);
 }}
 slope*=4.0*16.0;
 textureStore(output,vec2<i32>(id.xy),i32(layers)-2,vec4<f32>(slope,dot(slope,slope),0.0));
 // The 2 m fine field is height-only and never drives geometric chop. Keep
 // its slope moments separate: it has a different pixel footprint and no
 // artistic sixfold short-wave gain. The first four layers retain their data.
 var fine=vec2<f32>(0.0);
 for(var y=0u;y<3u;y++){for(var x=0u;x<3u;x++){
  let cell=(vec2<i32>(id.xy)+vec2<i32>(i32(x)-1,i32(y)-1)+128)%128;
  let height=field[98304u+u32(cell.y*128+cell.x)].x;
  fine+=height*vec2<f32>(g[x]*w[y],w[x]*g[y]);
 }}
 fine*=64.0*16.0;
 textureStore(output,vec2<i32>(id.xy),i32(layers)-1,vec4<f32>(fine,dot(fine,fine),0.0));
}
@compute @workgroup_size(8,8,1)
fn mip(@builtin(global_invocation_id) id:vec3<u32>){
 let size=textureDimensions(output);if(any(id.xy>=size)||id.z>=textureNumLayers(output)){return;}
 let c=vec2<i32>(id.xy*2u);let l=i32(id.z);
 let a=textureLoad(input,c,l,0)+textureLoad(input,c+vec2<i32>(1,0),l,0);
 let b=textureLoad(input,c+vec2<i32>(0,1),l,0)+textureLoad(input,c+vec2<i32>(1,1),l,0);
 textureStore(output,vec2<i32>(id.xy),l,(a+b)*0.25);
}

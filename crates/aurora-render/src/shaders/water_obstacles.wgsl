// Approximate oriented proxy footprints, not mesh-exact fluid boundaries.
struct Controls { area: vec4<f32>, previous: vec4<f32>, clock: vec4<f32>, counts: vec4<u32> };
struct Event { position: vec4<f32>, motion: vec4<f32>, params: vec4<f32> };
@group(0) @binding(0) var<uniform> fx: Controls;
@group(0) @binding(1) var<storage,read> events: array<Event>;
@group(0) @binding(2) var ground: texture_2d<f32>;
struct Vertex { @builtin(position) position: vec4<f32>, @location(0) @interpolate(flat) level: f32 };
@vertex fn vs_obstacle(@builtin(vertex_index) v:u32, @builtin(instance_index) instance:u32)->Vertex {
    let corners=array<vec2<f32>,6>(vec2<f32>(-1,-1),vec2<f32>(1,-1),vec2<f32>(-1,1),
        vec2<f32>(-1,1),vec2<f32>(1,-1),vec2<f32>(1,1));
    let e=events[fx.counts.x+instance];
    let axis=normalize(e.motion.xy+vec2<f32>(0.00001,0.0));
    // Axis expansion has total corner displacement <= half a cell diagonal.
    // It retains sub-cell piers without a fullscreen quad or hardware-specific
    // conservative rasterization. Coverage can overestimate rotated silhouettes.
    let half=e.params.xw+vec2<f32>(0.5/fx.area.w);
    let local=corners[v]*half;
    let world=e.position.xy+axis*local.x+vec2<f32>(-axis.y,axis.x)*local.y;
    let uv=(world-fx.area.xy)/fx.area.z;
    var out:Vertex;
    out.position=vec4<f32>(uv.x*2.0-1.0,1.0-uv.y*2.0,0.0,1.0);
    out.level=e.params.z;
    if(e.motion.z<0.0 || (fx.counts.z & 16u)==0u){out.position=vec4<f32>(2.0,2.0,0.0,1.0);}
    return out;
}
@fragment fn fs_obstacle(in:Vertex)->@location(0) f32 {
    let uv=in.position.xy/(fx.area.w*fx.area.z);
    let p=vec2<i32>(clamp(floor(uv*64.0),vec2<f32>(0),vec2<f32>(63)));
    let bed=textureLoad(ground,p,0).xy;
    if(bed.x>=bed.y || abs(bed.y-in.level)>0.001){discard;}
    return 1.0;
}

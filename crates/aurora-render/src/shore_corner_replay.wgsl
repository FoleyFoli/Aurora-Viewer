// Test geometry in metric coordinates. The viewer supplies all water, refraction,
// foam, mesh drainage and terrain shading. The secondary projection only measures
// the same displaced vertices from overhead.
const CORNER_ORIGIN = vec2f(128,180);
const ROCK = array<vec3f,6>(ROCK_POINTS);
const QUAD = array<vec2f,6>(vec2f(0,0),vec2f(1,0),vec2f(1,1),vec2f(0,0),vec2f(1,1),vec2f(0,1));
const GROUND_N = 80u;
const GROUND_VERTS = GROUND_N * GROUND_N * 6u;
const MAP_N = 48u;
fn corner_grid(i:u32, side:u32, spacing:f32)->vec2f {
    let cell=i/6u;
    return CORNER_ORIGIN + ((vec2f(f32(cell%side),f32(cell/side))+QUAD[i%6u])-0.5*f32(side))*spacing;
}
struct RockPoint {p:vec3f,n:vec3f}
fn corner_rock(i:u32)->RockPoint {
    let slab=i/9u;
    let a=ROCK[slab];let b=ROCK[(slab+1u)%6u];
    var p:vec3f;var n:vec3f;
    let face=i%9u;
    if(face<6u){
        let uv=QUAD[face];let top=mix(a,b,uv.x);
        p=vec3f(top.xy,mix(-0.65,top.z,uv.y));
        n=normalize(vec3f(b.y-a.y,a.x-b.x,0.0));
    } else {
        let peak=vec3f(-0.75,-0.1,0.89);
        p=select(select(peak,a,face==7u),b,face==8u);
        n=normalize(cross(a-peak,b-peak));
    }
    return RockPoint(p+vec3f(CORNER_ORIGIN,20.),n);
}
fn corner_terrain(p:vec3f,n:vec3f)->TerrainOut {
    return TerrainOut(frame.view_proj*vec4f(p,1),p,n,p.xy,0.,0u);
}
@vertex fn bank_terrain_vs(@builtin(vertex_index)i:u32)->TerrainOut {
    if(i>=GROUND_VERTS){
        let obj=corner_rock(i-GROUND_VERTS);
        var out=corner_terrain(obj.p,obj.n);out.comp=3.;out.record=1u;return out;
    }
    let xy=corner_grid(i,GROUND_N,0.25);
    return corner_terrain(vec3f(xy,20.+(xy.x-CORNER_ORIGIN.x)*0.0625),normalize(vec3f(-0.0625,0.0,1.0)));
}
@vertex fn bank_reflection_vs(@builtin(vertex_index)i:u32)->TerrainOut {
    let obj=corner_rock(i);var out=corner_terrain(obj.p,obj.n);
    out.clip=frame.view_proj*vec4f(obj.p.xy,40.-obj.p.z,1.);return out;
}
@fragment fn bank_post_fs(o:TerrainOut)->@location(0) vec4f {
    if(o.world_pos.z<20.){discard;}
    let key=0.38+0.32*clamp(dot(o.normal,normalize(vec3f(-1.,-.5,1.))),0.0,1.0);
    return vec4f(key*vec3f(.31,.28,.23),1.);
}
@vertex fn bank_water_vs(@builtin(vertex_index)i:u32)->WaterOut {
    var v:VsIn;v.pos=vec3f(corner_grid(i,GROUND_N,0.25),20.);return water_vertex(v);
}
@vertex fn bank_transect_vs(@builtin(vertex_index)i:u32)->WaterOut {
    var v:VsIn;v.pos=vec3f(corner_grid(i,MAP_N,0.25),20.);
    var w=water_vertex(v);
    let local=w.world_pos.xy-CORNER_ORIGIN;
    w.clip=vec4f(local.x/6.,local.y/6.,0.5,1.);return w;
}
@fragment fn bank_transect_fs(w:WaterOut)->@location(0) vec4f {
    let h=w.world_pos.z-20.;
    return vec4f(h,0.,0.,1.);
}
struct BankPixel {@location(0) color:vec4f, @location(1) surface:vec4f};
@fragment fn bank_water_fs(w:WaterOut)->BankPixel {
    return BankPixel(water_pixel(w),vec4f(w.world_pos-vec3f(CORNER_ORIGIN,20.),1.));
}

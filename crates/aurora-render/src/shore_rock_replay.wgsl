// Matched opaque, mirror and FFT water passes for the grounded island replay.
const SEAM_SIDE:u32 = GRID_SIDEu;
const SEAM_STEP:f32 = GRID_SPACING;
fn seam_uv(i:u32, flip:bool)->vec2f {
    let uv=array<vec2f,6>(vec2f(0,0),vec2f(1,0),vec2f(1,1),vec2f(0,0),vec2f(1,1),vec2f(0,1))[i%6u];
    return select(uv,vec2f(1.-uv.x,uv.y),flip);
}
fn seam_xy(i:u32, flip:bool)->vec2f {
    let cell=i/6u;
    return vec2f(241,224)+(vec2f(f32(cell%SEAM_SIDE),f32(cell/SEAM_SIDE))+seam_uv(i,flip))*SEAM_STEP;
}
const ROCK = array<vec3f,8>(ROCK_POINTS);
struct RockPoint {p:vec3f,n:vec3f}
fn corner_rock(i:u32)->RockPoint {
    let slab=i/9u;
    let a=ROCK[slab];let b=ROCK[(slab+1u)%8u];
    var p:vec3f;var n:vec3f;
    let face=i%9u;
    if(face<6u){
        let uv=seam_uv(face,false);let top=mix(a,b,uv.x);
        p=vec3f(top.xy,mix(8.0,top.z,uv.y));
        n=normalize(vec3f(b.y-a.y,a.x-b.x,0.0));
    } else {
        let peak=vec3f(254.,256.,23.);
        p=select(select(peak,a,face==7u),b,face==8u);
        n=normalize(cross(a-peak,b-peak));
    }
    return RockPoint(p,n);
}
@vertex fn bank_terrain_vs(@builtin(vertex_index)i:u32)->TerrainOut {
    if(i>=SEAM_SIDE*SEAM_SIDE*6u){
        let object=corner_rock(i-SEAM_SIDE*SEAM_SIDE*6u);
        return TerrainOut(frame.view_proj*vec4f(object.p,1),object.p,object.n,object.p.xy,1.,0u);
    }
    let xy=seam_xy(i,false);let bed=select(15.,max(20.+(xy.x-298.)*.18,20.+(212.-xy.y)*.18),INLET);
    let p=vec3f(xy,bed);
    return TerrainOut(frame.view_proj*vec4f(p,1),p,vec3f(0,0,1),xy,0.,0u);
}
@vertex fn bank_reflection_vs(@builtin(vertex_index)i:u32)->TerrainOut {
    let object=corner_rock(i);
    return TerrainOut(frame.water_refl_vp*vec4f(object.p,1),object.p,object.n,object.p.xy,1.,0u);
}
fn rock_color(i:TerrainOut)->vec4f {
    let grain=0.9+.1*cos(i.world_pos.x*1.5+i.world_pos.z*1.9)*sin(i.world_pos.y*.85);
    return vec4f(vec3f(.25,.21,.16)*grain*(.55+.45*max(0.,dot(i.normal,normalize(vec3f(-1.,-1.,1.))))),1.);
}
@fragment fn bank_post_fs(i:TerrainOut)->@location(0)vec4f {
    if(i.world_pos.z<20.){discard;}return rock_color(i);
}
@fragment fn seam_opaque_fs(i:TerrainOut)->@location(0)vec4f {
    if(i.comp>0.5){return rock_color(i);}return vec4f(.045,.095,.11,1.);
}
@vertex fn bank_water_vs(@builtin(vertex_index)i:u32)->WaterOut {
    var v:VsIn;v.pos=vec3f(seam_xy(i,FLIP_DIAGONAL),20.);return water_vertex(v);
}
struct SeamPixel { @location(0) color:vec4f, @location(1) surface:vec4f };
@fragment fn bank_water_fs(i:WaterOut)->SeamPixel {
    return SeamPixel(water_pixel(i),vec4f(i.ocean_source_xy.xy,i.world_pos.z,1.));
}
@vertex fn bank_transect_vs(@builtin(vertex_index)i:u32)->WaterOut {
    var w:WaterOut;w.clip=vec4f(seam_uv(i,false)*2.-1.,.5,1.);return w;
}
@fragment fn bank_transect_fs(i:WaterOut)->@location(0)vec4f { return vec4f(0.); }

// Offline beauty and source-position readback for the curved-channel seam report.
// The opaque and mirror passes draw the same wall, with the actual reflection VP.
const SEAM_SIDE:u32 = GRID_SIDEu;
const SEAM_STEP:f32 = GRID_SPACING;
fn seam_uv(i:u32, flip:bool)->vec2f {
    let uv=array<vec2f,6>(vec2f(0,0),vec2f(1,0),vec2f(1,1),vec2f(0,0),vec2f(1,1),vec2f(0,1))[i%6u];
    return select(uv,vec2f(1.-uv.x,uv.y),flip);
}
fn seam_xy(i:u32, flip:bool)->vec2f {
    let cell=i/6u;
    return select(vec2f(104,104),vec2f(216,248),TWO_BANKS)+(vec2f(f32(cell%SEAM_SIDE),f32(cell/SEAM_SIDE))+seam_uv(i,flip))*SEAM_STEP;
}
fn seam_wall(i:u32)->vec3f {
    let uv=seam_uv(i,false);
    let origin=select(vec2f(116.,145.),vec2f(234.,282.),TWO_BANKS);
    return vec3f(origin+vec2f(17.*uv.x,0),20.+uv.y*11.);
}
fn seam_height(p:vec2f)->f32 {
    if(TWO_BANKS){
        let d=min(distance(p,vec2f(185,248))-29.,distance(p,vec2f(289,260))-16.);
        return 20.-d/16.;
    }
    let axis=128.+1.7*sin((p.y-128.)*.13);
    return select(20.+.12*(abs(p.x-axis)-13.3),8.,DEEP_WATER);
}
@vertex fn bank_terrain_vs(@builtin(vertex_index)i:u32)->TerrainOut {
    if(i>=SEAM_SIDE*SEAM_SIDE*6u) {
        let p=seam_wall(i);return TerrainOut(frame.view_proj*vec4f(p,1),p,vec3f(0,-1,0),p.xz,0.,0u);
    }
    let xy=seam_xy(i,false);let p=vec3f(xy,seam_height(xy));
    return TerrainOut(frame.view_proj*vec4f(p,1),p,vec3f(0,0,1),xy,0.,0u);
}
@vertex fn bank_reflection_vs(@builtin(vertex_index)i:u32)->TerrainOut {
    let p=seam_wall(i);return TerrainOut(frame.water_refl_vp*vec4f(p,1),p,vec3f(0,-1,0),p.xz,0.,0u);
}
fn seam_wall_color(p:vec3f)->vec4f {
    let stripe=0.5+0.5*cos((p.x-116.)*1.7 + .32*p.z);
    let slat=smoothstep(.13,.2,stripe);
    let lit=mix(vec3f(.035,.027,.025),vec3f(.56,.49,.58),slat);
    return vec4f(lit,1.);
}
@fragment fn bank_post_fs(i:TerrainOut)->@location(0)vec4f { return seam_wall_color(i.world_pos); }
@fragment fn seam_opaque_fs(i:TerrainOut)->@location(0)vec4f {
    if(i.normal.y < -0.5){return seam_wall_color(i.world_pos);}
    let grain=1.+.03*cos(i.world_pos.x*.5)*sin(i.world_pos.y*.8);
    return vec4f(vec3f(.16,.13,.085)*grain,1.);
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

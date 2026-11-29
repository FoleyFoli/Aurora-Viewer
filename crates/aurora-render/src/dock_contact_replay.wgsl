// Synthetic timber pier for the matched water-material replay. Both passes see
// identical opaque geometry. The water vertex and pixel entry points are live.
const SEAM_SIDE:u32 = GRID_SIDEu;
const SEAM_STEP:f32 = GRID_SPACING;
fn dock_uv(i:u32)->vec2f {
    return array<vec2f,6>(vec2f(0,0),vec2f(1,0),vec2f(1,1),vec2f(0,0),vec2f(1,1),vec2f(0,1))[i%6u];
}
fn dock_xy(i:u32)->vec2f {
    let cell=i/6u;
    return vec2f(95,150)+(vec2f(f32(cell%SEAM_SIDE),f32(cell/SEAM_SIDE))+dock_uv(i))*SEAM_STEP;
}
fn dock_object(i:u32)->TerrainOut {
    let uv=dock_uv(i);
    var p=vec3f(0);var normal=vec3f(0,0,1);
    if(i>=612u) {
        let face=(i-612u)/6u;let q=uv*2.-1.;var b=vec3f(q,1.);
        switch(face) {
            case 0u:{b=vec3f(q,1.);normal=vec3f(0,0,1);}
            case 1u:{b=vec3f(q,-1.);normal=vec3f(0,0,-1);}
            case 2u:{b=vec3f(1.,q);normal=vec3f(1,0,0);}
            case 3u:{b=vec3f(-1.,q);normal=vec3f(-1,0,0);}
            case 4u:{b=vec3f(q.x,1.,q.y);normal=vec3f(0,1,0);}
            default:{b=vec3f(q.x,-1.,q.y);normal=vec3f(0,-1,0);}
        }
        let drop=clamp((frame.camera_pos.w-.3)*BODY_SPEED,0.,3.35);
        let pitch=radians(12.);let c=cos(pitch);let sn=sin(pitch);
        let rot=mat3x3f(vec3f(c,0,-sn),vec3f(0,1,0),vec3f(sn,0,c));
        p=vec3f(120.+.26*drop,172.4,21.42-drop)+rot*(b*vec3f(2.2,.9,.625));
        return TerrainOut(frame.view_proj*vec4f(p,1),p,rot*normal,b.xy,b.z,2u);
    } else if(i<576u) {
        let post=i/144u;let face=(i%144u)/6u;
        let a=6.2831853*(f32(face)+uv.x)/24.;
        let mid=6.2831853*(f32(face)+.5)/24.;
        let center=array<vec2f,4>(vec2f(117.01,172.65),vec2f(115.99,172.65),vec2f(117.01,177.35),vec2f(115.99,177.35))[post];
        let radius=select(.115,.16,post==0u || post==2u);
        // Use interpolated vertices of the real 24-sided circular section.
        p=vec3f(center+radius*vec2f(cos(a),sin(a)),17.5+3.55*uv.y);
        normal=vec3f(cos(mid),sin(mid),0.);
    } else {
        let face=(i-576u)/6u;
        let q=uv*2.-1.;
        var b=vec3f(q,1.);
        switch(face) {
            case 0u:{b=vec3f(q,1.);normal=vec3f(0,0,1);}
            case 1u:{b=vec3f(q,-1.);normal=vec3f(0,0,-1);}
            case 2u:{b=vec3f(1.,q);normal=vec3f(1,0,0);}
            case 3u:{b=vec3f(-1.,q);normal=vec3f(-1,0,0);}
            case 4u:{b=vec3f(q.x,1.,q.y);normal=vec3f(0,1,0);}
            default:{b=vec3f(q.x,-1.,q.y);normal=vec3f(0,-1,0);}
        }
        p=vec3f(116.5,175.,21.13)+b*vec3f(.60,2.75,.10);
    }
    return TerrainOut(frame.view_proj*vec4f(p,1),p,normal,p.xy,0.,1u);
}
fn dock_colour(i:TerrainOut)->vec4f {
    if(i.record==2u) {
        let side=abs(i.normal.z)<.8;
        let band=select(.97,.69,side && fract((i.world_pos.x-120.)*2.8)<.17);
        let light=.42+.57*max(0.,dot(i.normal,normalize(vec3f(.7,-.8,.8))));
        return vec4f(vec3f(.20,.292,.325)*band*light,1.);
    }
    if(i.record==0u) {
        let grain=.94+.025*sin(i.world_pos.x*9.)+.04*sin(i.world_pos.y*3.2+sin(i.world_pos.x*2.7));
        return vec4f(vec3f(.21,.156,.091)*grain,1.);
    }
    let planks=i.world_pos.z>21.;
    let s=select(i.world_pos.x*45.+i.world_pos.y*23.,i.world_pos.y*13.2,planks);
    let grain=.85+.14*sin(s+0.9*sin(i.world_pos.z*3.))+0.06*sin(s*3.1);
    let light=.46+.54*max(0.,dot(i.normal,normalize(vec3f(.7,-.8,.8))));
    let wet=mix(.54,1.,smoothstep(20.,20.13,i.world_pos.z));
    return vec4f(vec3f(.24,.138,.074)*grain*light*wet,1.);
}
@vertex fn bank_terrain_vs(@builtin(vertex_index)i:u32)->TerrainOut {
    if(i>=SEAM_SIDE*SEAM_SIDE*6u){return dock_object(i-SEAM_SIDE*SEAM_SIDE*6u);}
    let xy=dock_xy(i);let p=vec3f(xy,17.5);
    return TerrainOut(frame.view_proj*vec4f(p,1),p,vec3f(0,0,1),xy,0.,0u);
}
@vertex fn bank_reflection_vs(@builtin(vertex_index)i:u32)->TerrainOut {
    var o=dock_object(i);o.clip=frame.water_refl_vp*vec4f(o.world_pos,1);return o;
}
@fragment fn bank_post_fs(i:TerrainOut)->@location(0)vec4f {
    if(i.world_pos.z<20.){discard;}return dock_colour(i);
}
@fragment fn seam_opaque_fs(i:TerrainOut)->@location(0)vec4f {return dock_colour(i);}
@vertex fn bank_water_vs(@builtin(vertex_index)i:u32)->WaterOut {
    var v:VsIn;v.pos=vec3f(dock_xy(i),20.);return water_vertex(v);
}
struct DockPixel { @location(0) color:vec4f, @location(1) surface:vec4f };
@fragment fn bank_water_fs(i:WaterOut)->DockPixel {
    return DockPixel(water_pixel(i),vec4f(i.ocean_source_xy.xy,i.world_pos.z,1.));
}
@vertex fn bank_transect_vs(@builtin(vertex_index)i:u32)->WaterOut {
    var w:WaterOut;w.clip=vec4f(dock_uv(i)*2.-1.,.5,1.);return w;
}
@fragment fn bank_transect_fs(i:WaterOut)->@location(0)vec4f { return vec4f(0.); }

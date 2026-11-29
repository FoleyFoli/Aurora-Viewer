struct WaterFxEvent {position:vec4<f32>,motion:vec4<f32>,params:vec4<f32>}
@group(0) @binding(9) var<storage,read> contacts:array<WaterFxEvent>;
CONTACT_GEOMETRY
struct ContactOut {
 @builtin(position) clip:vec4<f32>, @location(0) world:vec3<f32>, @location(1) uv:vec2<f32>,
 @location(2) normal:vec3<f32>, @location(3) @interpolate(flat) kind:u32, @location(4) life:f32,
 @location(5) level:f32,
}
@vertex fn vs_contact(@builtin(vertex_index) v:u32, @builtin(instance_index) i:u32)->ContactOut{
 let count=6u;
 let e=contacts[i/count];let time=frame.camera_pos.w;
 let vc=vessel_contact_vertex(e,i%count,count,v,time,frame.right.xyz,frame.up.xyz,DROPLETS);
 let source=vc.point.xy-deep_broad(vc.point.xy).d.xy;
 let level=e.params.z+deep_broad(source).d.z+vessel_sample(vc.point.xy,e.params.z,vec2<f32>(0.0)).z;
 let world=vec3<f32>(vc.point.xy,select(level,e.position.z,vc.kind==6u)+vc.point.z);
 let fade=1.0-smoothstep(38.0,62.0,distance(e.position.xy,frame.camera_pos.xy));
 var clip=project(world);
 if(vc.kind==6u && vc.life<=0.0){clip=vec4<f32>(2.,2.,2.,1.);}
 return ContactOut(clip,world,vc.uv,vc.normal,vc.kind,vc.life*fade,level);
}
@fragment fn fs_contact(in:ContactOut)->@location(0) vec4<f32>{
 let face=cross(dpdx(in.world),dpdy(in.world));
 if(in.life<=0.001 || in.world.z+0.002<in.level){discard;}
 let geometric=face*inverseSqrt(max(dot(face,face),1e-24));
 let n=select(geometric,in.normal,in.kind==5u && dot(in.normal,in.normal)>0.2);
 let view=normalize(frame.camera_pos.xyz-in.world);
 let dir=reflect(-view,n);
 let glass=vessel_contact_radiance(in.kind,in.uv,in.life,n,in.world,view,frame.sky_horizon.rgb,
    sky_color(vec3<f32>(dir.xy,abs(dir.z))),frame.sun_color.rgb,frame.sun_dir.xyz,frame.camera_pos.w);
 if(glass.a<0.002){discard;}
 return glass;
}

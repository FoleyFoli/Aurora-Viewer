// A direct readback from the same geometry function used by the triangle draw.
// Compute the boat tangent in exactly the chart used by the fixture boat.
@group(0) @binding(10) var<storage,read_write> probe_out:array<vec4<f32>>;
@compute @workgroup_size(1) fn probe(@builtin(global_invocation_id) id:vec3<u32>) {
    let i=id.x;
    let contact=contacts[i/41u];
    let u=f32(i%41u)/20.0-1.0;
    let point=vessel_contact_point(contact,u,0.0,frame.camera_pos.w);
    let root=point.xy;
    let source=root-deep_broad(root).d.xy;
    let z=contact.params.z+deep_broad(source).d.z+vessel_sample(root,contact.params.z,vec2<f32>(0.0)).z;
    let boat_xy=frame.boat.xy;
    let b=deep_broad(boat_xy-deep_broad(boat_xy).d.xy);
    probe_out[2u*i]=vec4<f32>(root,z,contact.motion.z);
    probe_out[2u*i+1u]=vec4<f32>(b.d.z,b.dx.z,b.dy.z,point.w);
}

// Forward ray projection: overlapping refracted triangles add light, conserving
// their source area. Three receiving depths share RGB in one bounded light map.
struct CausticControls { area:vec4<f32>, previous:vec4<f32>, clock:vec4<f32>, counts:vec4<u32>, caustic_area:vec4<f32>, caustic_center:vec4<f32>, wave_frame:WaveFrame, ocean_compare:vec4<f32> };
@group(0) @binding(0) var<uniform> caustic_fx:CausticControls;
struct CausticOut {
    @builtin(position) clip:vec4<f32>,
    @location(0) source:vec2<f32>,
    @location(1) @interpolate(flat) layer:u32,
};
// The fewer ripples of the lower qualities (water_micro_count) bend the
// light less: their caustics would focus softly. The map bends it more for
// them, so every quality draws lines about as sharp; the surface keeps its
// own ripples.
fn caustic_focus_gain(quality:u32)->f32 {
    let q=min(quality,3u);
    return select(select(1.0,1.15,q==2u),select(1.4,1.6,q==0u),q<2u);
}
@vertex
fn vs_caustic(@builtin(vertex_index) vertex:u32,@builtin(instance_index) instance:u32)->CausticOut {
    let sizes=array<u32,4>(96u,160u,224u,256u);
    let n=sizes[min(caustic_fx.counts.w,3u)];let count=n*n;
    let layer=instance/count;let cell=instance%count;
    let corners=array<vec2<f32>,6>(vec2<f32>(0.0,0.0),vec2<f32>(1.0,0.0),vec2<f32>(1.0,1.0),vec2<f32>(0.0,0.0),vec2<f32>(1.0,1.0),vec2<f32>(0.0,1.0));
    let coverage_area=caustic_fx.caustic_area;
    // At strength 2, interval bounds give slope <1.5 and height <0.18 m.
    // Vertical Snell rays shift <2.30 m at 7.18 m; four-metre padding
    // covers a 0.417 m source cell and 0.175 m filter support. The 40 m
    // source lattice shares a 1.25 m scroll step with the 32 m light map.
    // Rotations and convex endpoint blends cannot increase those bounds.
    let p=coverage_area.xy+(vec2<f32>(f32(cell%n),f32(cell/n))+corners[vertex])/f32(n)*(coverage_area.z+8.0)-4.0;
    let wave=water_micro_controlled(p,caustic_fx.counts.w,coverage_area.w,caustic_fx.wave_frame.micro_wave);
    let normal=normalize(vec3<f32>(-wave.xy,1.0));
    let ray=refract(vec3<f32>(0.0,0.0,-1.0),normal,0.7501875);
    let depths=array<f32,3>(0.75,2.5,7.0);
    let hit=p+ray.xy*(depths[layer]+wave.z)/max(-ray.z,0.2);
    let uv=(hit-coverage_area.xy)/coverage_area.z;
    var out:CausticOut;out.clip=vec4<f32>(uv.x*2.0-1.0,1.0-uv.y*2.0,0.0,1.0);
    out.source=p;out.layer=layer;return out;
}
@fragment
fn fs_caustic(in:CausticOut)->@location(0) vec4<f32> {
    let dx=dpdx(in.source);let dy=dpdy(in.source);
    let area=abs(dx.x*dy.y-dx.y*dy.x);
    let depths=array<f32,3>(0.75,2.5,7.0);
    let curvature=water_micro_curvature_controlled(in.source,caustic_fx.counts.w,caustic_fx.caustic_area.w,caustic_fx.wave_frame.micro_wave)*depths[in.layer]*0.25;
    let jacobian=(1.0+curvature.x)*(1.0+curvature.z)-curvature.y*curvature.y;
    // The analytic lens Jacobian smooths tessellation plateaus; projected area
    // anchors flux. A finite solar disc / pixel footprint bounds singular folds.
    let focus=inverseSqrt(jacobian*jacobian+0.015);
    let intensity=min(mix(area*pow(256.0/caustic_fx.caustic_area.z,2.0),focus,0.85),6.0);
    return vec4<f32>(select(0.0,intensity,in.layer==0u),select(0.0,intensity,in.layer==1u),select(0.0,intensity,in.layer==2u),0.0);
}

//! Reduced-resolution exterior capture for the underwater Snell window.
//! The main screen cannot contain all geometry reached by refracted rays.

use crate::{FrameParams, WaterEffects};
use glam::{Mat4, Vec3};
use std::sync::OnceLock;

fn demo_mode() -> Option<&'static str> {
    static MODE: OnceLock<Option<String>> = OnceLock::new();
    MODE.get_or_init(|| {
        std::env::var_os("AURORA_DEMO")?;
        std::env::var("AURORA_DEMO_WATER").ok()
    })
    .as_deref()
}

pub(crate) fn scale(effects: WaterEffects) -> f32 {
    if !effects.enabled || !effects.fresnel {
        return 0.0;
    }
    if demo_mode().is_some_and(|mode| mode.contains("air-quarter")) {
        return 0.25;
    }
    [0.25, 0.375, 0.5, 0.75][effects.quality.min(3) as usize]
}

const ETA: f32 = 1.333;

pub(crate) fn view(f: &FrameParams, level: f32, effects: WaterEffects, aspect: f32) -> Option<(Mat4, Mat4)> {
    if scale(effects) == 0.0 || demo_mode().is_some_and(|mode| mode.contains("screen-only")) {
        return None;
    }
    capture_view(f.camera_pos, f.view, f.fov_y, level, effects, aspect)
}

fn capture_view(camera: Vec3, camera_view: Mat4, fov_y: f32, level: f32, effects: WaterEffects, aspect: f32) -> Option<(Mat4, Mat4)> {
    if !effects.enabled || !effects.fresnel {
        return None;
    }
    let margin = effects.wake_height_limit();
    if camera.z >= level + margin {
        return None;
    }
    let inv = camera_view.inverse();
    let forward = inv.transform_vector3(-Vec3::Z).normalize_or(Vec3::Y);
    let pitch = forward.z.clamp(-1.0, 1.0).asin();
    // A downward-only view has no Snell window. Include a conservative
    // micro/macro normal margin when scheduling the exterior render.
    if pitch + fov_y * 0.5 + 20f32.to_radians() < 41.4f32.to_radians() {
        return None;
    }
    let horizontal = forward.truncate().normalize_or(glam::Vec2::Y);
    let k = 1.0 - ETA * ETA * (1.0 - forward.z * forward.z);
    let direction = if forward.z > 0.0 && k > 0.0 {
        forward * ETA + Vec3::Z * (k.sqrt() - ETA * forward.z)
    } else {
        (horizontal * 0.94).extend(0.342).normalize()
    };
    // Align the central refracted ray with its actual surface exit. Apparent
    // depth is d*cos(theta_air)/(eta*cos(theta_water)), not d/eta except at
    // normal incidence; the latter misprojects nearby geometry at oblique views.
    let apparent = direction.z / (ETA * ETA - 1.0 + direction.z * direction.z).sqrt();
    let eye = camera + Vec3::Z * ((level - camera.z).max(0.0) * (1.0 - apparent));
    let up = if direction.z.abs() > 0.99 {
        Vec3::new(-horizontal.x, -horizontal.y, 0.0)
    } else {
        Vec3::Z
    };
    let view = glam::camera::rh::view::look_at_mat4(eye, eye + direction, up);
    let fov = (fov_y * 1.8).clamp(100f32.to_radians(), 130f32.to_radians());
    let proj = glam::camera::rh::proj::directx::perspective_infinite_reverse(fov, aspect, 0.01);
    Some((view, proj))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn camera(pitch: f32) -> (Vec3, Mat4) {
        let eye = Vec3::new(48.0, 120.0, 18.9);
        let angle = pitch.to_radians();
        let dir = (glam::Vec2::new(12.0, 10.0).normalize() * angle.cos()).extend(angle.sin());
        (eye, glam::camera::rh::view::look_at_mat4(eye, eye + dir, Vec3::Z))
    }
    #[test]
    fn exterior_capture_contains_geometry_missing_from_main_view() {
        let (eye, view) = camera(60.0);
        let fov = 55f32.to_radians();
        let main = glam::camera::rh::proj::directx::perspective_infinite_reverse(fov, 1.6, 0.1) * view;
        let point = Vec3::new(57.0, 130.0, 25.5);
        assert!(main.project_point3(point).y < -1.0, "fixture must lie below the main image");
        let (air_view, air_proj) = capture_view(eye, view, fov, 20.0, WaterEffects::default(), 1.6).expect("underwater exterior view");
        let ndc = (air_proj * air_view).project_point3(point);
        assert!(
            ndc.x.abs() < 1.0 && ndc.y.abs() < 1.0 && ndc.z > 0.0,
            "exterior must include offscreen reference: {ndc:?}"
        );
    }
    #[test]
    fn exterior_is_skipped_above_water_downward_and_when_disabled() {
        let (eye, view) = camera(60.0);
        let effects = WaterEffects::default();
        let call = |eye, view, effects| capture_view(eye, view, 55f32.to_radians(), 20.0, effects, 1.6);
        assert!(call(eye + Vec3::Z * 3.0, view, effects).is_none());
        assert!(call(eye, camera(-60.0).1, effects).is_none());
        assert!(call(eye, view, WaterEffects { enabled: false, ..effects }).is_none());
        assert!(call(eye, view, WaterEffects { fresnel: false, ..effects }).is_none());
    }

    #[test]
    fn central_interface_exit_aligns_with_the_refracted_capture_axis() {
        for pitch in [45.0, 60.0, 89.0] {
            let (eye, view) = camera(pitch);
            let forward = view.inverse().transform_vector3(-Vec3::Z);
            let exit = eye + forward * ((20.0 - eye.z) / forward.z);
            let (air_view, air_proj) = capture_view(eye, view, 55f32.to_radians(), 20.0, WaterEffects::default(), 1.6).expect("capture");
            let ndc = (air_proj * air_view).project_point3(exit);
            assert!(ndc.x.abs() < 0.0001 && ndc.y.abs() < 0.0001, "pitch={pitch}: {ndc:?}");
        }
    }

    #[test]
    fn water_planar_shore_confidence_preserves_legacy_and_offshore_on_gpu() {
        use crate::pipeline_cache::CachedPipelines;
        let _gpu = crate::test_gpu::lock();
        let env = include_str!("shaders/env.wgsl");
        let start = env.find("fn water_planar_shore_weight(").expect("production helper");
        let end = start + env[start..].find('}').expect("helper end") + 1;
        let bank = &env[env.find("fn ocean_bank_contact_coverage(").unwrap()..env.find("fn water_pixel(").unwrap()];
        let depth = env
            .lines()
            .map(str::trim)
            .find(|line| line.starts_with("let planar_depth="))
            .expect("reflection depth calculation");
        assert!(env.contains("water_planar_shore_weight(planar_depth,!legacy_water)"));
        let coast = include_str!("shaders/shoreward_wave.wgsl");
        let source = format!(
            "{}\n{bank}\n{coast}\nfn viewed_depth(d0:f32,refr_dist:f32,surf_dist:f32,view_vec:vec3<f32>)->f32{{ {} return planar_depth; }}\n{}",
            &env[start..end],
            depth,
            r#"
@group(0) @binding(0) var<storage,read_write> result:array<vec4<f32>>;
@compute @workgroup_size(1)
fn probe(@builtin(global_invocation_id) id:vec3<u32>) {
    let path=array<f32,8>(-1.0,0.0,0.02,0.165,0.31,0.60,30.0,100000.0)[id.x];
    let viewed=viewed_depth(1.0,2.0*path+1.0,1.0,vec3<f32>(0.8660254,0.0,-0.5));
    let no_bottom=viewed_depth(0.0,0.0,1.0,vec3<f32>(0.8660254,0.0,-0.5));
    result[id.x]=vec4<f32>(water_planar_shore_weight(viewed,true),water_planar_shore_weight(viewed,false),water_planar_shore_weight(no_bottom,true),viewed);
    // Same 2 cm of bank-normal clearance seen from just above the bank and
    // from a steeper angle. Neither the world geometry nor its cover changes.
    let up=vec3f(0.,0.,1.);let dx=vec3f(.01,0.,0.);let dy=dx.yxz;
    let theta=select(5.,30.,id.x%2u==1u)*0.01745329252;
    let gap=vec3f(cos(theta),0.,sin(theta))*(.02/sin(theta));
    result[id.x+8u]=vec4f(ocean_bank_contact_coverage(gap,up,.02,dx,dy),
        ocean_bank_contact_coverage(gap,up,4.,dx,dy).x,ocean_bank_contact_coverage(gap,dx,.02,dx,dy).x);
    var wave:ShorewardWave;
    wave.packet.heights=SHORE_MODE_HEIGHTS;
    wave.transmission.x=1.;wave.strength=2.;wave.weight.x=.82;wave.phase=vec4f(-.95);wave.distance=.5;
    var field=vec2f(.50,1.);var state=vec4f(-20.,2.,0.,.5);var bottom=.08;var crest=.14;
    switch id.x {
      case 1u:{wave.phase=-wave.phase;} case 2u:{state.w=1.;} case 3u:{bottom=2.;}
      case 4u:{field.x=0.;} case 5u:{field=vec2f(1.,0.);} case 6u:{wave.distance=15.;}
      case 7u:{crest=-.001;} default:{}
    }
    result[id.x+16u]=vec4f(shore_uprush_film(wave,crest,bottom,.1,field,state));

    // Optical activity belongs to the explicitly moving incident shore wave.
    // Check backwash, paused EEP, deep/dry, missing chart, distance and trough
    // with the same code used by the regular water fragment pipeline.
    wave.surface.x=.18;
    if(id.x==4u){bottom=0.;}
    if(id.x==5u){wave.weight.x=0.;}
    let stir=shore_break_disturbance(wave,crest,bottom,state);
    wave.surface.x=-.02;
    let hull_only=shore_break_disturbance(wave,crest,bottom,state);
    result[id.x+24u]=vec4f(stir,hull_only,0.,0.);

    let slope=normalize(vec3f(.8,0.,.6));
    let normal=select(slope,up,id.x==2u);
    let offshore=select(vec2f(1.,0.),vec2f(-1.,0.),id.x==1u);
    let survey=select(1.,0.,id.x==3u);
    let depth=ocean_receiver_bank_depth(1.30,.02,normal*.06,normal,offshore,1.,survey);
    // Cross the old -4 mm derivative-quad rejection threshold at a fixed bank.
    let separation=-.00405+.0001*f32(id.x);
    let edge=ocean_bank_contact_coverage(separation*slope,slope,.03,dx,dy).x;
    result[id.x+32u]=vec4f(depth,edge,select(0.,1.,ocean_bank_depth_candidate(normal*.06,normal)),select(0.,1.,ocean_bank_depth_candidate(normal*4.,normal)));
    // Oppositely inclined wave facets on the same near-horizontal sightline.
    // The two independent-level controls must retain their opposite sides.
    let tilt=select(-0.12,0.12,(id.x&1u)==1u);
    let eye=vec3f(-8.,0.,0.09);
    let face_dx=vec3f(1.,0.,tilt);let face_dy=vec3f(0.,1.,0.);
    result[id.x+40u]=vec4f(select(0.,1.,ocean_interface_below(eye,face_dx,face_dy,true,false)),
        select(0.,1.,ocean_interface_below(eye,face_dx,face_dy,true,true)),
        select(0.,1.,ocean_interface_below(eye,face_dx,face_dy,false,false)),
        select(0.,1.,ocean_interface_below(eye,face_dx,face_dy,false,true)));
}
"#
        );
        let instance = wgpu::Instance::default();
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
            eprintln!("SKIP planar shoreline GPU probe: no adapter");
            return;
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("GPU device");
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("planar shoreline confidence"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &shader,
            entry_point: Some("probe"),
            compilation_options: Default::default(),
            cache: None,
        });
        let bytes = 48 * 16;
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: output.as_entire_binding(),
            }],
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(8, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, bytes);
        queue.submit([encoder.finish()]);
        readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("confidence readback"));
        device.poll(wgpu::PollType::wait_indefinitely()).expect("GPU completion");
        let mapped = readback.get_mapped_range(..).expect("mapped confidence");
        let samples = crate::readback::f32x4s(&mapped);
        for (sample, expected) in samples.iter().zip([0.0, 0.0, 0.0, 0.15625, 0.5, 1.0, 1.0, 1.0]) {
            assert!((sample[0] - expected).abs() < 1e-6, "{sample:?}");
            assert_eq!(sample[1], 1.0, "legacy reflection changed");
            assert_eq!(sample[2], 1.0, "a missing bottom should preserve offshore reflection");
            assert!(sample.iter().all(|v| v.is_finite()));
        }
        for sample in &samples[8..16] {
            assert!((sample[0] - 0.14004).abs() < 1e-4, "two-centimetre sheet cover {sample:?}");
            assert_eq!(sample[1..], [1.0; 3], "deep or vertical receiver was faded: {sample:?}");
        }
        assert!(samples[16][0] > 0.6, "advancing aerated swash at a real wet contact");
        assert!(
            samples[17..24].iter().all(|sample| sample[0] == 0.0),
            "inactive swash created front foam"
        );
        assert!((0.95..=1.0).contains(&samples[24][0]), "active shallow breaker {:?}", samples[24]);
        assert!(
            samples[25..32].iter().all(|sample| sample[0] == 0.0),
            "inactive water gained break energy"
        );
        assert!(
            samples[24..32].iter().all(|sample| sample[1] == 0.0),
            "a hull-only crest churned the surveyed shore"
        );
        for (face, sample) in samples[40..48].iter().enumerate() {
            let local_side = if face % 2 == 0 { 1.0 } else { 0.0 };
            assert_eq!(*sample, [0.0, 1.0, local_side, local_side], "grazing facet {face}");
        }
        assert!((samples[32][0] - 0.08).abs() < 1e-5, "close bank slope should refine survey depth");
        for control in &samples[33..36] {
            assert_eq!(control[0], 1.30, "reverse slope, flat deck or absent chart refined the bed");
        }
        assert_eq!(
            samples[32][2], 1.0,
            "a shallow visible bank needs admission even if its surveyed depth exceeds the calm-wave gate"
        );
        assert_eq!(samples[34][2], 0.0, "a flat deck should keep the cheap offshore path");
        assert!(
            samples[32..40].iter().all(|sample| sample[3] == 0.0),
            "distant opaque slopes reached shore refinement"
        );
        assert!(
            (samples[32][1] - samples[33][1]).abs() < 0.001,
            "bank cover jumped at the old signed cutoff"
        );
    }
}

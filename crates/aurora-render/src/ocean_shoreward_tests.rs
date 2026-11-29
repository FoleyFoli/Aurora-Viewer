//! Both sides of one sandbar share a sea level across a simulated region edge.
use super::controls;
use wgpu::util::DeviceExt;

const SIDE: usize = super::SIDE;
const N: usize = SIDE * SIDE;
const LEVEL: f32 = 20.0;
const EXTENT: f32 = super::EXTENT;

fn coast_atlas() -> Vec<[f32; 4]> {
    let heights: Vec<_> = (0..N)
        .map(|i| {
            let x = -256.0 + ((i % SIDE) as f32 + 0.5) * 4.0;
            let y = ((i / SIDE) as f32 + 0.5) * 4.;
            let grade = if (130. ..190.).contains(&y) {
                0.05
            } else if y > 350. && x.abs() >= 96. {
                0.006
            } else {
                0.24
            };
            let coastal_depth = (x.abs() - 96.) * grade;
            // Two identical shallow banks, but the western test location is
            // enclosed by three more sections of real above-water terrain.
            let basin_land = (-172. ..-96.).contains(&x) && ((350. ..358.).contains(&y) || (462. ..470.).contains(&y))
                || (-172. ..-164.).contains(&x) && (350. ..470.).contains(&y);
            [if basin_land { LEVEL + 2. } else { LEVEL - coastal_depth }, LEVEL]
        })
        .collect();
    // An open concave mesh contour sits on genuinely submerged simulator
    // terrain. It ends at y=80 on both sides; there is no bank south of it.
    let corners = [[428., 80.], [428., 128.], [472., 128.], [472., 80.]];
    let mesh: Vec<_> = corners
        .windows(2)
        .map(|ends| super::Crossing {
            a: glam::Vec2::from_array(ends[0]),
            b: glam::Vec2::from_array(ends[1]),
            level: LEVEL,
            source: 0,
        })
        .collect();
    let chart = super::chart(glam::Vec2::new(-256.0, 0.0), &heights, &vec![true; N], &mesh);
    assert!(chart.active);
    let mut texture = vec![[0.0; 4]; SIDE * 65];
    texture[64 * SIDE] = [-256.0, 0.0, EXTENT, 1.0];
    texture.extend(chart.cells);
    // Missing lower row of observations on an otherwise straight beach.
    // The coast has no cross-slope here. Zero-fill must not tilt its normal.
    for y in 16..20 {
        for x in 28..42 {
            texture[(y + 65) * SIDE + x][3] = 0.;
        }
    }
    texture
}

#[test]
fn shoreward_field_ignores_missing_terrain_and_different_water_planes() {
    // Give missing samples a land-like dummy value; the provenance mask must
    // rule out this apparent coastline. A water-level step alone is not a coast.
    for mixed_planes in [false, true] {
        let known: Vec<_> = (0..N).map(|i| mixed_planes || i % SIDE < SIDE / 2).collect();
        let heights: Vec<_> = (0..N)
            .map(|i| {
                if i % SIDE < SIDE / 2 {
                    [18.0, LEVEL]
                } else if mixed_planes {
                    [18.0, 15.0]
                } else {
                    [23.0, LEVEL]
                }
            })
            .collect();
        assert!(controls(&heights, &known, EXTENT, SIDE, &[]).iter().all(|c| *c == 0.0));
    }
}

#[test]
fn mesh_waterlines_remain_signed_with_submerged_simulator_terrain() {
    use glam::Vec2;
    let heights = vec![[LEVEL - 10., LEVEL]; N];
    let known = vec![true; N];
    // On the west bank the downslope side is east; on the east bank it is west.
    // Each contour extends beyond the chart. Check both chart origins, so a
    // tile scroll keeps phase and direction at the same world-space sample.
    for dir in [-1.0_f32, 1.0] {
        for origin in [0.0_f32, 128.0] {
            let edge = 256.0 - origin;
            let start = if dir > 0.0 { EXTENT + 20.0 } else { -20.0 };
            let shore = super::Crossing {
                a: Vec2::new(edge, start),
                b: Vec2::new(edge, EXTENT - start),
                level: LEVEL,
                source: 0,
            };
            let chart = super::chart(Vec2::new(origin, 0.0), &heights, &known, &[shore]);
            for offset in [-6.0_f32, -2.0, 2.0, 6.0, 14.0, 30.0] {
                let x = ((edge + dir * offset) / 4.0).floor() as usize;
                let packed = chart.cells[64 * SIDE + x][3] as u32 & !super::NATIVE_DRY;
                let distance = 64.0 - (packed >> 8) as f32 / 128.0;
                assert!(
                    (distance - offset).abs() < 0.01,
                    "signed geometric distance at {offset} m: {distance}"
                );
                assert!(packed & 255 > 245, "trust at {offset} m: {}", packed & 255);
            }
        }
    }
}

#[test]
fn isolated_small_meshes_cannot_steer_open_ocean_but_adjoining_beach_sections_can() {
    use glam::Vec2;
    let heights = vec![[5., LEVEL]; N];
    let known = vec![true; N];
    let crossing = |y: f32| super::Crossing {
        a: Vec2::new(248., y),
        b: Vec2::new(248., y + 2.),
        level: LEVEL,
        source: 0,
    };
    // A small marker straddles a cell boundary. Its own four-metre extent
    // cannot turn broad waves across the surrounding channel.
    let prop = [crossing(254.), crossing(256.)];
    assert!(!super::chart(Vec2::ZERO, &heights, &known, &prop).active);
    // The same two-metre pieces can form a long real bank across mesh assets.
    let joined: Vec<_> = (0..32).map(|i| crossing(224. + 2. * i as f32)).collect();
    let chart = super::chart(Vec2::ZERO, &heights, &known, &joined);
    assert!(chart.active);
    let sample = chart.cells[64 * SIDE + 57][3] as u32;
    assert_eq!(sample & 255, 255);
    assert!((64. - (sample >> 8) as f32 / 128. - 18.).abs() < 0.01);
}

#[test]
fn flat_native_lip_and_gently_sloping_beach_have_different_offshore_influence() {
    for slope in [0., 0.01] {
        let heights: Vec<_> = (0..N)
            .map(|i| {
                let inland = (i % SIDE) as f32 * 4. - 254.;
                let relief = if slope == 0. {
                    if inland > 0. { 0.08 } else { -0.01 }
                } else {
                    inland * slope
                };
                [LEVEL + relief, LEVEL]
            })
            .collect();
        let chart = super::chart(glam::Vec2::ZERO, &heights, &vec![true; N], &[]);
        let trust = chart.cells[64 * SIDE + 59][3] as u32 & 255;
        if slope == 0. {
            assert!(!chart.active && trust == 0);
        } else {
            assert!(chart.active && trust > 180, "a continuous one-percent beach has {trust}/255 trust");
        }
    }
}

#[test]
fn shoreward_first_active_arrival_continues_during_chart_replacement() {
    use std::{
        sync::Arc,
        time::{Duration, Instant},
    };
    let empty = |active| super::Chart {
        origin: glam::Vec2::ZERO,
        extent: EXTENT,
        cells: Vec::new(),
        active,
        corner: Default::default(),
        first_active: None,
    };
    let t = Instant::now();
    let missing = empty(false).published_after(None, t);
    let first = Arc::new(empty(true).published_after(Some(&missing), t));
    let after = |ms| t + Duration::from_millis(ms);
    assert_eq!(first.frame(t).arrival, 0.);
    assert!((first.frame(after(450)).arrival - 0.5).abs() < 0.00001);
    let moved = Arc::new(empty(true).published_after(Some(&first), after(450)));
    assert_eq!(moved.frame(after(600)).arrival, first.frame(after(600)).arrival);
    assert_eq!(moved.frame(after(1000)).arrival, 1.);
    let destination = Arc::new(empty(true).published_after(None, after(2000)));
    assert_eq!(destination.frame(after(2000)).arrival, 0.);
}

#[test]
fn shoreward_falls_back_to_the_incident_sea_between_two_beaches() {
    // A 56 m wide straight channel with dry banks; a one-texel gradient
    // would switch its incoming direction almost instantly at the middle.
    let heights: Vec<_> = (0..N)
        .map(|i| {
            let x = ((i % SIDE) as f32 + 0.5) * 4.0 - 256.0;
            [LEVEL + 0.2 * (x.abs() - 28.0), LEVEL]
        })
        .collect();
    let packed = controls(&heights, &vec![true; N], EXTENT, SIDE, &[]);
    let confidence = |x: usize| packed[SIDE * 64 + x] as u32 & 255;
    for half in [[63, 62, 61], [64, 65, 66]] {
        assert_eq!(confidence(half[0]), 0, "middle of channel");
        assert!((15..150).contains(&confidence(half[1])), "6m from centre");
        assert!(confidence(half[2]) > 230, "10m from centre");
    }
}

#[test]
fn dry_beach_collar_receives_the_same_exposure_as_the_incident_water() {
    use glam::Vec2;
    for mesh in [false, true] {
        let heights: Vec<_> = (0..N)
            .map(|i| {
                let h = if mesh { -8.0 } else { 0.05 * (254.0 - (i % SIDE) as f32 * 4.0) };
                [LEVEL + h, LEVEL]
            })
            .collect();
        let crossing = super::Crossing {
            a: Vec2::new(256., EXTENT),
            b: Vec2::new(256., 0.),
            level: LEVEL,
            source: 3,
        };
        let segments: &[_] = if mesh { std::slice::from_ref(&crossing) } else { &[] };
        let chart = super::chart(Vec2::ZERO, &heights, &vec![true; N], segments);
        let cell = |x: usize| chart.cells[64 * SIDE + x];
        let wet = cell(65);
        let dry = cell(62);
        let distance = |c: [f32; 4]| 64.0 - (((c[3] as u32 & !super::NATIVE_DRY) >> 8) as f32) / 128.0;
        assert!(distance(wet) > 4. && distance(dry) < -4. && dry[3] as u32 & 255 > 230);
        let exposure = |c: [f32; 4]| super::transmission(c[2] as u32, Vec2::X);
        assert!(
            exposure(wet) > 0.97 && exposure(dry) > 0.97,
            "mesh={mesh}, dry crest sees water-side exposure"
        );
    }
}

#[test]
fn native_dry_bank_owns_contiguous_low_terraces_without_crossing_survey_gaps_or_water_steps() {
    let terrain: Vec<_> = (0..N)
        .map(|i| {
            let x = (i % SIDE) as f32;
            [LEVEL + (0.029 * (x - 32.5)).clamp(-1.0, 0.28), LEVEL]
        })
        .collect();
    let tagged = |chart: &super::Chart, x: usize| chart.cells[64 * SIDE + x][3] as u32 & super::NATIVE_DRY != 0;
    for obstruction in 0..3 {
        let mut h = terrain.clone();
        let mut known = vec![true; N];
        for y in 0..SIDE {
            let i = y * SIDE + 64;
            match obstruction {
                0 => known[i] = false,
                1 => h[i] = [LEVEL + 1.28, LEVEL + 1.0],
                _ => h[i][0] = LEVEL + 0.55,
            }
        }
        let chart = super::chart(glam::Vec2::ZERO, &h, &known, &[]);
        assert!(
            chart.active && tagged(&chart, 37) && tagged(&chart, 62),
            "reaches a 28 cm terrace 118 m past shore"
        );
        assert!(!tagged(&chart, 30), "submerged bed");
        assert!(
            !tagged(&chart, 64) && !tagged(&chart, 67),
            "barrier {obstruction} and disconnected terrace"
        );
    }
}

#[test]
fn shoreward_waves_move_inward_on_opposing_beaches_and_cross_a_region_edge() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("shoreward test GPU");
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).expect("GPU device");
    let shoreward = include_str!("shaders/shoreward_wave.wgsl");
    let probe = r#"
@group(0) @binding(0) var terrain:texture_2d<f32>;
@group(0) @binding(1) var<storage,read_write> out:array<vec4<f32>>;
struct OceanSample { d:vec3<f32>, dx:vec3<f32>, dy:vec3<f32> }
var<private> test_time:f32;
var<private> deep_gain:f32;
var<private> incoming_on:bool;
fn water_fx_on(flag:u32)->bool {return incoming_on;}
fn ocean_shoreward_wave(p:vec2<f32>,level:f32)->ShorewardWave {
    return shoreward_directed_sample(terrain,p,level,vec2<f32>(test_time,1.0),1.0,vec2<f32>(0.));
}
fn ocean_height_eligibility(p:vec2<f32>,level:f32)->vec3<f32>{return vec3<f32>(deep_gain,0.0,0.0);}
fn ocean_band_sample(p:vec2<f32>,band:u32)->OceanSample {
    // A single incident swell travels east across BOTH measured beaches.
    let k=0.27;
    let phase=k*p.x-sqrt(9.81*k)*test_time;
    return OceanSample(vec3<f32>(0.,0.,0.09*cos(phase)),vec3<f32>(0.,0.,-0.09*k*sin(phase)),vec3<f32>(0.));
}
@compute @workgroup_size(8)
fn main(@builtin(global_invocation_id) id:vec3<u32>) {
    let row=id.y;
    if(row==85u){
        // One 8%-transmission bank admits laps without requiring breakers.
        // Keep the incident wave, shelf depth and geometry fixed for all
        // closed controls; only the shared phase advances between samples.
        let clock=-1.-f32(id.x)*0.41;
        let state=vec4f(clock,2.,0.,0.);
        var c=shoreward_directed_sample(terrain,vec2f(97.,160.),20.,state.xy,1.,vec2f(0.));
        c.surface.x*=.08/max(.08,c.transmission.x);c.transmission.x=.08;
        let head=c.surface.x*c.weight.x;
        out[row*128u+id.x]=vec4f(shore_lap_activity(c,head,.05,state),
            shore_break_disturbance(c,head,.05,state),
            shore_lap_activity(c,head,.05,vec4f(clock,2.,0.,1.)),
            shore_lap_activity(c,head,1.0,state));
        return;
    }
    if(row==84u){
        let st=vec2f(f32(id.x)*0.75,1.);
        let p=vec2f(98.,208.);
        let a=shoreward_directed_sample(terrain,p,20.,st,1.,vec2f(0.));
        let b=shoreward_directed_sample(terrain,p+vec2f(0.,2.),20.,st,1.,vec2f(0.));
        let c=shoreward_directed_sample(terrain,p+vec2f(0.,16.),20.,st,1.,vec2f(0.));
        let adjacent=shoreward_directed_sample(terrain,p+vec2f(0.,0.5),20.,st,1.,vec2f(0.));
        out[row*128u+id.x]=vec4f(a.surface.x,b.surface.x,c.surface.x,adjacent.surface.x);
        return;
    }
    if(row>=73u){
        let test=row-73u;
        let inland=array<f32,11>(0.5,1.0,2.0,3.0,8.0,1.0,1.0,1.0,1.0,1.0,-3.0)[test];
        let p=vec2<f32>(96.0-inland,160.0);
        var header=textureLoad(terrain,vec2<i32>(0,64),0);
        let rebase=select(0.0,256.0,test==9u);
        header.y-=rebase;
        let amplitude=select(1.0,0.0,test==7u);
        let level=select(20.0,30.0,test==8u);
        var wave=shoreward_directed_chart(terrain,header,p-vec2<f32>(0.0,rebase),level,
            vec2<f32>(f32(id.x)*0.085,amplitude),1.0,vec2<f32>(0.0));
        if(test==10u){
            let st=vec2<f32>(f32(id.x)*0.085,amplitude);
            let left=shoreward_directed_chart(terrain,header,p-vec2<f32>(0.02,0.0),level,st,1.0,vec2<f32>(0.0));
            let right=shoreward_directed_chart(terrain,header,p+vec2<f32>(0.02,0.0),level,st,1.0,vec2<f32>(0.0));
            out[row*128u+id.x]=vec4<f32>(shore_transport(wave),wave.surface.y,(right.surface.x-left.surface.x)/0.04,0.0);
            return;
        }
        if(test==6u){wave.transmission.x=0.10;}
        let slope=select(0.05,2.0,test==5u);
        let sheet=shore_runup(wave,inland*0.05,slope);
        out[row*128u+id.x]=vec4<f32>(sheet.coverage,sheet.foam,sheet.wetness,sheet.depth);
        return;
    }
    if(row>=25u){
        let section=(row-25u)%4u;
        let y=array<f32,4>(42.,64.,79.,104.)[section];
        let p=vec2<f32>(156.+0.5*f32(id.x),y);
        let wave=shoreward_directed_sample(terrain,p,20.,vec2<f32>(0.47*f32((row-25u)/4u),1.),1.,vec2<f32>(0.));
        let slope=wave.weight.x*wave.surface.yz+wave.surface.x*wave.weight.yz;
        let edge_slope=wave.surface.x*wave.weight.yz;
        out[row*128u+id.x]=vec4<f32>(wave.weight.x,length(slope),length(edge_slope),0.);
        return;
    }
    if(row>=23u){
        test_time=f32(id.x)*0.53;
        incoming_on=true;
        let p=vec2<f32>(select(116.,-116.,row==24u),410.);
        let h=ocean_height_sample(p,20.,0u).d.z;
        let g=ocean_shoreward_wave(p,20.).transmission.x;
        out[row*128u+id.x]=vec4<f32>(h,g,breaker_activity(h,0.12),breaker_activity(h,3.0));
        return;
    }
    if(row>=17u){
        test_time=f32(id.x)*0.53;
        deep_gain=select(0.,1.,row>=19u);
        incoming_on=row<21u;
        let px=select(-116.,116.,(row%2u)==0u);
        let s=ocean_height_sample(vec2<f32>(px,256.),20.,0u);
        out[row*128u+id.x]=vec4<f32>(s.d.z,s.dx.z,s.dy.z,0.);
        return;
    }
    var x=select(-116.,116.,(row%2u)==1u);
    if(row==7u){x=246.;}  // Deep water beyond coastal influence.
    if(row==8u){x=270.;}  // Beyond the local bathymetry chart.
    let level=select(20.,15.,row==6u); // Neighbor has a different sea level.
    var y=select(255.95,256.05,row>=2u);
    if(row==9u){x=96.+f32(id.x)*0.5;}
    if(row==14u){x=-116.;y=80.;}
    let rebase=select(0.,256.,row>=4u);
    let time=f32(id.x)*select(0.08,0.8,row==13u);
    let strength=select(select(select(1.,0.,row==10u),0.25,row==11u),2.,row==12u);
    var wave=shoreward_directed_sample(terrain,vec2<f32>(x,y),level,vec2<f32>(time,strength),1.,vec2<f32>(0.));
    if(row==4u || row==5u){
        let header=textureLoad(terrain,vec2<i32>(0,64),0);
        wave=shoreward_directed_chart(terrain,header-vec4<f32>(0.,rebase,0.,0.),vec2<f32>(x,y-rebase),level,vec2<f32>(time,strength),1.,vec2<f32>(0.));
    }
    if(row>=15u){
        let header=textureLoad(terrain,vec2<i32>(0,64),0);
        wave=shoreward_directed_chart(terrain,vec4<f32>(header.xyz,select(0.,0.25,row==16u)),vec2<f32>(x,y),level,vec2<f32>(time,1.),1.,vec2<f32>(0.));
    }
    out[row*128u+id.x]=vec4<f32>(wave.weight.x,wave.surface);
    if(row==14u){
        // The wave has a genuine transverse slope. Check that missing rows
        // do not add a fictitious slope to the underlying straight contour.
        out[row*128u+id.x].w=wave.distance_gradient.y;
    }
}
"#;
    let common = include_str!("shaders/common.wgsl");
    let blend = &common[common.find("fn ocean_mix_shoreward(").unwrap()..common.find("// Artistic deep-water").unwrap()];
    let gain = &common[common.find("fn ocean_height_sample_factor(").unwrap()..common.find("// The cubic-reconstructed").unwrap()];
    let swash = include_str!("shaders/water_sim.wgsl");
    let breaker = &swash[swash.find("fn breaker_activity(").unwrap()..swash.find("@compute @workgroup_size").unwrap()];
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("shoreward propagation probe"),
        source: wgpu::ShaderSource::Wgsl(
            format!("{shoreward}\n{breaker}\n{probe}\n{blend}\nconst BROAD_HEIGHT_GAIN:f32=3.0;\n{gain}").into(),
        ),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &shader,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let texture = device.create_texture_with_data(
        &queue,
        &wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: SIDE as u32,
                height: SIDE as u32 + 65,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        bytemuck::cast_slice(&coast_atlas()),
    );
    let bytes = 86 * 128 * 16;
    let result = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: bytes,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: crate::readback::readback_size(bytes),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let view = texture.create_view(&Default::default());
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: result.as_entire_binding(),
            },
        ],
    });
    let mut commands = device.create_command_encoder(&Default::default());
    {
        let mut pass = commands.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(16, 86, 1);
    }
    commands.copy_buffer_to_buffer(&result, 0, &read, 0, bytes);
    queue.submit([commands.finish()]);
    read.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let data = crate::readback::f32x4s(&read.get_mapped_range(..).unwrap());
    assert!(
        data[6 * 128..9 * 128].iter().all(|sample| *sample == [0.0; 4]),
        "offshore and other water planes keep the incident sea"
    );
    let row = |index: usize| &data[index * 128..(index + 1) * 128];
    // A short crest stays continuous at sub-metre spacing. Its amplitude
    // and timing vary across the frontage. Compare the adjacent sample to
    // a patch sixteen metres away, even after accounting for arrival lag.
    let correlation = |channel: usize, lag: i32| {
        let samples = row(84);
        let count = samples.len() - 4;
        let here = &samples[2..2 + count];
        let start = (2 + lag) as usize;
        let other = &samples[start..start + count];
        let mean_a = here.iter().map(|s| s[0]).sum::<f32>() / count as f32;
        let mean_b = other.iter().map(|s| s[channel]).sum::<f32>() / count as f32;
        let (mut norm_a, mut norm_b, mut cross) = (0., 0., 0.);
        for (left, right) in here.iter().zip(other) {
            let (a, b) = (left[0] - mean_a, right[channel] - mean_b);
            norm_a += a * a;
            norm_b += b * b;
            cross += a * b;
        }
        cross / (norm_a * norm_b).sqrt()
    };
    let nearby = correlation(3, 0);
    let best = |channel| (-2..=2).map(|lag| correlation(channel, lag)).fold(f32::NEG_INFINITY, f32::max);
    let local = best(1);
    let distant = best(2);
    eprintln!("along-bank crest correlation: 0.5 m {nearby:.3}, 2 m {local:.3}, 16 m {distant:.3}");
    assert!(
        nearby > 0.94 && local > 2. / 3. && distant < 0.85 && nearby - distant > 0.20 && local > distant,
        "crest coherence: {nearby}, {local}, {distant}"
    );
    let lap = row(85);
    let nonbreaking_laps = lap.iter().filter(|v| v[0] > 0.25 && v[1] < 0.01).count();
    assert!(
        (8..72).contains(&nonbreaking_laps),
        "intermittent sheltered laps: {nonbreaking_laps}"
    );
    assert!(lap.iter().all(|v| v[2] == 0.0 && v[3] == 0.0), "held or deep water stirred");
    let sheet = |i: usize| row(73 + i);
    for i in 0..4 {
        assert!(
            sheet(i)
                .iter()
                .all(|v| v.iter().all(|x| x.is_finite()) && (0.0..=1.0).contains(&v[0]) && v[2] >= v[0] - 1e-5)
        );
    }
    for i in [4, 5, 6, 7, 8] {
        assert!(
            sheet(i).iter().all(|v| *v == [0.; 4]),
            "far inland, steep wall, sheltered, zero waves, foreign water level; case {i}"
        );
    }
    for (a, b) in sheet(1).iter().zip(sheet(9)) {
        assert!(a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.0001), "256 m origin shift");
    }
    assert!(
        sheet(10).iter().any(|v| v[0] > 0.5) && sheet(10).iter().any(|v| v[0] < -0.5),
        "phase drives both uprush and backwash"
    );
    assert!(
        sheet(10).iter().all(|v| (v[1] - v[2]).abs() < 0.0003),
        "steepening preserves analytic surface derivatives"
    );
    let floods = |i: usize| sheet(i).iter().filter(|v| v[0] > 0.5).count();
    assert!(
        floods(0) > floods(1) && floods(1) > floods(2),
        "wet frames moving inland: {} {} {}",
        floods(0),
        floods(1),
        floods(2)
    );
    // A real sequence: flooded dry sand, followed by retreat with flecks,
    // followed by wet sand after those flecks have disappeared.
    let cycle = sheet(1);
    let flood = cycle.iter().position(|v| v[0] > 0.9).expect("sheet reaches one metre inland");
    let retreat = flood
        + cycle[flood..]
            .iter()
            .position(|v| v[0] < 0.05 && v[1] > 0.15 && v[2] > 0.65)
            .expect("retreat with residue");
    assert!(
        cycle[retreat..].iter().any(|v| v[0] < 0.05 && v[1] < 0.02 && v[2] > 0.25),
        "wetness outlasts retreat foam"
    );
    eprintln!(
        "5% beach, 128 frames: covered 0.5 / 1 / 2 / 3 m inland on {} / {} / {} / {} frames",
        floods(0),
        floods(1),
        floods(2),
        floods(3)
    );
    // Sections 42 and 64 m lie 38 and 16 m beyond the actual endpoint.
    // Every sample must be quiet there. The 79 m section, just 1 m from
    // the last observed edge, is legitimately inside the survey filter.
    let mesh_rows = &data[25 * 128..73 * 128];
    let unsurveyed = mesh_rows.chunks_exact(128).enumerate().filter(|(i, _)| i % 4 < 2);
    assert!(
        unsurveyed.flat_map(|(_, r)| r).all(|s| s[0] == 0. && s[1] < 1e-6),
        "a false front extends beyond the mesh endpoint"
    );
    let max_slope = mesh_rows.iter().map(|s| s[1]).fold(0., f32::max);
    let max_edge_slope = mesh_rows.iter().map(|s| s[2]).fold(0., f32::max);
    eprintln!("supported open-mesh slope {max_slope:.4}, contribution from chart coverage gradient {max_edge_slope:.4}");
    // The complete supported wave should stay below a 1:7 grade; its survey
    // weight alone should contribute less than a 1:100 tilt at an endpoint.
    assert!(
        max_slope < 1. / 7. && max_edge_slope < 0.01,
        "mesh endpoint: physical {max_slope}, coverage {max_edge_slope}"
    );
    assert!(row(28)[24][0] > 0.70, "the measured side of the bank still steers");
    assert!(row(25)[32][0] < 0.01, "a line extended 38m past the bank cannot steer");
    let rms_height = |r: usize| (row(r).iter().map(|s| s[0] * s[0]).sum::<f32>() / 128.).sqrt();
    let breaking_frames = |r: usize| row(r).iter().filter(|s| s[2] > 0.05).count();
    eprintln!(
        "same EEP / 12cm water depth, exposed vs enclosed: amplitude transmission {:.3} / {:.3}, surface RMS {:.4} / {:.4}m, breaking frames {} / {} of 128",
        row(23)[0][1],
        row(24)[0][1],
        rms_height(23),
        rms_height(24),
        breaking_frames(23),
        breaking_frames(24)
    );
    assert!(row(23)[0][1] > 0.99 && row(24)[0][1] < 0.14);
    assert!(rms_height(23) > 0.035 && rms_height(24) < rms_height(23) * 0.18);
    assert!(breaking_frames(23) > 10 && breaking_frames(24) == 0);
    assert!(
        row(23).iter().all(|s| s[3] == 0.0),
        "deep water at a quay cannot break simply because it is near land"
    );
    assert!(row(10).iter().all(|s| *s == [0.; 4]), "zero macro strength");
    for (index, reference, amplitude) in [(11, 3, 0.25), (12, 2, 2.0)] {
        for (a, b) in row(index).iter().zip(row(reference)) {
            assert!((a[1] - b[1] * amplitude).abs() < 1e-5);
        }
    }
    assert!(row(15).iter().all(|s| *s == [0.; 4]), "first frame keeps incident water");
    for (start, full) in row(16).iter().zip(row(2)) {
        assert!(
            (start[0] - full[0] * 0.25).abs() < 1e-5 && start[1..] == full[1..],
            "arrival changes only the blend"
        );
    }
    // Net propagation of the rendered broad field, including the oppositely
    // travelling incident wave. Repeat with the supported 3x height gain.
    let flux = |i| row(i).windows(3).map(|w| -(w[2][0] - w[0][0]) * w[1][1]).sum::<f32>();
    for (side, sign) in [(0, 1.0), (1, -1.0)] {
        let near = flux(17 + side);
        let supported = flux(19 + side);
        assert!(near * sign > 0.0 && supported * sign > 0.0, "shore {side}: {near}, {supported}");
        assert!(
            (supported / near - 9.0).abs() < 0.0002,
            "gain must not reverse shoreward propagation"
        );
        assert!(flux(21 + side) > 0.0, "disabled control follows the incident swell");
    }
    let rms = (row(13).iter().map(|s| s[1] * s[1]).sum::<f32>() / 128.).sqrt();
    assert!((0.050..0.075).contains(&rms), "coastal train {rms}m RMS");
    let ramp = row(9);
    assert!(ramp[0][0] > 0.81 && ramp[0][0] <= 0.821);
    assert!(ramp[127][0] < 0.001);
    assert!(
        ramp.windows(2).all(|s| (-0.0121..=0.00001).contains(&(s[1][0] - s[0][0]))),
        "smooth half-metre approach"
    );
    assert!(
        row(14).iter().all(|s| s[0] > 0.05 && s[3].abs() < 0.00005),
        "coverage edge must not tilt the measured shore normal"
    );
    for (side, sign) in [(0, 1.0), (1, -1.0)] {
        // For a traveling height h(x-vt), -h_t h_x points with the moving crest.
        let samples = &data[side * 128..(side + 1) * 128];
        let mut flux = 0.0;
        let mut energy = 0.0;
        for f in samples.windows(3) {
            assert!(f[1][0] > 0.05);
            let temporal_change = f[2][1] - f[0][1];
            let propagation = -temporal_change * f[1][2];
            flux += sign * propagation;
            energy += propagation.abs();
        }
        assert!(
            energy > 1e-4 && flux > 0.9 * energy,
            "side {side}: shoreward flux {flux}, total {energy}"
        );
        for t in 0..128 {
            let left = data[side * 128 + t];
            let right = data[(side + 2) * 128 + t];
            let rebased = data[(side + 4) * 128 + t];
            for channel in 0..4 {
                assert!((left[channel] - right[channel]).abs() < 0.003, "region edge");
                assert!((right[channel] - rebased[channel]).abs() < 0.0001, "region rebase");
            }
        }
    }
}

#[test]
fn incident_shelter_stops_at_unknown_terrain_and_foreign_water_planes() {
    use glam::Vec2;
    let origin = Vec2::ZERO;
    let place = 64 * SIDE + 64;
    let mut heights = vec![[LEVEL - 1., LEVEL]; N];
    for row in heights.chunks_exact_mut(SIDE) {
        row[69] = [LEVEL + 2., LEVEL];
    }
    let known = vec![true; N];
    let build = |h: &[_], seen: &[_]| super::chart(origin, h, seen, &[]).cells[place][2] as u32;
    let wall = build(&heights, &known);
    assert!(wall & 255 > 32);
    assert!(super::transmission(wall, Vec2::X) < super::transmission(wall, -Vec2::X));
    let mut streamed = known.clone();
    for y in 0..SIDE {
        streamed[y * SIDE + 66] = false;
        heights[y * SIDE + 66][1] += 1.;
    }
    assert_eq!(build(&heights, &known), 0);
    for y in 0..SIDE {
        heights[y * SIDE + 66][1] = LEVEL;
    }
    assert_eq!(build(&heights, &streamed), 0);
}

#[test]
fn a_sheltered_pond_stays_active_when_its_banks_have_no_preferred_direction() {
    let mut bed = vec![[LEVEL + 1., LEVEL]; N];
    let index = 64 * SIDE + 64;
    bed[index][0] = LEVEL - 0.5;
    let chart = super::chart(glam::Vec2::ZERO, &bed, &vec![true; N], &[]);
    let c = chart.cells[index];
    assert_eq!(c[3] as u32 & 255, 0, "banks cancel at the centre");
    assert!(super::transmission(c[2] as u32, glam::Vec2::ZERO) < 0.081);
    assert!(chart.active, "this chart must reach the renderer even without a directed front");
}

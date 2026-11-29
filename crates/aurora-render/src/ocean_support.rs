//! Independent render-only height certification on a fixed two-metre lattice.
use std::sync::Arc;
pub const SIZE: usize = 384;
pub const CELL: f32 = 2.0;
pub const EXTENT: f32 = SIZE as f32 * CELL;
#[derive(Clone, Debug)]
pub struct Support {
    pub origin: [f32; 2],
    /// Same-plane eligibility controls; invalid support has zero eligibility.
    pub controls: Arc<[[f32; 2]]>,
}
/// Each input is an explicitly known [bed, plane], or unknown. Radius four
/// covers the same moved-XY bilinear bed corners as the original proof.
pub fn controls(bed: &[Option<[f32; 2]>]) -> Arc<[[f32; 2]]> {
    assert_eq!(bed.len(), SIZE * SIZE);
    let mut horizontal = vec![[0.0_f32; 4]; SIZE * SIZE];
    for y in 0..SIZE {
        for x in 4..SIZE - 4 {
            let mut v = [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, 1.0];
            for dx in x - 4..=x + 4 {
                match bed[y * SIZE + dx] {
                    Some([h, p]) if h.is_finite() && p.is_finite() && (p - h).is_finite() => {
                        v[0] = v[0].min(p - h);
                        v[1] = v[1].min(p);
                        v[2] = v[2].max(p);
                    }
                    _ => v[3] = 0.0,
                }
            }
            horizontal[y * SIZE + x] = v;
        }
    }
    let mut out = vec![[0.0; 2]; SIZE * SIZE];
    for y in 4..SIZE - 4 {
        for x in 4..SIZE - 4 {
            let mut v = [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, 1.0];
            for dy in y - 4..=y + 4 {
                let h = horizontal[dy * SIZE + x];
                v[0] = v[0].min(h[0]);
                v[1] = v[1].min(h[1]);
                v[2] = v[2].max(h[2]);
                v[3] = v[3].min(h[3]);
            }
            if v[3] > 0.0 && v[1] == v[2] {
                let t = ((v[0] - 6.0) / 4.0).clamp(0.0, 1.0);
                out[y * SIZE + x] = [v[1], t * t * (3.0 - 2.0 * t)];
            }
        }
    }
    out.into()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn water_ocean_support_explicit_unknown_dry_mixed_finite_and_deep() {
        let center = SIZE / 2 * SIZE + SIZE / 2;
        for (depth, expected) in [(0., 0.), (6., 0.), (8., 0.5), (10., 1.), (100., 1.)] {
            assert_eq!(controls(&vec![Some([20. - depth, 20.]); SIZE * SIZE])[center], [20., expected]);
        }
        for bad in [
            None,
            Some([f32::NAN, 20.]),
            Some([0., f32::INFINITY]),
            Some([20., 20.]),
            Some([0., 21.]),
        ] {
            let mut bed = vec![Some([0., 20.]); SIZE * SIZE];
            bed[center] = bad;
            let values = controls(&bed);
            for dy in -4isize..=4 {
                for dx in -4isize..=4 {
                    assert_eq!(values[(center as isize + dy * SIZE as isize + dx) as usize][1], 0.);
                }
            }
        }
    }
    #[test]
    fn water_ocean_support_separable_matches_radius_four() {
        let mut bed = vec![Some([0.0, 20.0]); SIZE * SIZE];
        bed[50 * SIZE + 50] = None;
        bed[60 * SIZE + 60] = Some([0.0, 21.0]);
        bed[70 * SIZE + 70] = Some([13.0, 20.0]);
        let start = std::time::Instant::now();
        let result = controls(&bed);
        eprintln!(
            "384-square support filter {:?}, controls {} bytes",
            start.elapsed(),
            result.len() * 8
        );
        for y in 40..80 {
            for x in 40..80 {
                let mut d = f32::INFINITY;
                for yy in y - 4..=y + 4 {
                    for xx in x - 4..=x + 4 {
                        match bed[yy * SIZE + xx] {
                            Some([h, 20.0]) => d = d.min(20.0 - h),
                            _ => d = 0.0,
                        }
                    }
                }
                let t = ((d - 6.0) / 4.0).clamp(0.0, 1.0);
                assert_eq!(result[y * SIZE + x][1], t * t * (3.0 - 2.0 * t));
            }
        }
    }
}

#[cfg(test)]
mod gpu_tests {
    use super::*;
    use crate::pipeline_cache::CachedPipelines;
    #[test]
    fn water_ocean_support_actual_upload_metadata_invalidation_quality_gpu() {
        let _lock = crate::test_gpu::lock();
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
        eprintln!("support upload GPU {:?}", adapter.get_info());
        let shader=device.create_shader_module(wgpu::ShaderModuleDescriptor{label:Some("support publication metadata"),source:wgpu::ShaderSource::Wgsl(r#"
@group(0) @binding(0) var support:texture_2d<f32>;
@group(0) @binding(1) var<storage,read_write> result:array<vec2<f32>>;
@compute @workgroup_size(1) fn main(){result[0]=textureLoad(support,vec2<i32>(0,384),0).xy;result[1]=textureLoad(support,vec2<i32>(1,384),0).xy;result[2]=textureLoad(support,vec2<i32>(192,192),0).xy;}
"#.into())});
        let pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let out = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 24,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 24,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut gpu = crate::water_effects::WaterGpu::new(&device, 128);
        let support = Arc::new(Support {
            origin: [-416., -352.],
            controls: controls(&vec![Some([0., 20.]); SIZE * SIZE]),
        });
        let mut ground = crate::WaterGround {
            origin: [-80.; 2],
            extent: 160.,
            heights: vec![[0., 20.]; 4096].into(),
            ..Default::default()
        };
        for (step, quality, valid) in [(0, 1, false), (1, 1, true), (2, 3, true), (3, 3, false), (4, 0, false)] {
            ground.ocean_support = valid.then(|| support.clone());
            gpu.prepare(
                &device,
                &queue,
                crate::WaterEffects {
                    quality,
                    experimental_ocean: true,
                    ..Default::default()
                },
                step as f32,
                glam::Vec2::ZERO,
                &ground,
                &[],
                &[],
            );
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &pipeline.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&gpu.support_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: out.as_entire_binding(),
                    },
                ],
            });
            let mut encoder = device.create_command_encoder(&Default::default());
            {
                let mut pass = encoder.begin_compute_pass(&Default::default());
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, &group, &[]);
                pass.dispatch_workgroups(1, 1, 1);
            }
            encoder.copy_buffer_to_buffer(&out, 0, &readback, 0, 24);
            queue.submit([encoder.finish()]);
            readback.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            let mapped = readback.get_mapped_range(..).unwrap();
            let values: Vec<f32> = mapped.as_chunks::<4>().0.iter().map(|b| f32::from_ne_bytes(*b)).collect();
            assert_eq!(values[2], if valid { 1. } else { 0. });
            if valid {
                assert_eq!(&values[..2], &support.origin);
                assert_eq!(&values[4..6], &[20., 1.]);
            }
            drop(mapped);
            readback.unmap();
        }
    }
    #[test]
    fn water_postmatched_support_actual_upload_height_pulse_gpu() {
        let _lock = crate::test_gpu::lock();
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
        eprintln!("support upload GPU {:?}", adapter.get_info());
        let common = crate::COMMON_SHADER.replace("\r\n", "\n");
        let weights = &common[common.find("fn ocean_weights(").unwrap()..common.find("fn ocean_endpoint_sample(").unwrap()];
        let height = &common[common.find("const BROAD_HEIGHT_GAIN:").unwrap()..common.find("fn ocean_height_sample(").unwrap()];
        let source = format!(
            "{} {} {}",
            r#"
@group(0) @binding(0) var support:texture_2d<f32>;
@group(0) @binding(1) var<storage,read_write> result:array<vec2<f32>>;
struct OceanSample {d:vec3<f32>,dx:vec3<f32>,dy:vec3<f32>}
fn ocean_support_load(index:u32)->vec2<f32>{
 if(index<2u){return textureLoad(support,vec2<i32>(i32(index),384),0).xy;}
 let i=index-2u;return textureLoad(support,vec2<i32>(i32(i%384u),i32(i/384u)),0).xy;
}
fn water_fx_on(flag:u32)->bool { return false; }
fn ocean_mix_shoreward(p:vec2<f32>,level:f32,s:OceanSample)->OceanSample { return s; }
// Controlled fixed nonzero coefficient isolates the actual height-gain path.
// This is not a real-FFT/full-color or temporal rasterization reproduction.
fn ocean_band_sample(p:vec2<f32>,band:u32)->OceanSample {
 return OceanSample(vec3<f32>(0.0,0.0,0.125),vec3<f32>(0.0,0.0,0.02),vec3<f32>(0.0,0.0,-0.03));
}
"#,
            weights,
            height
        ) + r#"
@compute @workgroup_size(1) fn main(){
 result[0]=textureLoad(support,vec2<i32>(0,384),0).xy;
 result[1]=textureLoad(support,vec2<i32>(1,384),0).xy;
 result[2]=textureLoad(support,vec2<i32>(192,192),0).xy;
 let s=ocean_height_sample_factor(vec2<f32>(0.0),20.0,0u,vec3<f32>(1.0,0.0,0.0));
 result[3]=vec2<f32>(s.d.z,s.dx.z);
}"#;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("actual support publication and height multiplier"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let out = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 32,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 32,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut gpu = crate::water_effects::WaterGpu::new(&device, 128);
        let support = Arc::new(Support {
            origin: [-416., -352.],
            controls: controls(&vec![Some([0., 20.]); SIZE * SIZE]),
        });
        let mut ground = crate::WaterGround {
            origin: [-80.; 2],
            extent: 160.,
            heights: vec![[0., 20.]; 4096].into(),
            ..Default::default()
        };
        for (step, quality, valid) in [(0, 1, true), (1, 1, false), (2, 1, true)] {
            ground.ocean_support = valid.then(|| support.clone());
            gpu.prepare(
                &device,
                &queue,
                crate::WaterEffects {
                    quality,
                    experimental_ocean: true,
                    ..Default::default()
                },
                8.0,
                glam::Vec2::ZERO,
                &ground,
                &[],
                &[],
            );
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &pipeline.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&gpu.support_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: out.as_entire_binding(),
                    },
                ],
            });
            let mut encoder = device.create_command_encoder(&Default::default());
            {
                let mut pass = encoder.begin_compute_pass(&Default::default());
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, &group, &[]);
                pass.dispatch_workgroups(1, 1, 1);
            }
            encoder.copy_buffer_to_buffer(&out, 0, &readback, 0, 32);
            queue.submit([encoder.finish()]);
            readback.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            let mapped = readback.get_mapped_range(..).unwrap();
            let values: Vec<f32> = mapped.as_chunks::<4>().0.iter().map(|b| f32::from_ne_bytes(*b)).collect();
            assert_eq!(values[2], if valid { 1. } else { 0. });
            if valid {
                assert_eq!(&values[..2], &support.origin);
                assert_eq!(&values[4..6], &[20., 1.]);
            }
            let expected = if valid { 0.375 } else { 0.125 };
            assert!((values[6] - expected).abs() < 1e-6);
            assert!((values[7] - if valid { 0.06 } else { 0.02 }).abs() < 1e-6);
            eprintln!(
                "POSTMATCHED_GPU step={step} quality={quality} fixed_time=8 support={valid} height={} dx_z={}; actual production eligibility and gain, controlled coefficient",
                values[6], values[7]
            );
            drop(mapped);
            readback.unmap();
        }
    }
}

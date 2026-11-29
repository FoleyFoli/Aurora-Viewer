//! Prefilter the planar water capture for the unresolved FFT slope distribution.
use crate::pipeline_cache::CachedPipelines;

pub(crate) struct ReflectionMips {
    pub sampled: wgpu::TextureView,
    pipeline: wgpu::ComputePipeline,
    inputs: wgpu::BindGroup,
    groups: [u32; 2],
}

impl ReflectionMips {
    /// The planar capture allocator guarantees at least sixteen pixels on both axes.
    pub(crate) fn new(device: &wgpu::Device, width: u32, height: u32, sampler: &wgpu::Sampler) -> (wgpu::TextureView, Self) {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ocean planar reflection"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 5,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING,
            view_formats: &[],
        });
        let levels: [_; 5] = std::array::from_fn(|i| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                base_mip_level: i as u32,
                mip_level_count: Some(1),
                ..Default::default()
            })
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("water capture area filter"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/water_reflection_mips.wgsl").into()),
        });
        let pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
            label: Some("water capture area filter"),
            layout: None,
            module: &shader,
            entry_point: Some("downsample"),
            compilation_options: Default::default(),
            cache: None,
        });
        let view = |binding, i: usize| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(&levels[i]),
        };
        let inputs = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("water capture levels"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                view(0, 0),
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
                view(2, 1),
                view(3, 2),
                view(4, 3),
                view(5, 4),
            ],
        });
        let sampled = texture.create_view(&wgpu::TextureViewDescriptor {
            usage: Some(wgpu::TextureUsages::TEXTURE_BINDING),
            ..Default::default()
        });
        (
            levels[0].clone(),
            Self {
                sampled,
                pipeline,
                inputs,
                groups: [(width / 2).div_ceil(8), (height / 2).div_ceil(8)],
            },
        )
    }

    pub(crate) fn encode(&self, encoder: &mut wgpu::CommandEncoder) {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("prefilter water reflection"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.inputs, &[]);
        pass.dispatch_workgroups(self.groups[0], self.groups[1], 4);
    }
}

#[cfg(test)]
#[path = "water_reflection_mips_tests.rs"]
mod tests;

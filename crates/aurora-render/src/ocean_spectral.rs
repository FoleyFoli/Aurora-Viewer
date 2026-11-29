//! Periodic slope and displacement mipmaps consumed by the water optics.
use crate::pipeline_cache::CachedPipelines;
pub(crate) struct Spectral {
    pub view: wgpu::TextureView,
    #[cfg(test)]
    pub texture: wgpu::Texture,
    pub sampler: wgpu::Sampler,
    pipelines: [wgpu::ComputePipeline; 2],
    groups: [Vec<wgpu::BindGroup>; 2],
    /// The broad spectral field has separate admission. Wind ripples run with the FFT.
    pub enabled: bool,
}
impl Spectral {
    pub fn new(device: &wgpu::Device, field: &wgpu::Buffer, params: &wgpu::Buffer) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ocean displacement and slope mips"),
            size: wgpu::Extent3d {
                width: 128,
                height: 128,
                depth_or_array_layers: 5,
            },
            mip_level_count: 8,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ocean spectral repeat trilinear"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("spectral raw mip generation"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/ocean_spectral_build.wgsl").into()),
        });
        let pipelines = ["base", "mip"].map(|entry| {
            device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: None,
                module: &shader,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        });
        // Bind just the two ripple layers when the broad optical field is inactive.
        // Omitting those layers from the view also skips their reduction work.
        let groups = [3, 0].map(|first_layer| {
            let levels: Vec<_> = (0..8)
                .map(|i| {
                    texture.create_view(&wgpu::TextureViewDescriptor {
                        dimension: Some(wgpu::TextureViewDimension::D2Array),
                        base_array_layer: first_layer,
                        array_layer_count: Some(5 - first_layer),
                        base_mip_level: i,
                        mip_level_count: Some(1),
                        ..Default::default()
                    })
                })
                .collect();
            let mut groups = vec![device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("spectral base"),
                layout: &pipelines[0].get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: field.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: params.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&levels[0]),
                    },
                ],
            })];
            for i in 1..8 {
                groups.push(device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("spectral mip"),
                    layout: &pipelines[1].get_bind_group_layout(0),
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(&levels[i]),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: wgpu::BindingResource::TextureView(&levels[i - 1]),
                        },
                    ],
                }));
            }
            groups
        });
        Self {
            #[cfg(test)]
            texture,
            view,
            sampler,
            pipelines,
            groups,
            enabled: false,
        }
    }
    pub fn encode(&self, encoder: &mut wgpu::CommandEncoder) {
        let layers = if self.enabled { 5 } else { 2 };
        for (i, group) in self.groups[usize::from(self.enabled)].iter().enumerate() {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("spectral raw field mip"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipelines[usize::from(i != 0)]);
            pass.set_bind_group(0, group, &[]);
            let n = (128u32 >> i).div_ceil(8);
            pass.dispatch_workgroups(n, n, if i == 0 { 1 } else { layers });
        }
    }
}

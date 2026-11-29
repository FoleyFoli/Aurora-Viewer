//! Rasterize local avatar contacts and wider vessel wave trains into separate water-atlas strips.

use crate::pipeline_cache::CachedPipelines;

pub(crate) struct WakeGpu {
    pipeline: wgpu::RenderPipeline,
    group: wgpu::BindGroup,
    query_pipeline: wgpu::ComputePipeline,
    query_group: wgpu::BindGroup,
    query_result: wgpu::Buffer,
    uniform: wgpu::Buffer,
    camera_offset: u64,
}

impl WakeGpu {
    pub fn new(
        device: &wgpu::Device,
        uniform: &wgpu::Buffer,
        events: &wgpu::Buffer,
        ground: &wgpu::TextureView,
        atlas: &wgpu::TextureView,
        camera_offset: u64,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("swept water displacement"),
            source: wgpu::ShaderSource::Wgsl(crate::water_shader_source(
                &["water_wake.wgsl"],
                include_str!("shaders/water_wake.wgsl"),
            )),
        });
        let additive = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let pipeline = device.create_render_pipeline_cached(&wgpu::RenderPipelineDescriptor {
            label: Some("water wake atlas"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_wake"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_wake"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba16Float,
                    blend: Some(wgpu::BlendState {
                        color: additive,
                        alpha: additive,
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("swept water contacts"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: events.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(ground),
                },
            ],
        });
        let query_pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
            label: Some("camera vessel height"),
            layout: None,
            module: &shader,
            entry_point: Some("query_vessel_height"),
            compilation_options: Default::default(),
            cache: None,
        });
        let query_result = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("camera vessel height"),
            size: 4,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let query_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("camera vessel height"),
            layout: &query_pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(atlas),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: query_result.as_entire_binding(),
                },
            ],
        });
        Self {
            pipeline,
            group,
            query_pipeline,
            query_group,
            query_result,
            uniform: uniform.clone(),
            camera_offset,
        }
    }

    /// Rasterize contact and vessel strips before the caller restores the coarse strip.
    pub fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        atlas: &wgpu::TextureView,
        size: u32,
        events: u32,
        vessels: std::ops::Range<u32>,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("avatar water furrows"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: atlas,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        if events > 0 {
            pass.set_viewport(0.0, size as f32, size as f32, size as f32, 0.0, 1.0);
            pass.set_scissor_rect(0, size, size, size);
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.group, &[]);
            pass.draw(0..6, 0..events);
        }
        if !vessels.is_empty() {
            pass.set_viewport(0.0, (2 * size) as f32, size as f32, size as f32, 0.0, 1.0);
            pass.set_scissor_rect(0, 2 * size, size, size);
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.group, &[]);
            pass.draw(0..6, vessels);
        }
    }

    pub fn query_camera(&self, encoder: &mut wgpu::CommandEncoder) {
        // The scene uniform was zeroed by prepare. Keep active frames on
        // this same command buffer so reflection, depth and color see one tide.
        let mut query = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("camera vessel height"),
            timestamp_writes: None,
        });
        query.set_pipeline(&self.query_pipeline);
        query.set_bind_group(0, &self.query_group, &[]);
        query.dispatch_workgroups(1, 1, 1);
        drop(query);
        encoder.copy_buffer_to_buffer(&self.query_result, 0, &self.uniform, self.camera_offset, 4);
    }
}

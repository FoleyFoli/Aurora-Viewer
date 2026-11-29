//! Inputs to the optional dock replay. Each CSV row comes from a viewer
//! contact producer (world XYZT, motion and effect parameters).
use crate::water_effects::{WaterEffects, WaterEvent, WaterGpu, WaterGround};
use glam::Vec2;
use std::path::Path;

pub(super) struct Dock {
    records: Vec<WaterEvent>,
    control: bool,
    start: f32,
}

impl Dock {
    pub(super) fn read() -> Option<Self> {
        let filename = std::env::var_os("AURORA_DOCK_EVENTS")?;
        let contents = std::fs::read_to_string(Path::new(&filename)).expect("dock event CSV");
        let mut records = Vec::new();
        for line in contents.lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let fields: Vec<f32> = line.split(',').map(|v| v.trim().parse().expect("numeric event field")).collect();
            assert_eq!(fields.len(), 12);
            assert!(fields.iter().all(|v| v.is_finite()));
            records.push(WaterEvent {
                position: fields[0..4].try_into().unwrap(),
                motion: fields[4..8].try_into().unwrap(),
                params: fields[8..12].try_into().unwrap(),
            });
        }
        let first = records.first().expect("at least one event for a paired replay").position[3];
        let start = (first * 30.).floor() / 30. - 0.1;
        Some(Self {
            records,
            control: std::env::var("AURORA_DOCK_CONTROL").as_deref() == Ok("1"),
            start,
        })
    }

    pub(super) fn time(&self, frame: usize) -> f32 {
        self.start + frame as f32 / 15.
    }

    pub(super) fn field(
        &self,
        gpu: &mut WaterGpu,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        eye: Vec2,
        ground: &WaterGround,
        settings: WaterEffects,
        time: f32,
    ) {
        let active = if self.control {
            vec![]
        } else {
            self.records
                .iter()
                .copied()
                .filter(|e| (0.0..2.0).contains(&(time - e.position[3])))
                .collect::<Vec<_>>()
        };
        gpu.prepare(device, queue, settings, time, eye, ground, &active, &[]);
        let mut commands = device.create_command_encoder(&Default::default());
        gpu.encode(&mut commands);
        queue.submit([commands.finish()]);
    }
}

pub(super) fn draw_particles(
    enc: &mut wgpu::CommandEncoder,
    pipeline: &wgpu::RenderPipeline,
    groups: &[wgpu::BindGroup],
    color: &wgpu::TextureView,
    depth: &wgpu::TextureView,
    gpu: &WaterGpu,
    above: bool,
) {
    let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(if above { "dock spray above water" } else { "dock bubbles before refraction" }),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: color, depth_slice: None, resolve_target: None,
            ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
        })],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: depth, depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
            stencil_ops: None,
        }),
        ..Default::default()
    });
    pass.set_pipeline(pipeline);
    for (i, group) in groups.iter().enumerate() {
        pass.set_bind_group(i as u32, group, &[]);
    }
    let vertices = crate::water_effects::WATER_PARTICLE_VERTICES;
    pass.draw(0..vertices, 0..gpu.ordinary_particles);
    if above && gpu.particles > gpu.ordinary_particles {
        let start = gpu.first_vessel_particle;
        pass.draw(0..vertices, start..start + (gpu.particles - gpu.ordinary_particles));
    }
}

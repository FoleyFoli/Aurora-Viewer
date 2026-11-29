//! Offline-only numeric observer. Never writes normal color/depth/history targets.
use super::*;
use std::sync::atomic::AtomicU8;

const IDLE: u8 = 0;
const ENCODED: u8 = 1;
const WAITING: u8 = 2;
const MAPPED: u8 = 3;
const FAILED: u8 = 4;
const LIMIT: u32 = 8;

#[derive(Default)]
pub(super) struct Probe {
    start: Option<Instant>,
    sent: u32,
    refused: bool,
    finished: bool,
    last_pose: Option<([f32; 16], [f32; 16])>,
    resources: Option<Resources>,
}
struct Resources {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    readback: wgpu::Buffer,
    row: u32,
    size: (u32, u32),
    hardware: wgpu::RenderPipeline,
    portable: Option<wgpu::RenderPipeline>,
    state: Arc<AtomicU8>,
    metadata: String,
}

fn sample_supported(samples: u32) -> bool {
    samples == 1
}
fn vertex_contract(portable: bool, hardware: bool) -> (&'static str, &'static str, bool) {
    (
        if portable { "vs_water_unclipped" } else { "vs_water" },
        if portable {
            "fs_visibility_probe_portable"
        } else {
            "fs_visibility_probe"
        },
        !portable && hardware,
    )
}
fn due(elapsed: f32, sent: u32) -> bool {
    sent < LIMIT && (5.0 + sent as f32 * 2.0..=30.0).contains(&elapsed)
}
fn shader_source(features: wgpu::Features) -> String {
    // Fail closed on source drift rather than silently diagnose a different old gate.
    assert!(include_str!("shaders/env.wgsl").contains("let tolerance=0.6*(abs(dpdx(depth))+abs(dpdy(depth)))+0.000001;"));
    // Literal production vertices/helpers: no reconstructed vertex implementation.
    format!(
        "{}\n{}",
        scene_shader_source(false, features),
        r#"
fn visibility_probe(in:WaterOut)->vec4<f32> {
    if(water_excluded(in.world_pos)){discard;}
    let depth=water_interface_depth(in.clip.w);
    let first=textureLoad(water_interface,vec2<i32>(in.clip.xy),0);
    let gate_on=water_fx_on(1u) || water_fx_on(16u);
    let old_tolerance=0.6*(abs(dpdx(depth))+abs(dpdy(depth)))+0.000001;
    let old_ok=!gate_on || !(depth+old_tolerance<first);
    let tight_ok=!gate_on || !(depth+max(depth,first)*0.0000005<first);
    let rgb=textureLoad(scene_tex,vec2<i32>(in.clip.xy),0).rgb;
    let luma=clamp(dot(rgb,vec3<f32>(0.2126,0.7152,0.0722)),0.0,1.0);
    return vec4<f32>(select(0.0,1.0,old_ok),select(0.0,1.0,tight_ok),luma,1.0);
}
@fragment fn fs_visibility_probe(in:WaterOut)->@location(0) vec4<f32> {return visibility_probe(in);}
struct VisibilityDepth {@location(0) color:vec4<f32>,@builtin(frag_depth) depth:f32};
@fragment fn fs_visibility_probe_portable(in:WaterOut)->VisibilityDepth {
    return VisibilityDepth(visibility_probe(in),water_physical_depth(in.world_pos,in.clip.w));
}
"#
    )
}

impl Probe {
    /// Called only for an actual offline FFT frame. All allocation is lazy.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare(
        &mut self,
        requested: bool,
        samples: u32,
        device: &wgpu::Device,
        layouts: [&wgpu::BindGroupLayout; 3],
        size: (u32, u32),
        pose: ([f32; 16], [f32; 16]),
        metadata: impl FnOnce() -> String,
    ) -> bool {
        self.harvest();
        if self.finished {
            return false;
        }
        if self
            .start
            .is_some_and(|start| start.elapsed().as_secs_f32() > 30.0 || self.sent == LIMIT)
            && self.resources.as_ref().is_none_or(|r| r.state.load(Ordering::Acquire) == IDLE)
        {
            self.resources = None;
            self.finished = true;
            log::info!(
                "WATER_VISIBILITY DIAGNOSTIC_NOT_FIX finished snapshots={}; resources released; no further observer work",
                self.sent
            );
            return false;
        }
        if !requested {
            return false;
        }
        let moving = self.last_pose.is_some_and(|previous| previous != pose);
        self.last_pose = Some(pose);
        let start=*self.start.get_or_insert_with(|| {
            log::info!("WATER_VISIBILITY DIAGNOSTIC_NOT_FIX armed; snapshots due at5,7,9,11,13,15,17,19s; deadline30s; max8; no settling guarantee; per-pixel numeric only");
            Instant::now()
        });
        if !sample_supported(samples) {
            if !self.refused {
                log::warn!("WATER_VISIBILITY refused: samples={samples}; only sample1 supported");
                self.refused = true;
            }
            return false;
        }
        if !due(start.elapsed().as_secs_f32(), self.sent) {
            return false;
        }
        if self.resources.as_ref().is_some_and(|r| r.state.load(Ordering::Acquire) != IDLE) {
            return false;
        }
        if u64::from(size.0) * u64::from(size.1) > 16_777_216 {
            log::warn!("WATER_VISIBILITY refused: pixel budget exceeded {:?}", size);
            self.resources = None;
            self.finished = true;
            return false;
        }
        if self.resources.as_ref().is_none_or(|r| r.size != size) {
            // No old allocation is retained while replacing a resized target.
            self.resources = None;
            let (resources, refused) = crate::gpu_alloc::scoped(device, || {
                let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("offline water visibility observer"),
                    source: wgpu::ShaderSource::Wgsl(shader_source(device.features()).into()),
                });
                let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("water visibility production layouts"),
                    bind_group_layouts: &layouts.map(Some),
                    immediate_size: 0,
                });
                let hardware_depth = device.features().contains(wgpu::Features::DEPTH_CLIP_CONTROL);
                let component = wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Max,
                };
                let pipe = |portable| {
                    let (vs, fs, unclipped_depth) = vertex_contract(portable, hardware_depth);
                    make_pipeline(
                        device,
                        &module,
                        &layout,
                        PipeDesc {
                            label: "water visibility union",
                            vs,
                            fs: Some(fs),
                            vb: Vb::Mesh,
                            cull: None,
                            blend: Some(wgpu::BlendState {
                                color: component,
                                alpha: component,
                            }),
                            write_mask: wgpu::ColorWrites::ALL,
                            depth_write: false,
                            depth_compare: wgpu::CompareFunction::Greater,
                            a2c: false,
                            samples: 1,
                            format: Some(wgpu::TextureFormat::Rgba8Unorm),
                            gbuf: None,
                            range: None,
                            depth_format: Some(DEPTH_FORMAT),
                            depth_bias: Default::default(),
                            constants: &[],
                            polygon_line: false,
                            unclipped_depth,
                        },
                    )
                };
                let hardware = pipe(false);
                let portable = (!hardware_depth).then(|| pipe(true));
                let (texture, view) = make_view(
                    device,
                    "water visibility numeric union",
                    size.0,
                    size.1,
                    wgpu::TextureFormat::Rgba8Unorm,
                    1,
                    wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                );
                let row = (size.0 * 4).div_ceil(256) * 256;
                let readback = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("water visibility numeric staging"),
                    size: u64::from(row) * u64::from(size.1),
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                });
                Resources {
                    texture,
                    view,
                    readback,
                    row,
                    size,
                    hardware,
                    portable,
                    state: Arc::new(AtomicU8::new(IDLE)),
                    metadata: String::new(),
                }
            });
            if refused {
                self.finished = true;
                log::warn!("WATER_VISIBILITY allocation refused; observer stopped");
                return false;
            }
            self.resources = Some(resources);
        }
        if start.elapsed().as_secs_f32() > 30.0 {
            self.resources = None;
            self.finished = true;
            log::warn!("WATER_VISIBILITY initialization exceeded deadline; no diagnostic draw");
            return false;
        }
        self.sent += 1;
        self.resources.as_mut().unwrap().metadata = format!(
            "snapshot={} elapsed={:.3} samples=1 moving_since_previous_frame={} {}",
            self.sent,
            start.elapsed().as_secs_f32(),
            moving,
            metadata()
        );
        true
    }
    pub(super) fn encode(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView,
        near: bool,
        draw: impl FnOnce(&mut wgpu::RenderPass, &wgpu::RenderPipeline),
    ) {
        let r = self.resources.as_mut().unwrap();
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("water visibility numeric observer"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &r.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                // Read-only physical scene depth, same as ordinary main water.
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth,
                    depth_ops: None,
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            let pipeline = r.portable.as_ref().filter(|_| near).unwrap_or(&r.hardware);
            draw(&mut pass, pipeline);
        }
        encoder.copy_texture_to_buffer(
            r.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &r.readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(r.row),
                    rows_per_image: Some(r.size.1),
                },
            },
            r.texture.size(),
        );
        r.state.store(ENCODED, Ordering::Release);
    }
    pub(super) fn after_submit(&mut self) {
        if let Some(r) = &self.resources
            && r.state.load(Ordering::Acquire) == ENCODED
        {
            r.state.store(WAITING, Ordering::Release);
            let state = r.state.clone();
            r.readback.map_async(wgpu::MapMode::Read, .., move |result| {
                state.store(if result.is_ok() { MAPPED } else { FAILED }, Ordering::Release)
            });
        }
    }
    fn harvest(&mut self) {
        let Some(r) = &mut self.resources else { return };
        match r.state.load(Ordering::Acquire) {
            MAPPED => {
                if let Ok(view) = r.readback.get_mapped_range(..) {
                    let counts = aggregate(&view, r.size, r.row);
                    log::info!(
                        "WATER_VISIBILITY DIAGNOSTIC_NOT_FIX {} size={:?} {:?}; B=luma8 capped1 dark<=7/255; bounding boxes inclusive; not final-color/NaN proof",
                        r.metadata,
                        r.size,
                        counts
                    );
                }
                r.readback.unmap();
                r.state.store(IDLE, Ordering::Release);
            }
            FAILED => {
                log::warn!("WATER_VISIBILITY readback failed {}", r.metadata);
                r.state.store(IDLE, Ordering::Release);
            }
            _ => {}
        }
        // Keep one bounded allocation for resize/reuse. No work after budget/deadline.
    }
}
#[derive(Debug, Default)]
struct Counts {
    old: u64,
    tight: u64,
    old_only: u64,
    tight_only: u64,
    valid: u64,
    old_only_dark: u64,
    old_only_luma: [u64; 4],
    old_only_bbox: Option<[u32; 4]>,
    old_only_rows: [u64; 8],
}
fn aggregate(data: &[u8], size: (u32, u32), row: u32) -> Counts {
    let mut c = Counts::default();
    for y in 0..size.1 {
        for x in 0..size.0 {
            let i = (y * row + x * 4) as usize;
            let p = &data[i..i + 4];
            c.valid += u64::from(p[3] > 127);
            let old = p[0] > 127;
            let tight = p[1] > 127;
            c.old += u64::from(old);
            c.tight += u64::from(tight);
            c.tight_only += u64::from(tight && !old);
            if old && !tight {
                c.old_only += 1;
                c.old_only_dark += u64::from(p[2] <= 7);
                c.old_only_luma[usize::from(p[2]) / 64] += 1;
                c.old_only_rows[((y as usize) * 8 / (size.1 as usize)).min(7)] += 1;
                let b = c.old_only_bbox.get_or_insert([x, y, x, y]);
                b[0] = b[0].min(x);
                b[1] = b[1].min(y);
                b[2] = b[2].max(x);
                b[3] = b[3].max(y);
            }
        }
    }
    c
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn budget_and_default_allocate_nothing() {
        let p = Probe::default();
        assert!(p.resources.is_none());
        assert!(p.start.is_none());
        assert!(!due(4.9, 0));
        assert!(due(5.0, 0));
        assert!(!due(6.9, 1));
        assert!(due(19.0, 7));
        assert!(!due(31.0, 7));
        assert!(!due(20.0, 8));
    }
    #[test]
    fn sample_and_vertex_selection_match_main_water() {
        assert!(sample_supported(1));
        for samples in [0, 2, 4, 8, 16] {
            assert!(!sample_supported(samples));
        }
        assert_eq!(vertex_contract(false, true), ("vs_water", "fs_visibility_probe", true));
        assert_eq!(vertex_contract(false, false), ("vs_water", "fs_visibility_probe", false));
        assert_eq!(
            vertex_contract(true, false),
            ("vs_water_unclipped", "fs_visibility_probe_portable", false)
        );
        let production = include_str!("renderer.rs");
        assert!(production.contains("..base(\"water\", \"vs_water\", \"fs_water\")"));
        assert!(production.contains("..base(\"portable water depth clamp\", \"vs_water_unclipped\", \"fs_water_unclipped\")"));
    }
    #[test]
    fn union_summary_dark_and_padding() {
        let bytes = [255, 0, 0, 255, 255, 255, 200, 255, 0, 255, 80, 255, 0, 0, 0, 0];
        let c = aggregate(&bytes, (3, 1), 16);
        assert_eq!(
            (c.old, c.tight, c.old_only, c.tight_only, c.old_only_dark, c.valid),
            (2, 2, 1, 1, 1, 3)
        );
        assert_eq!(c.old_only_bbox, Some([0, 0, 0, 0]));
    }
    #[test]
    fn shader_keeps_literal_production_vertices() {
        let s = shader_source(wgpu::Features::empty());
        let env = include_str!("shaders/env.wgsl");
        assert!(s.contains(env));
        assert!(s.contains("fs_visibility_probe_portable"));
        assert!(s.contains("water_physical_depth(in.world_pos,in.clip.w)"));
        let module = naga::front::wgsl::parse_str(&s).expect("observer assembled shader");
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
            .validate(&module)
            .expect("observer shader valid");
    }
}

#[cfg(test)]
#[test]
fn water_visibility_probe_max_union_gpu() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("union adapter");
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).expect("union device");
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("union regression"),
        source: wgpu::ShaderSource::Wgsl(
            r#"
struct Out {@builtin(position)p:vec4<f32>,@location(0)@interpolate(flat)i:u32};
@vertex fn vs(@builtin(vertex_index)v:u32,@builtin(instance_index)i:u32)->Out {
 let xy=array<vec2<f32>,3>(vec2<f32>(-1.0,-1.0),vec2<f32>(3.0,-1.0),vec2<f32>(-1.0,3.0));return Out(vec4<f32>(xy[v],0.0,1.0),i);
}
@fragment fn fs(in:Out)->@location(0)vec4<f32> {
 if(in.i==2u && in.p.x<2.0){discard;}
 return vec4<f32>(select(1.0,0.0,in.i==2u),select(0.0,1.0,in.i==2u),0.01,1.0);
}
"#
            .into(),
        ),
    });
    let c = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Max,
    };
    let pipeline = device.create_render_pipeline_cached(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba8Unorm,
                blend: Some(wgpu::BlendState { color: c, alpha: c }),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    });
    let (texture, view) = make_view(
        &device,
        "union regression",
        4,
        4,
        wgpu::TextureFormat::Rgba8Unorm,
        1,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 1024,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&pipeline);
        pass.draw(0..3, 0..3);
    }
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: Some(4),
            },
        },
        texture.size(),
    );
    queue.submit([encoder.finish()]);
    buffer.map_async(wgpu::MapMode::Read, .., |r| r.expect("map union"));
    device.poll(wgpu::PollType::wait_indefinitely()).expect("union poll");
    let bytes = buffer.get_mapped_range(..).expect("union data");
    let c = aggregate(&bytes, (4, 4), 256);
    assert_eq!(
        (c.old, c.tight, c.old_only, c.tight_only, c.old_only_dark, c.valid),
        (16, 8, 8, 0, 8, 16)
    );
    assert_eq!(c.old_only_bbox, Some([0, 0, 1, 3]));
}

/// Validates the REAL observer allocation/pipeline and read-only depth pass contract,
/// not an alternative scene or evidence about the reported visual defect.
#[cfg(test)]
#[test]
fn water_visibility_probe_production_pipeline_gpu() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("probe adapter");
    eprintln!("production visibility pipeline adapter {:?}", adapter.get_info());
    for depth_control in [wgpu::Features::empty(), wgpu::Features::DEPTH_CLIP_CONTROL] {
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: depth_control
                | wgpu::Features::TEXTURE_BINDING_ARRAY
                | wgpu::Features::SAMPLED_TEXTURE_AND_STORAGE_BUFFER_ARRAY_NON_UNIFORM_INDEXING,
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .expect("production probe device");
        let (frame_entries, records_entries) = scene_layout_entries();
        let (frame, records) = water_frame_records_layouts(&device, &frame_entries, &records_entries);
        // The actual texture table's layout, with the smallest production page budget.
        let mut writes = crate::writes::GpuWrites::default();
        let textures = crate::textures::TextureTable::new(&device, &mut writes, 32, 16, 1);
        let mut probe = Probe {
            start: Some(Instant::now() - std::time::Duration::from_secs(5)),
            ..Default::default()
        };
        assert!(probe.prepare(
            true,
            1,
            &device,
            [&frame, &records, &textures.layout],
            (4, 4),
            ([0.0; 16], [0.0; 16]),
            || "headless pipeline contract only".into()
        ));
        let (_, depth) = make_view(
            &device,
            "readonly sampled depth",
            4,
            4,
            DEPTH_FORMAT,
            1,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let mut encoder = device.create_command_encoder(&Default::default());
        // Both production vertex paths, including fragment-depth portable fallback.
        for near in [false, true] {
            probe.encode(&mut encoder, &depth, near, |pass, pipeline| pass.set_pipeline(pipeline));
        }
        // Validate simultaneous read-only depth attachment + sampled depth access with
        // a minimal draw: the observer's full scene binding contents remain runtime-only.
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {label:None,source:wgpu::ShaderSource::Wgsl(r#"
@group(0) @binding(0) var d:texture_depth_2d;
@vertex fn vs(@builtin(vertex_index)i:u32)->@builtin(position)vec4<f32>{let p=array<vec2<f32>,3>(vec2<f32>(-1.0,-1.0),vec2<f32>(3.0,-1.0),vec2<f32>(-1.0,3.0));return vec4<f32>(p[i],0.5,1.0);}
@fragment fn fs(@builtin(position)p:vec4<f32>)->@location(0)vec4<f32>{return vec4<f32>(textureLoad(d,vec2<i32>(p.xy),0));}
"#.into())});
        let pipeline = device.create_render_pipeline_cached(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Greater),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&depth),
            }],
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &probe.resources.as_ref().unwrap().view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth,
                    depth_ops: None,
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
        }
        queue.submit([encoder.finish()]);
        device.poll(wgpu::PollType::wait_indefinitely()).expect("pipeline contract submit");
    }
}

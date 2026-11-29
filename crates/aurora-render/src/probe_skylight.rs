//! Fast changes to the visible part of diffuse EEP lighting. The captured
//! irradiance is the reference. Signed corrections are evaluated against
//! face zero's sky, never against an already corrected cube.

use crate::pipeline_cache::CachedPipelines;
use crate::probes::{IRRADIANCE_RES, PROBE_FORMAT};
use crate::types::ProbeGpu;
use std::time::{Duration, Instant};
use wgpu::util::DeviceExt;

const DIRECTIONS: u64 = 6 * 8 * 8;
const SKY_BYTES: u64 = DIRECTIONS * 16;
const JOB_LIMIT: usize = 8;
const UPDATE_INTERVAL: Duration = Duration::from_millis(80);

/// Only inputs of sky_color for a diffuse capture. View/projection, cloud
/// scroll, camera position, and the clock cannot invalidate the whole atlas.
#[derive(Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub(crate) struct SkyKey(pub [[f32; 4]; 7], pub crate::clear_air::ClearAir);

struct Jobs {
    slots: wgpu::Buffer,
    project: wgpu::BindGroup,
    filter: wgpu::BindGroup,
    apply: wgpu::BindGroup,
}

pub(crate) struct LiveSkylight {
    sky_uniform: wgpu::Buffer,
    sampled: wgpu::Buffer,
    current: wgpu::Buffer,
    staged: wgpu::Buffer,
    frozen: wgpu::Buffer,
    original: wgpu::Texture,
    /// The two scene capture passes see native diffuse throughout the cycle.
    pub(crate) capture_irradiance: wgpu::TextureView,
    seeded: bool,
    display: wgpu::Texture,
    sample: wgpu::ComputePipeline,
    sample_inputs: wgpu::BindGroup,
    project: wgpu::ComputePipeline,
    filter: wgpu::ComputePipeline,
    apply: wgpu::ComputePipeline,
    whole: Jobs,
    single: Jobs,
    updates: Updates,
    staged_key: Option<SkyKey>,
    sampled_key: Option<SkyKey>,
    applied_key: Option<SkyKey>,
    last_update: Option<Instant>,
    hdr: bool,
}

impl LiveSkylight {
    pub(crate) fn new(device: &wgpu::Device, probes: &crate::probes::Probes) -> Self {
        let display = probes.irradiance_view.texture();
        let layers = display.size().depth_or_array_layers;
        let count = layers / 6;
        let buffer = |label, size, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let storage = wgpu::BufferUsages::STORAGE;
        let source = wgpu::BufferUsages::COPY_SRC;
        let dest = wgpu::BufferUsages::COPY_DST;
        let sky_uniform = buffer(
            "diffuse sky uniforms",
            size_of::<SkyKey>() as u64,
            wgpu::BufferUsages::UNIFORM | dest,
        );
        let sampled = buffer("sampled EEP sky", SKY_BYTES, storage | source);
        let current = buffer("current diffuse sky", SKY_BYTES, storage | dest);
        let staged = buffer("face zero diffuse sky", SKY_BYTES, source | dest);
        let frozen = buffer("captured diffuse skies", SKY_BYTES * u64::from(count), storage | dest);
        let directions = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("diffuse sky sample directions"),
            contents: bytemuck::cast_slice(&sample_directions()),
            usage: storage,
        });
        let texture = |label, size, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size,
                    height: size,
                    depth_or_array_layers: layers,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: PROBE_FORMAT,
                usage,
                view_formats: &[],
            })
        };
        let sampled_tex = wgpu::TextureUsages::TEXTURE_BINDING;
        let writable = wgpu::TextureUsages::STORAGE_BINDING;
        let original = texture(
            "original probe irradiance",
            IRRADIANCE_RES,
            sampled_tex | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
        );
        let coarse = texture("two texel directional sky correction", 2, sampled_tex | writable);
        let smoothed = texture("filtered sky correction", 4, sampled_tex | writable);
        let view = |t: &wgpu::Texture, dimension, mip| {
            t.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(dimension),
                base_mip_level: mip,
                mip_level_count: Some(1),
                ..Default::default()
            })
        };
        let faces = wgpu::TextureViewDimension::D2Array;
        let cube = wgpu::TextureViewDimension::CubeArray;
        let mask = view(probes.array_view.texture(), faces, 4);
        let original_view = view(&original, faces, 0);
        let capture_irradiance = view(&original, cube, 0);
        let display_view = view(display, faces, 0);
        let coarse_faces = view(&coarse, faces, 0);
        let coarse_cube = view(&coarse, cube, 0);
        let smooth_faces = view(&smoothed, faces, 0);
        let smooth_cube = view(&smoothed, cube, 0);
        let module = |label, code: String| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(code.into()),
            })
        };
        let sky = module(
            "live EEP diffuse sky",
            concat!(
                include_str!("shaders/sky_scattering.wgsl"),
                "\n",
                include_str!("shaders/probe_sky_sample.wgsl")
            )
            .to_owned(),
        );
        let relight = module(
            "live EEP diffuse probes",
            concat!(
                include_str!("shaders/probe_filter.wgsl"),
                "\n",
                include_str!("shaders/probe_skylight.wgsl")
            )
            .to_owned(),
        );
        let pipeline = |shader: &wgpu::ShaderModule, entry| {
            device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: None,
                module: shader,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let sample = pipeline(&sky, "cs_sample_probe_sky");
        let project = pipeline(&relight, "cs_project_probe_sky");
        let filter = pipeline(&relight, "cs_filter_probe_sky");
        let apply = pipeline(&relight, "cs_apply_probe_sky");
        let group = |label, pipe: &wgpu::ComputePipeline, entries: &[wgpu::BindGroupEntry<'_>]| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &pipe.get_bind_group_layout(0),
                entries,
            })
        };
        let sample_inputs = group(
            "sample broad EEP sky",
            &sample,
            &[buf(0, &sky_uniform), buf(104, &directions), buf(105, &sampled)],
        );
        let jobs = |size| {
            let slots = buffer("sky correction physical slots", size, storage | dest);
            let sampler = || wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(&probes.sampler),
            };
            let project = group(
                "directional sky correction",
                &project,
                &[
                    tex(4, &mask),
                    buf(5, &current),
                    buf(6, &frozen),
                    buf(7, &slots),
                    tex(8, &coarse_faces),
                ],
            );
            let filter = group(
                "diffuse sky correction",
                &filter,
                &[sampler(), buf(7, &slots), tex(8, &smooth_faces), tex(9, &coarse_cube)],
            );
            let apply = group(
                "apply sky correction",
                &apply,
                &[
                    sampler(),
                    buf(5, &current),
                    buf(7, &slots),
                    tex(8, &display_view),
                    tex(9, &smooth_cube),
                    tex(10, &original_view),
                ],
            );
            Jobs {
                slots,
                project,
                filter,
                apply,
            }
        };
        let whole = jobs(JOB_LIMIT as u64 * 4);
        let single = jobs(4);
        Self {
            sky_uniform,
            sampled,
            current,
            staged,
            frozen,
            original,
            capture_irradiance,
            seeded: false,
            display: display.clone(),
            sample,
            sample_inputs,
            project,
            filter,
            apply,
            whole,
            single,
            updates: Updates::new(count),
            staged_key: None,
            sampled_key: None,
            applied_key: None,
            last_update: None,
            hdr: false,
        }
    }

    /// Restore all active endpoints immediately on switching to stock EEP.
    /// A brief A/B comparison keeps its frozen skies unless a new stock
    /// capture actually overwrites the corresponding physical slot.
    pub(crate) fn suspend(&mut self, encoder: &mut wgpu::CommandEncoder) {
        if self.sampled_key.is_none() {
            return;
        }
        for (slot, revision) in self.updates.slots.iter().enumerate() {
            if revision.is_some() {
                copy_cube(encoder, &self.original, &self.display, slot as u32);
            }
        }
        self.updates.cursor = 0;
        self.staged_key = None;
        self.sampled_key = None;
        self.applied_key = None;
        self.last_update = None;
    }

    pub(crate) fn reset(&mut self, encoder: &mut wgpu::CommandEncoder) {
        self.suspend(encoder);
        self.updates.slots.fill(None);
        self.updates.scanning = false;
    }

    pub(crate) fn begin(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        key: SkyKey,
        face_zero: bool,
        hdr: bool,
        now: Instant,
        probes: &[ProbeGpu],
    ) {
        if !self.seeded {
            // An atlas can already hold complete cubes from Legacy or an
            // earlier renderer mode. Capture bindings must see those too.
            encoder.copy_texture_to_texture(self.display.as_image_copy(), self.original.as_image_copy(), self.display.size());
            self.seeded = true;
        }
        if self.hdr != hdr {
            self.reset(encoder);
            self.hdr = hdr;
        }
        let evaluate =
            self.applied_key != Some(key) && self.last_update.is_none_or(|t| now.saturating_duration_since(t) >= UPDATE_INTERVAL);
        if (face_zero || evaluate) && self.sampled_key != Some(key) {
            queue.write_buffer(&self.sky_uniform, 0, bytemuck::bytes_of(&key));
            dispatch(encoder, &self.sample, &self.sample_inputs, [6, 1, 1]);
            self.sampled_key = Some(key);
        }
        if face_zero {
            encoder.copy_buffer_to_buffer(&self.sampled, 0, &self.staged, 0, SKY_BYTES);
            self.staged_key = Some(key);
        }
        if evaluate {
            encoder.copy_buffer_to_buffer(&self.sampled, 0, &self.current, 0, SKY_BYTES);
            self.updates.changed();
            self.applied_key = Some(key);
            self.last_update = Some(now);
        }
        let mut slots = [0u32; JOB_LIMIT];
        let count = self.updates.next(probes, &mut slots);
        if count != 0 {
            queue.write_buffer(&self.whole.slots, 0, bytemuck::cast_slice(&slots[..count]));
            self.correct(encoder, &self.whole, count as u32);
        }
    }

    /// The capture filter has just published a fresh RGB cube here. Save it
    /// before any correction; both transfer endpoints survive a history fade.
    pub(crate) fn publish(&mut self, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, slot: u32, eligible: bool) {
        // A later Legacy/classic capture may also replace this destination.
        // Every native publication remains available to the capture bindings.
        copy_cube(encoder, &self.display, &self.original, slot);
        self.updates.slots[slot as usize] = None;
        let Some(reference) = self.staged_key.take().filter(|_| eligible) else {
            return;
        };
        self.updates.slots[slot as usize] = Some(self.updates.revision);
        encoder.copy_buffer_to_buffer(&self.staged, 0, &self.frozen, SKY_BYTES * u64::from(slot), SKY_BYTES);
        if Some(reference) != self.applied_key {
            queue.write_buffer(&self.single.slots, 0, bytemuck::bytes_of(&slot));
            self.correct(encoder, &self.single, 1);
        }
    }

    fn correct(&self, encoder: &mut wgpu::CommandEncoder, jobs: &Jobs, count: u32) {
        dispatch(encoder, &self.project, &jobs.project, [1, 1, 6 * count]);
        dispatch(encoder, &self.filter, &jobs.filter, [1, 1, 6 * count]);
        dispatch(
            encoder,
            &self.apply,
            &jobs.apply,
            [IRRADIANCE_RES / 8, IRRADIANCE_RES / 8, 6 * count],
        );
    }
}

/// Give the default/nearest samplers early turns, keeping half the budget
/// for a rotating sweep which keeps progressing under a continuous scrub.
struct Updates {
    slots: Vec<Option<u64>>,
    revision: u64,
    scanning: bool,
    cursor: usize,
}

impl Updates {
    fn new(physical: u32) -> Self {
        Self {
            slots: vec![None; physical as usize],
            revision: 0,
            scanning: false,
            cursor: 0,
        }
    }

    fn changed(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.scanning = true;
    }

    fn next(&mut self, probes: &[ProbeGpu], chosen: &mut [u32; JOB_LIMIT]) -> usize {
        if !self.scanning {
            return 0;
        }
        let mut count = 0;
        let take = |slot: usize, state: &mut Option<u64>, count: &mut usize, chosen: &mut [u32]| {
            if state.is_some_and(|last| last != self.revision) {
                chosen[*count] = slot as u32;
                *count += 1;
                *state = Some(self.revision);
            }
        };
        // The viewer uploads the default followed by local probes in distance
        // order. Include a sampler's predecessor if its display blend is active.
        'priority: for p in probes {
            for slot in p.slot.iter().take(1 + usize::from(p.slot[2] != 0)) {
                let i = *slot as usize;
                if let Some(state) = self.slots.get_mut(i) {
                    take(i, state, &mut count, chosen);
                }
                if count == JOB_LIMIT / 2 {
                    break 'priority;
                }
            }
        }
        for _ in 0..self.slots.len() {
            let i = self.cursor;
            self.cursor = (i + 1) % self.slots.len();
            take(i, &mut self.slots[i], &mut count, chosen);
            if count == JOB_LIMIT {
                break;
            }
        }
        self.scanning = count == JOB_LIMIT;
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_single_cut_updates_the_visible_endpoints_then_converges() {
        let mut updates = Updates::new(64);
        updates.slots.fill(Some(0));
        updates.changed();
        let probes = [
            ProbeGpu {
                slot: [52, 63, 0.5f32.to_bits(), 0],
                ..Default::default()
            },
            ProbeGpu {
                slot: [38, 55, 0.2f32.to_bits(), 0],
                ..Default::default()
            },
        ];
        let mut chosen = [0; JOB_LIMIT];
        for frame in 0..8 {
            assert_eq!(updates.next(&probes, &mut chosen), 8);
            if frame == 0 {
                assert_eq!(&chosen[..4], &[52, 63, 38, 55]);
            }
        }
        assert_eq!(updates.next(&probes, &mut chosen), 0);
        assert!(!updates.scanning);
    }

    #[test]
    fn distant_physical_cubes_keep_turns_as_the_sky_moves() {
        let mut updates = Updates::new(256);
        updates.slots.fill(Some(0));
        let probes = (0..256)
            .map(|i| ProbeGpu {
                slot: [i, 0, 0, 0],
                ..Default::default()
            })
            .collect::<Vec<_>>();
        let mut seen = [false; 256];
        let mut chosen = [0; JOB_LIMIT];
        for _ in 0..64 {
            updates.changed();
            let count = updates.next(&probes, &mut chosen);
            assert_eq!(count, JOB_LIMIT);
            assert_eq!(chosen[0], 0);
            for i in chosen {
                seen[i as usize] = true;
            }
        }
        assert!(seen.into_iter().all(|seen| seen));
        while updates.next(&probes, &mut chosen) != 0 {}
        assert_eq!(updates.next(&probes, &mut chosen), 0);
    }
}

fn buf(binding: u32, b: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: b.as_entire_binding(),
    }
}
fn tex(binding: u32, v: &wgpu::TextureView) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::TextureView(v),
    }
}

fn copy_cube(encoder: &mut wgpu::CommandEncoder, src: &wgpu::Texture, dst: &wgpu::Texture, slot: u32) {
    let origin = wgpu::Origin3d { x: 0, y: 0, z: 6 * slot };
    encoder.copy_texture_to_texture(
        wgpu::TexelCopyTextureInfo {
            origin,
            ..src.as_image_copy()
        },
        wgpu::TexelCopyTextureInfo {
            origin,
            ..dst.as_image_copy()
        },
        wgpu::Extent3d {
            depth_or_array_layers: 6,
            ..src.size()
        },
    );
}

fn dispatch(encoder: &mut wgpu::CommandEncoder, pipe: &wgpu::ComputePipeline, bindings: &wgpu::BindGroup, groups: [u32; 3]) {
    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
        label: Some("live diffuse skylight"),
        timestamp_writes: None,
    });
    pass.set_pipeline(pipe);
    pass.set_bind_group(0, bindings, &[]);
    pass.dispatch_workgroups(groups[0], groups[1], groups[2]);
}

fn sample_directions() -> Vec<[f32; 4]> {
    let mut dirs = Vec::with_capacity(DIRECTIONS as usize * 4);
    for face in 0..6 {
        for y in 0..8 {
            for x in 0..8 {
                for dy in [0.25, 0.75] {
                    for dx in [0.25, 0.75] {
                        let u = (x as f32 + dx) * 0.25 - 1.0;
                        let v = (y as f32 + dy) * 0.25 - 1.0;
                        let ray = match face {
                            0 => [1.0, -v, -u],
                            1 => [-1.0, -v, u],
                            2 => [u, 1.0, v],
                            3 => [u, -1.0, -v],
                            4 => [u, -v, 1.0],
                            _ => [-u, -v, -1.0],
                        };
                        dirs.push(glam::Vec3::from_array(ray).normalize().extend(0.0).to_array());
                    }
                }
            }
        }
    }
    dirs
}

//! Bounded macro-FFT residual film (R), recent activity (G), submerged bubble mass (B), and instantaneous crest source (A).
use crate::pipeline_cache::CachedPipelines;
use bytemuck::{Pod, Zeroable};
use glam::Vec2;

pub(crate) const SIZE: u32 = 256;
const EXTENT: f32 = 512.0;

pub(crate) struct FilmPattern {
    pub view: wgpu::TextureView,
    pub vessel_sampler: wgpu::Sampler,
}

pub(crate) fn vessel_sampler(device: &wgpu::Device) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("vessel foam coverage"),
        address_mode_u: wgpu::AddressMode::Repeat,
        address_mode_v: wgpu::AddressMode::Repeat,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        anisotropy_clamp: 8,
        ..Default::default()
    })
}

/// Layers 0–1 contain nested ocean/vessel coverage masks. Layers 2–5 hold four
/// shore motifs, each with coverage and its weighted lifetime (lip RG, ebb BA).
/// Layer 6 stores thin-sheet retention, drainage, bead coverage and signed relief.
pub(crate) fn pattern_view(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::TextureView {
    use wgpu::util::{DeviceExt, TextureDataOrder};

    const SIDE: u32 = 512;
    const MIP_COUNT: u32 = SIDE.ilog2() + 1;
    const LAYER_BYTES: usize = 4 * (4 * SIDE as usize * SIDE as usize - 1) / 3;
    let layers: [&[u8; LAYER_BYTES]; 7] = [
        include_bytes!("../../../assets/ocean-foam/crest-film.rgba8"),
        include_bytes!("../../../assets/ocean-foam/vessel-film.rgba8"),
        include_bytes!("../../../assets/ocean-foam/shore-wash.rgba8"),
        include_bytes!("../../../assets/ocean-foam/shore-wash-1.rgba8"),
        include_bytes!("../../../assets/ocean-foam/shore-wash-2.rgba8"),
        include_bytes!("../../../assets/ocean-foam/shore-wash-3.rgba8"),
        include_bytes!("../../../assets/ocean-foam/shore-film.rgba8"),
    ];
    let data = layers.map(|layer| layer.as_slice()).concat();
    let descriptor = wgpu::TextureDescriptor {
        label: Some("ocean, vessel and shoreline foam"),
        size: wgpu::Extent3d {
            width: SIDE,
            height: SIDE,
            depth_or_array_layers: layers.len() as u32,
        },
        mip_level_count: MIP_COUNT,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    };
    device
        .create_texture_with_data(queue, &descriptor, TextureDataOrder::LayerMajor, &data)
        .create_view(&Default::default())
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Params {
    area: [f32; 4],     // source-world origin, extent, presentation enabled
    previous: [f32; 4], // old origin, reset, display dt
    controls: [f32; 4], // sanitized length, reserved
    family: crate::water_controls::WaveFamily,
}

pub(crate) struct OceanFoam {
    pub view: wgpu::TextureView,
    pub uniform: wgpu::Buffer,
    textures: [wgpu::Texture; 2],
    pipeline: wgpu::ComputePipeline,
    group: wgpu::BindGroup,
    history: History,
    dispatch: bool,
}

#[derive(Default)]
struct History {
    origin: Vec2,
    last_time: Option<f32>,
    last_clock: f32,
    length: f32,
    region: u64,
    valid: bool,
}
impl OceanFoam {
    pub fn new(device: &wgpu::Device, ocean: &wgpu::Buffer) -> Self {
        let textures = std::array::from_fn(|_| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("macro ocean foam history"),
                size: wgpu::Extent3d {
                    width: SIZE,
                    height: SIZE,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::STORAGE_BINDING
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
        });
        let view = textures[0].create_view(&Default::default());
        let old = textures[1].create_view(&Default::default());
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("macro foam controls"),
            size: std::mem::size_of::<Params>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("macro spectral foam"),
            source: wgpu::ShaderSource::Wgsl(shader_source().into()),
        });
        let pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
            label: Some("macro spectral foam"),
            layout: None,
            module: &shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("macro spectral foam"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: ocean.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&old),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
            ],
        });
        Self {
            view,
            uniform,
            textures,
            pipeline,
            group,
            history: History::default(),
            dispatch: false,
        }
    }

    pub fn prepare(&mut self, queue: &wgpu::Queue, settings: crate::WaterEffects, time: f32, eye: Vec2, region: u64) {
        let (params, dispatch) = self.history.advance(settings, time, eye, region);
        self.dispatch = dispatch;
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&params));
    }

    pub fn encode(&self, encoder: &mut wgpu::CommandEncoder) {
        if !self.dispatch {
            return;
        }
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("macro foam history"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.group, &[]);
            pass.dispatch_workgroups(SIZE / 8, SIZE / 8, 1);
        }
        // Stable fragment binding: output A, previous B, then copy A to B.
        encoder.copy_texture_to_texture(
            self.textures[0].as_image_copy(),
            self.textures[1].as_image_copy(),
            wgpu::Extent3d {
                width: SIZE,
                height: SIZE,
                depth_or_array_layers: 1,
            },
        );
    }
}

impl History {
    fn advance(&mut self, settings: crate::WaterEffects, time: f32, eye: Vec2, region: u64) -> (Params, bool) {
        let family = settings.resolved_wave_frame(time).macro_wave;
        let length = settings.ocean_length();
        let chop = settings.ocean_chop();
        let finite = time.is_finite() && eye.is_finite() && family.rotations.iter().chain(family.state.iter()).all(|v| v.is_finite());
        let active = settings.enabled
            && settings.waves
            && settings.experimental_ocean
            && settings.crest_foam
            && finite
            && family.state[1] > 0.0
            && chop > 0.0;
        let origin = if eye.is_finite() {
            ((eye - Vec2::splat(EXTENT * 0.5)) / 2.0).floor() * 2.0
        } else {
            Vec2::ZERO
        };
        let elapsed = self.last_time.map_or(0.0, |last| time - last);
        // Film and entrained air persist through a long render frame or an
        // EEP direction/chop edit. A true discontinuity discards the previous
        // time/coordinate domain. Injection during a missed interval is
        // bounded separately since only the current FFT sample is available.
        let reset = !self.valid
            || !elapsed.is_finite()
            || !(0.0..=2.0).contains(&elapsed)
            || (family.state[0].is_sign_negative() != self.last_clock.is_sign_negative())
            || (family.state[0] >= 0.0 && family.state[0] < self.last_clock)
            || region != self.region
            || (origin - self.origin).abs().max_element() >= EXTENT
            || length != self.length;
        let shared_pause = family.state[0] < 0.0 && family.state[3] >= 1.0;
        let dispatch = active && (reset || (!shared_pause && elapsed > 0.0) || origin != self.origin);
        let params = Params {
            area: [origin.x, origin.y, EXTENT, f32::from(active)],
            previous: [self.origin.x, self.origin.y, f32::from(reset), if reset || shared_pause { 0.0 } else { elapsed }],
            controls: [length, 0.0, chop, 0.0],
            family,
        };
        self.valid = active;
        self.origin = origin;
        self.last_time = time.is_finite().then_some(time);
        self.last_clock = family.state[0];
        self.length = length;
        self.region = region;
        (params, dispatch)
    }
}

#[cfg(test)]
#[path = "ocean_foam_tests.rs"]
mod tests;

// Share production reconstruction without adding bindings or resources.
fn shader_source() -> String {
    let common = include_str!("shaders/common.wgsl");
    let start = common.find("fn ocean_rotate(").expect("ocean reconstruction start");
    let end = common.find("fn ocean_endpoint(").expect("ocean reconstruction end");
    let shared = common[start..end]
        .replace("ocean_field[", "ocean[")
        .replace("water_fx.caustic_center.z", "foam.controls.x");
    format!("{}\n{}", include_str!("shaders/ocean_foam.wgsl"), shared)
}

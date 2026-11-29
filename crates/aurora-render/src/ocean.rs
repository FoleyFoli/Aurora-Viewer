//! Experimental bounded Phillips spectrum and GPU inverse FFT. No frame readback.
use crate::pipeline_cache::CachedPipelines;
use bytemuck::{Pod, Zeroable};
use glam::{IVec2, Vec2, Vec3};
use wgpu::util::DeviceExt;
pub const N: u32 = 128;
const PATCH_LENGTHS: [f32; 3] = [256.0, 32.0, 2.0];
/// Two displacement bands occupy three complex fields each; fine ripples need
/// height alone. Existing offsets stay unchanged for geometry and foam.
const FIELD_COUNT: u32 = 7;
const FINE_SLOPE_RMS: f32 = 0.028;
/// Smooth power weighting, half power at this wavelength before RMS
/// normalization. A calibration of motion energy, not a change to dispersion.
const FINE_POWER_HALF_WAVELENGTH: f32 = 0.20;
/// Artistic broad vertical calibration, not wind energy. Keep XY/detail unchanged.
/// Cross-language contract: shaders/common.wgsl::BROAD_HEIGHT_GAIN.
/// Applied only after reconstruction with conservative atlas support.
#[cfg(test)]
pub const BROAD_HEIGHT_GAIN: f32 = 3.0;
#[derive(Clone, Copy, Default)]
struct Mode {
    data: [f32; 4],
    // Used by both the GPU upload and frequent CPU buoyancy/contact queries.
    mixed: Vec2,
    transition_start: f32,
}
fn hash(mut x: u32) -> f32 {
    x = (x ^ (x >> 16)).wrapping_mul(0x7feb352d);
    x = (x ^ (x >> 15)).wrapping_mul(0x846ca68b);
    ((x ^ (x >> 16)) >> 8) as f32 / 16777216.0
}
/// Reorient whole sets of symmetry-related Fourier bins together. Each transform
/// permutes the square lattice, so one travelling wave still owns exactly one
/// conjugate pair. It preserves wavelength, total power and the short-wave
/// slope variance used by the sunlight filter, with no extra FFT or sampler.
fn sea_direction(bin: IVec2, band: usize) -> IVec2 {
    let axes = bin.abs();
    let group = axes.min_element() as u32 + N * axes.max_element() as u32;
    let selection = hash(group ^ (0x8da6_b343_u32 + band as u32 * 75_521));
    if band == 0 {
        // Keep a dominant offshore swell and give a quieter crossing train
        // an independent heading. Both follow the authored broad-wave control.
        if selection < 0.18 { IVec2::new(bin.y, -bin.x) } else { bin }
    } else if selection < 0.25 {
        // Fan shorter wind waves to either side of their own EEP heading.
        IVec2::new(bin.y, bin.x)
    } else if selection < 0.50 {
        IVec2::new(bin.x, -bin.y)
    } else {
        bin
    }
}
fn modes(band: usize) -> Vec<Mode> {
    if band == 2 {
        return fine_modes();
    }
    let length = PATCH_LENGTHS[band];
    let mut result = vec![Mode::default(); (N * N) as usize];
    let mut sum = 0.0;
    let mut wind_sea = Vec::new();
    let mut wind_sum = 0.0;
    for y in 0..N {
        for x in 0..N {
            let bin = IVec2::new(
                if x < N / 2 { x as i32 } else { x as i32 - N as i32 },
                if y < N / 2 { y as i32 } else { y as i32 - N as i32 },
            );
            let frequency_step = std::f32::consts::TAU / length;
            let k = bin.as_vec2() * frequency_step;
            let q = k.length();
            let wavelength = std::f32::consts::TAU / q;
            if k.x <= 0.0 || x == N / 2 || y == N / 2 || !([9.0..100.0, 0.9..6.0][band].contains(&wavelength)) {
                continue;
            }
            let wind_cosine = k.normalize().dot(Vec2::new(0.94, 0.342)).max(0.0);
            let spread = wind_cosine.powi(12);
            let wind_length = [34.0, 2.0][band];
            let weight = (-1.0 / (q * wind_length).powi(2)).exp() * spread / q.powi(4);
            let bin_seed = x + y * N;
            let variation = 0.35 + 0.65 * hash(bin_seed + band as u32 * 19281);
            let a = if band == 0 && wavelength < 12.0 {
                0.0
            } else {
                weight.sqrt() * variation
            };
            let direction = sea_direction(bin, band);
            let physical_k = direction.as_vec2() * frequency_step;
            let wrapped = direction.rem_euclid(IVec2::splat(N as i32));
            let index = (wrapped.y * N as i32 + wrapped.x) as usize;
            // Independent random draws prevent the strongest modes sharing a
            // preferred phase at the tile origin.
            let phase = hash((x + y * N + 971 * band as u32) ^ 0xb529_7a4d) * std::f32::consts::TAU;
            let (mixed, transition_start) = mixed_mode(physical_k, band);
            result[index] = Mode {
                data: [physical_k.x, physical_k.y, a, phase],
                mixed,
                transition_start,
            };
            sum += a;
            // A second, shorter sea shares the macro FFT and the same EEP heading.
            // Sample a fixed subset of the Fourier bins. Spreading an L1-bounded
            // height budget over every bin in this octave would yield tiny slopes.
            if band == 0 && (9.0..28.0).contains(&wavelength) && hash(bin_seed ^ 0x27d4_eb35) < 0.0725 {
                let log_wavelength = (wavelength / 14.0).ln() / 0.35;
                let envelope = (-0.5 * log_wavelength * log_wavelength).exp();
                // A broader angular lobe breaks up parallel intermediate fronts;
                // the long swell retains the authored Phillips directionality.
                let wind_weight = envelope * wind_cosine.powi(4) * variation;
                wind_sea.push((index, wind_weight));
                wind_sum += wind_weight;
            }
        }
    }
    // L1 normalization, not RMS: a strict continuous-domain height bound.
    for m in &mut result {
        m.data[2] *= [0.52, 0.075][band] / sum;
    }
    // Reserve 0.38 m from the original 0.9 m bound. Both components use the
    // stored wavevector and phase, so geometry, compression and shading agree.
    for (index, weight) in wind_sea {
        result[index].data[2] += weight * (0.38 / wind_sum);
    }
    result
}
/// Centimetric optical detail, normalized by the derivative actually stored in
/// the slope mip chain. A k^-4 height spectrum with a smooth short-wave rolloff
/// keeps the fastest ripples from dominating the rate of reflection changes. This
/// band never enters displacement, crest foam or CPU surface-height queries.
fn fine_modes() -> Vec<Mode> {
    let band = 2;
    let step = std::f32::consts::TAU / PATCH_LENGTHS[band];
    let cell = PATCH_LENGTHS[band] / N as f32;
    let mut result = vec![Mode::default(); (N * N) as usize];
    let mut slope_variance = 0.0;
    let fade = |x: f32| {
        let t = x.clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    for y in 0..N {
        for x in 1..N / 2 {
            if y == N / 2 {
                continue;
            }
            let bin = IVec2::new(x as i32, if y < N / 2 { y as i32 } else { y as i32 - N as i32 });
            let k = bin.as_vec2() * step;
            let q = k.length();
            let wavelength = std::f32::consts::TAU / q;
            if !(0.0625..0.8).contains(&wavelength) {
                continue;
            }
            let taper = fade((wavelength - 0.0625) / 0.0275) * fade((0.8 - wavelength) / 0.3);
            let cosine = k.normalize().dot(Vec2::new(0.94, 0.342));
            let spread = 0.35 + 0.65 * cosine * cosine;
            let seed = x + y * N;
            let variation = 0.35 + 0.65 * hash(seed + 38562);
            // Under gravity dispersion omega^2 = g*k, this power response is
            // 1/(1+(omega/omega0)^4). It retains every existing wavelength and
            // its phase speed; only their energy balance changes. Normalize the
            // native slope afterwards so all optical mip moments share it.
            let relative_k = q * (FINE_POWER_HALF_WAVELENGTH / std::f32::consts::TAU);
            let motion_power = 1.0 / (1.0 + relative_k * relative_k);
            let amplitude = (spread * taper * motion_power).sqrt() * variation / (q * q);
            let direction = sea_direction(bin, band);
            let physical_k = direction.as_vec2() * step;
            let wrapped = direction.rem_euclid(IVec2::splat(N as i32));
            let index = (wrapped.y * N as i32 + wrapped.x) as usize;
            let phase = hash((seed + 1942) ^ 0xb529_7a4d) * std::f32::consts::TAU;
            let (mixed, transition_start) = mixed_mode(physical_k, band);
            result[index] = Mode {
                data: [physical_k.x, physical_k.y, amplitude, phase],
                mixed,
                transition_start,
            };
            // Native spline derivative at integer samples, as evaluated by
            // ocean_spectral_build.wgsl. Sign/swap heading permutations retain
            // its total variance, including the neutral-direction endpoint.
            let angle = physical_k * cell;
            let derivative = Vec2::new(
                angle.x.sin() * (2.0 + angle.y.cos()) / 3.0,
                angle.y.sin() * (2.0 + angle.x.cos()) / 3.0,
            ) / cell;
            slope_variance += 0.5 * amplitude * amplitude * derivative.length_squared();
        }
    }
    let gain = FINE_SLOPE_RMS / slope_variance.sqrt();
    for mode in &mut result {
        mode.data[2] *= gain;
    }
    result
}
// Each ring of square-lattice symmetry partners is permuted together. This
// preserves its wavelength, L1 height bound and total slope power even in the
// far-field long-wave pack. Opposite bins remain one travelling conjugate pair.
fn mixed_mode(k: Vec2, band: usize) -> (Vec2, f32) {
    let size = PATCH_LENGTHS[band];
    let bin = (k * (size / std::f32::consts::TAU)).round().as_ivec2().abs();
    let orbit = bin.min_element() as u32 + N * bin.max_element() as u32;
    let symmetry = (8.0 * hash(orbit ^ [65424, 65612, 91273][band])) as u32;
    let mut mixed = if symmetry & 1 != 0 { Vec2::new(k.y, k.x) } else { k };
    if symmetry & 2 != 0 {
        mixed.x = -mixed.x;
    }
    if symmetry & 4 != 0 {
        mixed.y = -mixed.y;
    }
    // Stagger independent rings so only a few waves are crossfading at once.
    // A single simultaneous crossfade would noticeably reduce middle-state chop.
    (mixed, 0.8 * hash(orbit ^ 0xe7a6_21b9))
}

fn mixed_weight(neutral: f32, start: f32) -> f32 {
    let t = ((neutral - start) * 5.0).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

// Constant evolution data per FFT bin, expanded once on startup. The two
// endpoints have identical radial spectra but different travelling headings.
// Storing their conjugates here keeps the draw-time cost to one coefficient
// pair per lane; no extra transforms, textures or per-frame CPU upload.
fn evolution_modes(band: usize) -> Vec<[[f32; 4]; 2]> {
    let mut result = vec![[[0.0; 4]; 2]; (N * N) as usize];
    for mode in modes(band).into_iter().filter(|m| m.data[2] > 0.0) {
        let [x, y, amplitude, phase] = mode.data;
        let k = Vec2::new(x, y);
        for (variant, direction) in [k, mode.mixed].into_iter().enumerate() {
            for sign in [1.0f32, -1.0] {
                let wavevector = sign * direction;
                let cell = (wavevector * (PATCH_LENGTHS[band] / std::f32::consts::TAU))
                    .round()
                    .as_ivec2()
                    .rem_euclid(IVec2::splat(N as i32));
                let bin = &mut result[(cell.y as u32 * N + cell.x as u32) as usize];
                bin[0] = [wavevector.x, wavevector.y, mode.transition_start, 0.0];
                bin[1][2 * variant] = sign * amplitude;
                bin[1][2 * variant + 1] = phase;
            }
        }
    }
    result
}

/// Conservative monotonic upper-length bins from the production f32 spectrum.
/// 0.001m coefficient reserve; actual FFT error regression must stay below
/// 0.0002m at amplitude2, leaving additional envelope/reconstruction headroom.
/// Native backends still require independent acceptance before delivery.
pub(crate) fn comparison_gain_cap(length: f32, requested: f32) -> f32 {
    if !length.is_finite() || !(0.5..=2.).contains(&length) || !requested.is_finite() || requested <= 1. {
        return 1.;
    }
    static UPPER: std::sync::OnceLock<Vec<f64>> = std::sync::OnceLock::new();
    let bounds = UPPER.get_or_init(|| {
        let coefficients = modes(0);
        (0..=1536)
            .map(|i| {
                let length = 0.5_f64 + f64::from(i) / 1024.;
                coefficients
                    .iter()
                    .filter(|m| m.data[2] > 0.)
                    .map(|m| {
                        // Evaluate the production f32 wavelength, then allow pack-weight
                        // rounding before f64 summation. Cubic values are convex.
                        let q = Vec2::new(m.data[0], m.data[1]).length();
                        let wavelength = f64::from(std::f32::consts::TAU / q) * length;
                        let t = ((wavelength - 24.) / 16.).clamp(0., 1.);
                        f64::from(m.data[2]) * (t * t * (3. - 2. * t) + 2e-5).min(1.)
                    })
                    .sum::<f64>()
                    + 1e-6
            })
            .collect()
    });
    let index = ((f64::from(length) - 0.5) * 1024.).ceil() as usize;
    let limit = f64::from(requested.clamp(1., 1.5)).min(0.899 / bounds[index]);
    let mut gain = limit as f32;
    if f64::from(gain) > limit {
        gain = f32::from_bits(gain.to_bits() - 1);
    }
    gain.max(1.)
}
#[cfg(test)]
#[test]
fn water_ocean_gain_cap_true_packed_inequality() {
    let coefficients = modes(0);
    let mut lengths = Vec::new();
    for i in 0..=1536 {
        let x = 0.5 + i as f32 / 1024.;
        lengths.extend([x, f32::from_bits(x.to_bits() - 1), f32::from_bits(x.to_bits() + 1)]);
    }
    let mut seed = 17u32;
    for _ in 0..4096 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        lengths.push(0.5 + 1.5 * (seed >> 8) as f32 / 16777216.);
    }
    for length in lengths.into_iter().filter(|x| (0.5..=2.).contains(x)) {
        // Actual pack ordering: divide k by length BEFORE norm/wavelength.
        let actual = coefficients
            .iter()
            .filter(|m| m.data[2] > 0.)
            .map(|m| {
                let wavelength = std::f32::consts::TAU / (Vec2::new(m.data[0], m.data[1]) / length).length();
                let t = ((wavelength - 24.) / 16.).clamp(0., 1.);
                f64::from(m.data[2]) * f64::from(t * t * (3. - 2. * t))
            })
            .sum::<f64>();
        for requested in [1.25, 1.5] {
            let gain = comparison_gain_cap(length, requested);
            assert!(
                f64::from(gain) * (actual + 1e-6) <= 0.899,
                "length={length} gain={gain} sum={actual}"
            );
            for amplitude in [0., 1., 2.] {
                assert!(amplitude * 3. * f64::from(gain) * actual <= 5.4);
            }
        }
    }
}
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Params {
    wave: crate::water_controls::WaveFrame,
    controls: [f32; 4],
}
pub(crate) struct OceanGpu {
    pub buffer: wgpu::Buffer,
    pub spectral: crate::ocean_spectral::Spectral,
    params: wgpu::Buffer,
    groups: Vec<wgpu::BindGroup>,
    pipelines: Vec<wgpu::ComputePipeline>,
    pub active: bool,
    distant: bool,
    long_pack: wgpu::ComputePipeline,
    long_group: wgpu::BindGroup,
    trace_enabled: bool,
    trace_input: Option<([u32; 16], [u32; 4])>,
}
impl OceanGpu {
    pub fn new(device: &wgpu::Device) -> Self {
        Self::with_shader(device, include_str!("shaders/ocean.wgsl"))
    }
    pub(super) fn with_shader(device: &wgpu::Device, source: &str) -> Self {
        let coefficients: Vec<_> = (0..3).flat_map(evolution_modes).collect();
        let coefficients = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ocean normalized coefficients"),
            contents: bytemuck::cast_slice(&coefficients),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ocean clocks"),
            size: 80,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let make = || {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ocean complex field"),
                size: u64::from(N * N * FIELD_COUNT * 16),
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            })
        };
        let a = make();
        let b = make();
        let buffer = make();
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ocean inverse FFT"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let mut pipelines = Vec::new();
        let mut groups = Vec::new();
        for (entry, input, output) in [("evolve", &coefficients, &a), ("rows", &a, &b), ("columns", &b, &buffer)] {
            let pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: None,
                module: &shader,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            });
            let mut entries = vec![
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: input.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: output.as_entire_binding(),
                },
            ];
            if entry == "evolve" {
                entries.push(wgpu::BindGroupEntry {
                    binding: 0,
                    resource: params.as_entire_binding(),
                });
            }
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(entry),
                layout: &pipeline.get_bind_group_layout(0),
                entries: &entries,
            });
            pipelines.push(pipeline);
            groups.push(group);
        }
        let long_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("bit-preserving long coefficient pack"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/ocean_long_pack.wgsl").into()),
        });
        let long_pack = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
            label: Some("long coefficient pack, no FFT"),
            layout: None,
            module: &long_shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let long_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &long_pack.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: a.as_entire_binding(),
                },
            ],
        });
        let spectral = crate::ocean_spectral::Spectral::new(device, &buffer, &params);
        Self {
            spectral,
            distant: false,
            long_pack,
            long_group,
            buffer,
            params,
            groups,
            pipelines,
            active: false,
            trace_enabled: false,
            trace_input: None,
        }
    }
    pub(crate) fn enable_state_trace(&mut self, enabled: bool) {
        self.trace_enabled = enabled;
        self.trace_input = None;
    }
    pub(crate) fn state_trace_input(&self) -> Option<([u32; 16], [u32; 4])> {
        self.trace_input
    }
    pub(crate) fn enable_distant(&mut self, enabled: bool) {
        self.distant = enabled;
    }
    pub fn prepare(&mut self, queue: &wgpu::Queue, settings: crate::WaterEffects, time: f32) {
        self.active = settings.enabled && settings.waves && settings.experimental_ocean;
        let params = Params {
            wave: settings.resolved_wave_frame(time),
            controls: [settings.ocean_length(), settings.ocean_chop(), 0.0, 0.0],
        };
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params));
        if self.trace_enabled {
            self.trace_input = Some((bytemuck::cast::<_, [u32; 16]>(params.wave), params.controls.map(f32::to_bits)));
        }
    }
    pub fn encode(&self, encoder: &mut wgpu::CommandEncoder) {
        if !self.active {
            return;
        }
        for (i, (pipeline, group)) in self.pipelines.iter().zip(&self.groups).enumerate() {
            if i == 1 && self.distant {
                let mut pass = encoder.begin_compute_pass(&Default::default());
                pass.set_pipeline(&self.long_pack);
                pass.set_bind_group(0, &self.long_group, &[]);
                pass.dispatch_workgroups(N / 8, N / 8, 1);
            }
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("ocean FFT"),
                timestamp_writes: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, group, &[]);
            if i == 0 {
                pass.dispatch_workgroups(N / 8, N / 8, 3);
            } else {
                pass.dispatch_workgroups(N, FIELD_COUNT, 1);
            }
        }
        self.spectral.encode(encoder);
    }
}
pub(crate) fn distant_topology_reference(p: Vec2, settings: crate::WaterEffects, time: f32) -> Vec3 {
    let mut broad = modes(0);
    for m in &mut broad {
        let k = Vec2::new(m.data[0], m.data[1]);
        let lambda = std::f32::consts::TAU / k.length() * settings.ocean_length();
        let t = ((lambda - 24.) / 16.).clamp(0., 1.);
        m.data[2] *= t * t * (3. - 2. * t);
    }
    let d = evaluate(p, settings, time, &[broad, Vec::new()]);
    Vec3::new(d.x, d.y, d.z * 3.)
}
/// Dominant coefficient approximation for occasional CPU camera/visual queries.
/// Omitted L1 height and GPU interpolation bounds: spikes/002-fft-ocean/RENDERER.md.
pub(crate) fn displacement(p: Vec2, settings: crate::WaterEffects, time: f32) -> Vec3 {
    static MODES: std::sync::OnceLock<[Vec<Mode>; 2]> = std::sync::OnceLock::new();
    let coefficients = MODES.get_or_init(|| {
        std::array::from_fn(|band| {
            let mut m = modes(band);
            m.retain(|m| m.data[2] > 0.0);
            m.sort_by(|a, b| b.data[2].total_cmp(&a.data[2]));
            // Keep exact coefficients, never renormalize truncated energy.
            m.truncate(if band == 0 { 384 } else { 96 });
            m
        })
    });
    evaluate(p, settings, time, coefficients)
}
fn evaluate(p: Vec2, settings: crate::WaterEffects, time: f32, coefficients: &[Vec<Mode>; 2]) -> Vec3 {
    // No conservative atlas support in this API: preserve baseline queries.
    evaluate_gain(p, settings, time, coefficients, 1.0)
}
fn evaluate_gain(p: Vec2, settings: crate::WaterEffects, time: f32, coefficients: &[Vec<Mode>; 2], broad_gain: f32) -> Vec3 {
    let frame = settings.resolved_wave_frame(time);
    let mut horizontal = Vec2::ZERO;
    let mut height = 0.0;
    for (band, family) in [frame.macro_wave, frame.micro_wave].into_iter().enumerate() {
        if family.state[1] == 0.0 {
            continue;
        }
        // Accumulate each band in its own units, just as the two GPU fields
        // are reconstructed independently before applying the broad gain.
        let mut band_height = 0.0;
        let scale = if band == 0 { settings.ocean_length() } else { 1.0 };
        for (rotation, blend) in [
            (Vec2::new(family.rotations[0], family.rotations[1]), 1.0 - family.state[2]),
            (Vec2::new(family.rotations[2], family.rotations[3]), family.state[2]),
        ] {
            if blend == 0.0 {
                continue;
            }
            for m in &coefficients[band] {
                let [kx, ky, a, phase] = m.data;
                if a == 0.0 {
                    continue;
                }
                let wavevector = Vec2::new(kx, ky);
                let weight = mixed_weight(family.state[3], m.transition_start);
                let omega = (9.81 * (wavevector / scale).length()).sqrt();
                for (direction, share) in [(wavevector, 1.0 - weight), (m.mixed, weight)] {
                    if share > 0.0 {
                        let kr = rotation.rotate(direction / scale);
                        let angle = kr.dot(p) - crate::water_controls::angular_phase(omega, family.state[0]) + phase;
                        let amplitude = a * family.state[1] * blend * share;
                        horizontal += -kr.normalize() * angle.sin() * amplitude * settings.ocean_chop() * 0.65;
                        band_height += angle.cos() * amplitude;
                    }
                }
            }
        }
        height += band_height * if band == 0 { broad_gain } else { 1.0 };
    }
    horizontal.extend(height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shore_harmonics_use_the_broad_fft_frequencies_and_seed_phases() {
        // Nearshore bins are baked into all three GPU consumers. A change
        // to the offshore generator must not silently detach their clocks.
        let shader = include_str!("shaders/shoreward_wave.wgsl");
        let lanes = |name: &str| -> Vec<f32> {
            let prefix = format!("const {name} = vec4f(");
            let (_, tail) = shader.split_once(&prefix).expect(name);
            tail.split_once(')')
                .unwrap()
                .0
                .split(',')
                .map(|v| v.trim().parse().unwrap())
                .collect()
        };
        let k = lanes("SHORE_K");
        let seeds = lanes("SHORE_SEED");
        let spectrum = evolution_modes(0);
        for (i, (x, y)) in [(6, 3_i32), (3, -8), (6, -11), (16, 8)].into_iter().enumerate() {
            let mode = spectrum[(y.rem_euclid(N as i32) as usize) * N as usize + x];
            assert!(mode[1][0] > 0.0, "coastal Fourier bin must carry a travelling mode");
            assert!((k[i] - Vec2::new(mode[0][0], mode[0][1]).length()).abs() < 0.000001);
            assert!((seeds[i] - mode[1][1]).abs() < 0.000001);
        }
    }

    #[test]
    fn water_ocean_height_cpu_fixed_source_gain_isolation() {
        let coefficients = [modes(0), modes(1)];
        for length in [0.5, 1.0, 2.0] {
            for strength in [0.0, 1.0, 2.0] {
                for chop in [0.0, 1.0, 2.0] {
                    let s = crate::WaterEffects {
                        experimental_ocean: true,
                        macro_amplitude: strength,
                        micro_amplitude: 2.0,
                        ocean_swell_length: length,
                        ocean_choppiness: chop,
                        ..Default::default()
                    };
                    for p in [Vec2::ZERO, Vec2::new(-17.3, 49.7)] {
                        let a = evaluate_gain(p, s, 3.25, &coefficients, 1.0);
                        let b = evaluate_gain(p, s, 3.25, &coefficients, BROAD_HEIGHT_GAIN);
                        let detail = evaluate(p, crate::WaterEffects { macro_amplitude: 0.0, ..s }, 3.25, &coefficients);
                        assert_eq!(a.truncate(), b.truncate());
                        assert!((b.z - (a.z - detail.z) * 3.0 - detail.z).abs() < 2e-6);
                        assert!(
                            (displacement(p, s, 3.25).z - a.z).abs() < 0.2453,
                            "fixed-source only, not inverse/world clearance"
                        );
                    }
                }
            }
        }
    }
    #[test]
    fn water_ocean_height_cross_language_contract() {
        assert!(include_str!("shaders/common.wgsl").contains(&format!("const BROAD_HEIGHT_GAIN: f32 = {BROAD_HEIGHT_GAIN:.1};")));
        assert!((0.9 * 2.0 * BROAD_HEIGHT_GAIN - 5.4).abs() < 1e-6);
    }
    #[test]
    fn water_ocean_normalization_and_zero() {
        for band in 0..2 {
            let mut m = modes(band);
            m.sort_by(|a, b| b.data[2].total_cmp(&a.data[2]));
            let residual: f32 = m.iter().skip(if band == 0 { 384 } else { 96 }).map(|m| m.data[2]).sum();
            eprintln!("ocean band {band} omitted L1 height {residual}m at strength 1");
            assert!(residual < [0.04, 0.04][band]);
        }
        for band in 0..2 {
            let m = modes(band);
            let sum: f32 = m.iter().map(|m| m.data[2]).sum();
            assert!((sum - [0.9, 0.075][band]).abs() < 1e-5);
        }
        let settings = crate::WaterEffects {
            experimental_ocean: true,
            macro_amplitude: 0.0,
            micro_amplitude: 0.0,
            ..Default::default()
        };
        assert_eq!(displacement(Vec2::new(73.0, -19.0), settings, 2.0), Vec3::ZERO);
        assert_eq!(crate::water_effects::surface_level(Vec2::ZERO, 2.0, settings, 20.0, 0.0), 20.0);
        let disabled = crate::WaterEffects {
            enabled: false,
            ..settings
        };
        assert_eq!(crate::water_effects::surface_level(Vec2::ZERO, 2.0, disabled, 20.0, 0.0), 20.0);
    }
    #[test]
    fn water_ocean_mixed_directions_keep_power_and_unique_travelling_pairs() {
        let heading = Vec2::new(0.94, 0.342).normalize();
        let crossing = Vec2::new(heading.y, -heading.x);
        for band in 0..2 {
            let spectrum = modes(band);
            let mut energy = 0.;
            let mut slopes = 0.;
            let mut axis = Vec2::ZERO;
            let mut sectors = Vec2::ZERO;
            let mut middle_slopes = 0.0;
            let mut wind_sea_slopes = Vec::new();
            for (index, mode) in spectrum.iter().enumerate() {
                let [kx, ky, amplitude, _phase] = mode.data;
                if amplitude <= 0. {
                    continue;
                }
                let x = index as u32 % N;
                let y = index as u32 / N;
                let mirror = ((N - y) % N) * N + (N - x) % N;
                assert_eq!(spectrum[mirror as usize].data[2], 0., "conjugate pair occupied twice");
                let k = Vec2::new(kx, ky);
                let direction = k.normalize();
                let bin = (k * ([256., 32.][band] / std::f32::consts::TAU))
                    .round()
                    .as_ivec2()
                    .rem_euclid(IVec2::splat(N as i32));
                assert_eq!(
                    (bin.y * N as i32 + bin.x) as usize,
                    index,
                    "phase must travel along the stored wavevector"
                );
                let power = amplitude * amplitude * 0.5;
                let variance = power * k.length_squared();
                energy += power;
                slopes += variance;
                let wavelength = std::f32::consts::TAU / k.length();
                if band == 0 && (9.0..28.0).contains(&wavelength) {
                    wind_sea_slopes.push(variance);
                }
                if (9.0..12.0).contains(&wavelength) {
                    middle_slopes += variance;
                }
                axis += variance
                    * Vec2::new(
                        direction.x * direction.x - direction.y * direction.y,
                        2. * direction.x * direction.y,
                    );
                if direction.dot(heading) > 30_f32.to_radians().cos() {
                    sectors.x += power;
                }
                if direction.dot(crossing) > 30_f32.to_radians().cos() {
                    sectors.y += power;
                }
            }
            let ratio = (slopes + axis.length()) / (slopes - axis.length());
            let rms = energy.sqrt();
            let slope_rms = slopes.sqrt();
            sectors /= energy;
            eprintln!(
                "band {band}: RMS height={rms:.7} m, RMS slope={slope_rms:.7}, principal/cross slope power={ratio:.2}, heading/cross energy={sectors:?}"
            );
            if band == 0 {
                // Keep roughly the original open-ocean height while resolving
                // working wave faces in the previous 6–12 m spectral gap.
                wind_sea_slopes.sort_unstable_by(|a, b| b.total_cmp(a));
                let top_six = wind_sea_slopes.iter().take(6).sum::<f32>() / wind_sea_slopes.iter().sum::<f32>();
                eprintln!("Six strongest intermediate modes carry {top_six:.3} of intermediate slope power");
                assert!(top_six < 0.42, "a few straight travelling fronts dominate the intermediate sea");
                assert!((0.06..0.075).contains(&rms));
                assert!((0.022..0.028).contains(&slope_rms));
                assert!((0.2..0.4).contains(&(middle_slopes / slopes)));
            } else {
                assert!((rms - 0.00323).abs() < 1e-5);
                assert!((slope_rms - 0.00673).abs() < 1e-5);
            }
            assert!((1.5..4.).contains(&ratio));
            assert!(sectors.x > 0.5);
            if band == 0 {
                assert!((0.15..0.35).contains(&sectors.y));
            }
        }
    }
    #[test]
    fn water_ocean_displaced_normal_matches_surface_tangents() {
        let settings = crate::WaterEffects {
            experimental_ocean: true,
            ..Default::default()
        };
        let p = Vec2::new(7.3, -4.9);
        let e = 0.01;
        let dx = (displacement(p + Vec2::X * e, settings, 1.0) - displacement(p - Vec2::X * e, settings, 1.0)) / (2.0 * e) + Vec3::X;
        let dy = (displacement(p + Vec2::Y * e, settings, 1.0) - displacement(p - Vec2::Y * e, settings, 1.0)) / (2.0 * e) + Vec3::Y;
        let n = dx.cross(dy).normalize();
        assert!(n.is_finite() && n.z > 0.0);
        assert!(n.dot(dx).abs() < 1e-6 && n.dot(dy).abs() < 1e-6);
    }
    #[test]
    fn water_ocean_controls_and_disabled_equivalence() {
        let base = crate::WaterEffects::default();
        let off = crate::WaterEffects {
            experimental_ocean: false,
            ocean_swell_length: 2.0,
            ocean_choppiness: 2.0,
            ..base
        };
        for p in [Vec2::ZERO, Vec2::new(13.0, -37.0)] {
            assert_eq!(
                crate::water_effects::surface_level(p, 7.0, base, 20.0, 0.0),
                crate::water_effects::surface_level(p, 7.0, off, 20.0, 0.0)
            );
        }
        let zero = crate::WaterEffects {
            experimental_ocean: true,
            macro_amplitude: 0.0,
            micro_amplitude: 0.0,
            ..base
        };
        assert_eq!(displacement(Vec2::ONE, zero, 7.0), Vec3::ZERO);
        let only_macro = crate::WaterEffects {
            experimental_ocean: true,
            micro_amplitude: 0.0,
            ..base
        };
        let only_micro = crate::WaterEffects {
            experimental_ocean: true,
            macro_amplitude: 0.0,
            ..base
        };
        let both = crate::WaterEffects {
            experimental_ocean: true,
            ..base
        };
        let p = Vec2::new(8.0, 19.0);
        assert!((displacement(p, only_macro, 2.0) + displacement(p, only_micro, 2.0) - displacement(p, both, 2.0)).length() < 1e-6);
    }
    #[test]
    fn water_ocean_detail_footprint_and_energy_bounds() {
        // Every pixel chord is a convex combination of the four signed diagonals.
        // Norm convexity bounds it by the longest diagonal; projected directional
        // width is |dot(k,dx)|+|dot(k,dy)|, attained by one signed diagonal.
        for dx in [Vec2::ZERO, Vec2::X, Vec2::new(0.02, 4.0), Vec2::new(-3.0, 2.0)] {
            for dy in [Vec2::ZERO, Vec2::Y, dx, -dx, Vec2::new(1.7, -0.3)] {
                let bound = (dx + dy).length().max((dx - dy).length());
                assert!(bound <= dx.length() + dy.length() + 1e-6);
                for i in 0..360 {
                    let k = Vec2::from_angle(i as f32 * std::f32::consts::TAU / 360.0);
                    assert!(k.dot(dx).abs() + k.dot(dy).abs() <= bound + 2e-6);
                }
            }
        }
        let smooth = |a: f32, b: f32, x: f32| {
            let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        for i in 0..2001 {
            let p = i as f32 / 1000.0;
            let f = 1.0 - smooth(0.225, 0.45, p);
            let l = (1.0 - f) * (1.0 - smooth(0.5, 1.0, p));
            assert!((0.0..=1.0).contains(&f) && (0.0..=1.0).contains(&(f + l)));
        }
        let m = modes(1);
        let full: f32 = m.iter().map(|m| m.data[2] * m.data[2]).sum();
        let long: f32 = m
            .iter()
            .filter(|m| Vec2::new(m.data[0], m.data[1]).length() <= std::f32::consts::PI)
            .map(|m| m.data[2] * m.data[2])
            .sum();
        assert!(long > 0.0 && long < full);
        eprintln!("long micro retained variance fraction {}", long / full);
        let env = include_str!("shaders/env.wgsl");
        assert!(env.contains("ocean_crest_material(in.ocean_source_xy.xy,in.level,ocean_footprint,water_ray,in.world_pos.z-in.level)"));
        assert!(env.contains(
            "ocean_spectral_surface(in.ocean_source_xy.xy,in.level,ocean_wave_footprint,ocean_dx,ocean_dy,wind.tangents,&broad_slope_variance)"
        ));
        let distant = include_str!("shaders/ocean_distant.wgsl");
        assert!(env.contains("let surface_variance=broad_slope_variance+wind.variance;"));
        assert!(env.contains("let environment_variance=ocean_reflection_variance(surface_variance,swell_light.y);"));
        assert!(env.contains("water_fx.counts.z!=0u),ocean_reflection_variance(surface_variance,0.0));"));
        assert!(env.contains("let subpixel=max(surface_variance-resolved_slope_variance,0.0);"));
        assert!(distant.contains("ocean_wind_surface_normal(p,level,footprint,shore,wind,delta,lift)"));
        assert!(distant.contains("return ocean_optical_normal(p,level,footprint);"));
        assert!(distant.contains("ocean_optical_weight(band,footprint)"));
    }
    #[test]
    fn water_ocean_gpu_fft_matches_direct_reference() {
        let _lock = crate::test_gpu::lock();
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("ocean GPU adapter");
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("ocean GPU device");
        let mut ocean = OceanGpu::new(&device);
        ocean.enable_distant(true);
        let original = include_str!("shaders/ocean.wgsl")
            .replace("scratch:array<vec4<f32>,128>", "scratch:array<vec2<f32>,128>")
            .replace(
                "scratch[lane]=source[field*SIZE+index];",
                "scratch[lane]=source[field*SIZE+index].xy;",
            )
            .replace(
                "let b=vec4<f32>(multiply(v.xy,twiddle),multiply(v.zw,twiddle));",
                "let b=multiply(v,twiddle);",
            )
            .replace(
                "destination[field*SIZE+index_out]=scratch[lane]/128.0;",
                "destination[field*SIZE+index_out]=vec4<f32>(scratch[lane]/128.0,0.0,0.0);",
            );
        let mut baseline = OceanGpu::with_shader(&device, &original);

        let settings = crate::WaterEffects {
            experimental_ocean: true,
            ..Default::default()
        };
        ocean.prepare(&queue, settings, 3.25);
        baseline.prepare(&queue, settings, 3.25);
        let bytes = u64::from(N * N * 6 * 16);
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let baseline_readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        ocean.encode(&mut encoder);
        baseline.encode(&mut encoder);
        encoder.copy_buffer_to_buffer(&baseline.buffer, 0, &baseline_readback, 0, bytes);
        encoder.copy_buffer_to_buffer(&ocean.buffer, 0, &readback, 0, bytes);
        queue.submit([encoder.finish()]);
        readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("ocean readback"));
        device.poll(wgpu::PollType::wait_indefinitely()).expect("ocean poll");
        let mapped = readback.get_mapped_range(..).expect("ocean mapped");
        let values = crate::readback::f32x4s(&mapped);
        baseline_readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("baseline map"));
        device.poll(wgpu::PollType::wait_indefinitely()).expect("baseline poll");
        let baseline_map = baseline_readback.get_mapped_range(..).expect("baseline mapped");
        let old = crate::readback::f32x4s(&baseline_map);
        for (i, (a, b)) in values.iter().zip(&old).enumerate() {
            assert_eq!(
                a[..2].iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                b[..2].iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                "baseline xy bit identity {i}"
            );
        }

        for v in &values {
            assert!(v.iter().all(|x| x.is_finite()));
            assert!(v[1].abs() < 1e-5 && v[3].abs() < 1e-5, "non-real FFT {v:?}");
        }
        // DFT projections independently show excluded short modes have no packed
        // energy; retained coefficients have exactly their original normalization.
        let broad = modes(0);
        for target_wavelength in [16., 32., 64.] {
            let target = broad
                .iter()
                .filter(|m| m.data[2] > 0.00001)
                .min_by(|a, b| {
                    let wavelength = |m: &&Mode| std::f32::consts::TAU / Vec2::new(m.data[0], m.data[1]).length();
                    (wavelength(a) - target_wavelength)
                        .abs()
                        .total_cmp(&(wavelength(b) - target_wavelength).abs())
                })
                .unwrap();
            let k = Vec2::new(target.data[0], target.data[1]);
            let mut projection = glam::DVec2::ZERO;
            for y in 0..128 {
                for x in 0..128 {
                    let phase = -k.dot(Vec2::new(x as f32, y as f32) * 2.);
                    projection += glam::DVec2::new(phase.cos() as f64, phase.sin() as f64) * values[y * 128 + x][2] as f64;
                }
            }
            let wavelength = std::f32::consts::TAU / k.length();
            let t = ((wavelength - 24.) / 16.).clamp(0., 1.);
            let weight = t * t * (3. - 2. * t);
            let amplitude = projection.length() * 2. / 16384.;
            assert!(
                (amplitude - target.data[2] as f64 * weight as f64).abs() < 0.00002,
                "physical packed broad lambda={wavelength} measured={amplitude} weight={weight}"
            );
        }
        let micro = modes(1);
        for target in [
            micro
                .iter()
                .find(|m| m.data[2] > 0.00001 && Vec2::new(m.data[0], m.data[1]).length() > std::f32::consts::PI)
                .expect("short mode"),
            micro
                .iter()
                .find(|m| m.data[2] > 0.00001 && Vec2::new(m.data[0], m.data[1]).length() < std::f32::consts::PI)
                .expect("long mode"),
        ] {
            let k = Vec2::new(target.data[0], target.data[1]);
            let mut projection = glam::DVec2::ZERO;
            for y in 0..128 {
                for x in 0..128 {
                    let phase = f64::from(k.dot(Vec2::new(x as f32, y as f32) * 0.25));
                    projection += glam::DVec2::new(phase.cos(), -phase.sin()) * f64::from(values[49152 + y * 128 + x][2]);
                }
            }
            let amplitude = projection.length() * 2.0 / 16384.0;
            let expected = if k.length() > std::f32::consts::PI {
                0.0
            } else {
                f64::from(target.data[2])
            };
            assert!((amplitude - expected).abs() < 1e-7, "DFT subset {amplitude} vs {expected}");
        }
        for (x, y) in [(0, 0), (17, 39), (91, 125), (127, 63)] {
            // Both patch lattices coincide at integer multiples of 2m.
            let p = Vec2::new(x as f32 * 2.0, y as f32 * 2.0);
            let direct = evaluate(p, settings, 3.25, &[modes(0), modes(1)]);
            let index = (y * N + x) as usize;
            let detail = (((y * 8) % N) * N + (x * 8) % N) as usize;
            let gpu = Vec3::new(
                values[16384 + index][0] + values[65536 + detail][0],
                values[32768 + index][0] + values[81920 + detail][0],
                values[index][0] + values[49152 + detail][0],
            );
            assert!((gpu - direct).length() < 2e-5, "{gpu:?} vs {direct:?}");
            let mut subset = modes(1);
            for m in &mut subset {
                if Vec2::new(m.data[0], m.data[1]).length() > std::f32::consts::PI {
                    m.data[2] = 0.0;
                }
            }
            let expected = evaluate(p, settings, 3.25, &[Vec::new(), subset]);
            let packed = Vec3::new(values[65536 + detail][2], values[81920 + detail][2], values[49152 + detail][2]);
            assert!((packed - expected).length() < 2e-5, "packed subset {packed:?} != {expected:?}");
        }
    }
    #[test]
    fn water_ocean_distant_controls_xy_micro_bitidentity_gpu() {
        let _lock = crate::test_gpu::lock();
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
        let mut current = OceanGpu::new(&device);
        current.enable_distant(true);
        let mut old = OceanGpu::with_shader(&device, include_str!("shaders/ocean.wgsl"));
        let bytes = 6 * 16384 * 16;
        let read = |label| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: bytes,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let a = read("packed current");
        let b = read("previous zero broad packed");
        for length in [0.5, 1., 2.] {
            for time in [0., 3.25, 17.] {
                let settings = crate::WaterEffects {
                    enabled: true,
                    experimental_ocean: true,
                    ocean_swell_length: length,
                    ocean_choppiness: 2.,
                    macro_amplitude: 2.,
                    micro_amplitude: 2.,
                    ..Default::default()
                };
                current.prepare(&queue, settings, time);
                old.prepare(&queue, settings, time);
                let mut encoder = device.create_command_encoder(&Default::default());
                current.encode(&mut encoder);
                old.encode(&mut encoder);
                encoder.copy_buffer_to_buffer(&current.buffer, 0, &a, 0, bytes);
                encoder.copy_buffer_to_buffer(&old.buffer, 0, &b, 0, bytes);
                queue.submit([encoder.finish()]);
                a.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
                b.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
                device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
                let am = a.get_mapped_range(..).unwrap();
                let bm = b.get_mapped_range(..).unwrap();
                let av = crate::readback::f32x4s(&am);
                let bv = crate::readback::f32x4s(&bm);
                let mut packed_energy = 0f64;
                for (i, (x, y)) in av.iter().zip(bv.iter()).enumerate() {
                    assert_eq!(
                        x[..2].iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                        y[..2].iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                        "xy bits length{length} time{time} cell{i}"
                    );
                    if i >= 49152 {
                        assert_eq!(x.map(f32::to_bits), y.map(f32::to_bits), "micro all lanes bit exact");
                    }
                    if i < 16384 {
                        packed_energy += (x[2] as f64).powi(2);
                    }
                    assert!(x.iter().all(|v| v.is_finite()));
                }
                // Compare a deterministic packed FFT lattice grid against the same
                // evolved f32 coefficients with independent f64 reconstruction.
                // Positive cubic taps preserve this L-infinity error budget.
                let gain_modes = modes(0);
                let frame = settings.resolved_wave_frame(time);
                let family = frame.macro_wave;
                let terms: Vec<_> = gain_modes
                    .iter()
                    .enumerate()
                    .filter(|(_, m)| m.data[2] > 0.)
                    .map(|(i, m)| {
                        let k = Vec2::new(m.data[0], m.data[1]) / length;
                        let phase = m.data[3] - crate::water_controls::angular_phase((9.81 * k.length()).sqrt(), family.state[0]);
                        let wavelength = std::f32::consts::TAU / k.length();
                        let t = ((wavelength - 24.) / 16.).clamp(0., 1.);
                        (
                            i % 128,
                            i / 128,
                            f64::from(phase),
                            f64::from(m.data[2] * family.state[1] * t * t * (3. - 2. * t)),
                        )
                    })
                    .collect();
                let mut maximum = 0f64;
                for y in (0..128).step_by(7) {
                    for x in (0..128).step_by(5) {
                        let exact = terms
                            .iter()
                            .map(|(kx, ky, p, a)| a * (p + std::f64::consts::TAU * (*kx * x + *ky * y) as f64 / 128.).cos())
                            .sum::<f64>();
                        maximum = maximum.max((exact - f64::from(av[y * 128 + x][2])).abs());
                    }
                }
                assert!(maximum < 0.0002, "packed FFT reserve length={length} time={time} error={maximum}");
                eprintln!("GAIN_FFT_RESERVE length={length} time={time} error={maximum} allowance=0.0002 amplitude=2 cubic=convex");
                let coefficients = modes(0);
                let target = coefficients
                    .iter()
                    .filter(|m| m.data[2] > 0.00001)
                    .min_by(|a, b| {
                        let wavelength = |m: &&Mode| std::f32::consts::TAU / Vec2::new(m.data[0], m.data[1]).length();
                        (wavelength(a) - 32.).abs().total_cmp(&(wavelength(b) - 32.).abs())
                    })
                    .unwrap();
                let k = Vec2::new(target.data[0], target.data[1]);
                let lambda = std::f32::consts::TAU / k.length() * length;
                let t = ((lambda - 24.) / 16.).clamp(0., 1.);
                let weight = t * t * (3. - 2. * t);
                let mut projection = glam::DVec2::ZERO;
                for (index, v) in av[..16384].iter().enumerate() {
                    let phase = -k.dot(Vec2::new((index % 128) as f32, (index / 128) as f32) * 2.);
                    projection += glam::DVec2::new(phase.cos() as f64, phase.sin() as f64) * v[2] as f64;
                }
                let measured = projection.length() * 2. / 16384.;
                assert!(
                    (measured - target.data[2] as f64 * 2. * weight as f64).abs() < 0.00002,
                    "physical lambda={lambda} length={length} weight={weight} measured={measured}"
                );
                assert!(packed_energy > 0.);
                eprintln!(
                    "DISTANT_FFT length={length} time={time} full_xy_micro_bits_identical=true packed_height_variance={}",
                    packed_energy / 16384.
                );
                drop(am);
                drop(bm);
                a.unmap();
                b.unmap();
            }
        }
    }
    #[test]
    fn water_ocean_rendered_envelope_normal_gpu_matches_final_tangents() {
        let _lock = crate::test_gpu::lock();
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("ocean normal adapter");
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("ocean normal device");
        let common = crate::COMMON_SHADER;
        let start = common.find("fn ocean_render_displacement(").expect("render helper");
        let end = common[start..].find("// Optical-only virtual surface").expect("normal helper end") + start;
        // Isolate the actual production envelope/normal functions. A smooth
        // chopped field makes the envelope-gradient contribution measurable;
        // the independent FFT lattice test above verifies spectral generation.
        let source = format!(
            "{}\n{}\n{}",
            r#"
struct Frame { camera_pos:vec4<f32> }
struct Fx { caustic_center:vec4<f32> }
var<private> water_fx:Fx;
struct OceanSample { d:vec3<f32>, dx:vec3<f32>, dy:vec3<f32> };
fn ocean_shore_sample(p:vec2<f32>,level:f32)->vec3<f32>{return vec3<f32>(1.0,0.0,0.0);}
// This open-water field has full wind ripple support and no coastal lift.
fn ocean_ripple_wetness(p:vec2<f32>,level:f32)->f32{return 1.0;}
fn ocean_shoal_lift(p:vec2<f32>,level:f32,shore:vec3<f32>)->vec3<f32>{return vec3<f32>(0.0);}
fn ocean_optical_height_sample(p:vec2<f32>,level:f32,band:u32)->OceanSample {return ocean_height_sample(p,level,band);}
fn ocean_height_sample(p:vec2<f32>,level:f32,band:u32)->OceanSample {
 return OceanSample(ocean_displacement(p,20.0),vec3<f32>(-sin(p.x*0.07)*0.105,0.0,cos(p.x*0.05+p.y*0.03)*0.05),vec3<f32>(0.0,cos(p.y*0.09)*0.072,cos(p.x*0.05+p.y*0.03)*0.03));
}
var<private> frame:Frame;
@group(0) @binding(0) var<storage,read_write> result:array<vec4<f32>>;
fn ocean_displacement(p:vec2<f32>,level:f32)->vec3<f32>{
    return vec3<f32>(cos(p.x*0.07)*1.5,sin(p.y*0.09)*0.8,sin(p.x*0.05+p.y*0.03));
}
"#,
            &common[start..end],
            r#"
@compute @workgroup_size(1)
fn main(@builtin(global_invocation_id) id:vec3<u32>){
    frame.camera_pos=vec4<f32>(13.0,-9.0,22.0,0.0);
    let radii=array<f32,8>(0.0,127.9,128.0,160.0,192.0,255.9,256.0,300.0);
    let h=0.70710678118;
    let headings=array<vec2<f32>,8>(vec2<f32>(1,0),vec2<f32>(h,h),vec2<f32>(0,1),vec2<f32>(-h,h),
        vec2<f32>(-1,0),vec2<f32>(-h,-h),vec2<f32>(0,-1),vec2<f32>(h,-h));
    let p=frame.camera_pos.xy+headings[id.x%8u]*radii[id.x/8u];
    result[128u+id.x]=vec4<f32>(ocean_displacement(p,20.0),0.0);
    result[id.x*2u]=vec4<f32>(ocean_render_displacement(p,20.0),1.0);
    result[id.x*2u+1u]=vec4<f32>(ocean_normal(p,20.0),1.0);
}
"#
        );
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("production ocean rendered tangents"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
            label: Some("ocean normal test"),
            layout: None,
            module: &shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let bytes = 64 * 3 * 16;
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: bytes,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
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
            pass.dispatch_workgroups(64, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, bytes);
        queue.submit([encoder.finish()]);
        readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("ocean normal map"));
        device.poll(wgpu::PollType::wait_indefinitely()).expect("ocean normal poll");
        let mapped = readback.get_mapped_range(..).expect("ocean normal mapped");
        let values = crate::readback::f32x4s(&mapped);
        let camera = Vec2::new(13.0, -9.0);
        let field = |p: Vec2| {
            let t = ((p.distance(camera) - 128.0) / 128.0).clamp(0.0, 1.0);
            Vec3::new((p.x * 0.07).cos() * 1.5, (p.y * 0.09).sin() * 0.8, (p.x * 0.05 + p.y * 0.03).sin()) * (1.0 - t * t * (3.0 - 2.0 * t))
        };
        for i in 0..64 {
            let angle = (i % 8) as f32 * std::f32::consts::FRAC_PI_4;
            let p = camera + Vec2::new(angle.cos(), angle.sin()) * [0.0, 127.9, 128.0, 160.0, 192.0, 255.9, 256.0, 300.0][i / 8];
            let e = 0.12;
            let dx = Vec3::X * (2.0 * e) + field(p + Vec2::X * e) - field(p - Vec2::X * e);
            let dy = Vec3::Y * (2.0 * e) + field(p + Vec2::Y * e) - field(p - Vec2::Y * e);
            let expected = dx.cross(dy).normalize();
            let d = Vec3::from_slice(&values[i * 2]);
            let n = Vec3::from_slice(&values[i * 2 + 1]);
            // Measure the envelope independently of backend trigonometric precision.
            let raw = Vec3::from_slice(&values[128 + i]);
            let t = ((p.distance(camera) - 128.0) / 128.0).clamp(0.0, 1.0);
            let envelope = 1.0 - t * t * (3.0 - 2.0 * t);
            assert!((d - raw * envelope).length() < 0.0001, "displacement {i}: {d:?}");
            assert!((n - expected).length() < 0.0001, "normal {i}: {n:?} {expected:?}");
            if i >= 56 {
                assert_eq!(d, Vec3::ZERO);
                assert_eq!(n, Vec3::Z);
            }
        }
    }
    #[test]
    fn water_ocean_atlas_edge_and_optical_gpu() {
        let _lock = crate::test_gpu::lock();
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("ocean normal adapter");
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("ocean normal device");
        let common = crate::COMMON_SHADER;
        let start = common.find("fn ocean_shore_sample(").expect("render helper");
        let end = common[start..].find("fn ocean_shoal_lift(").expect("normal helper end") + start;
        // Sample the uploaded shore atlas with production normal and wetness code.
        // This fixture isolates the FFT and supplies no incoming coastal train.
        let source = format!(
            "{}\n{}\n{}",
            r#"
struct Frame { camera_pos:vec4<f32> }
struct Family { rotations:vec4<f32>, state:vec4<f32> }
struct Wave { macro_wave:Family, micro_wave:Family }
struct Fx { area:vec4<f32>, caustic_center:vec4<f32>, wave_frame:Wave }
var<private> frame:Frame;
var<private> water_fx:Fx;
var<private> waves_on:bool;
@group(0) @binding(2) var water_ground:texture_2d<f32>;
var<private> ocean_support:array<vec2<f32>,2>;
fn ocean_support_load(i:u32)->vec2<f32>{return ocean_support[i];}
var<private> clock:f32;
@group(0) @binding(0) var<storage,read_write> result:array<vec4<f32>>;
fn ocean_shoal_lift(p:vec2<f32>,level:f32,shore:vec3<f32>)->vec3<f32>{return vec3<f32>(0.0);}
fn water_fx_bed(p:vec2<f32>)->vec2<f32>{
    if(p.x<0.0 || p.x>128.0){return vec2<f32>(0.0,20.0);}
    return vec2<f32>(19.6,20.0);
}
struct OceanSample { d:vec3<f32>, dx:vec3<f32>, dy:vec3<f32> };
fn ocean_optical_height_sample(p:vec2<f32>,level:f32,band:u32)->OceanSample {return ocean_height_sample(p,level,band);}
fn ocean_height_sample(p:vec2<f32>,level:f32,band:u32)->OceanSample {
 let k=select(0.13,2.1,band!=0u);let a=select(0.7,0.04,band!=0u);
 let strength=select(0.0,water_fx.wave_frame.macro_wave.state.y,waves_on);
 return OceanSample(ocean_endpoint(p,band,vec2<f32>(1.0,0.0))*select(0.0,1.0,waves_on),vec3<f32>(-sin(p.x*k+clock)*a*0.4*k,0.0,cos(p.x*k+clock)*a*k)*strength,vec3<f32>(0.0));
}
fn ocean_endpoint(p:vec2<f32>,band:u32,r:vec2<f32>)->vec3<f32>{
    let k=select(0.13,2.1,band!=0u);let a=select(0.7,0.04,band!=0u);
    return vec3<f32>(cos(p.x*k+clock)*a*0.4,0.0,sin(p.x*k+clock)*a)*water_fx.wave_frame.macro_wave.state.y;
}
fn ocean_displacement(p:vec2<f32>,level:f32)->vec3<f32>{
    if(!waves_on){return vec3<f32>(0.0);}
    return ocean_endpoint(p,0u,vec2<f32>(1.0,0.0))*ocean_shallow_influence(p,level);
}
"#,
            [
                &common[common.find("fn ocean_weights(").expect("weights")..common.find("fn ocean_endpoint_sample(").expect("weights end")],
                &common[start..end]
            ]
            .join(" "),
            r#"
@compute @workgroup_size(1)
fn main(@builtin(global_invocation_id) id:vec3<u32>){
    frame.camera_pos=vec4<f32>(80.0,40.0,22.0,0.0);
    water_fx.area=vec4<f32>(0.0,0.0,128.0,0.0);
    water_fx.caustic_center=vec4<f32>(64.0,64.0,1.0,0.0);
    let mode=id.x%8u;
    waves_on=mode!=4u;clock=select(0.0,1.0,mode==3u);
    let strength=select(1.0,0.0,mode==5u);
    water_fx.wave_frame.macro_wave=Family(vec4<f32>(1.0,0.0,1.0,0.0),vec4<f32>(0.0,strength,0.0,0.0));
    water_fx.wave_frame.micro_wave=water_fx.wave_frame.macro_wave;
    let xs=array<f32,8>(-0.01,0.0,0.01,0.1,3.0,12.0,80.0,400.0);
    let p=vec2<f32>(xs[id.x/8u],40.0);
    let footprints=array<f32,8>(0.01,1.0,6.0,0.01,0.01,0.01,0.3,4.5);
    result[128u+id.x]=vec4<f32>(ocean_endpoint(p,0u,vec2<f32>(1.0,0.0)),0.0);
    result[id.x*2u]=vec4<f32>(ocean_render_displacement(p,20.0),ocean_shallow_influence(p,20.0));
    result[id.x*2u+1u]=vec4<f32>(ocean_optical_normal(p,20.0,footprints[mode]),1.0);
}
"#
        );
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("production ocean rendered tangents"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
            label: Some("ocean normal test"),
            layout: None,
            module: &shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let bytes = 64 * 3 * 16;
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: bytes,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let ground = super::grid_tests::ground_texture(&device, &queue, &vec![[19.6, 20.0]; 4096]);
        let ground_view = ground.create_view(&Default::default());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&ground_view),
                },
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: output.as_entire_binding(),
                },
            ],
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(64, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, bytes);
        queue.submit([encoder.finish()]);
        readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("ocean normal map"));
        device.poll(wgpu::PollType::wait_indefinitely()).expect("ocean normal poll");
        let mapped = readback.get_mapped_range(..).expect("ocean normal mapped");
        let values = crate::readback::f32x4s(&mapped);
        let smooth = |a: f32, b: f32, x: f32| {
            let v = ((x - a) / (b - a)).clamp(0.0, 1.0);
            v * v * (3.0 - 2.0 * v)
        };
        let xs = [-0.01, 0.0, 0.01, 0.1, 3.0, 12.0, 80.0, 400.0];
        for i in 0..64 {
            let mode = i % 8;
            let x = xs[i / 8];
            let footprint = [0.01, 1.0, 6.0, 0.01, 0.01, 0.01, 0.3, 4.5][mode];
            let d = Vec3::from_slice(&values[i * 2]);
            let n = Vec3::from_slice(&values[i * 2 + 1]);
            // Independently differentiate the smooth spectrum and shore with a small
            // numerical stencil, including hard atlas edges.
            let coverage = |x: f32| smooth(0.0, 12.0, (x - 7.0).min(117.0 - x));
            let shore_at = |x: f32| 1.0 + (smooth(0.08, 2.4, 0.4) - 1.0) * coverage(x);
            let mut derivative = Vec3::ZERO;
            if mode != 4 && mode != 5 {
                for (k, a, shortest) in [(0.13, 0.7, 9.0), (2.1, 0.04, 0.9)] {
                    let angle: f32 = x * k + if mode == 3 { 1.0 } else { 0.0 };
                    let filter = if shortest == 0.9 {
                        1.0 - smooth(0.5, 1.0, footprint)
                    } else {
                        1.0 - smooth(shortest * 0.25, shortest * 0.5, footprint)
                    };
                    let v = Vec3::new(angle.cos() * a * 0.4, 0.0, angle.sin() * a);
                    let dv = Vec3::new(-angle.sin() * a * 0.4 * k, 0.0, angle.cos() * a * k);
                    if shortest == 0.9 {
                        // The wind-wave normal scales optical slope by the local water column.
                        // A gradient of this attenuation must not manufacture a ripple.
                        let wet = 1.0 + (smooth(0.02, 0.60, 0.4) - 1.0) * coverage(x);
                        derivative += dv * wet * filter;
                    } else {
                        derivative += (dv * shore_at(x) + v * (shore_at(x + 0.001) - shore_at(x - 0.001)) / 0.002) * filter;
                    }
                }
            }
            let dx = Vec3::X + derivative;
            let expected = dx.cross(Vec3::Y).normalize();
            // Apply the independent attenuation oracle to the actual incident sample.
            let raw = Vec3::from_slice(&values[128 + i]);
            let envelope = 1.0 - smooth(128.0, 256.0, (x - 80.0).abs());
            let geometry = if mode == 4 || mode == 5 {
                Vec3::ZERO
            } else {
                raw * shore_at(x) * envelope
            };
            assert!((d - geometry).length() < 0.0001, "geometry {i}");
            assert!((n - expected).length() < 0.0002, "optical {i}: {n:?} {expected:?}");
            assert!(n.is_finite());
            if mode == 4 || mode == 5 {
                assert_eq!(n, Vec3::Z);
                assert_eq!(d, Vec3::ZERO);
            }
            if i == 56 {
                assert!((n - Vec3::Z).length() > 0.01);
                assert_eq!(d, Vec3::ZERO);
            }
            if i == 58 {
                assert_eq!(n, Vec3::Z);
            }
        }
        // Actual production shallow influence is C1 across the hard bed edge.
        assert!((values[0][3] - values[16][3]).abs() < 0.00001);
        assert!((values[1][0] - values[17][0]).abs() < 0.001);
        assert!(
            (Vec3::from_slice(&values[113]) - Vec3::from_slice(&values[119])).length() > 0.01,
            "animated far normal"
        );
    }
    #[test]
    fn water_ocean_real_fft_optical_animation_gpu() {
        let _lock = crate::test_gpu::lock();
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("ocean normal adapter");
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("ocean normal device");
        // Actual production samplers and normals over the real evolved inverse FFT,
        // at two integrated times. Geometry stays flat at the far probes.
        let source = format!(
            "{}\n{}\n{}",
            r#"
struct Frame { camera_pos:vec4<f32> }
struct Family { rotations:vec4<f32>, state:vec4<f32> }
struct Wave { macro_wave:Family, micro_wave:Family }
struct Fx { area:vec4<f32>, caustic_center:vec4<f32>, wave_frame:Wave }
var<private> frame:Frame;
var<private> water_fx:Fx;
var<private> waves_on:bool;
@group(0) @binding(2) var water_ground:texture_2d<f32>;
var<private> ocean_support:array<vec2<f32>,2>;
fn ocean_support_load(i:u32)->vec2<f32>{return ocean_support[i];}
@group(0) @binding(0) var<storage,read_write> result:array<vec4<f32>>;
@group(0) @binding(1) var<storage,read> ocean_field:array<vec4<f32>>;
fn water_fx_on(bit:u32)->bool{return waves_on;}
fn water_fx_bed(p:vec2<f32>)->vec2<f32>{
    return vec2<f32>(0.0,20.0);
}
"#,
            crate::ocean_test_kernel(),
            r#"
// Optical micro-ripples tilt the ray in locally wet water. The normals
// deliberately omit the derivative of the cosmetic wetness mask, so freeze
// that multiplier at the center of the numerical differentiation stencil.
fn optical_reference(p:vec2<f32>,level:f32,fp:f32,wet:f32)->vec3<f32>{
    let shore=ocean_shore_sample(p,level);
    var delta=vec3<f32>(0.0,0.0,ocean_shoal_lift(p,level,shore).x*ocean_optical_weight(0u,fp));
    for(var band=0u;band<3u;band++){
        delta+=ocean_optical_height_sample(p,level,band).d*ocean_optical_weight(band,fp)*select(shore.x,wet,band>0u);
    }
    return delta;
}
@compute @workgroup_size(1)
fn main(@builtin(global_invocation_id) id:vec3<u32>){
    frame.camera_pos=vec4<f32>(80.0,40.0,22.0,0.0);
    water_fx.area=vec4<f32>(0.0,0.0,128.0,0.0);
    water_fx.caustic_center=vec4<f32>(64.0,64.0,1.0,0.0);
    let mode=id.x%8u;
    let variant=id.x/8u;
    waves_on=true;
    let strength=1.0;
    water_fx.wave_frame.macro_wave=Family(vec4<f32>(1.0,0.0,1.0,0.0),vec4<f32>(0.0,strength,0.0,0.0));
    water_fx.wave_frame.micro_wave=water_fx.wave_frame.macro_wave;
    if(variant>=1u){
        water_fx.wave_frame.micro_wave.rotations=vec4<f32>(0.8,0.6,0.6,-0.8);
        water_fx.wave_frame.micro_wave.state.z=0.37;
    }
    var p=vec2<f32>(select(400.0,80.0,mode==0u),40.0);
    if(variant>=2u){p=vec2<f32>(2.0+f32(variant)*1.3,40.0);}
    if(variant==7u){waves_on=false;}

    let footprints=array<f32,8>(1.0,0.01,6.0,0.3,0.45,1.0,3.0,4.5);
    result[id.x*3u]=vec4<f32>(ocean_normal(p,20.0),1.0);
    let fp=footprints[mode];
    let n=ocean_optical_normal(p,20.0,fp);
    result[id.x*3u+1u]=vec4<f32>(n,1.0);
    let shore=ocean_shore_sample(p,20.0).x;
    let wet=select(shore,ocean_ripple_wetness(p,20.0),fp<1.0 && shore<1.0);
    let e=0.002;
    let px=p+vec2<f32>(e,0.0);let mx=p-vec2<f32>(e,0.0);
    let py=p+vec2<f32>(0.0,e);let my=p-vec2<f32>(0.0,e);
    let tx=vec3<f32>(1.0,0.0,0.0)+(optical_reference(px,20.0,fp,wet)-optical_reference(mx,20.0,fp,wet))/(px.x-mx.x);
    let ty=vec3<f32>(0.0,1.0,0.0)+(optical_reference(py,20.0,fp,wet)-optical_reference(my,20.0,fp,wet))/(py.y-my.y);
    result[id.x*3u+2u]=vec4<f32>(normalize(cross(tx,ty)),1.0);

}
"#
        );
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("production ocean rendered tangents"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
            label: Some("ocean normal test"),
            layout: None,
            module: &shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let bytes = 64 * 3 * 16;
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: bytes,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let ground = super::grid_tests::ground_texture(
            &device,
            &queue,
            &(0..4096).map(|i| [if i % 64 < 8 { 19.6 } else { 0.0 }, 20.0]).collect::<Vec<_>>(),
        );
        let ground_view = ground.create_view(&Default::default());
        let mut ocean = OceanGpu::new(&device);
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&ground_view),
                },
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: output.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: ocean.buffer.as_entire_binding(),
                },
            ],
        });
        let mut frames = Vec::new();
        for time in [3.25, 3.25, 4.25] {
            ocean.prepare(
                &queue,
                crate::WaterEffects {
                    experimental_ocean: true,
                    ..Default::default()
                },
                time,
            );
            let mut encoder = device.create_command_encoder(&Default::default());
            ocean.encode(&mut encoder);
            {
                let mut pass = encoder.begin_compute_pass(&Default::default());
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, &group, &[]);
                pass.dispatch_workgroups(64, 1, 1);
            }
            encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, bytes);
            queue.submit([encoder.finish()]);
            readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("ocean normal map"));
            device.poll(wgpu::PollType::wait_indefinitely()).expect("ocean normal poll");
            let mapped = readback.get_mapped_range(..).expect("ocean normal mapped");
            let values = crate::readback::f32x4s(&mapped);
            for i in 0..64 {
                let error = (Vec3::from_slice(&values[i * 3 + 1]) - Vec3::from_slice(&values[i * 3 + 2])).length();
                assert!(error < 0.0002, "actual optical tangent {i}: {error}");
                if i >= 56 {
                    assert_eq!(Vec3::from_slice(&values[i * 3 + 1]), Vec3::Z);
                }

                assert!(Vec3::from_slice(&values[i * 3 + 1]).is_finite());
                if i % 8 == 0 && i < 16 {
                    assert!(
                        (Vec3::from_slice(&values[i * 3]) - Vec3::from_slice(&values[i * 3 + 1])).length() < 1e-6,
                        "near not doubled"
                    );
                }
                if i % 8 == 1 && i < 16 {
                    assert!((Vec3::from_slice(&values[i * 3 + 1]) - Vec3::Z).length() > 0.001, "far detail");
                    assert_eq!(Vec3::from_slice(&values[i * 3]), Vec3::Z);
                }
                if i % 8 == 2 {
                    assert_eq!(Vec3::from_slice(&values[i * 3 + 1]), Vec3::Z, "footprint rejected");
                }
            }
            frames.push(Vec3::from_slice(&values[4]));
            drop(mapped);
            readback.unmap();
        }
        assert_eq!(frames[0], frames[1], "frozen FFT/optical frame");
        assert!((frames[0] - frames[2]).length() > 0.001, "real FFT far normals animate");
    }
    #[test]
    fn water_ocean_motion_sampling_gpu() {
        let _lock = crate::test_gpu::lock();
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("ocean normal adapter");
        eprintln!("motion adapter: {:?}", adapter.get_info());
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("ocean normal device");
        // Numeric-only frozen production FFT/BRDF, not raster capture.
        // Neutral support isolates optics; SSR, EEP assets and triangles are excluded.
        let env = include_str!("shaders/env.wgsl");
        let bs = env.find("fn legacy_water_punctual(").expect("BRDF start");
        let be = bs + env[bs..].find("// Vertical metres").expect("BRDF end");
        let brdf = &env[bs..be];
        let source = format!(
            "{}\n{}\n{}\n{}",
            r#"
struct Frame { camera_pos:vec4<f32> }
struct Family { rotations:vec4<f32>, state:vec4<f32> }
struct Wave { macro_wave:Family, micro_wave:Family }
struct Fx { area:vec4<f32>, caustic_center:vec4<f32>, wave_frame:Wave }
var<private> frame:Frame;
var<private> water_fx:Fx;
var<private> waves_on:bool;
@group(0) @binding(2) var water_ground:texture_2d<f32>;
var<private> ocean_support:array<vec2<f32>,2>;
fn ocean_support_load(i:u32)->vec2<f32>{return ocean_support[i];}
@group(0) @binding(0) var<storage,read_write> result:array<vec4<f32>>;
@group(0) @binding(1) var<storage,read> ocean_field:array<vec4<f32>>;
fn water_fx_on(bit:u32)->bool{return waves_on;}
fn water_fx_bed(p:vec2<f32>)->vec2<f32>{
    return vec2<f32>(0.0,20.0);
}
"#,
            crate::ocean_test_kernel(),
            brdf,
            r#"
const PI:f32=3.141592653589793;
fn shade(n:vec3<f32>,v:vec3<f32>,rough:f32)->f32 {
 return legacy_water_punctual(n,v,normalize(vec3<f32>(0.1,0.8,0.6)),rough,vec3<f32>(1.0)).x;
}
@compute @workgroup_size(1)
fn main(@builtin(global_invocation_id) id:vec3<u32>){

    let probe=id.x%16u;let tick=(id.x/16u)%32u;let path=id.x/512u;
    let t=f32(tick)/31.0;
    let anchor=vec2<f32>(400.0+f32(probe%4u)*2.71,40.0+f32(probe/4u)*3.13);
    var camera=vec3<f32>(anchor+vec2<f32>(0.0,-8.0),26.0);
    if(path==1u){camera=vec3<f32>(anchor+vec2<f32>(0.0,-80.0),23.0);}
    if(path==2u){camera=vec3<f32>(anchor+vec2<f32>(sin(t*0.5)*18.0,-cos(t*0.5)*18.0),26.0);}
    if(path==3u){camera.x+=t*4.0;}
    camera.y+=t*0.7;
    frame.camera_pos=vec4<f32>(camera,0.0);
    water_fx.area=vec4<f32>(0.0,0.0,128.0,0.0);water_fx.caustic_center=vec4<f32>(0.0,0.0,1.0,0.0);
    waves_on=true;
    water_fx.wave_frame.macro_wave=Family(vec4<f32>(1.0,0.0,1.0,0.0),vec4<f32>(0.0,1.0,0.0,0.0));
    water_fx.wave_frame.micro_wave=water_fx.wave_frame.macro_wave;
    let tracked=vec3<f32>(anchor,20.0);let v=normalize(camera-tracked);
    let right=normalize(cross(vec3<f32>(0.0,0.0,1.0),v));let up=cross(v,right);
    let scale=distance(camera,tracked)*1.1547005/720.0;
    let dx=(right.xy-right.z/v.z*v.xy)*scale;let dy=(up.xy-up.z/v.z*v.xy)*scale;
    let fp=max(length(dx+dy),length(dx-dy));
    let phase=vec2<f32>(fract(t*2.31+f32(probe)*0.17),fract(t*1.73))-0.5;
    let p=anchor+dx*phase.x+dy*phase.y;
    let n=ocean_optical_normal(p,20.0,fp);
    let rough=clamp(0.02*0.65+max(length(dx),length(dy))*0.06,0.035,0.25);
    var mean=vec3<f32>(0.0);var reference=0.0;var ref8=0.0;
    for(var y=0u;y<16u;y++){for(var x=0u;x<16u;x++){
      let q=anchor+dx*((f32(x)+0.5)/16.0-0.5)+dy*((f32(y)+0.5)/16.0-0.5);
      let sn=ocean_optical_normal(q,20.0,0.0);mean+=sn/256.0;reference+=shade(sn,v,rough)/256.0;
    }}
    for(var y=0u;y<8u;y++){for(var x=0u;x<8u;x++){
      let q=anchor+dx*((f32(x)+0.5)/8.0-0.5)+dy*((f32(y)+0.5)/8.0-0.5);
      ref8+=shade(ocean_optical_normal(q,20.0,0.0),v,rough)/64.0;
    }}
    let nx=ocean_optical_normal(p+dx,20.0,fp)-n;let ny=ocean_optical_normal(p+dy,20.0,fp)-n;
    let aa=pow(min(pow(rough,4.0)+min((dot(nx,nx)+dot(ny,ny))/12.0,0.01),1.0),0.25);
    result[id.x*3u]=vec4<f32>(shade(n,v,rough),shade(n,v,aa),reference,ref8);
    result[id.x*3u+1u]=vec4<f32>(length(n-normalize(mean)),fp,rough,aa);
    result[id.x*3u+2u]=vec4<f32>(ocean_optical_normal(anchor,20.0,0.0),1.0);

}
"#
        );
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("production ocean rendered tangents"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
            label: Some("ocean normal test"),
            layout: None,
            module: &shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let bytes = 2048 * 3 * 16;
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: bytes,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let ground = super::grid_tests::ground_texture(
            &device,
            &queue,
            &(0..4096).map(|i| [if i % 64 < 8 { 19.6 } else { 0.0 }, 20.0]).collect::<Vec<_>>(),
        );
        let ground_view = ground.create_view(&Default::default());
        let mut ocean = OceanGpu::new(&device);
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&ground_view),
                },
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: output.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: ocean.buffer.as_entire_binding(),
                },
            ],
        });
        for time in [3.25] {
            ocean.prepare(
                &queue,
                crate::WaterEffects {
                    experimental_ocean: true,
                    ..Default::default()
                },
                time,
            );
            let mut encoder = device.create_command_encoder(&Default::default());
            ocean.encode(&mut encoder);
            {
                let mut pass = encoder.begin_compute_pass(&Default::default());
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, &group, &[]);
                pass.dispatch_workgroups(2048, 1, 1);
            }
            encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, bytes);
            queue.submit([encoder.finish()]);
            readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("ocean normal map"));
            device.poll(wgpu::PollType::wait_indefinitely()).expect("ocean normal poll");
            let mapped = readback.get_mapped_range(..).expect("ocean normal mapped");
            let values = crate::readback::f32x4s(&mapped);
            for path in 0..4 {
                let mut mse = [0.0_f64; 3];
                let mut temporal = [0.0_f64; 3];
                let mut normal = 0.0_f64;
                let mut max_fp = 0.0_f32;
                for i in 0..512 {
                    let k = path * 512 + i;
                    let a = values[k * 3];
                    assert!(a.iter().all(|x| x.is_finite()));
                    for j in 0..3 {
                        let estimate = if j == 2 { a[3] } else { a[j] };
                        mse[j] += f64::from(estimate - a[2]).powi(2);
                    }
                    normal += f64::from(values[k * 3 + 1][0]).powi(2);
                    max_fp = max_fp.max(values[k * 3 + 1][1]);
                    if i >= 16 {
                        let prev = values[(k - 16) * 3];
                        for j in 0..3 {
                            let delta = if j == 2 {
                                a[2] - prev[2]
                            } else {
                                (a[j] - prev[j]) - (a[2] - prev[2])
                            };
                            temporal[j] += f64::from(delta).powi(2);
                        }
                        assert_eq!(values[k * 3 + 2], values[(k - 16) * 3 + 2], "fixed world normal drift");
                    }
                }
                eprintln!(
                    "motion path={path} max_fp={max_fp:.6} shading_rmse baseline/candidate/ref8={:?} temporal_residual baseline/candidate/true_motion={:?} normal_rmse={:.6}",
                    mse.map(|x| (x / 512.0).sqrt()),
                    temporal.map(|x| (x / 496.0).sqrt()),
                    (normal / 512.0).sqrt()
                );
            }
            drop(mapped);
            readback.unmap();
        }
    }
}

#[cfg(test)]
#[path = "ocean_grid_tests.rs"]
mod grid_tests;

#[cfg(test)]
#[path = "ocean_raster_tests.rs"]
mod raster_tests;

#[cfg(test)]
#[path = "ocean_zoom_tests.rs"]
pub(crate) mod zoom_tests;

#[cfg(test)]
#[path = "ocean_coverage_tests.rs"]
mod coverage_tests;

#[cfg(test)]
#[path = "ocean_matched_interface_tests.rs"]
mod matched_interface_tests;

#[cfg(test)]
#[path = "ocean_windlight_tests.rs"]
mod windlight_tests;

#[cfg(test)]
#[path = "ocean_fine_spectrum_tests.rs"]
mod fine_spectrum_tests;

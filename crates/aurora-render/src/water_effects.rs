//! Local visual water only. The simulator remains authoritative for motion.
//! A world-anchored height/velocity/foam field runs on the GPU; no readback.

use crate::pipeline_cache::CachedPipelines;
use bytemuck::{Pod, Zeroable};
use glam::Vec2;

pub const MAX_WATER_EVENTS: usize = 256;
/// Reserve the regional wake field at the selected water quality.
pub const VESSEL_INTERACTIONS: u32 = 1 << 15;
/// Set only while the draw packet contains live vessel segments.
const VESSEL_FIELD_ACTIVE: u32 = 1 << 16;
/// Allow the vessel strip to deposit foam and the water material to display it.
pub const VESSEL_FOAM: u32 = 1 << 17;
const VESSEL_SHEET: u32 = 1 << 18;
const VESSEL_SPRAY: u32 = 1 << 19;
// Atlas availability is per frame. An empty dock should not add texture reads
// to every ocean pixel, and airborne droplets need no displacement texture.
const FINE_CONTACT_ACTIVE: u32 = 1 << 20;
const IMPULSE_FIELD_ACTIVE: u32 = 1 << 21;
pub const WATER_GROUND_SIZE: u32 = 64;
/// Offshore shelves support the full vertical coastal component in a 0.7 m
/// water column. Taper into shallow beds; surveyed swash has a separate path.
/// Each radius-one minimum covers all four bilinear corners of a cell
/// that can interpolate this control (there is no horizontal coastal chop).
pub(super) fn coast_column(depth: f32) -> f32 {
    let t = ((depth - 0.08) / (0.70 - 0.08)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// FFT-only conservative controls. XY remain bit-for-bit original.
/// Each cubic contributor's radius-two neighborhood contains the current
/// bilinear cell. Mixed-plane support is zero; shader selection is per control.
pub(crate) fn ocean_ground_upload(ground: &[[f32; 2]]) -> Vec<[f32; 4]> {
    let n = WATER_GROUND_SIZE as i32;
    assert_eq!(ground.len(), (n * n) as usize);
    let raw: Vec<f32> = ground
        .iter()
        .map(|v| {
            let t = ((v[1] - v[0] - 0.08) / (2.4 - 0.08)).clamp(0.0, 1.0);
            if v[0].is_finite() && v[1].is_finite() {
                t * t * (3.0 - 2.0 * t)
            } else {
                0.0
            }
        })
        .collect();
    ground
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let x = i as i32 % n;
            let y = i as i32 / n;
            let mut influence = 1.0_f32;
            let mut column = f32::INFINITY;
            for dy in -2..=2 {
                for dx in -2..=2 {
                    let j = ((y + dy).clamp(0, n - 1) * n + (x + dx).clamp(0, n - 1)) as usize;
                    influence = influence.min(if ground[j][1] == v[1] { raw[j] } else { 0.0 });
                    if dx.abs() <= 1 && dy.abs() <= 1 {
                        let [bed, plane] = ground[j];
                        column = column.min(if bed.is_finite() && plane.is_finite() && plane == v[1] {
                            plane - bed
                        } else {
                            0.0
                        });
                    }
                }
            }
            // Extra height is certified independently on the fixed2m lattice.
            // Keep the original rawXY and conservative shoreZ exactly unchanged.
            [v[0], v[1], influence, coast_column(column)]
        })
        .collect()
}

const MAX_WATER_IMPULSES: usize = 192;
// Three connected quads per sheet instance; ordinary droplets use the first
// quad and collapse the others. Counts remain within the shared particle cap.
pub(crate) const WATER_PARTICLE_VERTICES: u32 = 18;

/// Transient offline-demo isolation, never a saved renderer setting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FlickerDiagnostic {
    #[default]
    Baseline,
    NoGlint,
    NoSsr,
}
impl FlickerDiagnostic {
    /// WaterFx counts.z bits12/13; ordinary effects occupy bits0..11.
    pub fn flags(self, fft: bool) -> u32 {
        if !fft {
            return 0;
        }
        match self {
            Self::Baseline => 0,
            Self::NoGlint => 4096,
            Self::NoSsr => 8192,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WaterEffects {
    pub enabled: bool,
    pub flicker_diagnostic: FlickerDiagnostic,
    pub quality: u8,
    /// Share the viewer particle budget with scripted particles.
    pub particle_budget: u32,
    pub waves: bool,
    pub experimental_ocean: bool,
    /// Shade distant FFT swells using their filtered normals and elevation.
    pub distant_swell_shading: bool,
    /// Guide nearshore wave fronts using local terrain in FFT Ocean mode.
    pub shoreward_waves: bool,
    pub ocean_swell_length: f32,
    pub ocean_choppiness: f32,
    /// Local strengths, sanitized to 0..=2 when resolving a default frame.
    pub macro_amplitude: f32,
    pub micro_amplitude: f32,
    /// Optional immutable viewer snapshot, shared by CPU and GPU consumers.
    pub wave_frame: Option<crate::water_controls::WaveFrame>,
    pub absorption: bool,
    pub fresnel: bool,
    pub wet_ground: bool,
    pub shore_foam: bool,
    pub contact_foam: bool,
    pub crest_foam: bool,
    /// Deposit foam along the trail of a moving FFT hull.
    pub vessel_foam: bool,
    /// Near-hull contact detail: surface, surface + sheet, or sheet + droplets.
    pub vessel_breaker_detail: u8,
    pub interactions: bool,
    pub caustics: bool,
    pub splashes: bool,
    pub bubbles: bool,
}

impl Default for WaterEffects {
    fn default() -> Self {
        Self {
            enabled: true,
            flicker_diagnostic: FlickerDiagnostic::Baseline,
            quality: 1,
            particle_budget: 4096,
            waves: true,
            experimental_ocean: false,
            distant_swell_shading: false,
            shoreward_waves: false,
            ocean_swell_length: 1.0,
            ocean_choppiness: 1.0,
            macro_amplitude: 1.0,
            micro_amplitude: 1.0,
            wave_frame: None,
            absorption: true,
            fresnel: true,
            wet_ground: true,
            shore_foam: true,
            contact_foam: true,
            crest_foam: true,
            vessel_foam: true,
            vessel_breaker_detail: 2,
            interactions: true,
            caustics: true,
            splashes: true,
            bubbles: true,
        }
    }
}

impl WaterEffects {
    pub(crate) fn rough_reflections(self) -> bool {
        self.enabled && self.experimental_ocean && self.waves
    }

    pub(crate) fn ocean_length(self) -> f32 {
        if self.ocean_swell_length.is_finite() {
            self.ocean_swell_length.clamp(0.5, 2.0)
        } else {
            1.0
        }
    }
    pub(crate) fn ocean_chop(self) -> f32 {
        if self.ocean_choppiness.is_finite() {
            self.ocean_choppiness.clamp(0.0, 2.0)
        } else {
            1.0
        }
    }
    pub fn resolved_wave_frame(self, time: f32) -> crate::water_controls::WaveFrame {
        self.wave_frame
            .unwrap_or_else(|| crate::water_controls::WaveFrame::at(time).with_amplitudes(self.macro_amplitude, self.micro_amplitude))
    }
    pub fn flags(self) -> u32 {
        if !self.enabled {
            return 0;
        }
        [
            self.waves,
            self.shore_foam,
            self.contact_foam,
            self.crest_foam,
            self.interactions,
            self.caustics && !self.experimental_ocean,
            self.splashes,
            self.bubbles,
            self.absorption,
            self.fresnel,
            self.wet_ground,
            self.experimental_ocean,
        ]
        .iter()
        .enumerate()
        .fold(0, |bits, (i, on)| bits | (u32::from(*on) << i))
            | self.flicker_diagnostic.flags(self.experimental_ocean)
            | (u32::from(self.experimental_ocean && self.interactions) * VESSEL_INTERACTIONS)
            | (u32::from(self.experimental_ocean && self.interactions && self.vessel_foam) * VESSEL_FOAM)
            | (u32::from(self.shoreward_waves && self.experimental_ocean && self.waves) << 14)
    }
    fn vessel_breaker_flags(self) -> u32 {
        if self.flags() & VESSEL_FOAM == 0 {
            return 0;
        }
        match self.vessel_breaker_detail {
            0 => 0,
            1 => VESSEL_SHEET,
            _ => VESSEL_SHEET | VESSEL_SPRAY,
        }
    }

    /// Conservative camera and exterior-capture height envelope. Hulls and
    /// avatar wakes use separate render paths with different amplitude caps.
    pub(crate) fn wake_height_limit(self) -> f32 {
        if !self.enabled || !self.interactions {
            0.0
        } else if self.experimental_ocean {
            0.45 + 0.16
        } else {
            0.16
        }
    }
    pub fn resolution(self) -> u32 {
        if self.flags() & (0x16 | VESSEL_INTERACTIONS) == 0 {
            return 1;
        }
        [128, 256, 384, 512][self.quality.min(3) as usize]
    }
    pub fn particle_count(self) -> u32 {
        [4, 6, 8, 12][self.quality.min(3) as usize]
    }
    pub fn range(self) -> f32 {
        [64.0, 80.0, 96.0, 128.0][self.quality.min(3) as usize]
    }
}

/// Height of the displayed macro surface for visual contacts and the camera.
/// Invert the Gerstner horizontal offset so the query uses rendered world XY.
/// Fine interaction ripples do not feed back into their own emitters.
pub fn surface_level(xy: Vec2, time: f32, settings: WaterEffects, level: f32, ground: f32) -> f32 {
    if !settings.enabled || !settings.waves {
        return level;
    }
    let t = ((level - ground - 0.08) / 2.32).clamp(0.0, 1.0);
    let shore = t * t * (3.0 - 2.0 * t);
    if settings.experimental_ocean {
        // This scalar-depth query has no radius-four atlas support. Preserve
        // baseline CPU height rather than applying unverified deep-water gain.
        // It is approximate and does not track the camera-local GPU boost.
        let mut source = xy;
        for _ in 0..4 {
            source = xy - crate::ocean::displacement(source, settings, time).truncate() * shore;
        }
        return level + crate::ocean::displacement(source, settings, time).z * shore;
    }
    let family = settings.resolved_wave_frame(time).macro_wave;
    let sample_rotation = |p: Vec2, rotation: Vec2| {
        let mut offset = glam::Vec3::ZERO;
        for (i, (direction, k, amplitude)) in [
            (Vec2::new(0.88, 0.475), 0.19f32, 0.24),
            (Vec2::new(0.62, 0.785), 0.32, 0.115),
            (Vec2::new(-0.22, 0.975), 0.48, 0.055),
            (Vec2::new(0.97, -0.243), 0.71, 0.025),
        ]
        .into_iter()
        .take((settings.quality.min(3) + 2).min(4) as usize)
        .enumerate()
        {
            let direction = Vec2::new(
                rotation.x * direction.x - rotation.y * direction.y,
                rotation.y * direction.x + rotation.x * direction.y,
            );
            let amplitude = amplitude * family.state[1];
            let phase = p.dot(direction) * k - crate::water_controls::angular_phase((9.81 * k).sqrt(), family.state[0]) + i as f32 * 1.73;
            offset += (direction * phase.cos() * amplitude * 0.85).extend(phase.sin() * amplitude);
        }
        offset * shore
    };
    let sample = |p: Vec2| {
        let [c, s, nc, ns] = family.rotations;
        let blend = family.state[2].clamp(0.0, 1.0);
        if blend == 1.0 {
            return sample_rotation(p, Vec2::new(nc, ns));
        }
        let old = sample_rotation(p, Vec2::new(c, s));
        if blend == 0.0 || (c == nc && s == ns) {
            return old;
        }
        old.lerp(sample_rotation(p, Vec2::new(nc, ns)), blend)
    };
    let mut source = xy;
    for _ in 0..3 {
        source = xy - sample(source).truncate();
    }
    level + sample(source).z
}

/// Splash impact (0), sparse air release (1), obstacle footprint (2), or
/// displacement without particles (3), an intersecting avatar's surface wake (4),
/// a radial dive/cannonball sheet (5), a water-entry displacement ring (6),
/// a directed limb/bow fan (7), an anatomical surface strike (8), a swept vessel hull (9),
/// a live side contact (10), or its swept air deposit (11).
/// Footprints are bounded approximations, not a replacement for mesh physics.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, Pod, Zeroable)]
pub struct WaterEvent {
    /// World XY and birth time (w). For an uploaded live hull contact (kind 10),
    /// z packs the aft and forward sheet offsets in 4 mm units. Zero selects
    /// the box fallback. A landing (kind 11) retains its frozen launch height.
    pub position: [f32; 4],
    /// xyz velocity (obstacles: horizontal unit axis; z=-1 cosmetic-only, z=0 solid), w impulse strength.
    /// Hulls store horizontal course velocity, projected half-length and wave amplitude in metres.
    /// Side contacts and deposits store horizontal velocity, side sign and breaking strength.
    pub motion: [f32; 4],
    /// x radius / obstacle half length, y kind, z water height.
    /// w: obstacle half width, swept segment length (4), sheet span (5), or footfall flag (7/8).
    /// For 9/10/11, x is half-beam. w is swept length for 9/11 or projected half-length for 10.
    pub params: [f32; 4],
}

/// Rain prototype: the terrain's height in a square around the camera
/// (`RAIN_GROUND_SIZE` cells a side, row by row from `origin`), for the
/// puddles that gather in its dips. Empty: none.
#[derive(Debug, Clone, Default)]
pub struct RainGround {
    pub origin: [f32; 2],
    pub extent: f32,
    pub heights: std::sync::Arc<[f32]>,
}

pub const RAIN_GROUND_SIZE: u32 = 128;
/// Rain prototype: cells a side of the wetness memory (`fs_rain_wet_update`).
pub const RAIN_WET_SIZE: u32 = 512;

/// The wetness memory's two textures (`wet_textures`): the one drawn each
/// frame and its view, the copy the next frame and the wet ground read and
/// its view.
pub(crate) type WetTextures = (wgpu::Texture, wgpu::TextureView, wgpu::Texture, wgpu::TextureView);

/// The wetness memory's two textures `size` texels a side.
pub(crate) fn wet_textures(device: &wgpu::Device, size: u32) -> WetTextures {
    let wet = |label, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            // x the height reached, y how wet, z how deep the snow lies
            format: wgpu::TextureFormat::Rgba32Float,
            usage,
            view_formats: &[],
        })
    };
    let target = wet(
        "rain wetness (drawn)",
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let target_view = target.create_view(&Default::default());
    let read = wet("rain wetness", wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST);
    let read_view = read.create_view(&Default::default());
    (target, target_view, read, read_view)
}
/// Snow footprints: texels a side of the trail map (`fs_snow_trail_update`)
/// and the metres it covers around the camera (3 cm a texel).
pub const SNOW_TRAIL_SIZE: u32 = 1024;
pub const SNOW_TRAIL_EXTENT: f32 = 32.0;

#[derive(Debug, Clone, Default)]
pub struct WaterGround {
    /// Independent world-anchored shoreline chart shared by rendering and contacts.
    pub shoreward_controls: Option<crate::shoreward::ChartFrame>,
    /// Diagnostic provenance only; never enables rendering or relaxes admission.
    pub ocean_far_requested: bool,
    pub ocean_compare: crate::OceanCompare,
    /// Whole-layout mapped-triangle certificate, cleared on publication loss.
    pub ocean_gain_layout: bool,
    pub ocean_support: Option<std::sync::Arc<crate::ocean_support::Support>>,
    /// Inactive unless a complete conforming far mesh plan is published.
    pub ocean_far_support: Option<std::sync::Arc<crate::ocean_support_far::FarSupport>>,
    pub region: u64,
    pub origin: [f32; 2],
    pub extent: f32,
    /// ground height, water height; unknown cells are deep void water.
    pub heights: std::sync::Arc<[[f32; 2]]>,
}

impl WaterGround {
    /// Reconstruct the accessible texels of the numeric shore/bed atlas from this
    /// published frame. The same packing functions feed the live GPU uploads.
    /// Inactive lookup tables have no reachable corner data.
    pub fn capture_shore_atlas(&self, settings: WaterEffects) -> Vec<[f32; 4]> {
        use crate::shoreward::SIDE;
        let frame = self.shoreward_controls.as_ref().filter(|f| settings.flags() & 16384 != 0 && f.chart.active);
        let corners = frame.map_or(&[][..], |f| f.chart.corner.atlas_rows());
        let tail = (65 + SIDE) * SIDE;
        let mut atlas = vec![[0.; 4]; tail + corners.len().max(SIDE * SIDE)];
        if self.heights.len() == (WATER_GROUND_SIZE * WATER_GROUND_SIZE) as usize {
            let packed = ocean_ground_upload(&self.heights);
            for (row, cells) in packed.chunks_exact(WATER_GROUND_SIZE as usize).enumerate() {
                atlas[row * SIDE..row * SIDE + cells.len()].copy_from_slice(cells);
            }
        }
        if let Some(frame) = frame {
            let chart = &frame.chart;
            atlas[64 * SIDE] = [chart.origin.x, chart.origin.y, chart.extent, frame.arrival];
            let zones = frame.zones.header();
            atlas[64 * SIDE + 3..64 * SIDE + 3 + zones.len()].copy_from_slice(&zones);
            atlas[65 * SIDE..tail].copy_from_slice(&chart.cells);
            atlas[tail..tail + corners.len()].copy_from_slice(corners);
        }
        atlas
    }

    /// Native datum and displaced macro surface at the eye. Visual contacts
    /// use the same swell and shore damping; the simulator keeps its datum.
    pub(crate) fn camera_levels(&self, xy: Vec2, time: f32, settings: WaterEffects, fallback: f32) -> (f32, f32) {
        if self.heights.len() != 4096 || !self.extent.is_finite() || self.extent <= 0.0 {
            return (fallback, fallback);
        }
        let [ground, level] = self.sample(xy).unwrap_or([fallback - 20.0, fallback]);
        (level, self.visual_surface_level(xy, time, settings, level, ground))
    }

    /// Visual waterline for an observer at the queried position.
    pub fn visual_surface_level(&self, xy: Vec2, time: f32, settings: WaterEffects, level: f32, ground: f32) -> f32 {
        self.visual_surface_level_from_eye(xy, xy, time, settings, level, ground)
    }

    /// Visual waterline at a contact point while the observer is elsewhere.
    pub fn visual_surface_level_from_eye(&self, xy: Vec2, eye: Vec2, time: f32, settings: WaterEffects, level: f32, ground: f32) -> f32 {
        if settings.flags() & 16384 != 0
            && let Some(height) = crate::shoreward::visual_level(self, eye, xy, level, time, settings)
        {
            return height;
        }
        surface_level(xy, time, settings, level, ground)
    }

    /// Same bilinear bathymetry reconstruction as water_fx_bed. Contacts must
    /// meet the displayed, shore-damped surface rather than a finer CPU bed.
    pub fn sample(&self, xy: Vec2) -> Option<[f32; 2]> {
        if self.heights.len() != 4096 || !self.extent.is_finite() || self.extent <= 0.0 || !xy.is_finite() {
            return None;
        }
        let uv = (xy - Vec2::from_array(self.origin)) / self.extent;
        if uv.cmplt(Vec2::ZERO).any() || uv.cmpgt(Vec2::ONE).any() {
            return None;
        }
        let cell = (uv * 64.0 - Vec2::splat(0.5)).clamp(Vec2::ZERO, Vec2::splat(63.0));
        let i = cell.floor().as_uvec2();
        let j = (i + glam::UVec2::ONE).min(glam::UVec2::splat(63));
        let f = cell.fract();
        let a = Vec2::from_array(self.heights[(i.y * 64 + i.x) as usize]);
        let b = Vec2::from_array(self.heights[(i.y * 64 + j.x) as usize]);
        let c = Vec2::from_array(self.heights[(j.y * 64 + i.x) as usize]);
        let d = Vec2::from_array(self.heights[(j.y * 64 + j.x) as usize]);
        Some(a.lerp(b, f.x).lerp(c.lerp(d, f.x), f.y).to_array())
    }
}

/// Particle emitters occupy the prefix read by the instanced particle shader.
/// Ripples remain available to compute without generating invisible billboards;
/// newest emitters take priority when the shared particle budget is exhausted.
fn pack_events(events: &[WaterEvent], settings: WaterEffects, packed: &mut [WaterEvent]) -> (usize, usize) {
    let flags = settings.flags();
    let particle =
        |e: &&WaterEvent| (matches!(e.params[1], 0.0 | 5.0 | 7.0) && flags & 64 != 0) || (e.params[1] == 1.0 && flags & 128 != 0);
    let recent = &events[events.len().saturating_sub(packed.len())..];
    let mut n = 0;
    for e in recent.iter().rev().filter(particle) {
        packed[n] = *e;
        n += 1;
    }
    let emitters = n;
    for e in recent
        .iter()
        .rev()
        .filter(|e| !particle(e) && !matches!(e.params[1], 4.0 | 8.0 | 9.0 | 10.0 | 11.0 | 12.0))
    {
        packed[n] = *e;
        n += 1;
    }
    for e in recent.iter().rev().filter(|e| matches!(e.params[1], 4.0 | 8.0 | 12.0)) {
        packed[n] = *e;
        n += 1;
    }
    // Vessel segments form the final instance range drawn into the regional strip.
    if flags & VESSEL_INTERACTIONS != 0 {
        for e in recent.iter().rev().filter(|e| e.params[1] == 9.0) {
            packed[n] = *e;
            n += 1;
        }
    }
    // Keep deposits in the regional draw, with the two live sides last so the
    // optical draw can select only them by first_instance, sharing one upload.
    if flags & VESSEL_FOAM != 0 {
        for kind in [11.0, 10.0] {
            for e in recent.iter().rev().filter(|e| e.params[1] == kind) {
                packed[n] = *e;
                n += 1;
            }
        }
    }
    (n, emitters)
}

/// Select an instanced suffix in the same buffer already used by the regional
/// water draw. A live contact owns the final slots, so a low geometry budget
/// drops old spray flights before it drops attached sheets.
fn contact_draw_groups(events: &mut [WaterEvent], time: f32, flags: u32) -> u32 {
    if flags & VESSEL_SHEET == 0 {
        return 0;
    }
    let live = events.iter().rev().take_while(|e| e.params[1] == 10.).count();
    let landing_end = events.len() - live;
    if flags & VESSEL_SPRAY == 0 {
        return live as u32;
    }
    let n = events[..landing_end].iter().rev().take_while(|e| e.params[1] == 11.).count();
    let landings = &mut events[landing_end - n..landing_end];
    // Unfinished intervals are younger than half the 0.115 s commit spacing.
    // Only frozen intervals may launch detached spray, even on the stop frame.
    let flight = |e: &WaterEvent| (0.064..0.57).contains(&(time - e.position[3])) && e.motion[3] > 0.33;
    landings.sort_unstable_by_key(|e| (flight(e), e.position[3].to_bits()));
    (live + landings.iter().rev().take_while(|e| flight(e)).count()) as u32
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniform {
    area: [f32; 4],           // origin xy, extent, inverse texel size
    previous: [f32; 4],       // old origin xy, reset, dt
    clock: [f32; 4],          // now, previous time, fine-wake origin xy
    counts: [u32; 4],         // events, contacts, flags, quality
    caustic_area: [f32; 4],   // world origin xy, extent, constant filter footprint
    caustic_center: [f32; 4], // continuous eye xy; coverage does not jump with the grid
    wave_frame: crate::water_controls::WaveFrame,
    ocean_compare: [f32; 4],
    camera_wake: [f32; 4], // x is filled once on the GPU after vessel segments rasterize
}

// 1.25 m is ten map texels and 3/5/7/8 source cells at the four qualities.
// Both lattices retain identical world samples while the patch scrolls.
fn caustic_area(eye: Vec2, quality: u8) -> [f32; 4] {
    let n = [96, 160, 224, 256][quality.min(3) as usize] as f32;
    let extent = 32.0;
    let source_cell = (extent + 8.0) / n;
    let scroll_step = 1.25;
    let origin = ((eye - Vec2::splat(extent * 0.5)) / scroll_step).floor() * scroll_step;
    [origin.x, origin.y, extent, source_cell.max(extent / 256.0)]
}

/// At most four 1/30 s steps; longer stalls discard history and old impulses.
fn simulation_steps(previous: f32, now: f32) -> (u32, f32, bool) {
    let elapsed = now - previous;
    if !elapsed.is_finite() || !(0.0..=4.0 / 30.0).contains(&elapsed) {
        return (1, 0.0, true);
    }
    // Timestamp subtraction can put an exact 1/30 interval a few ULPs
    // above the boundary. Do not split it in two; the shader still enforces
    // its CFL cap using the actual dt (tolerance is below 0.34 microseconds).
    let count = (elapsed * 30.0 - 0.00001).ceil().clamp(1.0, 4.0) as u32;
    (count, elapsed / count as f32, false)
}

pub(crate) struct WaterGpu {
    pub ocean: crate::ocean::OceanGpu,
    pub ocean_foam: crate::ocean_foam::OceanFoam,
    pub view: wgpu::TextureView,
    pub caustics_view: wgpu::TextureView,
    wake: crate::water_wake::WakeGpu,
    obstacles: crate::water_obstacles::ObstaclesGpu,
    obstacle_view: wgpu::TextureView,
    contact_count: u32,
    event_count: u32,
    vessel_count: u32,
    caustics_pipeline: wgpu::RenderPipeline,
    caustics_group: wgpu::BindGroup,
    textures: [wgpu::Texture; 2],
    pub uniform: wgpu::Buffer,
    pub events: wgpu::Buffer,
    support_texture: wgpu::Texture,
    pub support_view: wgpu::TextureView,
    support_snapshot: Option<std::sync::Arc<crate::ocean_support::Support>>,
    far_support_snapshot: Option<std::sync::Arc<crate::ocean_support_far::FarSupport>>,
    far_diagnostic: crate::ocean_support_far::Diagnostic,
    compare_logged: Option<(crate::OceanCompare, bool, bool, u32, u32)>,
    compare_log_count: u8,
    far_positive: usize,
    far_groups: Vec<(f32, usize)>,
    far_overflow: usize,
    trace_enabled: bool,
    trace_upload_epoch: u64,
    trace_far_epoch: u64,
    trace_ground_epoch: u64,
    trace_fft_resource_epoch: u64,
    trace_uploaded: Option<crate::water_state_trace::Upload>,
    ground: wgpu::Texture,
    pub ground_view: wgpu::TextureView,
    rain_ground: wgpu::Texture,
    pub rain_ground_view: wgpu::TextureView,
    rain_ground_snapshot: Option<std::sync::Arc<[f32]>>,
    /// Where the uploaded rain ground is: origin x, y, extent (0: none).
    pub rain_area: [f32; 3],
    /// Rain prototype: the wetness memory, drawn into `rain_wet_target`
    /// each frame and copied into `rain_wet` (frame group binding 27),
    /// which the next update and the wet ground read.
    pub rain_wet_target: wgpu::Texture,
    pub rain_wet_target_view: wgpu::TextureView,
    pub rain_wet: wgpu::Texture,
    pub rain_wet_view: wgpu::TextureView,
    /// Its texels a side (`resize_wet`): 4 a metre, over the renderer's
    /// memory square.
    pub rain_wet_size: u32,
    /// Snow footprints: how deep the snow is pressed down (R), drawn into
    /// `snow_trail_target` and copied into `snow_trail` (frame binding 28).
    pub snow_trail_target: wgpu::Texture,
    pub snow_trail_target_view: wgpu::TextureView,
    pub snow_trail: wgpu::Texture,
    pub snow_trail_view: wgpu::TextureView,
    ground_snapshot: Option<std::sync::Arc<[[f32; 2]]>>,
    shore_snapshot: Option<std::sync::Arc<crate::shoreward::Chart>>,
    shore_arrival: f32,
    shore_zones: crate::shore_zones::Zones,
    groups: Vec<wgpu::BindGroup>,
    step_uniforms: Vec<wgpu::Buffer>,
    steps: u32,
    pipeline: wgpu::ComputePipeline,
    size: u32,
    origin: Vec2,
    last_time: Option<f32>,
    region: u64,
    flags: u32,
    quality: u8,
    pub particles: u32,
    pub ordinary_particles: u32,
    pub first_vessel_particle: u32,
    last_impulse: Option<f32>,
}

impl WaterGpu {
    /// Rain prototype: the terrain heights around the camera, when they
    /// changed.
    pub fn upload_rain_ground(&mut self, queue: &wgpu::Queue, ground: &RainGround) {
        let n = (RAIN_GROUND_SIZE * RAIN_GROUND_SIZE) as usize;
        if ground.heights.len() != n || ground.extent.is_nan() || ground.extent <= 0.0 {
            self.rain_area = [0.0; 3];
            return;
        }
        self.rain_area = [ground.origin[0], ground.origin[1], ground.extent];
        if self
            .rain_ground_snapshot
            .as_ref()
            .is_some_and(|old| std::sync::Arc::ptr_eq(old, &ground.heights))
        {
            return;
        }
        self.rain_ground_snapshot = Some(ground.heights.clone());
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.rain_ground,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(ground.heights.as_ref()),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(RAIN_GROUND_SIZE * 4),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: RAIN_GROUND_SIZE,
                height: RAIN_GROUND_SIZE,
                depth_or_array_layers: 1,
            },
        );
    }

    /// The wetness memory at `size` texels a side (`wet_textures`, made by
    /// the renderer under its video memory check), its old one dropped (the
    /// renderer starts its texels again and binds the new views).
    pub(crate) fn install_wet(&mut self, made: WetTextures, size: u32) {
        let (target, target_view, read, read_view) = made;
        self.rain_wet_target = target;
        self.rain_wet_target_view = target_view;
        self.rain_wet = read;
        self.rain_wet_view = read_view;
        self.rain_wet_size = size;
    }

    pub fn new(device: &wgpu::Device, size: u32) -> Self {
        // One extra row carries origin/valid metadata in the same resource.
        let support_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("fixed-world ocean support"),
            size: wgpu::Extent3d {
                width: 384,
                height: 578,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rg32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let textures = std::array::from_fn(|index| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("water ripple/foam field"),
                size: wgpu::Extent3d {
                    width: size,
                    height: if index == 0 { size * 3 } else { size },
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::STORAGE_BINDING
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::COPY_DST
                    | wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
        });
        let view = textures[0].create_view(&Default::default());
        let output = textures[1].create_view(&Default::default());
        let ground = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("water bathymetry"),
            size: wgpu::Extent3d {
                width: crate::shoreward::SIDE as u32,
                height: crate::shoreward::CORNER_ATLAS_HEIGHT,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let uniform = crate::gpu_alloc::buffer_init(
            device,
            "water effects",
            bytemuck::bytes_of(&Uniform::zeroed()),
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
        );
        let events = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("water interaction events"),
            size: (MAX_WATER_EVENTS * std::mem::size_of::<WaterEvent>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("water simulation"),
            source: wgpu::ShaderSource::Wgsl(crate::water_sim_source().into()),
        });
        // The mirrored-beach demo can replay the old drift with the same camera, sky and waves.
        let legacy_transport =
            std::env::var_os("AURORA_DEMO").is_some() && std::env::var("AURORA_DEMO_SHORE_TRANSPORT").as_deref() == Ok("v35");
        let pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
            label: Some("water simulation"),
            layout: None,
            module: &module,
            entry_point: Some("simulate"),
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: if legacy_transport {
                    &[("CHARTED_FOAM_TRANSPORT", 0.0)]
                } else {
                    &[]
                },
                ..Default::default()
            },
            cache: None,
        });
        let ground_view = ground.create_view(&Default::default());
        let rain_ground = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("rain ground heights"),
            size: wgpu::Extent3d {
                width: RAIN_GROUND_SIZE,
                height: RAIN_GROUND_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let rain_ground_view = rain_ground.create_view(&Default::default());
        let (rain_wet_target, rain_wet_target_view, rain_wet, rain_wet_view) = wet_textures(device, RAIN_WET_SIZE);
        let trail = |label, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: SNOW_TRAIL_SIZE,
                    height: SNOW_TRAIL_SIZE,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R16Float,
                usage,
                view_formats: &[],
            })
        };
        let snow_trail_target = trail(
            "snow footprints (drawn)",
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let snow_trail_target_view = snow_trail_target.create_view(&Default::default());
        let snow_trail = trail(
            "snow footprints",
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        let snow_trail_view = snow_trail.create_view(&Default::default());
        let obstacle_view = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("water solid occupancy"),
                size: wgpu::Extent3d {
                    width: size,
                    height: size,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
            .create_view(&Default::default());
        let obstacles = crate::water_obstacles::ObstaclesGpu::new(device, &uniform, &events, &ground_view);
        let step_uniforms: Vec<_> = (0..4)
            .map(|_| {
                crate::gpu_alloc::buffer_init(
                    device,
                    "water substep controls",
                    bytemuck::bytes_of(&Uniform::zeroed()),
                    wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                )
            })
            .collect();
        let ocean = crate::ocean::OceanGpu::new(device);
        let groups = step_uniforms
            .iter()
            .map(|controls| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("water simulation"),
                    layout: &pipeline.get_bind_group_layout(0),
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: controls.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: events.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(&view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: wgpu::BindingResource::TextureView(&output),
                        },
                        wgpu::BindGroupEntry {
                            binding: 4,
                            resource: wgpu::BindingResource::TextureView(&ground_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 5,
                            resource: wgpu::BindingResource::TextureView(&obstacle_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 6,
                            resource: ocean.buffer.as_entire_binding(),
                        },
                    ],
                })
            })
            .collect();
        let caustics = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("refracted water light"),
            size: wgpu::Extent3d {
                width: 256,
                height: 256,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let caustics_view = caustics.create_view(&Default::default());
        let caustics_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("refracted water caustics"),
            source: wgpu::ShaderSource::Wgsl(crate::water_shader_source(
                &["water_spectrum.wgsl", "water_caustics.wgsl"],
                concat!(
                    include_str!("shaders/water_spectrum.wgsl"),
                    "\n",
                    include_str!("shaders/water_caustics.wgsl")
                ),
            )),
        });
        let additive = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let caustics_pipeline = device.create_render_pipeline_cached(&wgpu::RenderPipelineDescriptor {
            label: Some("refracted water caustics"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &caustics_shader,
                entry_point: Some("vs_caustic"),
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
                module: &caustics_shader,
                entry_point: Some("fs_caustic"),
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
        let caustics_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("caustics controls"),
            layout: &caustics_pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });
        let wake = crate::water_wake::WakeGpu::new(
            device,
            &uniform,
            &events,
            &ground_view,
            &view,
            std::mem::offset_of!(Uniform, camera_wake) as u64,
        );
        let ocean_foam = crate::ocean_foam::OceanFoam::new(device, &ocean.buffer);
        Self {
            ocean,
            ocean_foam,
            wake,
            obstacles,
            obstacle_view,
            contact_count: 0,
            event_count: 0,
            vessel_count: 0,
            view,
            caustics_view,
            caustics_pipeline,
            caustics_group,
            textures,
            uniform,
            events,
            ground,
            ground_view,
            rain_ground,
            rain_ground_view,
            rain_ground_snapshot: None,
            rain_area: [0.0; 3],
            rain_wet_target,
            rain_wet_target_view,
            rain_wet,
            rain_wet_view,
            rain_wet_size: RAIN_WET_SIZE,
            snow_trail_target,
            snow_trail_target_view,
            snow_trail,
            snow_trail_view,
            support_view: support_texture.create_view(&Default::default()),
            support_texture,
            support_snapshot: None,
            far_support_snapshot: None,
            far_diagnostic: Default::default(),
            compare_logged: None,
            compare_log_count: 0,
            far_positive: 0,
            far_groups: Vec::new(),
            far_overflow: 0,
            trace_enabled: false,
            trace_upload_epoch: 0,
            trace_far_epoch: 0,
            trace_ground_epoch: 0,
            trace_fft_resource_epoch: 0,
            trace_uploaded: None,
            ground_snapshot: None,
            shore_snapshot: Default::default(),
            shore_arrival: 0.0,
            shore_zones: Default::default(),
            groups,
            step_uniforms,
            steps: 1,
            pipeline,
            size,
            origin: Vec2::ZERO,
            last_time: None,
            region: 0,
            flags: 0,
            quality: 0,
            particles: 0,
            ordinary_particles: 0,
            first_vessel_particle: 0,
            last_impulse: None,
        }
    }

    /// Returns whether the sampled view changed (the frame groups then rebind it).
    pub fn enable_state_trace(&mut self, enabled: bool) {
        self.trace_enabled = enabled;
        self.trace_uploaded = None;
    }
    pub fn state_trace_upload(&self) -> Option<crate::water_state_trace::Upload> {
        self.trace_uploaded
    }
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        settings: WaterEffects,
        time: f32,
        eye: Vec2,
        ground: &WaterGround,
        events: &[WaterEvent],
        contacts: &[WaterEvent],
    ) -> bool {
        let valid_ground = ground.heights.len() == (WATER_GROUND_SIZE * WATER_GROUND_SIZE) as usize && ground.extent > 0.0;
        let resolution = if valid_ground { settings.resolution() } else { 1 };
        let resized = self.size != resolution;
        if resized {
            let enabled = self.trace_enabled;
            let epoch = self.trace_upload_epoch;
            let far_epoch = self.trace_far_epoch;
            let ground_epoch = self.trace_ground_epoch;
            let fft_epoch = self.trace_fft_resource_epoch;
            let diagnostic = std::mem::take(&mut self.far_diagnostic);
            let compare_log_count = self.compare_log_count;
            *self = Self::new(device, resolution);
            self.far_diagnostic = diagnostic;
            self.compare_log_count = compare_log_count;
            self.trace_enabled = enabled;
            self.trace_upload_epoch = epoch;
            self.trace_far_epoch = far_epoch;
            self.trace_ground_epoch = ground_epoch;
            self.trace_fft_resource_epoch = fft_epoch.wrapping_add(1);
        }
        let far = ground.ocean_far_support.as_ref().filter(|s| {
            let p = eye - Vec2::from_array(s.origin);
            settings.enabled
                && settings.experimental_ocean
                && eye.is_finite()
                && s.controls.len() == 192 * 192
                && Vec2::from_array(s.origin).is_finite()
                && (Vec2::from_array(s.origin) / 128.).fract() == Vec2::ZERO
                && p.cmpge(Vec2::splat(664.)).all()
                && p.cmple(Vec2::splat(872.)).all()
        });
        let far_changed = match (&self.far_support_snapshot, far) {
            (Some(a), Some(b)) => !std::sync::Arc::ptr_eq(a, b),
            (None, None) => false,
            _ => true,
        };
        let fine_changed = match (&self.support_snapshot, &ground.ocean_support) {
            (Some(a), Some(b)) => !std::sync::Arc::ptr_eq(a, b),
            (None, None) => false,
            _ => true,
        };
        if fine_changed || far_changed {
            if fine_changed {
                self.trace_upload_epoch = self.trace_upload_epoch.wrapping_add(1);
                self.support_snapshot = ground.ocean_support.clone();
            }
            self.far_support_snapshot = far.cloned();
            if far_changed {
                self.trace_far_epoch = self.trace_far_epoch.wrapping_add(1);
                self.far_positive = 0;
                self.far_groups.clear();
                self.far_overflow = 0;
            }
            if let Some(s) = far.filter(|_| far_changed && ground.ocean_far_requested) {
                let (positive, groups, overflow) = crate::ocean_support_far::diagnostic_controls(s);
                self.far_positive = positive;
                self.far_groups = groups;
                self.far_overflow = overflow;
            }
            let mut metadata = self.support_snapshot.as_ref().map_or([[0.; 2]; 2], |s| [s.origin, [1., 0.]]);
            metadata[1][1] = if self.far_support_snapshot.is_some() { 640. } else { 0. };
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.support_texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x: 0, y: 384, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                bytemuck::cast_slice(&metadata),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: None,
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: 2,
                    height: 1,
                    depth_or_array_layers: 1,
                },
            );
            if fine_changed && let Some(s) = &self.support_snapshot {
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.support_texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    bytemuck::cast_slice(&s.controls),
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(384 * 8),
                        rows_per_image: None,
                    },
                    wgpu::Extent3d {
                        width: 384,
                        height: 384,
                        depth_or_array_layers: 1,
                    },
                );
            }
        }
        if far_changed && let Some(s) = &self.far_support_snapshot {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.support_texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x: 0, y: 577, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                bytemuck::cast_slice(&[s.origin]),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: None,
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
            );
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.support_texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x: 0, y: 385, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                bytemuck::cast_slice(&s.controls),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(192 * 8),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: 192,
                    height: 192,
                    depth_or_array_layers: 1,
                },
            );
        }
        let diagnostic_state = if ground.ocean_far_support.is_none() {
            "snapshot-absent"
        } else if far.is_none() {
            "snapshot-admission-refused"
        } else if self.far_positive == 0 {
            "admitted-no-positive-controls"
        } else if !settings.waves {
            "admitted-waves-disabled"
        } else {
            "admitted-positive"
        };
        if let Some(suppressed) = self.far_diagnostic.record(ground.ocean_far_requested, diagnostic_state) {
            log::info!(
                "distant ocean controls positive={} planes={:?} overflow_positive={}",
                self.far_positive,
                self.far_groups,
                self.far_overflow
            );
            log::info!(
                "distant ocean renderer state={diagnostic_state} settings_enabled={} fft={} waves={} snapshot={} admitted={} token={} long_pack_encode_eligible={} positive={} suppressed={suppressed}",
                settings.enabled,
                settings.experimental_ocean,
                settings.waves,
                ground.ocean_far_support.is_some(),
                far.is_some(),
                if far.is_some() { 640 } else { 0 },
                far.is_some() && settings.enabled && settings.experimental_ocean && settings.waves,
                self.far_positive
            );
        }
        // A real viewer preference can select optics only. Explicit demo comparisons
        // (including the baseline) keep their own settings and geometry admission.
        let user_optics =
            settings.distant_swell_shading && !ground.ocean_far_requested && ground.ocean_compare == crate::OceanCompare::Baseline;
        let optics = if user_optics {
            crate::OceanCompare::SpectralSwell
        } else {
            ground.ocean_compare
        };
        let fft_requested =
            (ground.ocean_far_requested || user_optics) && settings.enabled && settings.experimental_ocean && settings.waves;
        // Raw broad-wave optics read the FFT's X lane and the ordinary shore atlas.
        // Only the packed long-wave displacement and its calibrated slopes need
        // the far geometry certificate. Keep the old admission in the A/B control.
        let independent_filter = matches!(
            optics,
            crate::OceanCompare::SpectralStable
                | crate::OceanCompare::SpectralCrests
                | crate::OceanCompare::SpectralSky
                | crate::OceanCompare::SpectralLight
                | crate::OceanCompare::SpectralContrast
                | crate::OceanCompare::SpectralSwell
        );
        let (compare_admitted, compare_layout) = if independent_filter {
            (
                fft_requested
                    && valid_ground
                    && eye.is_finite()
                    && ground.extent.is_finite()
                    && Vec2::from_array(ground.origin).is_finite(),
                true,
            )
        } else {
            (fft_requested && far.is_some() && self.far_positive > 0, ground.ocean_gain_layout)
        };
        let compare_wave = settings.resolved_wave_frame(time);
        let gain_inputs_valid = bytemuck::cast::<_, [f32; 16]>(compare_wave).iter().all(|v| v.is_finite())
            && compare_wave.macro_wave.state[1] > 0.
            && time.is_finite()
            && settings.ocean_swell_length.is_finite()
            && settings.ocean_choppiness.is_finite();
        let compare_uniform = optics.gain_uniform(compare_admitted, compare_layout && gain_inputs_valid, settings.ocean_length());
        let compare_key = (
            optics,
            compare_admitted,
            ground.ocean_gain_layout,
            settings.ocean_length().to_bits(),
            compare_uniform[1].to_bits(),
        );
        if optics != crate::OceanCompare::Baseline && self.compare_logged != Some(compare_key) && self.compare_log_count < 32 {
            self.compare_log_count += 1;
            self.compare_logged = Some(compare_key);
            log::info!(
                "ocean comparison requested={:?} admitted={} layout={} effective_mode={} requested_gain={} effective_gain={} length={}",
                optics,
                compare_admitted,
                ground.ocean_gain_layout,
                compare_uniform[0],
                optics.requested_gain(),
                if compare_uniform[0] == 4. { compare_uniform[1] } else { 1. },
                settings.ocean_length()
            );
        }
        let previous_spectral = self.ocean.spectral.enabled;
        self.ocean.spectral.enabled = compare_uniform[0] == 7.;
        self.ocean.enable_distant(self.far_support_snapshot.is_some());
        self.ocean.enable_state_trace(self.trace_enabled);
        self.ocean.prepare(queue, settings, time);
        self.ocean_foam.prepare(queue, settings, time, eye, ground.region);
        let origin = Vec2::from_array(ground.origin);
        let extent = ground.extent.max(1.0);
        let (steps, dt, suspended) = simulation_steps(self.last_time.unwrap_or(time), time);
        let reset = suspended
            || self.region != ground.region
            || self.last_time.is_none()
            || time < self.last_time.unwrap_or(time)
            || self.origin.distance(origin) >= extent;
        let previous_time = if reset { time } else { self.last_time.unwrap_or(time) };
        let (steps, dt) = if reset { (1, 0.0) } else { (steps, dt) };
        self.steps = steps;
        let mut packed = [WaterEvent::default(); MAX_WATER_IMPULSES];
        let (n, emitters) = pack_events(events, settings, &mut packed);
        let wakes = packed[..n].iter().filter(|e| matches!(e.params[1], 4.0 | 8.0 | 12.0)).count();
        let vessels = packed[..n]
            .iter()
            .rev()
            .take_while(|e| matches!(e.params[1], 9.0 | 10.0 | 11.0))
            .count();
        let breaker_flags = settings.vessel_breaker_flags();
        let contact_groups = contact_draw_groups(&mut packed[..n], time, breaker_flags);
        self.vessel_count = vessels as u32;
        let regular = n - wakes - vessels;
        let c = contacts.len().min(64).min(MAX_WATER_EVENTS - n);
        self.contact_count = c as u32;
        // Compute sees only impulses and obstacles. Fine historical segments
        // follow those ranges, so the coarse simulation never loops over them.
        self.event_count = (n + c) as u32;
        if regular > 0 {
            queue.write_buffer(&self.events, 0, bytemuck::cast_slice(&packed[..regular]));
        }
        if c > 0 {
            queue.write_buffer(
                &self.events,
                (regular * std::mem::size_of::<WaterEvent>()) as u64,
                bytemuck::cast_slice(&contacts[..c]),
            );
        }
        if wakes + vessels > 0 {
            queue.write_buffer(
                &self.events,
                ((regular + c) * std::mem::size_of::<WaterEvent>()) as u64,
                bytemuck::cast_slice(&packed[regular..n]),
            );
        }
        if reset || !settings.interactions || !settings.experimental_ocean {
            self.last_impulse = None;
        }
        if settings.experimental_ocean && settings.interactions {
            for event in &packed[..regular] {
                let birth = event.position[3];
                if matches!(event.params[1], 3.0 | 6.0) && birth > previous_time && birth <= time {
                    self.last_impulse = Some(time);
                    break;
                }
            }
        }
        let age = self.last_impulse.map_or(f32::INFINITY, |at| time - at);
        // The coarse ripple equation keeps propagating after an entry.
        let tail = (8.0 - age).clamp(0.0, 1.0);
        let impulse_gain = tail * tail * (3.0 - 2.0 * tail);
        let fine_active = settings.interactions && settings.experimental_ocean && wakes != 0;
        let flags = settings.flags()
            | if fine_active { FINE_CONTACT_ACTIVE } else { 0 }
            | if impulse_gain > 0.0 { IMPULSE_FIELD_ACTIVE } else { 0 }
            | if vessels > 0 { VESSEL_FIELD_ACTIVE } else { 0 }
            | if contact_groups > 0 { breaker_flags } else { 0 };
        let u = Uniform {
            caustic_area: caustic_area(eye, settings.quality),
            caustic_center: [eye.x, eye.y, settings.ocean_length(), settings.ocean_chop()],
            wave_frame: settings.resolved_wave_frame(time),
            ocean_compare: compare_uniform,
            camera_wake: [0.0, impulse_gain, 0.0, 0.0],
            area: [origin.x, origin.y, extent, self.size as f32 / extent],
            previous: [
                self.origin.x,
                self.origin.y,
                if reset {
                    1.0
                } else {
                    let foam_reset = if (self.flags ^ flags) & 6 != 0 { 2 } else { 0 };
                    let impulse_reset = if (self.flags ^ flags) & (2048 | IMPULSE_FIELD_ACTIVE) != 0 {
                        4
                    } else {
                        0
                    };
                    (foam_reset | impulse_reset) as f32
                },
                dt,
            ],
            clock: {
                let cell = 32.0 / self.size as f32;
                let fine_origin = (eye / cell).floor() * cell - Vec2::splat(16.0);
                [time, previous_time, fine_origin.x, fine_origin.y]
            },
            counts: [
                regular as u32,
                c as u32,
                if valid_ground { flags } else { 0 },
                settings.quality.min(3) as u32,
            ],
        };
        let draw_flags = u.counts[2];
        if self.last_time.is_none() || (self.flags ^ draw_flags) & 0x803 != 0 || previous_spectral != self.ocean.spectral.enabled {
            log::info!(
                "water rendering: FFT surface={}, distant swell shading={}, shoreline foam field={}",
                draw_flags & 0x801 == 0x801,
                self.ocean.spectral.enabled,
                draw_flags & 2 != 0 && self.size > 1,
            );
        }
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&u));
        for step in 0..steps {
            let mut sub = u;
            sub.clock[1] = previous_time + step as f32 * dt;
            sub.clock[0] = if step + 1 == steps {
                time
            } else {
                previous_time + (step + 1) as f32 * dt
            };
            if step > 0 {
                sub.previous[0] = origin.x;
                sub.previous[1] = origin.y;
                sub.previous[2] = 0.0;
            }
            queue.write_buffer(&self.step_uniforms[step as usize], 0, bytemuck::bytes_of(&sub));
        }
        if valid_ground
            && flags != 0
            && self
                .ground_snapshot
                .as_ref()
                .is_none_or(|old| !std::sync::Arc::ptr_eq(old, &ground.heights))
        {
            self.ground_snapshot = Some(ground.heights.clone());
            let packed = ocean_ground_upload(&ground.heights);
            self.trace_ground_epoch = self.trace_ground_epoch.wrapping_add(1);
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.ground,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                bytemuck::cast_slice(&packed),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(WATER_GROUND_SIZE * 16),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: WATER_GROUND_SIZE,
                    height: WATER_GROUND_SIZE,
                    depth_or_array_layers: 1,
                },
            );
        }
        let frame = ground
            .shoreward_controls
            .as_ref()
            .filter(|frame| flags & 16384 != 0 && frame.chart.active);
        let chart = frame.map(|f| &f.chart);
        let arrival = frame.map_or(0.0, |f| f.arrival);
        let chart_changed = match (&self.shore_snapshot, chart) {
            (Some(old), Some(new)) => !std::sync::Arc::ptr_eq(old, new),
            (None, None) => false,
            _ => true,
        };
        let empty_zones = crate::shore_zones::Zones::default();
        let zones = frame.map_or(&empty_zones, |f| &f.zones);
        if zones != &self.shore_zones {
            let header = zones.header();
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.ground,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x: 3, y: 64, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                bytemuck::cast_slice(&header),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: None,
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: header.len() as u32,
                    height: 1,
                    depth_or_array_layers: 1,
                },
            );
            self.shore_zones.clone_from(zones);
            self.trace_ground_epoch = self.trace_ground_epoch.wrapping_add(1);
        }
        if chart_changed || arrival != self.shore_arrival {
            let write = |y: u32, w: u32, h: u32, data: &[[f32; 4]]| {
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.ground,
                        mip_level: 0,
                        origin: wgpu::Origin3d { x: 0, y, z: 0 },
                        aspect: wgpu::TextureAspect::All,
                    },
                    bytemuck::cast_slice(data),
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(w * 16),
                        rows_per_image: None,
                    },
                    wgpu::Extent3d {
                        width: w,
                        height: h,
                        depth_or_array_layers: 1,
                    },
                );
            };
            let header = if let Some(c) = chart {
                let side = crate::shoreward::SIDE as u32;
                if chart_changed {
                    write(65, side, side, &c.cells);
                    let rows = c.corner.atlas_rows();
                    if !rows.is_empty() {
                        write(65 + side, side, rows.len() as u32 / side, rows);
                    } else if self.shore_snapshot.as_ref().is_none_or(|old| !old.corner.atlas_rows().is_empty()) {
                        // A new chart after an inactive frame must also clear the previous lookup.
                        let zeros = vec![[0.; 4]; side as usize * side as usize];
                        write(65 + side, side, side, &zeros);
                    }
                }
                [c.origin.x, c.origin.y, c.extent, arrival]
            } else {
                [0.0; 4]
            };
            write(64, 1, 1, &[header]);
            self.shore_snapshot = chart.cloned();
            self.shore_arrival = arrival;
            self.trace_ground_epoch = self.trace_ground_epoch.wrapping_add(1);
        }
        let instances = settings.particle_count();
        // FFT contacts always occupy the suffix. Whole contact groups preserve
        // the sheet tessellation if scripted particles leave a partial budget.
        let ordinary = if draw_flags & 0xc0 != 0 { emitters as u32 * instances } else { 0 };
        let available = settings.particle_budget;
        // With both kinds present, leave half the budget for the newest
        // ordinary emitters. Unclaimed space is available to either family.
        let reserved = ordinary.min(available / 2);
        let groups = if draw_flags & VESSEL_SHEET != 0 {
            contact_groups.min((available - reserved) / instances)
        } else {
            0
        };
        self.first_vessel_particle = (self.event_count - groups) * instances;
        let vessel_particles = groups * instances;
        self.ordinary_particles = ordinary.min(available - vessel_particles);
        self.particles = self.ordinary_particles + vessel_particles;
        self.flags = draw_flags;
        self.quality = settings.quality.min(3);
        self.region = ground.region;
        self.origin = origin;
        self.last_time = Some(time);
        if self.trace_enabled {
            let wave_bits = bytemuck::cast::<_, [u32; 16]>(u.wave_frame);
            self.trace_uploaded = Some(crate::water_state_trace::Upload {
                distant: crate::water_state_trace::Distant {
                    compare_uniform: u.ocean_compare.map(f32::to_bits),
                    spectral_enabled: self.ocean.spectral.enabled,
                    far_requested: ground.ocean_far_requested,
                    layout: ground.ocean_gain_layout,
                    far_supplied: ground.ocean_far_support.is_some(),
                    far_bound: self.far_support_snapshot.is_some(),
                    far_positive: self.far_positive as u32,
                    far_origin: self.far_support_snapshot.as_ref().map_or([0; 2], |s| s.origin.map(f32::to_bits)),
                    far_epoch: self.trace_far_epoch,
                },
                support_epoch: self.trace_upload_epoch,
                ground_epoch: self.trace_ground_epoch,
                fft_resource_epoch: self.trace_fft_resource_epoch,
                fft_input_known: self.ocean.state_trace_input().is_some(),
                fft_active: self.ocean.active,
                fft_wave_bits: self.ocean.state_trace_input().map_or([0; 16], |v| v.0),
                fft_controls: self.ocean.state_trace_input().map_or([0; 4], |v| v.1),
                support_valid: self.support_snapshot.is_some(),
                support_matches_packet: match (&self.support_snapshot, &ground.ocean_support) {
                    (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b),
                    (None, None) => true,
                    _ => false,
                },
                support_origin: self.support_snapshot.as_ref().map_or([0; 2], |v| v.origin.map(f32::to_bits)),
                wave_bits,
                wave_hash: crate::water_state_trace::hash(wave_bits),
                area: u.area.map(f32::to_bits),
                controls: u.caustic_center.map(f32::to_bits),
                counts: u.counts,
            });
        }
        resized
    }

    pub fn encode(&self, encoder: &mut wgpu::CommandEncoder) {
        self.ocean.encode(encoder);
        self.ocean_foam.encode(encoder);
        self.obstacles.encode(
            encoder,
            &self.obstacle_view,
            if self.flags & (16 | 2048) == 16 { self.contact_count } else { 0 },
        );
        if self.flags & 32 != 0 {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("refracted water light"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.caustics_view,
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
            pass.set_pipeline(&self.caustics_pipeline);
            pass.set_bind_group(0, &self.caustics_group, &[]);
            let n = [96, 160, 224, 256][self.quality as usize];
            pass.draw(0..6, 0..n * n * 3);
        }
        if self.size == 1 {
            return;
        }
        // With only boat motion enabled the FFT has already run. No shallow-water
        // solver, near-contact pass, or atlas traffic is needed on an idle ocean.
        let traditional_ripples = self.flags & (16 | 2048) == 16;
        if self.flags & (6 | IMPULSE_FIELD_ACTIVE) == 0 && !traditional_ripples {
            if self.flags & (VESSEL_FIELD_ACTIVE | FINE_CONTACT_ACTIVE) != 0 {
                self.wake.encode(
                    encoder,
                    &self.view,
                    self.size,
                    self.event_count - self.vessel_count,
                    self.event_count - self.vessel_count..self.event_count,
                );
                self.wake.query_camera(encoder);
            }
            return;
        }
        for step in 0..self.steps {
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("water ripples and foam"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &self.groups[step as usize], &[]);
                pass.dispatch_workgroups(self.size.div_ceil(8), self.size.div_ceil(8), 1);
            }
            // The first square strip holds the coarse simulation state.
            // WakeGpu clears the atlas, so run it only after all substeps.
            if step + 1 < self.steps {
                encoder.copy_texture_to_texture(
                    self.textures[1].as_image_copy(),
                    self.textures[0].as_image_copy(),
                    wgpu::Extent3d {
                        width: self.size,
                        height: self.size,
                        depth_or_array_layers: 1,
                    },
                );
            }
        }
        self.wake.encode(
            encoder,
            &self.view,
            self.size,
            if self.flags & 20 != 0 { self.event_count - self.vessel_count } else { 0 },
            self.event_count - self.vessel_count..self.event_count,
        );
        encoder.copy_texture_to_texture(
            self.textures[1].as_image_copy(),
            self.textures[0].as_image_copy(),
            wgpu::Extent3d {
                width: self.size,
                height: self.size,
                depth_or_array_layers: 1,
            },
        );
        if self.flags & (VESSEL_FIELD_ACTIVE | IMPULSE_FIELD_ACTIVE | FINE_CONTACT_ACTIVE) != 0 {
            self.wake.query_camera(encoder);
        }
    }
}

#[cfg(test)]
#[path = "water_sim_tests.rs"]
mod sim_tests;

#[cfg(test)]
#[path = "water_spectrum_tests.rs"]
mod spectral_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn water_wave_snapshot_defaults_and_uniform_layout() {
        assert_eq!(std::mem::size_of::<Uniform>(), 192);
        assert_eq!(std::mem::offset_of!(Uniform, wave_frame), 96);
        assert_eq!(std::mem::offset_of!(Uniform, ocean_compare), 160);
        let defaults = WaterEffects::default();
        assert_eq!(defaults.resolved_wave_frame(7.3), crate::water_controls::WaveFrame::at(7.3));
        let zero = WaterEffects {
            macro_amplitude: 0.0,
            micro_amplitude: 0.0,
            ..defaults
        };
        assert_eq!(surface_level(Vec2::new(17.0, -4.0), 7.3, zero, 20.0, 0.0), 20.0);
        let frame = crate::water_controls::WaveFrame::at(2.0).with_amplitudes(2.0, 0.5);
        let explicit = WaterEffects {
            wave_frame: Some(frame),
            ..zero
        };
        assert_eq!(explicit.resolved_wave_frame(99.0), frame);
        let settings_only = WaterEffects {
            macro_amplitude: 2.0,
            micro_amplitude: 0.5,
            ..defaults
        };
        assert_eq!(
            surface_level(Vec2::ONE, 99.0, explicit, 20.0, 0.0),
            surface_level(Vec2::ONE, 2.0, settings_only, 20.0, 0.0)
        );
    }

    #[test]
    fn camera_waterline_follows_crests_and_troughs_and_respects_flat_modes() {
        let ground = WaterGround {
            origin: [0.0; 2],
            extent: 256.0,
            heights: vec![[0.0, 20.0]; 4096].into(),
            ..Default::default()
        };
        let xy = Vec2::new(43.0, 118.0);
        for quality in 0..4 {
            let settings = WaterEffects {
                quality,
                ..Default::default()
            };
            let levels: Vec<_> = (0..200).map(|i| ground.camera_levels(xy, i as f32 * 0.1, settings, 99.0).1).collect();
            assert!(
                levels.iter().any(|level| *level > 20.15),
                "crests must submerge a camera above native water"
            );
            assert!(
                levels.iter().any(|level| *level < 19.85),
                "troughs must uncover a camera below native water"
            );
            for flat in [
                WaterEffects {
                    enabled: false,
                    ..settings
                },
                WaterEffects { waves: false, ..settings },
            ] {
                assert_eq!(ground.camera_levels(xy, 7.3, flat, 99.0), (20.0, 20.0));
            }
        }
        assert_eq!(WaterGround::default().camera_levels(xy, 7.3, WaterEffects::default(), 20.0), (20.0, 20.0));
        let shallow = WaterGround {
            heights: vec![[19.95, 20.0]; 4096].into(),
            ..ground
        };
        assert_eq!(shallow.camera_levels(xy, 7.3, WaterEffects::default(), 20.0), (20.0, 20.0));
    }

    #[test]
    fn contact_atlas_resolves_subtexel_rotation_scroll_and_independent_switches() {
        let _gpu = crate::test_gpu::lock();
        let instance = wgpu::Instance::default();
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
            return;
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("GPU device");
        let mut gpu = WaterGpu::new(&device, 256);
        let mut settings = WaterEffects {
            waves: false,
            shore_foam: false,
            contact_foam: false,
            crest_foam: false,
            caustics: false,
            splashes: false,
            bubbles: false,
            ..Default::default()
        };
        let ground = WaterGround {
            shoreward_controls: Default::default(),
            ocean_compare: Default::default(),
            ocean_gain_layout: false,
            ocean_far_requested: false,
            ocean_far_support: None,
            ocean_support: None,
            region: 1,
            origin: [-80.0; 2],
            extent: 160.0,
            heights: vec![[0.0, 20.0]; 4096].into(),
        };
        let events = [];
        let mut contact = WaterEvent {
            position: [0.031, 0.047, 20.0, 0.0],
            motion: [1.0, 0.0, -1.0, 1.0],
            params: [0.6, 2.0, 20.0, 0.035],
        };
        settings.interactions = false;
        settings.contact_foam = true;
        // Read the production atlas as f32 on the GPU, avoiding a second Rust
        // implementation of the wake or assumptions about half-float storage.
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("furrow atlas regression probe"),
            source: wgpu::ShaderSource::Wgsl(
                r#"
@group(0) @binding(0) var atlas:texture_2d<f32>;
@group(0) @binding(1) var<storage,read_write> result:array<vec4<f32>>;
@compute @workgroup_size(8,8)
fn probe(@builtin(global_invocation_id) id:vec3<u32>) {
    result[id.y*256u+id.x]=textureLoad(atlas,vec2<i32>(id.xy)+vec2<i32>(0,256),0);
}"#
                .into(),
            ),
        });
        let pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &shader,
            entry_point: Some("probe"),
            compilation_options: Default::default(),
            cache: None,
        });
        let bytes = 256 * 256 * 16;
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: crate::readback::readback_size(bytes),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&gpu.view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: output.as_entire_binding(),
                },
            ],
        });
        let mut baseline = 0.0_f32;
        for (case, (enabled, bed, level, angle, eye)) in [
            (true, 0.0, 20.0, 0.0_f32, 0.0),
            (true, 0.0, 20.0, 0.7, 0.0),
            (true, 0.0, 20.0, 0.7, 0.125),
            (false, 0.0, 20.0, 0.7, 0.0),
            (true, 21.0, 20.0, 0.7, 0.0),
            (true, 0.0, 22.0, 0.7, 0.0),
        ]
        .into_iter()
        .enumerate()
        {
            let ground = WaterGround {
                heights: vec![[bed, level]; 4096].into(),
                ..ground.clone()
            };
            settings.contact_foam = enabled;
            settings.shore_foam = !enabled; // Retain allocation for the off probe.
            contact.motion[0] = angle.cos();
            contact.motion[1] = angle.sin();
            gpu.prepare(&device, &queue, settings, 10.0, Vec2::splat(eye), &ground, &events, &[contact]);
            assert_eq!(gpu.particles, 0);
            let mut encoder = device.create_command_encoder(&Default::default());
            gpu.encode(&mut encoder);
            {
                let mut pass = encoder.begin_compute_pass(&Default::default());
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, &group, &[]);
                pass.dispatch_workgroups(32, 32, 1);
            }
            encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, bytes);
            queue.submit([encoder.finish()]);
            readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("atlas readback"));
            device.poll(wgpu::PollType::wait_indefinitely()).expect("GPU completion");
            let mapped = readback.get_mapped_range(..).expect("mapped atlas");
            let samples = crate::readback::f32x4s(&mapped);
            assert!(samples.iter().flatten().all(|v| v.is_finite()));
            assert!(samples.iter().all(|v| v[..3] == [0.0; 3]), "cosmetic contact cannot displace water");
            let coverage: f32 = samples.iter().map(|v| v[3]).sum();
            if case < 3 {
                assert!(coverage > 5.0, "subtexel contact survives without interactions");
                if case == 0 {
                    baseline = coverage;
                }
                assert!(
                    (coverage / baseline - 1.0).abs() < 0.2,
                    "rotation/scroll preserve coverage: {coverage}/{baseline}"
                );
            } else {
                assert_eq!(coverage, 0.0, "off, dry and other water level are rejected");
            }
            drop(mapped);
            readback.unmap();
        }
    }

    #[test]
    fn footfall_foam_fractional_texel_translation_and_final_composition() {
        let _gpu = crate::test_gpu::lock();
        for quality in 0..2 {
            footfall_translation_probe(quality);
        }
    }

    // Extract production function bodies and final composition statements:
    // this probe must fail if env reintroduces max(coarse,fine) near the camera.
    fn footfall_composition_probe_source() -> String {
        fn function(source: &str, name: &str) -> String {
            let start = source.find(&format!("fn {name}(")).expect("production function");
            let open = start + source[start..].find('{').expect("function body");
            let mut depth = 0;
            for (offset, c) in source[open..].char_indices() {
                if c == '{' {
                    depth += 1;
                }
                if c == '}' {
                    depth -= 1;
                    if depth == 0 {
                        return source[start..=open + offset].to_owned();
                    }
                }
            }
            panic!("unterminated production function");
        }
        let common = include_str!("shaders/common.wgsl");
        let env = include_str!("shaders/env.wgsl");
        let intersection = env
            .lines()
            .find(|line| line.contains("foam+=obstacle*"))
            .expect("intersection composition");
        let finish = env
            .split("        foam=water_foam_coverage(p,foam,footprint);")
            .nth(1)
            .expect("foam finish")
            .split("        let nl=")
            .next()
            .expect("foam lighting");
        let mut source = String::from(
            r#"
struct Frame { camera_pos:vec4<f32> };
const frame=Frame(vec4<f32>(0.0,0.0,0.0,10.0));
struct Controls { clock:vec4<f32> };
const water_fx=Controls(vec4<f32>(10.0,10.0,-16.0,-16.0));
const spectral_foam=0.0;
fn water_fx_on(bit:u32)->bool { return bit==4u; }
@group(0) @binding(0) var atlas:texture_2d<f32>;
@group(0) @binding(1) var<storage,read_write> result:array<vec4<f32>>;
"#,
        );
        source.push_str(&function(common, "water_hash_u32"));
        for name in ["water_contact_near", "water_fx_hash", "water_fx_noise", "water_foam_coverage"] {
            source.push_str(&function(common, name));
        }
        source.push_str("fn composed(p:vec2<f32>,wake:vec4<f32>,coarse:f32)->f32 { let field=vec4<f32>(0.0,0.0,0.0,coarse); let obstacle=1.0; let clearance=0.02; let footprint=0.02; let depth=20.0; var foam=0.0;\n");
        source.push_str(intersection);
        source.push_str("\nfoam=water_foam_coverage(p,foam,footprint);\n");
        source.push_str(finish);
        source.push_str(
            r#"
return foam;
}
@compute @workgroup_size(8,8)
fn probe(@builtin(global_invocation_id) id:vec3<u32>) {
    let size=textureDimensions(atlas).x;
    if(any(id.xy>=vec2<u32>(size))) { result[id.y*256u+id.x]=vec4<f32>(0.0); return; }
    let wake=textureLoad(atlas,vec2<i32>(id.xy)+vec2<i32>(0,i32(size)),0);
    let p=(vec2<f32>(id.xy)+0.5)*32.0/f32(size)-16.0;
    result[id.y*256u+id.x]=vec4<f32>(composed(p,wake,0.0),composed(p,wake,select(0.0,1.0,all(abs(p)<vec2<f32>(4.0)))),wake.z,wake.w);
}
"#,
        );
        source
    }

    fn footfall_translation_probe(quality: u8) {
        let instance = wgpu::Instance::default();
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
            return;
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("GPU device");
        let size = [128, 256][quality as usize];
        let mut gpu = WaterGpu::new(&device, size);
        let settings = WaterEffects {
            quality,
            waves: false,
            shore_foam: false,
            contact_foam: true,
            crest_foam: false,
            caustics: false,
            splashes: false,
            bubbles: false,
            ..Default::default()
        };
        let ground = WaterGround {
            shoreward_controls: Default::default(),
            ocean_compare: Default::default(),
            ocean_gain_layout: false,
            ocean_far_requested: false,
            ocean_far_support: None,
            ocean_support: None,
            region: 1,
            origin: [-80.0; 2],
            extent: 160.0,
            heights: vec![[0.0, 20.0]; 4096].into(),
        };
        let mut strike = WaterEvent {
            position: [0.0, 0.0, 20.0, 9.8],
            motion: [0.0, 0.0, -2.0, 0.3],
            params: [0.035, 8.0, 20.0, 1.0],
        };
        // Read the production atlas as f32 on the GPU, avoiding a second Rust
        // implementation of the wake or assumptions about half-float storage.
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("furrow atlas regression probe"),
            source: wgpu::ShaderSource::Wgsl(footfall_composition_probe_source().into()),
        });
        let pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &shader,
            entry_point: Some("probe"),
            compilation_options: Default::default(),
            cache: None,
        });
        let bytes = 256 * 256 * 16;
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: crate::readback::readback_size(bytes),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&gpu.view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: output.as_entire_binding(),
                },
            ],
        });
        let mut baseline = 0.0_f32;
        for step in 0..8 {
            let shift = step as f32 * (32.0 / size as f32) / 8.0;
            strike.position[0] = shift;
            strike.position[1] = shift * 0.73;
            gpu.prepare(&device, &queue, settings, 10.0, Vec2::ZERO, &ground, &[strike], &[]);
            assert_eq!(gpu.particles, 0);
            let mut encoder = device.create_command_encoder(&Default::default());
            gpu.encode(&mut encoder);
            {
                let mut pass = encoder.begin_compute_pass(&Default::default());
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, &group, &[]);
                pass.dispatch_workgroups(32, 32, 1);
            }
            encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, bytes);
            queue.submit([encoder.finish()]);
            readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("atlas readback"));
            device.poll(wgpu::PollType::wait_indefinitely()).expect("GPU completion");
            let mapped = readback.get_mapped_range(..).expect("mapped atlas");
            let samples = crate::readback::f32x4s(&mapped);
            assert!(samples.iter().flatten().all(|v| v.is_finite()));
            // Both values execute the production final contact composition,
            // changing only the coarse mask. Near foam must not inherit it.
            assert!(
                samples.iter().all(|v| (v[0] - v[1]).abs() < 1e-6),
                "coarse mask leaked into composed near foam"
            );
            let coverage: f32 = samples.iter().map(|v| v[3]).sum();
            assert!(coverage > 0.01, "subtexel footfall foam disappeared");
            if step == 0 {
                baseline = coverage;
            }
            assert!(
                (coverage / baseline - 1.0).abs() < 0.35,
                "quality {quality}, phase {step}: filtered foam energy {coverage}/{baseline}"
            );
            assert!(samples.iter().any(|v| v[0] > 0.0), "final composed footfall foam must survive");
            drop(mapped);
            readback.unmap();
        }
    }

    #[test]
    fn vessel_crest_groups_reverse_without_losing_analytic_slopes_gpu() {
        use wgpu::util::DeviceExt;
        let _gpu = crate::test_gpu::lock();
        let instance = wgpu::Instance::default();
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
            return;
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))
            .expect("GPU device");
        // Probe individual hull intervals. The replay checks the accumulated raster field.
        // Sample the original shoulder ray plus two off-center paths at both test speeds.
        // Compare the exact production derivatives against independent height differences.
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("vessel crest groups and slopes"),
            source: wgpu::ShaderSource::Wgsl(concat!(include_str!("shaders/water_wake.wgsl"), r#"
@group(0) @binding(7) var<storage, read_write> measured: array<vec4<f32>>;
@compute @workgroup_size(32)
fn probe(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = id.x;
    let track = index / 192u;
    let speed = select(3.12928, 9.38784, (track & 1u) != 0u);
    let stern = (track & 2u) != 0u;
    let offset = f32(track / 4u) * 0.55;
    let age = f32(index % 192u) * 0.026;
    let beam = 1.1;
    let along = 0.10;
    let across = (select(0.28, 0.74, stern) + offset) * beam
               + min(0.35 * speed, 0.65 * sqrt(9.81 * beam)) * age;
    let e = Event(vec4<f32>(0.0), vec4<f32>(speed, 0.0, 3.0, 0.22),
                  vec4<f32>(beam, 9.0, 20.0, 0.65));
    let p = vessel_packet(along, across, age, e, stern);
    let eps = 0.0025;
    let ds = (vessel_packet(along + eps, across, age, e, stern).x
            - vessel_packet(along - eps, across, age, e, stern).x) / (2.0 * eps);
    let dy = (vessel_packet(along, across + eps, age, e, stern).x
            - vessel_packet(along, across - eps, age, e, stern).x) / (2.0 * eps);
    measured[index] = vec4<f32>(p.x, abs(p.y - ds), abs(p.z - dy), p.w);
}
"#
                )
                .into(),
            ),
        });
        let pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &shader,
            entry_point: Some("probe"),
            compilation_options: Default::default(),
            cache: None,
        });
        let mut controls = [0.0_f32; 16];
        controls[3] = 256.0 / 160.0;
        let controls = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&controls),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        const SAMPLES: usize = 192;
        const TRACKS: usize = 12;
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: (SAMPLES * TRACKS * 16) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: output.size(),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: controls.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: output.as_entire_binding(),
                },
            ],
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups((TRACKS * SAMPLES / 32) as u32, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, output.size());
        queue.submit([encoder.finish()]);
        readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("crest probe readback"));
        device.poll(wgpu::PollType::wait_indefinitely()).expect("GPU completion");
        let mapped = readback.get_mapped_range(..).expect("mapped crest probe");
        let samples = crate::readback::f32x4s(&mapped);
        for p in &samples {
            assert!(p.iter().all(|v| v.is_finite()));
            assert!(p[1] < 0.001 && p[2] < 0.001, "displacement/slope disagreement {p:?}");
        }
        // On the center ray the attached bow pressure produces a positive crest.
        // An uninterrupted positive aft shoulder would pass a height-only magnitude test.
        for (i, track) in samples.chunks_exact(SAMPLES).take(2).enumerate() {
            assert!(track[0][0] > 0.25, "lost near-hull bow shoulder on track {i}");
            let aft = &track[40..];
            let positive = aft.iter().filter(|p| p[0] > 0.0).count() as f32 / aft.len() as f32;
            assert!((0.15..0.85).contains(&positive), "persistent crest or trough on track {i}");
            assert!(aft.iter().any(|p| p[0] > 0.04) && aft.iter().any(|p| p[0] < -0.04));
            let reversals = aft.windows(2).filter(|w| (w[0][0] > 0.0) != (w[1][0] > 0.0)).count();
            assert!(reversals >= 2, "missing dispersed crest train on track {i}");
        }
    }

    #[test]
    fn vessel_atlas_and_camera_share_foam_off_displacement_and_clear_on_idle() {
        let _gpu = crate::test_gpu::lock();
        let instance = wgpu::Instance::default();
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
            return;
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).expect("GPU device");
        let settings = WaterEffects {
            experimental_ocean: true,
            vessel_foam: false,
            quality: 0,
            waves: false,
            shore_foam: false,
            contact_foam: false,
            crest_foam: false,
            caustics: false,
            splashes: false,
            bubbles: false,
            ..Default::default()
        };
        let size = settings.resolution();
        let mut gpu = WaterGpu::new(&device, size);
        let ground = WaterGround {
            region: 1,
            origin: [-64.; 2],
            extent: 128.,
            heights: vec![[0., 20.]; 4096].into(),
            ..Default::default()
        };
        let event = WaterEvent {
            position: [0., 0., 20., 1.],
            motion: [4., 0., 3., 0.24],
            params: [1.1, 9., 20., 0.75],
        };
        // The eye lands exactly on an atlas texel. The rendered bow at that
        // point must agree with the once-per-frame scalar read by all fog passes.
        let cell = ground.extent / size as f32;
        let ix = size / 2 + 2;
        let iy = size / 2;
        let eye = Vec2::new(ix as f32 + 0.5, iy as f32 + 0.5) * cell + Vec2::splat(-64.);
        let byte_count = 8 + u64::from(size) * u64::from(size) * 8;
        let mut sample = |settings: WaterEffects, events: &[WaterEvent], t: f32, position: Vec2| {
            gpu.prepare(&device, &queue, settings, t, position, &ground, events, &[]);
            let active = gpu.flags & VESSEL_FIELD_ACTIVE != 0;
            let read = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("vessel camera/atlas readback"),
                size: crate::readback::readback_size(byte_count),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut enc = device.create_command_encoder(&Default::default());
            gpu.encode(&mut enc);
            enc.copy_buffer_to_buffer(&gpu.uniform, std::mem::offset_of!(Uniform, camera_wake) as u64, &read, 0, 4);
            let mut copy = gpu.textures[0].as_image_copy();
            copy.origin = wgpu::Origin3d { x: 0, y: 2 * size, z: 0 };
            enc.copy_texture_to_buffer(
                copy,
                wgpu::TexelCopyBufferInfo {
                    buffer: &read,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 8,
                        bytes_per_row: Some(size * 8),
                        rows_per_image: None,
                    },
                },
                wgpu::Extent3d {
                    width: size,
                    height: size,
                    depth_or_array_layers: 1,
                },
            );
            queue.submit(Some(enc.finish()));
            read.map_async(wgpu::MapMode::Read, .., |r| r.expect("read camera/atlas"));
            device.poll(wgpu::PollType::wait_indefinitely()).expect("GPU complete");
            let bytes = read.get_mapped_range(..).expect("mapped camera and atlas");
            let camera = f32::from_ne_bytes(bytes[..4].try_into().unwrap());
            let field = bytes[8..byte_count as usize]
                .chunks_exact(8)
                .map(bytemuck::pod_read_unaligned::<[u16; 4]>)
                .collect::<Vec<_>>();
            (active, camera, field)
        };
        let (active, camera, bare) = sample(settings, &[event], 1., eye);
        assert!(bare.iter().all(|p| p[3] == 0), "foam-off vessel strip must have zero coverage");
        let field = bare[(iy * size + ix) as usize];
        let bits = field[2];
        let height =
            (1. + (bits & 1023) as f32 / 1024.) * 2.0_f32.powi(((bits >> 10) & 31) as i32 - 15) * if bits >> 15 == 0 { 1. } else { -1. };
        assert!(active && camera.abs() > 0.01 && (field[0] & 0x7fff > 0 || field[1] & 0x7fff > 0));
        assert!((camera - height / (1. + height.abs() / 0.45)).abs() < 0.00005);
        assert_eq!(
            sample(settings, &[event], 1., eye + Vec2::splat(18.)).1,
            0.,
            "camera moved away from the wake"
        );
        let with_foam = WaterEffects { vessel_foam: true, ..settings };
        let (active, foam_camera, covered) = sample(with_foam, &[event], 1., eye);
        assert!(active && foam_camera == camera);
        assert!(covered.iter().zip(&bare).all(|(a, b)| a[..3] == b[..3]), "foam cannot alter hull displacement or slopes");
        assert!(covered.iter().all(|p| p[3] < 0x7c00), "foam density must be nonnegative and finite");
        let stern_texel = |i: usize| i % (size as usize) < (size / 2) as usize;
        assert!(covered.iter().enumerate().any(|(i, p)| stern_texel(i) && p[3] != 0), "a moving hull must deposit foam astern");
        let (_, _, removed) = sample(settings, &[event], 1., eye);
        assert_eq!(removed, bare, "disabling foam restores the foam-off field immediately");
        let (_, expired_camera, expired) = sample(with_foam, &[event], 9., eye);
        assert_eq!(expired_camera, 0., "an expired segment cannot keep the eye submerged");
        assert!(expired.iter().all(|p| *p == [0; 4]), "the expired trail must vanish");
        let (active, camera, _) = sample(with_foam, &[], 9., eye);
        assert!(!active && camera == 0.);
        let mut packed = [WaterEvent::default(); 4];
        let legacy = WaterEffects {
            experimental_ocean: false,
            ..settings
        };
        assert_eq!(pack_events(&[event], legacy, &mut packed).0, 0);
        assert_eq!(
            pack_events(
                &[event],
                WaterEffects {
                    interactions: false,
                    ..settings
                },
                &mut packed
            )
            .0,
            0
        );
    }

    #[test]
    fn native_strength_wake_atlas_is_nonzero_and_bounded_without_foam_or_particles() {
        let _gpu = crate::test_gpu::lock();
        let instance = wgpu::Instance::default();
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
            return;
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("GPU device");
        let mut gpu = WaterGpu::new(&device, 256);
        let settings = WaterEffects {
            waves: false,
            shore_foam: false,
            contact_foam: false,
            crest_foam: false,
            caustics: false,
            splashes: false,
            bubbles: false,
            ..Default::default()
        };
        let ground = WaterGround {
            shoreward_controls: Default::default(),
            ocean_compare: Default::default(),
            ocean_gain_layout: false,
            ocean_far_requested: false,
            ocean_far_support: None,
            ocean_support: None,
            region: 1,
            origin: [-80.0; 2],
            extent: 160.0,
            heights: vec![[0.0, 20.0]; 4096].into(),
        };
        // Read the production atlas as f32 on the GPU, avoiding a second Rust
        // implementation of the wake or assumptions about half-float storage.
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("furrow atlas regression probe"),
            source: wgpu::ShaderSource::Wgsl(
                r#"
@group(0) @binding(0) var atlas:texture_2d<f32>;
@group(0) @binding(1) var<storage,read_write> result:array<vec4<f32>>;
@compute @workgroup_size(8,8)
fn probe(@builtin(global_invocation_id) id:vec3<u32>) {
    result[id.y*256u+id.x]=textureLoad(atlas,vec2<i32>(id.xy)+vec2<i32>(0,256),0);
}"#
                .into(),
            ),
        });
        let pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &shader,
            entry_point: Some("probe"),
            compilation_options: Default::default(),
            cache: None,
        });
        let bytes = 256 * 256 * 16;
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: crate::readback::readback_size(bytes),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&gpu.view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: output.as_entire_binding(),
                },
            ],
        });
        // Same production shader with only the amplitude restored to HEAD's
        // linear law. Compare on the same adapter, not device-specific goldens.
        let source = include_str!("shaders/water_wake.wgsl").replace(
            "let amplitude=response*smoothstep(0.12,0.6,speed)*wet;",
            "let amplitude=strength*0.40*smoothstep(0.12,0.6,speed)*wet;",
        );
        assert!(source.contains("let amplitude=strength*0.40"));
        let baseline_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pre-calibration amplitude reference"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let additive = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let baseline = device.create_render_pipeline_cached(&wgpu::RenderPipelineDescriptor {
            label: Some("pre-calibration wake reference"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &baseline_shader,
                entry_point: Some("vs_wake"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &baseline_shader,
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
        let baseline_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &baseline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: gpu.uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: gpu.events.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&gpu.ground_view),
                },
            ],
        });
        let mut previous = std::collections::HashMap::new();
        // Strengths/lengths are native trace means/maxima. Radius, immersion,
        // speed and regular cadence are assumptions, not a trace replay.
        for (name, kind, strength, length, speed) in [
            ("walk-foot", 4.0, 0.0048, 0.21, 1.4),
            ("walk-leg", 4.0, 0.0098, 0.17, 1.13),
            ("run-foot", 4.0, 0.0083, 0.44, 2.93),
            ("run-leg", 4.0, 0.0173, 0.44, 2.93),
            ("run-leg-max", 4.0, 0.038, 0.44, 2.93),
            ("footfall", 8.0, 0.33, 0.0, 1.4),
            ("cal-low", 4.0, 0.0001, 0.44, 2.93),
            ("cal-mid", 4.0, 0.001, 0.44, 2.93),
            ("cal-high", 4.0, 0.01, 0.44, 2.93),
            ("cal-saturated", 4.0, 1.0, 0.44, 2.93),
            ("cal-extreme", 4.0, 10.0, 0.44, 2.93),
        ] {
            for width in [0.05, 0.12, 0.45] {
                if width == 0.45 && !name.starts_with("cal-") {
                    continue;
                }
                // Fully wet / exposed top is an assumed native exposure bracket,
                // not covered by paired local depth and immersion alone.
                for (depth, immersion) in [(0.10, 0.10), (0.30, 0.30), (0.30, 0.0), (-0.05, 0.10)] {
                    let ground = WaterGround {
                        heights: vec![[20.0 - depth, 20.0]; 4096].into(),
                        ..ground.clone()
                    };
                    // One continuous material track or isolated foot strike. Actual
                    // multiple legs can overlap/cancel; this is not perceptual acceptance.
                    let events: Vec<_> = (0..if kind == 8.0 { 1 } else { 13 })
                        .map(|i| {
                            let age = 0.05 + i as f32 * length / speed;
                            WaterEvent {
                                position: [-age * speed, 0.0, 20.0 - immersion, 10.0 - age],
                                motion: [speed, 0.0, 0.0, strength],
                                params: [width, kind, 20.0, if kind == 8.0 { 1.0 } else { length }],
                            }
                        })
                        .collect();
                    gpu.prepare(&device, &queue, settings, 10.0, Vec2::ZERO, &ground, &events, &[]);
                    assert_eq!(gpu.particles, 0);
                    let mut encoder = device.create_command_encoder(&Default::default());
                    gpu.encode(&mut encoder);
                    {
                        let mut pass = encoder.begin_compute_pass(&Default::default());
                        pass.set_pipeline(&pipeline);
                        pass.set_bind_group(0, &group, &[]);
                        pass.dispatch_workgroups(32, 32, 1);
                    }
                    encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, bytes);
                    queue.submit([encoder.finish()]);
                    readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("atlas readback"));
                    device.poll(wgpu::PollType::wait_indefinitely()).expect("GPU completion");
                    let mapped = readback.get_mapped_range(..).expect("mapped atlas");
                    let samples = crate::readback::f32x4s(&mapped);
                    assert!(samples.iter().flatten().all(|v| v.is_finite()));
                    assert_eq!(gpu.event_count as usize, events.len());
                    assert!(samples.iter().all(|p| p[3] == 0.0 && p[2].abs() < 0.1 && p[0].hypot(p[1]) < 2.0));
                    let trough = samples.iter().map(|p| p[2]).fold(0.0f32, f32::min);
                    let crest = samples.iter().map(|p| p[2]).fold(0.0f32, f32::max);
                    let gradient = samples.iter().map(|p| p[0].hypot(p[1])).fold(0.0f32, f32::max);
                    eprintln!(
                        "native-wake {name} radius={width:.2} depth={depth:.2} immersion={immersion:.2} trough_m={trough:.7} crest_m={crest:.7} gradient={gradient:.7}"
                    );
                    if depth > 0.0 {
                        assert!(
                            trough < -1e-7 && crest > 1e-7 && gradient > 1e-7,
                            "nonzero wet signal, not perceptual acceptance"
                        );
                    } else {
                        assert!(samples.iter().flatten().all(|v| *v == 0.0), "dry ground rejects wakes");
                    }
                    let actual = samples.to_vec();
                    drop(mapped);
                    readback.unmap();
                    let mut encoder = device.create_command_encoder(&Default::default());
                    {
                        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("linear wake reference"),
                            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                view: &gpu.view,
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
                        pass.set_viewport(0.0, 256.0, 256.0, 256.0, 0.0, 1.0);
                        pass.set_scissor_rect(0, 256, 256, 256);
                        pass.set_pipeline(&baseline);
                        pass.set_bind_group(0, &baseline_group, &[]);
                        pass.draw(0..6, 0..gpu.event_count);
                    }
                    {
                        let mut pass = encoder.begin_compute_pass(&Default::default());
                        pass.set_pipeline(&pipeline);
                        pass.set_bind_group(0, &group, &[]);
                        pass.dispatch_workgroups(32, 32, 1);
                    }
                    encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, bytes);
                    queue.submit([encoder.finish()]);
                    readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("reference readback"));
                    device.poll(wgpu::PollType::wait_indefinitely()).expect("reference completion");
                    let mapped = readback.get_mapped_range(..).expect("mapped reference");
                    let reference = crate::readback::f32x4s(&mapped);
                    if kind == 8.0 {
                        assert_eq!(actual, reference, "kind8 height, gradients and foam exactly unchanged");
                    } else if depth > 0.0 {
                        let cap = 0.04_f32.min(width * 0.30).min(depth * 0.15);
                        let damped = strength * (-immersion * 1.8_f32).exp();
                        let response = cap * (1.0 - (-damped * 4.0 / cap).exp());
                        let ratio = response / (damped * 0.40);
                        // Compare the complete height and its production derivatives,
                        // including additive half-float rounding. Uniform bed makes
                        // the amplitude ratio constant, without duplicating the shape.
                        for channel in 0..3 {
                            let peak = reference.iter().map(|p| p[channel].abs()).fold(0.0_f32, f32::max) * ratio;
                            let error = actual
                                .iter()
                                .zip(reference.iter())
                                .map(|(a, b)| (a[channel] - b[channel] * ratio).abs())
                                .fold(0.0_f32, f32::max);
                            assert!(
                                error < peak * 0.012 + 0.000002,
                                "{name} cap={cap} channel={channel} error={error} peak={peak}"
                            );
                        }
                        if name.starts_with("cal-") {
                            let key = (width.to_bits(), depth.to_bits(), immersion.to_bits());
                            let magnitude = -trough;
                            if let Some(old) = previous.insert(key, magnitude) {
                                assert!(magnitude >= old, "monotonic response");
                                if name == "cal-extreme" {
                                    assert_eq!(magnitude, old, "1 to 10 strength saturates, not a growing wall");
                                }
                            }
                            // A track stacks events, so its height is not itself the
                            // per-event response. Infer response via the linear reference.
                            let old_trough = reference.iter().map(|p| p[2]).fold(0.0_f32, f32::min);
                            let inferred = trough / old_trough * damped * 0.40;
                            assert!(inferred <= cap * 1.012, "footprint/depth/4cm response cap");
                            if name == "cal-extreme" {
                                assert!(inferred >= cap * 0.988);
                            }
                        } else if name != "run-leg-max" {
                            let old_trough = reference.iter().map(|p| p[2]).fold(0.0_f32, f32::min);
                            assert!(trough < old_trough, "native means must improve, not just synthetic inputs");
                        }
                        // The maximum exposed .05 m limb can slightly decrease:
                        // its old linear response exceeds the .015 m radius cap.
                        // Its full field still must match the capped law above.
                    }
                    drop(mapped);
                    readback.unmap();
                }
            }
        }
    }

    #[test]
    fn furrow_atlas_has_a_trough_and_outgoing_shoulders_without_particles_or_foam() {
        let _gpu = crate::test_gpu::lock();
        let instance = wgpu::Instance::default();
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
            return;
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("GPU device");
        let mut gpu = WaterGpu::new(&device, 256);
        let mut settings = WaterEffects {
            waves: false,
            shore_foam: false,
            contact_foam: false,
            crest_foam: false,
            caustics: false,
            splashes: false,
            bubbles: false,
            ..Default::default()
        };
        let ground = WaterGround {
            shoreward_controls: Default::default(),
            ocean_compare: Default::default(),
            ocean_gain_layout: false,
            ocean_far_requested: false,
            ocean_far_support: None,
            ocean_support: None,
            region: 1,
            origin: [-80.0; 2],
            extent: 160.0,
            heights: vec![[0.0, 20.0]; 4096].into(),
        };
        let mut events: Vec<_> = (0..25)
            .map(|i| {
                let age = i as f32 * 0.08;
                WaterEvent {
                    position: [-age * 1.5, 0.0, 19.94, 10.0 - age],
                    motion: [1.5, 0.0, 0.0, 0.3],
                    params: [0.35, 4.0, 20.0, 0.12],
                }
            })
            .collect();
        events.push(WaterEvent {
            position: [4.0, 0.0, 20.0, 9.8],
            motion: [0.0, 0.0, -2.0, 0.3],
            params: [0.07, 8.0, 20.0, 0.0],
        });
        events.push(WaterEvent {
            position: [4.0, 4.0, 20.0, 9.8],
            motion: [0.0, 0.0, -2.0, 0.3],
            params: [0.07, 8.0, 20.0, 1.0],
        });
        // Read the production atlas as f32 on the GPU, avoiding a second Rust
        // implementation of the wake or assumptions about half-float storage.
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("furrow atlas regression probe"),
            source: wgpu::ShaderSource::Wgsl(
                r#"
@group(0) @binding(0) var atlas:texture_2d<f32>;
@group(0) @binding(1) var<storage,read_write> result:array<vec4<f32>>;
@compute @workgroup_size(8,8)
fn probe(@builtin(global_invocation_id) id:vec3<u32>) {
    result[id.y*256u+id.x]=textureLoad(atlas,vec2<i32>(id.xy)+vec2<i32>(0,256),0);
}"#
                .into(),
            ),
        });
        let pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &shader,
            entry_point: Some("probe"),
            compilation_options: Default::default(),
            cache: None,
        });
        let bytes = 256 * 256 * 16;
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: crate::readback::readback_size(bytes),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&gpu.view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: output.as_entire_binding(),
                },
            ],
        });
        for (enabled, bed, level) in [(true, 0.0, 20.0), (false, 0.0, 20.0), (true, 21.0, 20.0), (true, 0.0, 22.0)] {
            let ground = WaterGround {
                heights: vec![[bed, level]; 4096].into(),
                ..ground.clone()
            };
            settings.interactions = enabled;
            settings.shore_foam = !enabled; // Keep the same atlas allocation while disabling interactions.
            gpu.prepare(&device, &queue, settings, 10.0, Vec2::ZERO, &ground, &events, &[]);
            assert_eq!(gpu.particles, 0);
            let mut encoder = device.create_command_encoder(&Default::default());
            gpu.encode(&mut encoder);
            {
                let mut pass = encoder.begin_compute_pass(&Default::default());
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, &group, &[]);
                pass.dispatch_workgroups(32, 32, 1);
            }
            encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, bytes);
            queue.submit([encoder.finish()]);
            readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("atlas readback"));
            device.poll(wgpu::PollType::wait_indefinitely()).expect("GPU completion");
            let mapped = readback.get_mapped_range(..).expect("mapped atlas");
            let samples = crate::readback::f32x4s(&mapped);
            assert!(samples.iter().flatten().all(|v| v.is_finite()));
            if enabled && bed == 0.0 && level == 20.0 {
                let at = |x: f32, y: f32| samples[((y + 16.0) * 8.0) as usize * 256 + ((x + 16.0) * 8.0) as usize];
                assert!(
                    at(4.0, 0.125)[2] > 0.005,
                    "a small vertical hand/head strike has its own expanding ring"
                );
                assert!(
                    at(4.0, 4.125)[2] > 0.003 && at(4.0, 4.125)[2] < at(4.0, 0.125)[2] * 0.8,
                    "a footfall makes a shallower local ring, not a large water-entry wave"
                );
                assert!(at(-0.25, 0.0)[2] < -0.02, "a real depression behind the body: {:?}", at(-0.25, 0.0));
                assert!(at(-0.5, 0.5)[2] > 0.004, "raised shoulder: {:?}", at(-0.5, 0.5));
                assert!(at(-1.5, 1.0)[2] > 0.001, "older waves spread outward");
                assert!(at(-0.5, 0.25)[1] > 0.01, "normal tilts up the side of the furrow");
                assert!(
                    samples.iter().all(|p| p[2].abs() < 0.2 && p[3] == 0.0),
                    "bounded displacement, independently disabled foam"
                );
            } else {
                assert!(
                    samples.iter().flatten().all(|v| *v == 0.0),
                    "disabled interactions, dry ground and another water level cannot retain a furrow"
                );
            }
            drop(mapped);
            readback.unmap();
        }
        let source = format!(
            "{}\n{}",
            include_str!("shaders/water_spectrum.wgsl"),
            r#"
@group(0) @binding(0) var<storage,read_write> result:array<vec4<f32>>;
@compute @workgroup_size(1)
fn probe(@builtin(global_invocation_id) id:vec3<u32>) {
    let query=id.x/4u; let quality=id.x%4u;
    let xy=vec2<f32>(f32(query)*13.7-20.0,f32(query)*2.3);
    let time=7.3+f32(query)*0.4;
    let depth=array<f32,3>(0.1,0.7,3.0)[query%3u];
    let shore=smoothstep(0.08,2.4,depth);
    var family=water_family_at(time);
    if(query>0u){family.rotations=vec4<f32>(0.6,0.8,-0.8,0.6);}
    family.state.y=array<f32,6>(1.0,0.0,0.5,2.0,2.0,1.0)[query];
    family.state.z=array<f32,6>(0.0,0.0,1.0,0.37,0.0,1.0)[query];
    result[id.x]=vec4<f32>(water_swell_height_controlled(xy,20.0,shore,quality,family),0.0,0.0,0.0);
}
"#
        );
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("CPU contact / rendered swell agreement"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &shader,
            entry_point: Some("probe"),
            compilation_options: Default::default(),
            cache: None,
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
            pass.dispatch_workgroups(24, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, 24 * 16);
        queue.submit([encoder.finish()]);
        readback.map_async(wgpu::MapMode::Read, ..24 * 16, |r| r.expect("swell readback"));
        device.poll(wgpu::PollType::wait_indefinitely()).expect("GPU completion");
        let mapped = readback.get_mapped_range(..24 * 16).expect("mapped swell");
        let samples = crate::readback::f32x4s(&mapped);
        for (index, sample) in samples.iter().enumerate() {
            let query = index / 4;
            let quality = (index % 4) as u8;
            let xy = Vec2::new(query as f32 * 13.7 - 20.0, query as f32 * 2.3);
            let time = 7.3 + query as f32 * 0.4;
            let ground = 20.0 - [0.1, 0.7, 3.0][query % 3];
            let mut frame = crate::water_controls::WaveFrame::at(time);
            if query > 0 {
                frame.macro_wave.rotations = [0.6, 0.8, -0.8, 0.6];
            }
            frame.macro_wave.state[1] = [1.0, 0.0, 0.5, 2.0, 2.0, 1.0][query];
            frame.macro_wave.state[2] = [0.0, 0.0, 1.0, 0.37, 0.0, 1.0][query];
            let settings = WaterEffects {
                quality,
                wave_frame: Some(frame),
                ..Default::default()
            };
            let cpu = surface_level(xy, time, settings, 20.0, ground);
            assert!(
                (cpu - sample[0]).abs() < 0.0003,
                "CPU contact must meet rendered water: {cpu} vs {}",
                sample[0]
            );
            assert_eq!(
                surface_level(xy, time, WaterEffects { waves: false, ..settings }, 20.0, ground),
                20.0
            );
        }
        drop(mapped);
        readback.unmap();
    }
    #[test]
    fn hull_contacts_share_one_regional_tail_and_obey_detail_modes() {
        let events: Vec<_> = [10.0, 8.0, 9.0, 5.0, 11.0, 10.0]
            .into_iter()
            .map(|kind| WaterEvent {
                params: [1.0, kind, 20.0, 1.0],
                ..Default::default()
            })
            .collect();
        let mut packed = [WaterEvent::default(); 6];
        let base = WaterEffects {
            experimental_ocean: true,
            ..Default::default()
        };
        for (detail, flags) in [(0, 0), (1, VESSEL_SHEET), (2, VESSEL_SHEET | VESSEL_SPRAY)] {
            let settings = WaterEffects {
                vessel_breaker_detail: detail,
                ..base
            };
            assert_eq!(settings.vessel_breaker_flags(), flags);
            assert_eq!(pack_events(&events, settings, &mut packed), (6, 1));
            assert_eq!(packed.map(|e| e.params[1]), [5., 8., 9., 11., 10., 10.]);
        }
        let launch = |birth, strength| WaterEvent {
            position: [0., 0., 20., birth],
            params: [1., 11., 20., 0.6],
            motion: [6., 0., 1., strength],
        };
        let mut landed = [
            launch(0.90, 0.8),
            launch(0.55, 0.8),
            launch(0.72, 0.1),
            launch(0.96, 0.8),
            packed[4],
            packed[5],
        ];
        assert_eq!(contact_draw_groups(&mut landed, 1., VESSEL_SHEET), 2);
        assert_eq!(contact_draw_groups(&mut landed, 1., VESSEL_SHEET | VESSEL_SPRAY), 4);
        assert_eq!(landed[2..].iter().map(|e| e.position[3]).collect::<Vec<_>>(), [0.55, 0.90, 0., 0.]);
        assert_eq!(
            contact_draw_groups(&mut landed[..4], 1., VESSEL_SHEET | VESSEL_SPRAY),
            2,
            "world-fixed flights continue after both live contacts leave"
        );
        for settings in [
            WaterEffects {
                interactions: false,
                ..base
            },
            WaterEffects {
                vessel_foam: false,
                ..base
            },
            WaterEffects {
                experimental_ocean: false,
                ..base
            },
        ] {
            assert_eq!(settings.vessel_breaker_flags(), 0);
            let (n, _) = pack_events(&events, settings, &mut packed);
            assert!(packed[..n].iter().all(|e| !matches!(e.params[1], 10. | 11.)));
        }
    }

    #[test]
    fn entry_sheets_and_surface_fans_are_in_the_particle_prefix_but_rings_are_not() {
        let events: Vec<_> = [6.0, 5.0, 1.0, 0.0, 7.0]
            .into_iter()
            .map(|kind| WaterEvent {
                params: [0.2, kind, 20.0, 0.0],
                ..Default::default()
            })
            .collect();
        let mut packed = [WaterEvent::default(); 5];
        assert_eq!(pack_events(&events, WaterEffects::default(), &mut packed), (5, 4));
        assert!(packed[..4].iter().all(|e| e.params[1] != 6.0));
        let settings = WaterEffects {
            splashes: false,
            ..Default::default()
        };
        assert_eq!(pack_events(&events, settings, &mut packed), (5, 1));
        assert_eq!(packed[0].params[1], 1.0);
    }

    #[test]
    fn vessel_foam_only_affects_active_fft_hull_wakes() {
        let base = WaterEffects {
            experimental_ocean: true,
            shore_foam: false,
            contact_foam: false,
            crest_foam: false,
            ..Default::default()
        };
        let off = WaterEffects { vessel_foam: false, ..base };
        assert_eq!(base.flags() ^ off.flags(), VESSEL_FOAM);
        assert_ne!(off.flags() & VESSEL_INTERACTIONS, 0);
        assert_eq!(base.resolution(), off.resolution());
        for inactive in [
            WaterEffects { enabled: false, ..base },
            WaterEffects { experimental_ocean: false, ..base },
            WaterEffects { interactions: false, ..base },
        ] {
            assert_eq!(inactive.flags() & VESSEL_FOAM, 0);
        }
    }

    #[test]
    fn effects_disable_independently_and_bound_work() {
        let mut s = WaterEffects::default();
        assert_eq!(s.flags(), 2047);
        s.bubbles = false;
        assert_eq!(s.flags(), 1919);
        s.quality = 255;
        assert_eq!(s.resolution(), 512);
        s.enabled = false;
        assert_eq!(s.flags(), 0);
        assert_eq!(s.resolution(), 1);
    }

    #[test]
    fn only_enabled_particle_emitters_occupy_the_draw_prefix() {
        let event = |kind, time| WaterEvent {
            params: [0.2, kind, 0.0, 0.0],
            position: [0.0, 0.0, 0.0, time],
            ..Default::default()
        };
        let events = [event(0.0, 1.0), event(3.0, 2.0), event(1.0, 3.0), event(3.0, 4.0)];
        let mut packed = [WaterEvent::default(); 4];
        let mut settings = WaterEffects::default();
        assert_eq!(pack_events(&events, settings, &mut packed), (4, 2));
        assert_eq!([packed[0].position[3], packed[1].position[3]], [3.0, 1.0]);
        settings.bubbles = false;
        assert_eq!(pack_events(&events, settings, &mut packed), (4, 1));
        assert_eq!(packed[0].params[1], 0.0);
        settings.splashes = false;
        assert_eq!(pack_events(&events, settings, &mut packed), (4, 0));
        assert_eq!(pack_events(&events, WaterEffects::default(), &mut packed[..2]), (2, 1));
        assert_eq!(packed[0].position[3], 3.0);
    }
}

#[cfg(test)]
mod flicker_tests {
    use super::*;
    #[test]
    fn water_flicker_flags_disjoint_default_identical() {
        let base = WaterEffects::default();
        assert_eq!(base.flags(), 2047);
        for (mode, bit) in [
            (FlickerDiagnostic::Baseline, 0),
            (FlickerDiagnostic::NoGlint, 4096),
            (FlickerDiagnostic::NoSsr, 8192),
        ] {
            assert_eq!(
                WaterEffects {
                    flicker_diagnostic: mode,
                    ..base
                }
                .flags(),
                base.flags()
            );
            let fft = WaterEffects {
                experimental_ocean: true,
                ..base
            };
            assert_eq!(
                WaterEffects {
                    flicker_diagnostic: mode,
                    ..fft
                }
                .flags(),
                fft.flags() | bit
            );
            assert_eq!(fft.flags() & bit, 0);
            assert_eq!(
                WaterEffects {
                    enabled: false,
                    flicker_diagnostic: mode,
                    ..fft
                }
                .flags(),
                0
            );
        }
    }
    #[test]
    fn water_flicker_shader_layer_contract() {
        let shader = include_str!("shaders/env.wgsl");
        assert_eq!(shader.matches("water_fx_on(8192u)").count(), 1);
        assert_eq!(shader.matches("water_fx_on(4096u)").count(), 1);
        assert!(shader.contains("else if (frame.misc.y > 0.5 && !(water_fx_on(2048u) && water_fx_on(8192u)))"));
        assert!(shader.contains("if(water_fx_on(2048u) && water_fx_on(4096u)){glint=vec3<f32>(0.0);}"));
        assert!(shader.contains("var indirect=mix(body, radiance, reflectance);"));
        assert!(shader.contains("var color = indirect + glint;"));
        let solar = shader.find("let response = ocean_sun_response(").expect("filtered solar response");
        let legacy = shader
            .find("let punctual = legacy_water_punctual(")
            .expect("legacy punctual response");
        let disable = shader
            .find("if(water_fx_on(2048u) && water_fx_on(4096u))")
            .expect("diagnostic gate");
        let combine = shader.find("var color = indirect + glint;").expect("lighting composition");
        assert!(solar < disable && legacy < disable && disable < combine);
    }
}

#[cfg(test)]
#[test]
fn water_state_trace_actual_uniform_upload_metadata_gpu() {
    let _guard = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("trace upload adapter");
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).expect("trace upload device");
    let mut gpu = WaterGpu::new(&device, 128);
    let mut ground = WaterGround {
        origin: [-80.; 2],
        extent: 160.,
        heights: vec![[0., 20.]; 4096].into(),
        ocean_far_support: None,
        ocean_support: Some(std::sync::Arc::new(crate::ocean_support::Support {
            origin: [-384.; 2],
            controls: vec![[20., 1.]; 384 * 384].into(),
        })),
        ..Default::default()
    };
    let settings = WaterEffects {
        experimental_ocean: true,
        quality: 1,
        ..Default::default()
    };
    gpu.prepare(&device, &queue, settings, 8., Vec2::ZERO, &ground, &[], &[]);
    assert!(gpu.state_trace_upload().is_none());
    gpu.enable_state_trace(true);
    gpu.prepare(&device, &queue, settings, 8., Vec2::ZERO, &ground, &[], &[]);
    let a = gpu.state_trace_upload().unwrap();
    assert!(a.support_valid && a.support_matches_packet);
    assert!(a.fft_input_known && a.fft_active);
    assert_eq!(a.fft_wave_bits, a.wave_bits);
    assert_eq!(a.fft_controls[..2], a.controls[2..]);
    assert_eq!(a.wave_bits, bytemuck::cast::<_, [u32; 16]>(settings.resolved_wave_frame(8.)));
    assert_eq!(a.wave_hash, crate::water_state_trace::hash(a.wave_bits));
    assert_eq!(a.area[..3], [(-80f32).to_bits(), (-80f32).to_bits(), 160f32.to_bits()]);
    gpu.prepare(
        &device,
        &queue,
        WaterEffects { quality: 3, ..settings },
        8.,
        Vec2::ZERO,
        &ground,
        &[],
        &[],
    );
    let b = gpu.state_trace_upload().unwrap();
    assert!(b.support_epoch > a.support_epoch && b.ground_epoch > a.ground_epoch);
    assert_eq!(b.wave_hash, a.wave_hash);
    assert!(b.fft_resource_epoch > a.fft_resource_epoch);
    assert_eq!(b.fft_wave_bits, b.wave_bits);
    assert_eq!(b.counts[3], 3);
    ground.ocean_support = None;
    gpu.prepare(
        &device,
        &queue,
        WaterEffects { quality: 3, ..settings },
        8.,
        Vec2::ZERO,
        &ground,
        &[],
        &[],
    );
    let c = gpu.state_trace_upload().unwrap();
    assert!(!c.support_valid && c.support_matches_packet);
    assert!(c.support_epoch > b.support_epoch);
    assert_eq!(c.ground_epoch, b.ground_epoch);
    gpu.enable_state_trace(false);
    assert!(gpu.state_trace_upload().is_none());
}

#[cfg(test)]
#[test]
fn water_ocean_gain_uniform_lifecycle_gpu() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    let mut gpu = WaterGpu::new(&device, 128);
    let mut ground = WaterGround {
        ocean_far_requested: true,
        ocean_compare: crate::OceanCompare::Gain150,
        ocean_gain_layout: true,
        ocean_support: Some(std::sync::Arc::new(crate::ocean_support::Support {
            origin: [-384.; 2],
            controls: vec![[20., 1.]; 384 * 384].into(),
        })),
        ocean_far_support: Some(std::sync::Arc::new(crate::ocean_support_far::FarSupport {
            origin: [-768.; 2],
            controls: vec![[20., 1.]; 192 * 192].into(),
            ledger: Default::default(),
        })),
        ..Default::default()
    };
    let mut settings = WaterEffects {
        experimental_ocean: true,
        ..Default::default()
    };
    gpu.enable_state_trace(true);
    for step in 0..7 {
        match step {
            1 => settings.ocean_swell_length = 2.,
            2 => ground.ocean_gain_layout = false,
            3 => {
                ground.ocean_gain_layout = true;
                settings.quality = 3;
            }
            4 => ground.ocean_far_requested = false,
            5 => {
                ground.ocean_far_requested = true;
                settings.ocean_swell_length = f32::NAN;
            }
            6 => ground.ocean_far_support = None,
            _ => {}
        }
        gpu.prepare(&device, &queue, settings, 8., Vec2::ZERO, &ground, &[], &[]);
        assert_eq!(gpu.compare_logged.unwrap().0, crate::OceanCompare::Gain150);
        // The exact effective gain is part of the log key; same Arc length
        // changes and recreation cannot retain a stale admitted gain.
        let key = gpu.compare_logged.unwrap();
        if [0, 1, 3].contains(&step) {
            assert!(f32::from_bits(key.4) > 1.);
        } else {
            assert_eq!(key.4, 0.0f32.to_bits());
        }
    }
}

#[test]
fn water_ocean_spectral_uniform_lifecycle_gpu() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    let mut gpu = WaterGpu::new(&device, 128);
    let mut ground = WaterGround {
        ocean_far_requested: true,
        ocean_compare: crate::OceanCompare::Spectral,
        ocean_gain_layout: true,
        ocean_support: Some(std::sync::Arc::new(crate::ocean_support::Support {
            origin: [-384.; 2],
            controls: vec![[20., 1.]; 384 * 384].into(),
        })),
        ocean_far_support: Some(std::sync::Arc::new(crate::ocean_support_far::FarSupport {
            origin: [-768.; 2],
            controls: vec![[20., 1.]; 192 * 192].into(),
            ledger: Default::default(),
        })),
        ..Default::default()
    };
    let mut settings = WaterEffects {
        experimental_ocean: true,
        ..Default::default()
    };
    gpu.enable_state_trace(true);
    for step in 0..7 {
        match step {
            1 => settings.ocean_swell_length = 2.,
            2 => ground.ocean_gain_layout = false,
            3 => {
                ground.ocean_gain_layout = true;
                settings.quality = 3;
            }
            4 => ground.ocean_far_requested = false,
            5 => {
                ground.ocean_far_requested = true;
                settings.ocean_swell_length = f32::NAN;
            }
            6 => ground.ocean_far_support = None,
            _ => {}
        }
        gpu.prepare(&device, &queue, settings, 8., Vec2::ZERO, &ground, &[], &[]);
        assert_eq!(gpu.compare_logged.unwrap().0, crate::OceanCompare::Spectral);
        let state = gpu.state_trace_upload().unwrap().distant;
        assert_eq!(state.spectral_enabled, gpu.ocean.spectral.enabled);
        assert_eq!(
            state.compare_uniform[0],
            if state.spectral_enabled { 7_f32 } else { 0_f32 }.to_bits()
        );
        assert_eq!(state.far_supplied, ground.ocean_far_support.is_some());
        assert_eq!(state.far_bound, gpu.far_support_snapshot.is_some());
        assert_eq!(state.layout, ground.ocean_gain_layout);
        // The exact effective gain is part of the log key; same Arc length
        // changes and recreation cannot retain a stale admitted gain.
        let key = gpu.compare_logged.unwrap();
        if [0, 1, 3].contains(&step) {
            assert_eq!(f32::from_bits(key.4), 1.);
            assert!(gpu.ocean.spectral.enabled);
        } else {
            assert_eq!(key.4, 0.0f32.to_bits());
            assert!(!gpu.ocean.spectral.enabled);
        }
    }
}

#[cfg(test)]
#[test]
fn water_ocean_spectral_camera_handoff_retains_raw_fft_and_rejects_far_geometry() {
    use crate::{OceanCompare, WaterEffects, WaterGround};
    use glam::Vec2;
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    let mut gpu = WaterGpu::new(&device, 128);
    gpu.enable_state_trace(true);
    let mut ground = WaterGround {
        extent: 160.,
        origin: [-80.; 2],
        heights: vec![[0., 20.]; 4096].into(),
        ocean_far_requested: true,
        ocean_gain_layout: true,
        ocean_compare: OceanCompare::Spectral,
        ocean_far_support: Some(std::sync::Arc::new(crate::ocean_support_far::FarSupport {
            origin: [-768.; 2],
            controls: vec![[20., 1.]; 192 * 192].into(),
            ledger: Default::default(),
        })),
        ..Default::default()
    };
    let settings = WaterEffects {
        experimental_ocean: true,
        ..Default::default()
    };
    let moved = Vec2::new(120., 0.);
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("optical field across camera handoff"),
        size: 3 * 256,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    // One aligned row of mip 2 from all three layers (displacement and both derivatives).
    let snapshot = |gpu: &WaterGpu| {
        let mut encoder = device.create_command_encoder(&Default::default());
        gpu.ocean.encode(&mut encoder);
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &gpu.ocean.spectral.texture,
                mip_level: 2,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &read,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(1),
                },
            },
            wgpu::Extent3d {
                width: 32,
                height: 1,
                depth_or_array_layers: 3,
            },
        );
        queue.submit([encoder.finish()]);
        read.map_async(wgpu::MapMode::Read, .., |r| r.expect("FFT readback"));
        device.poll(wgpu::PollType::wait_indefinitely()).expect("GPU complete");
        let bytes = read.get_mapped_range(..).unwrap().to_vec();
        read.unmap();
        bytes
    };
    gpu.prepare(&device, &queue, settings, 8., Vec2::ZERO, &ground, &[], &[]);
    let control = snapshot(&gpu);
    assert!(
        control
            .chunks_exact(256)
            .all(|row| row.chunks_exact(2).any(|v| u16::from_le_bytes([v[0], v[1]]) & 0x7fff != 0))
    );

    // Reproduce the control's complete optical disable on a move out of coverage.
    ground.ocean_gain_layout = false;
    gpu.prepare(&device, &queue, settings, 8., moved, &ground, &[], &[]);
    let state = gpu.state_trace_upload().unwrap().distant;
    assert!(!state.spectral_enabled && !state.far_bound);
    ground.ocean_compare = OceanCompare::SpectralStable;
    gpu.prepare(&device, &queue, settings, 8., moved, &ground, &[], &[]);
    let state = gpu.state_trace_upload().unwrap().distant;
    assert!(state.spectral_enabled && !state.far_bound && !state.layout);
    assert_eq!(control, snapshot(&gpu));

    // The same bytes alone could be stale. Advance the phase with the certificate
    // absent, then compare that result to the control once coverage returns.
    gpu.prepare(&device, &queue, settings, 11., moved, &ground, &[], &[]);
    let advanced = snapshot(&gpu);
    assert_ne!(control, advanced);
    ground.ocean_compare = OceanCompare::Spectral;
    ground.ocean_gain_layout = true;
    gpu.prepare(&device, &queue, settings, 11., Vec2::ZERO, &ground, &[], &[]);
    assert_eq!(advanced, snapshot(&gpu));

    ground.ocean_far_support = None;
    ground.ocean_gain_layout = false;
    for (mode, expected) in [
        (OceanCompare::SpectralCrests, [7., 1., 1., 0.]),
        (OceanCompare::SpectralSky, [7., 1., 0., 1.]),
        (OceanCompare::SpectralLight, [7., 1., 1., 1.]),
        (OceanCompare::SpectralContrast, [7., 1., 0., 2.]),
        (OceanCompare::SpectralSwell, [7., 1., 1., 3.]),
    ] {
        ground.ocean_compare = mode;
        gpu.prepare(&device, &queue, settings, 11., moved, &ground, &[], &[]);
        let state = gpu.state_trace_upload().unwrap().distant;
        assert_eq!(state.compare_uniform.map(f32::from_bits), expected);
        assert!(state.spectral_enabled && !state.far_bound);
    }
    for off in [
        WaterEffects { waves: false, ..settings },
        WaterEffects {
            experimental_ocean: false,
            ..settings
        },
        WaterEffects {
            enabled: false,
            ..settings
        },
        WaterEffects {
            macro_amplitude: 0.,
            ..settings
        },
        WaterEffects {
            ocean_swell_length: f32::NAN,
            ..settings
        },
    ] {
        gpu.prepare(&device, &queue, off, 11., moved, &ground, &[], &[]);
        assert!(!gpu.ocean.spectral.enabled);
    }
    ground.ocean_far_requested = false;
    gpu.prepare(&device, &queue, settings, 11., moved, &ground, &[], &[]);
    assert!(!gpu.ocean.spectral.enabled);
}

#[test]
fn water_distant_swell_preference_drives_optics_without_far_geometry_gpu() {
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    let mut gpu = WaterGpu::new(&device, 128);
    gpu.enable_state_trace(true);
    let mut ground = WaterGround {
        extent: 160.,
        heights: vec![[0., 20.]; 4096].into(),
        ..Default::default()
    };
    let on = WaterEffects {
        experimental_ocean: true,
        distant_swell_shading: true,
        ..Default::default()
    };
    for (settings, active) in [
        (on, true),
        (
            WaterEffects {
                distant_swell_shading: false,
                ..on
            },
            false,
        ),
        (
            WaterEffects {
                experimental_ocean: false,
                ..on
            },
            false,
        ),
        (WaterEffects { enabled: false, ..on }, false),
        (WaterEffects { waves: false, ..on }, false),
        (on, true),
    ] {
        gpu.prepare(&device, &queue, settings, 8., Vec2::ZERO, &ground, &[], &[]);
        let upload = gpu.state_trace_upload().unwrap();
        let draw_flags = upload.counts[2];
        assert_eq!(
            draw_flags & 0x801 == 0x801,
            settings.enabled && settings.experimental_ocean && settings.waves
        );
        assert_eq!(draw_flags & 2 != 0 && gpu.size > 1, settings.enabled && settings.shore_foam);
        let state = upload.distant;
        assert_eq!(state.spectral_enabled, active);
        assert_eq!(
            state.compare_uniform.map(f32::from_bits),
            if active { [7., 1., 1., 3.] } else { [0.; 4] }
        );
        assert!(!state.far_requested && !state.layout && !state.far_supplied && !state.far_bound);
    }
    // Explicitly requested offline baseline wins even if the preference is on.
    ground.ocean_far_requested = true;
    gpu.prepare(&device, &queue, on, 8., Vec2::ZERO, &ground, &[], &[]);
    let state = gpu.state_trace_upload().unwrap().distant;
    assert!(!state.spectral_enabled);
    assert_eq!(state.compare_uniform, [0; 4]);
}

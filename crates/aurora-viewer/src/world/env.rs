//! Frame lighting and sky parameters derived from the region's EEP sky
//! (or Second Life's default sky with the simulator's sun direction).
//!
//! Light settings follow LLSettingsSky::calculateLightSettings (Second Life
//! viewer, Copyright (C) Linden Research, Inc., originally LGPL 2.1).

use super::eep::{self, SkyFrame, WaterFrame};
use aurora_render::{CelestialLight, SkyParams, WaterParams};
use glam::Vec3;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy)]
pub struct Environment {
    /// Direction towards the dominant light (sun, or moon at night).
    pub sun_dir: Vec3,
    /// Linear radiance of that light.
    pub sun_color: Vec3,
    /// 0 at night, 1 in daylight.
    pub sun_visible: f32,
    /// Hemisphere ambient (linear).
    pub zenith: Vec3,
    pub horizon: Vec3,
    pub ground: Vec3,
    pub fog_color: Vec3,
    pub fog_density: f32,
    pub sky: SkyParams,
    pub water: WaterParams,
    /// Texture ids the sky / water need (cloud, sun, moon, water normal map,
    /// rainbow, halo).
    pub textures: [uuid::Uuid; 6],
    /// Sky reflection_probe_ambiance: minimum ambiance of every probe.
    pub probe_ambiance: f32,
}

fn srgb_to_linear(c: Vec3) -> Vec3 {
    let f = |x: f32| {
        let x = x.max(0.0);
        if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) }
    };
    Vec3::new(f(c.x), f(c.y), f(c.z))
}

/// LLPipeline::setupHWLights (pipeline.cpp) mSunDiffuse / mMoonDiffuse:
/// the sky's light color scaled down so its largest component is at most 1,
/// then clamped to [0, 1]. LLPipeline::bindDeferredShader hands these to the
/// deferred lighting (sunlight_color / moonlight_color), so objects never see
/// a light brighter than white, whatever the sky's sunlight_color.
pub fn normalized_light(c: Vec3) -> Vec3 {
    let max = c.max_element();
    let c = if max > 1.0 { c / max } else { c };
    c.clamp(Vec3::ZERO, Vec3::ONE)
}

/// Visible area and centroid of a circular emitter clipped by the sea horizon.
/// The billboard half-size is the tangent of its angular radius (body_disc).
fn visible_disc(direction: Vec3, radius: f32, dip: f32) -> (Vec3, f32) {
    let elevation = direction.z.clamp(-1.0, 1.0).asin();
    let above = elevation + dip;
    if above >= radius {
        return (direction, 1.0);
    }
    if above <= -radius {
        return (direction, 0.0);
    }
    // Unit circle segment above y = -h. Its first moment is 2/3 (1-h²)^1.5.
    // Use doubles to keep the centroid stable near the last visible sliver.
    let h = (above / radius) as f64;
    let chord = (1.0 - h * h).max(0.0).sqrt();
    let area = (-h).acos() + h * chord;
    let centroid = (2.0 / 3.0 * chord.powi(3) / area.max(f64::MIN_POSITIVE)).clamp(0.0, 1.0);
    let (z, horizontal) = (elevation + radius * centroid as f32).sin_cos();
    let d = (direction.truncate().normalize_or_zero() * horizontal).extend(z);
    (d, (area / std::f64::consts::PI) as f32)
}

fn linear_to_srgb(c: Vec3) -> Vec3 {
    let f = |x: f32| {
        if x <= 0.0031308 {
            12.92 * x
        } else {
            1.055 * x.powf(1.0 / 2.4) - 0.055
        }
    };
    Vec3::new(f(c.x), f(c.y), f(c.z))
}

/// Downward angle of the waterline, including the finite extent used by
/// the open-water mesh. Along a horizontal ray its apparent slope is
/// -h/t - k*t. It reaches its highest point at sqrt(h/k), or at the mesh edge.
fn horizon_dip(eye: Vec3, level: f32, k: f32, extent: f32, axis: Vec3) -> f32 {
    let h = (eye.z - level).max(0.0);
    if h == 0.0 {
        return 0.0;
    }
    let ray = axis.truncate().normalize_or_zero();
    let mut distance = f32::INFINITY;
    if extent > 0.0 && eye.truncate().abs().max_element() < extent {
        for (p, d) in [(eye.x, ray.x), (eye.y, ray.y)] {
            if d.abs() > 1e-6 {
                distance = distance.min((extent.copysign(d) - p) / d);
            }
        }
    }
    if k > 0.0 {
        distance = distance.min((h / k).sqrt());
    }
    if distance.is_finite() {
        (h / distance + k * distance).atan()
    } else {
        0.0
    }
}

fn celestial_light(sky: &SkyFrame, axis: Vec3, solar: bool, depth: Vec3, column: Vec3, dip: f32) -> CelestialLight {
    // Half the billboard height in body_disc. The analytic fallback sun's
    // coverage edge is dot(axis,ray)=0.99955.
    let scale = if solar { sky.sun_scale } else { sky.moon_scale };
    let radius = if solar && (sky.sun_id.is_nil() || scale <= 0.0) {
        0.99955_f32.acos()
    } else {
        ((1.0 + 0.2 * (1.0 - axis.z)) * if solar { 0.05 } else { 0.045 } * scale.max(0.0)).atan()
    };
    let (direction, area) = if radius > 0.0 {
        visible_disc(axis, radius, dip)
    } else {
        (axis, 0.0)
    };
    let power = if solar { 1.0 } else { sky.moon_brightness.max(0.0) * 0.25 };
    let rgb = normalized_light(sky.sunlight);
    // A finite optical column at grazing incidence. The lower endpoint
    // is applied to linear energy exactly once. At 18° recover .4's upper
    // sky calibration, interpolating the two calibrated endpoints.
    const LOW: f32 = 0.10452846;
    const HIGH: f32 = 0.30901699;
    let z = axis.z;
    let grazing = srgb_to_linear(rgb) * exp3(-depth / (z.clamp(0.0, LOW).powi(2) + 0.005).sqrt()) * power;
    let upper = exp3(-depth / z.max(HIGH)) * power;
    let upper_beam = srgb_to_linear(rgb * upper);
    let weight = smooth_interval(LOW, HIGH, z);
    let beam = grazing.lerp(upper_beam, weight);
    let clouds = 1.0 - sky.cloud_shadow.clamp(0.0, 1.0) * 0.35;
    let radiance = if tone_mapped(sky.probe_ambiance) {
        beam * 3.0
    } else {
        (grazing * 3.0).lerp(srgb_to_linear((sky.sunlight * upper * column).min(Vec3::splat(3.0))) * 15.0, weight) * clouds
    };
    CelestialLight {
        solar,
        axis,
        radius,
        beam,
        radiance,
        direction,
        area,
    }
}

fn smooth_interval(low: f32, high: f32, value: f32) -> f32 {
    let t = ((value - low) / (high - low)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn exp3(v: Vec3) -> Vec3 {
    Vec3::new(v.x.exp(), v.y.exp(), v.z.exp())
}

/// Number of local time of day presets (`Panels::time_of_day` 1..=5).
pub const TIME_OF_DAY_PRESETS: u8 = 5;

/// The presets in the order of the Legacy Viewer's World > Environment menu
/// (Sunrise, Midday, Midday (Legacy), Sunset, Midnight); their numbers stay
/// those saved in the settings.
pub const TIME_OF_DAY_ORDER: [u8; 5] = [1, 2, 5, 3, 4];

/// The library sky of a time of day preset (LLEnvironment::KNOWN_SKY_*,
/// llenvironment.cpp), which World > Environment applies with
/// setManualEnvironment(ENV_LOCAL, KNOWN_SKY_*): 1 sunrise, 2 midday,
/// 3 sunset, 4 midnight, 5 the legacy midday.
pub fn time_of_day_sky(preset: u8) -> Option<uuid::Uuid> {
    let id = match preset {
        1 => 0x01e41537_ff51_2f1f_8ef7_17e4df760bfb,
        2 => 0xc46226b4_0e43_5a56_9708_d27ca1df3292,
        3 => 0x084e26cd_a900_28e8_08d0_64a9de5c15e2,
        4 => 0x8a01b97a_cb20_c1ea_ac63_f7ea84ad0090,
        5 => 0x6c83e853_e7f8_cad7_8ee6_5f31c453721c,
        _ => return None,
    };
    Some(uuid::Uuid::from_u128(id))
}

/// Sun of a time of day preset for the built-in sky shown when its library
/// sky cannot be fetched (and in the offline demo): 1 sunrise, 2 and 5
/// noon, 3 sunset, 4 midnight (sun below the horizon, moon up).
pub fn time_of_day_sun(preset: u8) -> Vec3 {
    match preset {
        1 => Vec3::new(1.0, 0.15, 0.08).normalize(),
        3 => Vec3::new(-1.0, -0.15, 0.08).normalize(),
        4 => Vec3::new(-0.2, 0.3, -0.93).normalize(),
        _ => midday_sun(),
    }
}

/// A pleasant midday direction (SL default "Midday" has the sun high, slightly east).
pub fn midday_sun() -> Vec3 {
    Vec3::new(0.35, 0.25, 0.9).normalize()
}

/// The sky ambient lightened by the cloud shadow (calculateLightSettings
/// tmpAmbient).
fn sky_tmp_ambient(sky: &SkyFrame) -> Vec3 {
    sky.ambient + (Vec3::ONE - sky.ambient) * sky.cloud_shadow * 0.5
}

/// The volumetric clouds' inputs for a frame (Settings::volumetric_clouds);
/// None keeps the Legacy Viewer's flat layer. The pattern is anchored to the
/// grid: the camera's position is relative to its region, whose south-west
/// corner is the high half of the handle (x) and the low half (y), metres.
pub fn clouds_frame(
    on: bool,
    main_region: Option<aurora_net::RegionHandle>,
    texture_size: Option<(u32, u32)>,
    texture_revision: u64,
) -> Option<aurora_render::CloudsFrame> {
    on.then(|| aurora_render::CloudsFrame {
        region_origin: main_region.map_or([0.0; 2], |h| [(h >> 32) as f64, (h & 0xffff_ffff) as f64]),
        texture_size: texture_size.unwrap_or((0, 0)),
        texture_revision,
    })
}

/// Whether the colored sky ambient is on, the setting being `on`.
/// AURORA_COLORED_AMBIENT forces it for a launch: `0` off, `1` on, `alt` one
/// second each, for an A/B on a still scene.
pub fn colored_ambient_now(on: bool) -> bool {
    static MODE: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let mode = MODE.get_or_init(|| std::env::var("AURORA_COLORED_AMBIENT").ok().map(|v| v.trim().to_owned()));
    let secs = START.get_or_init(Instant::now).elapsed().as_secs();
    colored_ambient(mode.as_deref(), on, secs)
}

fn colored_ambient(mode: Option<&str>, on: bool, secs: u64) -> bool {
    match mode {
        Some("0") => false,
        Some("1") => true,
        Some("alt") => secs.is_multiple_of(2),
        _ => on,
    }
}

/// Whether a sky of this reflection probe ambiance is tone mapped: a classic
/// sky (ambiance 0) is not, whatever the tone mapper chosen (no_post in
/// LLPipeline::tonemap). Preferences grey the tone mapper choice then.
pub fn tone_mapped(probe_ambiance: f32) -> bool {
    probe_ambiance != 0.0
}

impl Environment {
    /// Environment for a region without (or before) its EEP settings: the
    /// default sky with the simulator's sun.
    #[cfg(test)]
    pub fn from_sun(sun_dir: Vec3, draw_distance: f32) -> Environment {
        Self::from_eep(
            &SkyFrame::with_sun(sun_dir),
            &WaterFrame::default(),
            glam::Vec2::ZERO,
            draw_distance,
        )
    }

    /// Lighting from an EEP sky frame. `cloud_scroll` is the accumulated
    /// cloud offset (LLEnvironment::mCloudScrollDelta).
    pub fn from_eep(sky: &SkyFrame, water: &WaterFrame, cloud_scroll: glam::Vec2, draw_distance: f32) -> Environment {
        Self::build(sky, water, cloud_scroll, draw_distance)
    }

    /// The experimental colored sky ambient (Settings::colored_sky_ambient):
    /// the first PBR release lit with the sky's ambient colour x
    /// RenderSkyAmbientScale 0.7, made linear (atmosphericsFuncs.glsl
    /// calcAtmosphericVarsLinear and settings.xml, tag
    /// Second_Life_Release#843866d-DRTVWR-559), where the Legacy Viewer now
    /// lights with the grey luminance of a softened ambient. The HDR skies
    /// take it in their hemisphere colours here; the shaders do the classic
    /// and linear ones (SkyParams::colored_ambient).
    pub fn with_colored_ambient(mut self, sky: &SkyFrame, on: bool) -> Environment {
        self.sky.colored_ambient = on;
        if on && tone_mapped(sky.probe_ambiance) {
            let amblit = srgb_to_linear(sky_tmp_ambient(sky).max(Vec3::ZERO) * 0.7);
            (self.zenith, self.horizon, self.ground) = (amblit, amblit, amblit);
        }
        self
    }

    /// Enhanced EEP lighting for a sea-level editor preview.
    pub fn with_eep_twilight(self, sky: &SkyFrame) -> Environment {
        self.with_eep_twilight_for_view(sky, Vec3::ZERO, 0.0, None, 0.0)
    }

    /// The main shadow cascades follow the brighter of two independently
    /// lit discs. Materials clip each disc at their own receiver height.
    pub fn with_eep_twilight_for_view(mut self, sky: &SkyFrame, eye: Vec3, water: f32, radius: Option<f32>, extent: f32) -> Environment {
        let sun = sky.sun_direction();
        let moon = sky.moon_direction();
        let depth = ((sky.blue_density + Vec3::splat(sky.haze_density * 0.25)) * (sky.density_multiplier * sky.max_y)).max(Vec3::ZERO);
        let column =
            exp3(-(sky.blue_density + Vec3::splat(sky.haze_density)).max(Vec3::ZERO) * (sky.density_multiplier * sky.max_y).max(0.0));
        let k = aurora_render::curvature::Curvature::new(eye, radius).inv_2r;
        let solar = celestial_light(sky, sun, true, depth, column, horizon_dip(eye, water, k, extent, sun));
        let lunar = celestial_light(sky, moon, false, depth, column, horizon_dip(eye, water, k, extent, moon));
        let luminance = Vec3::new(0.2126, 0.7152, 0.0722);
        let level = |s: &CelestialLight| s.area * s.beam.dot(luminance);
        let lunar_level = level(&lunar);
        self.sky.celestial = if level(&solar) >= lunar_level {
            [solar, lunar]
        } else {
            [lunar, solar]
        };
        let primary = self.sky.celestial[0];
        self.sun_dir = primary.direction;
        self.sun_visible = if level(&primary) > 0.0 { primary.area } else { 0.0 };
        self.sky.enhanced_eep = true;
        self.sky.moisture_level = sky.moisture_level * self.sun_visible;
        self.sky.ice_level = sky.ice_level * self.sun_visible;
        self.textures[4] = if self.sky.moisture_level > 0.0 {
            sky.rainbow_id
        } else {
            uuid::Uuid::nil()
        };
        self.textures[5] = if self.sky.ice_level > 0.0 { sky.halo_id } else { uuid::Uuid::nil() };
        self.sky.object_sunlight = linear_to_srgb(primary.beam * primary.area);
        self.sun_color = primary.radiance * primary.area;

        // At solar depression d, the Earth's shadow reaches R * (sec(d)-1)
        // above the observer. Use sin(d)^2 / (cos(d)*(1+cos(d))) to keep
        // precision at the horizon. A small longer-scale term softens late dusk.
        let depression_sine = (-sun.z).max(0.0);
        let cosine = (1.0 - depression_sine * depression_sine).max(0.0).sqrt().max(0.001);
        let shadow_height_km = 6370.0 * depression_sine * depression_sine / (cosine * (1.0 + cosine));
        let scatter = 0.9 * (-shadow_height_km / 8.0).exp() + 0.1 * (-shadow_height_km / 24.0).exp();
        let low_sun = 1.0 - smooth_interval(0.0, 0.208, sun.z);
        self.sky.clear_air = aurora_render::clear_air::ClearAir::from_eep(&self.sky, sky.sunlight, eye.z - water);
        let source = normalized_light(sky.sunlight);
        let solar_fill = linear_to_srgb(self.sky.clear_air.diffuse_sun() * 0.55) * low_sun;
        let fill = solar_fill + source * (0.14 * lunar_level * (1.0 - scatter));
        self.sky.light_norm = sun;
        self.sky.sunlight = sky.sunlight * scatter;
        self.sky.sun_moon_glow_factor = scatter;
        self.sky.ambient = sky.ambient + fill;
        let fill_linear = (srgb_to_linear(self.sky.ambient) - srgb_to_linear(sky.ambient)).max(Vec3::ZERO);
        self.zenith += fill_linear;
        self.horizon += fill_linear;
        self.ground += fill_linear * 0.5;

        // Preserve the EEP fog colour controls while removing its dependency on
        // which body owned the legacy light slot on either side of zero.
        let fog_light = self.sky.sunlight * exp3(-depth / sun.z.max(0.05)) * (1.0 - sky.cloud_shadow) + sky_tmp_ambient(sky) + fill;
        let tint = sky.blue_horizon * sky.blue_density + Vec3::splat(sky.haze_horizon * sky.haze_density);
        self.fog_color = srgb_to_linear((tint * fog_light).min(Vec3::splat(2.0)) * 2.0).min(Vec3::splat(4.0));
        self
    }

    fn build(sky: &SkyFrame, water: &WaterFrame, scroll: glam::Vec2, draw_distance: f32) -> Environment {
        let sun = sky.sun_direction();
        let moon = sky.moon_direction();
        let sun_up = sun.z >= 0.0;
        let moon_up = moon.z >= 0.0;
        let light = if sun_up {
            sun
        } else if moon_up {
            moon
        } else {
            Vec3::NEG_Z
        };
        // clamped light norm (LLEnvironment::getClampedLightNorm)
        let mut light_norm = light;
        if light_norm.z < -0.1 {
            light_norm.z = -0.1;
        }

        // calculateLightSettings
        let max_y = sky.max_y;
        let light_atten = (sky.blue_density + Vec3::splat(sky.haze_density * 0.25)) * sky.density_multiplier * max_y;
        let total_density = sky.blue_density + Vec3::splat(sky.haze_density);
        let transmittance = exp3(-total_density * (sky.density_multiplier * max_y));
        let limit = f32::EPSILON * 8.0;
        let mut lighty = light.z.abs();
        if lighty >= limit {
            lighty = 1.0 / lighty;
        }
        let lighty = lighty.max(limit);
        let sun_diffuse = sky.sunlight * exp3(-light_atten * lighty) * transmittance;
        let tmp_ambient = sky_tmp_ambient(sky);
        let moon_brightness = if moon_up { sky.moon_brightness } else { 0.001 };
        let moon_diffuse = sky.sunlight * exp3(-light_atten * lighty) * transmittance * moon_brightness;

        let day = ((sun.z + 0.08) / 0.3).clamp(0.0, 1.0);
        // objects: the moon shares the sun's color (getMoonlightColor), with
        // no 0.7 (atmosphericsFuncs.glsl); black with neither up
        let object_sunlight = if sun_up || moon_up {
            normalized_light(sky.sunlight)
        } else {
            Vec3::ZERO
        };
        let (sun_color, zenith, horizon, ground) = if tone_mapped(sky.probe_ambiance) {
            // A sky with a reflection probe ambiance lights surfaces as
            // softenLightF's non-classic branch (calcAtmosphericVarsLinear,
            // RenderHDRSkySunlightScale and RenderSkyAmbientScale 1): the
            // objects' light attenuated along the light, made linear, x 3 of
            // pbrBaseLight (shade_pbr divides the diffuse by PI as pbrPunctual
            // does); the sky ambient is amblit's grey luminance, what the
            // probes mix with by their ambiance. The automatic exposure makes
            // up for the absolute level, as in the Legacy Viewer.
            let sunlit = srgb_to_linear(object_sunlight * exp3(-light_atten / light_norm.z.max(1e-6)));
            let amblit = srgb_to_linear(tmp_ambient.max(Vec3::ZERO).powf(0.9) * 0.57);
            let grey = Vec3::splat(amblit.dot(Vec3::new(0.2126, 0.7152, 0.0722)));
            (sunlit * 3.0, grey, grey, grey)
        } else {
            // Absolute scale of the classic (sRGB-like) light colors without
            // tone mapping: the default noon sun normalised to a radiance of ~3.
            let sun_scale = 15.0;
            let diffuse = if sun_up { sun_diffuse } else { moon_diffuse * 0.6 };
            let sun_color = srgb_to_linear(diffuse.min(Vec3::splat(3.0))) * sun_scale * (1.0 - sky.cloud_shadow * 0.35);
            let amb = srgb_to_linear(tmp_ambient.min(Vec3::splat(3.0))) * 3.2;
            // tint the upper hemisphere with the sky's blue
            let tint = srgb_to_linear((sky.blue_horizon * sky.blue_density * 1.6).min(Vec3::splat(2.0)));
            // desaturated: the ambient comes from the whole sky, not just its blue
            let grey = (tint.x + tint.y + tint.z) / 3.0;
            let sky_tint = Vec3::splat(grey).lerp(tint, 0.45);
            let night_amb = Vec3::new(0.66, 0.66, 1.2) * 0.0125 * (1.0 - day);
            (
                sun_color,
                amb * 1.1 + sky_tint * 0.6 * day + night_amb,
                amb + sky_tint * 0.3 * day + night_amb,
                amb * 0.45 + night_amb * 0.5,
            )
        };
        let diffuse = if sun_up { sun_diffuse } else { moon_diffuse * 0.6 };

        // haze color and density (calcAtmosphericVars)
        let mut haze = sky.blue_horizon * sky.blue_density * (diffuse * (1.0 - sky.cloud_shadow) + tmp_ambient)
            + Vec3::splat(sky.haze_horizon * sky.haze_density) * (diffuse * (1.0 - sky.cloud_shadow) + tmp_ambient);
        haze = haze.min(Vec3::splat(2.0));
        let fog_color = srgb_to_linear(haze * 2.0).min(Vec3::splat(4.0));
        let total = (total_density.x + total_density.y + total_density.z) / 3.0;
        let sl_density = total * sky.density_multiplier * sky.distance_multiplier;
        let fog_density = sl_density.max(0.35 / draw_distance.max(32.0));

        let hdr_scale = if sky.probe_ambiance != 0.0 {
            sky.gamma.max(0.0).sqrt() * 2.0
        } else {
            1.0
        };
        let sky_params = SkyParams {
            clear_air: Default::default(),
            light_norm,
            // skyV.glsl: "magic 0.7 to match legacy color" for the moon
            sunlight: if sun_up { sky.sunlight } else { sky.sunlight * 0.7 },
            object_sunlight,
            gamma: sky.gamma,
            ambient: sky.ambient,
            blue_horizon: sky.blue_horizon,
            blue_density: sky.blue_density,
            haze_horizon: sky.haze_horizon,
            haze_density: sky.haze_density,
            density_multiplier: sky.density_multiplier,
            distance_multiplier: sky.distance_multiplier,
            max_y,
            glow: sky.glow,
            sun_moon_glow_factor: if sun_up {
                1.0
            } else if moon_up {
                sky.moon_brightness * 0.25
            } else {
                0.0
            },
            cloud_shadow: sky.cloud_shadow,
            cloud_color: sky.cloud_color,
            cloud_scale: sky.cloud_scale,
            cloud_variance: sky.cloud_variance,
            // SL-13084: the x scroll is negated (custom cloud textures are flipped)
            cloud_pos_density1: sky.cloud_pos_density1 + Vec3::new(-scroll.x, scroll.y, 0.0),
            cloud_pos_density2: sky.cloud_pos_density2,
            // LLSettingsSky::getDomeOffset / getDomeRadius return DOME_OFFSET
            // and DOME_RADIUS, never the sky's own values: a smaller dome moves
            // the haze glow (skyF's +50 m) below the sun, and the water then
            // reflects it away from the sun's glint.
            dome_offset: eep::LEGACY_DOME_OFFSET,
            dome_radius: eep::LEGACY_DOME_RADIUS,
            hdr_scale,
            classic: sky.can_auto_adjust,
            no_post: !tone_mapped(sky.probe_ambiance),
            colored_ambient: false,
            enhanced_eep: false,
            celestial: Default::default(),
            sun_dir: sun,
            moon_dir: moon,
            sun_scale: sky.sun_scale,
            moon_scale: sky.moon_scale,
            moon_brightness: sky.moon_brightness,
            star_brightness: sky.star_brightness,
            // slots are filled by the caller once the textures are resident
            cloud_texture: 0,
            sun_texture: 0,
            moon_texture: 0,
            // LLDrawPoolWLSky::renderSkyHazeDeferred: no rainbow nor halo
            // without a light to make them
            moisture_level: if sun_up || moon_up { sky.moisture_level } else { 0.0 },
            droplet_radius: sky.droplet_radius,
            ice_level: if sun_up || moon_up { sky.ice_level } else { 0.0 },
            rainbow_texture: 0,
            halo_texture: 0,
            // set by the caller from the preferences (world/night_sky.rs)
            stars: Default::default(),
            studio_aurora: [[0.0; 4]; 4],
        };
        let water_params = WaterParams {
            fog_color: water.fog_color,
            fog_density: water.fog_density,
            underwater_fog_mod: water.underwater_fog_mod,
            fresnel_scale: water.fresnel_scale,
            fresnel_offset: water.fresnel_offset,
            blur_multiplier: water.blur_multiplier,
            normal_scale: water.normal_scale,
            wave1: water.wave1,
            wave2: water.wave2,
            normal_texture: 0,
        };
        Environment {
            sun_dir: light,
            sun_color,
            sun_visible: day,
            zenith,
            horizon,
            ground,
            fog_color,
            fog_density,
            sky: sky_params,
            water: water_params,
            textures: [
                sky.cloud_id,
                sky.sun_id,
                sky.moon_id,
                water.normal_map,
                // fetched only while they show
                if sky_params.moisture_level > 0.0 {
                    sky.rainbow_id
                } else {
                    uuid::Uuid::nil()
                },
                if sky_params.ice_level > 0.0 {
                    sky.halo_id
                } else {
                    uuid::Uuid::nil()
                },
            ],
            probe_ambiance: sky.probe_ambiance,
        }
    }
}

/// Throttles the log line describing the interpolated sky: at most every
/// 30 s, or at once when the sky source changes (region, day cycle, altitude
/// track, time of day preset), identified by `key`.
#[derive(Debug, Default)]
pub struct SkyLog {
    last: Option<(Instant, u64)>,
}

impl SkyLog {
    pub const INTERVAL: Duration = Duration::from_secs(30);

    pub fn due(&mut self, now: Instant, key: u64) -> bool {
        let due = match self.last {
            Some((at, k)) => k != key || now.duration_since(at) >= Self::INTERVAL,
            None => true,
        };
        if due {
            self.last = Some((now, key));
        }
        due
    }
}

impl Environment {
    /// One line with what drives the lighting of this frame (for comparing
    /// with Firestorm on the grid).
    pub fn describe(&self, sky: &SkyFrame) -> String {
        let elevation = sky.sun_direction().z.clamp(-1.0, 1.0).asin().to_degrees();
        format!(
            concat!(
                "sky frame: classic {} probe ambiance {} gamma {} sun elevation {:.1} deg, ",
                "sunlight {:.3?} (objects {:.3?}), ambient {:.3?}, cloud shadow {:.3}, ",
                "haze {:.3} / {:.3}, density x {:.6}, distance x {:.3}, ",
                "sun texture {} x {:.2}, dome {} x {} (drawn {} x {})"
            ),
            sky.can_auto_adjust,
            sky.probe_ambiance,
            sky.gamma,
            elevation,
            sky.sunlight.to_array(),
            self.sky.object_sunlight.to_array(),
            sky.ambient.to_array(),
            sky.cloud_shadow,
            sky.haze_horizon,
            sky.haze_density,
            sky.density_multiplier,
            sky.distance_multiplier,
            sky.sun_id,
            sky.sun_scale,
            sky.dome_offset,
            sky.dome_radius,
            eep::LEGACY_DOME_OFFSET,
            eep::LEGACY_DOME_RADIUS,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clouds_follow_the_setting_and_the_grid() {
        assert_eq!(
            clouds_frame(false, Some(1), Some((256, 256)), 1),
            None,
            "Legacy: nothing is asked of the renderer"
        );
        let handle = (256_000u64 << 32) | 256_256;
        let c = clouds_frame(true, Some(handle), Some((512, 256)), 7).expect("on");
        assert_eq!(c.region_origin, [256_000.0, 256_256.0]);
        assert_eq!(c.texture_size, (512, 256));
        assert_eq!(c.texture_revision, 7);
        let none = clouds_frame(true, None, None, 0).expect("on");
        assert_eq!((none.region_origin, none.texture_size), ([0.0; 2], (0, 0)));
    }

    #[test]
    fn only_skies_with_probe_ambiance_are_tone_mapped() {
        assert!(!tone_mapped(0.0));
        assert!(tone_mapped(0.5));
        assert!(tone_mapped(1.0));
        // the frame says no_post exactly when the sky is not tone mapped
        let sun = Vec3::new(0.0, 0.3, 0.95);
        let classic = Environment::from_sun(sun, 96.0);
        assert!(classic.sky.no_post);
        let hdr = SkyFrame {
            probe_ambiance: 0.6,
            ..SkyFrame::with_sun(sun)
        };
        let hdr = Environment::from_eep(&hdr, &WaterFrame::default(), glam::Vec2::ZERO, 96.0);
        assert!(!hdr.sky.no_post);
    }

    /// A sky with a probe ambiance lights surfaces as softenLightF's
    /// non-classic branch: the normalized sunlight attenuated along the light
    /// (calcAtmosphericVars), linear, x 3, and a grey ambient; a classic sky
    /// keeps its own scale.
    #[test]
    fn probe_ambiance_skies_light_as_the_legacy_linear_branch() {
        let sun = Vec3::new(0.3, 0.2, 0.88).normalize();
        let sky = SkyFrame {
            probe_ambiance: 1.0,
            can_auto_adjust: false,
            sunlight: Vec3::new(1.741, 1.741, 1.929),
            ambient: Vec3::ZERO,
            cloud_shadow: 0.54,
            ..SkyFrame::with_sun(sun)
        };
        let env = Environment::from_eep(&sky, &WaterFrame::default(), glam::Vec2::ZERO, 96.0);
        let atten = (sky.blue_density + Vec3::splat(sky.haze_density * 0.25)) * sky.density_multiplier * sky.max_y;
        let sunlit = normalized_light(sky.sunlight) * exp3(-atten / env.sky.light_norm.z);
        let expected = srgb_to_linear(sunlit) * 3.0;
        assert!((env.sun_color - expected).length() < 1e-5, "{:?} vs {expected:?}", env.sun_color);
        // amblit: pow(ambient + cloud shadow / 2, 0.9) x 0.57, its luminance
        let amblit = srgb_to_linear(Vec3::splat(0.27f32.powf(0.9) * 0.57)).x;
        for c in [env.zenith, env.horizon, env.ground] {
            assert!((c - Vec3::splat(amblit)).abs().max_element() < 1e-5, "{c:?}");
        }
        // the same sky without probe ambiance
        let classic = SkyFrame {
            probe_ambiance: 0.0,
            can_auto_adjust: true,
            ..sky
        };
        let classic = Environment::from_eep(&classic, &WaterFrame::default(), glam::Vec2::ZERO, 96.0);
        assert!(classic.sun_color.max_element() > 2.0 * env.sun_color.max_element());
        assert!(classic.zenith.z > classic.zenith.x, "{:?}", classic.zenith);
    }

    fn twilight_sky(sun_degrees: f32, moon_degrees: f32, hdr: bool) -> SkyFrame {
        // Different azimuths exercise the shadow handoff, not just the signs of z.
        SkyFrame {
            sun_rotation: glam::Quat::from_rotation_y(-sun_degrees.to_radians()),
            moon_rotation: glam::Quat::from_rotation_z(1.7) * glam::Quat::from_rotation_y(-moon_degrees.to_radians()),
            probe_ambiance: if hdr { 1.0 } else { 0.0 },
            can_auto_adjust: !hdr,
            ..SkyFrame::default()
        }
    }

    fn enhanced(s: &SkyFrame) -> Environment {
        Environment::from_eep(s, &WaterFrame::default(), glam::Vec2::ZERO, 96.0).with_eep_twilight(s)
    }

    #[test]
    fn enhanced_eep_twilight_preserves_atmosphere_when_both_disks_have_set() {
        for hdr in [false, true] {
            let dusk = enhanced(&twilight_sky(-3.0, -30.0, hdr));
            let dark = enhanced(&twilight_sky(-30.0, -30.0, hdr));
            assert!(dusk.sky.enhanced_eep && !Environment::from_sun(Vec3::Z, 96.0).sky.enhanced_eep);
            assert_eq!(dusk.sun_color, Vec3::ZERO);
            assert_eq!(dark.sun_color, Vec3::ZERO);
            assert!(dusk.sky.light_norm.abs_diff_eq(dusk.sky.sun_dir, 1e-6));
            assert!(dusk.sky.sunlight.max_element() > 0.05 && dark.sky.sunlight.max_element() < 1e-7);
            assert!(dusk.zenith.max_element() > dark.zenith.max_element());
        }
    }

    #[test]
    fn enhanced_eep_horizon_changes_continuously_with_a_daytime_moon() {
        for hdr in [false, true] {
            let before = enhanced(&twilight_sky(0.0001, 35.0, hdr));
            let after = enhanced(&twilight_sky(-0.0001, 35.0, hdr));
            assert!(before.sun_dir.abs_diff_eq(after.sun_dir, 1e-5));
            for (a, b) in [
                (before.sky.sunlight, after.sky.sunlight),
                (before.sky.ambient, after.sky.ambient),
                (before.zenith, after.zenith),
                (before.sun_color, after.sun_color),
                (before.fog_color, after.fog_color),
            ] {
                assert!(a.is_finite() && a.abs_diff_eq(b, 1e-3), "{a:?} vs {b:?}");
            }
        }
    }

    #[test]
    fn enhanced_eep_midday_direct_matches_the_original_and_zero_light_stays_dark() {
        for hdr in [false, true] {
            let s = twilight_sky(48.0, -48.0, hdr);
            let stock = Environment::from_eep(&s, &WaterFrame::default(), glam::Vec2::ZERO, 96.0);
            let noon = enhanced(&s);
            assert!(stock.sun_color.abs_diff_eq(noon.sun_color, 1e-4));
            assert!(stock.zenith.abs_diff_eq(noon.zenith, 1e-5));
            let night = twilight_sky(-30.0, 45.0, hdr);
            let moon = enhanced(&night);
            assert!(moon.sun_dir.abs_diff_eq(night.moon_direction(), 1e-5) && moon.sun_color.max_element() > 0.0);
            let moonless = enhanced(&SkyFrame {
                moon_brightness: 0.0,
                ..night
            });
            assert_eq!(moonless.sun_color, Vec3::ZERO);
            let black = enhanced(&SkyFrame { sunlight: Vec3::ZERO, ..s });
            assert_eq!(black.sun_color, Vec3::ZERO);
            assert_eq!(black.sky.sunlight, Vec3::ZERO);
        }
    }

    #[test]
    fn both_visible_emitters_keep_their_beams_and_real_shadow_directions() {
        for hdr in [false, true] {
            let sky = twilight_sky(2.0, 2.0, hdr);
            let env = enhanced(&sky);
            let [sun, moon] = env.sky.celestial;
            assert!(sun.axis.abs_diff_eq(sky.sun_direction(), 1e-5));
            assert!(moon.axis.abs_diff_eq(sky.moon_direction(), 1e-5));
            for body in [sun, moon] {
                assert!(body.area > 0.8 && body.radiance.max_element() > 0.001);
                assert!(body.direction.z > 0.0 && body.direction.dot(body.axis) > 0.999);
            }
            let balanced = SkyFrame {
                moon_brightness: 4.0,
                ..sky
            };
            let env = enhanced(&balanced);
            let [a, b] = env.sky.celestial;
            assert!(a.beam.abs_diff_eq(b.beam, 1e-5));
            assert!(env.sun_color.max_element() > 0.01 && b.radiance.max_element() > 0.01);
        }
    }

    #[test]
    fn discs_clip_at_the_receivers_horizon() {
        let radius = 1.0_f32.to_radians();
        let (center, area) = visible_disc(Vec3::X, radius, 0.0);
        assert!((area - 0.5).abs() < 1e-6 && center.z > 0.0);
        let below = glam::Quat::from_rotation_y(radius * 1.5) * Vec3::X;
        assert_eq!(visible_disc(below, radius, 0.0).1, 0.0);
        assert!(visible_disc(below, radius, radius).1 > 0.0);
        assert_eq!(horizon_dip(Vec3::Z, 0.0, 0.0, 0.0, Vec3::X), 0.0);
        let height = 100.0;
        let k = 0.5 / 6_371_000.0;
        let dip = horizon_dip(Vec3::Z * height, 0.0, k, 1e6, Vec3::X);
        assert!((dip.tan() - (4.0 * height * k).sqrt()).abs() < 1e-7);
    }

    #[test]
    fn day_and_night() {
        let noon = Environment::from_sun(Vec3::new(0.0, 0.3, 0.95), 96.0);
        assert!(noon.sun_visible > 0.99);
        assert!(noon.sun_color.max_element() > 0.5, "{:?}", noon.sun_color);
        assert!(noon.zenith.is_finite() && noon.fog_color.is_finite());
        let night = Environment::from_sun(Vec3::new(0.0, 0.3, -0.95), 96.0);
        assert!(night.sun_visible < 0.01);
        assert!(night.sun_color.max_element() < noon.sun_color.max_element());
        // the moon (opposite the sun) lights the night
        assert!(night.sun_dir.z > 0.0);
        // objects are lit by the moon with the sun's normalized color
        assert_eq!(night.sky.object_sunlight, noon.sky.object_sunlight);
    }

    /// LLDrawPoolWLSky: no rainbow nor halo without a light; their textures
    /// are only wanted while they show.
    #[test]
    fn rainbow_and_halo_need_a_light() {
        let wet = |sun: Vec3, moon: Vec3| {
            let sky = SkyFrame {
                moisture_level: 0.8,
                ice_level: 0.6,
                moon_rotation: glam::Quat::from_rotation_arc(Vec3::X, moon),
                ..SkyFrame::with_sun(sun)
            };
            Environment::from_eep(&sky, &WaterFrame::default(), glam::Vec2::ZERO, 96.0)
        };
        let day = wet(Vec3::new(0.0, 0.3, 0.95), Vec3::new(0.0, -0.3, -0.95));
        assert_eq!((day.sky.moisture_level, day.sky.ice_level), (0.8, 0.6));
        assert!(!day.textures[4].is_nil() && !day.textures[5].is_nil());
        let dark = wet(Vec3::new(0.0, 0.3, -0.95), Vec3::new(0.0, -0.3, -0.95));
        assert_eq!((dark.sky.moisture_level, dark.sky.ice_level), (0.0, 0.0));
        assert!(dark.textures[4].is_nil() && dark.textures[5].is_nil());
        let dry = Environment::from_sun(Vec3::new(0.0, 0.3, 0.95), 96.0);
        assert!(dry.textures[4].is_nil() && dry.textures[5].is_nil());
    }

    #[test]
    fn sky_log_throttle() {
        let mut log = SkyLog::default();
        let t0 = Instant::now();
        assert!(log.due(t0, 1));
        assert!(!log.due(t0 + Duration::from_secs(10), 1));
        // a new sky source logs at once
        assert!(log.due(t0 + Duration::from_secs(11), 2));
        assert!(!log.due(t0 + Duration::from_secs(40), 2));
        assert!(log.due(t0 + Duration::from_secs(41), 2));
    }

    #[test]
    fn object_light_is_normalized() {
        // EEP skies often carry sunlight_color above 1 (legacy x 3 scale)
        let n = normalized_light(Vec3::new(2.25, 2.4, 3.0));
        assert!((n - Vec3::new(0.75, 0.8, 1.0)).length() < 1e-6, "{n:?}");
        let dim = Vec3::new(0.7342, 0.7815, 0.8999);
        assert_eq!(normalized_light(dim), dim);
        assert_eq!(normalized_light(Vec3::new(-0.5, 0.2, 0.3)), Vec3::new(0.0, 0.2, 0.3));
    }

    #[test]
    fn colored_ambient_follows_the_setting_unless_forced_and_lights_hdr_skies_in_color() {
        assert!(!colored_ambient(None, false, 0));
        assert!(colored_ambient(None, true, 1));
        assert!(!colored_ambient(Some("0"), true, 0));
        assert!(colored_ambient(Some("1"), false, 1));
        assert!(colored_ambient(Some("alt"), false, 4));
        assert!(!colored_ambient(Some("alt"), true, 5));
        // a warm HDR sky: the ambient x 0.7 made linear, its tint kept
        let sky = SkyFrame {
            probe_ambiance: 1.0,
            ambient: Vec3::new(0.9, 0.6, 0.5),
            cloud_shadow: 0.0,
            ..SkyFrame::with_sun(midday_sun())
        };
        let grey = Environment::from_eep(&sky, &WaterFrame::default(), glam::Vec2::ZERO, 96.0);
        let colored = grey.with_colored_ambient(&sky, true);
        let expected = srgb_to_linear(Vec3::new(0.9, 0.6, 0.5) * 0.7);
        for c in [colored.zenith, colored.horizon, colored.ground] {
            assert!((c - expected).length() < 1e-5, "{c:?}");
        }
        assert!(colored.sky.colored_ambient);
        assert!(colored.zenith.x > colored.zenith.z && grey.zenith.x == grey.zenith.z);
        // off: unchanged
        let off = grey.with_colored_ambient(&sky, false);
        assert_eq!(off.zenith, grey.zenith);
        // classic and linear skies: the shaders take it, the hemisphere
        // colours (their IBL fallback, the water) stay as they are
        for (can_auto_adjust, probe_ambiance) in [(true, 0.0), (false, 0.0)] {
            let sky = SkyFrame {
                can_auto_adjust,
                probe_ambiance,
                ..sky
            };
            let plain = Environment::from_eep(&sky, &WaterFrame::default(), glam::Vec2::ZERO, 96.0);
            let colored = plain.with_colored_ambient(&sky, true);
            assert!(colored.sky.colored_ambient);
            assert_eq!(
                (colored.zenith, colored.horizon, colored.ground),
                (plain.zenith, plain.horizon, plain.ground)
            );
        }
    }
}

//! Compact, solar-relative sky-view table for Enhanced EEP. Optical depths are
//! fitted from the authored vertical Windlight column. Molecular and aerosol
//! densities fall off independently in a spherical Earth atmosphere. Only the
//! broad scattered light is tabulated: the two finite emitters stay separate.
//! The lookup coordinate concentrates elevations at the horizon. Phase functions
//! are applied *after* filtering so a narrow forward lobe is not spread over a cell.
use crate::SkyParams;
use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use std::cell::RefCell;

const RADIUS_KM: f32 = 6371.0;
const TOP_KM: f32 = 80.0;
const MOLECULAR_KM: f32 = 8.0;
const AEROSOL_KM: f32 = 1.2;
const SEGMENTS: usize = 16;

#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
#[repr(C)]
pub struct ClearAir {
    /// Five solar-relative samples of molecular light, five of aerosol light,
    /// one omnidirectional response to authored ambient, per elevation.
    pub samples: [[[f32; 4]; 11]; 9],
    /// Incident solar colour in linear space. w marks an initialized table.
    pub source: [f32; 4],
}

#[derive(Clone, Copy, PartialEq)]
struct Column {
    molecular: Vec3,
    aerosol: f32,
    sun_z: f32,
    height: f32,
}

/// Retain a reference column through sub-pixel orbital and camera changes.
/// Optical coefficients are compared to the last calculation, so tiny changes
/// accumulate normally even when the region clock advances very slowly.
impl Column {
    fn near(self, other: Self) -> bool {
        self.molecular.cmpeq(Vec3::ZERO) == other.molecular.cmpeq(Vec3::ZERO)
            && (self.aerosol == 0.0) == (other.aerosol == 0.0)
            && self.molecular.abs_diff_eq(other.molecular, 0.00002)
            && (self.aerosol - other.aerosol).abs() <= 0.00002
            && (self.sun_z - other.sun_z).abs() <= 0.00008
            && (self.height - other.height).abs() <= 0.002
    }
}

/// Approximate the integral of an exponential atmosphere along an upward
/// ray in units of scale heights. Exact at radial incidence and at grazing
/// incidence to first order in H/R. Below the local tangent use the symmetry
/// of the slant column around the ray's closest approach to the planet.
fn solar_column(mu: f32, height: f32, scale: f32) -> f32 {
    let r = RADIUS_KM + height;
    let sin2 = (1.0 - mu * mu).max(0.);
    let density = (-height / scale).exp();
    let half = 0.5 * mu.abs();
    let up = density / (half + (half * half + (2.0 / std::f32::consts::PI) * scale / r * sin2).sqrt());
    if mu >= 0.0 {
        return up;
    }
    let tangent = sin2.sqrt();
    let tangent_height = (height - r * mu * mu / (1.0 + tangent)).max(0.0);
    2.0 * (-tangent_height / scale).exp() * (std::f32::consts::FRAC_PI_2 * (RADIUS_KM + tangent_height) / scale).sqrt() - up
}

fn linear(c: Vec3) -> Vec3 {
    let c = c.clamp(Vec3::ZERO, Vec3::splat(8.0));
    let f = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    Vec3::new(f(c.x), f(c.y), f(c.z))
}

impl Column {
    fn integrate(self) -> ClearAir {
        let mut out = ClearAir::default();
        let tau = self.molecular + Vec3::splat(self.aerosol);
        let first_scatter = Vec3::ONE - (-tau * 5.0).exp();
        let r = RADIUS_KM + self.height;
        let dz = TOP_KM - self.height;
        let shell = dz * (2.0 * r + dz);
        let sun_xy = (1.0 - self.sun_z * self.sun_z).max(0.0).sqrt();
        for (row_index, row) in out.samples.iter_mut().enumerate() {
            let z = (row_index as f32 / 8.0).powi(2);
            let xy = (1.0 - z * z).sqrt();
            let path = shell / ((r * r * z * z + shell).sqrt() + r * z);
            let mut through = Vec3::ONE;
            let mut start = 0.;
            let mut ambient_mol = Vec3::ZERO;
            let mut ambient_aer = Vec3::ZERO;
            for segment in 1..=SEGMENTS {
                // Quadratic intervals resolve the dense air near a low camera.
                let end = path * (segment as f32 / SEGMENTS as f32).powi(2);
                let mid = 0.5 * (start + end);
                let radial_delta = mid * (2.0 * r * z + mid);
                let local_r = (r * r + radial_delta).sqrt();
                let h = self.height + radial_delta / (local_r + r);
                let mol = self.molecular * ((-h / MOLECULAR_KM).exp() / MOLECULAR_KM);
                let aer = self.aerosol * ((-h / AEROSOL_KM).exp() / AEROSOL_KM);
                let beta = mol + Vec3::splat(aer);
                let segment_transmission = (-beta * (end - start)).exp();
                let integral = through * (Vec3::ONE - segment_transmission) / beta.max(Vec3::splat(1e-12));
                let ray = mol * integral;
                let dust = aer * integral;
                ambient_mol += ray;
                ambient_aer += dust;
                let dip_sine = (h * (2.0 * RADIUS_KM + h)).sqrt() / local_r;
                for az in 0..5 {
                    let cos_az = az as f32 * 0.5 - 1.0;
                    let cos_scatter = z * self.sun_z + xy * sun_xy * cos_az;
                    let mu = ((r * self.sun_z + mid * cos_scatter) / local_r).clamp(-1., 1.);
                    let limb = ((mu + dip_sine) / 0.0093 + 0.5).clamp(0., 1.);
                    // A finite solar disc entering the planet's shadow. This
                    // is illumination of the air sample, not the surface disc.
                    let visible = limb * limb * (3.0 - 2.0 * limb);
                    if visible > 0.0 {
                        let depth = self.molecular * solar_column(mu, h, MOLECULAR_KM)
                            + Vec3::splat(self.aerosol * solar_column(mu, h, AEROSOL_KM));
                        let sunlight = (-depth.max(Vec3::ZERO)).exp() * visible;
                        let mut m = Vec3::from_slice(&row[az]);
                        let mut a = Vec3::from_slice(&row[az + 5]);
                        m += sunlight * ray;
                        a += sunlight * dust;
                        row[az] = m.extend(0.).to_array();
                        row[az + 5] = a.extend(0.).to_array();
                    }
                }
                through *= segment_transmission;
                start = end;
            }
            // Diffuse return from a neighbouring sunlit column. A singly
            // scattered sky alone goes dark too early in civil twilight. In
            // the two-leg approximation each leg spans half the solar
            // depression: h = R (sec(d/2)-1). The illuminated molecular
            // column therefore decays with actual shadow height. The first
            // leg scatters and reddens the authored sunlight; the second
            // uses the same integrated directional density as this sky row.
            let source_shell = 0.5 * MOLECULAR_KM * (2.0 * r + 0.5 * MOLECULAR_KM);
            let distance = source_shell / ((r * r * z * z + source_shell).sqrt() + r * z);
            for az in 0..5 {
                let cos_az = az as f32 * 0.5 - 1.0;
                let toward = z * self.sun_z + xy * sun_xy * cos_az;
                let local_mu = ((r * self.sun_z + distance * toward) / (r + 0.5 * MOLECULAR_KM)).clamp(-1., 1.);
                let depression = (-local_mu).max(0.);
                let cos_d = (1.0 - depression * depression).max(0.).sqrt();
                let half_cos = ((1.0 + cos_d) * 0.5).sqrt();
                let shadow_km = RADIUS_KM * depression * depression / (2.0 * (1.0 + cos_d) * half_cos * (1.0 + half_cos));
                let lit = (-(shadow_km - self.height).max(0.) / MOLECULAR_KM).exp();
                let indirect = first_scatter * (-tau / (local_mu.max(0.) + 0.09)).exp() * lit;
                let ray = Vec3::from_slice(&row[az]) + indirect * ambient_mol;
                let dust = Vec3::from_slice(&row[az + 5]) + indirect * ambient_aer;
                row[az] = ray.extend(0.).to_array();
                row[az + 5] = dust.extend(0.).to_array();
            }
            // These directional responses are independent of Sun azimuth and
            // light colour. Pack them into the otherwise unused alpha channels.
            for c in 0..3 {
                row[c][3] = ambient_mol[c];
                row[c + 5][3] = ambient_aer[c];
            }
        }
        out
    }
}

thread_local! {
    static COLUMN_CACHE: RefCell<Option<(Column,ClearAir)>> = const { RefCell::new(None) };
}

impl ClearAir {
    pub fn from_eep(sky: &SkyParams, sunlight: Vec3, eye_metres: f32) -> Self {
        let depth = (sky.density_multiplier * sky.max_y).max(0.0);
        let col = Column {
            molecular: (sky.blue_density * depth).clamp(Vec3::ZERO, Vec3::splat(32.)),
            // The native haze slider measures a broad Windlight mixture.
            // Map its default to a clear-air aerosol optical depth near 0.024.
            aerosol: (0.12 * sky.haze_density * depth).clamp(0., 32.),
            sun_z: sky.sun_dir.z.clamp(-1., 1.),
            height: (eye_metres * 0.001).clamp(0., TOP_KM - 0.01),
        };
        let mut result = COLUMN_CACHE.with_borrow_mut(|cache| {
            if let Some((key, table)) = cache
                && key.near(col)
            {
                return *table;
            }
            let table = col.integrate();
            *cache = Some((col, table));
            table
        });
        // EEP tints are in the viewer's display-like space. Grade the optical
        // components once; fog and the visible sky then both operate in linear RGB.
        let blue = linear(sky.blue_horizon * 1.35);
        let mist = linear(Vec3::splat(sky.haze_horizon * 3.2));
        for row in &mut result.samples {
            let ambient_mol = Vec3::new(row[0][3], row[1][3], row[2][3]);
            let ambient_aer = Vec3::new(row[5][3], row[6][3], row[7][3]);
            row[10] = (blue * ambient_mol + mist * ambient_aer).extend(0.).to_array();
            for i in 0..5 {
                row[i] = (Vec3::from_slice(&row[i]) * blue).extend(0.).to_array();
                row[i + 5] = (Vec3::from_slice(&row[i + 5]) * mist).extend(0.).to_array();
            }
        }
        result.source = (linear(sunlight) * (1.0 - 0.45 * sky.cloud_shadow.clamp(0., 1.)))
            .extend(1.)
            .to_array();
        result
    }

    /// Broad solar hemispherical irradiance / pi. Midpoints are stratified
    /// by projected solid angle (cosine-weighted elevation); azimuths follow
    /// the tabulated profile. The narrow artistic solar glow is excluded.
    pub fn diffuse_sun(&self) -> Vec3 {
        let mut sum = Vec3::ZERO;
        for (row_index, row) in self.samples.windows(2).enumerate() {
            let z0 = (row_index as f32 / 8.).powi(2);
            let z1 = ((row_index + 1) as f32 / 8.).powi(2);
            let weight = (z1 * z1 - z0 * z0) * 0.5;
            for sample in row {
                // Trapezoid on azimuth; cosine bins lie at 180,120,90,60,0 degrees.
                for (i, w) in [1. / 6., 1. / 4., 1. / 6., 1. / 4., 1. / 6.].into_iter().enumerate() {
                    sum += (Vec3::from_slice(&sample[i]) + Vec3::from_slice(&sample[i + 5])) * weight * w;
                }
            }
        }
        sum * Vec3::from_slice(&self.source)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stock(degrees: f32) -> SkyParams {
        let (z, x) = degrees.to_radians().sin_cos();
        SkyParams {
            sun_dir: Vec3::new(x, 0.0, z),
            cloud_shadow: 0.0,
            ..Default::default()
        }
    }

    /// Evaluate an exact table location with the same solar phase convention
    /// as the GPU. At these directions there is no interpolation ambiguity.
    fn solar_sample(sky: &SkyParams, row: usize, az: usize) -> Vec3 {
        let lut = ClearAir::from_eep(sky, sky.sunlight, 2.0);
        let z = (row as f32 / 8.0).powi(2);
        let mu = sky.sun_dir.z * z + sky.sun_dir.x * (1.0 - z * z).sqrt() * (az as f32 * 0.5 - 1.0);
        let molecular_phase = 0.75 * (1.0 + mu * mu);
        let glow = ((1.0 - mu) * sky.glow.x).max(0.001).powf(sky.glow.z);
        let aerosol_phase = 0.40 + 0.75 * glow.min(12.);
        (Vec3::from_slice(&lut.samples[row][az]) * molecular_phase + Vec3::from_slice(&lut.samples[row][az + 5]) * aerosol_phase)
            * Vec3::from_slice(&lut.source)
    }

    #[test]
    fn stock_twilight_has_a_warm_solar_horizon_and_a_blue_upper_sky() {
        let sky = stock(2.);
        let facing = solar_sample(&sky, 0, 4);
        let away = solar_sample(&sky, 0, 0);
        let zenith = solar_sample(&sky, 8, 2);
        assert!(facing.x > 1.4 * facing.z && facing.x > 3.0 * away.x);
        assert!(zenith.z > 2.0 * zenith.x);
        let civil = solar_sample(&stock(-6.), 0, 4);
        let nautical = solar_sample(&stock(-12.), 0, 4);
        let night = solar_sample(&stock(-18.), 0, 4);
        assert!(civil.x > 0.02 && civil.x > 5.0 * nautical.x && nautical.x > 5.0 * night.x);
        assert!(solar_sample(&stock(-0.01), 0, 4).abs_diff_eq(solar_sample(&stock(0.01), 0, 4), 0.01));
    }

    #[test]
    fn raw_eep_controls_and_zero_extinction_survive_the_cached_grade() {
        let mut sky = stock(0.);
        let at_ground = ClearAir::from_eep(&sky, sky.sunlight, 0.);
        let high = ClearAir::from_eep(&sky, sky.sunlight, 2000.);
        assert!(at_ground.diffuse_sun().max_element() > 0.);
        assert!(!at_ground.diffuse_sun().abs_diff_eq(high.diffuse_sun(), 0.001));
        let off = ClearAir::from_eep(&sky, Vec3::ZERO, 0.);
        assert_eq!(off.diffuse_sun(), Vec3::ZERO);
        sky.blue_horizon = Vec3::new(0.0, 0.9, 0.05);
        sky.haze_horizon = 0.0;
        let tint = solar_sample(&sky, 0, 4);
        assert_eq!(tint.x, 0.0);
        assert!(tint.y > 10.0 * tint.z);
        sky.density_multiplier = 1e-9;
        let _ = ClearAir::from_eep(&sky, sky.sunlight, 0.);
        sky.density_multiplier = 0.;
        let vacuum = ClearAir::from_eep(&sky, sky.sunlight, 0.);
        assert!(vacuum.samples.iter().flatten().all(|v| *v == [0.; 4]));
    }
}

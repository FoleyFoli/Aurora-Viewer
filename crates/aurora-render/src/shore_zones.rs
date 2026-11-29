//! Client-local, bounded modifiers of the incoming shore wave. They use the
//! spare metadata row of the shore chart so all water passes see the same zones.
use glam::Vec2;

pub const LIMIT: usize = 8;
pub const TEXELS: usize = 1 + 3 * LIMIT;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Zone {
    pub center: Vec2,
    pub half_size: Vec2, // along the crest, across the coast
    pub travel: Vec2,
    pub gain: f32,
    pub spill: f32,
    pub level: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Zones {
    len: usize,
    entries: [Zone; LIMIT],
}

impl Zones {
    pub fn push(&mut self, zone: Zone) {
        if self.len < LIMIT {
            self.entries[self.len] = zone;
            self.len += 1;
        }
    }

    pub(crate) fn header(&self) -> [[f32; 4]; TEXELS] {
        let mut data = [[0.; 4]; TEXELS];
        data[0][0] = self.len as f32;
        for (pixels, z) in data[1..].chunks_exact_mut(3).zip(&self.entries[..self.len]) {
            pixels[0] = [z.center.x, z.center.y, z.half_size.x, z.half_size.y];
            pixels[1] = [z.travel.x, z.travel.y, z.gain, z.spill];
            pixels[2][0] = z.level;
        }
        data
    }

    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

fn mask(distance: f32, half: f32) -> f32 {
    let t = ((half - distance.abs()) / (0.30 * half).max(0.5)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

/// Mirrors shore_zone_sample() in shoreward_wave.wgsl. Shift is the change
/// in the path distance that defines the wave phase, in world metres.
pub(crate) fn sample(zones: &Zones, p: Vec2, level: f32, distance: f32) -> (f32, f32, f32) {
    let (mut gain, mut shift, mut spill) = (1., 0., 0.);
    for z in &zones.entries[..zones.len] {
        if z.level != level {
            continue;
        }
        let rel = p - z.center;
        let way = rel.dot(z.travel);
        let weight = mask(way, z.half_size.y) * mask(rel.dot(z.travel.perp()), z.half_size.x);
        // A continuous bounded rotation of the existing wavefront about the
        // marker. Saturation prevents a wide box from inserting a new crest train.
        let offset = -way - distance;
        let path = offset / (1. + offset.abs() / 6.);
        gain += (z.gain - gain) * weight;
        shift += (path - shift) * weight;
        spill += (z.spill - spill) * weight;
    }
    (gain, shift, spill)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_surf_zones_follow_plane_soft_edges_rebase_and_precedence() {
        let mut zones = Zones::default();
        let zone = Zone {
            center: Vec2::new(10., 20.),
            half_size: Vec2::new(20., 10.),
            travel: Vec2::X,
            gain: 2.,
            spill: 0.8,
            level: 20.,
        };
        zones.push(zone);
        let p = zone.center;
        assert_eq!(sample(&zones, p, 20., 0.), (2., 0., 0.8));
        assert_eq!(sample(&zones, p, 21., 0.), (1., 0., 0.));
        assert_eq!(sample(&zones, p + Vec2::X * 10., 20., -10.), (1., 0., 0.));
        let edge = sample(&zones, p + Vec2::X * 8.5, 20., -8.5);
        assert_eq!(edge, (1.5, 0., 0.4));
        let shift = Vec2::new(256., -256.);
        let mut moved = Zones::default();
        moved.push(Zone {
            center: zone.center - shift,
            ..zone
        });
        assert_eq!(
            sample(&zones, p + Vec2::new(3., 5.), 20., -1.),
            sample(&moved, p - shift + Vec2::new(3., 5.), 20., -1.)
        );
        zones.push(Zone {
            gain: 0.,
            spill: 0.,
            ..zone
        });
        assert_eq!(sample(&zones, p, 20., 0.), (0., 0., 0.));
    }
}

#[cfg(test)]
#[path = "shore_zone_gpu_tests.rs"]
mod gpu_tests;

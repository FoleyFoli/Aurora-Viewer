//! Asset Placement targets a physical sheet of glass throughout its blend.
//! Only a rendered mask has holes. Compare its texture alpha × face alpha
//! with the very cutoff and sidedness the renderer assigned the draw.
use super::*;
use std::sync::OnceLock;

// A CPU contact samples the current world ray, without reading a GPU frame.
// Keep alpha only for recently intersected mask textures; the ordinary scene
// pays neither decode work nor extra storage for the placement tool.
const MASK_SIDE: u32 = 1024;
const MASKS: usize = 8;
const JOBS: usize = 2;

#[derive(Debug)]
struct AlphaImage {
    size: [u32; 2],
    alpha: Vec<u8>,
}

impl AlphaImage {
    fn from_image(image: &aurora_render::preview::Image) -> Option<Self> {
        let [w, h] = image.size;
        if w == 0 || h == 0 || w.max(h) > MASK_SIDE || image.rgba.len() != w as usize * h as usize * 4 {
            return None;
        }
        Some(Self {
            size: image.size,
            alpha: image.rgba.as_chunks::<4>().0.iter().map(|p| p[3]).collect(),
        })
    }

    fn at(&self, uv: Vec2) -> f32 {
        alpha_at(self.size, uv, |i| self.alpha[i])
    }
}

/// Repeat and linear filtering at texel centers. Rasterization may sample a
/// different mip or distribute coverage across MSAA samples at a thin edge.
fn alpha_at([w, h]: [u32; 2], uv: Vec2, byte: impl Fn(usize) -> u8) -> f32 {
    if w == 0 || h == 0 || !uv.is_finite() {
        return 1.0;
    }
    let axis = |v: f32, n: u32| {
        let p = v.rem_euclid(1.0) * n as f32 - 0.5;
        let a = (p.floor() as i64).rem_euclid(i64::from(n)) as usize;
        (a, (a + 1) % n as usize, p - p.floor())
    };
    let (x0, x1, fx) = axis(uv.x, w);
    let (y0, y1, fy) = axis(-uv.y, h);
    let row = |y: usize| {
        let i = y * w as usize;
        let a = f32::from(byte(i + x0));
        a + (f32::from(byte(i + x1)) - a) * fx
    };
    let a = row(y0);
    (a + (row(y1) - a) * fy) / 255.0
}

#[derive(Debug)]
struct MaskEntry {
    id: Uuid,
    used: Instant,
    level: u8,
    started: Instant,
    result: Arc<OnceLock<Option<AlphaImage>>>,
    previous: Option<Arc<OnceLock<Option<AlphaImage>>>>,
}

#[derive(Debug, Default)]
pub(crate) struct PlacementMasks {
    alpha_entries: Vec<MaskEntry>,
    support: std::collections::VecDeque<SupportSample>,
}

#[derive(Debug)]
struct SupportSample {
    source: Uuid,
    shape: Option<GeomKey>,
    revision: u64,
    texture_generation: u64,
    point: Vec3,
    normal: Vec3,
    when: Instant,
    result: Option<Vec3>,
}

impl PlacementMasks {
    // Check for supporting area in two directions. Rays stay in a narrow slab
    // about the hit plane so an adjacent deck edge cannot average into the floor.
    pub(super) fn support_normal(
        &mut self,
        scene: &Scene,
        world: &World,
        idx: usize,
        point: Vec3,
        normal: Vec3,
        now: Instant,
    ) -> Option<Vec3> {
        let normal = normal.try_normalize()?;
        if normal.z < 0.18 {
            return None;
        }
        let object = world.objects.get(idx)?;
        let shape = scene.gpu.get(idx)?.geom;
        let texture_generation = scene.textures.generation;
        if let Some(s) = self.support.iter().rev().find(|s| {
            s.source == object.full_id
                && s.shape == shape
                && s.revision == object.full_update_serial
                && s.texture_generation == texture_generation
                && s.point.abs_diff_eq(point, 0.0005)
                && s.normal.dot(normal) > 0.99999
                && now.saturating_duration_since(s.when).as_millis() < 120
        }) {
            return s.result;
        }
        let tangent = normal.any_orthonormal_vector() * 0.22;
        let across = normal.cross(tangent);
        let mut sum = normal;
        let mut valid = true;
        for axis in [tangent, across] {
            let mut supported = false;
            for d in [axis, -axis] {
                let sample = scene.placement_hit(world, idx, (point + d + normal * 0.12, -normal), now, self);
                if let Some(s) = sample
                    && (s.t - 0.12).abs() <= 0.10
                    && s.normal.dot(normal) >= 0.55
                {
                    supported = true;
                    sum += s.normal;
                }
            }
            if !supported {
                valid = false;
                break;
            }
        }
        let result = valid.then(|| sum.normalize_or(normal));
        if self.support.len() == 16 {
            self.support.pop_front();
        }
        self.support.push_back(SupportSample {
            source: object.full_id,
            shape,
            revision: object.full_update_serial,
            texture_generation,
            point,
            normal,
            when: now,
            result,
        });
        result
    }

    /// Keep a usable older level until refinement completes, including across
    /// texture budget downgrades. Never queue more than two reads/decodes.
    fn alpha(&mut self, scene: &Scene, id: Uuid, uv: Vec2, now: Instant) -> Option<f32> {
        if let Some(image) = scene.textures.placement_local_image(&id) {
            let [w, h] = image.size;
            let bytes = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
            return (bytes == image.rgba.len()).then(|| alpha_at(image.size, uv, |i| image.rgba[4 * i + 3]));
        }
        let level = scene.textures.placement_level(&id, MASK_SIDE);
        let mut index = self.alpha_entries.iter().position(|e| e.id == id);
        if let Some(i) = index {
            self.alpha_entries[i].used = now;
        }
        let start = level.is_some_and(|level| {
            index.is_none_or(|i| {
                let e = &self.alpha_entries[i];
                e.result
                    .get()
                    .is_some_and(|result| level < e.level || (result.is_none() && now.saturating_duration_since(e.started).as_secs() >= 2))
            })
        });
        if start && self.alpha_entries.iter().filter(|e| e.result.get().is_none()).count() < JOBS {
            if index.is_none() && self.alpha_entries.len() == MASKS {
                let victim = self
                    .alpha_entries
                    .iter()
                    .enumerate()
                    .filter(|(_, e)| e.result.get().is_some() && now.saturating_duration_since(e.used).as_millis() >= 250)
                    .min_by_key(|(_, e)| e.used)?;
                self.alpha_entries.swap_remove(victim.0);
            }
            let previous = index.and_then(|i| {
                let e = &mut self.alpha_entries[i];
                if e.result.get().is_some_and(Option::is_some) {
                    Some(e.result.clone())
                } else {
                    e.previous.take()
                }
            });
            let result = Arc::new(OnceLock::new());
            let output = result.clone();
            let source = scene.textures.preview_source(&id);
            scene.jobs.execute(move || {
                let alpha = source.image_at_size(id, MASK_SIDE).and_then(|im| AlphaImage::from_image(&im));
                let _ = output.set(alpha);
            });
            let entry = MaskEntry {
                id,
                used: now,
                level: level?,
                started: now,
                result,
                previous,
            };
            if let Some(i) = index {
                self.alpha_entries[i] = entry;
            } else {
                index = Some(self.alpha_entries.len());
                self.alpha_entries.push(entry);
            }
        }
        let e = &mut self.alpha_entries[index?];
        if let Some(Some(image)) = e.result.get() {
            e.previous = None;
            Some(image.at(uv))
        } else {
            e.previous.as_ref()?.get()?.as_ref().map(|image| image.at(uv))
        }
    }
}

impl Scene {
    pub(super) fn placement_hit(
        &self,
        world: &World,
        idx: usize,
        ray: (Vec3, Vec3),
        now: Instant,
        masks: &mut PlacementMasks,
    ) -> Option<pick::FaceHit> {
        let o = world.objects.get(idx)?;
        let g = self.gpu.get(idx)?;
        let (model, geom) = self.drawn_geometry(world, idx, now)?;
        let inv = model.inverse();
        ray_box(inv.transform_point3(ray.0), inv.transform_vector3(ray.1), geom.min, geom.max)?;
        let faces = g.faces.iter().enumerate().filter_map(|(draw_index, draw)| {
            if draw.pass == Pass::Hidden || draw.fully_transparent() || draw.water_exclusion() {
                return None;
            }
            let f = geom.pick_faces.get(usize::from(draw.te_index))?.as_ref()?;
            Some(FaceTris {
                face: draw_index,
                positions: &f.positions,
                uvs: &f.uvs,
                indices: &f.indices,
            })
        });
        let mut hit = pick::ray_faces_filtered(
            faces,
            model,
            ray.0,
            ray.1,
            |i| g.faces[i].two_sided,
            |hit| {
                let draw = &g.faces[hit.face];
                let transparent = draw.base_slot == aurora_render::textures::TRANSPARENT;
                match draw.pass {
                    Pass::Blend => !transparent || draw.glares_when_blended(),
                    Pass::Mask | Pass::MaskTwoSided => {
                        if draw.alpha_cutoff <= 0.0 {
                            return true;
                        }
                        if draw.te_alpha < draw.alpha_cutoff || transparent {
                            return false;
                        }
                        let face = pick::FaceHit {
                            face: usize::from(draw.te_index),
                            ..*hit
                        };
                        let uv = self.placement_uv(world, o, &face, model, ray, now);
                        if let Some(alpha) = masks.alpha(self, draw.tex_id, uv, now) {
                            alpha * draw.te_alpha >= draw.alpha_cutoff
                        } else {
                            // Pending texture: use the resident full-resolution bit
                            // mask for cutouts if available, otherwise its drawn
                            // geometry until the texture can answer.
                            self.textures.pick_masks.get(&draw.tex_id).is_none_or(|mask| mask.hits_exact(uv))
                        }
                    }
                    Pass::Opaque | Pass::OpaqueTwoSided => true,
                    Pass::Hidden => false,
                }
            },
        )?;
        hit.face = usize::from(g.faces[hit.face].te_index);
        Some(hit)
    }
}

#[cfg(test)]
#[path = "placement_pick_tests.rs"]
mod tests;

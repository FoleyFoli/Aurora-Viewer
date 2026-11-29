//! World ray shared by placement and moving a selection. A camera drag can
//! rotate the view, confine the pointer, and warp it back when the drag ends.
//! None of those changes is a new world destination.
use super::{BuildTool, geom::Cam};
use glam::Vec3;

type Pixel = (f32, f32);
type Ray = (Vec3, Vec3);

#[derive(Debug, Default)]
pub(crate) struct PlacementAim {
    last: Option<(Pixel, Ray)>,
    /// Last accepted support, for native cursor restitution after an orbit.
    pub(crate) contact: Option<Vec3>,
    camera_pixel: Option<Pixel>,
    return_pixel: Option<Pixel>,
}

fn same(a: Pixel, b: Pixel) -> bool {
    (a.0 - b.0).abs() <= 0.5 && (a.1 - b.1).abs() <= 0.5
}

impl PlacementAim {
    pub(super) fn waiting_for_motion_after_camera(&self) -> bool {
        self.camera_pixel.is_some()
    }

    pub(crate) fn camera_down(&mut self, at: Pixel) {
        self.camera_pixel.get_or_insert(at);
    }

    pub(crate) fn camera_warp(&mut self, at: Pixel) {
        if self.camera_pixel.is_some() {
            self.return_pixel = Some(at);
        }
    }

    /// winit reports the restored pixel and sometimes the last confined pixel
    /// in either order. Only a new physical position resumes surface picking.
    pub(crate) fn pointer(&mut self, at: Pixel, camera: bool) {
        let returned = self.return_pixel.is_some_and(|p| same(at, p));
        if camera {
            if !returned {
                self.camera_pixel = Some(at);
            }
        } else if let Some(end) = self.camera_pixel
            && !returned
            && !same(at, end)
        {
            self.camera_pixel = None;
            self.return_pixel = None;
            self.last = None;
        }
    }

    pub(super) fn ray(&mut self, cam: &Cam, cursor: Pixel) -> Ray {
        if let Some((pixel, ray)) = self.last
            && (self.camera_pixel.is_some() || same(pixel, cursor))
        {
            return ray;
        }
        let ray = cam.ray(cursor.0, cursor.1);
        self.last = Some((cursor, ray));
        ray
    }
}

impl BuildTool {
    pub(crate) fn placement_aim_ray(&mut self, cursor: Pixel) -> Ray {
        self.placement_aim.ray(&self.cam, cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::camera::rh::{proj::directx::perspective_infinite_reverse, view::look_at_mat4};

    fn camera(eye: Vec3, focus: Vec3) -> Cam {
        let pv = perspective_infinite_reverse(1., 1., 0.05) * look_at_mat4(eye, focus, Vec3::Z);
        Cam::new(eye, focus, pv, 1., 600., 600., 1.)
    }

    #[test]
    fn placement_camera_orbit_and_cursor_restitution_preserve_the_ray_until_new_pointer_motion() {
        let before = camera(Vec3::new(-5., 0., 4.), Vec3::ZERO);
        let after = camera(Vec3::new(3., 4., 5.), Vec3::ZERO);
        let (start, confined, returned) = ((320., 250.), (536., 419.), (287., 203.));
        let mut aim = PlacementAim::default();
        let old = aim.ray(&before, start);
        // Keyboard orbit, zoom and camera smoothing also leave a stationary
        // pointer's world ray alone before any right-button gesture.
        assert_eq!(aim.ray(&after, start), old);
        aim.camera_down(start);
        aim.pointer(confined, true);
        assert_eq!(aim.ray(&after, confined), old);
        aim.camera_warp(returned);
        for p in [returned, confined, returned, returned] {
            aim.pointer(p, false);
            assert_eq!(aim.ray(&after, p), old);
        }
        let new = (returned.0 + 1., returned.1);
        aim.pointer(new, false);
        assert_eq!(aim.ray(&after, new), after.ray(new.0, new.1));
        assert_ne!(aim.ray(&after, new), old);
    }

    #[test]
    fn placement_camera_clicks_and_nested_gestures_keep_the_last_world_ray_without_a_warp() {
        let before = camera(Vec3::new(-4., 0., 3.), Vec3::ZERO);
        let after = camera(Vec3::new(-2., 4., 3.), Vec3::ZERO);
        let p = (112., 183.);
        let mut aim = PlacementAim::default();
        let old = aim.ray(&before, p);
        aim.camera_down(p);
        for _ in 0..3 {
            aim.pointer(p, true);
            aim.camera_down(p);
            aim.pointer(p, false);
            assert_eq!(aim.ray(&after, p), old);
        }
        aim.pointer((p.0, p.1 + 2.), false);
        assert_ne!(aim.ray(&after, p), old);
    }
}

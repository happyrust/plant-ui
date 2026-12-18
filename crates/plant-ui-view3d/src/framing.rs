//! 用屏幕上的净空区域约束主动取景。拖窗、滚动和历史回放不重置相机。
use super::*;

pub(super) const FULL: [f32; 4] = [0., 0., 1., 1.];

impl View3d {
    /// 左上为原点，四个值是视口中可见矩形的左、上、右、下边界。
    pub fn set_work_area(&mut self, region: [f32; 4]) {
        let [l, t, r, b] = region;
        self.work_area = if region.iter().all(|n| (0.0..=1.0).contains(n)) && l < r && t < b {
            region
        } else {
            FULL
        };
    }

    pub(super) fn frame_visible(
        &self,
        min: Vec3,
        max: Vec3,
        orbit: &mut OrbitCamera,
        camera: &mut Transform,
        projection: &mut Projection,
    ) {
        frame_bounds(min, max, orbit, camera, projection);
        self.fit_region(
            &mut orbit.focus,
            camera,
            projection,
            (max - min).length().max(0.1) * 0.5,
        );
    }

    pub(super) fn fit_region(
        &self,
        focus: &mut Vec3,
        camera: &mut Transform,
        projection: &mut Projection,
        radius: f32,
    ) {
        let [left, top, right, bottom] = self.work_area;
        if self.work_area == FULL
            || !radius.is_finite()
            || radius <= 0.
            || self.size.min_element() == 0
        {
            return;
        }
        let aspect = self.size.x as f32 / self.size.y as f32;
        let fraction = ((right - left) * aspect).min(bottom - top).max(0.05);
        let span = match projection {
            Projection::Orthographic(p) => {
                p.scale = (2.3 * radius / fraction).clamp(0.001, 1_000_000.);
                p.scale
            }
            Projection::Perspective(p) => {
                let tan = (p.fov * 0.5).tan().max(0.001);
                let depth = (radius * 2.8)
                    .max(radius * (1. + 1.0 / (fraction * tan).powi(2)).sqrt() * 1.08);
                camera.translation = *focus + camera.back().as_vec3() * depth;
                p.far = p.far.max(depth + 2. * radius);
                2. * depth * tan
            }
            _ => return,
        };
        let shift = camera.right().as_vec3() * ((1. - left - right) * aspect * 0.5 * span)
            + camera.up().as_vec3() * ((top + bottom - 1.) * 0.5 * span);
        *focus += shift;
        camera.translation += shift;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn centered_on_free_region_for_both_projection_types() {
        let mut view = blank_view();
        view.size = UVec2::new(1200, 700);
        let mut camera = Transform::from_xyz(0., 0., 4.);
        for ortho in [false, true] {
            let mut proj = Projection::default();
            if ortho {
                set_projection(&mut proj, Some(3.));
            }
            let mut orbit = OrbitCamera::default();
            view.set_work_area([0.42, 0.05, 0.98, 0.75]);
            view.frame_visible(-Vec3::ONE, Vec3::ONE, &mut orbit, &mut camera, &mut proj);
            let depth = (-camera.translation).dot(camera.forward().as_vec3());
            let span = match proj {
                Projection::Orthographic(ref p) => p.scale,
                Projection::Perspective(ref p) => 2. * depth * (p.fov * 0.5).tan(),
                _ => unreachable!(),
            };
            let x = 0.5 - camera.translation.dot(camera.right().as_vec3()) / (span * 1200. / 700.);
            let y = 0.5 + camera.translation.dot(camera.up().as_vec3()) / span;
            assert!(
                (x - 0.70).abs() < 1e-4 && (y - 0.40).abs() < 1e-4,
                "{x},{y}"
            );
            let pose = camera.translation;
            view.set_work_area([0.0, f32::NAN, 1., 0.]);
            assert_eq!(view.work_area, FULL);
            assert_eq!(camera.translation, pose);
        }
    }
}

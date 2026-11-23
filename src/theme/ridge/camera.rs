//! A camera compatible with Processing's `camera()` and `perspective()` (OpenGL conventions with the y axis
//! flipped, so that world +y is down the screen), projecting world points to pixels plus a depth for the
//! canvas's 3D pass. Pure maths, no GPU.

type Vec3 = [f32; 3];

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot(a: Vec3, b: Vec3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// `v` scaled to length one; the zero vector stays zero.
fn normalize(v: Vec3) -> Vec3 {
    let len = dot(v, v).sqrt();
    if len > 1e-12 {
        [v[0] / len, v[1] / len, v[2] / len]
    } else {
        [0.0; 3]
    }
}

/// A projected point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Projected {
    /// Pixel column.
    pub(super) x: f32,
    /// Pixel row, from the top.
    pub(super) y: f32,
    /// Depth for the depth buffer: `0` at the near plane, `1` at the far plane.
    pub(super) depth: f32,
}

/// Eye position and lens, ready to project.
#[derive(Debug, Clone, Copy)]
pub(super) struct Camera {
    eye: Vec3,
    /// Camera axes in world space: right, up (as `camera()`'s up vector), and backwards.
    x: Vec3,
    y: Vec3,
    z: Vec3,
    /// `1 / tan(fov / 2)`.
    focal: f32,
    aspect: f32,
    near: f32,
    far: f32,
    width: f32,
    height: f32,
}

impl Camera {
    /// Like Processing's `camera(eye, center, up)` followed by `perspective(fov_y, width / height, near, far)`
    /// for a window of `width` x `height` pixels.
    pub(super) fn new(
        eye: Vec3,
        center: Vec3,
        up: Vec3,
        fov_y: f32,
        near: f32,
        far: f32,
        size: (f32, f32),
    ) -> Self {
        let (width, height) = (size.0.max(1.0), size.1.max(1.0));
        let z = normalize(sub(eye, center));
        let x = normalize(cross(up, z));
        let y = cross(z, x);
        Self {
            eye,
            x,
            y,
            z,
            focal: 1.0 / (fov_y / 2.0).tan(),
            aspect: width / height,
            near,
            far,
            width,
            height,
        }
    }

    /// The point in pixels and depth, or `None` when it is behind the near plane or beyond the far one.
    pub(super) fn project(&self, p: Vec3) -> Option<Projected> {
        let d = sub(p, self.eye);
        let (vx, vy, vz) = (dot(d, self.x), dot(d, self.y), dot(d, self.z));
        // The camera looks down its -z axis.
        let distance = -vz;
        if distance < self.near || distance > self.far {
            return None;
        }
        let ndc_x = self.focal / self.aspect * vx / distance;
        // Processing flips y: world +y (and so view +y) goes down the screen.
        let ndc_y = -self.focal * vy / distance;
        // OpenGL depth in -1..1, remapped to 0..1 as wgpu wants it.
        let (n, f) = (self.near, self.far);
        let ndc_z = (f + n) / (f - n) - 2.0 * f * n / ((f - n) * distance);
        Some(Projected {
            x: (ndc_x * 0.5 + 0.5) * self.width,
            y: (0.5 - ndc_y * 0.5) * self.height,
            depth: ndc_z * 0.5 + 0.5,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    /// The camera Ridge uses for an 800 x 600 window, looking at the origin from above and in front.
    fn camera() -> Camera {
        Camera::new(
            [0.0, -1000.0, 1000.0],
            [0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            PI / 3.3,
            1.0,
            8000.0,
            (800.0, 600.0),
        )
    }

    #[test]
    fn the_point_looked_at_is_the_middle_of_the_window() {
        let p = camera().project([0.0, 0.0, 0.0]).unwrap();
        assert!((p.x - 400.0).abs() < 1e-3 && (p.y - 300.0).abs() < 1e-3, "{p:?}");
    }

    #[test]
    fn world_up_is_up_the_screen_and_right_is_right() {
        let c = camera();
        let middle = c.project([0.0, 0.0, 0.0]).unwrap();
        // Processing's y axis points down, so a negative y is above the ground.
        let above = c.project([0.0, -200.0, 0.0]).unwrap();
        assert!(above.y < middle.y - 20.0 && (above.x - middle.x).abs() < 1e-3);
        let right = c.project([200.0, 0.0, 0.0]).unwrap();
        assert!(right.x > middle.x + 20.0 && (right.y - middle.y).abs() < 1e-3);
        // Further away (more negative z) is higher up the screen when looking down at the ground, and smaller.
        let far = c.project([100.0, 0.0, -1000.0]).unwrap();
        let near = c.project([100.0, 0.0, 500.0]).unwrap();
        assert!(far.y < middle.y && near.y > middle.y);
        assert!((far.x - middle.x).abs() < (near.x - middle.x).abs());
    }

    #[test]
    fn depth_grows_with_distance_and_spans_zero_to_one() {
        let c = camera();
        let depth = |z: f32| c.project([0.0, 0.0, z]).unwrap().depth;
        assert!(depth(500.0) < depth(0.0) && depth(0.0) < depth(-1000.0));
        assert!((0.0..=1.0).contains(&depth(-5000.0)));
        // The eye is sqrt(2) * 1000 from the origin; depth in a perspective projection is steeply non-linear.
        assert!(depth(0.0) > 0.99);
    }

    #[test]
    fn the_field_of_view_matches_the_lens() {
        // Looking straight along -z: a point at distance d, d * tan(fov / 2) above the axis sits on the top edge.
        let fov = PI / 3.3;
        let c = Camera::new(
            [0.0, 0.0, 100.0],
            [0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            fov,
            1.0,
            1000.0,
            (400.0, 400.0),
        );
        let top = c.project([0.0, -100.0 * (fov / 2.0).tan(), 0.0]).unwrap();
        assert!(top.y.abs() < 1e-2, "{top:?}");
        let edge = c.project([100.0 * (fov / 2.0).tan(), 0.0, 0.0]).unwrap();
        assert!((edge.x - 400.0).abs() < 1e-2, "{edge:?}");
        // A wider window widens the view, so the same point lands nearer the middle.
        let wide = Camera::new(
            [0.0, 0.0, 100.0],
            [0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            fov,
            1.0,
            1000.0,
            (800.0, 400.0),
        );
        let moved = wide.project([100.0 * (fov / 2.0).tan(), 0.0, 0.0]).unwrap();
        assert!((moved.x - 600.0).abs() < 1e-2, "{moved:?}");
    }

    #[test]
    fn points_behind_the_camera_or_past_the_far_plane_are_not_projected() {
        let c = camera();
        assert!(c.project([0.0, -1000.0, 2000.0]).is_none(), "behind the eye");
        assert!(c.project([0.0, 0.0, -20000.0]).is_none(), "beyond the far plane");
        assert!(
            c.project([0.0, -1000.0, 999.5]).is_none(),
            "inside the near plane"
        );
    }

    #[test]
    fn degenerate_cameras_do_not_produce_nans_in_what_they_project() {
        // Eye on the centre: no direction; every point is rejected rather than turned into NaN.
        let c = Camera::new([0.0; 3], [0.0; 3], [0.0, 1.0, 0.0], 1.0, 1.0, 100.0, (0.0, 0.0));
        assert!(
            c.project([0.0, 0.0, -10.0])
                .is_none_or(|p| p.x.is_finite() && p.y.is_finite())
        );
        // Looking straight along the up vector: the sideways axis is zero, nothing blows up.
        let d = Camera::new(
            [0.0, -10.0, 0.0],
            [0.0; 3],
            [0.0, 1.0, 0.0],
            1.0,
            1.0,
            100.0,
            (100.0, 100.0),
        );
        assert!(
            d.project([1.0, 0.0, 0.0])
                .is_none_or(|p| p.x.is_finite() && p.y.is_finite())
        );
    }
}

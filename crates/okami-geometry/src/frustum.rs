//! [`Frustum`]: what a camera sees, as six planes.

use glam::{Mat4, Vec3, Vec4};

use crate::Aabb;

/// Where a box is against a [`Frustum`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Containment {
    /// Wholly outside one plane: not seen.
    Outside,
    /// Crosses a plane (or may: the test is conservative near the
    /// frustum's edges and corners, never wrong the other way).
    Intersects,
    /// Wholly inside every plane: everything in it is seen.
    Inside,
}

/// A camera's view volume: six planes, each `(normal, d)` with the inside
/// where `normal · p + d >= 0`. Made from the camera's `view_proj`, so a
/// perspective camera gives a frustum and an orthographic one (a shadow
/// cascade's) a box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frustum {
    planes: [Vec4; 6],
}

impl Frustum {
    /// The planes of `view_proj` (projection × view), in wgpu's clip space
    /// (DirectX's: `-w <= x, y <= w`, `0 <= z <= w`). Gribb and Hartmann:
    /// a point is inside a clip plane when a combination of the matrix's
    /// rows dotted with it is positive, so the rows are the planes. A plane
    /// that comes out degenerate (no normal) is left out: it culls nothing.
    pub fn from_view_proj(m: Mat4) -> Self {
        let (r0, r1, r2, r3) = (m.row(0), m.row(1), m.row(2), m.row(3));
        let planes = [r3 + r0, r3 - r0, r3 + r1, r3 - r1, r2, r3 - r2].map(|p| {
            let length = p.truncate().length();
            if length > f32::EPSILON && length.is_finite() { p / length } else { Vec4::W }
        });
        Self { planes }
    }

    /// The planes, normalised: left, right, bottom, top, near, far.
    pub fn planes(&self) -> &[Vec4; 6] {
        &self.planes
    }

    /// Where `b` is: per plane, the box's centre's distance against its
    /// half-extents projected on the normal (the box's "radius" along it).
    pub fn test(&self, b: Aabb) -> Containment {
        let (center, half) = (b.center(), b.half_extents());
        let mut inside = true;
        for p in &self.planes {
            let normal = p.truncate();
            let distance = normal.dot(center) + p.w;
            let radius = normal.abs().dot(half);
            if distance + radius < 0.0 {
                return Containment::Outside;
            }
            if distance - radius < 0.0 {
                inside = false;
            }
        }
        if inside { Containment::Inside } else { Containment::Intersects }
    }

    /// The point is inside (or on) every plane.
    pub fn contains_point(&self, p: Vec3) -> bool {
        self.planes.iter().all(|plane| plane.truncate().dot(p) + plane.w >= 0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{Mat4, camera};

    /// Looking down -Z from the origin, 90° wide, near 1, far 100: wgpu's
    /// depth 0..1, as the renderer's `Camera::projection`.
    fn perspective() -> Frustum {
        let proj = camera::rh::proj::directx::perspective(std::f32::consts::FRAC_PI_2, 1.0, 1.0, 100.0);
        Frustum::from_view_proj(proj * camera::rh::view::look_at_mat4(Vec3::ZERO, -Vec3::Z, Vec3::Y))
    }

    fn cube(at: Vec3, half: f32) -> Aabb {
        Aabb::from_center_half(at, Vec3::splat(half))
    }

    #[test]
    fn perspective_in_out_across() {
        let f = perspective();
        assert_eq!(f.test(cube(Vec3::new(0.0, 0.0, -10.0), 1.0)), Containment::Inside);
        // Behind the camera, past the far plane, off to each side.
        assert_eq!(f.test(cube(Vec3::new(0.0, 0.0, 10.0), 1.0)), Containment::Outside);
        assert_eq!(f.test(cube(Vec3::new(0.0, 0.0, -200.0), 1.0)), Containment::Outside);
        for side in [Vec3::X, -Vec3::X, Vec3::Y, -Vec3::Y] {
            // 90°: at depth 10 the view is 10 to each side.
            assert_eq!(f.test(cube(side * 20.0 - Vec3::Z * 10.0, 1.0)), Containment::Outside, "{side}");
            assert_eq!(f.test(cube(side * 10.0 - Vec3::Z * 10.0, 1.0)), Containment::Intersects, "{side}");
        }
        // Across the near and far planes.
        assert_eq!(f.test(cube(Vec3::new(0.0, 0.0, -1.0), 0.5)), Containment::Intersects);
        assert_eq!(f.test(cube(Vec3::new(0.0, 0.0, -100.0), 0.5)), Containment::Intersects);
        // Holding the whole frustum.
        assert_eq!(f.test(cube(Vec3::ZERO, 1000.0)), Containment::Intersects);
        assert!(f.contains_point(Vec3::new(0.0, 0.0, -50.0)));
        assert!(!f.contains_point(Vec3::new(0.0, 0.0, -0.5)));
    }

    #[test]
    fn orthographic_is_a_box() {
        // A shadow cascade's kind: from 10 up looking down, 5 to each side, 20 deep.
        let proj = camera::rh::proj::directx::orthographic(-5.0, 5.0, -5.0, 5.0, 0.0, 20.0);
        let f = Frustum::from_view_proj(proj * camera::rh::view::look_at_mat4(Vec3::Y * 10.0, Vec3::ZERO, -Vec3::Z));
        assert_eq!(f.test(cube(Vec3::ZERO, 1.0)), Containment::Inside);
        assert_eq!(f.test(cube(Vec3::new(4.5, 0.0, 0.0), 1.0)), Containment::Intersects);
        assert_eq!(f.test(cube(Vec3::new(7.0, 0.0, 0.0), 1.0)), Containment::Outside);
        assert_eq!(f.test(cube(Vec3::new(0.0, -15.0, 0.0), 1.0)), Containment::Outside, "below its far plane");
        assert_eq!(f.test(cube(Vec3::new(0.0, 11.5, 0.0), 1.0)), Containment::Outside, "behind its eye");
    }

    #[test]
    fn a_degenerate_matrix_culls_nothing() {
        let f = Frustum::from_view_proj(Mat4::ZERO);
        assert_eq!(f.test(cube(Vec3::splat(1e6), 1.0)), Containment::Inside);
        let f = Frustum::from_view_proj(Mat4::from_cols_array(&[f32::NAN; 16]));
        assert_eq!(f.test(cube(Vec3::ZERO, 1.0)), Containment::Inside);
    }
}

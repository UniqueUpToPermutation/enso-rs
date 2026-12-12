//! [`Ray`]: a half-line, and where it meets boxes.

use glam::{Mat4, Vec3};

use crate::Aabb;

/// A half-line: the points `origin + t * dir` for `t >= 0`.
///
/// `dir` needn't be of length 1: `t` counts in lengths of `dir`. That's
/// what lets a ray go through a transform ([`Ray::transformed`]) and keep
/// its `t`s: a hit at `t` in a box's own space is at the same `t` in the
/// world.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ray {
    pub origin: Vec3,
    pub dir: Vec3,
}

/// Where a ray enters a box ([`Aabb::ray_hit`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoxHit {
    /// How far along the ray, in lengths of its `dir`.
    pub t: f32,
    /// The outward normal of the face it entered through: one axis, ±1.
    /// Zero when the ray starts inside the box (`t` is 0 then).
    pub normal: Vec3,
}

impl Ray {
    pub const fn new(origin: Vec3, dir: Vec3) -> Self {
        Self { origin, dir }
    }

    /// The point `t` lengths of `dir` along.
    pub fn at(self, t: f32) -> Vec3 {
        self.origin + self.dir * t
    }

    /// The ray through `m` (an affine transform): the origin as a point,
    /// the direction as a vector, so `t`s carry over unchanged.
    pub fn transformed(self, m: Mat4) -> Self {
        Self { origin: m.transform_point3(self.origin), dir: m.transform_vector3(self.dir) }
    }

    /// The ray from a camera through a point of the picture: `ndc` in
    /// normalized device coordinates (x right and y up, each −1..1), back
    /// through `inverse_view_proj`. wgpu's clip space (depth 0..1): from
    /// the near plane (`t` = 0) to the far one (`t` = 1).
    pub fn from_ndc(inverse_view_proj: Mat4, ndc: glam::Vec2) -> Self {
        let near = inverse_view_proj.project_point3(ndc.extend(0.0));
        let far = inverse_view_proj.project_point3(ndc.extend(1.0));
        Self { origin: near, dir: far - near }
    }
}

impl Aabb {
    /// Where `ray` is inside the box, as `(t_enter, t_exit)`, cut to
    /// `0..=max_t`; `None` if it misses within that. The slab test, with
    /// a direction of 0 on an axis meaning "inside that slab or never".
    pub fn ray_interval(self, ray: Ray, max_t: f32) -> Option<(f32, f32)> {
        let (mut enter, mut exit) = (0.0f32, max_t);
        for axis in 0..3 {
            let (o, d) = (ray.origin[axis], ray.dir[axis]);
            let (lo, hi) = (self.min[axis], self.max[axis]);
            if d == 0.0 {
                if o < lo || o > hi {
                    return None;
                }
                continue;
            }
            let inv = 1.0 / d;
            let (a, b) = ((lo - o) * inv, (hi - o) * inv);
            let (near, far) = if a <= b { (a, b) } else { (b, a) };
            enter = enter.max(near);
            exit = exit.min(far);
            if enter > exit {
                return None;
            }
        }
        Some((enter, exit))
    }

    /// Where `ray` first meets the box within `0..=max_t`, and through
    /// which face ([`BoxHit`]).
    pub fn ray_hit(self, ray: Ray, max_t: f32) -> Option<BoxHit> {
        let (enter, _) = self.ray_interval(ray, max_t)?;
        if self.contains_point(ray.origin) {
            return Some(BoxHit { t: 0.0, normal: Vec3::ZERO });
        }
        // The face entered: the axis whose slab was entered last (at `enter`).
        let mut best = (f32::NEG_INFINITY, Vec3::ZERO);
        for axis in 0..3 {
            let (o, d) = (ray.origin[axis], ray.dir[axis]);
            if d == 0.0 {
                continue;
            }
            let (plane, sign) = if d > 0.0 { (self.min[axis], -1.0) } else { (self.max[axis], 1.0) };
            let t = (plane - o) / d;
            if t > best.0 {
                let mut normal = Vec3::ZERO;
                normal[axis] = sign;
                best = (t, normal);
            }
        }
        Some(BoxHit { t: enter, normal: best.1 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit() -> Aabb {
        Aabb::new(Vec3::splat(-0.5), Vec3::splat(0.5))
    }

    #[test]
    fn a_ray_enters_through_the_face_it_meets_first() {
        let hit = unit().ray_hit(Ray::new(Vec3::new(-3.0, 0.1, 0.2), Vec3::X), 10.0).unwrap();
        assert_eq!(hit, BoxHit { t: 2.5, normal: Vec3::NEG_X });
        let hit = unit().ray_hit(Ray::new(Vec3::new(0.0, 4.0, 0.0), Vec3::new(0.0, -2.0, 0.0)), 10.0).unwrap();
        assert_eq!(hit, BoxHit { t: 1.75, normal: Vec3::Y });
    }

    #[test]
    fn misses_and_short_rays_hit_nothing() {
        assert_eq!(unit().ray_hit(Ray::new(Vec3::new(-3.0, 2.0, 0.0), Vec3::X), 10.0), None);
        assert_eq!(unit().ray_hit(Ray::new(Vec3::new(-3.0, 0.0, 0.0), Vec3::X), 2.0), None);
        assert_eq!(unit().ray_hit(Ray::new(Vec3::new(-3.0, 0.0, 0.0), Vec3::NEG_X), 10.0), None);
    }

    #[test]
    fn a_ray_from_inside_hits_at_once() {
        assert_eq!(unit().ray_hit(Ray::new(Vec3::ZERO, Vec3::Y), 1.0), Some(BoxHit { t: 0.0, normal: Vec3::ZERO }));
    }

    #[test]
    fn a_diagonal_ray_takes_the_face_entered_last() {
        // From below-left, climbing: it crosses x = -0.5 at t = 2.5 (y = -0.25), inside.
        let ray = Ray::new(Vec3::new(-3.0, -1.5, 0.0), Vec3::new(1.0, 0.5, 0.0));
        assert_eq!(unit().ray_hit(ray, 10.0).unwrap().normal, Vec3::NEG_X);
        // Steeper: it crosses y = -0.5 first (t = 2, x = -1: outside), then
        // x = -0.5 (t = 2.5, y = 0: inside), so it came in through -X.
        let ray = Ray::new(Vec3::new(-3.0, -2.5, 0.0), Vec3::new(1.0, 1.0, 0.0));
        assert_eq!(unit().ray_hit(ray, 10.0).unwrap(), BoxHit { t: 2.5, normal: Vec3::NEG_X });
        // From below: y = -0.5 last.
        let ray = Ray::new(Vec3::new(-0.6, -3.0, 0.0), Vec3::new(0.2, 1.0, 0.0));
        assert_eq!(unit().ray_hit(ray, 10.0).unwrap().normal, Vec3::NEG_Y);
    }

    #[test]
    fn transformed_rays_keep_their_t() {
        let m = Mat4::from_scale_rotation_translation(Vec3::splat(2.0), glam::Quat::from_rotation_y(0.7), Vec3::ONE);
        let ray = Ray::new(Vec3::new(1.0, 2.0, 3.0), Vec3::new(0.3, -1.0, 0.5));
        let moved = ray.transformed(m);
        assert!((moved.at(1.7) - m.transform_point3(ray.at(1.7))).length() < 1e-5);
    }

    #[test]
    fn a_ray_through_the_middle_of_the_picture_looks_where_the_camera_does() {
        let view = glam::camera::rh::view::look_at_mat4(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO, Vec3::Y);
        let proj = glam::camera::rh::proj::directx::perspective(1.0, 1.5, 0.1, 100.0);
        let ray = Ray::from_ndc((proj * view).inverse(), glam::Vec2::ZERO);
        let dir = ray.dir.normalize();
        assert!((dir - Vec3::NEG_Z).length() < 1e-4, "{dir}");
        assert!((ray.origin.z - 4.9).abs() < 1e-3, "{}", ray.origin);
    }
}

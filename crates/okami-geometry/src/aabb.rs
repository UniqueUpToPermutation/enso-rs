//! [`Aabb`]: an axis-aligned bounding box.

use glam::{Mat4, Vec3};

/// An axis-aligned box: every point with `min <= p <= max` on each axis.
///
/// A box with `min == max` is a point; one with `min > max` on an axis is
/// empty ([`Aabb::EMPTY`] is the union's identity). Boxes from outside (a
/// mesh's bounds, a game's) go through [`Aabb::repaired`] before they reach
/// a [`DynamicTree`](crate::DynamicTree).
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb {
    /// Contains nothing; `EMPTY.union(b) == b`.
    pub const EMPTY: Self = Self { min: Vec3::INFINITY, max: Vec3::NEG_INFINITY };

    pub const fn new(min: Vec3, max: Vec3) -> Self {
        Self { min, max }
    }

    /// The box around `center`, `half` from it on each axis.
    pub fn from_center_half(center: Vec3, half: Vec3) -> Self {
        Self { min: center - half, max: center + half }
    }

    /// The smallest box holding every point (`EMPTY` for none).
    pub fn from_points(points: impl IntoIterator<Item = Vec3>) -> Self {
        points.into_iter().fold(Self::EMPTY, |b, p| Self { min: b.min.min(p), max: b.max.max(p) })
    }

    pub fn center(self) -> Vec3 {
        (self.min + self.max) * 0.5
    }

    /// Half the size on each axis.
    pub fn half_extents(self) -> Vec3 {
        (self.max - self.min) * 0.5
    }

    pub fn size(self) -> Vec3 {
        self.max - self.min
    }

    /// The smallest box holding both (`A ∪ B` in the talk). Branch-free:
    /// min and max per axis.
    pub fn union(self, other: Self) -> Self {
        Self { min: self.min.min(other.min), max: self.max.max(other.max) }
    }

    /// The surface area, `SA(A)`: what the surface area heuristic adds up.
    /// The chance of a random ray hitting a convex shape grows with it.
    pub fn area(self) -> f32 {
        let d = self.max - self.min;
        2.0 * (d.x * d.y + d.y * d.z + d.z * d.x)
    }

    /// `other` lies wholly inside (touching counts).
    pub fn contains(self, other: Self) -> bool {
        self.min.cmple(other.min).all() && other.max.cmple(self.max).all()
    }

    pub fn contains_point(self, p: Vec3) -> bool {
        self.min.cmple(p).all() && p.cmple(self.max).all()
    }

    /// They share a point (touching counts).
    pub fn overlaps(self, other: Self) -> bool {
        self.min.cmple(other.max).all() && other.min.cmple(self.max).all()
    }

    /// Grown by `margin` on every side (a negative one shrinks it).
    pub fn expanded(self, margin: Vec3) -> Self {
        Self { min: self.min - margin, max: self.max + margin }
    }

    /// The world box of this local box under `m` (an entity's world
    /// transform): the smallest axis-aligned box around the transformed
    /// box, so it grows when the box is rotated. Arvo's method: the centre
    /// moves as a point, and each world half-extent is the absolute
    /// matrix's row times the local half-extents. `m` is affine (its last
    /// row `0 0 0 1`), as a world transform is.
    pub fn transformed(self, m: Mat4) -> Self {
        let center = m.transform_point3(self.center());
        let half = self.half_extents();
        let (x, y, z) = (m.x_axis.truncate().abs(), m.y_axis.truncate().abs(), m.z_axis.truncate().abs());
        let world_half = x * half.x + y * half.y + z * half.z;
        Self::from_center_half(center, world_half)
    }

    /// Every component a finite number, `min <= max` on each axis.
    pub fn is_valid(self) -> bool {
        self.min.is_finite() && self.max.is_finite() && self.min.cmple(self.max).all()
    }

    /// A usable box from any: a non-finite component (NaN, infinity)
    /// becomes 0, and `min` and `max` are swapped on an axis where they're
    /// the wrong way round. A valid box comes back unchanged.
    pub fn repaired(self) -> Self {
        let finite = |v: Vec3| Vec3::select(v.is_finite_mask(), v, Vec3::ZERO);
        let (a, b) = (finite(self.min), finite(self.max));
        Self { min: a.min(b), max: a.max(b) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Quat;

    fn unit() -> Aabb {
        Aabb::new(Vec3::ZERO, Vec3::ONE)
    }

    #[test]
    fn union_area_contains_overlaps() {
        let a = unit();
        let b = Aabb::new(Vec3::new(2.0, 0.0, 0.0), Vec3::new(3.0, 1.0, 1.0));
        let u = a.union(b);
        assert_eq!(u, Aabb::new(Vec3::ZERO, Vec3::new(3.0, 1.0, 1.0)));
        assert_eq!(a.area(), 6.0);
        assert_eq!(u.area(), 2.0 * (3.0 + 1.0 + 3.0));
        assert!(u.contains(a) && u.contains(b) && !a.contains(u));
        assert!(!a.overlaps(b));
        assert!(a.overlaps(Aabb::new(Vec3::ONE, Vec3::splat(2.0))), "touching overlaps");
        assert_eq!(Aabb::EMPTY.union(a), a);
        assert_eq!(Aabb::from_points([Vec3::ONE, Vec3::ZERO, Vec3::splat(0.5)]), a);
    }

    #[test]
    fn transformed_holds_the_moved_corners() {
        let m = Mat4::from_scale_rotation_translation(
            Vec3::new(2.0, 1.0, 0.5),
            Quat::from_euler(glam::EulerRot::YXZ, 0.7, -0.3, 1.1),
            Vec3::new(5.0, -2.0, 3.0),
        );
        let local = Aabb::new(Vec3::new(-1.0, 0.0, -2.0), Vec3::new(1.0, 3.0, 0.5));
        let world = local.transformed(m);
        let corners = (0..8).map(|i| {
            let pick = |bit: usize, lo: f32, hi: f32| if i & bit == 0 { lo } else { hi };
            m.transform_point3(Vec3::new(
                pick(1, local.min.x, local.max.x),
                pick(2, local.min.y, local.max.y),
                pick(4, local.min.z, local.max.z),
            ))
        });
        // Exactly the corners' box: Arvo's method is tight for a box.
        let exact = Aabb::from_points(corners);
        assert!((world.min - exact.min).abs().max_element() < 1e-4);
        assert!((world.max - exact.max).abs().max_element() < 1e-4);
        assert_eq!(local.transformed(Mat4::IDENTITY), local);
    }

    #[test]
    fn repaired_makes_any_box_valid() {
        let bad = Aabb::new(Vec3::new(f32::NAN, 2.0, f32::INFINITY), Vec3::new(1.0, -1.0, 0.0));
        let fixed = bad.repaired();
        assert!(fixed.is_valid());
        assert_eq!(fixed, Aabb::new(Vec3::new(0.0, -1.0, 0.0), Vec3::new(1.0, 2.0, 0.0)));
        assert_eq!(unit().repaired(), unit());
        assert!(!Aabb::EMPTY.is_valid());
    }
}

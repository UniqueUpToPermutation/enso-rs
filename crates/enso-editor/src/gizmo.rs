//! The move gizmo: three arrows on the selected entity, one per world
//! axis, drawn into the frame (after it's read back, over everything) and
//! dragged with the pointer. Dragging one moves the entity along its axis:
//! to the point of the axis nearest the pointer's ray, so it stays under
//! the pointer whatever the angle.

use enso_visual::glam::{Mat4, Vec2, Vec3, Vec4Swizzles};

/// X, Y, Z.
pub const AXES: [Vec3; 3] = [Vec3::X, Vec3::Y, Vec3::Z];

/// Each arrow's length on screen, in pixels.
const LENGTH: f32 = 80.0;
/// How near an arrow the pointer must be to take it, in pixels.
const REACH: f32 = 8.0;

const COLORS: [[u8; 3]; 3] = [[230, 70, 70], [100, 205, 85], [80, 130, 245]];
/// The arrow under the pointer, or being dragged.
const ACTIVE: [u8; 3] = [255, 215, 60];
const CENTRE: [u8; 3] = [240, 240, 240];

/// The gizmo on a point, seen through a camera.
#[derive(Debug, Clone, Copy)]
pub struct Gizmo {
    /// Where the entity is, in the world.
    pub origin: Vec3,
    view_proj: Mat4,
    /// The frame, in pixels.
    size: Vec2,
}

impl Gizmo {
    pub fn new(origin: Vec3, view_proj: Mat4, size: Vec2) -> Self {
        Self { origin, view_proj, size }
    }

    /// `point` in the frame's pixels (`None`: behind the camera).
    pub fn screen(&self, point: Vec3) -> Option<Vec2> {
        let clip = self.view_proj * point.extend(1.0);
        if clip.w <= 1e-5 {
            return None;
        }
        let ndc = clip.xy() / clip.w;
        Some(Vec2::new((ndc.x + 1.0) * 0.5 * self.size.x, (1.0 - ndc.y) * 0.5 * self.size.y))
    }

    /// Each arrow on screen, from the centre to its tip (`None`: pointing
    /// at the camera, or away; or the gizmo is behind it).
    pub fn arrows(&self) -> [Option<(Vec2, Vec2)>; 3] {
        let Some(centre) = self.screen(self.origin) else {
            return [None; 3];
        };
        // A step along each axis small enough to stay in front of the camera.
        let step = self.depth_scale() * 0.05;
        AXES.map(|axis| {
            let along = self.screen(self.origin + axis * step)? - centre;
            (along.length() > 0.5).then(|| (centre, centre + along.normalize() * LENGTH))
        })
    }

    /// How far the origin is in front of the camera (world units).
    fn depth_scale(&self) -> f32 {
        let clip = self.view_proj * self.origin.extend(1.0);
        clip.w.abs().max(0.01)
    }

    /// The arrow under `pointer`, if any (the nearest).
    pub fn hit(&self, pointer: Vec2) -> Option<usize> {
        self.arrows()
            .iter()
            .enumerate()
            .filter_map(|(axis, arrow)| arrow.map(|(a, b)| (axis, distance_to_segment(pointer, a, b))))
            .filter(|&(_, distance)| distance <= REACH)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(axis, _)| axis)
    }

    /// Where along `axis` (world units from the origin) the pointer's ray
    /// passes nearest (`None`: the ray runs along the axis).
    pub fn along(&self, axis: usize, pointer: Vec2) -> Option<f32> {
        let (from, direction) = self.ray(pointer)?;
        let axis = AXES[axis];
        // The nearest points of two lines: origin + axis·s, from + direction·t.
        let w = self.origin - from;
        let (b, c) = (axis.dot(direction), direction.dot(direction));
        let (d, e) = (axis.dot(w), direction.dot(w));
        let denominator = c - b * b;
        (denominator.abs() > 1e-6 * c).then(|| (b * e - c * d) / denominator)
    }

    /// The ray through `pointer`: where it starts (the near plane) and its
    /// direction.
    fn ray(&self, pointer: Vec2) -> Option<(Vec3, Vec3)> {
        let ndc = Vec2::new(pointer.x / self.size.x * 2.0 - 1.0, 1.0 - pointer.y / self.size.y * 2.0);
        let inverse = self.view_proj.inverse();
        let near = inverse.project_point3(ndc.extend(0.0));
        let far = inverse.project_point3(ndc.extend(1.0));
        let direction = far - near;
        (direction.is_finite() && direction.length_squared() > 0.0).then_some((near, direction.normalize()))
    }

    /// Draw it into `pixels` (RGBA8, rows top-down, the frame's size),
    /// `active` highlighted.
    pub fn draw(&self, pixels: &mut [u8], active: Option<usize>) {
        let mut canvas = Canvas { pixels, width: self.size.x as i32, height: self.size.y as i32 };
        for (axis, arrow) in self.arrows().iter().enumerate() {
            let Some((from, to)) = *arrow else { continue };
            let color = if active == Some(axis) { ACTIVE } else { COLORS[axis] };
            canvas.line(from, to, 1, color);
            canvas.square(to, 4, color);
        }
        if let Some(centre) = self.screen(self.origin) {
            canvas.square(centre, 3, CENTRE);
        }
    }
}

fn distance_to_segment(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let t = if ab.length_squared() > 0.0 { ((p - a).dot(ab) / ab.length_squared()).clamp(0.0, 1.0) } else { 0.0 };
    p.distance(a + ab * t)
}

struct Canvas<'a> {
    pixels: &'a mut [u8],
    width: i32,
    height: i32,
}

impl Canvas<'_> {
    /// A square `2·radius + 1` pixels across, centred on `at`.
    fn square(&mut self, at: Vec2, radius: i32, color: [u8; 3]) {
        let (cx, cy) = (at.x.round() as i32, at.y.round() as i32);
        for y in (cy - radius).max(0)..=(cy + radius).min(self.height - 1) {
            for x in (cx - radius).max(0)..=(cx + radius).min(self.width - 1) {
                let i = ((y * self.width + x) * 4) as usize;
                if let Some(pixel) = self.pixels.get_mut(i..i + 4) {
                    pixel.copy_from_slice(&[color[0], color[1], color[2], 255]);
                }
            }
        }
    }

    /// A line `2·radius + 1` pixels thick.
    fn line(&mut self, from: Vec2, to: Vec2, radius: i32, color: [u8; 3]) {
        let steps = (from.distance(to) * 2.0).ceil().max(1.0) as i32;
        for i in 0..=steps {
            self.square(from.lerp(to, i as f32 / steps as f32), radius, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use enso_visual::Camera;

    use super::*;

    fn gizmo() -> Gizmo {
        let camera = Camera { eye: Vec3::new(4.0, 3.0, 6.0), target: Vec3::ZERO, ..Camera::default() };
        Gizmo::new(Vec3::ZERO, camera.view_proj(1.5), Vec2::new(300.0, 200.0))
    }

    #[test]
    fn the_origin_is_at_the_centre_of_the_frame_and_each_arrow_is_taken_at_its_tip() {
        let gizmo = gizmo();
        assert!(gizmo.screen(Vec3::ZERO).unwrap().distance(Vec2::new(150.0, 100.0)) < 1e-3);
        for (axis, arrow) in gizmo.arrows().iter().enumerate() {
            let (_, tip) = arrow.expect("every arrow seen from here");
            assert_eq!(gizmo.hit(tip), Some(axis));
        }
        assert_eq!(gizmo.hit(Vec2::new(5.0, 5.0)), None);
    }

    #[test]
    fn the_pointer_on_a_point_of_the_axis_finds_that_point() {
        let gizmo = gizmo();
        for (axis, direction) in AXES.iter().enumerate() {
            let point = gizmo.screen(*direction * 1.5).unwrap();
            let along = gizmo.along(axis, point).unwrap();
            assert!((along - 1.5).abs() < 1e-3, "axis {axis}: {along}");
        }
    }

    #[test]
    fn drawn_in_the_axes_colours() {
        let gizmo = gizmo();
        let mut pixels = vec![0; 300 * 200 * 4];
        gizmo.draw(&mut pixels, Some(1));
        let at = |p: Vec2| {
            let i = ((p.y.round() as usize) * 300 + p.x.round() as usize) * 4;
            [pixels[i], pixels[i + 1], pixels[i + 2]]
        };
        let [x, y, _] = gizmo.arrows().map(|a| a.unwrap().1);
        assert_eq!(at(x), COLORS[0]);
        assert_eq!(at(y), ACTIVE);
    }
}

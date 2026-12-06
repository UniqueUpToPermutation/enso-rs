//! The gizmo on the selected entity, in three modes ([`GizmoMode`]):
//! **translate** (arrows along the world's axes, a square between each
//! two for moving in their plane, and a box in the middle for moving in
//! the plane facing the camera), **rotate** (rings around
//! them) and **scale** (handles along the entity's own axes, and a box in
//! the middle). Drawn into the frame after it's read back (over
//! everything), the same size on screen however far away, and hit-tested
//! against the pointer; the [`Editor`](crate::Editor) does the dragging.

use enso_protocol::scene::GizmoMode;
use enso_visual::{
    Camera,
    glam::{Mat4, Vec2, Vec3, Vec4Swizzles},
};

/// X, Y, Z.
pub const AXES: [Vec3; 3] = [Vec3::X, Vec3::Y, Vec3::Z];

/// An arrow's or a scale handle's length on screen, in pixels.
const LENGTH: f32 = 80.0;
/// A ring's radius on screen, in pixels.
const RADIUS: f32 = 70.0;
/// Points on a ring.
const RING_POINTS: usize = 64;
/// An arrow shorter than this on screen (pointing at the camera) isn't drawn.
const SHORTEST: f32 = 12.0;
/// How near a handle the pointer must be to take it, in pixels.
const REACH: f32 = 10.0;
/// Lines, half their width (a line is `2·n + 1` pixels wide): as drawn, and
/// the handle under the pointer or dragged.
const THICKNESS: i32 = 2;
const THICKNESS_ACTIVE: i32 = 3;
/// A scale handle's tip: half its side, in pixels.
const TIP: i32 = 7;
/// An arrow's head, in pixels: how far it reaches past the arrow's end,
/// how far it starts before it, and half its width at the base.
const HEAD_AHEAD: f32 = 12.0;
const HEAD_BEHIND: f32 = 8.0;
const HEAD_HALF_WIDTH: f32 = 8.0;
/// The scale gizmo's middle box: half its side, in pixels.
const CENTRE_BOX: i32 = 9;
/// The move gizmo's middle box: half its side, in pixels.
const MOVE_BOX: i32 = 6;
/// The dot in the middle of the rotate gizmo: half its side, in pixels.
const CENTRE_DOT: i32 = 4;
/// A plane's square: from this far along each of its two axes to this far,
/// as parts of an arrow's length (from 0: two of its sides on the arrows).
const PLANE_NEAR: f32 = 0.0;
const PLANE_FAR: f32 = 0.5;
/// A square smaller than this on screen (seen edge on), in square pixels,
/// isn't drawn.
const SMALLEST_PLANE: f32 = 60.0;
/// How much of a square's colour covers what's under it: as drawn, and
/// under the pointer or dragged.
const PLANE_ALPHA: f32 = 0.45;
const PLANE_ALPHA_ACTIVE: f32 = 0.7;

const COLORS: [[u8; 3]; 3] = [[230, 70, 70], [100, 205, 85], [80, 130, 245]];
/// The handle under the pointer, or being dragged.
pub const ACTIVE: [u8; 3] = [255, 215, 60];
const CENTRE: [u8; 3] = [240, 240, 240];

/// The part of a gizmo the pointer takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handle {
    /// Axis 0, 1 or 2 of the gizmo's: its arrow, ring or scale handle.
    Axis(usize),
    /// The move gizmo's square for the plane across axis 0, 1 or 2 (the
    /// other two axes' plane: `Plane(2)` moves in X and Y).
    Plane(usize),
    /// The middle box: the scale gizmo's (scale evenly) or the move
    /// gizmo's (move in the plane facing the camera).
    Centre,
}

/// The gizmo on a point, seen through a camera.
#[derive(Debug, Clone, Copy)]
pub struct Gizmo {
    pub mode: GizmoMode,
    /// Where the entity is, in the world.
    pub origin: Vec3,
    /// Its axes, unit length in the world: the world's (translate, rotate),
    /// or the entity's own (scale).
    pub axes: [Vec3; 3],
    /// Where the camera is, and which way it looks (unit length).
    pub eye: Vec3,
    pub forward: Vec3,
    view_proj: Mat4,
    /// The frame, in pixels.
    size: Vec2,
    /// World units per pixel at the origin's depth.
    unit: f32,
}

impl Gizmo {
    pub fn new(mode: GizmoMode, origin: Vec3, axes: [Vec3; 3], camera: &Camera, size: Vec2) -> Self {
        let forward = (camera.target - camera.eye).normalize_or_zero();
        let depth = (origin - camera.eye).dot(forward).max(1e-4);
        let unit = 2.0 * depth * (camera.fov_y / 2.0).tan() / size.y.max(1.0);
        let view_proj = camera.view_proj(size.x / size.y.max(1.0));
        Self { mode, origin, axes, eye: camera.eye, forward, view_proj, size, unit }
    }

    /// The frame it's drawn on, in pixels.
    pub fn size(&self) -> Vec2 {
        self.size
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

    /// Axis `axis`'s arrow or scale handle on screen, from the centre to
    /// its tip (`None`: pointing at the camera, or behind it).
    pub fn line(&self, axis: usize) -> Option<(Vec2, Vec2)> {
        let centre = self.screen(self.origin)?;
        let tip = self.screen(self.origin + self.axes[axis] * LENGTH * self.unit)?;
        (centre.distance(tip) >= SHORTEST).then_some((centre, tip))
    }

    /// Axis `axis`'s ring on screen: points around it, the first again at
    /// the end (empty if any is behind the camera).
    pub fn ring(&self, axis: usize) -> Vec<Vec2> {
        let (u, v) = (self.axes[(axis + 1) % 3], self.axes[(axis + 2) % 3]);
        let radius = RADIUS * self.unit;
        let points: Option<Vec<Vec2>> = (0..=RING_POINTS)
            .map(|i| {
                let t = i as f32 / RING_POINTS as f32 * std::f32::consts::TAU;
                self.screen(self.origin + (u * t.cos() + v * t.sin()) * radius)
            })
            .collect();
        points.unwrap_or_default()
    }

    /// The move gizmo's square for the plane across axis `axis`, on
    /// screen: its four corners in order (`None`: seen edge on, behind
    /// the camera, or not moving).
    pub fn plane(&self, axis: usize) -> Option<[Vec2; 4]> {
        if self.mode != GizmoMode::Translate {
            return None;
        }
        let (u, v) = (self.axes[(axis + 1) % 3], self.axes[(axis + 2) % 3]);
        let length = LENGTH * self.unit;
        let corner = |a: f32, b: f32| self.screen(self.origin + (u * a + v * b) * length);
        let (n, f) = (PLANE_NEAR, PLANE_FAR);
        let corners = [corner(n, n)?, corner(f, n)?, corner(f, f)?, corner(n, f)?];
        (area(&corners) >= SMALLEST_PLANE).then_some(corners)
    }

    /// The handle under `pointer`, if any: a middle box, else a square the
    /// pointer is in, else the nearest arrow, ring or handle.
    pub fn hit(&self, pointer: Vec2) -> Option<Handle> {
        let centre_box = match self.mode {
            GizmoMode::Scale => Some(CENTRE_BOX),
            GizmoMode::Translate => Some(MOVE_BOX),
            GizmoMode::Rotate => None,
        };
        if let Some(half) = centre_box
            && let Some(centre) = self.screen(self.origin)
            && (pointer - centre).abs().max_element() <= half as f32 + 2.0
        {
            return Some(Handle::Centre);
        }
        if let Some(axis) = (0..3).find(|&axis| self.plane(axis).is_some_and(|q| inside(pointer, &q))) {
            return Some(Handle::Plane(axis));
        }
        (0..3)
            .filter_map(|axis| {
                let distance = match self.mode {
                    GizmoMode::Rotate => distance_to_polyline(pointer, &self.ring(axis)),
                    _ => self.line(axis).map(|(a, b)| distance_to_segment(pointer, a, b)),
                }?;
                (distance <= REACH).then_some((axis, distance))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(axis, _)| Handle::Axis(axis))
    }

    /// Where along the line through the origin in `direction` (world
    /// units from the origin) the pointer's ray passes nearest (`None`: the
    /// ray runs along it).
    pub fn along(&self, direction: Vec3, pointer: Vec2) -> Option<f32> {
        let (from, ray) = self.ray(pointer)?;
        // The nearest points of two lines: origin + direction·s, from + ray·t.
        let w = self.origin - from;
        let (a, b, c) = (direction.dot(direction), direction.dot(ray), ray.dot(ray));
        let (d, e) = (direction.dot(w), ray.dot(w));
        let denominator = a * c - b * b;
        (denominator.abs() > 1e-6 * a * c).then(|| (b * e - c * d) / denominator)
    }

    /// Where the pointer's ray meets the plane through the origin across
    /// `normal` (`None`: it runs along the plane, nearly, or meets it
    /// behind the camera).
    pub fn on_plane(&self, normal: Vec3, pointer: Vec2) -> Option<Vec3> {
        let (from, ray) = self.ray(pointer)?;
        let facing = ray.dot(normal);
        // Nearly along it, a pixel moves the point a long way off.
        if facing.abs() < 0.02 {
            return None;
        }
        let t = (self.origin - from).dot(normal) / facing;
        (t >= 0.0).then(|| from + ray * t)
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
    /// `active` highlighted (drawn last, so on top).
    pub fn draw(&self, pixels: &mut [u8], active: Option<Handle>) {
        let mut canvas = Canvas { pixels, width: self.size.x as i32, height: self.size.y as i32 };
        let on = |axis: usize| active == Some(Handle::Axis(axis));
        let color = |axis: usize| if on(axis) { ACTIVE } else { COLORS[axis] };
        let thickness = |axis: usize| if on(axis) { THICKNESS_ACTIVE } else { THICKNESS };
        let mut order = [0, 1, 2];
        order.sort_by_key(|&axis| active == Some(Handle::Plane(axis)));
        for axis in order {
            if let Some(corners) = self.plane(axis) {
                let (fill, alpha) = match active == Some(Handle::Plane(axis)) {
                    true => (ACTIVE, PLANE_ALPHA_ACTIVE),
                    false => (COLORS[axis], PLANE_ALPHA),
                };
                canvas.polygon(&corners, fill, alpha);
            }
        }
        order.sort_by_key(|&axis| active == Some(Handle::Axis(axis)));
        for axis in order {
            match self.mode {
                GizmoMode::Translate => {
                    let Some((from, to)) = self.line(axis) else { continue };
                    let along = (to - from).normalize();
                    let base = to - along * HEAD_BEHIND;
                    let side = along.perp() * HEAD_HALF_WIDTH;
                    canvas.line(from, base, thickness(axis), color(axis));
                    canvas.polygon(&[to + along * HEAD_AHEAD, base + side, base - side], color(axis), 1.0);
                }
                GizmoMode::Scale => {
                    let Some((from, to)) = self.line(axis) else { continue };
                    canvas.line(from, to, thickness(axis), color(axis));
                    canvas.square(to, TIP, color(axis));
                }
                GizmoMode::Rotate => {
                    for pair in self.ring(axis).windows(2) {
                        canvas.line(pair[0], pair[1], thickness(axis), color(axis));
                    }
                }
            }
        }
        if let Some(centre) = self.screen(self.origin) {
            let fill = if active == Some(Handle::Centre) { ACTIVE } else { CENTRE };
            match self.mode {
                GizmoMode::Scale => canvas.square(centre, CENTRE_BOX, fill),
                GizmoMode::Translate => canvas.square(centre, MOVE_BOX, fill),
                GizmoMode::Rotate => canvas.square(centre, CENTRE_DOT, CENTRE),
            }
        }
    }
}

/// A polygon's area on screen (its corners in order, either way round).
fn area(corners: &[Vec2]) -> f32 {
    let n = corners.len();
    (0..n).map(|i| corners[i].perp_dot(corners[(i + 1) % n])).sum::<f32>().abs() / 2.0
}

/// Whether `p` is inside a convex polygon (corners in order, either way
/// round): on the same side of every edge.
fn inside(p: Vec2, corners: &[Vec2]) -> bool {
    let n = corners.len();
    let sides = (0..n).map(|i| (corners[(i + 1) % n] - corners[i]).perp_dot(p - corners[i]));
    let (mut left, mut right) = (false, false);
    for side in sides {
        left |= side > 0.0;
        right |= side < 0.0;
    }
    !(left && right)
}

fn distance_to_segment(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let t = if ab.length_squared() > 0.0 { ((p - a).dot(ab) / ab.length_squared()).clamp(0.0, 1.0) } else { 0.0 };
    p.distance(a + ab * t)
}

fn distance_to_polyline(p: Vec2, points: &[Vec2]) -> Option<f32> {
    points.windows(2).map(|pair| distance_to_segment(p, pair[0], pair[1])).min_by(f32::total_cmp)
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

    /// A filled convex polygon (the pixels whose centres are inside it),
    /// `alpha` of `color` over what's there (1: covering it).
    fn polygon(&mut self, corners: &[Vec2], color: [u8; 3], alpha: f32) {
        if area(corners) < f32::EPSILON {
            return;
        }
        let low = corners.iter().fold(Vec2::INFINITY, |m, &c| m.min(c)).floor().max(Vec2::ZERO);
        let high = corners.iter().fold(Vec2::NEG_INFINITY, |m, &c| m.max(c)).ceil();
        let high = high.min(Vec2::new((self.width - 1) as f32, (self.height - 1) as f32));
        for y in low.y as i32..=high.y as i32 {
            for x in low.x as i32..=high.x as i32 {
                if !inside(Vec2::new(x as f32, y as f32), corners) {
                    continue;
                }
                let i = ((y * self.width + x) * 4) as usize;
                if let Some(pixel) = self.pixels.get_mut(i..i + 4) {
                    for (channel, &c) in pixel.iter_mut().zip(&color) {
                        *channel = (*channel as f32 + (c as f32 - *channel as f32) * alpha).round() as u8;
                    }
                    pixel[3] = 255;
                }
            }
        }
    }

    /// A line `2·radius + 1` pixels thick.
    fn line(&mut self, from: Vec2, to: Vec2, radius: i32, color: [u8; 3]) {
        let steps = (from.distance(to) * 2.0).ceil().clamp(1.0, 8192.0) as i32;
        for i in 0..=steps {
            self.square(from.lerp(to, i as f32 / steps as f32), radius, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: Vec2 = Vec2::new(300.0, 200.0);

    fn gizmo(mode: GizmoMode) -> Gizmo {
        let camera = Camera { eye: Vec3::new(4.0, 3.0, 6.0), target: Vec3::ZERO, ..Camera::default() };
        Gizmo::new(mode, Vec3::ZERO, AXES, &camera, SIZE)
    }

    #[test]
    fn the_origin_is_at_the_centre_and_each_arrow_is_taken_at_its_tip() {
        let gizmo = gizmo(GizmoMode::Translate);
        assert!(gizmo.screen(Vec3::ZERO).unwrap().distance(Vec2::new(150.0, 100.0)) < 1e-3);
        for axis in 0..3 {
            let (centre, tip) = gizmo.line(axis).expect("every arrow seen from here");
            assert!((centre.distance(tip) - LENGTH).abs() < 15.0, "about {LENGTH} px: {}", centre.distance(tip));
            assert_eq!(gizmo.hit(tip), Some(Handle::Axis(axis)));
        }
        assert_eq!(gizmo.hit(Vec2::new(5.0, 5.0)), None);
    }

    #[test]
    fn the_pointer_on_a_point_of_an_axis_finds_that_point() {
        let gizmo = gizmo(GizmoMode::Translate);
        for (axis, direction) in AXES.iter().enumerate() {
            let point = gizmo.screen(*direction * 1.5).unwrap();
            let along = gizmo.along(*direction, point).unwrap();
            assert!((along - 1.5).abs() < 1e-3, "axis {axis}: {along}");
        }
    }

    #[test]
    fn rings_are_taken_on_their_line_and_the_scale_box_in_the_middle() {
        let rotate = gizmo(GizmoMode::Rotate);
        for axis in 0..3 {
            let ring = rotate.ring(axis);
            assert_eq!(ring.len(), RING_POINTS + 1);
            // A point of the ring nearer to it than to the other two.
            let point = ring
                .iter()
                .copied()
                .max_by(|a, b| {
                    let spare = |p: Vec2| {
                        (0..3).filter(|&o| o != axis).map(|o| distance_to_polyline(p, &rotate.ring(o)).unwrap()).fold(f32::MAX, f32::min)
                    };
                    spare(*a).total_cmp(&spare(*b))
                })
                .unwrap();
            assert_eq!(rotate.hit(point), Some(Handle::Axis(axis)));
        }
        assert_eq!(rotate.hit(Vec2::new(150.0, 100.0)), None, "nothing in the middle of the rings");
        let scale = gizmo(GizmoMode::Scale);
        assert_eq!(scale.hit(Vec2::new(151.0, 99.0)), Some(Handle::Centre));
        assert_eq!(scale.hit(scale.line(0).unwrap().1), Some(Handle::Axis(0)));
    }

    #[test]
    fn the_squares_are_taken_inside_and_the_middle_box_moves_too() {
        let mover = gizmo(GizmoMode::Translate);
        for axis in 0..3 {
            let corners = mover.plane(axis).expect("every square seen from here");
            let middle = corners.iter().sum::<Vec2>() / 4.0;
            assert_eq!(mover.hit(middle), Some(Handle::Plane(axis)));
        }
        assert_eq!(mover.hit(Vec2::new(151.0, 99.0)), Some(Handle::Centre));
        assert!(gizmo(GizmoMode::Rotate).plane(0).is_none() && gizmo(GizmoMode::Scale).plane(0).is_none());
        // Where the pointer's ray meets a plane is on it.
        let at = mover.on_plane(Vec3::Y, Vec2::new(170.0, 120.0)).unwrap();
        assert!(at.y.abs() < 1e-4, "{at}");
    }

    #[test]
    fn a_square_seen_edge_on_isnt_there() {
        let camera = Camera { eye: Vec3::new(0.0, 0.0, 6.0), target: Vec3::ZERO, ..Camera::default() };
        let gizmo = Gizmo::new(GizmoMode::Translate, Vec3::ZERO, AXES, &camera, SIZE);
        assert!(gizmo.plane(0).is_none() && gizmo.plane(1).is_none(), "the YZ and XZ planes are edge on");
        assert!(gizmo.plane(2).is_some(), "the XY plane faces the camera");
    }

    #[test]
    fn drawn_in_the_axes_colours() {
        let at = |pixels: &[u8], p: Vec2| {
            let i = ((p.y.round() as usize) * SIZE.x as usize + p.x.round() as usize) * 4;
            [pixels[i], pixels[i + 1], pixels[i + 2]]
        };
        let translate = gizmo(GizmoMode::Translate);
        let mut pixels = vec![0; (SIZE.x * SIZE.y * 4.0) as usize];
        translate.draw(&mut pixels, Some(Handle::Axis(1)));
        assert_eq!(at(&pixels, translate.line(0).unwrap().1), COLORS[0]);
        assert_eq!(at(&pixels, translate.line(1).unwrap().1), ACTIVE);
        let rotate = gizmo(GizmoMode::Rotate);
        let mut pixels = vec![0; (SIZE.x * SIZE.y * 4.0) as usize];
        rotate.draw(&mut pixels, None);
        let lit = pixels.chunks(4).filter(|p| p[..3] == COLORS[2]).count();
        assert!(lit > 100, "the Z ring drawn: {lit} pixels");
    }
}

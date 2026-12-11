use glam::{Mat4, Vec3, camera};

/// A perspective camera: a component of the scene. The renderer looks
/// through the first entity's that has one (none: the default).
///
/// In a scene file: `[entity.Camera]` with any of `eye`, `target`, `up`,
/// `fov_y` (radians), `near`, `far`; the rest as the default.
#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Camera {
    pub eye: Vec3,
    pub target: Vec3,
    pub up: Vec3,
    /// Vertical field of view, in radians.
    pub fov_y: f32,
    pub near: f32,
    pub far: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            eye: Vec3::new(0.0, 2.0, 6.0),
            target: Vec3::ZERO,
            up: Vec3::Y,
            fov_y: 60f32.to_radians(),
            near: 0.1,
            far: 100.0,
        }
    }
}

impl Camera {
    /// World space -> view space (right-handed, camera looking down -Z).
    pub fn view(&self) -> Mat4 {
        camera::rh::view::look_at_mat4(self.eye, self.target, self.up)
    }

    /// View space -> clip space. wgpu's clip space matches the DirectX
    /// convention (depth 0..1, Y up), hence `proj::directx`.
    pub fn projection(&self, aspect: f32) -> Mat4 {
        camera::rh::proj::directx::perspective(self.fov_y, aspect, self.near, self.far)
    }

    /// Projection * view.
    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        self.projection(aspect) * self.view()
    }
}

impl okami_ecs::Component for Camera {}

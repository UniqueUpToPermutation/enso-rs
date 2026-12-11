use glam::{Mat4, Vec3, camera};

/// A perspective camera: a component of the scene. The renderer looks
/// through the first entity's that has one (none: the default).
///
/// In a scene file: `[entity.Camera]` with any of `eye`, `target`, `up`,
/// `fov_y` (radians), `near`, `far`, `exposure`, `tonemap`, `gamma`; the
/// rest as the default.
///
/// The scene is drawn in HDR (light may go past 1.0); `exposure` scales it
/// (in stops: +1 doubles it) and `tonemap` brings it into what the screen
/// shows (the `Tonemap` block, after the colour pass).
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
    /// Brightness before tone mapping, in stops: the picture times
    /// 2^exposure. 0 leaves it as drawn.
    pub exposure: f32,
    /// How HDR light becomes the screen's 0..1.
    pub tonemap: Tonemap,
    /// After tone mapping, the picture to the power 1 / gamma: above 1
    /// brightens the midtones, below 1 darkens them; black and white stay.
    /// 1 leaves it as tone mapped (the screen's own sRGB encoding is
    /// always applied as well).
    pub gamma: f32,
}

/// How the [`Camera`] turns the scene's HDR light into what the screen can
/// show (0..1 per channel). In a scene file: `tonemap = "aces"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Tonemap {
    /// Clipped at 1: what's brighter turns flat white (as before HDR).
    #[default]
    None,
    /// `x / (1 + x)`: never clips, but greys bright colours and flattens
    /// contrast.
    Reinhard,
    /// The ACES filmic curve (Narkowicz's fit): contrasty, saturated, bright
    /// colours bleach toward white.
    Aces,
    /// AgX (Blender's default): gentle, keeps bright colours' hue as they
    /// go to white.
    Agx,
    /// John Hable's filmic curve from Uncharted 2: a toe that deepens the
    /// darks and a long shoulder, white at 11.2 (after its built-in
    /// doubling: 5.6 as drawn). `tonemap = "uncharted2"`.
    Uncharted2,
}

impl Tonemap {
    /// The number the tone mapping shader switches on.
    pub(crate) fn index(self) -> u32 {
        self as u32
    }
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
            exposure: 0.0,
            tonemap: Tonemap::None,
            gamma: 1.0,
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

/// Where the camera's passes are culled from, instead of the scene's
/// [`Camera`]: the picture is still drawn through the `Camera`, but only
/// what this one sees is drawn in it (docs/design/visibility.md). A way to
/// look at culling from outside: its frustum is drawn as debug drawing
/// ([`ShowBounds`](crate::ShowBounds)). Only its placement and lens count
/// (`eye`, `target`, `up`, `fov_y`, `near`, `far`; the target's aspect).
///
/// Shadow cascades are fitted and culled as before, by the `Camera`: the
/// shadows stay right where the picture is drawn.
///
/// In a scene file: `[entity.CullCamera]` with `Camera`'s fields.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(transparent)]
pub struct CullCamera(pub Camera);

impl okami_ecs::Component for CullCamera {}

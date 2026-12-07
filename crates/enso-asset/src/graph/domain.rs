//! What a graph makes (`domain` in its file, docs/design/asset-graphs.md):
//! a shader for one of the renderer's passes (a material), or a texture,
//! baked when the content builds.

use std::fmt;

use crate::ShaderKind;

/// What a graph makes: see the [module docs](self).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Domain {
    /// A material: a shader for this pass, drawn every frame.
    Shader(ShaderKind),
    /// A texture: the graph run once per texel when the content builds,
    /// its `color` the texel's (a `.texture.toml`).
    Texture,
}

impl Domain {
    /// Every domain, in the order messages list them.
    pub const ALL: [Domain; 6] = [
        Self::Shader(ShaderKind::Mesh),
        Self::Shader(ShaderKind::Skinned),
        Self::Shader(ShaderKind::Sky),
        Self::Shader(ShaderKind::Sprite),
        Self::Shader(ShaderKind::Text),
        Self::Texture,
    ];

    /// As written in files: `"sprite"`, `"texture"`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Shader(kind) => kind.name(),
            Self::Texture => "texture",
        }
    }

    /// The pass it's a shader for (`None`: it isn't one).
    pub fn shader(self) -> Option<ShaderKind> {
        match self {
            Self::Shader(kind) => Some(kind),
            Self::Texture => None,
        }
    }

    pub fn is_texture(self) -> bool {
        self == Self::Texture
    }
}

impl From<ShaderKind> for Domain {
    fn from(kind: ShaderKind) -> Self {
        Self::Shader(kind)
    }
}

impl PartialEq<ShaderKind> for Domain {
    fn eq(&self, other: &ShaderKind) -> bool {
        *self == Domain::Shader(*other)
    }
}

impl fmt::Display for Domain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl std::str::FromStr for Domain {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, ()> {
        Self::ALL.into_iter().find(|d| d.name() == s).ok_or(())
    }
}

/// A texture graph's settings (`size`, `srgb`, `mips` in its file).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TextureSettings {
    /// Texels across and down.
    pub width: u32,
    pub height: u32,
    /// Its colours are sRGB (decoded when sampled); false for data
    /// (normal maps, masks, heights).
    pub srgb: bool,
    /// Generate the smaller levels.
    pub mips: bool,
}

impl Default for TextureSettings {
    fn default() -> Self {
        Self { width: 256, height: 256, srgb: true, mips: true }
    }
}

impl TextureSettings {
    /// The largest side a texture graph may ask for.
    pub const MAX_SIZE: u32 = 4096;
}

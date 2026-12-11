//! [`Texture`]: a texture's front end, and its data.

use okami_block::Tag;

use crate::{Asset, LoadRequest, Loaded, Release};

/// How a texture's texels are stored. Our own (no wgpu here); the
/// renderer maps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextureFormat {
    /// 8-bit RGBA, linear values (data: distances, normals, masks).
    Rgba8Unorm,
    /// 8-bit RGBA, sRGB-encoded colour (images).
    Rgba8UnormSrgb,
}

impl TextureFormat {
    pub fn bytes_per_texel(self) -> usize {
        match self {
            Self::Rgba8Unorm | Self::Rgba8UnormSrgb => 4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextureDimension {
    D2,
    D3,
}

/// A texture as everyone sees it: format and size, no texels. Known once
/// loaded ([`Resource::get`](crate::Resource::get)).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Texture {
    pub format: TextureFormat,
    pub dimension: TextureDimension,
    pub width: u32,
    pub height: u32,
    /// 1 for a 2D texture.
    pub depth: u32,
    /// Mip levels, the full size included (≥ 1).
    pub mips: u32,
}

impl Texture {
    /// A 2D texture.
    pub fn d2(format: TextureFormat, width: u32, height: u32, mips: u32) -> Self {
        Self { format, dimension: TextureDimension::D2, width, height, depth: 1, mips }
    }

    /// Mip `level`'s width, height and depth (each halved per level, at
    /// least 1; a 2D texture's depth stays 1).
    pub fn level_size(&self, level: u32) -> (u32, u32, u32) {
        let halve = |n: u32| n.checked_shr(level).unwrap_or(0).max(1);
        let depth = match self.dimension {
            TextureDimension::D2 => self.depth,
            TextureDimension::D3 => halve(self.depth),
        };
        (halve(self.width), halve(self.height), depth)
    }

    /// Mip `level`'s size in bytes, rows tightly packed.
    pub fn level_bytes(&self, level: u32) -> usize {
        let (w, h, d) = self.level_size(level);
        w as usize * h as usize * d as usize * self.format.bytes_per_texel()
    }
}

/// A texture's texels: one buffer per mip level, the full size first, rows
/// tightly packed (then layers of depth). Mailed once, in
/// [`Loaded<Texture>`](crate::Loaded).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextureData {
    pub levels: Vec<Vec<u8>>,
}

impl TextureData {
    /// Why `self` can't be uploaded as `texture`, if it can't (so a
    /// backend never trusts a file blindly): no size, no mips, or a level
    /// of the wrong length.
    pub fn check(&self, texture: &Texture) -> Result<(), String> {
        if texture.width == 0 || texture.height == 0 || texture.depth == 0 {
            return Err(format!("{}×{}×{} texture", texture.width, texture.height, texture.depth));
        }
        if texture.mips == 0 || self.levels.len() != texture.mips as usize {
            return Err(format!("{} mip levels of data for a texture with {}", self.levels.len(), texture.mips));
        }
        for (level, bytes) in self.levels.iter().enumerate() {
            let expected = texture.level_bytes(level as u32);
            if bytes.len() != expected {
                return Err(format!("mip {level}: {} bytes (expected {expected})", bytes.len()));
            }
        }
        Ok(())
    }
}

impl Asset for Texture {
    type Data = TextureData;
    const KIND: &'static str = "texture";
    const LOAD: Tag<LoadRequest<Self>> = Tag::named("okami_asset::texture::load");
    const LOADED: Tag<Loaded<Self>> = Tag::named("okami_asset::texture::loaded");
    const RELEASE: Tag<Release<Self>> = Tag::named("okami_asset::texture::release");
}

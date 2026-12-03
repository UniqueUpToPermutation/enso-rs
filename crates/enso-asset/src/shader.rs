//! [`Shader`]: a shader's front end (what it draws), and its WGSL
//! ([`ShaderData`]). Imported from `.wgsl` files
//! ([`ShaderImporter`](crate::import::ShaderImporter)).

use std::{fmt, str::FromStr};

use enso_block::Tag;
use serde::{Deserialize, Serialize};

use crate::{Asset, LoadRequest, Loaded, Release};

/// What a shader draws: which of the renderer's passes it's for, and so
/// which prelude it's compiled with and what it must define.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShaderKind {
    /// Static meshes.
    Mesh,
    /// Meshes that bend with a skeleton.
    Skinned,
    /// The background, behind everything.
    Sky,
    /// Camera-facing quads.
    Sprite,
    /// Text, from a font's atlas.
    Text,
}

impl ShaderKind {
    pub const ALL: [ShaderKind; 5] = [Self::Mesh, Self::Skinned, Self::Sky, Self::Sprite, Self::Text];

    /// As written in TOML: `"sprite"`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Mesh => "mesh",
            Self::Skinned => "skinned",
            Self::Sky => "sky",
            Self::Sprite => "sprite",
            Self::Text => "text",
        }
    }
}

impl fmt::Display for ShaderKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for ShaderKind {
    type Err = String;

    fn from_str(name: &str) -> Result<Self, String> {
        Self::ALL.into_iter().find(|kind| kind.name() == name).ok_or_else(|| {
            let names: Vec<_> = Self::ALL.iter().map(|kind| kind.name()).collect();
            format!("no shader kind {name:?} (one of {})", names.join(", "))
        })
    }
}

/// A shader as everyone sees it: what it draws. Its WGSL goes to the
/// renderer, which checks it (a compile error fails the shader's backend,
/// not the asset).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Shader {
    pub kind: ShaderKind,
}

/// A shader's WGSL source (the user's part; the renderer adds its prelude
/// for the kind). Mailed once, in [`Loaded<Shader>`](crate::Loaded).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShaderData {
    pub source: String,
}

impl Asset for Shader {
    type Data = ShaderData;
    const KIND: &'static str = "shader";
    const LOAD: Tag<LoadRequest<Self>> = Tag::named("enso_asset::shader::load");
    const LOADED: Tag<Loaded<Self>> = Tag::named("enso_asset::shader::loaded");
    const RELEASE: Tag<Release<Self>> = Tag::named("enso_asset::shader::release");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_by_name() {
        for kind in ShaderKind::ALL {
            assert_eq!(kind.name().parse(), Ok(kind));
        }
        assert!("sprites".parse::<ShaderKind>().unwrap_err().contains("one of mesh, skinned"));
    }
}

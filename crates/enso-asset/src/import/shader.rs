//! Shaders: `.wgsl` files. What a shader draws comes from a setting, per
//! file or folder (render-blocks.md §6):
//!
//! ```toml
//! # shaders.toml (a folder's defaults) or name.wgsl.toml (one file's)
//! kind = "sprite"   # mesh, skinned, sky, sprite or text; required
//! ```
//!
//! Compiling checks only that the kind is set and the file is UTF-8: the
//! renderer checks the WGSL itself, against its prelude for the kind.

use serde::{Deserialize, Serialize};

use super::{ContentError, Importer};
use crate::{Shader, ShaderData, ShaderKind};

/// Shaders: see the [module docs](self).
pub struct ShaderImporter;

/// How a shader is compiled.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ShaderParams {
    /// What it draws. No default: a shader without one doesn't compile.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<ShaderKind>,
}

impl ShaderParams {
    pub fn kind(kind: ShaderKind) -> Self {
        Self { kind: Some(kind) }
    }
}

/// The compiled file: the kind, then the source, as TOML.
#[derive(Serialize, Deserialize)]
struct Compiled {
    kind: ShaderKind,
    source: String,
}

/// A compiled shader file of `kind` holding `source`: what the material
/// compiler shares into the registry (`@shaders/<key>.shader`).
pub(crate) fn compiled_file(kind: ShaderKind, source: String) -> Result<Vec<u8>, ContentError> {
    let text = toml::to_string(&Compiled { kind, source }).map_err(|err| ContentError::Invalid(err.to_string()))?;
    Ok(text.into_bytes())
}

impl Importer for ShaderImporter {
    type Params = ShaderParams;
    type Asset = Shader;

    const KIND: &'static str = "shader";
    const CONFIG: &'static str = "shaders.toml";
    const EXTENSIONS: &'static [&'static str] = &["wgsl"];
    const OUTPUT: &'static str = "shader";
    const VERSION: u32 = 1;

    fn compile(source: &[u8], params: &ShaderParams) -> Result<Vec<u8>, ContentError> {
        let kind = params.kind.ok_or_else(|| {
            ContentError::Invalid(
                "no shader kind: set kind = \"mesh\", \"skinned\", \"sky\", \"sprite\" or \"text\" \
                 in shaders.toml or <file>.wgsl.toml"
                    .into(),
            )
        })?;
        let source =
            std::str::from_utf8(source).map_err(|err| ContentError::Invalid(format!("not UTF-8: {err}")))?.to_owned();
        let text = toml::to_string(&Compiled { kind, source }).map_err(|err| ContentError::Invalid(err.to_string()))?;
        Ok(text.into_bytes())
    }

    fn load(compiled: &[u8], _cx: &super::LoadContext) -> Result<(Shader, ShaderData), ContentError> {
        let text = std::str::from_utf8(compiled).map_err(|err| ContentError::Invalid(err.to_string()))?;
        let Compiled { kind, source } =
            toml::from_str(text).map_err(|err| ContentError::Invalid(err.message().to_owned()))?;
        Ok((Shader { kind }, ShaderData { source }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::{apply_overrides, import};

    const WGSL: &str = "@fragment fn fs_main() -> @location(0) vec4<f32> { return vec4(1.0); }\n";

    #[test]
    fn round_trips_kind_and_source() {
        let (shader, data) =
            import::<ShaderImporter>(WGSL.as_bytes(), &ShaderParams::kind(ShaderKind::Sprite), &Default::default()).unwrap();
        assert_eq!(shader.kind, ShaderKind::Sprite);
        assert_eq!(data.source, WGSL);
    }

    #[test]
    fn a_kind_is_required() {
        let err = ShaderImporter::compile(WGSL.as_bytes(), &ShaderParams::default()).unwrap_err();
        assert!(err.to_string().contains("no shader kind"), "{err}");
    }

    #[test]
    fn the_kind_comes_from_toml() {
        let overrides: toml::Table = "kind = \"sky\"".parse().unwrap();
        assert_eq!(apply_overrides(&ShaderParams::default(), &overrides), Ok(ShaderParams::kind(ShaderKind::Sky)));
        let typo: toml::Table = "kind = \"skies\"".parse().unwrap();
        assert!(apply_overrides(&ShaderParams::default(), &typo).is_err());
    }
}

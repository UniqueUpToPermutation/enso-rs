//! Shaders: made only by the material compiler (materials.md M7), which
//! shares each into the registry (`@shaders/<key>.shader`); there are no
//! shader source files. This importer loads those compiled files: the
//! kind, then the WGSL, as TOML.

use serde::{Deserialize, Serialize};

use super::{ContentError, Importer};
use crate::{Shader, ShaderData, ShaderKind};

/// Shaders: see the [module docs](self).
pub struct ShaderImporter;

/// Nothing to set: shaders have no sources.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ShaderParams {}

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
    /// None: shaders are generated (by the material compiler).
    const EXTENSIONS: &'static [&'static str] = &[];
    const OUTPUT: &'static str = "shader";
    const VERSION: u32 = 4; // 3: the okami_cutoff override (the rename); 4: lights' attenuation with shadows

    fn compile(_source: &[u8], _params: &ShaderParams) -> Result<Vec<u8>, ContentError> {
        Err(ContentError::Invalid(
            "shaders aren't written by hand: a material graph makes its own (materials.md M7)".into(),
        ))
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

    const WGSL: &str = "@fragment fn fs_main() -> @location(0) vec4<f32> { return vec4(1.0); }\n";

    #[test]
    fn a_compiled_file_round_trips() {
        let bytes = compiled_file(ShaderKind::Sprite, WGSL.to_owned()).unwrap();
        let (shader, data) = ShaderImporter::load(&bytes, &Default::default()).unwrap();
        assert_eq!(shader.kind, ShaderKind::Sprite);
        assert_eq!(data.source, WGSL);
    }

    #[test]
    fn there_are_no_shader_sources() {
        let err = ShaderImporter::compile(WGSL.as_bytes(), &ShaderParams::default()).unwrap_err();
        assert!(err.to_string().contains("material graph"), "{err}");
    }
}

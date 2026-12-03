//! Materials: `.material.toml` files (scenes.md S9). A shader, its
//! textures (bound to `texture0`.. in order) and the rest, by path:
//!
//! ```toml
//! shader = "shaders/lit.wgsl"
//! textures = ["textures/checker.png"]
//! blend = "opaque"          # opaque (the default), alpha or additive
//! double_sided = false
//! [defaults]                # values for the shader's `struct Material`
//! glow = 0.5                # a number: f32
//! glow_color = [0.2, 0.5, 0.9]   # two to four numbers: vec2..vec4
//! ```
//!
//! Compiling checks the file (its fields, paths and values) and keeps it
//! as it is; loading loads the shader and textures it names, which the
//! material holds. Whether the defaults fit the shader is the renderer's
//! to check (it knows the shader's fields).

use std::collections::BTreeMap;

use glam::{Vec2, Vec3, Vec4};
use serde::{Deserialize, Serialize};

use super::{ContentError, Importer, LoadContext, check_path};
use crate::{BlendMode, Material, MaterialData, ParamValue};

/// Materials: see the [module docs](self).
pub struct MaterialImporter;

/// Nothing to set: a material file says everything.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MaterialParams {}

/// A material file, and the compiled file (the same, checked).
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MaterialFile {
    shader: String,
    #[serde(default)]
    textures: Vec<String>,
    #[serde(default)]
    blend: BlendMode,
    #[serde(default)]
    double_sided: bool,
    #[serde(default)]
    defaults: BTreeMap<String, toml::Value>,
}

impl MaterialFile {
    fn read(bytes: &[u8]) -> Result<Self, ContentError> {
        let text = std::str::from_utf8(bytes).map_err(|err| ContentError::Invalid(format!("not UTF-8: {err}")))?;
        let file: Self = toml::from_str(text).map_err(|err| ContentError::Invalid(err.message().to_owned()))?;
        check_path(&file.shader)?;
        for texture in &file.textures {
            check_path(texture)?;
        }
        for (name, value) in &file.defaults {
            param(name, value)?;
        }
        Ok(file)
    }
}

/// A default's value: a number, or two to four.
fn param(name: &str, value: &toml::Value) -> Result<ParamValue, ContentError> {
    let number = |v: &toml::Value| match v {
        toml::Value::Float(f) => Some(*f as f32),
        toml::Value::Integer(i) => Some(*i as f32),
        _ => None,
    };
    let bad = || ContentError::Invalid(format!("default `{name}`: a number, or a list of two to four numbers"));
    if let Some(x) = number(value) {
        return Ok(ParamValue::F32(x));
    }
    let toml::Value::Array(items) = value else { return Err(bad()) };
    let v: Vec<f32> = items.iter().map(number).collect::<Option<_>>().ok_or_else(bad)?;
    Ok(match v[..] {
        [x, y] => ParamValue::Vec2(Vec2::new(x, y)),
        [x, y, z] => ParamValue::Vec3(Vec3::new(x, y, z)),
        [x, y, z, w] => ParamValue::Vec4(Vec4::new(x, y, z, w)),
        _ => return Err(bad()),
    })
}

impl Importer for MaterialImporter {
    type Params = MaterialParams;
    type Asset = Material;

    const KIND: &'static str = "material";
    const CONFIG: &'static str = "materials.toml";
    const EXTENSIONS: &'static [&'static str] = &["material.toml"];
    const OUTPUT: &'static str = "material";
    const VERSION: u32 = 1;

    fn compile(source: &[u8], _params: &MaterialParams) -> Result<Vec<u8>, ContentError> {
        let file = MaterialFile::read(source)?;
        let text = toml::to_string(&file).map_err(|err| ContentError::Invalid(err.to_string()))?;
        Ok(text.into_bytes())
    }

    fn load(compiled: &[u8], cx: &LoadContext) -> Result<(Material, MaterialData), ContentError> {
        let file = MaterialFile::read(compiled)?;
        let mut material =
            Material::new(cx.load(&file.shader)?).with_blend(file.blend).with_double_sided(file.double_sided);
        for texture in &file.textures {
            material = material.with_texture(cx.load(texture)?);
        }
        for (name, value) in &file.defaults {
            material = material.with_param(name, param(name, value)?);
        }
        let data = material.data();
        Ok((material, data))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compile(text: &str) -> Result<Vec<u8>, ContentError> {
        MaterialImporter::compile(text.as_bytes(), &MaterialParams::default())
    }

    #[test]
    fn a_file_is_checked() {
        assert!(compile("shader = \"a.wgsl\"\nblend = \"alpha\"\n[defaults]\nx = 1\nc = [1.0, 2.0, 3.0]").is_ok());
        let err = |text: &str| compile(text).unwrap_err().to_string();
        assert!(err("textures = []").contains("shader"), "the shader is required");
        assert!(err("shader = \"a.wgsl\"\nblend = \"glow\"").contains("glow"));
        assert!(err("shader = \"a.wgsl\"\ncolour = 1").contains("colour"), "unknown fields");
        assert!(err("shader = \"../a.wgsl\"").contains("content folder"));
        assert!(err("shader = \"a.wgsl\"\n[defaults]\nc = [1.0]").contains("`c`"));
        assert!(err("shader = \"a.wgsl\"\n[defaults]\nc = \"red\"").contains("`c`"));
    }

    #[test]
    fn without_a_shader_loader_it_fails() {
        let compiled = compile("shader = \"a.wgsl\"").unwrap();
        let err = MaterialImporter::load(&compiled, &LoadContext::default()).unwrap_err();
        assert!(err.to_string().contains("nothing loads a shader"), "{err}");
    }
}

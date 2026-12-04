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
//!
//! **A graph material** (docs/design/materials.md: a file with `domain =`,
//! parameters and nodes) is compiled by the material compiler
//! ([`crate::graph`]), reading the project's function files through the
//! build's context. Its shader goes to the **registry**: shared into
//! `@shaders/<key>.shader`, written once however many materials compute
//! the same thing. Its compiled file is the same kind as above: `shader =
//! "@shaders/<key>"`, the textures in slot order, `defaults` by slot field
//! (`s0`, ..), plus `parameters` (name → slot: `tint` → `s1`, for step 7's
//! names over shared shaders) and `instance` (the `struct Instance`
//! fields' defaults).

use std::collections::BTreeMap;

use glam::{Vec2, Vec3, Vec4};
use serde::{Deserialize, Serialize};

use super::{CompileContext, ContentError, Importer, LoadContext, check_path, shader};
use crate::{
    BlendMode, Material, MaterialData, ParamValue,
    graph::{self, CompiledMaterial, Constant, FunctionSource, GraphError, Library, MaterialGraph},
};

/// The registry's folder in the output: shader `<key>` is
/// `@shaders/<key>.shader`, which materials name `@shaders/<key>`.
pub const SHADERS: &str = "@shaders";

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
    /// A graph material's: each parameter's slot (`tint` → `s1`,
    /// `albedo` → `texture0`, `sway` → `i0`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    parameters: BTreeMap<String, String>,
    /// A graph material's: its `struct Instance` fields' defaults (`i0`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    instance: BTreeMap<String, toml::Value>,
}

impl MaterialFile {
    fn read(bytes: &[u8]) -> Result<Self, ContentError> {
        let text = std::str::from_utf8(bytes).map_err(|err| ContentError::Invalid(format!("not UTF-8: {err}")))?;
        let file: Self = toml::from_str(text).map_err(|err| ContentError::Invalid(err.message().to_owned()))?;
        check_path(&file.shader)?;
        for texture in &file.textures {
            check_path(texture)?;
        }
        for (name, value) in file.defaults.iter().chain(&file.instance) {
            param(name, value)?;
        }
        Ok(file)
    }
}

/// A graph material: compiled, its shader shared into the registry, and
/// its material file made.
fn compile_graph(text: &str, cx: &CompileContext) -> Result<MaterialFile, ContentError> {
    let broken = |errors: Vec<GraphError>| {
        let list: Vec<String> = errors.iter().map(ToString::to_string).collect();
        ContentError::Invalid(list.join("\n"))
    };
    let material = MaterialGraph::parse(text).map_err(broken)?;
    let compiled = graph::compile_material(&material, &Library::new(ContextFunctions(cx))).map_err(broken)?;
    let shader = format!("{SHADERS}/{}", compiled.key);
    cx.share(&format!("{shader}.shader"), shader::compiled_file(compiled.domain, registry_source(&compiled))?)?;

    let mut file = MaterialFile {
        shader,
        textures: Vec::new(),
        blend: material.blend,
        double_sided: material.double_sided,
        defaults: BTreeMap::new(),
        parameters: BTreeMap::new(),
        instance: BTreeMap::new(),
    };
    // Textures bind in slot order, and a material's list has no gaps: a
    // texture with no default (white) can't come before one with a path
    // until the renderer binds slots one by one (step 7).
    for (slot, texture) in compiled.textures.iter().enumerate() {
        file.parameters.insert(texture.parameter.clone(), format!("texture{slot}"));
        match &texture.default {
            Some(path) if file.textures.len() == slot => file.textures.push(path.clone()),
            Some(_) => {
                return Err(ContentError::Invalid(format!(
                    "texture `{}` has a default, but an earlier one (slot {}) has none: give that one a default \
                     (until materials step 7, a material's textures can't skip a slot)",
                    texture.parameter,
                    file.textures.len()
                )));
            }
            None => {}
        }
    }
    for slot in &compiled.uniforms {
        file.defaults.insert(slot.field.clone(), toml_value(&slot.value));
        if let Some(name) = &slot.parameter {
            file.parameters.insert(name.clone(), slot.field.clone());
        }
    }
    for slot in &compiled.instance {
        file.instance.insert(slot.field.clone(), toml_value(&slot.value));
        if let Some(name) = &slot.parameter {
            file.parameters.insert(name.clone(), slot.field.clone());
        }
    }
    Ok(file)
}

/// The registry shader's source: the WGSL, then the canonical graph it was
/// made from, as comments: two graphs whose keys collide give different
/// files, which the build refuses to merge.
fn registry_source(compiled: &CompiledMaterial) -> String {
    let mut source = compiled.wgsl.clone();
    source.push_str("\n// The canonical graph (the key is its hash):\n");
    for line in compiled.text.lines() {
        source.push_str("// ");
        source.push_str(line);
        source.push('\n');
    }
    source
}

/// A slot's value in a material file: a number, or two to four (a bool is
/// 0 or 1, as the shader stores it).
fn toml_value(value: &Constant) -> toml::Value {
    match value {
        Constant::Bool(b) => toml::Value::Float(if *b { 1.0 } else { 0.0 }),
        Constant::F32(v) => toml::Value::Float(f64::from(*v)),
        other => toml::Value::Array(other.floats().into_iter().map(|v| toml::Value::Float(f64::from(v))).collect()),
    }
}

/// The project's functions, read through the build's context (so each is
/// a dependency of the material).
struct ContextFunctions<'a>(&'a CompileContext);

impl FunctionSource for ContextFunctions<'_> {
    fn read(&self, path: &str) -> Result<String, String> {
        let bytes = self.0.read(&format!("{path}{}", graph::EXTENSION)).map_err(|err| match err {
            ContentError::Io { .. } => format!("no function at `{path}`"),
            other => other.to_string(),
        })?;
        String::from_utf8(bytes).map_err(|err| format!("`{path}`: not UTF-8: {err}"))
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
    const READS: &'static [&'static str] = &["function.toml"];

    fn compile(source: &[u8], params: &MaterialParams) -> Result<Vec<u8>, ContentError> {
        Self::compile_in(source, params, &CompileContext::detached())
    }

    fn compile_in(source: &[u8], _params: &MaterialParams, cx: &CompileContext) -> Result<Vec<u8>, ContentError> {
        let text = std::str::from_utf8(source).map_err(|err| ContentError::Invalid(format!("not UTF-8: {err}")))?;
        let is_graph = text.parse::<toml::Table>().is_ok_and(|table| table.contains_key("domain"));
        let file = if is_graph { compile_graph(text, cx)? } else { MaterialFile::read(source)? };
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
        for (field, value) in &file.instance {
            material = material.with_instance_param(field, param(field, value)?);
        }
        for (name, field) in &file.parameters {
            material = material.with_parameter(name, field);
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

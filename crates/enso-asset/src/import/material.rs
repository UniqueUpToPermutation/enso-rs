//! Materials: `.material.toml` files, each a **material graph**
//! (docs/design/materials.md: `domain`, parameters, nodes, outputs),
//! compiled by the material compiler ([`crate::graph`]), which reads the
//! project's function files through the compile's context. Its shader goes
//! to the **registry**: shared into `@shaders/<key>.shader`, written once
//! however many materials compute the same thing.
//!
//! The compiled file names it, and holds the material's bindings:
//!
//! ```toml
//! shader = "@shaders/9876adeda977428a"
//! textures = ["textures/checker.png", ""]   # by slot; "": none (white)
//! blend = "opaque"                          # opaque, alpha or additive
//! double_sided = false
//! [defaults]                # the shader's `struct Material`, by slot
//! s0 = 0.5                  # a number: f32
//! s1 = [0.2, 0.5, 0.9]      # two to four numbers: vec2..vec4
//! [instance]                # its `struct Instance` fields' defaults
//! i0 = 1.0
//! [parameters]              # name → slot
//! tint = "s1"
//! albedo = "texture0"
//! ```
//!
//! Loading loads the shader and textures it names, which the material
//! holds. Whether the values fit the shader is the renderer's to check.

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

/// The compiled file: see the [module docs](self).
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MaterialFile {
    shader: String,
    /// By slot; `""`: none.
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
        for texture in file.textures.iter().filter(|t| !t.is_empty()) {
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
    let material = MaterialGraph::parse(text).map_err(broken)?;
    compile_parsed(&material, cx)
}

fn broken(errors: Vec<GraphError>) -> ContentError {
    let list: Vec<String> = errors.iter().map(ToString::to_string).collect();
    ContentError::Invalid(list.join("\n"))
}

/// A material graph already parsed (perhaps changed: [`load_graph`]):
/// compiled, its shader shared, its material file made.
fn compile_parsed(material: &MaterialGraph, cx: &CompileContext) -> Result<MaterialFile, ContentError> {
    let Some(kind) = material.domain.shader() else {
        return Err(ContentError::Invalid(format!(
            "domain `{}` makes a texture: name the file `.texture.toml`",
            material.domain
        )));
    };
    let compiled = graph::compile_material(material, &Library::new(ContextFunctions(cx))).map_err(broken)?;
    let shader = format!("{SHADERS}/{}", compiled.key);
    cx.share(&format!("{shader}.shader"), shader::compiled_file(kind, registry_source(&compiled))?)?;

    let mut file = MaterialFile {
        shader,
        textures: Vec::new(),
        blend: material.blend,
        double_sided: material.double_sided,
        defaults: BTreeMap::new(),
        parameters: BTreeMap::new(),
        instance: BTreeMap::new(),
    };
    // Textures by slot; one without a default is "" (white), and trailing
    // ones are left out.
    for (slot, texture) in compiled.textures.iter().enumerate() {
        file.parameters.insert(texture.parameter.clone(), format!("texture{slot}"));
        file.textures.push(texture.default.clone().unwrap_or_default());
    }
    while file.textures.last().is_some_and(String::is_empty) {
        file.textures.pop();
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
pub(crate) struct ContextFunctions<'a>(pub(crate) &'a CompileContext);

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
        let table = text.parse::<toml::Table>().map_err(|err| ContentError::Invalid(err.message().to_owned()))?;
        if !table.contains_key("domain") {
            let hint = if table.contains_key("shader") {
                ": hand-written shaders are gone (materials.md M7); write the shader's work as the material's graph"
            } else {
                ""
            };
            return Err(ContentError::Invalid(format!(
                "a material is a graph: it needs a `domain` (mesh, skinned, sky, sprite or text){hint}"
            )));
        }
        let file = compile_graph(text, cx)?;
        let text = toml::to_string(&file).map_err(|err| ContentError::Invalid(err.to_string()))?;
        Ok(text.into_bytes())
    }

    fn load(compiled: &[u8], cx: &LoadContext) -> Result<(Material, MaterialData), ContentError> {
        let file = MaterialFile::read(compiled)?;
        let mut material =
            Material::new(cx.load(&file.shader)?).with_blend(file.blend).with_double_sided(file.double_sided);
        for texture in &file.textures {
            material.textures.push(if texture.is_empty() { None } else { Some(cx.load(texture)?) });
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

/// `material` (a graph in memory, not a file: the preview's view of a
/// node, [`graph::view_node`]) compiled with `root`'s functions and loaded
/// through `cx`, as [`load_file`](super::load_file) loads a file of
/// `root`: its shader kept in `cx` as a generated file.
pub fn load_graph(root: &std::path::Path, material: &MaterialGraph, cx: &LoadContext) -> Result<Material, ContentError> {
    let compile = CompileContext::new(root);
    let file = compile_parsed(material, &compile)?;
    for (path, bytes) in compile.finish().shared {
        cx.add_generated(&path, bytes);
    }
    let text = toml::to_string(&file).map_err(|err| ContentError::Invalid(err.to_string()))?;
    MaterialImporter::load(text.as_bytes(), cx).map(|(material, _)| material)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compile(text: &str) -> Result<Vec<u8>, ContentError> {
        MaterialImporter::compile(text.as_bytes(), &MaterialParams::default())
    }

    #[test]
    fn a_material_is_a_graph() {
        let err = |text: &str| compile(text).unwrap_err().to_string();
        assert!(err("shader = \"a.wgsl\"").contains("hand-written shaders are gone"));
        assert!(err("blend = \"alpha\"").contains("needs a `domain`"));
        let bad_blend = err("domain = \"mesh\"\nblend = \"glow\"\n[output]\ncolor = [1.0, 0.0, 0.0]");
        assert!(bad_blend.contains("`blend` is"), "{bad_blend}");
        assert!(compile("domain = \"mesh\"\n[output]\ncolor = [1.0, 0.0, 0.0]").is_ok());
    }

    #[test]
    fn textures_keep_their_slots() {
        let text = "domain = \"mesh\"\n[parameters]\na = { type = \"texture\" }\nb = { type = \"texture\", default = \"b.png\" }\nc = { type = \"texture\" }\n[output]\ncolor = { op = \"add\", a = { op = \"sample\", texture = \"a\", uv = \"uv\" }, b = { op = \"add\", a = { op = \"sample\", texture = \"b\", uv = \"uv\" }, b = { op = \"sample\", texture = \"c\", uv = \"uv\" } } }\n";
        let file = MaterialFile::read(&compile(text).unwrap()).unwrap();
        assert_eq!(file.textures, ["", "b.png"], "a gap before, none after");
        assert_eq!(file.parameters["c"], "texture2");
    }

    #[test]
    fn a_compiled_file_is_checked_when_loaded() {
        let err =
            |text: &str| MaterialImporter::load(text.as_bytes(), &LoadContext::default()).unwrap_err().to_string();
        assert!(err("textures = []").contains("shader"), "the shader is required");
        assert!(err("shader = \"@shaders/a\"\ncolour = 1").contains("colour"), "unknown fields");
        assert!(err("shader = \"../a\"").contains("content folder"));
        assert!(err("shader = \"@shaders/a\"\n[defaults]\nc = [1.0]").contains("`c`"));
        assert!(err("shader = \"@shaders/a\"").contains("nothing loads a shader"));
    }
}

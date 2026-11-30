//! Describing importers' parameters for editors (the content browser's
//! property inspector): [`Importers::schema`], printed by
//! `enso-content-builder --describe`.

use enso_protocol::content::{ContentKind, ContentSchema, PropertyEditor, PropertySchema, PropertyValue};
use serde::Serialize;

use crate::{Importer, Importers};

/// `params`' top-level fields as properties, in declaration order: name,
/// type and default from its TOML form, plain editors, no docs. Fields
/// TOML can't hold as one value (tables, arrays) are left out: they can
/// still be set by hand in the files.
///
/// Importers usually start from this and add docs and ranges with
/// [`PropertiesExt`].
pub fn infer_properties<P: Serialize>(params: &P) -> Vec<PropertySchema> {
    // Through toml_edit, which keeps the keys in the order they were
    // written (declaration order); `toml::Table` would sort them.
    let Ok(text) = toml::to_string(params) else { return Vec::new() };
    let Ok(doc) = text.parse::<toml_edit::DocumentMut>() else { return Vec::new() };
    doc.iter()
        .filter_map(|(name, item)| {
            let default = match item.as_value()? {
                toml_edit::Value::Boolean(b) => PropertyValue::Bool(*b.value()),
                toml_edit::Value::Integer(i) => PropertyValue::Int(*i.value()),
                toml_edit::Value::Float(f) => PropertyValue::Float(*f.value()),
                toml_edit::Value::String(s) => PropertyValue::Text(s.value().clone()),
                _ => return None,
            };
            Some(PropertySchema {
                name: name.to_owned(),
                label: None,
                doc: String::new(),
                editor: PropertyEditor::for_value(&default),
                default,
            })
        })
        .collect()
}

/// Refining inferred properties by name. Names that aren't there are
/// ignored (a test should catch them: see the importers' tests).
pub trait PropertiesExt {
    /// Set a property's description.
    fn doc(self, name: &str, doc: &str) -> Self;
    /// Set how a property is edited.
    fn editor(self, name: &str, editor: PropertyEditor) -> Self;
    /// Name it for editors (when the key made readable isn't right).
    fn label(self, name: &str, label: &str) -> Self;
}

impl PropertiesExt for Vec<PropertySchema> {
    fn doc(mut self, name: &str, doc: &str) -> Self {
        if let Some(p) = self.iter_mut().find(|p| p.name == name) {
            p.doc = doc.to_owned();
        }
        self
    }

    fn editor(mut self, name: &str, editor: PropertyEditor) -> Self {
        if let Some(p) = self.iter_mut().find(|p| p.name == name) {
            p.editor = editor;
        }
        self
    }

    fn label(mut self, name: &str, label: &str) -> Self {
        if let Some(p) = self.iter_mut().find(|p| p.name == name) {
            p.label = Some(label.to_owned());
        }
        self
    }
}

/// One importer, described.
pub(crate) fn describe<I: Importer>() -> ContentKind {
    ContentKind {
        kind: I::KIND.to_owned(),
        config: I::CONFIG.to_owned(),
        extensions: I::EXTENSIONS.iter().map(|e| (*e).to_owned()).collect(),
        output: I::OUTPUT.to_owned(),
        properties: I::properties(),
    }
}

impl Importers {
    /// What each importer takes and what can be set, for editors.
    pub fn schema(&self) -> ContentSchema {
        ContentSchema { kinds: self.list.iter().map(|i| i.describe()).collect() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Serialize, Default)]
    struct Params {
        on: bool,
        count: u32,
        scale: f64,
        name: String,
        nested: Vec<u8>,
    }

    #[test]
    fn infers_types_and_defaults() {
        let props = infer_properties(&Params { count: 3, ..Default::default() }).doc("count", "How many.");
        let names: Vec<_> = props.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["on", "count", "scale", "name"], "declaration order; the list is left out");
        assert_eq!(props[1].default, PropertyValue::Int(3));
        assert_eq!(props[1].doc, "How many.");
        assert_eq!(props[2].editor, PropertyEditor::Float { min: None, max: None });
    }

    /// Every built-in property is documented, and docs name real fields.
    #[test]
    fn builtin_schema() {
        let schema = Importers::builtin().schema();
        let kinds: Vec<_> = schema.kinds.iter().map(|k| k.kind.as_str()).collect();
        assert_eq!(kinds, ["texture", "font"]);
        for kind in &schema.kinds {
            for p in &kind.properties {
                assert!(!p.doc.is_empty(), "{}.{} has no doc", kind.kind, p.name);
            }
        }
        assert_eq!(schema.kind_for_extension("PNG").unwrap().config, "textures.toml");
    }
}

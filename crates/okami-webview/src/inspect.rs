//! What the VS Code **Properties** view shows for a content browser, on
//! the wire: the content browser describes its inspector
//! ([`InspectModel`]: a header and one section per layer being edited,
//! each with its rows) whenever it changes, and the Properties view sends
//! back what the user changed ([`InspectChange`]). The browser keeps the
//! state (files, pending writes, undo), so the Properties view only draws.
//!
//! ```text
//! content browser ──inspect { model }──▶ extension ──inspect { model }──▶ Properties
//!                 ◀──inspect_change { change }── extension ◀──inspect_change { change }──
//! ```
//!
//! A change names the settings file it's for (not "what's selected"), so
//! the Properties view's own undo history can send one later and it still
//! lands in the right place.

use okami_protocol::content::{PropertySchema, PropertyValue};
use serde::{Deserialize, Serialize};

/// The Properties view's content for a content browser.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct InspectModel {
    /// The selected file's name, or the folder shown (`content/ui`).
    pub title: String,
    /// The selected file's path, for its Open button (a folder has none).
    #[serde(default)]
    pub open: Option<String>,
    /// Small print under the title: kind, size, dimensions.
    #[serde(default)]
    pub facts: Vec<String>,
    /// A file whose preview to show (the Properties view asks for its bytes).
    #[serde(default)]
    pub preview: Option<PreviewRef>,
    /// Instead of sections: why there's nothing to edit (waiting for the
    /// importers, no importer for this file, ...).
    #[serde(default)]
    pub notice: Option<Notice>,
    #[serde(default)]
    pub sections: Vec<Section>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PreviewRef {
    pub path: String,
    pub mtime: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Notice {
    pub text: String,
    /// Shown as an error, with a Try Again button (`describe`).
    #[serde(default)]
    pub error: bool,
    /// Still waiting (a spinner).
    #[serde(default)]
    pub busy: bool,
}

/// One kind's settings for the layer being edited.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Section {
    /// The importer: `texture`.
    pub kind: String,
    /// A heading (folders have a section per kind); `None`: no heading.
    #[serde(default)]
    pub heading: Option<String>,
    /// The file being edited (`None`: the folder shown).
    #[serde(default)]
    pub target: Option<String>,
    /// The settings file this section edits, for messages.
    pub file: String,
    /// Files above that couldn't be read.
    #[serde(default)]
    pub warnings: Vec<String>,
    /// The edited file can't be read: no rows, this instead.
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub rows: Vec<Row>,
    /// Keys in the file no property has (the build will fail on them).
    #[serde(default)]
    pub unknown: Vec<String>,
}

/// One property: what [`okami_ui::Property`] needs, owned.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Row {
    pub schema: PropertySchema,
    pub inherited: PropertyValue,
    pub inherited_from: String,
    #[serde(default)]
    pub own: Option<PropertyValue>,
}

impl Row {
    pub fn property(&self) -> okami_ui::Property<'_> {
        okami_ui::Property {
            schema: &self.schema,
            inherited: self.inherited.clone(),
            inherited_from: self.inherited_from.clone(),
            own: self.own.clone(),
        }
    }
}

/// What the user changed in the Properties view: set `name` in the
/// settings file `file` (of importer `kind`) to `value`, or (`None`) stop
/// setting it there.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InspectChange {
    pub kind: String,
    pub file: String,
    pub name: String,
    #[serde(default)]
    pub value: Option<PropertyValue>,
}

impl InspectChange {
    pub fn new(section: &Section, change: &okami_ui::PropertyChange) -> Self {
        let (name, value) = match change {
            okami_ui::PropertyChange::Set { name, value } => (name.clone(), Some(value.clone())),
            okami_ui::PropertyChange::Reset { name } => (name.clone(), None),
        };
        Self { kind: section.kind.clone(), file: section.file.clone(), name, value }
    }

    /// Set `name` in `file` to `value` (`None`: stop setting it).
    pub fn set(kind: &str, file: &str, name: &str, value: Option<PropertyValue>) -> Self {
        Self { kind: kind.to_owned(), file: file.to_owned(), name: name.to_owned(), value }
    }

    pub fn property_change(&self) -> okami_ui::PropertyChange {
        match &self.value {
            Some(value) => okami_ui::PropertyChange::Set { name: self.name.clone(), value: value.clone() },
            None => okami_ui::PropertyChange::Reset { name: self.name.clone() },
        }
    }
}

#[cfg(test)]
mod tests {
    use okami_protocol::content::PropertyEditor;

    use super::*;

    #[test]
    fn changes_round_trip() {
        let section = Section {
            kind: "texture".into(),
            heading: None,
            target: Some("a.png".into()),
            file: "a.png.toml".into(),
            warnings: vec![],
            error: None,
            rows: vec![Row {
                schema: PropertySchema {
                    name: "mips".into(),
                    label: None,
                    doc: String::new(),
                    default: PropertyValue::Bool(true),
                    editor: PropertyEditor::Bool,
                },
                inherited: PropertyValue::Bool(true),
                inherited_from: "default".into(),
                own: None,
            }],
            unknown: vec![],
        };
        for change in [
            okami_ui::PropertyChange::Set { name: "mips".into(), value: PropertyValue::Bool(false) },
            okami_ui::PropertyChange::Reset { name: "mips".into() },
        ] {
            let wire = InspectChange::new(&section, &change);
            let back: InspectChange = serde_json::from_str(&serde_json::to_string(&wire).unwrap()).unwrap();
            assert_eq!(back.property_change(), change);
            assert_eq!(back.file, "a.png.toml");
        }
        let model = InspectModel { title: "a.png".into(), sections: vec![section], ..Default::default() };
        let back: InspectModel = serde_json::from_str(&serde_json::to_string(&model).unwrap()).unwrap();
        assert_eq!(back, model);
    }
}

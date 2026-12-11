//! A project's **live settings** in the Properties view: the module
//! settings that can change while it runs (render's shadows, ...), which
//! the scene editor's helper describes (`SettingsSection`s) and the
//! extension sends with `config/engine.toml`'s text. Values are read from
//! that text (`[modules.<module>.<path>]`); an edit makes the file's new
//! text here, with `toml_edit` (its comments and layout kept), and posts
//! it back for the extension to write: one edit, one undo there.

use egui::{RichText, Ui};
use okami_protocol::{content::PropertyValue, scene::SettingsSection};
use okami_ui::{Property, PropertyChange, PropertyInspector, icons};
use toml_edit::{DocumentMut, Item, Table, Value};

/// The project's live settings, as Properties shows them.
pub struct SettingsView {
    /// What the view is headed with (the project's name).
    title: String,
    sections: Vec<SettingsSection>,
    /// `config/engine.toml` as it is now.
    text: String,
    /// It doesn't read: shown, nothing editable.
    error: Option<String>,
    /// Shown while there are no sections: they're being read, or why not.
    note: Option<String>,
    doc: DocumentMut,
    /// New texts for the file, made by edits since last taken.
    edits: Vec<String>,
}

impl SettingsView {
    pub fn new(title: String, sections: Vec<SettingsSection>, text: String, note: Option<String>) -> Self {
        let mut view = Self { title, sections, text: String::new(), error: None, note, doc: DocumentMut::new(), edits: Vec::new() };
        view.set_text(text);
        view
    }

    /// The same project's settings again (the file changed, or the schema
    /// came): what's typed in a field stays, being the inspector's.
    pub fn set(&mut self, title: String, sections: Vec<SettingsSection>, text: String, note: Option<String>) {
        self.title = title;
        self.sections = sections;
        self.note = note;
        self.set_text(text);
    }

    fn set_text(&mut self, text: String) {
        match text.parse::<DocumentMut>() {
            Ok(doc) => {
                self.doc = doc;
                self.error = None;
            }
            Err(err) => self.error = Some(format!("config/engine.toml doesn't read: {err}")),
        }
        self.text = text;
    }

    pub fn take_edits(&mut self) -> Vec<String> {
        std::mem::take(&mut self.edits)
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        ui.label(RichText::new(&self.title).heading());
        ui.weak("Project settings: config/engine.toml");
        ui.separator();
        if let Some(err) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, err);
            return;
        }
        if self.sections.is_empty() {
            ui.weak(self.note.as_deref().unwrap_or("This project's settings haven't been read yet."));
            return;
        }
        ui.weak(format!("Click {} to modify a value. Shown at once in the scene editor; a running game gets them when restarted.", icons::EDIT));
        ui.add_space(4.0);
        let mut changes = Vec::new();
        for (i, section) in self.sections.iter().enumerate() {
            egui::CollapsingHeader::new(RichText::new(&section.title).strong())
                .id_salt(("settings", i))
                .default_open(true)
                .show(ui, |ui| {
                    let file = format!("[{}]", table_path(section).join("."));
                    let table = section_table(&self.doc, section);
                    let rows: Vec<Property<'_>> = section
                        .properties
                        .iter()
                        .map(|schema| Property {
                            schema,
                            inherited: schema.default.clone(),
                            inherited_from: "the engine's default".to_owned(),
                            own: table.and_then(|t| t.get(&schema.name)).and_then(read_value).map(|v| like(&schema.default, v)),
                        })
                        .collect();
                    for change in PropertyInspector::new(("settings", &file)).show(ui, &rows) {
                        changes.push((i, change));
                    }
                });
        }
        for (i, change) in changes {
            let section = self.sections[i].clone();
            self.apply(&section, &change);
        }
    }

    /// Writes `change` into the text, as one edit.
    fn apply(&mut self, section: &SettingsSection, change: &PropertyChange) {
        let mut doc = self.doc.clone();
        edit(&mut doc, section, change);
        let text = doc.to_string();
        if text != self.text {
            self.set_text(text.clone());
            self.edits.push(text);
        }
    }
}

/// `modules.<module>.<path...>`: where a section's values are.
fn table_path(section: &SettingsSection) -> Vec<String> {
    let mut path = vec!["modules".to_owned(), section.module.clone()];
    path.extend(section.path.iter().cloned());
    path
}

fn section_table<'a>(doc: &'a DocumentMut, section: &SettingsSection) -> Option<&'a Table> {
    let mut table = doc.as_table();
    for key in table_path(section) {
        table = table.get(&key)?.as_table()?;
    }
    Some(table)
}

/// A TOML value as a property's (a whole number in a float's place is read
/// as one: `distance = 40`).
fn read_value(item: &Item) -> Option<PropertyValue> {
    match item.as_value()? {
        Value::Boolean(b) => Some(PropertyValue::Bool(*b.value())),
        Value::Integer(i) => Some(PropertyValue::Int(*i.value())),
        Value::Float(f) => Some(PropertyValue::Float(*f.value())),
        Value::String(s) => Some(PropertyValue::Text(s.value().clone())),
        _ => None,
    }
}

/// `value` as the type of `default`, where TOML wrote it otherwise (`40`
/// for a float): the inspector edits a property as its default's type.
fn like(default: &PropertyValue, value: PropertyValue) -> PropertyValue {
    match (default, value) {
        (PropertyValue::Float(_), PropertyValue::Int(i)) => PropertyValue::Float(i as f64),
        (_, value) => value,
    }
}

/// Sets (or, reset, removes) the change's key in the section's table,
/// making the tables on the way as headers of their own
/// (`[modules.render.shadows]`, not `modules = { ... }`).
fn edit(doc: &mut DocumentMut, section: &SettingsSection, change: &PropertyChange) {
    let path = table_path(section);
    match change {
        PropertyChange::Set { name, value } => {
            let mut table = doc.as_table_mut();
            for key in &path {
                let item = table.entry(key).or_insert_with(|| {
                    let mut t = Table::new();
                    t.set_implicit(true);
                    Item::Table(t)
                });
                if !item.is_table() {
                    // A value where a table belongs (`shadows = 3`): replaced.
                    *item = Item::Table(Table::new());
                }
                table = item.as_table_mut().expect("made a table above");
            }
            // The last table holds values: shown as a header of its own.
            table.set_implicit(false);
            let value = match value {
                PropertyValue::Bool(b) => Value::from(*b),
                PropertyValue::Int(i) => Value::from(*i),
                PropertyValue::Float(f) => Value::from(*f),
                PropertyValue::Text(s) => Value::from(s.as_str()),
            };
            match table.get_mut(name).and_then(Item::as_value_mut) {
                // Its comment and spacing stay.
                Some(old) => {
                    let decor = old.decor().clone();
                    *old = value;
                    *old.decor_mut() = decor;
                }
                None => {
                    table.insert(name, Item::Value(value));
                }
            }
        }
        PropertyChange::Reset { name } => {
            remove(doc.as_table_mut(), &path, name);
        }
    }
}

/// Removes `name` from the table at `path`, and then any table on the way
/// it leaves empty (an empty `[modules.render.shadows]` isn't left
/// behind). Returns whether `table` itself is empty now.
fn remove(table: &mut Table, path: &[String], name: &str) -> bool {
    match path.split_first() {
        None => {
            table.remove(name);
        }
        Some((key, rest)) => {
            let Some(inner) = table.get_mut(key).and_then(Item::as_table_mut) else { return false };
            if remove(inner, rest, name) {
                table.remove(key);
            }
        }
    }
    table.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use okami_protocol::content::{PropertyEditor, PropertySchema};

    fn shadows() -> SettingsSection {
        let schema = |name: &str, default| PropertySchema {
            name: name.to_owned(),
            label: None,
            doc: String::new(),
            default,
            editor: PropertyEditor::Float { min: None, max: None },
        };
        SettingsSection {
            module: "render".to_owned(),
            path: vec!["shadows".to_owned()],
            title: "Shadows".to_owned(),
            properties: vec![schema("distance", PropertyValue::Float(30.0)), schema("cascades", PropertyValue::Int(4))],
        }
    }

    fn set(text: &str, name: &str, value: PropertyValue) -> String {
        let mut doc: DocumentMut = text.parse().unwrap();
        edit(&mut doc, &shadows(), &PropertyChange::Set { name: name.to_owned(), value });
        doc.to_string()
    }

    #[test]
    fn a_missing_table_is_made_under_the_others() {
        let text = "[engine]\nmodules = [\"render\"]\n\n[modules.render]\nvsync = true\n";
        assert_eq!(
            set(text, "distance", PropertyValue::Float(40.0)),
            "[engine]\nmodules = [\"render\"]\n\n[modules.render]\nvsync = true\n\n[modules.render.shadows]\ndistance = 40.0\n"
        );
        // No render table at all: only the one that holds values is shown.
        assert_eq!(set("[engine]\n", "cascades", PropertyValue::Int(2)), "[engine]\n\n[modules.render.shadows]\ncascades = 2\n");
    }

    #[test]
    fn a_value_is_replaced_in_place_and_its_comment_kept() {
        let text = "[modules.render.shadows]\ndistance = 30.0 # how far\ncascades = 4\n";
        assert_eq!(
            set(text, "distance", PropertyValue::Float(12.5)),
            "[modules.render.shadows]\ndistance = 12.5 # how far\ncascades = 4\n"
        );
        let mut doc: DocumentMut = text.parse().unwrap();
        edit(&mut doc, &shadows(), &PropertyChange::Reset { name: "cascades".to_owned() });
        assert_eq!(doc.to_string(), "[modules.render.shadows]\ndistance = 30.0 # how far\n");
    }

    #[test]
    fn resetting_the_last_value_removes_the_tables_it_leaves_empty() {
        let reset = |text: &str| {
            let mut doc: DocumentMut = text.parse().unwrap();
            edit(&mut doc, &shadows(), &PropertyChange::Reset { name: "distance".to_owned() });
            doc.to_string()
        };
        assert_eq!(reset("[engine]\nmodules = []\n\n[modules.render.shadows]\ndistance = 40.0\n"), "[engine]\nmodules = []\n");
        // A table with something else in it stays.
        assert_eq!(
            reset("[modules.render]\nvsync = true\n\n[modules.render.shadows]\ndistance = 40.0\n"),
            "[modules.render]\nvsync = true\n"
        );
    }

    #[test]
    fn values_are_read_from_the_text_and_an_edit_posts_the_new_text() {
        let text = "[modules.render.shadows]\ndistance = 40\n";
        let view = SettingsView::new("lights".into(), vec![shadows()], text.into(), None);
        let table = section_table(&view.doc, &view.sections[0]).unwrap();
        assert_eq!(table.get("distance").and_then(read_value), Some(PropertyValue::Int(40)));
        assert_eq!(table.get("cascades").and_then(read_value), None);

        let mut view = view;
        view.apply(&shadows(), &PropertyChange::Set { name: "cascades".into(), value: PropertyValue::Int(2) });
        assert_eq!(view.take_edits(), ["[modules.render.shadows]\ndistance = 40\ncascades = 2\n"]);
        // The same value again changes nothing: no edit.
        view.apply(&shadows(), &PropertyChange::Set { name: "cascades".into(), value: PropertyValue::Int(2) });
        assert!(view.take_edits().is_empty());
    }

    #[test]
    fn a_text_that_doesnt_read_is_shown_not_edited() {
        let view = SettingsView::new("x".into(), vec![shadows()], "[modules\n".into(), None);
        assert!(view.error.is_some());
    }
}

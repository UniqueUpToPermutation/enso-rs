//! What the VS Code **Properties** view shows for a scene editor
//! (docs/design/scene-editor.md): the selected entity, its name and its
//! components, each value with an editor chosen by its value (the scene
//! file has no schemas yet): a switch, a number, a row of numbers (a
//! colour swatch too for a `color`), a text box. Values the editors can't
//! hold (an inline table, a list of names) are shown as written, edited in
//! the text. The scene editor reads the model from the file's text and
//! writes the changes back into it.
//!
//! ```text
//! scene editor ──entity { model?, source }──▶ extension ──▶ Properties
//!              ◀──entity_change { entity, change, source }── extension ◀──
//! ```
//!
//! A change is applied to the view's own copy at once (a dragged number
//! follows the pointer); the scene editor sends the model again once the
//! text has it.

use egui::{RichText, Ui};
use enso_ui::{humanize, icons};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A scene editor's selected entity, as its file has it.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct EntityModel {
    /// The scene file's name (shown).
    #[serde(default)]
    pub file: String,
    /// Its place in the file (the index of its `[[entity]]`).
    pub entity: usize,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub components: Vec<ComponentModel>,
    /// Every component name the project's program knows (for *Add
    /// component*; empty until its helper has said).
    #[serde(default)]
    pub available: Vec<String>,
    /// The helper couldn't load the scene as it is (shown above).
    #[serde(default)]
    pub error: Option<String>,
}

/// One component: its table's values, in the file's order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComponentModel {
    pub name: String,
    #[serde(default)]
    pub fields: Vec<Field>,
}

/// One value of a component.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Field {
    pub key: String,
    /// The value, when it's one the editors hold (a bool, number, string,
    /// or list of them); absent: only the text editor edits it.
    #[serde(default)]
    pub value: Option<Value>,
    /// As written in the file.
    #[serde(default)]
    pub text: String,
}

/// What the user changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EntityChange {
    /// `key` of `component` is now `value`.
    Set { component: String, key: String, value: Value },
    Rename { name: String },
    /// An empty table for `component` (its values then come from the text,
    /// or the helper says what's missing).
    AddComponent { component: String },
    RemoveComponent { component: String },
}

/// The entity view: a model, and what the user changed since it was last
/// asked ([`take_changes`](Self::take_changes)).
#[derive(Debug, Default)]
pub struct EntityView {
    model: Option<EntityModel>,
    /// The name being typed (renamed on Enter or leaving the box).
    name: Option<String>,
    changes: Vec<EntityChange>,
}

impl EntityView {
    pub fn new(model: Option<EntityModel>) -> Self {
        Self { model, ..Self::default() }
    }

    pub fn model(&self) -> Option<&EntityModel> {
        self.model.as_ref()
    }

    /// The model again (the text changed): what's being typed is kept if
    /// it's the same entity.
    pub fn set_model(&mut self, model: Option<EntityModel>) {
        let same = matches!((&self.model, &model), (Some(a), Some(b)) if a.entity == b.entity);
        if !same {
            self.name = None;
        }
        self.model = model;
    }

    /// The changes made since last asked, and the entity they're for.
    pub fn take_changes(&mut self) -> Option<(usize, Vec<EntityChange>)> {
        let entity = self.model.as_ref()?.entity;
        (!self.changes.is_empty()).then(|| (entity, std::mem::take(&mut self.changes)))
    }

    /// Record `change`, applied to the view's copy at once.
    fn change(&mut self, change: EntityChange) {
        if let (Some(model), EntityChange::Set { component, key, value }) = (&mut self.model, &change)
            && let Some(field) = model
                .components
                .iter_mut()
                .find(|c| &c.name == component)
                .and_then(|c| c.fields.iter_mut().find(|f| &f.key == key))
        {
            field.value = Some(value.clone());
        }
        // A value dragged: only its latest matters.
        if let (EntityChange::Set { component, key, .. }, Some(EntityChange::Set { component: c, key: k, .. })) =
            (&change, self.changes.last())
            && (component, key) == (c, k)
        {
            self.changes.pop();
        }
        self.changes.push(change);
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        let Some(model) = self.model.clone() else {
            ui.weak("Select an entity in the Scene panel.");
            return;
        };
        if let Some(error) = &model.error {
            ui.colored_label(ui.visuals().error_fg_color, format!("{} {error}", icons::WARNING));
            ui.add_space(4.0);
        }
        self.name_box(ui, &model);
        let mut facts = vec![format!("entity {} of {}", model.entity, model.file)];
        if let Some(parent) = &model.parent {
            facts.push(format!("child of {parent}"));
        }
        ui.weak(facts.join(" · "));
        ui.separator();
        if model.components.is_empty() {
            ui.weak("No components.");
        }
        for component in &model.components {
            self.component(ui, component);
        }
        ui.add_space(6.0);
        self.add_component(ui, &model);
    }

    fn name_box(&mut self, ui: &mut Ui, model: &EntityModel) {
        let saved = model.name.clone().unwrap_or_default();
        let mut text = self.name.clone().unwrap_or_else(|| saved.clone());
        let edit = egui::TextEdit::singleline(&mut text)
            .font(egui::TextStyle::Heading)
            .hint_text("(no name)")
            .desired_width(f32::INFINITY);
        let response = ui.add(edit).on_hover_text("The entity's name (children name their parent by it)");
        if response.changed() || response.has_focus() {
            self.name = Some(text.clone());
        }
        if response.lost_focus() {
            self.name = None;
            let name = text.trim();
            if !name.is_empty() && name != saved {
                self.change(EntityChange::Rename { name: name.to_owned() });
            }
        }
    }

    fn component(&mut self, ui: &mut Ui, component: &ComponentModel) {
        let id = ui.make_persistent_id(("component", &component.name));
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, true)
            .show_header(ui, |ui| {
                ui.label(RichText::new(&component.name).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let remove = ui.small_button(icons::CLOSE.to_string()).on_hover_text("Remove this component");
                    if remove.clicked() {
                        self.change(EntityChange::RemoveComponent { component: component.name.clone() });
                    }
                });
            })
            .body(|ui| {
                if component.fields.is_empty() {
                    ui.weak("No values in the file (the component's defaults, if it has them).");
                }
                egui::Grid::new(("fields", &component.name)).num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                    for field in &component.fields {
                        ui.label(humanize(&field.key)).on_hover_text(RichText::new(&field.key).monospace());
                        ui.push_id(&field.key, |ui| {
                            if let Some(value) = editor(ui, field) {
                                let (component, key) = (component.name.clone(), field.key.clone());
                                self.change(EntityChange::Set { component, key, value });
                            }
                        });
                        ui.end_row();
                    }
                });
            });
    }

    fn add_component(&mut self, ui: &mut Ui, model: &EntityModel) {
        let present = |name: &String| model.components.iter().any(|c| &c.name == name);
        let missing: Vec<&String> = model.available.iter().filter(|name| !present(name)).collect();
        if missing.is_empty() {
            return;
        }
        let mut picked = None;
        egui::ComboBox::from_id_salt("add-component")
            .selected_text(format!("{} Add component", icons::ADD))
            .width(ui.available_width().min(240.0))
            .show_ui(ui, |ui| {
                for name in missing {
                    if ui.selectable_label(false, name.as_str()).clicked() {
                        picked = Some(name.clone());
                    }
                }
            });
        if let Some(component) = picked {
            self.change(EntityChange::AddComponent { component });
        }
    }
}

/// The editor for `field`'s value; the new value if the user changed it.
fn editor(ui: &mut Ui, field: &Field) -> Option<Value> {
    match &field.value {
        Some(Value::Bool(on)) => {
            let mut on = *on;
            ui.checkbox(&mut on, "").changed().then_some(Value::Bool(on))
        }
        Some(Value::Number(n)) if n.is_i64() && !written_as_float(&field.text) => {
            let mut v = n.as_i64().unwrap_or(0);
            ui.add(egui::DragValue::new(&mut v).speed(0.25)).changed().then(|| Value::from(v))
        }
        Some(Value::Number(n)) => {
            let mut v = n.as_f64().unwrap_or(0.0);
            ui.add(float_drag(&mut v)).changed().then(|| number(v))
        }
        Some(Value::String(text)) => {
            let mut text = text.clone();
            let edit = egui::TextEdit::singleline(&mut text).desired_width(f32::INFINITY);
            ui.add(edit).changed().then_some(Value::String(text))
        }
        Some(Value::Array(items)) if (1..=4).contains(&items.len()) && items.iter().all(Value::is_number) => {
            let mut values: Vec<f64> = items.iter().map(|v| v.as_f64().unwrap_or(0.0)).collect();
            let mut changed = false;
            ui.horizontal(|ui| {
                if is_color(&field.key) && values.len() >= 3 {
                    changed |= color_button(ui, &mut values);
                }
                for v in &mut values {
                    changed |= ui.add(float_drag(v)).changed();
                }
            });
            changed.then(|| Value::Array(values.into_iter().map(number).collect()))
        }
        _ => {
            // Only the text editor edits it.
            ui.label(RichText::new(&field.text).monospace().weak()).on_hover_text("Edit this value in the text editor");
            None
        }
    }
}

fn float_drag(value: &mut f64) -> egui::DragValue<'_> {
    egui::DragValue::new(value).speed(0.01).max_decimals(4)
}

/// A float as JSON (a whole one stays a float: `1.0`).
fn number(v: f64) -> Value {
    serde_json::Number::from_f64(v).map_or(Value::Null, Value::Number)
}

/// `1.0`, `2e3`: a float in the file, though whole.
fn written_as_float(text: &str) -> bool {
    text.contains(['.', 'e', 'E'])
}

/// `color`, `base_colour`, `tint_color`.
fn is_color(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    key.contains("color") || key.contains("colour")
}

/// A swatch opening a colour picker, for the first 3 (or 4: alpha) values
/// (shown clamped to 0..1; the numbers beside it hold any value).
fn color_button(ui: &mut Ui, values: &mut [f64]) -> bool {
    let channel = |i: usize| values.get(i).map_or(1.0, |v| v.clamp(0.0, 1.0) as f32);
    let mut rgba = [channel(0), channel(1), channel(2), channel(3)];
    let before = rgba;
    let response = if values.len() >= 4 {
        let [r, g, b, a] = rgba;
        let mut color = egui::Rgba::from_rgba_unmultiplied(r, g, b, a);
        let response = egui::color_picker::color_edit_button_rgba(ui, &mut color, egui::color_picker::Alpha::OnlyBlend);
        rgba = color.to_rgba_unmultiplied();
        response
    } else {
        let mut rgb = [rgba[0], rgba[1], rgba[2]];
        let response = egui::color_picker::color_edit_button_rgb(ui, &mut rgb);
        rgba[..3].copy_from_slice(&rgb);
        response
    };
    if !response.changed() || rgba == before {
        return false;
    }
    for (i, v) in values.iter_mut().enumerate().take(4) {
        // Round off the picker's float noise (the file says `0.5`, not `0.50000006`).
        *v = (f64::from(rgba[i]) * 10_000.0).round() / 10_000.0;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODEL: &str = r#"{"file":"main.scene.toml","entity":1,"name":"cube","parent":"ring",
        "components":[{"name":"Transform","fields":[{"key":"translation","value":[1,2,3],"text":"[1, 2, 3]"},
                                                    {"key":"scale","value":2,"text":"2"}]},
                      {"name":"MeshDraw","fields":[{"key":"mesh","value":"meshes/cube.mesh.toml","text":"\"meshes/cube.mesh.toml\""},
                                                   {"key":"color","value":[1,0,0,1],"text":"[1, 0, 0, 1]"},
                                                   {"key":"shadow","value":true,"text":"true"},
                                                   {"key":"extra","text":"{ a = 1 }"}]}],
        "available":["Camera","MeshDraw","Orbit","Transform"]}"#;

    fn model() -> EntityModel {
        serde_json::from_str(MODEL).unwrap()
    }

    /// Every editor draws, and nothing changes without input.
    #[test]
    fn draws_an_entity_and_changes_nothing_by_itself() {
        let mut view = EntityView::new(Some(model()));
        let ctx = egui::Context::default();
        for _ in 0..2 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                icons::install(ui.ctx());
                view.ui(ui);
            });
            output.textures_delta.clear();
        }
        assert_eq!(view.take_changes(), None);
        let mut nothing = EntityView::new(None);
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| nothing.ui(ui));
        output.textures_delta.clear();
    }

    /// A set value shows at once; a value dragged sends only its latest.
    #[test]
    fn changes_apply_at_once_and_a_drag_sends_its_latest() {
        let mut view = EntityView::new(Some(model()));
        let set = |x: f64| EntityChange::Set { component: "Transform".into(), key: "scale".into(), value: number(x) };
        view.change(set(2.5));
        view.change(set(3.0));
        view.change(EntityChange::Rename { name: "box".into() });
        let field = &view.model().unwrap().components[0].fields[1];
        assert_eq!(field.value, Some(number(3.0)));
        assert_eq!(view.take_changes(), Some((1, vec![set(3.0), EntityChange::Rename { name: "box".into() }])));
        assert_eq!(view.take_changes(), None);
    }

    #[test]
    fn changes_read_as_json() {
        let set = EntityChange::Set { component: "Transform".into(), key: "scale".into(), value: number(1.0) };
        assert_eq!(
            serde_json::to_string(&set).unwrap(),
            r#"{"kind":"set","component":"Transform","key":"scale","value":1.0}"#
        );
        let add = EntityChange::AddComponent { component: "Orbit".into() };
        assert_eq!(serde_json::to_string(&add).unwrap(), r#"{"kind":"add_component","component":"Orbit"}"#);
        assert!(written_as_float("1.0") && !written_as_float("2") && is_color("base_colour"));
    }
}

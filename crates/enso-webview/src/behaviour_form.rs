//! The Properties view's form for the node selected in the Behaviours view
//! (docs/design/behaviours.md): its name, what it does, and each pin: a
//! name pin's name (the scene's animations and machines chosen from tiles,
//! [`assets::part_field`]; variables or entities suggested), a value pin's constant or where it's wired from (✕ unwires
//! it). Each change is a [`BehaviourEdit`], made in the scene's text by the
//! Behaviours view.

use std::collections::HashMap;

use egui::{RichText, Ui};

use crate::{
    assets,
    behaviours::{BehaviourEdit, BehaviourItem},
    inside::PartKind,
};

pub struct BehaviourForm {
    item: BehaviourItem,
    /// What's being typed, by field (`name`, or a pin's name).
    typed: HashMap<String, String>,
    edits: Vec<BehaviourEdit>,
}

impl BehaviourForm {
    pub fn new(item: BehaviourItem) -> Self {
        let mut form = Self { item, typed: HashMap::new(), edits: Vec::new() };
        form.typed_from_item();
        form
    }

    fn typed_from_item(&mut self) {
        self.typed.clear();
        self.typed.insert("name".into(), self.item.node.clone());
        for pin in &self.item.pins {
            self.typed.insert(pin.name.clone(), pin.value.clone());
        }
    }

    /// The item again (the text changed): another node's typing goes.
    pub fn set_item(&mut self, item: BehaviourItem) {
        let same = item.behaviour == self.item.behaviour && item.node == self.item.node;
        let old = std::mem::replace(&mut self.item, item);
        if !same {
            self.typed_from_item();
            return;
        }
        // Fields whose value changed in the file take it; the rest keep what's typed.
        for pin in &self.item.pins {
            if old.pins.iter().find(|p| p.name == pin.name).is_none_or(|p| p.value != pin.value) {
                self.typed.insert(pin.name.clone(), pin.value.clone());
            }
        }
    }

    pub fn take_edits(&mut self) -> Vec<BehaviourEdit> {
        std::mem::take(&mut self.edits)
    }

    fn set(&mut self, pin: &str, value: String) {
        let (behaviour, node) = (self.item.behaviour.clone(), self.item.node.clone());
        self.edits.push(BehaviourEdit::SetPin { behaviour, node, pin: pin.to_owned(), value });
    }

    /// Names a name pin can take: the behaviour's variables, the scene's
    /// entities (its animations and machines are [`assets::part_field`]s).
    fn suggestions(&self, pin: &str) -> &[String] {
        match pin {
            "var" => &self.item.variables,
            "name" => &self.item.entities,
            _ => &[],
        }
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        let item = self.item.clone();
        ui.heading(format!("{} · {}", item.op, item.behaviour));
        ui.weak(&item.doc);
        ui.add_space(6.0);
        egui::Grid::new("enso-behaviour-node").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
            ui.label("Name");
            if item.inline {
                ui.weak(format!("{} (written inline: wire it out to name it)", item.node));
            } else {
                let typed = self.typed.entry("name".into()).or_default();
                let field = ui.text_edit_singleline(typed);
                if field.lost_focus() {
                    let to = typed.trim().to_owned();
                    if !to.is_empty() && to != item.node {
                        self.edits.push(BehaviourEdit::RenameNode { behaviour: item.behaviour.clone(), node: item.node.clone(), to });
                    } else {
                        *typed = item.node.clone();
                    }
                }
            }
            ui.end_row();
            for pin in &item.pins {
                let label = if pin.optional { format!("{} (optional)", pin.name) } else { pin.name.clone() };
                ui.label(label);
                ui.horizontal(|ui| {
                    if let Some(source) = &pin.wired {
                        ui.label(RichText::new(format!("← {source}")).monospace());
                        if ui.small_button("✕").on_hover_text("Unwire it").clicked() {
                            self.set(&pin.name, String::new());
                        }
                        return;
                    }
                    // The scene's animations and machines: chosen like assets.
                    let part = match pin.name.as_str() {
                        "animation" if pin.text => Some((PartKind::Animation, &item.animations)),
                        "machine" if pin.text => Some((PartKind::Machine, &item.machines)),
                        _ => None,
                    };
                    if let Some((kind, names)) = part {
                        let value = (!pin.value.is_empty()).then_some(pin.value.as_str());
                        let none = pin.optional.then_some("none");
                        if let Some(chosen) = assets::part_field(ui, (&item.node, &pin.name), kind, value, names, none) {
                            let chosen = chosen.unwrap_or_default();
                            self.typed.insert(pin.name.clone(), chosen.clone());
                            self.set(&pin.name, chosen);
                        }
                        return;
                    }
                    let typed = self.typed.entry(pin.name.clone()).or_default();
                    let hint = if pin.text { "a name" } else { "2, [0, 1, 0], true, self, a variable" };
                    let field = ui.add(egui::TextEdit::singleline(typed).hint_text(hint).desired_width(160.0));
                    let submitted = field.lost_focus();
                    let value = typed.trim().to_owned();
                    if submitted && value != pin.value {
                        self.set(&pin.name, value);
                    }
                    let names = self.suggestions(&pin.name).to_vec();
                    if pin.text && !names.is_empty() {
                        ui.menu_button("▾", |ui| {
                            for name in names {
                                if ui.button(&name).clicked() {
                                    self.typed.insert(pin.name.clone(), name.clone());
                                    self.set(&pin.name, name);
                                    ui.close();
                                }
                            }
                        });
                    }
                });
                ui.end_row();
            }
        });
        ui.add_space(8.0);
        if ui.button(format!("{} Delete node", enso_ui::icons::TRASH)).clicked() {
            self.edits.push(BehaviourEdit::DeleteNode { behaviour: item.behaviour.clone(), node: item.node.clone() });
        }
    }
}

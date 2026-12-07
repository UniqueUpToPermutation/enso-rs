//! Inside a scene or a generator library, as the content browser shows it
//! (owner, 2026-12-07: "go inside a scene and see all of the generators
//! and assets that the scene references"): read from the file's text, so
//! it's right before anything is built.

use std::collections::BTreeSet;

/// What a scene (`.scene.toml`) or library (`.gen.toml`) holds and names.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Inside {
    /// Its generators' outputs, in file order: (`<generator>.<output>`,
    /// kind: `texture`, `material`, `mesh`, or `?` when it doesn't say).
    pub outputs: Vec<(String, String)>,
    /// Other assets it names, in file order, once each: files of the
    /// content folder (`textures/checker.png`, `scenes/tree.scene.toml`)
    /// and other files' outputs (`textures.gen.toml#rock.albedo`).
    pub references: Vec<String>,
}

/// What `text` (a scene or library) holds and names; `exists` says which
/// paths are files of the content folder (a string naming none isn't a
/// reference). An error if it isn't TOML.
pub fn inside(text: &str, exists: impl Fn(&str) -> bool) -> Result<Inside, String> {
    let doc = text.parse::<toml_edit::DocumentMut>().map_err(|err| err.message().to_owned())?;
    let mut found = Inside::default();
    if let Some(generators) = doc.get("generators").and_then(|g| g.as_table_like()) {
        for (generator, table) in generators.iter() {
            let Some(outputs) = table.as_table_like().and_then(|t| t.get("outputs")).and_then(|o| o.as_table_like()) else {
                continue;
            };
            for (output, fields) in outputs.iter() {
                let kind = fields.as_table_like().and_then(|f| f.get("kind")).and_then(|k| k.as_str()).unwrap_or("?");
                found.outputs.push((format!("{generator}.{output}"), kind.to_owned()));
            }
        }
    }
    let mut seen = BTreeSet::new();
    let mut strings = Vec::new();
    strings_in(doc.as_item(), &mut strings);
    for s in strings {
        if is_reference(&s, &exists) && seen.insert(s.clone()) {
            found.references.push(s);
        }
    }
    Ok(found)
}

/// Whether `s` names another asset: a file of the content folder, or an
/// output of one (`file#gen.out`). `#gen.out` alone is the file's own.
fn is_reference(s: &str, exists: &impl Fn(&str) -> bool) -> bool {
    match s.split_once('#') {
        Some((file, part)) => !file.is_empty() && !part.is_empty() && exists(file),
        None => exists(s),
    }
}

/// Every string value under `item`, in file order.
fn strings_in(item: &toml_edit::Item, out: &mut Vec<String>) {
    match item {
        toml_edit::Item::Value(value) => strings_in_value(value, out),
        toml_edit::Item::Table(table) => table.iter().for_each(|(_, item)| strings_in(item, out)),
        toml_edit::Item::ArrayOfTables(tables) => {
            tables.iter().for_each(|t| t.iter().for_each(|(_, item)| strings_in(item, out)))
        }
        toml_edit::Item::None => {}
    }
}

fn strings_in_value(value: &toml_edit::Value, out: &mut Vec<String>) {
    match value {
        toml_edit::Value::String(s) => out.push(s.value().clone()),
        toml_edit::Value::Array(array) => array.iter().for_each(|v| strings_in_value(v, out)),
        toml_edit::Value::InlineTable(table) => table.iter().for_each(|(_, v)| strings_in_value(v, out)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCENE: &str = r##"
[[entity]]
name = "rock"
[entity.MeshDraw]
mesh = "#rock.mesh"
material = "textures.gen.toml#rock.material"

[[entity]]
[entity.Prefab]
scene = "scenes/tree.scene.toml"

[generators.rock.nodes]
grain = { op = "sample", texture = "textures/checker.png", uv = "uv" }
again = { op = "sample", texture = "textures/checker.png", uv = "uv" }
[generators.rock.outputs.mesh]
kind = "mesh"
value = { op = "sphere" }
[generators.rock.outputs.albedo]
kind = "texture"
value = "grain"
[generators.bare.outputs.thing]
value = 1.0
"##;

    #[test]
    fn a_scenes_outputs_and_what_it_names() {
        let files = ["textures.gen.toml", "scenes/tree.scene.toml", "textures/checker.png"];
        let found = inside(SCENE, |p| files.contains(&p)).unwrap();
        assert_eq!(
            found.outputs,
            [("rock.mesh".into(), "mesh".into()), ("rock.albedo".into(), "texture".into()), ("bare.thing".into(), "?".into())]
        );
        assert_eq!(found.references, ["textures.gen.toml#rock.material", "scenes/tree.scene.toml", "textures/checker.png"]);
        // Only files that are there: "rock", "uv", "#rock.mesh" aren't.
        assert!(inside(SCENE, |_| false).unwrap().references.is_empty());
        assert!(inside("[[entity]\n", |_| true).is_err());
    }
}

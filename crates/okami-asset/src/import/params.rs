//! Parameters from TOML: an importer's defaults, overridden by each
//! folder's config file (`textures.toml`) from the content root down, then
//! by the file's own (`a.png.toml`). okami-content's build graph does this
//! with blocks (`Defaults` → `Override`s → `Compile`); [`params_for`]
//! does it in one call, for loading without content.

use std::path::Path;

use serde::{Serialize, de::DeserializeOwned};

use super::{ContentError, Importer};

/// `params` with what `overrides` sets replaced, field by field (tables
/// merge, everything else is replaced). Unknown or mistyped fields are
/// errors, if `P` denies unknown fields.
pub fn apply_overrides<P: Serialize + DeserializeOwned>(params: &P, overrides: &toml::Table) -> Result<P, String> {
    let mut table = toml::Table::try_from(params).map_err(|err| err.to_string())?;
    merge(&mut table, overrides);
    toml::Value::Table(table).try_into().map_err(|err: toml::de::Error| err.message().to_owned())
}

fn merge(base: &mut toml::Table, overrides: &toml::Table) {
    for (key, value) in overrides {
        match (base.get_mut(key), value) {
            (Some(toml::Value::Table(base)), toml::Value::Table(value)) => merge(base, value),
            _ => {
                base.insert(key.clone(), value.clone());
            }
        }
    }
}

/// The parameters `file` (a path relative to `root`, `/`-separated) is
/// compiled with: `I`'s defaults, then [`I::CONFIG`](Importer::CONFIG) in
/// `root` and in each folder down to the file's, then `<file>.toml`.
/// Missing TOML files are skipped; a broken one is an error naming it.
pub fn params_for<I: Importer>(root: &Path, file: &str) -> Result<I::Params, ContentError> {
    let mut params = I::Params::default();
    let mut folder = root.to_path_buf();
    let mut tomls = vec![folder.join(I::CONFIG)];
    let mut parts: Vec<&str> = file.split('/').collect();
    parts.pop(); // the file's own name
    for part in parts {
        folder.push(part);
        tomls.push(folder.join(I::CONFIG));
    }
    tomls.push(root.join(format!("{file}.toml")));
    for toml in tomls {
        let text = match std::fs::read_to_string(&toml) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => return Err(ContentError::io(&toml)(err)),
        };
        let named = |err: String| ContentError::Invalid(format!("{}: {err}", toml.display()));
        let overrides = text.parse::<toml::Table>().map_err(|err| named(err.message().to_owned()))?;
        params = apply_overrides(&params, &overrides).map_err(named)?;
    }
    Ok(params)
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::*;

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    struct Params {
        size: u32,
        mip: bool,
        filter: Filter,
    }

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    struct Filter {
        radius: f32,
        sharp: bool,
    }

    impl Default for Params {
        fn default() -> Self {
            Self { size: 64, mip: true, filter: Filter { radius: 1.0, sharp: false } }
        }
    }

    impl Default for Filter {
        fn default() -> Self {
            Self { radius: 1.0, sharp: false }
        }
    }

    #[test]
    fn overrides_replace_only_what_they_set() {
        let overrides: toml::Table = "size = 512\n[filter]\nradius = 2.5".parse().unwrap();
        let params = apply_overrides(&Params::default(), &overrides).unwrap();
        assert_eq!(params, Params { size: 512, mip: true, filter: Filter { radius: 2.5, sharp: false } });
    }

    #[test]
    fn typos_and_wrong_types_are_errors() {
        let typo: toml::Table = "mips = false".parse().unwrap();
        assert!(apply_overrides(&Params::default(), &typo).is_err());
        let wrong_type: toml::Table = "size = \"big\"".parse().unwrap();
        assert!(apply_overrides(&Params::default(), &wrong_type).is_err());
    }
}

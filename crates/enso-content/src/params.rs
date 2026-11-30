//! The build graph's blocks: [`Defaults`] → [`Override`]s → [`Compile`],
//! with parameters flowing along their ports.

use std::{marker::PhantomData, path::PathBuf, sync::Arc};

use enso_block::{Block, In, Io, Out, Ports};
use serde::{Serialize, de::DeserializeOwned};

use crate::{ContentError, Importer};

/// Parameters as they flow between blocks: the parameters, or why there
/// are none (a broken TOML file upstream). Errors flow downstream, so the
/// file that can't be built says which TOML file is to blame.
pub type Resolved<P> = Result<P, Arc<str>>;

/// What a [`Compile`] block did.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Outcome {
    /// It didn't run (it panicked, or wasn't stepped).
    #[default]
    NotRun,
    /// Written, this many bytes.
    Compiled { bytes: u64 },
    Failed(String),
}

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

/// An importer's default parameters: the top of its chain.
#[derive(Ports)]
pub struct Defaults<I: Importer> {
    #[output(initial = Ok(I::Params::default()))]
    pub params: Out<Resolved<I::Params>>,
    _importer: PhantomData<fn() -> I>,
}

impl<I: Importer> Defaults<I> {
    pub fn new() -> Self {
        Self { params: Out::default(), _importer: PhantomData }
    }
}

impl<I: Importer> Default for Defaults<I> {
    fn default() -> Self {
        Self::new()
    }
}

/// Holds its value from the start; nothing to compute.
impl<I: Importer> Block for Defaults<I> {}

/// A TOML file's overrides: takes the parameters from above (a folder's
/// override or the defaults) and passes them on with what the file sets
/// replaced.
#[derive(Ports)]
pub struct Override<I: Importer> {
    /// For messages: the file, relative to the content folder.
    file: String,
    overrides: Result<toml::Table, Arc<str>>,
    #[input(default = Err("no parameters linked".into()))]
    pub input: In<Resolved<I::Params>>,
    #[output(initial = Err("not run".into()))]
    pub params: Out<Resolved<I::Params>>,
    _importer: PhantomData<fn() -> I>,
}

impl<I: Importer> Override<I> {
    /// `text` is the TOML file's contents; a syntax error is reported by
    /// every file it would have applied to.
    pub fn new(file: String, text: &str) -> Self {
        let overrides = text.parse::<toml::Table>().map_err(|err| format!("{file}: {}", err.message()).into());
        Self { file, overrides, input: In::default(), params: Out::default(), _importer: PhantomData }
    }
}

impl<I: Importer> Block for Override<I> {
    fn process(&mut self, io: &Io) {
        let out = match (&*io.read(self.input), &self.overrides) {
            (Err(err), _) | (_, Err(err)) => Err(err.clone()),
            (Ok(params), Ok(overrides)) => {
                apply_overrides(params, overrides).map_err(|err| format!("{}: {err}", self.file).into())
            }
        };
        *io.write(self.params) = out;
    }
}

/// Compiles one source file with the parameters that reach it, writing the
/// result next to where the runtime looks for it.
#[derive(Ports)]
pub struct Compile<I: Importer> {
    source: PathBuf,
    output: PathBuf,
    #[input(default = Err("no parameters linked".into()))]
    pub input: In<Resolved<I::Params>>,
    #[output]
    pub outcome: Out<Outcome>,
    _importer: PhantomData<fn() -> I>,
}

impl<I: Importer> Compile<I> {
    pub fn new(source: PathBuf, output: PathBuf) -> Self {
        Self { source, output, input: In::default(), outcome: Out::default(), _importer: PhantomData }
    }

    fn run(&self, params: &I::Params) -> Result<u64, ContentError> {
        let source = std::fs::read(&self.source).map_err(ContentError::io(&self.source))?;
        let compiled = I::compile(&source, params)?;
        write_atomically(&self.output, &compiled)?;
        Ok(compiled.len() as u64)
    }
}

impl<I: Importer> Block for Compile<I> {
    fn process(&mut self, io: &Io) {
        let outcome = match &*io.read(self.input) {
            Err(err) => Outcome::Failed(err.to_string()),
            Ok(params) => match self.run(params) {
                Ok(bytes) => Outcome::Compiled { bytes },
                Err(err) => Outcome::Failed(err.to_string()),
            },
        };
        *io.write(self.outcome) = outcome;
    }
}

/// Write to a temporary file, then rename: a reader (a running engine)
/// never sees half a file.
pub(crate) fn write_atomically(path: &std::path::Path, bytes: &[u8]) -> Result<(), ContentError> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(ContentError::io(dir))?;
    }
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    std::fs::write(&temporary, bytes).map_err(ContentError::io(&temporary))?;
    std::fs::rename(&temporary, path).map_err(ContentError::io(path))
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::*;

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    struct Params {
        mips: bool,
        size: u32,
        filter: Filter,
    }

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    struct Filter {
        kind: String,
        radius: f64,
    }

    impl Default for Params {
        fn default() -> Self {
            Self { mips: true, size: 0, filter: Filter { kind: "box".into(), radius: 1.0 } }
        }
    }

    impl Default for Filter {
        fn default() -> Self {
            Params::default().filter
        }
    }

    #[test]
    fn overrides_replace_only_what_they_set() {
        let overrides: toml::Table = "size = 512\n[filter]\nradius = 2.5".parse().unwrap();
        let params = apply_overrides(&Params::default(), &overrides).unwrap();
        assert!(params.mips, "untouched");
        assert_eq!(params.size, 512);
        assert_eq!(params.filter, Filter { kind: "box".into(), radius: 2.5 }, "tables merge field by field");
    }

    #[test]
    fn mistakes_are_errors() {
        let typo: toml::Table = "mip = false".parse().unwrap();
        assert!(apply_overrides(&Params::default(), &typo).unwrap_err().contains("mip"));
        let wrong_type: toml::Table = "size = \"big\"".parse().unwrap();
        assert!(apply_overrides(&Params::default(), &wrong_type).is_err());
    }
}

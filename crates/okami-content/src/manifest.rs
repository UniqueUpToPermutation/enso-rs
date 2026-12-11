//! The output folder's manifest: what every output was built from, as MD5
//! checksums, so the next build knows what changed.

use std::{collections::BTreeMap, path::Path};

use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};

use crate::{ContentError, MANIFEST, params::write_atomically};

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Manifest {
    /// Input (a source or TOML file, `/` separated, or `@defaults/<kind>`)
    /// → checksum of what it was when last built.
    pub checksums: BTreeMap<String, String>,
    /// Source file → its compiled file (relative to the output folder), to
    /// delete it when the source goes away.
    pub outputs: BTreeMap<String, String>,
    /// Source file → the other files of the content folder its compile
    /// read (`functions/lambert.function.toml`) → their checksums then:
    /// changing one rebuilds the source.
    pub dependencies: BTreeMap<String, BTreeMap<String, String>>,
    /// Source file → the shared outputs it names (`@shaders/<key>.shader`,
    /// relative to the output folder). A shared output nothing names any
    /// more is deleted.
    pub shared: BTreeMap<String, Vec<String>>,
}

impl Manifest {
    /// The manifest in `out`, or an empty one (no folder yet, or unreadable:
    /// then everything is rebuilt, which is always safe).
    pub fn load(out: &Path) -> Self {
        std::fs::read_to_string(out.join(MANIFEST)).ok().and_then(|text| toml::from_str(&text).ok()).unwrap_or_default()
    }

    pub fn save(&self, out: &Path) -> Result<(), ContentError> {
        let body = toml::to_string(self).map_err(|err| ContentError::Invalid(err.to_string()))?;
        let text = format!(
            "# Written by okami-content-builder: what each output in this folder was built\n\
             # from. Delete this file to rebuild everything.\n\n{body}"
        );
        write_atomically(&out.join(MANIFEST), text.as_bytes())
    }
}

/// MD5 of `bytes`, as hex.
pub(crate) fn checksum(bytes: &[u8]) -> String {
    Md5::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_matches_the_reference() {
        // RFC 1321's test suite.
        assert_eq!(checksum(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(checksum(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
    }
}

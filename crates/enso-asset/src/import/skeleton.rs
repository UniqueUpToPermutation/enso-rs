//! Skeletons: a source describes one; for now a primitive (glTF later).
//!
//! ```toml
//! # chain.skeleton.toml
//! primitive = "chain"   # a straight chain along +Y, pairs with the `tube` mesh
//! joints = 10
//! length = 3.0
//! ```
//!
//! Compiling checks the file and keeps it; loading builds the skeleton
//! (a few joints: nothing worth storing built).

use serde::{Deserialize, Serialize};

use super::{ContentError, Importer, LoadContext};
use crate::{Skeleton, SkeletonData};

/// Skeletons: see the [module docs](self).
pub struct SkeletonImporter;

/// Nothing to set yet: the source file says everything.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SkeletonParams {}

/// A `.skeleton.toml` file.
#[derive(Debug, Deserialize)]
#[serde(tag = "primitive", rename_all = "lowercase", deny_unknown_fields)]
enum SkeletonSource {
    Chain { joints: usize, length: f32 },
}

fn read(bytes: &[u8]) -> Result<Skeleton, ContentError> {
    let invalid = |why: String| ContentError::Invalid(why);
    let text = std::str::from_utf8(bytes).map_err(|err| invalid(format!("not UTF-8: {err}")))?;
    let source: SkeletonSource = toml::from_str(text).map_err(|err| invalid(err.message().to_owned()))?;
    match source {
        SkeletonSource::Chain { joints, length } => {
            if joints == 0 {
                return Err(invalid("joints must be > 0".into()));
            }
            if !(length > 0.0 && length.is_finite()) {
                return Err(invalid("length must be > 0".into()));
            }
            Ok(Skeleton::chain(joints, length))
        }
    }
}

impl Importer for SkeletonImporter {
    type Params = SkeletonParams;
    type Asset = Skeleton;

    const KIND: &'static str = "skeleton";
    const CONFIG: &'static str = "skeletons.toml";
    const EXTENSIONS: &'static [&'static str] = &["skeleton.toml"];
    const OUTPUT: &'static str = "skeleton";
    const VERSION: u32 = 1;

    fn compile(source: &[u8], _params: &SkeletonParams) -> Result<Vec<u8>, ContentError> {
        read(source)?;
        Ok(source.to_vec())
    }

    fn load(compiled: &[u8], _cx: &LoadContext) -> Result<(Skeleton, SkeletonData), ContentError> {
        let skeleton = read(compiled)?;
        let data = skeleton.data().map_err(ContentError::Invalid)?;
        Ok((skeleton, data))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::import;

    fn skeleton(text: &str) -> Result<(Skeleton, SkeletonData), ContentError> {
        import::<SkeletonImporter>(text.as_bytes(), &SkeletonParams::default(), &LoadContext::default())
    }

    #[test]
    fn a_chain_loads_as_made_in_code() {
        let (front, data) = skeleton("primitive = \"chain\"\njoints = 4\nlength = 2.0").unwrap();
        let made = Skeleton::chain(4, 2.0);
        assert_eq!(data, made.data().unwrap());
        assert_eq!(front, made);
        assert!(skeleton("primitive = \"chain\"\njoints = 0\nlength = 2.0").is_err());
        assert!(skeleton("primitive = \"star\"").is_err());
    }
}

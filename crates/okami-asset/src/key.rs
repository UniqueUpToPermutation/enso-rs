//! [`AssetKey`]: a path as a `Copy` key.

use std::fmt;

/// A path as a key: `Copy`, cheap to hash, **not counted** (holding one
/// keeps nothing alive; a [`Resource`](crate::Resource) does).
///
/// `id` names the path (the same for as long as the process runs);
/// `generation` counts how many times it has been loaded: a path loaded
/// again after its release gets a new key, so a late message about the
/// old one never touches the new one.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AssetKey {
    pub(crate) id: u32,
    pub(crate) generation: u32,
}

impl AssetKey {
    /// A key by hand (tests, tools). Keys normally come from
    /// [`Resource::key`](crate::Resource::key).
    pub const fn new(id: u32, generation: u32) -> Self {
        Self { id, generation }
    }

    /// The path's number (the same in every generation).
    pub fn id(self) -> u32 {
        self.id
    }

    pub fn generation(self) -> u32 {
        self.generation
    }
}

impl fmt::Debug for AssetKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "AssetKey({}v{})", self.id, self.generation)
    }
}

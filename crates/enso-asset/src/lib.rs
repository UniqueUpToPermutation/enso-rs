//! Assets by path (design: `docs/design/assets.md`).
//!
//! What the engine sees of an asset is its **front end**: a plain struct
//! with everything public about it ([`Texture`]: format, size, mips, ...;
//! [`Font`]: metrics), never its data (pixels). Front ends come from the
//! global [`registry()`], wrapped in a reference-counted [`Resource<T>`]:
//!
//! ```ignore
//! let port = ContentPort::<Texture>::from_engine(&engine)?;   // once, in configure
//! let sky: Resource<Texture> = registry().load(&port, "textures/sky.png");
//! sky.is_loaded();   // false: content loads it in the background
//! ```
//!
//! - **Loading** happens in the content workstream: `load` mails a
//!   [`LoadRequest`] through the [`ContentPort`]; content's loader fills
//!   the resource's front end ([`Resource::fulfil`], or
//!   [`fail`](Resource::fail)) and mails a [`Loaded<T>`] with the data
//!   (or the error) to whoever builds backends (tag [`Asset::LOADED`]).
//!   Loads that fail are announced, never retried.
//! - **Releasing:** when the last `Resource` for a path drops, the registry
//!   queues a [`Release<T>`]; content's release block mails it (tag
//!   [`Asset::RELEASE`]), and backends are dropped.
//! - **[`AssetKey`]**: the path as a `Copy` key, not counted. Backends are
//!   kept by key (the ECS's asset section), so they never keep their own
//!   asset alive. A path loaded again after its release gets a new key (the
//!   next generation), so late messages about the old one can't touch it.
//!
//! This crate is what content (which loads) and the renderer (which keeps
//! backends) share; they find each other by the tags, not by name.

mod font;
pub mod import;
mod key;
mod message;
mod registry;
mod resource;
mod texture;

pub use font::{Font, FontData};
pub use key::AssetKey;
pub use message::{ContentPort, LoadRequest, Loaded, Release};
pub use registry::{Registry, registry};
pub use resource::{Asset, LoadState, Resource, WeakResource};
pub use texture::{Texture, TextureData, TextureDimension, TextureFormat};

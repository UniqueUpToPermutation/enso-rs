//! [`LoadContext`]: how a file being loaded loads the assets it names.

use std::{
    any::{Any, TypeId},
    collections::HashMap,
    sync::{Arc, RwLock, Weak},
};

use super::{ContentError, check_path};
use crate::{Asset, ContentPort, Registry, Resource};

type Ports = RwLock<HashMap<TypeId, Box<dyn Any + Send + Sync>>>;

/// What [`Importer::load`](super::Importer::load) gets besides the bytes:
/// the registry and a port per kind of asset, so a file can name other
/// assets by path (a material its shader, a scene its meshes) and hold
/// them: [`load`](Self::load) gives a [`Resource`], loading or loaded.
///
/// Content makes one for its workstream, each loader adding its own port;
/// without content, add [`ContentPort::direct_in`] ports by hand. Clones
/// share the ports.
#[derive(Clone)]
pub struct LoadContext {
    registry: Registry,
    ports: Arc<Ports>,
}

/// A [`LoadContext`] that doesn't keep its ports alive: what a port that
/// loads through the context itself holds (no cycle).
#[derive(Clone)]
pub(crate) struct WeakLoadContext {
    registry: Registry,
    ports: Weak<Ports>,
}

impl WeakLoadContext {
    pub(crate) fn upgrade(&self) -> LoadContext {
        let ports = self.ports.upgrade().unwrap_or_default();
        LoadContext { registry: self.registry.clone(), ports }
    }
}

impl Default for LoadContext {
    /// The global registry, and no ports: files that name other assets
    /// fail to load.
    fn default() -> Self {
        Self::new(crate::registry().clone())
    }
}

impl std::fmt::Debug for LoadContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let ports = self.ports.read().map(|p| p.len()).unwrap_or(0);
        f.debug_struct("LoadContext").field("ports", &ports).finish()
    }
}

impl LoadContext {
    /// Loads through `registry`, with no ports yet.
    pub fn new(registry: Registry) -> Self {
        Self { registry, ports: Arc::default() }
    }

    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    /// Load assets of kind `T` through `port` (replacing any port for it).
    pub fn set_port<T: Asset>(&self, port: ContentPort<T>) {
        self.ports.write().unwrap_or_else(|p| p.into_inner()).insert(TypeId::of::<T>(), Box::new(port));
    }

    /// The port for kind `T`, if there is one.
    pub fn port<T: Asset>(&self) -> Option<ContentPort<T>> {
        let ports = self.ports.read().unwrap_or_else(|p| p.into_inner());
        ports.get(&TypeId::of::<T>())?.downcast_ref::<ContentPort<T>>().cloned()
    }

    /// The asset at `path` (in the content folder): the live resource, or
    /// one requested now. An error if the path isn't one, or no port loads
    /// `T`.
    pub fn load<T: Asset>(&self, path: &str) -> Result<Resource<T>, ContentError> {
        check_path(path)?;
        // Cloned out: loading may load (a direct port runs its importer
        // here), and that takes the lock again.
        let port =
            self.port::<T>().ok_or_else(|| ContentError::Invalid(format!("{path}: nothing loads a {}", T::KIND)))?;
        Ok(self.registry.load(&port, path))
    }

    pub(crate) fn downgrade(&self) -> WeakLoadContext {
        WeakLoadContext { registry: self.registry.clone(), ports: Arc::downgrade(&self.ports) }
    }
}

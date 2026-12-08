//! [`ComponentRegistry`]: component types by name, read from files
//! (docs/design/scenes.md S10).

use std::{
    any::{Any, TypeId},
    collections::{BTreeMap, HashMap},
    sync::{LazyLock, RwLock},
};

use serde::de::DeserializeOwned;

use crate::{Component, DynamicDelta, Entity, World};

/// Reads a value of one registered type into a delta.
type SetFn = fn(&mut DynamicDelta, Entity, toml::Value) -> Result<(), toml::de::Error>;

fn set<T: Component + Clone + DeserializeOwned>(
    delta: &mut DynamicDelta,
    entity: Entity,
    value: toml::Value,
) -> Result<(), toml::de::Error> {
    delta.set(entity, value.try_into::<T>()?);
    Ok(())
}

/// A component of a type chosen at run time ([`ComponentRegistry::make`]),
/// ready to give to an entity (staged in a [`DynamicStore`](crate::DynamicStore)).
pub trait DynamicValue: Any + Send + Sync {
    /// Give it to `entity` (`false`: the world has no such entity).
    fn insert_into(self: Box<Self>, world: &mut World, entity: Entity) -> bool;
    /// As `Any`, to take a known type out (`downcast`).
    fn into_any(self: Box<Self>) -> Box<dyn Any>;
    /// As `Any`, to look at a known type (`downcast_ref`).
    fn as_any(&self) -> &dyn Any;
}

impl<T: Component> DynamicValue for T {
    fn insert_into(self: Box<Self>, world: &mut World, entity: Entity) -> bool {
        world.insert(entity, *self)
    }
    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Makes a value of one registered type from TOML (the message: why not).
pub type MakeFn = fn(toml::Value) -> Result<Box<dyn DynamicValue>, String>;

fn make<T: Component + DeserializeOwned>(value: toml::Value) -> Result<Box<dyn DynamicValue>, String> {
    value.try_into::<T>().map(|v| Box::new(v) as Box<dyn DynamicValue>).map_err(|e| e.message().to_owned())
}

struct Entry {
    component: TypeId,
    type_name: &'static str,
    set: SetFn,
    make: MakeFn,
    choices: fn() -> BTreeMap<String, Vec<String>>,
}

/// What went wrong reading a component by name.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ComponentError {
    #[error("no component type is registered as `{0}`")]
    Unknown(String),
    #[error("`{name}`: {message}")]
    Invalid { name: String, message: String },
    #[error("`{name}` is registered already, for {registered}")]
    NameTaken { name: String, registered: &'static str },
}

/// Component types by name, so a file can hold them: each registered type
/// is read from a TOML value with serde (`Deserialize`), into a
/// [`DynamicDelta`].
///
/// One registry serves the process ([`global`](Self::global)): crates
/// register their own types at startup (enso-ecs registers `Transform`;
/// enso-visual its draws), and a project registers its game's.
///
/// ```
/// use enso_ecs::{Component, ComponentRegistry, DynamicDelta};
///
/// #[derive(Clone, serde::Deserialize)]
/// struct Speed(f32);
/// impl Component for Speed {}
///
/// let mut registry = ComponentRegistry::new();
/// registry.add::<Speed>("Speed").unwrap();
/// let mut delta = DynamicDelta::new();
/// let entity = delta.spawn();
/// registry.set(&mut delta, entity, "Speed", toml::Value::Float(2.5)).unwrap();
/// assert_eq!(delta.get::<Speed>(entity).map(|s| s.0), Some(2.5));
/// ```
#[derive(Default)]
pub struct ComponentRegistry {
    by_name: HashMap<String, Entry>,
}

static GLOBAL: LazyLock<RwLock<ComponentRegistry>> = LazyLock::new(|| RwLock::new(ComponentRegistry::with_builtins()));

impl ComponentRegistry {
    /// An empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// enso-ecs's own types: `Transform`, `Prefab`.
    pub fn with_builtins() -> Self {
        let mut registry = Self::new();
        registry.add::<enso_asset::Transform>("Transform").expect("an empty registry");
        registry.add::<crate::Prefab>("Prefab").expect("an empty registry");
        registry
    }

    /// The process's registry, with the builtins. Read it to load a file,
    /// write it to register (at startup: loading waits while it's written).
    pub fn global() -> &'static RwLock<ComponentRegistry> {
        &GLOBAL
    }

    /// Register `T` as `name`. Registering the same type under the same
    /// name again changes nothing; another type under a taken name is an
    /// error.
    pub fn add<T: Component + Clone + DeserializeOwned>(&mut self, name: &str) -> Result<(), ComponentError> {
        if let Some(entry) = self.by_name.get(name) {
            return if entry.component == TypeId::of::<T>() {
                Ok(())
            } else {
                Err(ComponentError::NameTaken { name: name.into(), registered: entry.type_name })
            };
        }
        let entry = Entry {
            component: TypeId::of::<T>(),
            type_name: std::any::type_name::<T>(),
            set: set::<T>,
            make: make::<T>,
            choices: crate::field_choices::<T>,
        };
        self.by_name.insert(name.into(), entry);
        Ok(())
    }

    pub fn contains(&self, name: &str) -> bool {
        self.by_name.contains_key(name)
    }

    /// The name `T` is registered under.
    pub fn name_of<T: Component>(&self) -> Option<&str> {
        self.by_name.iter().find(|(_, e)| e.component == TypeId::of::<T>()).map(|(name, _)| name.as_str())
    }

    /// The type registered as `name`.
    pub fn type_of(&self, name: &str) -> Option<TypeId> {
        self.by_name.get(name).map(|entry| entry.component)
    }

    /// The function making `name`'s type from TOML, to keep and call
    /// without the registry (each step, for an animated component).
    pub fn maker(&self, name: &str) -> Option<MakeFn> {
        self.by_name.get(name).map(|entry| entry.make)
    }

    /// Every registered name, sorted.
    pub fn names(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self.by_name.keys().map(String::as_str).collect();
        names.sort_unstable();
        names
    }

    /// The words a file may write for each of `name`'s enum fields
    /// ([`field_choices`](crate::field_choices)); empty for an unknown name.
    pub fn choices(&self, name: &str) -> BTreeMap<String, Vec<String>> {
        self.by_name.get(name).map(|entry| (entry.choices)()).unwrap_or_default()
    }

    /// Read `value` as the type registered as `name` and give it to
    /// `entity` in `delta`.
    pub fn set(
        &self,
        delta: &mut DynamicDelta,
        entity: Entity,
        name: &str,
        value: toml::Value,
    ) -> Result<(), ComponentError> {
        let entry = self.by_name.get(name).ok_or_else(|| ComponentError::Unknown(name.into()))?;
        (entry.set)(delta, entity, value)
            .map_err(|e| ComponentError::Invalid { name: name.into(), message: e.message().into() })
    }
}
